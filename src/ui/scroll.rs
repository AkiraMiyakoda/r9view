// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Scroll positions are measured in physical image pixels.
use egui::Painter;
use winit::window::Theme;

use super::paint;

type Size = (u32, u32);
type Point = (f64, f64);

#[derive(Default)]
struct Axis {
    limit: u32,
    offset: f64,
    thumb: u32,
    travel: u32,
}

impl Axis {
    fn layout(&mut self, extent: u32, page: u32, min_thumb: u32) {
        let limit = extent.saturating_sub(page);
        if limit == 0 {
            *self = Self::default();
            return;
        }
        if self.limit != limit {
            let fraction = if self.limit == 0 {
                0.5
            } else {
                self.offset / self.limit as f64
            };
            self.offset = fraction * limit as f64;
            self.limit = limit;
        }
        self.thumb = ((page as f64 * page as f64 / extent as f64).round() as u32)
            .clamp(min_thumb.min(page / 2).max(1), page.saturating_sub(1).max(1));
        self.travel = page.saturating_sub(self.thumb);
    }

    fn start(&self) -> f64 {
        self.offset * self.travel as f64 / self.limit.max(1) as f64
    }

    fn set(&mut self, offset: f64) {
        self.offset = offset.clamp(0., self.limit as f64);
    }
}

#[derive(Default)]
pub struct Scroll {
    content: Size,
    viewport: Size,
    image: Size,
    axes: [Axis; 2],
    drag: Option<(usize, f64)>,
}

impl Scroll {
    pub fn layout(&mut self, content: Size, image: Size, scale: f64) {
        let (w, h) = content;
        let width = if crate::config::get().view.show_scrollbars {
            (14. * scale).round().max(1.) as u32
        } else {
            0
        };
        let vertical = width.min(w / 2);
        let horizontal = width.min(h / 2);
        let (mut vw, mut vh) = content;
        // Reserving one track may make the other dimension overflow too.
        for _ in 0..2 {
            if image.0 > vw {
                vh = h - horizontal;
            }

            if image.1 > vh {
                vw = w - vertical;
            }
        }

        if self.viewport != (vw, vh) || self.image != image {
            self.release();
        }
        self.content = content;
        self.image = image;
        self.viewport = (vw, vh);
        self.axes[0].layout(image.0, vw, width * 2);
        self.axes[1].layout(image.1, vh, width * 2);
    }

    /// Preserve the image point under the pointer, or the center of the
    /// visible image for keyboard zoom and pointers outside the picture.
    pub fn zoom(&mut self, image: Size, scale: f64, cursor: Option<Point>) {
        let old = self.image;
        let viewport = self.viewport;
        let [x, y] = self.origin(self.content, old).map(f64::from);
        let cursor = cursor.filter(|&pos| self.contains(pos, None));
        self.layout(self.content, image, scale);
        let anchor = |pos: Option<f64>, origin: f64, before: u32, after: u32, page: u32, new_page: u32| {
            if pos.is_none() && before <= page {
                return (after as f64 - new_page as f64) / 2.;
            }
            let p = pos.unwrap_or(page as f64 / 2.);
            let target = pos.unwrap_or(new_page as f64 / 2.);
            (p - origin) * after as f64 / before.max(1) as f64 - target
        };
        self.axes[0].set(anchor(
            cursor.map(|p| p.0),
            x,
            old.0,
            image.0,
            viewport.0,
            self.viewport.0,
        ));
        self.axes[1].set(anchor(
            cursor.map(|p| p.1),
            y,
            old.1,
            image.1,
            viewport.1,
            self.viewport.1,
        ));
    }

    pub fn viewport(&self) -> Size {
        self.viewport
    }

    pub fn origin(&self, content: Size, image: Size) -> [i32; 2] {
        if self.content != content || self.image != image {
            return crate::origin(content, image);
        }
        let mut origin = crate::origin(self.viewport, image);
        for (pixel, axis) in origin.iter_mut().zip(&self.axes) {
            if axis.limit > 0 {
                *pixel = -(axis.offset.round() as i32);
            }
        }
        origin
    }

    pub fn contains(&self, (px, py): Point, svg_size: Option<Size>) -> bool {
        let image = svg_size.unwrap_or(self.image);
        let [x, y] = self.origin(self.content, image).map(f64::from);
        px >= x.max(0.)
            && px < (x + image.0 as f64).min(self.viewport.0 as f64)
            && py >= y.max(0.)
            && py < (y + image.1 as f64).min(self.viewport.1 as f64)
    }

