//! Which button a click is.
//!
//! | Click                                         | Button |
//! |-----------------------------------------------|--------|
//! | with three fingers on the mouse               | middle |
//! | that mouse and driver take for a right click  | right  |
//! | any other                                     | left   |
//!
//! The mouse has one switch and cannot feel which finger pressed it. Its own
//! guess of a right click was right whenever it was made; it is not made while
//! the left finger rests firmly. The driver's middle button is ignored: it
//! means any finger near the centre. The size of a contact and its growth
//! were tried and do not tell the buttons apart.

use crate::hand::Report;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

pub struct Clicks {
    /// Whether there are middle clicks at all.
    middle: bool,
    down: Option<Button>,
}

impl Clicks {
    pub fn new(middle: bool) -> Self {
        Self { middle, down: None }
    }

    /// The button that goes down (true) or up (false) with this report. Which
    /// one it is is settled when it goes down.
    pub fn report(&mut self, r: &Report) -> Option<(Button, bool)> {
        match (self.down, r.clicked) {
            (None, true) => {
                let button = self.button(r);
                self.down = Some(button);
                Some((button, true))
            }
            (Some(button), false) => {
                self.down = None;
                Some((button, false))
            }
            _ => None,
        }
    }

    fn button(&self, r: &Report) -> Button {
        if self.middle && r.fingertips().count() >= 3 {
            Button::Middle
        } else if r.right {
            Button::Right
        } else {
            Button::Left
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Button::*, *};
    use crate::hand::Finger;

    /// (x, y, length) in mm; from recordings.
    type Spot = (f64, f64, f64);
    const LEFT: Spot = (-12.4, -28.6, 7.1);
    const CENTRE: Spot = (5.0, -30.0, 7.0);
    const RIGHT: Spot = (24.3, -25.4, 7.2);

    fn report(clicked: bool, right: bool, spots: &[Spot]) -> Report {
        let fingers = (1..).zip(spots).map(|(id, &(x, y, length))| Finger { id, x, y, length }).collect();
        Report { clicked, right, fingers, ..Report::default() }
    }

    fn click(middle: bool, right: bool, spots: &[Spot]) -> Button {
        let mut c = Clicks::new(middle);
        assert_eq!(c.report(&report(false, false, spots)), None);
        let (button, down) = c.report(&report(true, right, spots)).expect("no delay");
        assert!(down);
        // Whatever changes meanwhile: one click is one button.
        for (right, other) in [(true, &[RIGHT][..]), (false, &[LEFT, CENTRE, RIGHT]), (false, &[])] {
            assert_eq!(c.report(&report(true, right, other)), None);
        }
        assert_eq!(c.report(&report(false, false, &[])), Some((button, false)));
        button
    }

    #[test]
    fn three_fingers_are_middle_and_the_mouse_knows_right_clicks() {
        for resting in [&[LEFT][..], &[LEFT, RIGHT], &[(0.0, -12.0, 6.3)], &[]] {
            assert_eq!(click(true, false, resting), Left);
        }
        assert_eq!(click(true, true, &[RIGHT]), Right);
        assert_eq!(click(true, true, &[(-15.7, -25.3, 4.8), RIGHT]), Right, "the left finger still touching");
        for right in [false, true] {
            assert_eq!(click(true, right, &[LEFT, CENTRE, RIGHT]), Middle);
        }
        assert_eq!(click(false, false, &[LEFT, CENTRE, RIGHT]), Left, "turned off");
    }

    #[test]
    fn thumb_palm_and_leaving_fingers_do_not_count() {
        let (thumb, palm, leaving) = ((-23.9, 5.8, 7.8), (10.0, 30.0, 9.0), (5.0, -28.6, 0.0));
        for extra in [thumb, palm, leaving] {
            assert_eq!(click(true, false, &[LEFT, RIGHT, extra]), Left);
        }
    }
}
