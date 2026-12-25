//! Reading the mouse (evdev) and creating virtual devices (uinput), directly
//! on the kernel interfaces so the program has no dependency besides libc.

use crate::engine::{Contact, Out, PRIMER_MM};
use libc::{c_int, c_ulong};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_REL: u16 = 2;
pub const EV_ABS: u16 = 3;
pub const SYN_REPORT: u16 = 0;
pub const SYN_DROPPED: u16 = 3;
pub const REL_X: u16 = 0;
pub const REL_Y: u16 = 1;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_TOUCH_MAJOR: u16 = 0x30;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub time: u64,
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

// ------------------------------------------------------------------ mouse --

/// USB and Bluetooth vendor ids of Apple, and the Magic Mouse product ids.
const VENDORS: [&str; 2] = ["004c", "05ac"];
const PRODUCTS: [&str; 3] = ["0323", "0269", "030d"];

/// Event node of the first connected Magic Mouse that reports touches.
pub fn find_mouse() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir("/sys/class/input").ok()?.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter(|e| {
            let read = |p: &str| std::fs::read_to_string(e.path().join("device").join(p)).unwrap_or_default().trim().to_string();
            let touch = read("capabilities/abs").split(' ').next()
                .and_then(|w| u64::from_str_radix(w, 16).ok())
                .is_some_and(|bits| bits >> ABS_MT_POSITION_X & 1 == 1);
            touch && VENDORS.contains(&read("id/vendor").as_str()) && PRODUCTS.contains(&read("id/product").as_str())
        })
        .map(|e| Path::new("/dev/input").join(e.file_name()))
        .collect();
    found.sort();
    found.into_iter().next()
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

    /// Events waiting right now, possibly none.
    pub fn read(&mut self, out: &mut Vec<Event>) -> io::Result<()> {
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
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Mouse buttons held right now.
    pub fn held_buttons(&self) -> io::Result<Vec<u16>> {
        let mut bits = [0u8; 96];
        ioctl_ptr(&self.file, ior(b'E', 0x18, bits.len()), &mut bits)?;
        Ok((BTN_LEFT..BTN_LEFT + 8).filter(|&c| bits[c as usize / 8] >> (c % 8) & 1 == 1).collect())
    }

    /// The kernel's view of every finger, as the events that lead to it.
    pub fn touch_state(&self, time: u64) -> io::Result<Vec<Event>> {
        #[repr(C)]
        struct Slots {
            code: u32,
            values: [i32; SLOTS],
        }
        let read = |code: u16| -> io::Result<[i32; SLOTS]> {
            let mut s = Slots { code: code.into(), values: [-1; SLOTS] };
            ioctl_ptr(&self.file, ior(b'E', 0x0a, size_of::<Slots>()), &mut s)?;
            Ok(s.values)
        };
        let (ids, xs, ys) = (read(ABS_MT_TRACKING_ID)?, read(ABS_MT_POSITION_X)?, read(ABS_MT_POSITION_Y)?);
        let sizes = read(ABS_MT_TOUCH_MAJOR)?;
        // Which slot the next events refer to: struct input_absinfo.value.
        let mut info = [0i32; 6];
        ioctl_ptr(&self.file, ior(b'E', 0x40 + ABS_MT_SLOT as u8, size_of_val(&info)), &mut info)?;
        let abs = |code, value| Event { time, kind: EV_ABS, code, value };
        let mut out = Vec::new();
        for i in 0..SLOTS {
            out.extend([
                abs(ABS_MT_SLOT, i as i32), abs(ABS_MT_TRACKING_ID, ids[i]),
                abs(ABS_MT_POSITION_X, xs[i]), abs(ABS_MT_POSITION_Y, ys[i]),
                abs(ABS_MT_TOUCH_MAJOR, sizes[i]),
            ]);
        }
        out.push(abs(ABS_MT_SLOT, info[0]));
        Ok(out)
    }
}

pub const SLOTS: usize = 16;
/// Touch units per mm. The driver declares the two sizes of the surface
/// (51.52 x 90.56 mm) the wrong way round, so its own resolution is unusable.
const X_PER_MM: f64 = (1258 + 1100) as f64 / 51.52;
const Y_PER_MM: f64 = (2047 + 1589) as f64 / 90.56;

