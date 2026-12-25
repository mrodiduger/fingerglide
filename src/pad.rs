//! Turns scrolls into two virtual touchpad fingers that libinput accepts.
//! This is the only place that knows about libinput's touchpad rules (1.31):
//! * two touches that move < 1.3 mm and lift quickly are a tap (right click),
//! * a scroll starts only after both touches moved 1.5 mm, and that part of
//!   the movement is swallowed,
//! * movement that grows by > 7 mm, or exceeds 20 mm, per 12 ms is discarded
//!   as a glitch. Bluetooth delivers reports in bunches, so output has to be
//!   spaced evenly rather than sent as it arrives.

use crate::hand::{Time, MS};
use crate::gesture::{Gesture, Why};

/// Spacing of virtual touchpad frames.
const FRAME: Time = 7 * MS;
/// First movement: past the 1.5 mm that is swallowed and the 1.3 mm of a tap.
pub const PRIMER_MM: f64 = 1.7;
/// Limits per 12 ms, kept below libinput's 20 mm and +7 mm.
const STEP_MAX_MM: f64 = 17.0;
const STEP_GROWTH_MM: f64 = 5.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Out {
    Down,
    Move { dx: f64, dy: f64 },
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Up,
    /// About to touch down, then move by this much.
    Landing(f64, f64),
    /// Fingers are down; this first movement is still to be sent.
    Primed(f64, f64),
    Moving,
}

pub struct Pad {
    /// Scroll distance per finger distance.
    speed: f64,
    state: State,
    /// Movement not sent yet, in mm.
    pending: (f64, f64),
    ending: bool,
    last_out: Time,
    /// Size of the last step, per 12 ms.
    last_step: f64,
}

impl Pad {
    pub fn new(speed: f64) -> Self {
        Self { speed, state: State::Up, pending: (0.0, 0.0), ending: false, last_out: 0, last_step: 0.0 }
    }

    pub fn gesture(&mut self, g: &Gesture) {
        match *g {
            Gesture::Start { towards: (x, y) } => {
                self.ending = false;
                // Otherwise the previous scroll is still draining: carry on.
                if self.state == State::Up {
                    let k = PRIMER_MM / x.hypot(y).max(1e-6);
                    self.state = State::Landing(x * k, y * k);
                }
            }
            Gesture::By(dx, dy) => {
                self.pending = (self.pending.0 + dx * self.speed, self.pending.1 + dy * self.speed);
            }
            Gesture::End(why) => {
                self.ending = self.state != State::Up;
                if matches!(why, Why::Clicked | Why::Swiped) {
                    self.pending = (0.0, 0.0);
                }
            }
            Gesture::SwipeBegins | Gesture::Swipe { .. } | Gesture::SwipeOver => {}
        }
    }

    /// Next instant at which `tick` has something to do.
    pub fn deadline(&self) -> Option<Time> {
        match self.state {
            State::Up => None,
            State::Landing(..) => Some(0),
            State::Moving if !self.ending && self.pending == (0.0, 0.0) => None,
            _ => Some(self.last_out + FRAME),
        }
    }

    /// Calls `out` with every touchpad frame due at `t`.
    pub fn tick(&mut self, t: Time, mut out: impl FnMut(Out)) {
        if let State::Landing(dx, dy) = self.state {
            out(Out::Down);
            self.state = State::Primed(dx, dy);
            self.last_out = t;
            return;
        }
        if self.state == State::Up || t < self.last_out + FRAME {
            return;
        }
        // libinput compares speeds, so scale the limits to the real interval.
        // It stops comparing after 30 ms; cap there to keep a lull harmless.
        let scale = (t - self.last_out).min(24 * MS) as f64 / (12 * MS) as f64;
        self.last_out = t;
        if let State::Primed(dx, dy) = self.state {
            out(Out::Move { dx, dy });
            self.state = State::Moving;
            self.last_step = PRIMER_MM / scale;
            return;
        }
        let (x, y) = self.pending;
        let len = x.hypot(y);
        if len > 0.0 {
            let max = (self.last_step + STEP_GROWTH_MM).min(STEP_MAX_MM) * scale;
            let k = (max / len).min(1.0);
            self.pending = if k < 1.0 { (x - x * k, y - y * k) } else { (0.0, 0.0) };
            out(Out::Move { dx: x * k, dy: y * k });
            self.last_step = len * k / scale;
        }
        if self.ending && self.pending == (0.0, 0.0) {
            out(Out::Up);
            self.state = State::Up;
            self.ending = false;
        }
    }
}
