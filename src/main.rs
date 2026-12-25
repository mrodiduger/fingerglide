//! Prototype: turns finger movement on a Magic Mouse into touchpad scrolling.

mod device;
mod engine;

use device::*;
use engine::{Config, Engine, Out};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

const HELP: &str = "\
glidemouse: touchpad-style scrolling for the Magic Mouse (prototype)

  glidemouse run [options]     scroll until Ctrl+C
  glidemouse replay FILE       show what a recording would do; touches nothing
  glidemouse check             test access and create the virtual devices briefly

Options for run and replay:
  --speed N         scroll distance per finger distance (default 0.7)
  --threshold N     mm a finger must move to start scrolling (default 1.2)
  --motion-guard N  extra mm needed per mm/s of mouse movement (default 0.02)
  --middle-click W  what makes a middle click: two-finger (a click with one
                    finger on the left and one on the right, like pressing
                    both buttons; default), fresh (one finger that has just
                    touched down in the centre), always (any click in the
                    centre, like the kernel driver), never
  --verbose         print why each scroll starts and stops
  --record FILE     run only: save mouse and finger movement for tuning";

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum MiddleClick {
    TwoFinger,
    Fresh,
    Always,
    Never,
}

struct Args {
    cfg: Config,
    middle_click: MiddleClick,
    verbose: bool,
    record: Option<String>,
    file: Option<String>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args { cfg: Config::default(), middle_click: MiddleClick::TwoFinger, verbose: false, record: None, file: None };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or(format!("{arg} needs a value"));
        let mut number = |lo: f64, hi: f64| -> Result<f64, String> {
            let v = value()?;
            v.parse().ok().filter(|n| (lo..=hi).contains(n)).ok_or(format!("{arg}: expected {lo} to {hi}, got {v}"))
        };
        match arg.as_str() {
            "--speed" => a.cfg.speed = number(0.1, 5.0)?,
            "--threshold" => a.cfg.threshold = number(0.2, 10.0)?,
            "--motion-guard" => a.cfg.motion_guard = number(0.0, 1.0)?,
            "--middle-click" => a.middle_click = match value()?.as_str() {
                "two-finger" => MiddleClick::TwoFinger,
                "fresh" => MiddleClick::Fresh,
                "always" => MiddleClick::Always,
                "never" => MiddleClick::Never,
                v => return Err(format!("{arg}: expected two-finger, fresh, always or never, got {v}")),
            },
            "--verbose" => a.verbose = true,
            "--record" => a.record = Some(value()?.clone()),
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => a.file = Some(s.to_string()),
        }
    }
    Ok(a)
}

/// When both fingers click, the contact of the right one grows to 7 or 8 mm.
/// While it only rests there and the left one clicks, it stays below 6.4 mm.
const FIRM: i32 = 680; // in 0.01 mm
/// Sometimes it is only this long at first and grows during the click, so
/// hold the click back for a moment to see.
const MAYBE_FIRM: i32 = 480;
const DECIDE: u64 = 60_000;
/// A click this soon after a left click belongs to it: in quick clicking the
/// right finger bounces on the mouse, and a middle click would paste.
const REPEAT: u64 = 450_000;

/// Turns mouse events into engine calls; shared by `run` and `replay`.
struct Input {
    touches: Touches,
    touched: bool,
    /// The mouse has a single button and the kernel driver names it after the
    /// finger position. A finger resting anywhere in the 15 mm around the
    /// centre line makes it the middle button, which closes tabs and pastes.
    /// This decides what is a middle click instead; the driver's other
    /// middle clicks become left clicks.
    middle_click: MiddleClick,
    /// The driver's button that is down and what it was sent as, so that the
    /// release matches the press.
    held: (u16, u16),
    /// A press that is not sent yet: the driver's button and when.
    undecided: Option<(u16, u64)>,
    /// When the last click started that was not a middle click.
    other_click: Option<u64>,
    /// Pointer and button events of the current report.
    pass: Vec<(u16, u16, i32)>,
}

