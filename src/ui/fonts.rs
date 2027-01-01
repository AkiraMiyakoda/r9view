// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Desktop font resolution. Only the UI thread installs a completed set.
use std::cell::RefCell;
use std::collections::BTreeSet;

use egui::FontDefinitions;
use egui::FontFamily;

use super::paint;
use crate::i18n::Catalogs;

const BASE: f32 = 14.;

pub struct Fonts {
    definitions: FontDefinitions,
    scale: f32,
}

thread_local! {
    static CURRENT: RefCell<Option<Fonts>> = const { RefCell::new(None) };
}

fn resolve_scale(default_px: f32) -> f32 {
    let size = crate::config::get().general.font_size;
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
        for (weight, dest) in [("regular", FontFamily::Proportional), ("bold", paint::bold())] {
            let mut names = crate::system::resolve_fonts(&mut definitions, family, weight, chars.clone());
            names.extend(defaults.iter().cloned());
            definitions.families.insert(dest, names);
        }
        Self {
            definitions,
            scale: resolve_scale(logical_px),
        }
    }

    pub fn install(self) {
        CURRENT.set(Some(self));
    }
}

pub(crate) fn scale() -> f32 {
    // Layout can run before egui first requests the font definitions.
    CURRENT.with_borrow(|fonts| fonts.as_ref().map_or_else(|| resolve_scale(BASE), |fonts| fonts.scale))
}

pub(crate) fn definitions() -> FontDefinitions {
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
        ctx.set_fonts(fonts.definitions);
        let _ = ctx.run(Default::default(), |ctx| {
            for family in [FontFamily::Proportional, paint::bold()] {
                let id = egui::FontId::new(16., family);
                assert!(ctx.fonts(|f| f.has_glyphs(&id, "Open 画像をコピーしました")));
            }
        });
    }
}
