// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Shared egui fonts, colors and physical-pixel geometry.

use egui::Color32;
use egui::FontFamily;
use winit::window::Theme;

pub(crate) struct Palette {
    pub muted: Color32,
    pub check: Color32,
    pub status: Color32,
    pub status_text: Color32,
    pub status_separator: Color32,
}

pub(crate) fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Dark => Palette {
            muted: Color32::from_rgb(163, 179, 199),
            check: Color32::from_rgb(112, 204, 255),
            status: Color32::from_rgb(26, 28, 36),
            status_text: Color32::from_rgb(224, 230, 242),
            status_separator: Color32::from_rgb(58, 65, 80),
        },
        Theme::Light => Palette {
            muted: Color32::from_rgb(69, 84, 105),
            check: Color32::from_rgb(0, 91, 175),
            status: Color32::from_rgb(237, 240, 245),
            status_text: Color32::from_rgb(36, 45, 60),
            status_separator: Color32::from_rgb(204, 211, 222),
        },
    }
}

pub(crate) fn rect((x, y, w, h): (u32, u32, u32, u32), scale: f32) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(x as f32, y as f32) / scale,
        egui::pos2((x + w) as f32, (y + h) as f32) / scale,
    )
}

pub fn bold() -> FontFamily {
    FontFamily::Name("Bold".into())
}