impl Input {
    fn new(middle_click: MiddleClick) -> Self {
        Self { touches: Touches::default(), touched: false, middle_click, held: (0, 0), undecided: None, other_click: None, pass: Vec::new() }
    }

    fn press(&mut self, code: u16, t: u64, middle: bool) {
        let sent = match code {
            _ if middle => BTN_MIDDLE,
            BTN_MIDDLE => BTN_LEFT,
            code => code,
        };
        if !middle {
            self.other_click = Some(t);
        }
        self.undecided = None;
        self.held = (code, sent);
        self.pass.push((EV_KEY, sent, 1));
    }

    /// Decides a press that waits for the right finger, if that is possible at `t`.
    fn decide(&mut self, t: u64) {
        let Some((code, since)) = self.undecided else { return };
        let firm = self.touches.right_beside_left().unwrap_or(0);
        if firm >= FIRM {
            self.press(code, since, true);
        } else if firm < MAYBE_FIRM || t >= since + DECIDE {
            self.press(code, since, false);
        }
    }

    /// When to call `decide` even if the mouse stays silent.
    fn deadline(&self) -> Option<u64> {
        self.undecided.map(|(_, since)| since + DECIDE)
    }

    /// Returns true when a report is complete and `pass` can be sent on.
    fn feed(&mut self, e: &Event, engine: &mut Engine) -> bool {
        match e.kind {
            EV_ABS => self.touched |= self.touches.feed(e),
            EV_REL if e.code == REL_X || e.code == REL_Y => {
                let (dx, dy) = if e.code == REL_X { (e.value, 0) } else { (0, e.value) };
                engine.mouse_moved(dx, dy);
                self.pass.push((e.kind, e.code, e.value));
            }
            // The remaining REL events are the driver's own scroll steps,
            // which this program replaces.
            EV_KEY if e.value != 2 => {
                engine.button(e.time, e.value == 1);
                if e.value == 1 {
                    match self.middle_click {
                        MiddleClick::TwoFinger if self.other_click.is_none_or(|t| e.time >= t + REPEAT) => {
                            // Decided at the end of the report. The driver
                            // calls this left, middle or right, depending on
                            // how firmly each finger presses.
                            self.undecided = Some((e.code, e.time));
                        }
                        MiddleClick::TwoFinger | MiddleClick::Never => self.press(e.code, e.time, false),
                        MiddleClick::Fresh => {
                            let middle = e.code == BTN_MIDDLE && self.touches.fresh_in_centre(e.time);
                            self.press(e.code, e.time, middle);
                        }
                        MiddleClick::Always => self.press(e.code, e.time, e.code == BTN_MIDDLE),
                    }
                } else {
                    if self.undecided.is_some() {
                        self.decide(u64::MAX);
                        // Press and release need a report each.
                        self.pass.push((EV_SYN, SYN_REPORT, 0));
                    }
                    let code = if e.code == self.held.0 { self.held.1 } else { e.code };
                    self.pass.push((e.kind, code, 0));
                }
            }
            EV_SYN if e.code == SYN_REPORT => {
                if std::mem::take(&mut self.touched) {
                    self.touches.end_report();
                    engine.frame(e.time, &self.touches.contacts());
                }
                self.decide(e.time);
                return true;
            }
            _ => {}
        }
        false
    }
}

