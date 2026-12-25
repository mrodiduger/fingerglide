//! Touchpad-style scrolling and clicks for the Magic Mouse on Linux.
//!
//!     events -> hand -> click  ----------> virtual mouse
//!                   \-> gesture -> pad -------> virtual touchpad
//!                           \-> switcher ---> virtual keyboard

mod account;
mod click;
mod device;
mod gesture;
mod hand;
mod pad;
mod pipeline;
mod switcher;

use click::Button;
use device::{find_mouse, Found, Mouse, VirtualKeys, VirtualMouse, VirtualTouchpad, Watch};
use gesture::{Gesture, Why};
use pipeline::{simulate, Action, Config, Pipeline};
use hand::{Event, Reader, Report, Time, MS};
use pad::Out;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const HELP: &str = "\
fingerglide: touchpad-style scrolling and clicks for the Magic Mouse

  fingerglide run [options]            work until Ctrl+C; waits for the mouse
                                      whenever it is not connected
  fingerglide practice FILE [options]  record clicks you are asked for and count
                                      how many are understood; meanwhile the
                                      mouse only moves the pointer
  fingerglide replay FILE [options]    show what a recording would do; touches
                                      nothing
  fingerglide check                    test access to the devices

Options:
  --speed N          scroll distance per finger distance (default 0.7)
  --threshold N      mm a finger must move to start scrolling (default 1.2)
  --middle-click W   on (default): click with three fingers; or never
  --swipe W          windows (default): two fingers sideways switch windows;
                     or never
  --swipes           practice only: ask for swipes and scrolls, not clicks
  --verbose          run only: print scrolls and clicks
  --record FILE      run only: save mouse and finger movement for replay";

/// One thing `practice` asks for. It is over after so many clicks.
struct Step {
    clicks: usize,
    /// The button these clicks are meant to be, if they are what is practised.
    meant: Option<Button>,
    how: &'static str,
}

const fn clicks(clicks: usize, button: Button, how: &'static str) -> Step {
    Step { clicks, meant: Some(button), how }
}

const fn gesture(how: &'static str) -> Step {
    Step { clicks: 1, meant: None, how }
}

const CLICKS: [Step; 4] = [
    clicks(10, Button::Left, "Click 10 times with the left finger. Rest the right one on the mouse as you usually do."),
    clicks(10, Button::Left, "Double-click 5 times, quickly."),
    clicks(10, Button::Middle, "Click 10 times with three fingers on the mouse."),
    clicks(10, Button::Right, "Right-click 10 times: raise the left finger a little, click with the right one."),
];

const SWIPES: [Step; 5] = [
    gesture("Swipe LEFT with two fingers, 10 times, with a short pause after each. Then click once."),
    gesture("Swipe RIGHT with two fingers, 10 times, with a short pause after each. Then click once."),
    gesture("Scroll up and down about 10 times, the way you usually do. Then click once."),
    gesture("Scroll sideways 10 times with ONE finger while the other one rests. Then click once."),
    gesture("Rest your fingers and move the mouse around for about 10 seconds. Then click once."),
];

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[derive(Default)]
struct Args {
    cfg: Config,
    swipes: bool,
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
            "--swipe" => a.cfg.swipes = match value()?.as_str() {
                "windows" => true,
                "never" => false,
                v => return Err(format!("{arg}: expected windows or never, got {v}")),
            },
            "--swipes" => a.swipes = true,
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
        "No permission to read the mouse: only the account \"fingerglide\" has it. Install fingerglide, or start this command with sudo.".into()
    } else {
        format!("{}: {e}", path.display())
    }
}

/// For a mouse that is connected, but whose touches Linux does not know.
fn too_old() -> String {
    let version = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    format!(
        "The Magic Mouse is connected, but Linux does not report its touches. The USB-C model needs Linux 6.16 or newer; this is {}.",
        version.trim(),
    )
}

