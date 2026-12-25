//! Decides which finger movement is a deliberate scroll and paces it out as
//! two virtual touchpad fingers. No I/O here, so all of it can be tested.
//!
//! A hand always rests on a mouse, so the hard part is not scrolling when a
//! finger merely shifts. Three signals are used: how far a finger has moved
//! recently, how fast the mouse itself is moving, and whether a button is down.
//!
//! The pacing follows libinput 1.31's touchpad rules:
//! * two touches that move < 1.3 mm and lift quickly are a tap (right click),
//! * a scroll starts only after both touches moved 1.5 mm, and that part of
//!   the movement is swallowed,
//! * movement that grows by > 7 mm, or exceeds 20 mm, per 12 ms is discarded
//!   as a glitch. Bluetooth delivers reports in bunches, so output has to be
//!   spaced evenly rather than sent as it arrives.

/// Microseconds on the monotonic clock.
pub type Time = u64;
const MS: Time = 1_000;

#[derive(Debug, Clone)]
pub struct Config {
    /// Scroll distance per finger distance.
    pub speed: f64,
    /// Travel that starts a scroll while the mouse lies still, in mm.
    pub threshold: f64,
    /// Extra travel needed per mm/s of mouse movement.
    pub motion_guard: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self { speed: 0.7, threshold: 1.2, motion_guard: 0.02 }
    }
}

/// Upper limit of the start threshold however fast the mouse moves, in mm.
const THRESHOLD_MAX: f64 = 6.0;
/// Fingers near the left or right edge usually grip: they need this much more.
const EDGE_FACTOR: f64 = 2.0;
/// Distance from the centre line where the grip zone starts, in mm.
const EDGE_MM: f64 = 21.0;
/// Slow drift is forgotten with this time constant.
const DRIFT_TAU_S: f64 = 0.5;
/// A landing fingertip rolls on the shell; ignore small movement this long.
const SETTLE: Time = 30 * MS;
const SETTLE_ESCAPE_MM: f64 = 3.0;
/// A scrolling finger that stays within `PAUSE_MM` this long is resting again.
const PAUSE: Time = 400 * MS;
const PAUSE_MM: f64 = 0.3;
/// Movement along one axis this many times the other locks the scroll to it.
const AXIS_RATIO: f64 = 2.0;
/// Magic Mouse sensor, about 1300 counts per inch.
const COUNTS_PER_MM: f64 = 51.0;

