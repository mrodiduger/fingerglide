//! What moving fingers mean: a scroll or a swipe.
//!
//! A finger that moves, and does more than drift, scrolls. Fingers at the edge
//! hold the mouse and never start a scroll, and nothing scrolls during a click.
//! A button held longer is no click but selects or drags; that can scroll.
//! A scroll stays up and down or sideways once its movement as a whole is that
//! straight, and moves freely until then. It ends when the finger lifts, comes
//! to rest or clicks.
//!
//! Two fingers that set off sideways together do not scroll. If both go far
//! enough, it is a swipe. In 20 recorded swipes the second finger followed
//! within 135 ms and went at least 7.7 mm; when one finger scrolled sideways,
//! the other did not move at all.

use crate::hand::{Report, Time, MS};

/// Movement is forgotten with this time constant, so that the slow drift of a
/// resting finger never adds up to a scroll.
const FORGET_S: f64 = 0.5;
/// A finger that stays within `STILL_MM` this long has come to rest.
const REST: Time = 400 * MS;
const STILL_MM: f64 = 0.3;
/// A button held longer than this is not a click: 393 of 398 recorded clicks
/// were shorter. In the other five no finger strayed by even 1 mm.
const CLICK: Time = 250 * MS;
/// This many times more movement along one axis keeps the scroll on it.
const AXIS_RATIO: f64 = 2.0;
/// Fingers that start within this time of each other move together. With a
/// second finger on the mouse, a sideways scroll waits this long for it.
const TOGETHER: Time = 150 * MS;
/// Both fingers of a swipe go this far; chance movements together did not.
const SWIPE_MM: f64 = 5.0;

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
    Swiped,
}

/// Movements are in mm of finger travel.
#[derive(Debug, Clone, PartialEq)]
pub enum Gesture {
    Start { towards: (f64, f64) },
    By(f64, f64),
    End(Why),
    /// Two fingers set off sideways together.
    SwipeBegins,
    /// They went on, to the right or, if false, to the left.
    Swipe { right: bool },
    /// They lifted, came to rest or clicked.
    SwipeOver,
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    None,
    Scrolls,
    Swipes,
}

struct Track {
    id: i32,
    at: (f64, f64),
    seen: Time,
    /// Without a role: where movement is measured from; it slowly follows the
    /// finger. With one: where the finger last made progress, and when.
    from: (f64, f64),
    since: Time,
    /// Where and when the finger set off, if it is moving.
    off: Option<((f64, f64), Time)>,
    role: Role,
}

impl Track {
    fn rest(&mut self) {
        (self.role, self.from, self.off) = (Role::None, self.at, None);
    }

    /// How far a finger that set off sideways has gone.
    fn sideways(&self) -> Option<(f64, Time)> {
        let ((x, y), t) = self.off?;
        let (dx, dy) = (self.at.0 - x, self.at.1 - y);
        (dx.abs() > dy.abs()).then_some((dx, t))
    }
}

pub struct Gestures {
    /// Movement with which a finger sets off, in mm.
    threshold: f64,
    /// Whether there are swipes at all.
    swipes: bool,
    tracks: Vec<Track>,
    /// The scroll in progress: its axis, and its movement so far.
    axis: Option<Axis>,
    total: (f64, f64),
    swipe: Swipe,
    /// When the button went down, while it is.
    pressed: Option<Time>,
}

#[derive(Clone, Copy, PartialEq)]
enum Swipe {
    None,
    Begun,
    Done,
}

impl Gestures {
    pub fn new(threshold: f64, swipes: bool) -> Self {
        Self { threshold, swipes, tracks: Vec::new(), axis: None, total: (0.0, 0.0), swipe: Swipe::None, pressed: None }
    }

