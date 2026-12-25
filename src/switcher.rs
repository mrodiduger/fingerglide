//! Turns swipes into the keys that switch windows: Alt stays down while the
//! switcher is open, Tab goes on by one window and Shift+Tab goes back.

use crate::gesture::Gesture;
use crate::hand::{Time, MS};

/// The switcher stays open this long after a swipe, so that another swipe can
/// go one window further. Then the chosen window opens.
const STAY: Time = 400 * MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Alt,
    Shift,
    Tab,
}

#[derive(Default)]
pub struct Switcher {
    open: bool,
    closes: Option<Time>,
}

impl Switcher {
    /// Calls `out` with every key that goes down (true) or up (false).
    pub fn gesture(&mut self, g: &Gesture, t: Time, mut out: impl FnMut(Key, bool)) {
        match *g {
            Gesture::Swipe { right } => {
                if !self.open {
                    out(Key::Alt, true);
                }
                (self.open, self.closes) = (true, None);
                if !right {
                    out(Key::Shift, true);
                }
                out(Key::Tab, true);
                out(Key::Tab, false);
                if !right {
                    out(Key::Shift, false);
                }
            }
            // Do not close while another swipe is on its way.
            Gesture::SwipeBegins => self.closes = None,
            Gesture::SwipeOver => self.closes = Some(t + STAY),
            _ => {}
        }
    }

    /// Next instant at which `tick` has something to do.
    pub fn deadline(&self) -> Option<Time> {
        self.closes.filter(|_| self.open)
    }

    pub fn tick(&mut self, t: Time, out: impl FnMut(Key, bool)) {
        if self.deadline().is_some_and(|d| t >= d) {
            self.close(out);
        }
    }

    /// Opens the chosen window now, if the switcher is open.
    pub fn close(&mut self, mut out: impl FnMut(Key, bool)) {
        if std::mem::take(&mut self.open) {
            self.closes = None;
            out(Key::Alt, false);
        }
    }
}
