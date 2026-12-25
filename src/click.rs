//! Which button a click is: the fingers that make it decide.
//!
//! | On the mouse                          | Button |
//! |---------------------------------------|--------|
//! | left finger                           | left   |
//! | right finger                          | right  |
//! | both, and the right one presses       | middle |
//! | both, and the right one only rests    | left   |
//!
//! Middle clicks paste text and close tabs, so in doubt it is a left click.

use crate::hand::{Report, Time, MS};

/// The contact of a pressing finger may take this long to grow.
const DECIDE: Time = 60 * MS;
/// Clicks in quick succession are one gesture. The right finger bounces on the
/// mouse meanwhile, so what began with a left click goes on with left clicks.
const REPEAT: Time = 450 * MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Up,
    /// The switch closed at this time; the button is not known yet.
    Deciding(Time),
    Down(Button),
}

pub struct Clicks {
    /// Whether there are middle clicks at all.
    middle: bool,
    state: State,
    last_left: Option<Time>,
}

impl Clicks {
    pub fn new(middle: bool) -> Self {
        Self { middle, state: State::Up, last_left: None }
    }

    /// Calls `out` with every button that goes down (true) or up (false).
    pub fn report(&mut self, r: &Report, mut out: impl FnMut(Button, bool)) {
        if self.state == State::Up && r.clicked {
            self.state = State::Deciding(r.time);
        }
        if let State::Deciding(since) = self.state {
            if let Some(button) = self.decide(r, since) {
                self.press(button, since, &mut out);
            } else if !r.clicked {
                self.press(Button::Left, since, &mut out);
            }
        }
        if let (State::Down(button), false) = (self.state, r.clicked) {
            self.state = State::Up;
            out(button, false);
        }
    }

    /// `None` while the right finger might still turn out to press.
    fn decide(&self, r: &Report, since: Time) -> Option<Button> {
        let left = r.fingertips().any(|f| !f.on_the_right());
        let mut right = r.fingertips().filter(|f| f.on_the_right()).peekable();
        let repeated = self.last_left.is_some_and(|t| since < t + REPEAT);
        match (left, right.peek().is_some()) {
            (false, true) => Some(Button::Right),
            (true, true) if self.middle && !repeated => right.any(|f| f.presses()).then_some(Button::Middle),
            _ => Some(Button::Left),
        }
    }

    fn press(&mut self, button: Button, since: Time, out: &mut impl FnMut(Button, bool)) {
        self.state = State::Down(button);
        if button == Button::Left {
            self.last_left = Some(since);
        }
        out(button, true);
    }

    /// Next instant at which `tick` has something to do.
    pub fn deadline(&self) -> Option<Time> {
        match self.state {
            State::Deciding(since) => Some(since + DECIDE),
            _ => None,
        }
    }

    pub fn tick(&mut self, t: Time, mut out: impl FnMut(Button, bool)) {
        if let State::Deciding(since) = self.state {
            if t >= since + DECIDE {
                self.press(Button::Left, since, &mut out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Button::*, *};
    use crate::hand::Finger;

    /// (x, y, length) in mm.
    type Spot = (f64, f64, f64);
    // From recordings.
    const LEFT: Spot = (-14.6, -18.9, 7.8);
    const RIGHT: Spot = (24.9, -20.5, 7.6);
    const RESTING: Spot = (24.5, -17.7, 5.2);

    struct Bench(Clicks, Time);

    impl Bench {
        fn new() -> Self {
            Self(Clicks::new(true), 10_000 * MS)
        }

        fn report(&mut self, after: Time, clicked: bool, spots: &[Spot]) -> Vec<(Button, bool)> {
            let mut out = Vec::new();
            let until = self.1 + after * MS;
            if let Some(d) = self.0.deadline().filter(|&d| d <= until) {
                self.0.tick(d, |b, down| out.push((b, down)));
            }
            self.1 = until;
            let fingers = (1..).zip(spots).map(|(id, &(x, y, length))| Finger { id, x, y, length }).collect();
            self.0.report(&Report { time: self.1, moved: (0, 0), clicked, fingers }, |b, down| out.push((b, down)));
            out
        }

        /// A click of 100 ms with nothing else going on.
        fn click(&mut self, spots: &[Spot]) -> Button {
            let mut out = self.report(100, true, spots);
            out.extend(self.report(100, false, &[]));
            let [(down, true), (up, false)] = out[..] else { panic!("{out:?}") };
            assert_eq!(down, up);
            down
        }
    }

    fn click(spots: &[Spot]) -> Button {
        Bench::new().click(spots)
    }

    #[test]
    fn the_fingers_decide_the_button() {
        assert_eq!(click(&[LEFT]), Left);
        assert_eq!(click(&[RIGHT]), Right);
        assert_eq!(click(&[LEFT, RIGHT]), Middle);
        assert_eq!(click(&[RIGHT, LEFT]), Middle);
        assert_eq!(click(&[LEFT, RESTING]), Left);
        assert_eq!(click(&[(0.0, -12.0, 6.3)]), Left, "the driver's middle button");
        assert_eq!(click(&[]), Left);
    }

    #[test]
    fn thumb_and_palm_do_not_click() {
        assert_eq!(click(&[RIGHT, (-23.9, 15.8, 7.8)]), Right);
        assert_eq!(click(&[LEFT, (10.0, 30.0, 9.0)]), Left);
    }

    #[test]
    fn a_finger_may_press_a_moment_later() {
        let mut b = Bench::new();
        assert_eq!(b.report(100, true, &[LEFT, RESTING]), []);
        assert_eq!(b.report(30, true, &[LEFT, RIGHT]), [(Middle, true)]);
        assert_eq!(b.report(300, false, &[LEFT]), [(Middle, false)], "the release belongs to the press");
    }

    #[test]
    fn a_resting_finger_delays_a_click_only_briefly_and_never_loses_it() {
        let mut b = Bench::new();
        assert_eq!(b.report(100, true, &[LEFT, RESTING]), []);
        assert_eq!(b.report(60, true, &[LEFT, RESTING]), [(Left, true)]);
        assert_eq!(b.report(100, true, &[LEFT, RIGHT]), [], "one click is one button");
        assert_eq!(b.report(10, false, &[LEFT, RIGHT]), [(Left, false)]);
        let mut b = Bench::new();
        assert_eq!(b.report(100, true, &[LEFT, RESTING]), []);
        assert_eq!(b.report(20, false, &[LEFT, RESTING]), [(Left, true), (Left, false)]);
        assert_eq!(Bench::new().report(100, true, &[LEFT]), [(Left, true)], "no delay otherwise");
    }

    #[test]
    fn quick_left_clicks_stay_left_clicks() {
        let mut b = Bench::new();
        assert_eq!(b.click(&[LEFT]), Left);
        for _ in 0..5 {
            assert_eq!(b.click(&[LEFT, RIGHT]), Left);
        }
        assert_eq!(b.click(&[RIGHT]), Right, "but another finger is another click");
        b.1 += 500 * MS;
        for _ in 0..3 {
            assert_eq!(b.click(&[LEFT, RIGHT]), Middle);
        }
    }

    #[test]
    fn middle_clicks_can_be_turned_off() {
        let mut b = Bench(Clicks::new(false), 10_000 * MS);
        assert_eq!(b.report(100, true, &[LEFT, RIGHT]), [(Left, true)]);
    }
}