fn now() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` is a valid timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

fn explain(path: &Path, e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::PermissionDenied {
        format!("No permission to read the mouse. Allow it until the mouse reconnects with:\n\n  sudo setfacl -m u:${{USER}}:r {}\n", path.display())
    } else {
        format!("{}: {e}", path.display())
    }
}

fn open_mouse() -> Result<Mouse, String> {
    let path = find_mouse().ok_or("No Magic Mouse with touch data found. Is it switched on and connected over Bluetooth?")?;
    let mouse = Mouse::open(&path).map_err(|e| explain(&path, &e))?;
    println!("mouse: {}", path.display());
    Ok(mouse)
}

fn virtual_devices() -> Result<(VirtualMouse, VirtualTouchpad), String> {
    let e = |e: io::Error| format!("Could not create a virtual device through /dev/uinput: {e}");
    Ok((VirtualMouse::new().map_err(e)?, VirtualTouchpad::new().map_err(e)?))
}

fn run(args: Args) -> Result<(), String> {
    let mut mouse = open_mouse()?;
    let (mut pointer, mut pad) = virtual_devices()?;
    let mut record = match &args.record {
        Some(p) => Some(BufWriter::new(File::create(p).map_err(|e| format!("{p}: {e}"))?)),
        None => None,
    };
    for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic. A signal always ends poll().
        unsafe { libc::signal(s, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    // Give the desktop a moment to pick up the new devices, and never take
    // the mouse away in the middle of a click.
    std::thread::sleep(std::time::Duration::from_millis(500));
    while !mouse.held_buttons().map_err(|e| e.to_string())?.is_empty() && !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    mouse.grab().map_err(|e| format!("Could not take over the mouse ({e}). Is another Magic Mouse tool running?"))?;
    println!("running, Ctrl+C to stop");

    let result = event_loop(&args, &mut mouse, &mut pointer, &mut pad, &mut record);
    if let Some(r) = &mut record {
        r.flush().map_err(|e| format!("recording: {e}"))?;
    }
    match result {
        Err(e) if e.raw_os_error() == Some(libc::ENODEV) => Err("The mouse disconnected. Reconnect it, allow access again and restart.".into()),
        Err(e) => Err(e.to_string()),
        Ok(()) => {
            println!("\nstopped, the mouse is back to normal");
            Ok(())
        }
    }
}

fn event_loop(
    args: &Args, mouse: &mut Mouse, pointer: &mut VirtualMouse, pad: &mut VirtualTouchpad,
    record: &mut Option<BufWriter<File>>,
) -> io::Result<()> {
    let mut engine = Engine::new(args.cfg.clone());
    let mut input = Input::new(args.middle_click);
    let (mut events, mut out, mut dropped) = (Vec::new(), Vec::new(), false);
    let mut held: Vec<u16> = Vec::new();
    // Discard what arrived before the grab, then start from the current state.
    mouse.read(&mut events)?;
    events.clear();
    events.extend(mouse.touch_state(now())?);
    events.push(Event { time: now(), kind: EV_SYN, code: SYN_REPORT, value: 0 });

    while !STOP.load(Ordering::Relaxed) {
        let mut i = 0;
        while i < events.len() {
            let e = events[i];
            i += 1;
            if e.kind == EV_SYN && e.code == SYN_DROPPED {
                dropped = true;
                input.pass.clear();
                continue;
            }
            if dropped {
                // The kernel lost events: skip to the end of the report, then
                // ask for the state instead of guessing it.
                if e.kind == EV_SYN && e.code == SYN_REPORT {
                    dropped = false;
                    events.truncate(0);
                    i = 0;
                    events.extend(mouse.touch_state(e.time)?);
                    let real = mouse.held_buttons()?;
                    let key = |code, value| Event { time: e.time, kind: EV_KEY, code, value };
                    events.extend(held.iter().filter(|c| !real.contains(c)).map(|&c| key(c, 0)));
                    events.extend(real.iter().filter(|c| !held.contains(c)).map(|&c| key(c, 1)));
                    events.push(e);
                }
                continue;
            }
            if let Some(r) = record {
                writeln!(r, "{} {} {} {}", e.time, e.kind, e.code, e.value)?;
            }
            if e.kind == EV_KEY {
                held.retain(|&c| c != e.code);
                if e.value == 1 {
                    held.push(e.code);
                }
            }
            if input.feed(&e, &mut engine) && !input.pass.is_empty() {
                pointer.send(&input.pass)?;
                input.pass.clear();
            }
        }
        events.clear();
        input.decide(now());
        if !input.pass.is_empty() {
            pointer.send(&input.pass)?;
            input.pass.clear();
        }

        engine.poll(now(), &mut out);
        for o in out.drain(..) {
            pad.send(o)?;
        }
        for n in engine.notes.drain(..) {
            if args.verbose {
                println!("{n}");
            }
        }

        let deadline = engine.deadline().into_iter().chain(input.deadline()).min();
        let timeout = deadline.map_or(1000, |d| d.saturating_sub(now()).div_ceil(1000).min(1000)) as libc::c_int;
        let mut p = libc::pollfd { fd: mouse.fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, timeout) } > 0 {
            mouse.read(&mut events)?;
        }
    }
    Ok(())
}

fn button_name(code: u16) -> &'static str {
    match code {
        BTN_LEFT => "left",
        BTN_RIGHT => "right",
        BTN_MIDDLE => "middle",
        _ => "other",
    }
}

/// Feed a recording through the engine on its own clock.
fn simulate(
    events: &[Event], cfg: Config, input: &mut Input,
    mut each: impl FnMut(u64, Out), mut note: impl FnMut(u64, &str),
) {
    let mut engine = Engine::new(cfg);
    let mut out = Vec::new();
    let mut i = 0;
    let end = events.last().map_or(0, |e| e.time) + 2_000_000;
    let mut t = events.first().map_or(0, |e| e.time);
    while t < end {
        while i < events.len() && events[i].time <= t {
            input.feed(&events[i], &mut engine);
            i += 1;
        }
        input.decide(t);
        for (kind, code, value) in input.pass.drain(..) {
            if kind == EV_KEY && value == 1 {
                note(t, &format!("click   {}", button_name(code)));
            }
        }
        engine.poll(t, &mut out);
        out.drain(..).for_each(|o| each(t, o));
        engine.notes.drain(..).for_each(|n| note(t, &n));
        let next = events.get(i).map(|e| e.time);
        let Some(at) = [engine.deadline(), input.deadline(), next].into_iter().flatten().min() else { break };
        t = at.max(t + 1);
    }
}

fn parse_recording(text: &str) -> Result<Vec<Event>, String> {
    text.lines().enumerate().map(|(n, l)| {
        let mut w = l.split(' ');
        let mut next = || w.next().and_then(|s| s.parse::<i64>().ok()).ok_or(format!("line {}: not a recording", n + 1));
        Ok(Event { time: next()? as u64, kind: next()? as u16, code: next()? as u16, value: next()? as i32 })
    }).collect()
}

fn replay(args: Args) -> Result<(), String> {
    let path = args.file.ok_or("replay needs a FILE")?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    let events = parse_recording(&text)?;
    let t0 = events.first().map_or(0, |e| e.time);
    let secs = |t: u64| (t - t0) as f64 / 1e6;
    let (mut frames, mut total, mut downs) = (0, (0.0, 0.0), 0);
    simulate(&events, args.cfg, &mut Input::new(args.middle_click), |_, o| match o {
        Out::Down => downs += 1,
        Out::Move { dx, dy } => {
            frames += 1;
            total = (total.0 + dx.abs(), total.1 + dy.abs());
        }
        Out::Up => {}
    }, |t, n| println!("{:8.3}s  {n}", secs(t)));
    println!("{downs} scrolls, {frames} movements, {:.0} mm sideways, {:.0} mm up and down", total.0, total.1);
    Ok(())
}

fn check() -> Result<(), String> {
    let mouse = open_mouse();
    let devices = virtual_devices()?;
    println!("virtual devices: created");
    std::thread::sleep(std::time::Duration::from_secs(2));
    drop(devices);
    println!("virtual devices: removed");
    mouse.map(|_| println!("ready"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let result = match args.first().map(String::as_str) {
        Some("run") => parse(rest).and_then(run),
        Some("replay") => parse(rest).and_then(replay),
        Some("check") => check(),
        _ => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recording of one finger dragged down the middle, in the kernel's units.
    fn recording() -> String {
        let mut s = String::new();
        for i in 0..60 {
            let t = 5_000_000 + i * 11_000;
            let y = -800 + (i as i32 - 6).max(0) * 30;
            if i == 0 {
                s += &format!("{t} 3 47 2\n{t} 3 57 77\n{t} 3 53 100\n");
            }
            s += &format!("{t} 3 54 {y}\n{t} 2 11 -12\n{t} 0 0 0\n");
        }
        s + "5700000 3 57 -1\n5700000 0 0 0\n"
    }

    #[test]
    fn a_recording_scrolls_by_the_finger_travel_in_mm() {
        let events = parse_recording(&recording()).unwrap();
        let (mut down, mut up, mut dy) = (0, 0, 0.0);
        let cfg = Config { speed: 1.0, ..Config::default() };
        simulate(&events, cfg, &mut Input::new(MiddleClick::Fresh), |_, o| match o {
            Out::Down => down += 1,
            Out::Up => up += 1,
            Out::Move { dy: d, .. } => dy += d,
        }, |_, _| {});
        assert_eq!((down, up), (1, 1));
        // 53 steps of 30 units at 40.15 units per mm are 39.6 mm.
        assert!((38.0..=41.0).contains(&dy), "{dy}");
    }

    #[test]
    fn the_drivers_own_scroll_steps_are_dropped_and_the_rest_passes() {
        let mut engine = Engine::new(Config::default());
        let mut input = Input::new(MiddleClick::Fresh);
        let ev = |kind, code, value| Event { time: 1, kind, code, value };
        // REL_WHEEL, REL_HWHEEL_HI_RES, movement, left button.
        for e in [ev(2, 8, 1), ev(2, 12, 24), ev(2, 0, 5), ev(2, 1, -3), ev(1, 0x110, 1)] {
            assert!(!input.feed(&e, &mut engine));
        }
        assert!(input.feed(&ev(0, 0, 0), &mut engine));
        assert_eq!(input.pass, [(2, 0, 5), (2, 1, -3), (1, 0x110, 1)]);
    }

    /// Button sent for a driver middle click `after` ms after touching down at
    /// `x` (touch units), having moved `dy` units meanwhile.
    fn middle_click(mode: MiddleClick, x: i32, after: u64, dy: i32) -> u16 {
        let mut engine = Engine::new(Config::default());
        let mut input = Input::new(mode);
        let t = 5_000_000;
        let ev = |time, kind, code, value| Event { time, kind, code, value };
        for e in [ev(t, 3, 47, 1), ev(t, 3, 57, 9), ev(t, 3, 53, x), ev(t, 3, 54, 200), ev(t, 0, 0, 0)] {
            input.feed(&e, &mut engine);
        }
        let t = t + after * 1000;
        input.feed(&ev(t, 3, 54, 200 + dy), &mut engine);
        input.feed(&ev(t, EV_KEY, BTN_MIDDLE, 1), &mut engine);
        input.feed(&ev(t, 0, 0, 0), &mut engine);
        // However long the button is held, the release belongs to the press.
        input.feed(&ev(t + 3_000_000, EV_KEY, BTN_MIDDLE, 0), &mut engine);
        let [(EV_KEY, down, 1), (EV_KEY, up, 0)] = input.pass[..] else { panic!("{:?}", input.pass) };
        assert_eq!(down, up);
        down
    }

    #[test]
    fn only_a_fresh_click_in_the_centre_is_a_middle_click() {
        use MiddleClick::*;
        for x in [-150, 0, 150] {
            assert_eq!(middle_click(Fresh, x, 100, 0), BTN_MIDDLE, "lift, then click");
            assert_eq!(middle_click(Fresh, x, 2200, 0), BTN_LEFT, "resting");
            assert_eq!(middle_click(Fresh, x, 300, 400), BTN_LEFT, "scrolling");
        }
        assert_eq!(middle_click(Fresh, -330, 100, 0), BTN_LEFT, "an ordinary click landing a bit far in");
        assert_eq!(middle_click(Always, -330, 2200, 0), BTN_MIDDLE);
        assert_eq!(middle_click(Never, 0, 100, 0), BTN_LEFT);
    }

    /// Clicks with these fingers (x, y and contact size in driver units) on the
    /// mouse, one after the other. The size of the last finger becomes `later`
    /// 30 ms into the click, which takes 100 ms. Returns the buttons sent.
    struct Clicker(Engine, Input, u64);

    impl Clicker {
        fn new(mode: MiddleClick) -> Self {
            Self(Engine::new(Config::default()), Input::new(mode), 5_000_000)
        }

        fn feed(&mut self, kind: u16, code: u16, value: i32) {
            self.1.feed(&Event { time: self.2, kind, code, value }, &mut self.0);
        }

        fn click(&mut self, code: u16, fingers: &[(i32, i32, i32)], later: i32) -> u16 {
            self.1.pass.clear();
            for slot in 0..4 {
                let f = fingers.get(slot);
                self.feed(3, 47, slot as i32);
                self.feed(3, 57, if f.is_some() { 9 + slot as i32 } else { -1 });
                let &(x, y, size) = f.unwrap_or(&(0, 0, 0));
                for (code, value) in [(48, size), (53, x), (54, y)] {
                    self.feed(3, code, value);
                }
            }
            self.feed(EV_KEY, code, 1);
            self.feed(0, 0, 0);
            self.2 += 30_000;
            self.feed(3, 47, fingers.len() as i32 - 1);
            self.feed(3, 48, later);
            self.feed(0, 0, 0);
            self.2 += 70_000;
            self.1.decide(self.2);
            assert!(self.1.undecided.is_none());
            // The finger may lift first; the release still matches the press.
            self.feed(3, 57, -1);
            self.feed(EV_KEY, code, 0);
            self.feed(0, 0, 0);
            let [(EV_KEY, down, 1), (EV_KEY, up, 0)] = self.1.pass[..] else { panic!("{:?}", self.1.pass) };
            assert_eq!(down, up);
            down
        }
    }

    fn click_with(mode: MiddleClick, code: u16, fingers: &[(i32, i32, i32)]) -> u16 {
        Clicker::new(mode).click(code, fingers, fingers.last().unwrap().2)
    }

    /// From a recording; positions are 45.77 and 40.15 units per mm.
    const INDEX: (i32, i32, i32) = (-362, -711, 808);

    #[test]
    fn left_and_right_together_make_a_middle_click() {
        use MiddleClick::*;
        let second = (755, -883, 829);
        for driver in [BTN_LEFT, BTN_MIDDLE, BTN_RIGHT] {
            assert_eq!(click_with(TwoFinger, driver, &[INDEX, second]), BTN_MIDDLE);
        }
        for far in [(1066, -843, 782), (1149, -666, 756), (1231, -719, 780)] {
            assert_eq!(click_with(TwoFinger, BTN_LEFT, &[INDEX, far]), BTN_MIDDLE, "near the edge");
        }
        for resting in [360, 464, 524, 640, 0] {
            assert_eq!(click_with(TwoFinger, BTN_LEFT, &[INDEX, (1112, -703, resting)]), BTN_LEFT, "{resting} only rests");
        }
        assert_eq!(click_with(TwoFinger, BTN_LEFT, &[INDEX]), BTN_LEFT);
        assert_eq!(click_with(TwoFinger, BTN_RIGHT, &[second]), BTN_RIGHT);
        assert_eq!(click_with(TwoFinger, BTN_MIDDLE, &[(0, -200, 600)]), BTN_LEFT, "one finger in the centre");
        assert_eq!(click_with(TwoFinger, BTN_RIGHT, &[(-1094, 634, 776), second]), BTN_RIGHT, "thumb on the left edge");
        assert_eq!(click_with(TwoFinger, BTN_LEFT, &[INDEX, (-60, -700, 800)]), BTN_LEFT, "both on the left");
        assert_eq!(click_with(TwoFinger, BTN_RIGHT, &[second, (60, -700, 800)]), BTN_RIGHT, "both on the right");
        for mode in [Fresh, Always, Never] {
            assert_eq!(click_with(mode, BTN_LEFT, &[INDEX, second]), BTN_LEFT);
        }
    }

    #[test]
    fn a_finger_that_presses_a_moment_later_still_counts() {
        let mut c = Clicker::new(MiddleClick::TwoFinger);
        assert_eq!(c.click(BTN_LEFT, &[INDEX, (1066, -619, 516)], 756), BTN_MIDDLE);
        c.2 += 1_000_000;
        assert_eq!(c.click(BTN_LEFT, &[INDEX, (1066, -619, 524)], 588), BTN_LEFT);
    }

    #[test]
    fn quick_repeated_clicks_never_turn_into_middle_clicks() {
        let mut c = Clicker::new(MiddleClick::TwoFinger);
        let bounce = (1089, -903, 732);
        assert_eq!(c.click(BTN_LEFT, &[INDEX], 712), BTN_LEFT);
        for _ in 0..5 {
            c.2 += 100_000;
            assert_eq!(c.click(BTN_LEFT, &[INDEX, bounce], 732), BTN_LEFT);
        }
        c.2 += 500_000;
        for _ in 0..3 {
            assert_eq!(c.click(BTN_LEFT, &[INDEX, bounce], 732), BTN_MIDDLE, "several middle clicks in a row");
            c.2 += 100_000;
        }
    }

    #[test]
    fn a_click_shorter_than_the_wait_is_not_lost() {
        let mut c = Clicker::new(MiddleClick::TwoFinger);
        for (slot, (x, y, size)) in [INDEX, (1066, -619, 516)].into_iter().enumerate() {
            for (code, value) in [(47, slot as i32), (57, 9 + slot as i32), (48, size), (53, x), (54, y)] {
                c.feed(3, code, value);
            }
        }
        c.feed(EV_KEY, BTN_LEFT, 1);
        c.feed(0, 0, 0);
        assert!(c.1.pass.is_empty(), "still waiting");
        c.2 += 20_000;
        c.feed(EV_KEY, BTN_LEFT, 0);
        c.feed(0, 0, 0);
        assert_eq!(c.1.pass, [(EV_KEY, BTN_LEFT, 1), (EV_SYN, SYN_REPORT, 0), (EV_KEY, BTN_LEFT, 0)]);
    }

    #[test]
    fn a_right_click_stays_a_right_click() {
        let mut engine = Engine::new(Config::default());
        let mut input = Input::new(MiddleClick::Fresh);
        for value in [1, 0] {
            input.feed(&Event { time: 1, kind: EV_KEY, code: BTN_RIGHT, value }, &mut engine);
        }
        assert_eq!(input.pass, [(EV_KEY, BTN_RIGHT, 1), (EV_KEY, BTN_RIGHT, 0)]);
    }

    #[test]
    fn rejects_bad_options_and_recordings() {
        let a = |s: &str| parse(&s.split(' ').map(String::from).collect::<Vec<_>>());
        assert_eq!(a("--speed 2").ok().unwrap().cfg.speed, 2.0);
        assert!(a("--speed 99").is_err() && a("--speed").is_err() && a("--sped 1").is_err());
        assert!(parse_recording("1 2 x 4").is_err());
    }
}
