//! When a finger scrolls: it has moved, and does more than drift.
//!
//! Fingers at the edge hold the mouse and never start a scroll, and nothing
//! scrolls during a click. A scroll stays up and down or sideways once its
//! movement as a whole is that straight, and moves freely until then. It ends
//! when the finger lifts, comes to rest or clicks.

use crate::hand::{Report, Time, MS};

/// Movement is forgotten with this time constant, so that the slow drift of a
/// resting finger never adds up to a scroll.
const FORGET_S: f64 = 0.5;
/// A finger that stays within `STILL_MM` this long has come to rest.
const REST: Time = 400 * MS;
const STILL_MM: f64 = 0.3;
/// This many times more movement along one axis keeps the scroll on it.
const AXIS_RATIO: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Axis {
    Vertical,
    Horizontal,
    Free,
}

impl Axis {
    fn of(d: (f64, f64)) -> Self {
        let (x, y) = (d.0.abs(), d.1.abs());
        if y > AXIS_RATIO * x {
            Axis::Vertical
        } else if x > AXIS_RATIO * y {
            Axis::Horizontal
        } else {
            Axis::Free
        }
    }

    fn keep(self, d: (f64, f64)) -> (f64, f64) {
        match self {
            Axis::Vertical => (0.0, d.1),
            Axis::Horizontal => (d.0, 0.0),
            Axis::Free => d,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Why {
    Lifted,
    Rested,
    Clicked,
}

/// Movements are in mm of finger travel.
#[derive(Debug, Clone, PartialEq)]
pub enum Scroll {
    Start { towards: (f64, f64) },
    By(f64, f64),
    End(Why),
}

struct Track {
    id: i32,
    at: (f64, f64),
    seen: Time,
    /// Resting: where movement is measured from; it slowly follows the finger.
    /// Scrolling: where the finger last made progress, and when.
    from: (f64, f64),
    since: Time,
    scrolls: bool,
}

pub struct Scrolls {
    /// Movement that starts a scroll, in mm.
    threshold: f64,
    tracks: Vec<Track>,
    /// The scroll in progress: its axis, and its movement so far.
    axis: Option<Axis>,
    total: (f64, f64),
}

impl Scrolls {
    pub fn new(threshold: f64) -> Self {
        Self { threshold, tracks: Vec::new(), axis: None, total: (0.0, 0.0) }
    }

    pub fn report(&mut self, r: &Report, mut out: impl FnMut(Scroll)) {
        let t = r.time;
        self.tracks.retain(|k| r.fingers.iter().any(|f| f.id == k.id));
        let (mut sum, mut n) = ((0.0, 0.0), 0.0);
        for f in &r.fingers {
            let at = (f.x, f.y);
            let Some(k) = self.tracks.iter_mut().find(|k| k.id == f.id) else {
                self.tracks.push(Track { id: f.id, at, seen: t, from: at, since: t, scrolls: false });
                continue;
            };
            let step = (at.0 - k.at.0, at.1 - k.at.1);
            let dt = t.saturating_sub(k.seen) as f64 / 1e6;
            (k.at, k.seen) = (at, t);
            if r.clicked {
                (k.scrolls, k.from) = (false, at);
                continue;
            }
            let moved = (at.0 - k.from.0, at.1 - k.from.1);
            let far = moved.0.hypot(moved.1);
            if k.scrolls {
                if far > STILL_MM {
                    (k.from, k.since) = (at, t);
                }
                sum = (sum.0 + step.0, sum.1 + step.1);
                n += 1.0;
            } else if far > self.threshold && !f.at_the_edge() {
                (k.scrolls, k.from, k.since) = (true, at, t);
                if self.axis.is_none() {
                    let axis = Axis::of(moved);
                    (self.axis, self.total) = (Some(axis), moved);
                    out(Scroll::Start { towards: axis.keep(moved) });
                }
            } else {
                let follow = 1.0 - (-dt / FORGET_S).exp();
                k.from = (k.from.0 + moved.0 * follow, k.from.1 + moved.1 * follow);
            }
        }
        if let (Some(mut axis), true) = (self.axis, n > 0.0) {
            let step = (sum.0 / n, sum.1 / n);
            self.total = (self.total.0 + step.0, self.total.1 + step.1);
            if axis == Axis::Free {
                axis = Axis::of(self.total);
                self.axis = Some(axis);
            }
            let (dx, dy) = axis.keep(step);
            out(Scroll::By(dx, dy));
        }
        self.end_if_idle(if r.clicked { Why::Clicked } else { Why::Lifted }, &mut out);
        self.tick(t, out);
    }

    /// Next instant at which `tick` has something to do: the kernel stays
    /// silent while a finger does not move at all.
    pub fn deadline(&self) -> Option<Time> {
        self.tracks.iter().filter(|k| k.scrolls).map(|k| k.since + REST).min()
    }

    pub fn tick(&mut self, t: Time, mut out: impl FnMut(Scroll)) {
        for k in self.tracks.iter_mut().filter(|k| k.scrolls && t >= k.since + REST) {
            (k.scrolls, k.from) = (false, k.at);
        }
        self.end_if_idle(Why::Rested, &mut out);
    }

    fn end_if_idle(&mut self, why: Why, out: &mut impl FnMut(Scroll)) {
        if self.axis.is_some() && !self.tracks.iter().any(|k| k.scrolls) {
            self.axis = None;
            out(Scroll::End(why));
        }
    }
}