fn open_mouse() -> Result<Mouse, String> {
    let path = match find_mouse() {
        Found::Mouse(path) => path,
        Found::WithoutTouches => return Err(too_old()),
        Found::Nothing => return Err("No Magic Mouse found. Is it switched on and connected over Bluetooth?".into()),
    };
    let mouse = Mouse::open(&path).map_err(|e| explain(&path, &e))?;
    println!("mouse: {}", path.display());
    Ok(mouse)
}

/// What the desktop sees instead of the mouse.
type Devices = (VirtualMouse, VirtualTouchpad, VirtualKeys);

fn no_virtual(e: io::Error) -> String {
    format!("Could not create a virtual device through /dev/uinput: {e}")
}

fn virtual_devices() -> Result<Devices, String> {
    let e = no_virtual;
    Ok((VirtualMouse::new().map_err(e)?, VirtualTouchpad::new().map_err(e)?, VirtualKeys::new().map_err(e)?))
}

/// The step that begins after so many clicks, if one does.
fn step_at(steps: &[Step], done: usize) -> Option<(usize, &Step)> {
    let start = |i: usize| steps[..i].iter().map(|s| s.clicks).sum::<usize>();
    (0..steps.len()).find(|&i| start(i) == done).map(|i| (i, &steps[i]))
}

/// Waits until the mouse is connected and readable. `None` means stop.
fn wait_for_mouse() -> Result<Option<Mouse>, String> {
    let mut watch = Watch::new().map_err(|e| format!("/dev/input: {e}"))?;
    let (mut said, mut tries) = (String::new(), 0);
    while !STOP.load(Ordering::Relaxed) {
        let news = match find_mouse() {
            Found::Nothing => "waiting for the mouse".into(),
            // Just connected: its driver may still be on the way.
            Found::WithoutTouches if tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            Found::WithoutTouches => too_old(),
            Found::Mouse(path) => match Mouse::open(&path) {
                Ok(mouse) => {
                    println!("mouse: {}", path.display());
                    return Ok(Some(mouse));
                }
                // Just connected or just gone: the rest follows in a moment.
                Err(e) if tries < 10 && (gone(&e) || matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied)) => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => explain(&path, &e),
                Err(e) => return Err(explain(&path, &e)),
            },
        };
        if said != news {
            println!("{news}");
            said = news;
        }
        watch.wait(30_000);
        tries = 0;
    }
    Ok(None)
}

fn gone(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENODEV)
}

/// Creates a file for a recording, readable by its owner only. It never
/// replaces a file that is already there.
fn new_recording(path: &str) -> Result<File, String> {
    let file = OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(path);
    file.map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => format!("{path} already exists. Choose another name, or delete it first."),
        _ => format!("{path}: {e}"),
    })
}

/// Creates the recording, if one is wanted, and then gives up root.
fn prepare(record: Option<&str>) -> Result<Option<File>, String> {
    let file = account::as_the_person(|| record.map(new_recording).transpose())?;
    account::give_up_root()?;
    Ok(file)
}