    pub fn report(&mut self, r: &Report, mut out: impl FnMut(Gesture)) {
        let t = r.time;
        self.pressed = r.clicked.then(|| self.pressed.unwrap_or(t));
        let clicking = self.pressed.is_some_and(|p| t < p + CLICK);
        self.tracks.retain(|k| r.fingers.iter().any(|f| f.id == k.id));
        let (mut sum, mut n) = ((0.0, 0.0), 0.0);
        for f in &r.fingers {
            let at = (f.x, f.y);
            let Some(k) = self.tracks.iter_mut().find(|k| k.id == f.id) else {
                self.tracks.push(Track { id: f.id, at, seen: t, from: at, since: t, off: None, role: Role::None });
                continue;
            };
            let step = (at.0 - k.at.0, at.1 - k.at.1);
            let dt = t.saturating_sub(k.seen) as f64 / 1e6;
            (k.at, k.seen) = (at, t);
            if clicking {
                k.rest();
                continue;
            }
            let moved = (at.0 - k.from.0, at.1 - k.from.1);
            let far = moved.0.hypot(moved.1);
            if k.role != Role::None {
                if far > STILL_MM {
                    (k.from, k.since) = (at, t);
                }
                if k.role == Role::Scrolls {
                    sum = (sum.0 + step.0, sum.1 + step.1);
                    n += 1.0;
                }
                continue;
            }
            if far <= self.threshold {
                k.off = None;
            } else if k.off.is_none() {
                k.off = Some((k.from, t));
            }
            let waits = self.swipes && !r.clicked && self.axis.is_none() && r.fingertips().count() > 1
                && k.sideways().is_some_and(|(_, off)| t < off + TOGETHER);
            if k.off.is_some() && !f.at_the_edge() && !waits {
                (k.role, k.from, k.since) = (Role::Scrolls, at, t);
                if self.axis.is_none() {
                    let axis = Axis::of(moved);
                    (self.axis, self.total) = (Some(axis), moved);
                    out(Gesture::Start { towards: axis.keep(moved) });
                }
            } else {
                let follow = 1.0 - (-dt / FORGET_S).exp();
                k.from = (k.from.0 + moved.0 * follow, k.from.1 + moved.1 * follow);
            }
        }
        if self.set_off_together(r) {
            for k in self.tracks.iter_mut().filter(|k| k.off.is_some()) {
                (k.role, k.from, k.since) = (Role::Swipes, k.at, t);
            }
            self.end_if_idle(Why::Swiped, &mut out);
            self.swipe = Swipe::Begun;
            out(Gesture::SwipeBegins);
        } else if let (Some(mut axis), true) = (self.axis, n > 0.0) {
            let step = (sum.0 / n, sum.1 / n);
            self.total = (self.total.0 + step.0, self.total.1 + step.1);
            if axis == Axis::Free {
                axis = Axis::of(self.total);
                self.axis = Some(axis);
            }
            let (dx, dy) = axis.keep(step);
            out(Gesture::By(dx, dy));
        }
        if self.swipe == Swipe::Begun {
            if let Some(right) = self.direction() {
                self.swipe = Swipe::Done;
                out(Gesture::Swipe { right });
            }
        }
        self.end_if_idle(if clicking { Why::Clicked } else { Why::Lifted }, &mut out);
        self.tick(t, out);
    }

    /// Whether two fingertips have just set off sideways together.
    fn set_off_together(&self, r: &Report) -> bool {
        if !self.swipes || r.clicked || self.swipe != Swipe::None {
            return false;
        }
        let moving: Vec<(f64, Time)> = self.tracks.iter()
            .filter(|k| r.fingertips().any(|f| f.id == k.id))
            .filter_map(Track::sideways)
            .collect();
        let together = |a: &(f64, Time), b: &(f64, Time)| a.0 * b.0 > 0.0 && a.1.abs_diff(b.1) <= TOGETHER;
        moving.iter().enumerate().any(|(i, a)| moving[i + 1..].iter().any(|b| together(a, b)))
    }

    /// The direction of the swipe, once two of its fingers have gone far enough.
    fn direction(&self) -> Option<bool> {
        let gone = |right: bool| self.tracks.iter()
            .filter(|k| k.role == Role::Swipes)
            .filter_map(Track::sideways)
            .filter(|(dx, _)| dx.abs() >= SWIPE_MM && (*dx > 0.0) == right)
            .count();
        [true, false].into_iter().find(|&right| gone(right) >= 2)
    }

    /// Next instant at which `tick` has something to do: the kernel stays
    /// silent while a finger does not move at all.
    pub fn deadline(&self) -> Option<Time> {
        self.tracks.iter().filter(|k| k.role != Role::None).map(|k| k.since + REST).min()
    }

    pub fn tick(&mut self, t: Time, mut out: impl FnMut(Gesture)) {
        for k in self.tracks.iter_mut().filter(|k| k.role != Role::None && t >= k.since + REST) {
            k.rest();
        }
        self.end_if_idle(Why::Rested, &mut out);
    }

    fn end_if_idle(&mut self, why: Why, out: &mut impl FnMut(Gesture)) {
        let any = |role| self.tracks.iter().any(|k| k.role == role);
        let (scrolls, swipes) = (any(Role::Scrolls), any(Role::Swipes));
        if self.axis.is_some() && !scrolls {
            self.axis = None;
            out(Gesture::End(why));
        }
        if self.swipe != Swipe::None && !swipes {
            self.swipe = Swipe::None;
            out(Gesture::SwipeOver);
        }
    }
}