/// A deliberate middle click: pressed this soon after touching down, this close
/// to the centre line, without having moved further than this. Ordinary clicks
/// land 8 mm or more to the side and come 0.1 s after touching down; fingers
/// that rested on the centre by accident had been there for over 2 s.
const FRESH: u64 = 500_000;
const CENTRE_MM: f64 = 4.0;
const FRESH_MOVED_MM: f64 = 3.0;
/// Two fingertips next to each other are at most this far apart along the
/// mouse (9 mm when recorded); anything further back is the thumb or the hand.
const PAIR_MM: f64 = 15.0;

/// Follows the multitouch events and knows where every finger is.
#[derive(Default)]
pub struct Touches {
    slot: usize,
    fingers: [(i32, i32, i32); SLOTS],
    /// Length of each contact, in the driver's 0.01 mm.
    sizes: [i32; SLOTS],
    /// When each finger touched down, and where along the mouse (once known).
    landed: [(u64, Option<i32>); SLOTS],
    started: bool,
}

impl Touches {
    /// Returns true for a multitouch event.
    pub fn feed(&mut self, e: &Event) -> bool {
        if !self.started {
            self.started = true;
            self.fingers = [(-1, 0, 0); SLOTS];
        }
        if e.kind != EV_ABS {
            return false;
        }
        match e.code {
            ABS_MT_SLOT => self.slot = (e.value.max(0) as usize).min(SLOTS - 1),
            ABS_MT_TRACKING_ID => {
                if e.value >= 0 && self.fingers[self.slot].0 != e.value {
                    self.landed[self.slot] = (e.time, None);
                }
                self.fingers[self.slot].0 = e.value;
            }
            ABS_MT_TOUCH_MAJOR => self.sizes[self.slot] = e.value,
            ABS_MT_POSITION_X => self.fingers[self.slot].1 = e.value,
            ABS_MT_POSITION_Y => self.fingers[self.slot].2 = e.value,
            _ => {}
        }
        true
    }

    /// Call at the end of a report, when all positions are complete.
    pub fn end_report(&mut self) {
        for (l, f) in self.landed.iter_mut().zip(&self.fingers) {
            l.1.get_or_insert(f.2);
        }
    }

    /// Whether a finger has just come down on the centre line and stayed
    /// where it landed, as opposed to resting there or scrolling.
    pub fn fresh_in_centre(&self, t: u64) -> bool {
        self.started && self.fingers.iter().zip(&self.landed).any(|(f, l)| {
            let moved = f64::from(f.2 - l.1.unwrap_or(f.2)) / Y_PER_MM;
            f.0 >= 0 && t.saturating_sub(l.0) <= FRESH
                && f64::from(f.1).abs() / X_PER_MM <= CENTRE_MM && moved.abs() <= FRESH_MOVED_MM
        })
    }

    /// With a finger on each half, as for pressing both buttons of an ordinary
    /// mouse: how firmly the right one presses, as the length of its contact
    /// in 0.01 mm. The right one is what matters, because it tends to stay on
    /// the mouse while the left one clicks alone.
    pub fn right_beside_left(&self) -> Option<i32> {
        let on = || self.fingers.iter().zip(&self.sizes).filter(|(f, _)| self.started && f.0 >= 0);
        on().filter(|(r, _)| r.1 > 0)
            .filter(|(r, _)| on().any(|(l, _)| l.1 < 0 && f64::from((l.2 - r.2).abs()) / Y_PER_MM <= PAIR_MM))
            .map(|(_, &size)| size).max()
    }

    pub fn contacts(&self) -> Vec<Contact> {
        if !self.started {
            return Vec::new();
        }
        self.fingers.iter().filter(|f| f.0 >= 0)
            .map(|&(id, x, y)| Contact { id, x: f64::from(x) / X_PER_MM, y: f64::from(y) / Y_PER_MM })
            .collect()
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
            bytes.extend_from_slice(unsafe { std::slice::from_raw_parts((&raw const e).cast::<u8>(), size) });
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
        v.create("Glidemouse Pointer", [BUS_BLUETOOTH, 0x1209, 0x0001])?;
        Ok(Self(v))
    }

    pub fn send(&mut self, events: &[(u16, u16, i32)]) -> io::Result<()> {
        self.0.send(events)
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
        v.create("Glidemouse Touchpad", [BUS_BLUETOOTH, 0x1209, 0x0002])?;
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
