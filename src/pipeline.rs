//! The whole program without its devices: reports go in, actions come out. The
//! live mouse, recordings and tests all take this same path.

use crate::click::{Button, Clicks};
use crate::gesture::{Gesture, Gestures};
use crate::hand::{Report, Time};
use crate::pad::{Out, Pad};
use crate::switcher::{Key, Switcher};

#[derive(Debug, Clone)]
pub struct Config {
    /// Scroll distance per finger distance.
    pub speed: f64,
    /// Finger movement that starts a scroll, in mm.
    pub threshold: f64,
    /// Whether three fingers make a middle click.
    pub middle_click: bool,
    /// Whether swipes switch windows.
    pub swipes: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { speed: 0.7, threshold: 1.2, middle_click: true, swipes: true }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Pointer movement, in mouse counts.
    Pointer(i32, i32),
    Button(Button, bool),
    Pad(Out),
    Key(Key, bool),
    /// A scroll or swipe; for people to read.
    Note(Gesture),
}

pub struct Pipeline {
    clicks: Clicks,
    gestures: Gestures,
    pad: Pad,
    switcher: Switcher,
}

impl Pipeline {
    pub fn new(cfg: &Config) -> Self {
        Self { clicks: Clicks::new(cfg.middle_click), gestures: Gestures::new(cfg.threshold, cfg.swipes), pad: Pad::new(cfg.speed), switcher: Switcher::default() }
    }

    pub fn report(&mut self, r: &Report, out: &mut Vec<Action>) {
        if r.moved != (0, 0) {
            out.push(Action::Pointer(r.moved.0, r.moved.1));
        }
        if r.clicked {
            // Not with Alt still down.
            self.switcher.close(|k, down| out.push(Action::Key(k, down)));
        }
        out.extend(self.clicks.report(r).map(|(b, down)| Action::Button(b, down)));
        let Self { gestures, pad, switcher, .. } = self;
        gestures.report(r, |g| pass_on(g, r.time, pad, switcher, out));
    }

    /// Next instant at which `tick` has something to do.
    pub fn deadline(&self) -> Option<Time> {
        [self.gestures.deadline(), self.pad.deadline(), self.switcher.deadline()].into_iter().flatten().min()
    }

    pub fn tick(&mut self, t: Time, out: &mut Vec<Action>) {
        let Self { gestures, pad, switcher, .. } = self;
        gestures.tick(t, |g| pass_on(g, t, pad, switcher, out));
        pad.tick(t, |o| out.push(Action::Pad(o)));
        switcher.tick(t, |k, down| out.push(Action::Key(k, down)));
    }
}

fn pass_on(g: Gesture, t: Time, pad: &mut Pad, switcher: &mut Switcher, out: &mut Vec<Action>) {
    pad.gesture(&g);
    switcher.gesture(&g, t, |k, down| out.push(Action::Key(k, down)));
    if !matches!(g, Gesture::By(..) | Gesture::SwipeBegins | Gesture::SwipeOver) {
        out.push(Action::Note(g));
    }
}

