// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Shared image gestures.
use winit::event::MouseButton;
use winit::window::CursorIcon;

type Point = (f64, f64);

#[derive(Default)]
pub enum Gesture {
    #[default]
    Idle,
    File(Point),
    Pan(MouseButton, Point),
}

#[derive(Debug, PartialEq)]
pub enum Motion {
    File,
    Pan(f64, f64),
}

impl Gesture {
    pub fn press(&mut self, button: MouseButton, pos: Point, ctrl: bool, overflow: bool) {
        *self = match button {
            MouseButton::Left if ctrl || !overflow => Self::File(pos),
            MouseButton::Left | MouseButton::Middle if overflow => Self::Pan(button, pos),
            _ => Self::Idle,
        };
    }

    pub fn release(&mut self, button: MouseButton) {
        let pressed = match self {
            Self::Idle => return,
            Self::File(_) => MouseButton::Left,
            Self::Pan(button, _) => *button,
        };
        if button == pressed {
            self.cancel();
        }
    }

    pub fn cancel(&mut self) {
        *self = Self::Idle;
    }

    pub fn moved(&mut self, pos: Point, scale: f64) -> Option<Motion> {
        match self {
            Self::Pan(_, last) => {
                let (x, y) = std::mem::replace(last, pos);
                Some(Motion::Pan(pos.0 - x, pos.1 - y))
            }
            Self::File((x, y)) if (pos.0 - *x).hypot(pos.1 - *y) >= 6. * scale => {
                self.cancel();
                Some(Motion::File)
            }
            _ => None,
        }
    }

    pub fn cursor(&self, over_image: bool, ctrl: bool, overflow: bool) -> CursorIcon {
        match self {
            Self::Pan(..) => CursorIcon::Grabbing,
            _ if over_image && ctrl => CursorIcon::Copy,
            Self::Idle if over_image && overflow => CursorIcon::Grab,
            _ => CursorIcon::Default,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_drag_waits_for_six_logical_pixels() {
        for (ctrl, overflow) in [(false, false), (true, false), (true, true)] {
            let mut drag = Gesture::default();
            drag.press(MouseButton::Left, (200., 100.), ctrl, overflow);
            assert_eq!(drag.moved((211., 100.), 2.), None);
            assert_eq!(drag.moved((212., 100.), 2.), Some(Motion::File));
            assert_eq!(drag.moved((300., 100.), 2.), None);
        }
    }

    #[test]
    fn pan_keeps_its_button_and_direction() {
        let mut drag = Gesture::default();
        assert_eq!(drag.cursor(true, false, true), CursorIcon::Grab);
        assert_eq!(drag.cursor(true, true, true), CursorIcon::Copy);
        assert_eq!(drag.cursor(false, true, true), CursorIcon::Default);
        drag.press(MouseButton::Middle, (0., 0.), false, false);
        assert_eq!(drag.moved((10., 10.), 1.), None);
        for button in [MouseButton::Left, MouseButton::Middle] {
            drag.press(button, (10., 20.), false, true);
            drag.release(MouseButton::Right);
            assert_eq!(drag.cursor(true, true, true), CursorIcon::Grabbing);
            assert_eq!(drag.moved((12., 18.), 2.), Some(Motion::Pan(2., -2.)));
            assert_eq!(drag.moved((25., 18.), 2.), Some(Motion::Pan(13., 0.)));
            drag.release(button);
            assert_eq!(drag.moved((50., 20.), 2.), None);
        }
    }
}
