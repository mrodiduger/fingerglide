//! Touchpad-style scrolling and clicks for the Magic Mouse on Linux.
//!
//!     events -> hand -> click  ----------> virtual mouse
//!                   \-> scroll -> pad ---> virtual touchpad

mod click;
mod device;
mod glide;
mod hand;
mod pad;
mod scroll;

use click::Button;
use device::{find_mouse, Mouse, VirtualMouse, VirtualTouchpad};
use glide::{simulate, Action, Config, Glide};
use hand::{Event, Reader, Report, Time, MS};
use pad::Out;
use scroll::{Scroll, Why};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const HELP: &str = "\
glidemouse: touchpad-style scrolling and clicks for the Magic Mouse (prototype)

  glidemouse run [options]            work until Ctrl+C
  glidemouse practice FILE [options]  record clicks you are asked for and count
                                      how many are understood; clicks do nothing
  glidemouse replay FILE [options]    show what a recording would do; touches
                                      nothing
  glidemouse check                    test access to the devices

Options:
  --speed N          scroll distance per finger distance (default 0.7)
  --threshold N      mm a finger must move to start scrolling (default 1.2)
  --middle-click W   on (default): click with three fingers; or never
  --verbose          run only: print scrolls and clicks
  --record FILE      run only: save mouse and finger movement for replay";

/// What `practice` asks for: how many clicks, which button they are, and how.
const PRACTICE: [(usize, Button, &str); 4] = [
    (10, Button::Left, "Click 10 times with the left finger. Rest the right one on the mouse as you usually do."),
    (10, Button::Left, "Double-click 5 times, quickly."),
    (10, Button::Middle, "Click 10 times with three fingers on the mouse."),
    (10, Button::Right, "Right-click 10 times: lift the left finger, click with the right one."),
];

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[derive(Default)]
struct Args {
    cfg: Config,
    verbose: bool,
    record: Option<String>,
    file: Option<String>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or(format!("{arg} needs a value"));
        let mut number = |low: f64, high: f64| {
            value()?.parse::<f64>().ok().filter(|v| (low..=high).contains(v)).ok_or(format!("{arg} needs a number from {low} to {high}"))
        };
        match arg.as_str() {
            "--speed" => a.cfg.speed = number(0.1, 5.0)?,
            "--threshold" => a.cfg.threshold = number(0.2, 10.0)?,
            "--middle-click" => a.cfg.middle_click = match value()?.as_str() {
                "on" => true,
                "never" => false,
                v => return Err(format!("{arg}: expected on or never, got {v}")),
            },
            "--verbose" => a.verbose = true,
            "--record" => a.record = Some(value()?.clone()),
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => a.file = Some(s.to_string()),
        }
    }
    Ok(a)
}

fn now() -> Time {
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

/// The buttons `practice` asks for, click by click.
fn asked() -> Vec<Button> {
    PRACTICE.iter().flat_map(|&(n, button, _)| vec![button; n]).collect()
}

fn run(args: &Args, practice: bool) -> Result<(), String> {
    let mut mouse = open_mouse()?;
    let devices = virtual_devices()?;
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
    std::thread::sleep(Duration::from_millis(500));
    while reports(&mouse.state(0).map_err(|e| e.to_string())?).iter().any(|r| r.clicked) && !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
    mouse.grab().map_err(|e| format!("Could not take over the mouse ({e}). Is another Magic Mouse tool running?"))?;
    println!("running, Ctrl+C to stop");

    let result = event_loop(args, practice, &mut mouse, devices, &mut record);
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
    args: &Args, practice: bool, mouse: &mut Mouse, (mut pointer, mut pad): (VirtualMouse, VirtualTouchpad),
    record: &mut Option<BufWriter<File>>,
) -> io::Result<()> {
    let mut glide = Glide::new(&args.cfg);
    let mut reader = Reader::default();
    let mut out = Vec::new();
    let (asked, mut done) = (asked(), 0);
    if let (true, Some(r)) = (practice, record.as_mut()) {
        writeln!(r, "{MEANT} {}", asked.iter().map(|b| format!("{b:?}")).collect::<Vec<_>>().join(" "))?;
        println!("\n{}", PRACTICE[0].2);
    }
    // Discard what arrived before the grab, then start from the current state.
    let mut events = Vec::new();
    mouse.read(&mut events)?;
    events = mouse.state(now())?;

    while !STOP.load(Ordering::Relaxed) {
        for e in events.drain(..) {
            if let Some(r) = record {
                writeln!(r, "{} {} {} {}", e.time, e.kind, e.code, e.value)?;
            }
            if let Some(report) = reader.feed(&e) {
                glide.report(&report, &mut out);
            }
        }
        glide.tick(now(), &mut out);
        for action in out.drain(..) {
            if args.verbose {
                describe(&action).inspect(|d| println!("{d}"));
            }
            match action {
                Action::Pointer(dx, dy) => pointer.moved(dx, dy)?,
                Action::Pad(o) => pad.send(o)?,
                Action::Button(b, down) if !practice => pointer.button(b, down)?,
                Action::Button(_, false) => {
                    done += 1;
                    if done >= asked.len() {
                        return Ok(());
                    }
                    let mut start = 0;
                    for (n, _, how) in PRACTICE {
                        if done == start && done > 0 {
                            println!("\n\n{how}");
                        }
                        start += n;
                    }
                }
                Action::Button(..) => {
                    print!(" {}", done + 1);
                    io::stdout().flush()?;
                }
                Action::Note(_) => {}
            }
        }

        let timeout = glide.deadline().map_or(1000, |d| d.saturating_sub(now()).div_ceil(MS).min(1000)) as libc::c_int;
        let mut p = libc::pollfd { fd: mouse.fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, timeout) } > 0 {
            mouse.read(&mut events)?;
        }
    }
    Ok(())
}

