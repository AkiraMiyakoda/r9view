// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! The parent window owns the menu state. Native panels only present it and forward input.

use r9view::Result;
pub use r9view::menu::Frame;
use winit::keyboard::NamedKey;

pub enum Input {
    Point { child: bool, x: f64, y: f64, click: bool },
    Key(NamedKey),
    Dismiss,
    Shortcut(r9view::config::keymap::Action),
}

pub type Paint<'a> = dyn FnMut(&Frame, bool, bool) -> Result<Vec<u8>> + 'a;

pub trait NativeMenu {
    fn poll(&mut self, frame: Frame, paint: &mut Paint<'_>) -> Result<Vec<Input>>;
    fn takes_focus(&self) -> bool {
        false
    }
}