    pub fn can_pan(&self) -> bool {
        self.axes.iter().any(|axis| axis.limit > 0)
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn press(&mut self, (x, y): Point) -> bool {
        let (w, h) = self.viewport;
        if !(0.0..self.content.0 as f64).contains(&x) || !(0.0..self.content.1 as f64).contains(&y) {
            return false;
        }
        let (index, pos, page) = match (x >= w as f64, y >= h as f64) {
            (false, false) => return false,
            (true, true) => return true,
            (false, true) => (0, x, w),
            (true, false) => (1, y, h),
        };
        let axis = &mut self.axes[index];
        let relative = pos - axis.start().round();
        if relative < 0. {
            axis.set(axis.offset - page as f64);
        } else if relative >= axis.thumb as f64 {
            axis.set(axis.offset + page as f64);
        } else {
            self.drag = Some((index, pos - axis.start()));
        }
        true
    }

    pub fn motion(&mut self, (x, y): Point) -> bool {
        let Some((index, grab)) = self.drag else { return false };
        let axis = &mut self.axes[index];
        let pos = if index == 0 { x } else { y };
        axis.set((pos - grab) * axis.limit as f64 / axis.travel.max(1) as f64);
        true
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    pub fn wheel(&mut self, mut dx: f64, mut dy: f64, shift: bool) -> bool {
        if self.drag.is_some() {
            return false;
        }

        if shift {
            return self.pan(if dx == 0. { dy } else { dx }, 0.);
        }

        if self.axes[1].limit == 0 && self.axes[0].limit > 0 && dx == 0. {
            dx = dy;
            dy = 0.;
        }
        self.pan(dx, dy)
    }

    pub fn pan(&mut self, dx: f64, dy: f64) -> bool {
        let mut changed = false;
        for (axis, delta) in self.axes.iter_mut().zip([dx, dy]) {
            let old = axis.offset;
            axis.set(old - delta);
            changed |= old != axis.offset;
        }
        changed
    }

    pub(crate) fn bars(&self, theme: Theme) -> impl Iterator<Item = Bar> + '_ {
        let (w, h) = self.viewport;
        let (cw, ch) = self.content;
        // Extend the bottom track under the shared corner.
        [(0, h, cw, ch - h), (w, 0, cw - w, h)]
            .into_iter()
            .enumerate()
            .filter_map(move |(index, rect)| {
                let axis = &self.axes[index];
                (rect.2 > 0 && rect.3 > 0).then(|| Bar {
                    rect,
                    vertical: index == 1,
                    start: axis.start().round() as u32,
                    length: axis.thumb,
                    theme,
                    active: self.drag.is_some_and(|(i, _)| i == index),
                })
            })
    }
}

pub(crate) struct Bar {
    pub rect: (u32, u32, u32, u32),
    vertical: bool,
    start: u32,
    length: u32,
    theme: Theme,
    active: bool,
}

impl Bar {
    pub fn show(&self, painter: &Painter) {
        let scale = painter.ctx().pixels_per_point();
        let (x, y, w, h) = self.rect;
        let colors = paint::palette(self.theme);
        let track = paint::rect(self.rect, scale);
        let painter = painter.with_clip_rect(track);
        painter.rect_filled(track, 0, colors.status);
        let thickness = if self.vertical { w } else { h };
        let inset = ((thickness as f32 * 0.22).round() as u32).min((thickness - 1) / 2);
        let breadth = thickness - 2 * inset;
        let thumb = if self.vertical {
            (x + inset, y + self.start, breadth, self.length)
        } else {
            (x + self.start, y + inset, self.length, breadth)
        };
        let radius = breadth.min(self.length) as f32 / (2. * scale);
        painter.rect_filled(
            paint::rect(thumb, scale),
            radius,
            if self.active { colors.check } else { colors.muted },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_anchors_pointer_across_scrollbar_changes() {
        let mut s = Scroll::default();
        let page = (800, 600);
        s.layout(page, (600, 600), 1.);
        s.zoom((1200, 1200), 1., Some((300., 120.)));
        assert_eq!(s.origin(page, (1200, 1200)), [-100, -120]);
        s.zoom((2400, 2400), 1., Some((300., 120.)));
        assert_eq!(s.origin(page, (2400, 2400)), [-500, -360]);
        s.zoom((600, 600), 1., Some((300., 120.)));
        assert_eq!(s.origin(page, (600, 600)), [100, 0]);
        assert_eq!(s.viewport(), page);
    }

    #[test]
    fn zoom_centers_keyboard_and_margin_input() {
        let page = (800, 600);
        for pointer in [None, Some((10., 90.))] {
            let mut s = Scroll::default();
            s.layout(page, (600, 600), 1.);
            s.zoom((1200, 1200), 1., pointer);
            assert_eq!(s.origin(page, (1200, 1200)), [-207, -307]);
        }
    }

    #[test]
    fn layout_reserves_only_required_tracks() {
        let mut s = Scroll::default();
        for (image, viewport, count) in [
            ((800, 600), (800, 600), 0),
            ((801, 400), (800, 586), 1),
            ((400, 601), (786, 600), 1),
            ((801, 600), (786, 586), 2),
            ((800, 601), (786, 586), 2),
            ((900, 700), (786, 586), 2),
            ((799, 599), (800, 600), 0),
        ] {
            s.layout((800, 600), image, 1.);
            assert_eq!(s.viewport(), viewport);
            assert_eq!(s.bars(Theme::Dark).count(), count);
        }
    }

    #[test]
    fn drag_and_track_clicks_stop_at_image_edges() {
        let mut s = Scroll::default();
        let size = (800, 600);
        let image = (2000, 1600);
        s.layout(size, image, 1.);
        assert_eq!(s.origin(size, image), [-607, -507]);
        assert!(!s.press((50., 50.)));
        assert!(!s.press((798., 610.)));
        assert!(s.press((393., 592.)));
        assert!(s.motion((-100., 592.)));
        assert_eq!(s.origin(size, image), [0, -507]);
        assert!(s.motion((900., 592.)));
        assert_eq!(s.origin(size, image), [-1214, -507]);
        s.release();
        assert!(!s.motion((12., 592.)));
        assert!(s.press((1., 592.)));
        assert_eq!(s.origin(size, image), [-428, -507]);
        assert!(s.press((794., 293.)));
        assert!(s.motion((794., 640.)));
        assert_eq!(s.origin(size, image), [-428, -1014]);
        s.release();
    }

    #[test]
    fn pan_tracks_pointer_only_on_overflowing_axes() {
        let mut s = Scroll::default();
        let size = (800, 600);
        s.layout(size, (400, 600), 1.);
        assert!(!s.can_pan());
        assert!(s.contains((200., 100.), None));
        for pos in [(199., 100.), (600., 100.), (300., 600.), (300., -1.)] {
            assert!(!s.contains(pos, None));
        }
        s.layout(size, (1200, 400), 1.);
        assert!(s.can_pan());
        assert!(!s.contains((500., 590.), None));
        assert!(!s.pan(0., 60.));
        assert!(s.pan(25., 60.));
        assert_eq!(s.origin(size, (1200, 400))[0], -175);
        s.layout(size, (1200, 900), 1.);
        assert!(s.pan(2000., -2000.));
        assert_eq!(s.origin(size, (1200, 900)), [0, -314]);
        assert!(!s.contains((786., 200.), None));
        s.layout(size, (400, 900), 1.);
        assert!(!s.wheel(0., 100., true));
    }

    #[test]
    fn wheel_and_resize() {
        let mut s = Scroll::default();
        let image = (1200, 900);
        s.layout((800, 600), image, 1.5);
        assert_eq!(s.viewport(), (779, 579));
        assert!(s.wheel(0., 2000., false));
        assert_eq!(s.origin((800, 600), image), [-211, 0]);
        assert!(s.wheel(0., -2000., true));
        assert_eq!(s.origin((800, 600), image), [-421, 0]);
        s.layout((900, 700), image, 1.);
        assert_eq!(s.origin((900, 700), image), [-314, 0]);
        s.layout((900, 1000), image, 1.);
        assert!(s.wheel(0., 1000., false));
        assert_eq!(s.origin((900, 1000), image), [0, 43]);
        s.layout((1200, 900), image, 1.);
        assert!(!s.wheel(100., -100., false));
        assert_eq!(s.origin((1200, 900), image), [0, 0]);
    }

    #[test]
    fn small_tracks_fit_inside_the_surface() {
        let mut s = Scroll::default();
        for size in [(1, 1), (2, 2), (3, 50), (120, 3), (33, 17)] {
            s.layout(size, (512, 512), 2.);
            for bar in s.bars(Theme::Light) {
                let (x, y, w, h) = bar.rect;
                assert!(x + w <= size.0 && y + h <= size.1);
                assert!(bar.start + bar.length <= if bar.vertical { h } else { w });
            }
        }
    }
}