/// Clicks and scrolls in words; nothing for mere movement.
fn describe(a: &Action) -> Option<String> {
    Some(match a {
        Action::Button(b, true) => format!("click   {}", format!("{b:?}").to_lowercase()),
        Action::Note(Scroll::Start { towards: (_, 0.0) }) => "scroll  sideways".into(),
        Action::Note(Scroll::Start { towards: (0.0, _) }) => "scroll  up and down".into(),
        Action::Note(Scroll::Start { .. }) => "scroll  freely".into(),
        Action::Note(Scroll::End(why)) => match why {
            Why::Lifted => "stop    finger lifted",
            Why::Rested => "stop    finger resting",
            Why::Clicked => "stop    click",
        }.into(),
        _ => return None,
    })
}

/// Starts the line of a recording that says which buttons were meant.
const MEANT: &str = "# meant";

fn reports(events: &[Event]) -> Vec<Report> {
    let mut reader = Reader::default();
    events.iter().filter_map(|e| reader.feed(e)).collect()
}

/// The reports of a recording, and the buttons that were meant, if known.
fn parse_recording(text: &str) -> Result<(Vec<Report>, Vec<String>), String> {
    let (mut events, mut meant) = (Vec::new(), Vec::new());
    for (i, line) in text.lines().enumerate() {
        if let Some(buttons) = line.strip_prefix(MEANT) {
            meant.extend(buttons.split_whitespace().map(String::from));
            continue;
        }
        let v: Vec<i64> = line.split_whitespace().filter_map(|w| w.parse().ok()).collect();
        let [time, kind, code, value] = v[..] else { return Err(format!("line {}: not a recording", i + 1)) };
        events.push(Event { time: time as u64, kind: kind as u16, code: code as u16, value: value as i32 });
    }
    Ok((reports(&events), meant))
}

fn replay(args: &Args, file: Option<&String>) -> Result<(), String> {
    let path = file.ok_or("needs a FILE")?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let (reports, meant) = parse_recording(&text)?;
    let t0 = reports.first().map_or(0, |r| r.time);
    let (mut frames, mut total, mut scrolls, mut clicks) = (0, (0.0, 0.0), 0, Vec::new());
    simulate(&reports, &args.cfg, |t, a| {
        if let Some(d) = describe(&a) {
            println!("{:8.3}s  {d}", (t - t0) as f64 / 1e6);
        }
        match a {
            Action::Pad(Out::Down) => scrolls += 1,
            Action::Pad(Out::Move { dx, dy }) => {
                frames += 1;
                total = (total.0 + dx.abs(), total.1 + dy.abs());
            }
            Action::Button(b, true) => clicks.push(format!("{b:?}")),
            _ => {}
        }
    });
    println!("{} clicks, {scrolls} scrolls, {frames} movements, {:.0} mm sideways, {:.0} mm up and down", clicks.len(), total.0, total.1);
    if !meant.is_empty() {
        let mut kinds = meant.clone();
        kinds.sort();
        kinds.dedup();
        for kind in kinds {
            let got: Vec<&String> = clicks.iter().zip(&meant).filter(|(_, m)| **m == kind).map(|(c, _)| c).collect();
            println!("{kind} clicks: {} of {} understood", got.iter().filter(|c| ***c == kind).count(), got.len());
        }
    }
    Ok(())
}

fn practice(mut args: Args) -> Result<(), String> {
    let file = args.file.take().ok_or("practice needs a FILE")?;
    args.record = Some(file.clone());
    run(&args, true)?;
    replay(&args, Some(&file))
}

fn check() -> Result<(), String> {
    let mouse = open_mouse();
    let devices = virtual_devices()?;
    println!("virtual devices: created");
    std::thread::sleep(Duration::from_secs(2));
    drop(devices);
    println!("virtual devices: removed");
    let state = mouse?.state(0).map_err(|e| e.to_string())?;
    println!("fingers on the mouse: {}\nready", reports(&state)[0].fingers.len());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let result = match args.first().map(String::as_str) {
        Some("run") => parse(rest).and_then(|a| run(&a, false)),
        Some("practice") => parse(rest).and_then(practice),
        Some("replay") => parse(rest).and_then(|a| replay(&a, a.file.as_ref())),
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

    #[test]
    fn recordings_keep_what_was_meant() {
        let (reports, meant) = parse_recording("# meant Left Middle\n5 1 272 1\n5 0 0 0\n9 1 272 0\n9 0 0 0\n").unwrap();
        assert_eq!(meant, ["Left", "Middle"]);
        assert_eq!(reports.iter().map(|r| (r.time, r.clicked)).collect::<Vec<_>>(), [(5, true), (9, false)]);
        assert!(parse_recording("hello").is_err() && parse_recording("1 2 3").is_err());
    }

    #[test]
    fn rejects_bad_options() {
        let a = |s: &str| parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        assert_eq!(a("--speed 2").ok().unwrap().cfg.speed, 2.0);
        assert!(!a("--middle-click never x.rec").ok().unwrap().cfg.middle_click);
        for bad in ["--speed 99", "--speed", "--sped 1", "--middle-click fresh"] {
            assert!(a(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn practice_starts_with_its_own_list() {
        assert_eq!(asked().len(), PRACTICE.iter().map(|p| p.0).sum());
        assert_eq!((asked()[0], asked()[39]), (Button::Left, Button::Right));
    }
}
