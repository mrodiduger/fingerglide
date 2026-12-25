//! Reading the mouse (evdev) and creating virtual devices (uinput), directly
//! on the kernel interfaces so the program has no dependency besides libc.

use crate::click::Button;
use crate::hand::*;
use crate::pad::{Out, PRIMER_MM};
use crate::switcher::Key;
use libc::{c_int, c_ulong};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::{size_of, size_of_val};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const SYN_DROPPED: u16 = 3;
const KEY_TAB: u16 = 15;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_LEFTALT: u16 = 56;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const BTN_TOOL_FINGER: u16 = 0x145;
const BTN_TOUCH: u16 = 0x14a;
const BTN_TOOL_DOUBLETAP: u16 = 0x14d;
const INPUT_PROP_POINTER: c_int = 0;
const BUS_BLUETOOTH: u16 = 5;

const EVIOCGRAB: c_ulong = 0x4004_4590;
const EVIOCSCLOCKID: c_ulong = 0x4004_45a0;
const UI_DEV_CREATE: c_ulong = 0x5501;
const UI_DEV_SETUP: c_ulong = 0x405c_5503;
const UI_ABS_SETUP: c_ulong = 0x401c_5504;
const UI_SET_EVBIT: c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: c_ulong = 0x4004_5565;
const UI_SET_RELBIT: c_ulong = 0x4004_5566;
const UI_SET_ABSBIT: c_ulong = 0x4004_5567;
const UI_SET_PROPBIT: c_ulong = 0x4004_556e;

/// `_IOC(_IOC_READ, type, nr, len)`
const fn ior(ty: u8, nr: u8, len: usize) -> c_ulong {
    (2 << 30) | ((len as c_ulong) << 16) | ((ty as c_ulong) << 8) | nr as c_ulong
}

fn check(r: c_int) -> io::Result<c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

fn ioctl_int(f: &File, req: c_ulong, v: c_int) -> io::Result<c_int> {
    // SAFETY: every request passed here takes an int by value.
    check(unsafe { libc::ioctl(f.as_raw_fd(), req as _, v) })
}

fn ioctl_ptr<T>(f: &File, req: c_ulong, v: *mut T) -> io::Result<c_int> {
    // SAFETY: callers pass a request whose encoded size matches `T`.
    check(unsafe { libc::ioctl(f.as_raw_fd(), req as _, v) })
}

// ------------------------------------------------------------------ mouse --

/// USB and Bluetooth vendor ids of Apple, and the Magic Mouse product ids.
const VENDORS: [&str; 2] = ["004c", "05ac"];
const PRODUCTS: [&str; 3] = ["0323", "0269", "030d"];

#[derive(Debug, PartialEq)]
pub enum Found {
    Nothing,
    /// A Magic Mouse, but its driver does not report touches.
    WithoutTouches,
    /// The event node of the first Magic Mouse that reports touches.
    Mouse(PathBuf),
}

pub fn find_mouse() -> Found {
    find_mouse_in(Path::new("/sys/class/input"))
}

fn find_mouse_in(inputs: &Path) -> Found {
    let mut found: Vec<(bool, PathBuf)> = std::fs::read_dir(inputs).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter_map(|e| {
            let read = |p: &str| std::fs::read_to_string(e.path().join("device").join(p)).unwrap_or_default().trim().to_string();
            let touch = read("capabilities/abs").split(' ').next()
                .and_then(|w| u64::from_str_radix(w, 16).ok())
                .is_some_and(|bits| bits >> ABS_MT_POSITION_X & 1 == 1);
            let ours = VENDORS.contains(&read("id/vendor").as_str()) && PRODUCTS.contains(&read("id/product").as_str());
            ours.then(|| (!touch, Path::new("/dev/input").join(e.file_name())))
        })
        .collect();
    found.sort();
    match found.into_iter().next() {
        None => Found::Nothing,
        Some((true, _)) => Found::WithoutTouches,
        Some((false, path)) => Found::Mouse(path),
    }
}

/// Notices devices that come, go or become readable.
pub struct Watch(File);