/// Runs reports through `Pipeline` with the timing of the live event loop.
pub fn simulate(reports: &[Report], cfg: &Config, mut each: impl FnMut(Time, Action)) {
    let mut pipeline = Pipeline::new(cfg);
    let mut out = Vec::new();
    let mut rest = reports.iter().peekable();
    let Some(mut t) = rest.peek().map(|r| r.time) else { return };
    loop {
        while let Some(r) = rest.next_if(|r| r.time <= t) {
            pipeline.report(r, &mut out);
        }
        pipeline.tick(t, &mut out);
        out.drain(..).for_each(|a| each(t, a));
        let next = rest.peek().map(|r| r.time);
        let Some(at) = [pipeline.deadline(), next].into_iter().flatten().min() else { return };
        t = at.max(t + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hand::{Finger, MS};

    /// Report interval of the mouse over Bluetooth.
    const REPORT: Time = 11 * MS;

    /// Writes down what a hand does, then runs it.
    struct Bench {
        cfg: Config,
        t: Time,
        reports: Vec<Report>,
    }

    impl Bench {
        /// At speed 1, so distances can be compared with the finger's.
        fn new() -> Self {
            Self { cfg: Config { speed: 1.0, ..Config::default() }, t: 10_000 * MS, reports: Vec::new() }
        }

        fn frame(&mut self, fingers: &[(i32, f64, f64)]) {
            self.report(fingers, false);
            self.t += REPORT;
        }

        fn report(&mut self, fingers: &[(i32, f64, f64)], clicked: bool) {
            let fingers = fingers.iter().map(|&(id, x, y)| Finger { id, x, y, length: 5.0 }).collect();
            self.reports.push(Report { time: self.t, clicked, fingers, ..Report::default() });
        }

        /// Finger 1 moves from `from` by `by` in `n` reports.
        fn drag(&mut self, from: (f64, f64), by: (f64, f64), n: u32) {
            for i in 0..=n {
                let k = f64::from(i) / f64::from(n);
                self.frame(&[(1, from.0 + by.0 * k, from.1 + by.1 * k)]);
            }
        }

        fn lift(mut self) -> Ran {
            self.frame(&[]);
            self.run()
        }

        fn run(self) -> Ran {
            let mut out = Vec::new();
            simulate(&self.reports, &self.cfg, |t, a| if let Action::Pad(o) = a { out.push((t, o)) });
            let ran = Ran(out);
            ran.assert_libinput_accepts();
            ran
        }
    }

    /// What the virtual touchpad did.
    struct Ran(Vec<(Time, Out)>);

    impl Ran {
        fn scrolls(&self) -> usize {
            self.0.iter().filter(|o| o.1 == Out::Down).count()
        }

        /// Movement that reaches applications: everything but the primers.
        fn moves(&self) -> Vec<(f64, f64)> {
            let (mut moves, mut primer) = (Vec::new(), false);
            for (_, o) in &self.0 {
                match *o {
                    Out::Down => primer = true,
                    Out::Move { .. } if primer => primer = false,
                    Out::Move { dx, dy } => moves.push((dx, dy)),
                    Out::Up => {}
                }
            }
            moves
        }

        fn distance(&self) -> (f64, f64) {
            self.moves().iter().fold((0.0, 0.0), |s, d| (s.0 + d.0, s.1 + d.1))
        }

        /// What libinput 1.31 would hold against this output.
        fn assert_libinput_accepts(&self) {
            let (mut last, mut last_step, mut moved, mut down) = (0, 0.0, 0.0, false);
            for &(t, o) in &self.0 {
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
        b.drag((0.0, 0.0), (0.5, 30.0), 40);
        let r = b.lift();
        assert_eq!((r.scrolls(), r.distance().0), (1, 0.0), "locked to vertical");
        assert!((28.0..=29.0).contains(&r.distance().1), "{:?}", r.distance());
        let mut b = Bench::new();
        b.drag((-10.0, 0.0), (20.0, 2.0), 30);
        let (x, y) = b.lift().distance();
        assert!(x > 17.0 && y == 0.0, "{x} {y}");
    }

    #[test]
    fn a_crooked_start_does_not_make_a_straight_scroll_crooked() {
        let mut b = Bench::new();
        b.drag((0.0, 0.0), (1.5, 1.5), 3);
        b.drag((1.5, 1.5), (3.0, 30.0), 30);
        let (x, y) = b.lift().distance();
        assert!(x < 1.0 && y > 28.0, "{x} {y}");
        let mut b = Bench::new();
        b.drag((0.0, 0.0), (15.0, 15.0), 30);
        let (x, y) = b.lift().distance();
        assert!(x > 13.0 && y > 13.0, "diagonal scrolls stay possible: {x} {y}");
    }

    #[test]
    fn speed_changes_how_far_a_scroll_goes_but_not_when_it_starts() {
        let run = |speed| {
            let mut b = Bench::new();
            b.cfg.speed = speed;
            b.drag((0.0, 0.0), (0.0, 30.0), 40);
            let r = b.lift();
            (r.0[0].0, r.distance().1)
        };
        let (start, full) = run(1.0);
        for speed in [0.4, 0.7, 1.5] {
            let (s, far) = run(speed);
            assert_eq!(s, start);
            assert!((far - full * speed).abs() < 0.1, "{speed}: {far} of {full}");
        }
    }

    #[test]
    fn a_resting_finger_does_not_scroll() {
        let mut b = Bench::new();
        // Jitter of 0.4 mm on top of a drift of 1 mm/s, for 10 s.
        for i in 0..900 {
            let jitter = if i % 2 == 0 { 0.2 } else { -0.2 };
            b.frame(&[(1, jitter, f64::from(i) * 0.011 + jitter)]);
        }
        assert_eq!(b.lift().scrolls(), 0);
    }

    #[test]
    fn a_finger_at_the_edge_does_not_start_a_scroll_but_can_end_up_there() {
        let mut b = Bench::new();
        b.drag((24.0, -17.0), (0.0, 10.0), 15);
        assert_eq!(b.lift().scrolls(), 0);
        let mut b = Bench::new();
        b.drag((0.0, 0.0), (25.0, 0.0), 25);
        let r = b.lift();
        assert!(r.scrolls() == 1 && r.distance().0 > 22.0, "{:?}", r.distance());
    }

    #[test]
    fn several_fingers_scroll_like_one_and_resting_ones_do_not_matter() {
        let y = |i: i32| f64::from((i - 5).max(0)) * 0.75;
        for others in [vec![], vec![(2, 9.0, 5.0), (3, 20.0, 40.0)]] {
            let mut b = Bench::new();
            for i in 0..=45 {
                let mut fingers = vec![(1, -8.0, y(i))];
                fingers.extend(if others.is_empty() { vec![(2, 9.0, y(i))] } else { others.clone() });
                b.frame(&fingers);
            }
            let far = b.lift().distance().1;
            assert!((28.0..=30.0).contains(&far), "{far}");
        }
    }

    #[test]
    fn the_shortest_scroll_is_never_a_tap() {
        // Lift at every possible moment around the start.
        for n in 1..12 {
            let mut b = Bench::new();
            b.drag((0.0, 0.0), (0.0, 0.3 * f64::from(n)), n);
            b.lift();
        }
    }

    #[test]
    fn a_click_ends_the_scroll_and_nothing_scrolls_during_it() {
        let mut b = Bench::new();
        b.drag((0.0, 0.0), (0.0, 10.0), 10);
        let clicked = b.t;
        for i in 0..20 {
            b.report(&[(1, 0.0, 10.0 + f64::from(i))], true);
            b.t += REPORT;
        }
        b.frame(&[(1, 0.0, 29.0)]);
        let r = b.lift();
        assert_eq!(r.scrolls(), 1);
        assert!(!r.0.iter().any(|&(t, o)| t >= clicked && matches!(o, Out::Move { .. })));
    }

    #[test]
    fn holding_the_button_to_select_text_can_scroll() {
        // One finger holds the button, that finger or the other one scrolls.
        for other in [false, true] {
            let mut b = Bench::new();
            let mut at = |y: f64, clicked, n| for i in 0..n {
                let y = y + if y > 0.0 { f64::from(i) } else { 0.0 };
                let fingers = if other { [(1, -12.0, 0.0), (2, 10.0, y)] } else { [(1, -12.0, y), (2, 10.0, 0.0)] };
                b.report(&fingers, clicked);
                b.t += REPORT;
            };
            at(0.0, false, 5);
            at(0.0, true, 8); // double-click ...
            at(0.0, false, 8);
            at(0.0, true, 40); // ... and hold
            at(1.0, true, 25);
            at(26.0, false, 1);
            let r = b.lift();
            assert_eq!(r.scrolls(), 1);
            assert!(r.distance().1 > 20.0, "{:?}", r.distance());
        }
    }

    #[test]
    fn a_double_click_can_be_followed_by_a_scroll_at_once() {
        let mut b = Bench::new();
        for i in 0..32 {
            b.report(&[(1, -12.0, 0.0)], i / 8 % 2 == 1);
            b.t += REPORT;
        }
        b.drag((-12.0, 0.0), (0.0, 20.0), 20);
        let r = b.lift();
        assert!(r.scrolls() == 1 && r.distance().1 > 17.0, "{:?}", r.distance());
    }

    #[test]
    fn a_pause_ends_the_scroll_and_it_can_resume() {
        let mut b = Bench::new();
        b.drag((0.0, 0.0), (0.0, 10.0), 15);
        b.t += 1_000 * MS; // silent kernel: the finger does not move
        let resumed = b.t;
        b.drag((0.0, 10.0), (0.0, 10.0), 15);
        let r = b.lift();
        assert_eq!(r.scrolls(), 2);
        assert!(r.0.iter().any(|&(t, o)| o == Out::Up && t < resumed));
    }

    #[test]
    fn hard_flicks_and_bunched_reports_are_not_glitches() {
        for bunch in [1, 2, 3, 5] {
            for (n, len) in [(5, 45.0), (8, 60.0), (20, 60.0)] {
                let mut b = Bench::new();
                b.frame(&[(1, 0.0, -30.0)]);
                for i in 1..=n {
                    b.report(&[(1, 0.0, -30.0 + len * f64::from(i) / f64::from(n))], false);
                    // `bunch` reports arrive 1 ms apart, then a gap.
                    b.t += if i % bunch == 0 { REPORT * bunch as Time } else { MS };
                }
                let lost = len - b.lift().distance().1;
                assert!(lost < len / f64::from(n) + 2.0, "bunch {bunch}, {n} reports: lost {lost:.1} of {len} mm");
            }
        }
    }

    #[test]
    fn a_slow_scroll_moves_in_small_even_steps() {
        let mut b = Bench::new();
        b.drag((0.0, 0.0), (0.0, 20.0), 180); // 10 mm/s
        let r = b.lift();
        assert_eq!(r.scrolls(), 1);
        assert!(r.moves().len() > 150 && r.moves().iter().skip(1).all(|m| m.1 < 0.25), "{:?}", r.moves());
    }

    /// Two resting fingers; both or only the first one go `by` mm sideways.
    fn sideways(b: &mut Bench, by: f64, both: bool) {
        for i in 0..=25 {
            let x = by * f64::from(i) / 25.0;
            // The second finger starts a little later and goes half as far.
            let second = if both { by.signum() * (x.abs() - 2.0).max(0.0) / 2.0 } else { 0.0 };
            b.frame(&[(1, x, -20.0), (2, 24.0 + second, -20.0)]);
        }
        b.frame(&[]);
    }

    /// Everything that is not the pointer: keys as letters, down in capitals.
    fn keys(b: Bench) -> (String, usize) {
        let (mut keys, mut scrolls) = (String::new(), 0);
        simulate(&b.reports, &b.cfg, |_, a| match a {
            Action::Key(k, down) => {
                let c = match k { Key::Alt => 'a', Key::Shift => 's', Key::Tab => 't' };
                keys.push(if down { c.to_ascii_uppercase() } else { c });
            }
            Action::Button(_, down) => keys.push(if down { '(' } else { ')' }),
            Action::Pad(Out::Down) => scrolls += 1,
            _ => {}
        });
        (keys, scrolls)
    }

    #[test]
    fn two_fingers_sideways_switch_windows_and_do_not_scroll() {
        for (by, expected) in [(20.0, "ATta"), (-20.0, "ASTtsa")] {
            let mut b = Bench::new();
            sideways(&mut b, by, true);
            assert_eq!(keys(b), (expected.into(), 0));
        }
        // One finger scrolls; a short movement of both does nothing.
        for (by, both, scrolls) in [(20.0, false, 1), (7.0, true, 0)] {
            let mut b = Bench::new();
            sideways(&mut b, by, both);
            assert_eq!(keys(b), (String::new(), scrolls));
        }
        let mut b = Bench::new();
        b.cfg.swipes = false;
        sideways(&mut b, 20.0, true);
        assert_eq!(keys(b), (String::new(), 1), "turned off");
    }

    #[test]
    fn quick_swipes_go_through_the_windows_and_slow_ones_start_again() {
        for (pause, expected) in [(300, "ATtTtSTtsa"), (1000, "ATtaATtaASTtsa")] {
            let mut b = Bench::new();
            for by in [20.0, 20.0, -20.0] {
                sideways(&mut b, by, true);
                b.t += pause * MS;
            }
            assert_eq!(keys(b).0, expected);
        }
    }

    #[test]
    fn a_click_chooses_the_window_first() {
        let mut b = Bench::new();
        sideways(&mut b, 20.0, true);
        b.report(&[(1, 0.0, -20.0)], true);
        b.t += REPORT;
        b.frame(&[]);
        assert_eq!(keys(b).0, "ATta()", "Alt is up before the click");
    }

    #[test]
    fn movement_and_clicks_pass_through_in_order() {
        let mut b = Bench::new();
        for clicked in [false, true, false] {
            b.report(&[(1, -14.0, -18.0)], clicked);
            b.reports.last_mut().unwrap().moved = (5, -3);
            b.t += REPORT;
        }
        let mut out = Vec::new();
        simulate(&b.reports, &b.cfg, |_, a| out.push(a));
        let moved = Action::Pointer(5, -3);
        assert_eq!(out, [moved.clone(), moved.clone(), Action::Button(Button::Left, true), moved, Action::Button(Button::Left, false)]);
    }
}
