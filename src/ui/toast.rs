// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Error bubble above the bottom edge of the image viewport.
use egui::Color32;
use egui::Painter;
use egui::Rect;
use egui::pos2;
use egui::vec2;

use super::paint;

const HEIGHT: f32 = 46.;
const LINE: f32 = 21.;
const PAD: f32 = 18.;
const CLOSE: f32 = 46.;

pub(crate) struct Toast {
    pub viewport: (u32, u32),
    pub scale: f32,
    pub text: String,
    pub opacity: f32,
    pub layout: Option<Layout>,
}

pub(crate) struct Layout {
    body: Rect,
    close: Rect,
}

#[derive(Debug, PartialEq)]
pub enum Hit {
    Body,
    Close,
}

impl Toast {
    pub fn hit(&self, (x, y): (f64, f64)) -> Option<Hit> {
        let layout = self.layout.as_ref()?;
        let point = pos2(x as f32, y as f32) / self.scale;
        if layout.close.contains(point) {
            Some(Hit::Close)
        } else if layout.body.contains(point) {
            Some(Hit::Body)
        } else {
            None
        }
    }

    pub fn show(&mut self, painter: &Painter) {
        let (w, h) = self.viewport;
        self.layout = None;
        if w < 96 || h < 60 {
            return;
        }
        let viewport = paint::rect((0, 0, w, h), self.scale);
        let mut painter = painter.with_clip_rect(viewport);
        painter.set_opacity(self.opacity);

        // Shrink the bubble and its hit targets together on tiny viewports.
        let factor = crate::fonts::scale()
            .min(viewport.width() / 160.)
            .min(viewport.height() / 82.);
        let width = (viewport.width() / factor - 24.).min(560.) - PAD - CLOSE;
        let lines = 1 + ((viewport.height() / factor - 82.).max(0.) / LINE).min(2.) as usize;
        let font = egui::FontId::new(14. * factor, paint::bold());
        let mut job = egui::text::LayoutJob::simple(self.text.clone(), font, Color32::WHITE, width * factor);
        job.wrap.max_rows = lines;
        job.wrap.break_anywhere = true;
        job.sections[0].format.line_height = Some(LINE * factor);
        let text = painter.layout_job(job);
        let size = vec2(
            text.size().x.min(width * factor) + (PAD + CLOSE) * factor,
            (HEIGHT - LINE) * factor + text.size().y,
        );
        let center = viewport.center_bottom() - vec2(0., 23. * factor + size.y / 2.);
        let body = Rect::from_center_size(center, size);
        let close = Rect::from_center_size(
            body.right_center() - vec2(CLOSE * factor / 2., 0.),
            vec2(CLOSE, CLOSE) * factor,
        );
        let radius = HEIGHT * factor / 2.;
        let shadow = egui::Shadow {
            offset: [0, 2],
            blur: (10. * factor).round() as u8,
            spread: 0,
            color: Color32::from_black_alpha(72),
        };
        painter.add(shadow.as_shape(body, radius));
        painter.rect_filled(body, radius, Color32::from_rgba_unmultiplied(29, 29, 30, 252));
        let start = body.left_center() + vec2(PAD * factor, -text.size().y / 2.);
        painter.galley(start, text, Color32::WHITE);
        for dy in [-3.8, 3.8] {
            let d = vec2(3.8, dy) * factor;
            painter.line_segment([close.center() - d, close.center() + d], (1.5 * factor, Color32::WHITE));
        }
        self.layout = Some(Layout { body, close });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_wrapping_and_clicks() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::fonts::definitions());
        for (w, h, scale) in [
            (800, 600, 1.),
            (1000, 750, 1.25),
            (1200, 900, 1.5),
            (640, 320, 2.),
            (100, 60, 2.),
            (1, 1, 2.),
        ] {
            let mut toast = Toast {
                viewport: (w, h),
                scale,
                text: "画像を開けません".repeat(100),
                opacity: 1.,
                layout: None,
            };
            let mut input = egui::RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let output = ctx.run_ui(input, |ui| {
                toast.show(&ui.ctx().layer_painter(egui::LayerId::background()))
            });
            if w == 1 {
                assert!(toast.layout.is_none());
                continue;
            }
            let layout = toast.layout.as_ref().unwrap();
            assert!(paint::rect((0, 0, w, h), scale).contains_rect(layout.body));
            let point = |p: egui::Pos2| ((p.x * scale) as f64, (p.y * scale) as f64);
            assert_eq!(toast.hit(point(layout.close.center())), Some(Hit::Close));
            assert_eq!(toast.hit(point(layout.body.center())), Some(Hit::Body));
            assert_eq!(toast.hit((0., 0.)), None);
            let rows = if w == 100 { 1 } else { 3 };
            assert!(output.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Text(t) if t.galley.elided && t.galley.rows.len() == rows)
            }));
        }
    }
}
