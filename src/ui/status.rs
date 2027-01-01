// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Opaque status strip below the image viewport.
use std::path::Path;

use egui::Painter;
use egui::TextFormat;
use egui::text::LayoutJob;
use i18n_embed_fl::fl;
use winit::window::Theme;

use super::paint;
use crate::i18n::LOADER;
use crate::view::Filter;
use crate::view::ViewMode;

#[derive(Clone)]
pub struct Info {
    pub position: Option<(usize, usize)>,
    pub(crate) format: crate::formats::Format,
    animated: bool,
    extension: Option<String>,
    size: String,
}

impl Info {
    pub(crate) fn new(format: crate::formats::Format, path: &Path, animated: bool, bytes: usize) -> Self {
        let extension = path
            .extension()
            .filter(|e| {
                !e.is_empty()
                    && !format
                        .extensions()
                        .iter()
                        .any(|s| e.eq_ignore_ascii_case(std::ffi::OsStr::new(s)))
            })
            .map(|ext| ext.to_string_lossy().replace(char::is_control, "�"));
        let size = if bytes < 1024 {
            format!("{bytes} B")
        } else {
            let mut value = bytes as f64 / 1024.;
            let mut unit = "KiB";
            for larger in ["MiB", "GiB", "TiB", "PiB", "EiB"] {
                if value < 1024. {
                    break;
                }
                value /= 1024.;
                unit = larger;
            }
            format!("{value:.1} {unit}")
        };
        Self {
            position: None,
            format,
            animated,
            extension,
            size,
        }
    }

    pub fn text(&self, size: (u32, u32), content: (u32, u32), mode: ViewMode, filter: Option<Filter>) -> String {
        self.fields(size, content, mode, filter).join(" | ")
    }

    pub(crate) fn fields(
        &self, (w, h): (u32, u32), (cw, ch): (u32, u32), mode: ViewMode, filter: Option<Filter>,
    ) -> Vec<String> {
        let zoom = 100. * mode.factor((cw, ch), (w, h));
        let mut label = if self.animated {
            fl!(LOADER, "status-animated", format = self.format.name())
        } else {
            self.format.name().to_owned()
        };
        if let Some(extension) = &self.extension {
            label = fl!(
                LOADER,
                "status-extension",
                label = label,
                extension = extension.as_str()
            );
        }

        let mut fields = Vec::with_capacity(6);
        if let Some((current, total)) = self.position {
            fields.push(format!("{current} / {total}"));
        }

        fields.extend([label, format!("{w} × {h} px"), format!("{zoom:.2}%")]);
        if let Some(filter) = filter {
            fields.push(filter.to_string());
        }

        fields.push(self.size.clone());
        fields
    }
}

pub fn loading((current, total): (usize, usize), path: &Path) -> String {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(char::is_control, " ");
    let label = fl!(LOADER, "status-loading");
    format!("{current} / {total} | {label} | {name}")
}

pub const HEIGHT: u32 = 24;
pub fn open_hint() -> String {
    let map = crate::config::keymap::get();
    let shortcut = map.primary(crate::config::keymap::Action::Open);
    if shortcut.is_empty() {
        fl!(LOADER, "status-drop")
    } else {
        fl!(LOADER, "status-open", shortcut = shortcut)
    }
}

pub fn content((w, h): (u32, u32), scale: f64) -> (u32, u32) {
    if !crate::config::get().view.show_status_bar {
        return (w, h);
    }
    let strip = (HEIGHT as f64 * scale * f64::from(crate::fonts::scale())).round() as u32;
    (w, if h > strip { h - strip } else { h })
}

pub(crate) struct Status {
    pub surface: (u32, u32),
    pub y: u32,
    pub scale: f32,
    pub fields: Vec<String>,
}

impl Status {
    pub fn show(&self, painter: &Painter, theme: Theme) {
        let (w, h) = self.surface;
        let rect = paint::rect((0, self.y, w, h - self.y), self.scale);
        let painter = painter.with_clip_rect(rect);
        let colors = paint::palette(theme);
        painter.rect_filled(rect, 0, colors.status);
        let galley = painter.layout_job(layout(&self.fields, &colors));
        let pos = rect.left_center() + egui::vec2(10., 0.);
        let bounds = egui::Align2::LEFT_CENTER.anchor_size(pos, galley.size());
        painter.galley(bounds.min, galley, colors.status_text);
    }
}

fn layout(fields: &[String], colors: &paint::Palette) -> LayoutJob {
    let font = egui::FontId::proportional(13. * crate::fonts::scale());
    let mut job = LayoutJob::default();
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            job.append(" | ", 0., TextFormat::simple(font.clone(), colors.status_separator));
        }

        job.append(field, 0., TextFormat::simple(font.clone(), colors.status_text));
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_field_separators_use_the_divider_color() {
        for theme in [Theme::Dark, Theme::Light] {
            let colors = paint::palette(theme);
            let fields = ["1 / 2".into(), "Loading".into(), "a | b.png".into()];
            let job = layout(&fields, &colors);
            assert_eq!(job.text, fields.join(" | "));
            assert_eq!(job.sections.len(), 5);
            for (index, section) in job.sections.iter().enumerate() {
                let expected = if index % 2 == 0 {
                    colors.status_text
                } else {
                    colors.status_separator
                };
                assert_eq!(section.format.color, expected);
            }
        }
    }

    #[test]
    fn loading_shows_only_the_target_position_label_and_basename() {
        let text = loading((27, 49), Path::new("folder/photo\n27.png"));
        assert_eq!(
            text,
            format!("27 / 49 | {} | photo 27.png", fl!(LOADER, "status-loading"))
        );
    }

    #[test]
    fn file_position_precedes_metadata_when_known() {
        let mut info = Info::new(crate::formats::Format::Png, Path::new("image.png"), false, 256);
        let text = |info: &Info| info.text((640, 480), (800, 600), ViewMode::Actual, None);
        let metadata = text(&info);
        assert!(metadata.starts_with("PNG | "));
        info.position = Some((3, 12));
        assert_eq!(text(&info), format!("3 / 12 | {metadata}"));
        info.position = None;
        assert_eq!(text(&info), metadata);
    }
}