impl Watch {
    pub fn new() -> io::Result<Self> {
        // SAFETY: plain system calls; the new descriptor is owned by `File`.
        unsafe {
            let fd = check(libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC))?;
            let file = File::from_raw_fd(fd);
            check(libc::inotify_add_watch(fd, b"/dev/input\0".as_ptr().cast(), libc::IN_CREATE | libc::IN_ATTRIB))?;
            Ok(Self(file))
        }
    }

    /// Returns after a change, a signal, or `ms` milliseconds at the latest.
    pub fn wait(&mut self, ms: c_int) {
        let mut p = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        unsafe { libc::poll(&mut p, 1, ms) };
        while self.0.read(&mut [0; 4096]).is_ok_and(|n| n > 0) {}
    }
}

pub struct Mouse {
    file: File,
    buf: Vec<u8>,
}

impl Mouse {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        let mut clock = libc::CLOCK_MONOTONIC;
        ioctl_ptr(&file, EVIOCSCLOCKID, &mut clock)?;
        Ok(Self { file, buf: vec![0; 64 * size_of::<libc::input_event>()] })
    }

    /// Take the mouse away from the desktop. The kernel gives it back when
    /// this program ends, however it ends.
    pub fn grab(&self) -> io::Result<()> {
        ioctl_int(&self.file, EVIOCGRAB, 1).map(|_| ())
    }

    pub fn fd(&self) -> c_int {
        self.file.as_raw_fd()
    }

    /// Adds the events waiting right now, possibly none. They always end with
    /// a complete report.
    pub fn read(&mut self, out: &mut Vec<Event>) -> io::Result<()> {
        let start = out.len();
        loop {
            match self.file.read(&mut self.buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    for c in self.buf[..n].chunks_exact(size_of::<libc::input_event>()) {
                        // SAFETY: the kernel writes whole `input_event`s, plain old data.
                        let e: libc::input_event = unsafe { std::ptr::read_unaligned(c.as_ptr().cast()) };
                        out.push(Event {
                            time: e.time.tv_sec as u64 * 1_000_000 + e.time.tv_usec as u64,
                            kind: e.type_, code: e.code, value: e.value,
                        });
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        // The kernel lost events: ask for the state instead of guessing it.
        let is = |e: &Event, code| e.kind == EV_SYN && e.code == code;
        if let Some(lost) = out[start..].iter().position(|e| is(e, SYN_DROPPED)) {
            let time = out[out.len() - 1].time;
            let complete = out[start..start + lost].iter().rposition(|e| is(e, SYN_REPORT)).map_or(0, |i| i + 1);
            out.truncate(start + complete);
            out.extend(self.state(time)?);
        }
        Ok(())
    }

    /// The state of every finger and button, as a report that leads to it.
    pub fn state(&self, time: Time) -> io::Result<Vec<Event>> {
        #[repr(C)]
        struct Slots {
            code: u32,
            values: [i32; SLOTS],
        }
        let mut out = Vec::new();
        let codes = [ABS_MT_TRACKING_ID, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_TOUCH_MAJOR];
        for code in codes {
            let mut s = Slots { code: code.into(), values: [-1; SLOTS] };
            ioctl_ptr(&self.file, ior(b'E', 0x0a, size_of::<Slots>()), &mut s)?;
            for (slot, value) in (0..).zip(s.values) {
                out.push(Event { time, kind: EV_ABS, code: ABS_MT_SLOT, value: slot });
                out.push(Event { time, kind: EV_ABS, code, value });
            }
        }
        // Which slot the next events refer to: struct input_absinfo.value.
        let mut info = [0i32; 6];
        ioctl_ptr(&self.file, ior(b'E', 0x40 + ABS_MT_SLOT as u8, size_of_val(&info)), &mut info)?;
        out.push(Event { time, kind: EV_ABS, code: ABS_MT_SLOT, value: info[0] });
        let mut keys = [0u8; 96];
        ioctl_ptr(&self.file, ior(b'E', 0x18, keys.len()), &mut keys)?;
        for code in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
            let value = keys[code as usize / 8] >> (code % 8) & 1;
            out.push(Event { time, kind: EV_KEY, code, value: value.into() });
        }
        out.push(Event { time, kind: EV_SYN, code: SYN_REPORT, value: 0 });
        Ok(out)
    }
}

// -------------------------------------------------------- virtual devices --

#[repr(C)]
struct UinputSetup {
    bus: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct UinputAbsSetup {
    code: u16,
    /// value, minimum, maximum, fuzz, flat, resolution
    info: [i32; 6],
}

struct Virtual {
    file: File,
}

/// Whether virtual devices can be created at all.
pub fn try_virtual() -> io::Result<()> {
    Virtual::new().map(|_| ())
}

impl Virtual {
    fn new() -> io::Result<Self> {
        let file = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uinput")?;
        Ok(Self { file })
    }

    fn allow(&self, set: c_ulong, kind: u16, codes: &[u16]) -> io::Result<()> {
        ioctl_int(&self.file, UI_SET_EVBIT, kind.into())?;
        for &c in codes {
            ioctl_int(&self.file, set, c.into())?;
        }
        Ok(())
    }

    fn create(&self, name: &str, id: [u16; 3]) -> io::Result<()> {
        let mut s = UinputSetup { bus: id[0], vendor: id[1], product: id[2], version: 1, name: [0; 80], ff_effects_max: 0 };
        s.name[..name.len()].copy_from_slice(name.as_bytes());
        ioctl_ptr(&self.file, UI_DEV_SETUP, &mut s)?;
        ioctl_int(&self.file, UI_DEV_CREATE, 0)?;
        Ok(())
    }

    /// Send one frame.
    fn send(&mut self, events: &[(u16, u16, i32)]) -> io::Result<()> {
        let size = size_of::<libc::input_event>();
        let mut bytes = Vec::with_capacity((events.len() + 1) * size);
        for &(kind, code, value) in events.iter().chain(&[(EV_SYN, SYN_REPORT, 0)]) {
            let e = libc::input_event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, type_: kind, code, value };
            // SAFETY: `input_event` is plain old data without padding.
            bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(std::ptr::addr_of!(e).cast::<u8>(), size) });
        }
        self.file.write_all(&bytes)
    }
}