fn run(args: &Args, practice: Option<&[Step]>, record: Option<File>) -> Result<(), String> {
    let mut record = record.map(BufWriter::new);
    for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic. A signal always ends poll().
        unsafe { libc::signal(s, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    // Say so now rather than when a mouse connects, maybe much later.
    device::try_virtual().map_err(no_virtual)?;
    while let Some(mut mouse) = wait_for_mouse()? {
        let result = work(args, practice, &mut mouse, &mut record);
        if let Some(r) = &mut record {
            r.flush().map_err(|e| format!("recording: {e}"))?;
        }
        match result {
            Err(e) if gone(&e) && practice.is_none() => println!("the mouse disconnected"),
            Err(e) if gone(&e) => return Err("The mouse disconnected.".into()),
            Err(e) => return Err(e.to_string()),
            Ok(()) => break,
        }
    }
    println!("\nstopped, the mouse is back to normal");
    Ok(())
}

/// Takes over the mouse until it is gone, the program is stopped or the
/// practice is done.
fn work(args: &Args, practice: Option<&[Step]>, mouse: &mut Mouse, record: &mut Option<BufWriter<File>>) -> io::Result<()> {
    let devices = virtual_devices().map_err(io::Error::other)?;
    // Give the desktop a moment to pick up the new devices, and never take
    // the mouse away in the middle of a click.
    std::thread::sleep(Duration::from_millis(500));
    while reports(&mouse.state(0)?).iter().any(|r| r.clicked) && !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
    mouse.grab().map_err(|e| match e.raw_os_error() {
        Some(libc::EBUSY) => io::Error::other("Another program is using the mouse. If fingerglide runs in the background, stop it with:\n\n  sudo systemctl stop fingerglide\n"),
        _ => e,
    })?;
    println!("running{}", if args.verbose || practice.is_some() { ", Ctrl+C to stop" } else { "" });
    event_loop(args, practice, mouse, devices, record)
}

fn event_loop(
    args: &Args, practice: Option<&[Step]>, mouse: &mut Mouse, (mut pointer, mut pad, mut keys): Devices,
    record: &mut Option<BufWriter<File>>,
) -> io::Result<()> {
    let mut pipeline = Pipeline::new(&args.cfg);
    let mut reader = Reader::default();
    let mut out = Vec::new();
    let mut done = 0;
    if let Some(steps) = practice {
        begin(steps, done, record)?;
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
                pipeline.report(&report, &mut out);
            }
        }
        pipeline.tick(now(), &mut out);
        for action in out.drain(..) {
            if args.verbose {
                if let Some(d) = describe(&action) {
                    println!("{d}");
                }
            }
            match (action, practice) {
                (Action::Pointer(dx, dy), _) => pointer.moved(dx, dy)?,
                (Action::Pad(o), None) => pad.send(o)?,
                (Action::Button(b, down), None) => pointer.button(b, down)?,
                (Action::Key(k, down), None) => keys.send(k, down)?,
                (Action::Button(_, true), Some(_)) => {
                    done += 1;
                    print!(" {done}");
                    io::stdout().flush()?;
                }
                (Action::Button(_, false), Some(steps)) => {
                    if done == steps.iter().map(|s| s.clicks).sum() {
                        return Ok(());
                    }
                    begin(steps, done, record)?;
                }
                (Action::Pad(_) | Action::Key(..) | Action::Note(_), _) => {}
            }
        }

        let timeout = pipeline.deadline().map_or(1000, |d| d.saturating_sub(now()).div_ceil(MS).min(1000)) as libc::c_int;
        let mut p = libc::pollfd { fd: mouse.fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, timeout) } > 0 {
            mouse.read(&mut events)?;
        }
    }
    Ok(())
}

/// Asks for the step that begins now, if one does, and notes it down.
fn begin(steps: &[Step], done: usize, record: &mut Option<BufWriter<File>>) -> io::Result<()> {
    let Some((i, step)) = step_at(steps, done) else { return Ok(()) };
    println!("\n\n{} of {}: {}", i + 1, steps.len(), step.how);
    if let Some(r) = record {
        writeln!(r, "# step {}", i + 1)?;
        if let Some(button) = step.meant {
            writeln!(r, "{MEANT}{}", format!(" {button:?}").repeat(step.clicks))?;
        }
    }
    Ok(())
}

