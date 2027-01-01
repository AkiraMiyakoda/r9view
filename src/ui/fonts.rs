// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Desktop font resolution. Only the UI thread installs a completed set.
use std::cell::RefCell;
use std::collections::BTreeSet;

use egui::FontDefinitions;
use egui::FontFamily;

pub use super::paint::bold;
use crate::i18n::Catalogs;

const BASE: f32 = 14.;

pub struct Fonts {
    definitions: FontDefinitions,
    scale: f32,
    desktop_px: f32,
}

thread_local! {
    static CURRENT: RefCell<Option<Fonts>> = const { RefCell::new(None) };
}

fn resolve_scale(default_px: f32) -> f32 {
    scale_for_size(crate::config::get().general.font_size, default_px)
}

fn scale_for_size(size: Option<f32>, default_px: f32) -> f32 {
    let logical_px = size.map_or(default_px, |pt| pt * 96. / 72.);
    (logical_px / BASE).clamp(0.6, 3.)
}

impl Fonts {
    pub fn load(family: &str, logical_px: f32) -> Self {
        let general = &crate::config::get().general;
        let family = general.font_family.as_deref().unwrap_or(family);
        let mut definitions = FontDefinitions::default();
        let mut chars: BTreeSet<u32> = "×⚠←→↑↓".chars().map(u32::from).collect();
        // Cover every shipped translation, including messages containing
        // another language, without loading every font on the system.
        for path in Catalogs::iter() {
            if let Some(file) = Catalogs::get(&path) {
                chars.extend(
                    String::from_utf8_lossy(&file.data)
                        .chars()
                        .filter(|c| !c.is_control())
                        .map(u32::from),
                );
            }
        }
        let defaults = definitions.families[&FontFamily::Proportional].clone();
        for (weight, dest) in [("regular", FontFamily::Proportional), ("bold", bold())] {
            let mut names = crate::system::resolve_fonts(&mut definitions, family, weight, chars.clone());
            names.extend(defaults.iter().cloned());
            definitions.families.insert(dest, names);
        }
        Self {
            definitions,
            scale: resolve_scale(logical_px),
            desktop_px: logical_px,
        }
    }

    pub fn install(self) {
        CURRENT.set(Some(self));
    }
}

pub fn scale() -> f32 {
    // Layout can run before egui first requests the font definitions.
    CURRENT.with_borrow(|fonts| fonts.as_ref().map_or_else(|| resolve_scale(BASE), |fonts| fonts.scale))
}

pub fn settings_scale(size: Option<f32>) -> f32 {
    CURRENT.with_borrow(|fonts| scale_for_size(size, fonts.as_ref().map_or(BASE, |fonts| fonts.desktop_px)))
}

pub fn definitions() -> FontDefinitions {
    CURRENT.with_borrow_mut(|fonts| {
        fonts
            .get_or_insert_with(|| Fonts::load("sans-serif", BASE))
            .definitions
            .clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_size_scales_native_and_embedded_menus() {
        use crate::menu::Action;
        use crate::menu::Menu;

        Fonts {
            definitions: FontDefinitions::default(),
            scale: 1.5,
            desktop_px: 21.,
        }
        .install();
        let mut menu = Menu::popup(2.);
        assert_eq!(menu.panel_pixel_size(false), (744, 1662));
        menu.panel_point(false, 40., 117.);
        assert_eq!(menu.selected(), Some(Action::Copy));
        assert!(menu.panel_point(false, 40., 603.));
        let mut menu = Menu::open((0., 0.), (1600, 1200), 2.);
        menu.point((80., 78. * f64::from(menu.scale())));
        assert_eq!(menu.selected(), Some(Action::Copy));
        assert_eq!(crate::status::content((1600, 1200), 2.), (1600, 1128));
        CURRENT.set(None);
    }

    #[test]
    #[ignore = "requires a Japanese system font"]
    fn system_font_with_japanese_fallback() {
        let fonts = Fonts::load("sans-serif", 16.);
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts.definitions.clone());
        let _ = ctx.run_ui(Default::default(), |ctx| {
            for family in [FontFamily::Proportional, bold()] {
                for size in [16., 22., 36.] {
                    let id = egui::FontId::new(size, family.clone());
                    let text = "保存後に r9view を再起動";
                    let galley = ctx.fonts_mut(|f| {
                        assert!(f.has_glyphs(&id, text));
                        f.layout_no_wrap(text.into(), id, egui::Color32::BLACK)
                    });
                    let glyphs = &galley.rows[0].glyphs;
                    // egui applies the face offset when rasterizing, after layout.
                    ctx.fonts_mut(|f| {
                        let mut font = f.fonts.font(&family);
                        let faces = font.characters();
                        let latin = &faces[&'A'][0];
                        let kana = &faces[&'あ'][0];
                        assert_eq!(fonts.definitions.font_data[latin].tweak.y_offset, 0.);
                        let lift = fonts.definitions.font_data[kana].tweak.y_offset;
                        assert_eq!(lift, if latin == kana { 0. } else { -0.5 });

                        // Check the shared baseline independently of the optical lift.
                        let baseline = |glyph: &egui::epaint::text::Glyph| {
                            let name = &faces[&glyph.chr][0];
                            let tweak = &fonts.definitions.font_data[name].tweak;
                            glyph.pos.y + size * tweak.y_offset_factor
                        };
                        for glyph in glyphs {
                            // Allow for rounding to physical pixels.
                            assert!(
                                (baseline(glyph) - baseline(&glyphs[0])).abs() <= 1.,
                                "{family:?} {size} {}",
                                glyph.chr
                            );
                        }
                    });
                }
            }
        });
    }
}