/// Passes on pointer movement and buttons while the real mouse is grabbed.
pub struct VirtualMouse(Virtual);

impl VirtualMouse {
    pub fn new() -> io::Result<Self> {
        let v = Virtual::new()?;
        let buttons: Vec<u16> = (BTN_LEFT..BTN_LEFT + 5).collect();
        v.allow(UI_SET_KEYBIT, EV_KEY, &buttons)?;
        v.allow(UI_SET_RELBIT, EV_REL, &[REL_X, REL_Y])?;
        v.create("Fingerglide Pointer", [BUS_BLUETOOTH, 0x1209, 0x0001])?;
        Ok(Self(v))
    }

    pub fn moved(&mut self, dx: i32, dy: i32) -> io::Result<()> {
        self.0.send(&[(EV_REL, REL_X, dx), (EV_REL, REL_Y, dy)])
    }

    pub fn button(&mut self, button: Button, down: bool) -> io::Result<()> {
        let code = match button {
            Button::Left => BTN_LEFT,
            Button::Middle => BTN_MIDDLE,
            Button::Right => BTN_RIGHT,
        };
        self.0.send(&[(EV_KEY, code, down.into())])
    }
}

/// Presses the keys that switch windows. If this program ends, the kernel
/// releases them.
pub struct VirtualKeys(Virtual);

impl VirtualKeys {
    pub fn new() -> io::Result<Self> {
        let v = Virtual::new()?;
        v.allow(UI_SET_KEYBIT, EV_KEY, &[KEY_LEFTALT, KEY_LEFTSHIFT, KEY_TAB])?;
        v.create("Fingerglide Keys", [BUS_BLUETOOTH, 0x1209, 0x0003])?;
        Ok(Self(v))
    }

    pub fn send(&mut self, key: Key, down: bool) -> io::Result<()> {
        let code = match key {
            Key::Alt => KEY_LEFTALT,
            Key::Shift => KEY_LEFTSHIFT,
            Key::Tab => KEY_TAB,
        };
        self.0.send(&[(EV_KEY, code, down.into())])
    }
}

/// Side of the virtual touchpad in mm. Far larger than any real one, so that
/// no scroll reaches an edge.
const PAD_MM: f64 = 1000.0;
/// Units per mm: finer than the mouse's own 40, so that no movement is lost.
const PAD_RES: f64 = 100.0;
/// Side by side and close together: libinput never takes this for a pinch.
const FINGER_GAP_MM: f64 = 20.0;

/// A touchpad with two fingers that only ever move in parallel.
pub struct VirtualTouchpad {
    dev: Virtual,
    pos: (f64, f64),
    next_id: i32,
}

