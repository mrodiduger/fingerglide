//! What the hand is doing, as plain facts. Every report of the mouse becomes
//! one `Report`; clicks and scrolls are decided from nothing else.

/// Microseconds on the monotonic clock.
pub type Time = u64;
pub const MS: Time = 1_000;

/// Fingers further out hold the mouse. Of 29 recorded scrolls that began out
/// here none was a real one; of 274 further in, 125 went on for over 8 mm.
const EDGE_MM: f64 = 21.0;
/// Contacts this far behind the foremost one are the thumb or the palm.
const HAND_MM: f64 = 15.0;

/// Touch units per mm. The driver declares the two sizes of the surface
/// (51.52 x 90.56 mm) the wrong way round, so its own resolution is unusable.
const X_PER_MM: f64 = (1258 + 1100) as f64 / 51.52;
const Y_PER_MM: f64 = (2047 + 1589) as f64 / 90.56;
const LENGTH_PER_MM: f64 = 100.0;
/// The mouse sends positions as signed 12-bit numbers. Nothing real is beyond
/// them, and a made-up recording must not scroll for hours with one jump.
const FARTHEST: i32 = 2047;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Finger {
    pub id: i32,
    /// From the centre line, right is positive, in mm.
    pub x: f64,
    /// Towards the back of the mouse is positive, in mm.
    pub y: f64,
    /// Length of the contact in mm; 0 while the finger is leaving.
    pub length: f64,
}

impl Finger {
    pub fn at_the_edge(&self) -> bool {
        self.x.abs() >= EDGE_MM
    }
}

/// Everything the mouse says at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub time: Time,
    /// Movement of the mouse, in its own counts.
    pub moved: (i32, i32),
    /// The mouse has a single switch.
    pub clicked: bool,
    /// Mouse and driver take the click for a right click. They know how firmly
    /// each finger lies there, which is not passed on otherwise.
    pub right: bool,
    pub fingers: Vec<Finger>,
}

impl Report {
    /// The fingers that can click: not the thumb, the palm or a leaving finger.
    pub fn fingertips(&self) -> impl Iterator<Item = &Finger> {
        let touching = || self.fingers.iter().filter(|f| f.length > 0.0);
        let front = touching().map(|f| f.y).fold(f64::INFINITY, f64::min);
        touching().filter(move |f| f.y <= front + HAND_MM)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub time: Time,
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_REL: u16 = 2;
pub const EV_ABS: u16 = 3;
pub const SYN_REPORT: u16 = 0;
pub const REL_X: u16 = 0;
pub const REL_Y: u16 = 1;
pub const ABS_MT_SLOT: u16 = 0x2f;
pub const ABS_MT_TOUCH_MAJOR: u16 = 0x30;
pub const ABS_MT_POSITION_X: u16 = 0x35;
pub const ABS_MT_POSITION_Y: u16 = 0x36;
pub const ABS_MT_TRACKING_ID: u16 = 0x39;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
pub const SLOTS: usize = 16;

/// Puts the kernel's events together to reports.
pub struct Reader {
    slot: usize,
    /// Tracking id (negative without a finger), x, y, length in driver units.
    slots: [[i32; 4]; SLOTS],
    buttons: u8,
    moved: (i32, i32),
}

impl Default for Reader {
    fn default() -> Self {
        Self { slot: 0, slots: [[-1, 0, 0, 0]; SLOTS], buttons: 0, moved: (0, 0) }
    }
}

impl Reader {
    /// Returns the report that this event completes, if it does. The driver's
    /// own scroll steps are not part of it: this program replaces them.
    pub fn feed(&mut self, e: &Event) -> Option<Report> {
        match (e.kind, e.code) {
            (EV_ABS, ABS_MT_SLOT) => self.slot = (e.value.max(0) as usize).min(SLOTS - 1),
            (EV_ABS, ABS_MT_TRACKING_ID) => self.slots[self.slot][0] = e.value,
            (EV_ABS, ABS_MT_POSITION_X) => self.slots[self.slot][1] = e.value.clamp(-FARTHEST, FARTHEST),
            (EV_ABS, ABS_MT_POSITION_Y) => self.slots[self.slot][2] = e.value.clamp(-FARTHEST, FARTHEST),
            (EV_ABS, ABS_MT_TOUCH_MAJOR) => self.slots[self.slot][3] = e.value,
            (EV_REL, REL_X) => self.moved.0 = self.moved.0.saturating_add(e.value),
            (EV_REL, REL_Y) => self.moved.1 = self.moved.1.saturating_add(e.value),
            (EV_KEY, BTN_LEFT | BTN_RIGHT | BTN_MIDDLE) => {
                let bit = 1 << (e.code - BTN_LEFT);
                self.buttons = if e.value == 0 { self.buttons & !bit } else { self.buttons | bit };
            }
            (EV_SYN, SYN_REPORT) => {
                return Some(Report {
                    time: e.time,
                    moved: std::mem::take(&mut self.moved),
                    clicked: self.buttons != 0,
                    right: self.buttons & (1 << (BTN_RIGHT - BTN_LEFT)) != 0,
                    fingers: self.slots.iter().filter(|s| s[0] >= 0).map(|&[id, x, y, length]| Finger {
                        id,
                        x: f64::from(x) / X_PER_MM,
                        y: f64::from(y) / Y_PER_MM,
                        length: f64::from(length) / LENGTH_PER_MM,
                    }).collect(),
                });
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_become_reports_in_mm() {
        let mut r = Reader::default();
        let mut feed = |kind, code, value| r.feed(&Event { time: 7, kind, code, value });
        // A finger, movement, the driver's scroll steps and its middle button.
        for (kind, code, value) in [(3, 47, 1), (3, 57, 9), (3, 48, 808), (3, 53, -362), (3, 54, -711),
            (2, 0, 5), (2, 1, -3), (2, 8, 1), (2, 11, 24), (1, 0x112, 1)] {
            assert_eq!(feed(kind, code, value), None);
        }
        let report = feed(0, 0, 0).unwrap();
        assert_eq!((report.time, report.moved, report.clicked, report.right, report.fingers.len()), (7, (5, -3), true, false, 1));
        let f = report.fingers[0];
        assert!((f.x + 7.91).abs() < 0.01 && (f.y + 17.71).abs() < 0.01 && f.length == 8.08, "{f:?}");
        feed(1, 0x112, 0);
        feed(1, 0x111, 1);
        assert!(feed(0, 0, 0).is_some_and(|r| r.clicked && r.right));
        feed(1, 0x111, 0);
        feed(3, 57, -1);
        assert_eq!(feed(0, 0, 0).unwrap(), Report { time: 7, ..Report::default() });
    }

    #[test]
    fn thumb_palm_and_leaving_fingers_are_not_fingertips() {
        let f = |x, y, length| Finger { id: 1, x, y, length };
        let report = Report { fingers: vec![f(-14.0, -18.0, 8.0), f(23.0, -21.0, 5.0), f(-23.9, 15.8, 7.8), f(10.0, -30.0, 0.0)], ..Report::default() };
        assert_eq!(report.fingertips().map(|f| f.x).collect::<Vec<_>>(), [-14.0, 23.0]);
    }
}