/// Spacing of virtual touchpad frames.
pub const FRAME: Time = 7 * MS;
/// First movement of the virtual fingers: past the 1.5 mm libinput swallows,
/// and past the 1.3 mm under which a quick lift would be a tap.
pub const PRIMER_MM: f64 = 1.7;
/// Limits per 12 ms, kept below libinput's 20 mm and +7 mm.
const STEP_MAX_MM: f64 = 17.0;
const STEP_GROWTH_MM: f64 = 5.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    pub id: i32,
    /// From the centre line, right is positive, in mm.
    pub x: f64,
    /// Towards the back of the mouse is positive, in mm.
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Out {
    Down,
    Move { dx: f64, dy: f64 },
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Axis {
    Vertical,
    Horizontal,
    Free,
}

struct Finger {
    id: i32,
    x: f64,
    y: f64,
    anchor: (f64, f64),
    landed: Time,
    settled: bool,
    seen: Time,
    scrolling: bool,
    /// Where and when the finger last made noticeable progress.
    progress: (f64, f64, Time),
}

impl Finger {
    fn rest(&mut self, t: Time) {
        self.scrolling = false;
        self.anchor = (self.x, self.y);
        self.progress = (self.x, self.y, t);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Pad {
    Up,
    /// About to touch down, then move in this direction.
    Landing(f64, f64),
    /// Fingers are down; the primer is still to be sent, in this direction.
    Primed(f64, f64),
    Moving,
}

pub struct Engine {
    pub cfg: Config,
    fingers: Vec<Finger>,
    axis: Option<Axis>,
    buttons: u32,
    /// Smoothed speed of the mouse itself in mm/s, and when it was updated.
    mouse_speed: (f64, Time),
    mouse_travel: f64,
    pad: Pad,
    /// Scroll movement not sent yet, in mm.
    pending: (f64, f64),
    want_up: bool,
    last_out: Time,
    /// Size of the last step, per 12 ms.
    last_step: f64,
    /// One line per decision, for `--verbose`.
    pub notes: Vec<String>,
}

impl Engine {
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            fingers: Vec::new(),
            axis: None,
            buttons: 0,
            mouse_speed: (0.0, 0),
            mouse_travel: 0.0,
            pad: Pad::Up,
            pending: (0.0, 0.0),
            want_up: false,
            last_out: 0,
            last_step: 0.0,
            notes: Vec::new(),
        }
    }

    /// The mouse moved by this many counts.
    pub fn mouse_moved(&mut self, dx: i32, dy: i32) {
        self.mouse_travel += f64::from(dx).hypot(f64::from(dy)) / COUNTS_PER_MM;
    }

    pub fn button(&mut self, t: Time, down: bool) {
        self.buttons = if down { self.buttons + 1 } else { self.buttons.saturating_sub(1) };
        self.stop(t, "button");
    }

    /// Every finger on the surface right now. Call once per input report.
    pub fn frame(&mut self, t: Time, contacts: &[Contact]) {
        self.update_mouse_speed(t);
        self.fingers.retain(|f| contacts.iter().any(|c| c.id == f.id));

        let (mut sum, mut n) = ((0.0, 0.0), 0);
        for c in contacts {
            let Some(i) = self.fingers.iter().position(|f| f.id == c.id) else {
                self.fingers.push(Finger {
                    id: c.id, x: c.x, y: c.y, anchor: (c.x, c.y),
                    landed: t, settled: false, seen: t, scrolling: false, progress: (c.x, c.y, t),
                });
                continue;
            };
            let threshold = self.threshold(c.x);
            let f = &mut self.fingers[i];
            let step = (c.x - f.x, c.y - f.y);
            let dt = t.saturating_sub(f.seen) as f64 / 1e6;
            (f.x, f.y, f.seen) = (c.x, c.y, t);

            if f.scrolling {
                if (f.x - f.progress.0).hypot(f.y - f.progress.1) > PAUSE_MM {
                    f.progress = (f.x, f.y, t);
                }
                sum = (sum.0 + step.0, sum.1 + step.1);
                n += 1;
                continue;
            }

            let moved = (f.x - f.anchor.0, f.y - f.anchor.1);
            let dist = moved.0.hypot(moved.1);
            if self.buttons > 0 {
                f.anchor = (f.x, f.y);
                continue;
            }
            if !f.settled && dist < SETTLE_ESCAPE_MM {
                if t.saturating_sub(f.landed) >= SETTLE {
                    // Whatever it rolled while landing does not count.
                    f.settled = true;
                    f.anchor = (f.x, f.y);
                }
                continue;
            }
            if dist > threshold {
                f.scrolling = true;
                f.progress = (f.x, f.y, t);
                if self.axis.is_none() {
                    let (ax, ay) = (moved.0.abs(), moved.1.abs());
                    let axis = if ay > AXIS_RATIO * ax {
                        Axis::Vertical
                    } else if ax > AXIS_RATIO * ay {
                        Axis::Horizontal
                    } else {
                        Axis::Free
                    };
                    self.axis = Some(axis);
                    self.begin(constrain(axis, moved), format!("{axis:?}, needed {threshold:.1} mm"));
                }
                continue;
            }
            // Let the anchor follow, so slow drift never adds up to a scroll.
            let k = 1.0 - (-dt / DRIFT_TAU_S).exp();
            f.anchor.0 += moved.0 * k;
            f.anchor.1 += moved.1 * k;
        }

        if let (Some(axis), true) = (self.axis, n > 0) {
            let d = constrain(axis, (sum.0 / f64::from(n), sum.1 / f64::from(n)));
            self.pending.0 += d.0 * self.cfg.speed;
            self.pending.1 += d.1 * self.cfg.speed;
        }
        self.settle_pauses(t);
        if self.axis.is_some() && !self.fingers.iter().any(|f| f.scrolling) {
            self.finish("finger lifted");
        }
    }

    /// Next instant at which `poll` has something to do.
    pub fn deadline(&self) -> Option<Time> {
        let out = match self.pad {
            Pad::Up => None,
            Pad::Landing(..) => Some(0),
            Pad::Primed(..) => Some(self.last_out + FRAME),
            Pad::Moving if self.want_up || self.pending != (0.0, 0.0) => Some(self.last_out + FRAME),
            Pad::Moving => None,
        };
        // The kernel stays silent while a finger does not move at all.
        let pause = self.fingers.iter().filter(|f| f.scrolling).map(|f| f.progress.2 + PAUSE).min();
        match (out, pause) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Virtual touchpad frames due at `t`; each item is a frame of its own.
    pub fn poll(&mut self, t: Time, out: &mut Vec<Out>) {
        self.settle_pauses(t);
        if self.axis.is_some() && !self.fingers.iter().any(|f| f.scrolling) {
            self.finish("finger resting");
        }
        if let Pad::Landing(dx, dy) = self.pad {
            out.push(Out::Down);
            self.pad = Pad::Primed(dx, dy);
            self.last_out = t;
            return;
        }
        if self.pad == Pad::Up || t < self.last_out + FRAME {
            return;
        }
        // libinput compares speeds, so scale the limits to the real interval.
        // It stops comparing after 30 ms; cap there to keep a lull harmless.
        let scale = (t - self.last_out).min(24 * MS) as f64 / (12 * MS) as f64;
        match self.pad {
            Pad::Primed(dx, dy) => {
                out.push(Out::Move { dx, dy });
                self.pad = Pad::Moving;
                self.last_step = PRIMER_MM / scale;
            }
            Pad::Moving => {
                let len = self.pending.0.hypot(self.pending.1);
                if len > 0.0 {
                    let max = (self.last_step + STEP_GROWTH_MM).min(STEP_MAX_MM) * scale;
                    let k = (max / len).min(1.0);
                    let step = (self.pending.0 * k, self.pending.1 * k);
                    self.pending = if k < 1.0 { (self.pending.0 - step.0, self.pending.1 - step.1) } else { (0.0, 0.0) };
                    out.push(Out::Move { dx: step.0, dy: step.1 });
                    self.last_step = len * k / scale;
                }
                if self.want_up && self.pending == (0.0, 0.0) {
                    out.push(Out::Up);
                    self.pad = Pad::Up;
                    self.want_up = false;
                }
            }
            Pad::Up | Pad::Landing(..) => unreachable!("handled above"),
        }
        self.last_out = t;
    }

    /// Put the virtual fingers down.
    fn begin(&mut self, moved: (f64, f64), why: String) {
        let len = moved.0.hypot(moved.1).max(1e-6);
        let primer = (moved.0 / len * PRIMER_MM, moved.1 / len * PRIMER_MM);
        self.notes.push(format!("scroll  {why}"));
        if self.pad != Pad::Up {
            // The previous scroll is still draining: carry on with it.
            self.want_up = false;
            return;
        }
        self.pad = Pad::Landing(primer.0, primer.1);
        self.pending = (0.0, 0.0);
    }

    fn finish(&mut self, why: &str) {
        self.axis = None;
        self.want_up = self.pad != Pad::Up;
        self.notes.push(format!("stop    {why}"));
    }

    /// Drop the scroll in progress and start afresh from the current position.
    fn stop(&mut self, t: Time, why: &str) {
        for f in &mut self.fingers {
            f.rest(t);
        }
        if self.axis.is_some() {
            self.pending = (0.0, 0.0);
            self.finish(why);
        }
    }

    fn settle_pauses(&mut self, t: Time) {
        for f in self.fingers.iter_mut().filter(|f| f.scrolling) {
            if t >= f.progress.2 + PAUSE {
                f.rest(t);
            }
        }
    }

    fn update_mouse_speed(&mut self, t: Time) {
        let dt = t.saturating_sub(self.mouse_speed.1) as f64 / 1e6;
        if dt > 0.0 {
            let k = 1.0 - (-dt / 0.05).exp();
            let now = self.mouse_travel / dt;
            self.mouse_speed = (self.mouse_speed.0 + (now - self.mouse_speed.0) * k, t);
            self.mouse_travel = 0.0;
        }
    }

    fn threshold(&self, x: f64) -> f64 {
        let base = self.cfg.threshold + self.cfg.motion_guard * self.mouse_speed.0;
        let edge = if x.abs() > EDGE_MM { EDGE_FACTOR } else { 1.0 };
        (base * edge).min(THRESHOLD_MAX.max(self.cfg.threshold))
    }
}

fn constrain(axis: Axis, d: (f64, f64)) -> (f64, f64) {
    match axis {
        Axis::Vertical => (0.0, d.1),
        Axis::Horizontal => (d.0, 0.0),
        Axis::Free => d,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Report interval of the mouse over Bluetooth.
    const REPORT: Time = 11 * MS;

    struct Bench {
        e: Engine,
        t: Time,
        out: Vec<(Time, Out)>,
    }

    impl Bench {
        /// At speed 1, so distances can be compared with the finger's.
        fn new() -> Self {
            Self::at_speed(1.0)
        }

        fn at_speed(speed: f64) -> Self {
            let cfg = Config { speed, ..Config::default() };
            Self { e: Engine::new(cfg), t: 10_000_000, out: Vec::new() }
        }

        /// Run the engine's own timers up to `until`, like the event loop does.
        fn wait(&mut self, until: Time) {
            loop {
                let mut o = Vec::new();
                self.e.poll(self.t, &mut o);
                self.out.extend(o.into_iter().map(|o| (self.t, o)));
                match self.e.deadline() {
                    Some(d) if d.max(self.t + 1) <= until => self.t = d.max(self.t + 1),
                    _ => break,
                }
            }
            self.t = until;
        }

        fn frame(&mut self, fingers: &[(i32, f64, f64)]) {
            let c: Vec<Contact> = fingers.iter().map(|&(id, x, y)| Contact { id, x, y }).collect();
            self.e.frame(self.t, &c);
            self.wait(self.t + REPORT);
        }

        /// Finger 1 moves from `from` by `by` in `n` reports.
        fn drag(&mut self, from: (f64, f64), by: (f64, f64), n: u32) {
            for i in 0..=n {
                let k = f64::from(i) / f64::from(n);
                self.frame(&[(1, from.0 + by.0 * k, from.1 + by.1 * k)]);
            }
        }

        /// A finger lands and stays long enough to have settled.
        fn land(&mut self, at: (f64, f64)) {
            self.drag(at, (0.0, 0.0), 5);
        }

        fn lift(&mut self) {
            self.frame(&[]);
            self.wait(self.t + 500 * MS);
        }

        fn downs(&self) -> usize {
            self.out.iter().filter(|o| o.1 == Out::Down).count()
        }

        /// Movement that reaches applications: everything but the primers.
        fn scrolled(&self) -> (f64, f64) {
            let (mut sum, mut primer) = ((0.0, 0.0), false);
            for (_, o) in &self.out {
                match *o {
                    Out::Down => primer = true,
                    Out::Move { .. } if primer => primer = false,
                    Out::Move { dx, dy } => sum = (sum.0 + dx, sum.1 + dy),
                    Out::Up => {}
                }
            }
            sum
        }

        /// What libinput 1.31 would hold against this output.
        fn assert_libinput_accepts(&self) {
            let (mut last, mut last_step, mut moved, mut down) = (0, 0.0, 0.0, false);
            for &(t, o) in &self.out {
                match o {
                    Out::Down => {
                        assert!(!down, "down twice");
                        (down, moved, last_step, last) = (true, 0.0, 0.0, t);
                    }
                    Out::Move { dx, dy } => {
                        assert!(down, "moved while up");
                        let dt = (t - last) as f64 / 12_000.0;
                        assert!(dt > 0.0, "two frames at once");
                        let step = dx.hypot(dy) / dt;
                        if dt <= 2.5 {
                            assert!(step <= 20.0 && step - last_step <= 7.0, "jump: {last_step:.1} -> {step:.1} mm");
                        }
                        (moved, last_step, last) = (moved + dx.hypot(dy), step, t);
                    }
                    Out::Up => {
                        assert!(down, "up twice");
                        assert!(moved > 1.5, "would be a tap: moved {moved:.2} mm");
                        down = false;
                    }
                }
            }
            assert!(!down, "fingers left on the virtual touchpad");
        }
    }

    #[test]
    fn a_drag_scrolls_as_far_as_the_finger_moved() {
        let mut b = Bench::new();
        b.land((0.0, 0.0));
        b.drag((0.0, 0.0), (0.5, 30.0), 40);
        b.lift();
        b.assert_libinput_accepts();
        assert_eq!(b.downs(), 1);
        let (x, y) = b.scrolled();
        assert_eq!(x, 0.0, "locked to vertical");
        assert!((28.0..=29.0).contains(&y), "{y}");
    }

    #[test]
    fn speed_changes_how_far_a_scroll_goes_but_not_when_it_starts() {
        let run = |speed| {
            let mut b = Bench::at_speed(speed);
            b.land((0.0, 0.0));
            b.drag((0.0, 0.0), (0.0, 30.0), 40);
            b.lift();
            b.assert_libinput_accepts();
            let start = b.out.iter().find(|o| o.1 == Out::Down).unwrap().0;
            (start, b.scrolled().1)
        };
        let (start, full) = run(1.0);
        for speed in [0.4, 0.7, 1.5] {
            let (s, far) = run(speed);
            assert_eq!(s, start);
            assert!((far - full * speed).abs() < 0.1, "{speed}: {far} of {full}");
        }
    }

    #[test]
    fn sideways_scrolls_sideways() {
        let mut b = Bench::new();
        b.land((-10.0, 0.0));
        b.drag((-10.0, 0.0), (20.0, 2.0), 30);
        b.lift();
        b.assert_libinput_accepts();
        let (x, y) = b.scrolled();
        assert!(x > 17.0 && y == 0.0, "{x} {y}");
    }

    #[test]
    fn a_resting_finger_does_not_scroll() {
        let mut b = Bench::new();
        // Jitter of 0.4 mm on top of a drift of 1 mm/s, for 10 s.
        for i in 0..900 {
            let jitter = if i % 2 == 0 { 0.2 } else { -0.2 };
            b.frame(&[(1, jitter, f64::from(i) * 0.011 + jitter)]);
        }
        assert_eq!(b.downs(), 0);
    }

    #[test]
    fn a_finger_dragged_along_by_the_moving_mouse_does_not_scroll() {
        let slip = |mouse: i32| {
            let mut b = Bench::new();
            b.land((0.0, 0.0));
            for i in 0..=20 {
                b.e.mouse_moved(mouse, 0);
                b.frame(&[(1, 0.0, f64::from(i) * 0.15)]);
            }
            b.downs()
        };
        assert_eq!(slip(112), 0, "3 mm slip while the mouse moves at 200 mm/s");
        assert_eq!(slip(0), 1, "the same movement on a still mouse is a scroll");
    }

    #[test]
    fn resting_fingers_do_not_slow_the_scrolling_one() {
        let mut b = Bench::new();
        for i in 0..=45 {
            let y = f64::from((i - 5).max(0)) * 0.75;
            b.frame(&[(1, -8.0, y), (2, 9.0, 5.0), (3, 20.0, 40.0)]);
        }
        b.lift();
        b.assert_libinput_accepts();
        assert!(b.scrolled().1 > 28.0, "{:?}", b.scrolled());
    }

    #[test]
    fn two_fingers_together_scroll_like_one() {
        let mut b = Bench::new();
        for i in 0..=45 {
            let y = f64::from((i - 5).max(0)) * 0.75;
            b.frame(&[(1, -8.0, y), (2, 9.0, y)]);
        }
        b.lift();
        b.assert_libinput_accepts();
        let y = b.scrolled().1;
        assert!((28.0..=30.0).contains(&y), "{y}");
    }

    #[test]
    fn the_shortest_scroll_is_never_a_tap() {
        // Lift at every possible moment around the start.
        for n in 1..12 {
            let mut b = Bench::new();
            b.land((0.0, 0.0));
            b.drag((0.0, 0.0), (0.0, 0.3 * f64::from(n)), n);
            b.lift();
            b.assert_libinput_accepts();
        }
    }

    #[test]
    fn a_click_is_not_a_scroll() {
        let mut b = Bench::new();
        b.land((0.0, 0.0));
        b.drag((0.0, 0.0), (0.0, 10.0), 10);
        b.e.button(b.t, true);
        let before = b.scrolled().1;
        b.drag((0.0, 10.0), (0.0, 10.0), 10); // dragging a window
        b.e.button(b.t, false);
        b.lift();
        b.assert_libinput_accepts();
        assert_eq!(b.downs(), 1);
        assert!(b.scrolled().1 - before < 1.0);
    }

    #[test]
    fn a_rolling_landing_does_not_scroll_backwards() {
        let mut b = Bench::new();
        for y in [0.0, 0.2, 0.9, 1.6, 1.7] {
            b.frame(&[(1, 0.0, y)]);
        }
        b.drag((0.0, 1.7), (0.0, -20.0), 20);
        b.lift();
        b.assert_libinput_accepts();
        let back = b.out.iter().any(|o| matches!(o.1, Out::Move { dy, .. } if dy > 0.0));
        assert!(!back && b.scrolled().1 < -17.0, "{:?}", b.scrolled());
    }

    #[test]
    fn a_pause_ends_the_scroll_and_it_can_resume() {
        let mut b = Bench::new();
        b.land((0.0, 0.0));
        b.drag((0.0, 0.0), (0.0, 10.0), 15);
        b.wait(b.t + 1_000 * MS); // silent kernel: the finger does not move
        assert_eq!(b.out.last().unwrap().1, Out::Up);
        b.drag((0.0, 10.0), (0.0, 10.0), 15);
        b.lift();
        b.assert_libinput_accepts();
        assert_eq!(b.downs(), 2);
    }

    #[test]
    fn hard_flicks_and_bunched_reports_are_not_glitches() {
        for bunch in [1, 2, 3, 5] {
            for (n, len) in [(5, 45.0), (8, 60.0), (20, 60.0)] {
                let mut b = Bench::new();
                b.land((0.0, -30.0));
                for i in 1..=n {
                    let y = -30.0 + len * f64::from(i) / f64::from(n);
                    b.e.frame(b.t, &[Contact { id: 1, x: 0.0, y }]);
                    // `bunch` reports arrive 1 ms apart, then a gap.
                    let gap = if i % bunch == 0 { REPORT * bunch as Time } else { MS };
                    b.wait(b.t + gap);
                }
                b.lift();
                b.assert_libinput_accepts();
                let lost = len - b.scrolled().1;
                assert!(lost < len / f64::from(n) + 2.0, "bunch {bunch}, {n} reports: lost {lost:.1} of {len} mm");
            }
        }
    }

    #[test]
    fn a_slow_scroll_moves_in_small_even_steps() {
        let mut b = Bench::new();
        b.land((0.0, 0.0));
        b.drag((0.0, 0.0), (0.0, 20.0), 180); // 10 mm/s
        b.lift();
        b.assert_libinput_accepts();
        assert_eq!(b.downs(), 1);
        let steps: Vec<f64> = b.out.iter().filter_map(|o| match o.1 { Out::Move { dy, .. } => Some(dy), _ => None }).skip(1).collect();
        assert!(steps.len() > 150);
        assert!(steps.iter().skip(1).all(|&s| s < 0.25), "{steps:?}");
    }
}