impl VirtualTouchpad {
    pub fn new() -> io::Result<Self> {
        let v = Virtual::new()?;
        // With a right button and no BUTTONPAD property it is a touchpad with
        // separate buttons, for which libinput skips its thumb detection.
        v.allow(UI_SET_KEYBIT, EV_KEY, &[BTN_LEFT, BTN_RIGHT, BTN_TOUCH, BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP])?;
        v.allow(UI_SET_ABSBIT, EV_ABS, &[ABS_X, ABS_Y, ABS_MT_SLOT, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_TRACKING_ID])?;
        ioctl_int(&v.file, UI_SET_PROPBIT, INPUT_PROP_POINTER)?;
        let side = [0, 0, (PAD_MM * PAD_RES) as i32, 0, 0, PAD_RES as i32];
        for (code, info) in [
            (ABS_X, side), (ABS_Y, side), (ABS_MT_POSITION_X, side), (ABS_MT_POSITION_Y, side),
            (ABS_MT_SLOT, [0, 0, 1, 0, 0, 0]), (ABS_MT_TRACKING_ID, [0, 0, 65535, 0, 0, 0]),
        ] {
            ioctl_ptr(&v.file, UI_ABS_SETUP, &mut UinputAbsSetup { code, info })?;
        }
        v.create("Fingerglide Touchpad", [BUS_BLUETOOTH, 0x1209, 0x0002])?;
        Ok(Self { dev: v, pos: (0.0, 0.0), next_id: 0 })
    }

    pub fn send(&mut self, o: Out) -> io::Result<()> {
        let mut ev = Vec::with_capacity(12);
        match o {
            Out::Down => {
                self.pos = (PAD_MM / 2.0, PAD_MM / 2.0);
                for slot in 0..2 {
                    ev.push((EV_ABS, ABS_MT_SLOT, slot));
                    ev.push((EV_ABS, ABS_MT_TRACKING_ID, self.next_id));
                    self.next_id = (self.next_id + 1) % 65536;
                    self.push_position(slot, &mut ev);
                }
                ev.extend([(EV_KEY, BTN_TOUCH, 1), (EV_KEY, BTN_TOOL_DOUBLETAP, 1)]);
            }
            Out::Move { dx, dy } => {
                let end = PAD_MM - PRIMER_MM - FINGER_GAP_MM;
                self.pos = ((self.pos.0 + dx).clamp(FINGER_GAP_MM, end), (self.pos.1 + dy).clamp(FINGER_GAP_MM, end));
                for slot in 0..2 {
                    ev.push((EV_ABS, ABS_MT_SLOT, slot));
                    self.push_position(slot, &mut ev);
                }
            }
            Out::Up => {
                for slot in 0..2 {
                    ev.extend([(EV_ABS, ABS_MT_SLOT, slot), (EV_ABS, ABS_MT_TRACKING_ID, -1)]);
                }
                ev.extend([(EV_KEY, BTN_TOUCH, 0), (EV_KEY, BTN_TOOL_DOUBLETAP, 0)]);
            }
        }
        self.dev.send(&ev)
    }

    fn push_position(&self, slot: i32, ev: &mut Vec<(u16, u16, i32)>) {
        let x = ((self.pos.0 + f64::from(slot) * FINGER_GAP_MM - FINGER_GAP_MM / 2.0) * PAD_RES).round() as i32;
        let y = (self.pos.1 * PAD_RES).round() as i32;
        ev.extend([(EV_ABS, ABS_MT_POSITION_X, x), (EV_ABS, ABS_MT_POSITION_Y, y)]);
        if slot == 0 {
            ev.extend([(EV_ABS, ABS_X, x), (EV_ABS, ABS_Y, y)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_magic_mouse_and_notices_when_it_reports_no_touches() {
        let dir = std::env::temp_dir().join(format!("fingerglide-inputs-{}", std::process::id()));
        let add = |event: &str, vendor: &str, product: &str, abs: &str| {
            let device = dir.join(event).join("device");
            for (file, text) in [("id/vendor", vendor), ("id/product", product), ("capabilities/abs", abs)] {
                let path = device.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, format!("{text}\n")).unwrap();
            }
        };
        let mut seen = vec![find_mouse_in(&dir)];
        add("event3", "046d", "c52b", "673800001000003");
        seen.push(find_mouse_in(&dir));
        add("event4", "004c", "0323", "0");
        seen.push(find_mouse_in(&dir));
        add("event7", "004c", "0323", "673800001000003");
        seen.push(find_mouse_in(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
        let mouse = Found::Mouse("/dev/input/event7".into());
        assert_eq!(seen, [Found::Nothing, Found::Nothing, Found::WithoutTouches, mouse]);
    }
}