/// Clicks and scrolls in words; nothing for mere movement.
fn describe(a: &Action) -> Option<String> {
    Some(match a {
        Action::Button(b, true) => format!("click   {}", format!("{b:?}").to_lowercase()),
        Action::Note(Gesture::Start { towards: (_, 0.0) }) => "scroll  sideways".into(),
        Action::Note(Gesture::Start { towards: (0.0, _) }) => "scroll  up and down".into(),
        Action::Note(Gesture::Start { .. }) => "scroll  freely".into(),
        Action::Note(Gesture::Swipe { right }) => format!("swipe   {}", if *right { "right" } else { "left" }),
        Action::Note(Gesture::End(why)) => match why {
            Why::Lifted => "stop    finger lifted",
            Why::Rested => "stop    finger resting",
            Why::Clicked => "stop    click",
            Why::Swiped => "stop    swipe",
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
/// Recordings may come from strangers: anything unexpected is refused, and
/// nothing of the text itself is kept or printed.
fn parse_recording(text: &str) -> Result<(Vec<Report>, Vec<Button>), String> {
    let (mut events, mut meant) = (Vec::new(), Vec::new());
    for (i, line) in text.lines().enumerate() {
        if let Some(buttons) = line.strip_prefix(MEANT) {
            for name in buttons.split_whitespace() {
                let button = [Button::Left, Button::Middle, Button::Right].into_iter().find(|b| format!("{b:?}") == name);
                meant.push(button.ok_or(format!("line {}: not a recording", i + 1))?);
            }
        }
        if line.starts_with('#') {
            continue;
        }
        events.push(parse_event(line).ok_or(format!("line {}: not a recording", i + 1))?);
    }
    Ok((reports(&events), meant))
}

fn parse_event(line: &str) -> Option<Event> {
    let mut words = line.split_whitespace();
    let event = Event {
        // Far beyond any real clock, and far from overflowing.
        time: words.next()?.parse().ok().filter(|t| *t < 1 << 53)?,
        kind: words.next()?.parse().ok()?,
        code: words.next()?.parse().ok()?,
        value: words.next()?.parse().ok()?,
    };
    words.next().is_none().then_some(event)
}

/// Hours of recording; ten minutes take about one of these megabytes.
const LARGEST_RECORDING: u64 = 64 << 20;

fn replay_file(args: &Args) -> Result<(), String> {
    let path = args.file.as_ref().ok_or("replay needs a FILE")?;
    replay(args, &read_recording(path, LARGEST_RECORDING)?)
}

fn read_recording(path: &str, largest: u64) -> Result<String, String> {
    let failed = |e: io::Error| format!("{path}: {e}");
    // Before opening it: a pipe would wait for somebody to write.
    if !std::fs::metadata(path).map_err(failed)?.is_file() {
        return Err(format!("{path} is not a file"));
    }
    let mut text = String::new();
    let size = File::open(path).and_then(|f| f.take(largest + 1).read_to_string(&mut text)).map_err(failed)?;
    if size as u64 > largest {
        return Err(format!("{path} is too large for a recording"));
    }
    Ok(text)
}

fn replay(args: &Args, text: &str) -> Result<(), String> {
    let (reports, meant) = parse_recording(text)?;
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
            Action::Button(b, true) => clicks.push(b),
            _ => {}
        }
    });
    println!("{} clicks, {scrolls} scrolls, {frames} movements, {:.0} mm sideways, {:.0} mm up and down", clicks.len(), total.0, total.1);
    if !meant.is_empty() {
        for kind in [Button::Left, Button::Middle, Button::Right] {
            let got: Vec<Button> = clicks.iter().zip(&meant).filter(|(_, m)| **m == kind).map(|(c, _)| *c).collect();
            println!("{kind:?} clicks: {} of {} understood", got.iter().filter(|c| **c == kind).count(), got.len());
        }
    }
    Ok(())
}

fn practice(args: &Args) -> Result<(), String> {
    let path = args.file.as_ref().ok_or("practice needs a FILE")?;
    let failed = |e: io::Error| format!("{path}: {e}");
    let mut file = prepare(Some(path))?.ok_or("practice needs a FILE")?;
    let steps: &[Step] = if args.swipes { &SWIPES } else { &CLICKS };
    run(args, Some(steps), Some(file.try_clone().map_err(failed)?))?;
    if args.swipes {
        println!("saved in {path}");
        return Ok(());
    }
    // Through the open file: this account may not be able to open it again.
    let mut text = String::new();
    file.rewind().and_then(|_| file.read_to_string(&mut text)).map_err(failed)?;
    replay(args, &text)
}

fn check() -> Result<(), String> {
    prepare(None)?;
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
        Some("run") => parse(rest).and_then(|a| {
            let record = prepare(a.record.as_deref())?;
            run(&a, None, record)
        }),
        Some("practice") => parse(rest).and_then(|a| practice(&a)),
        Some("replay") => parse(rest).and_then(|a| replay_file(&a)),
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
        assert_eq!(meant, [Button::Left, Button::Middle]);
        assert_eq!(reports.iter().map(|r| (r.time, r.clicked)).collect::<Vec<_>>(), [(5, true), (9, false)]);
    }

    #[test]
    fn refuses_what_is_not_a_recording() {
        for bad in ["hello", "1 2 3", "1 2 3 4 5", "-1 0 0 0", "9223372036854775807 0 0 0", "1 70000 0 0", "1 3 53 2147483648", "# meant \u{1b}[31mLeft"] {
            let error = parse_recording(bad).expect_err(bad);
            assert_eq!(error, "line 1: not a recording", "and does not repeat it");
        }
        // The largest values that are accepted do not overflow anything.
        let last = (1u64 << 53) - 1;
        let text = format!("1 2 0 {0}\n1 2 0 {0}\n1 3 57 1\n1 0 0 0\n{last} 3 53 {0}\n{last} 1 272 1\n{last} 0 0 0\n", i32::MAX);
        let (reports, _) = parse_recording(&text).unwrap();
        simulate(&reports, &Config::default(), |_, _| {});
    }

    #[test]
    fn an_impossible_jump_does_not_scroll_for_hours() {
        // Every finger starts a scroll in the middle and then jumps away.
        let mut text = String::new();
        for i in 1..=50 {
            let t = i * 100_000;
            text += &format!("{t} 3 57 {i}\n{t} 3 48 700\n{t} 3 54 0\n{t} 3 53 0\n{t} 0 0 0\n");
            for (after, x) in [(11_000, 300), (22_000, i32::MAX)] {
                text += &format!("{} 3 53 {x}\n{0} 0 0 0\n", t + after);
            }
            text += &format!("{} 3 57 -1\n{0} 0 0 0\n", t + 33_000);
        }
        let (reports, _) = parse_recording(&text).unwrap();
        let (mut moves, mut scrolls) = (0, 0);
        let cfg = Config { speed: 5.0, ..Config::default() };
        simulate(&reports, &cfg, |_, a| match a {
            Action::Pad(Out::Move { .. }) => moves += 1,
            Action::Pad(Out::Down) => scrolls += 1,
            _ => {}
        });
        assert!(scrolls > 0 && moves < 50 * reports.len(), "{scrolls} scrolls, {moves} movements");
    }

    #[test]
    fn replay_reads_only_files_of_a_sensible_size() {
        let path = std::env::temp_dir().join(format!("fingerglide-size-{}.rec", std::process::id()));
        let path = path.to_str().unwrap();
        std::fs::write(path, "1 0 0 0\n").unwrap();
        let (fits, too_large) = (read_recording(path, 8), read_recording(path, 7));
        std::fs::remove_file(path).unwrap();
        assert_eq!(fits.unwrap(), "1 0 0 0\n");
        assert!(too_large.is_err_and(|e| e.contains("too large")));
        for other in ["/dev/zero", "/tmp"] {
            assert!(read_recording(other, 8).is_err_and(|e| e.contains("not a file")), "{other}");
        }
    }

    #[test]
    fn recordings_are_private_and_replace_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("fingerglide-test-{}.rec", std::process::id()));
        let path = path.to_str().unwrap();
        new_recording(path).unwrap();
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        let again = new_recording(path);
        std::fs::remove_file(path).unwrap();
        assert_eq!(mode & 0o777, 0o600);
        assert!(again.is_err_and(|e| e.contains("already exists")));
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
    fn practice_steps_begin_when_the_one_before_is_done() {
        let begins = |steps: &[Step]| (0..50).filter(|&done| step_at(steps, done).is_some()).collect::<Vec<_>>();
        assert_eq!(begins(&CLICKS), [0, 10, 20, 30]);
        assert_eq!(begins(&SWIPES), [0, 1, 2, 3, 4]);
    }
}
