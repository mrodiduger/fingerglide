//! Which button a click is: the fingers on the mouse decide.
//!
//! | On the mouse                    | Button |
//! |---------------------------------|--------|
//! | left finger, or left and right  | left   |
//! | right finger only               | right  |
//! | three fingers                   | middle |
//!
//! The mouse has one switch and cannot feel which finger pressed it. Neither
//! the size of a contact nor its growth tells: with both fingers on the mouse,
//! left, right and middle clicks looked alike. What it does know for certain
//! is which fingers are there, so nothing else is used.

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
        let right = r.fingertips().filter(|f| f.on_the_right()).count();
        let all = r.fingertips().count();
        if self.middle && all >= 3 {
            Button::Middle
        } else if right > 0 && right == all {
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

    fn report(clicked: bool, spots: &[Spot]) -> Report {
        let fingers = (1..).zip(spots).map(|(id, &(x, y, length))| Finger { id, x, y, length }).collect();
        Report { clicked, fingers, ..Report::default() }
    }

    fn click(middle: bool, spots: &[Spot]) -> Button {
        let mut c = Clicks::new(middle);
        assert_eq!(c.report(&report(false, spots)), None);
        let (button, down) = c.report(&report(true, spots)).expect("no delay");
        assert!(down);
        // Fingers may come and go: one click is one button.
        for other in [&[RIGHT][..], &[LEFT, CENTRE, RIGHT], &[]] {
            assert_eq!(c.report(&report(true, other)), None);
        }
        assert_eq!(c.report(&report(false, &[])), Some((button, false)));
        button
    }

    #[test]
    fn the_fingers_on_the_mouse_decide_the_button() {
        assert_eq!(click(true, &[LEFT]), Left);
        assert_eq!(click(true, &[LEFT, RIGHT]), Left);
        assert_eq!(click(true, &[RIGHT]), Right);
        assert_eq!(click(true, &[LEFT, CENTRE, RIGHT]), Middle);
        assert_eq!(click(false, &[LEFT, CENTRE, RIGHT]), Left, "turned off");
        assert_eq!(click(true, &[(0.0, -12.0, 6.3)]), Left, "the driver's middle button");
        assert_eq!(click(true, &[]), Left);
    }

    #[test]
    fn thumb_palm_and_leaving_fingers_do_not_count() {
        let (thumb, palm, leaving) = ((-23.9, 5.8, 7.8), (10.0, 30.0, 9.0), (-12.4, -28.6, 0.0));
        assert_eq!(click(true, &[RIGHT, thumb]), Right);
        assert_eq!(click(true, &[RIGHT, leaving]), Right);
        assert_eq!(click(true, &[LEFT, RIGHT, thumb, palm]), Left);
    }
}
