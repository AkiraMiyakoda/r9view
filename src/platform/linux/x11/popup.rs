// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::time::Duration;
use std::time::Instant;

use r9view::Result;
use r9view::menu::Menu;
use r9view::menu::Submenu;
use winit::window::Window as Parent;
use x11rb::CURRENT_TIME;
use x11rb::NONE;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::shape;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

use crate::platform::popup::Frame;
use crate::platform::popup::Input;
use crate::platform::popup::NativeMenu;
use crate::platform::popup::Paint;

#[derive(Clone, Copy)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    fn contains(self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    fn menu_scale(self, scale: f64) -> f64 {
        let (width, height) = Menu::panel_size(None);
        scale
            .min(self.h as f64 / height as f64)
            .min(self.w as f64 / width as f64)
    }

    fn place(self, cursor: (i32, i32), scale: f64, submenu: Submenu) -> [Self; 2] {
        let px = |v: u32| (v as f64 * scale).round() as i32;
        let (w, h) = Menu::panel_size(None);
        let (w, h, sub) = (px(w), px(h), px(Menu::panel_size(Some(submenu)).1));
        let right = self.x + self.w;
        let bottom = self.y + self.h;
        let fit = |p: i32, len: i32, min: i32, end: i32| p.clamp(min, (end - len).max(min));
        let y = fit(
            if cursor.1 + h > bottom { cursor.1 - h } else { cursor.1 },
            h,
            self.y,
            bottom,
        );
        let mut x = fit(cursor.0, w, self.x, right);
        let left = x + w * 2 > right && (x - self.x >= w || x - self.x > right - x - w);
        if self.w >= w * 2 {
            x = if left { x.max(self.x + w) } else { x.min(right - 2 * w) };
        }
        let (row, height) = submenu.branch_rect();
        let anchor = y + px(row);
        let sy = if anchor + sub > bottom {
            anchor + px(height) - sub
        } else {
            anchor
        };
        [
            Self { x, y, w, h },
            Self {
                x: fit(if left { x - w } else { x + w }, w, self.x, right),
                y: fit(sy, sub, self.y, bottom),
                w,
                h: sub,
            },
        ]
    }
}

pub(super) struct Popup {
    conn: RustConnection,
    ids: [Window; 2],
    rects: [Rect; 2],
    bounds: Rect,
    pos: (i32, i32),
    pub(super) scale: f64,
    depth: u8,
    gc: Gcontext,
    last: Option<Frame>,
    grabbed: bool,
    started: Instant,
}

impl Popup {
    pub(super) fn open(window: &Parent, scale: f64) -> Result<Self> {
        let (conn, index) = x11rb::connect(None)?;
        let screen = &conn.setup().roots[index];
        let depth = screen.root_depth;
        if !matches!(depth, 24 | 32)
            || !conn
                .setup()
                .pixmap_formats
                .iter()
                .any(|f| f.depth == depth && f.bits_per_pixel == 32)
        {
            return Err("unsupported X11 visual".into());
        }
        let pointer = conn.query_pointer(screen.root)?.reply()?;
        let pos = (pointer.root_x as i32, pointer.root_y as i32);
        let bounds = window
            .available_monitors()
            .map(|m| {
                let p = m.position();
                let s = m.size();
                Rect {
                    x: p.x,
                    y: p.y,
                    w: s.width as i32,
                    h: s.height as i32,
                }
            })
            .find(|r| r.contains(pos.0, pos.1))
            .unwrap_or(Rect {
                x: 0,
                y: 0,
                w: screen.width_in_pixels.into(),
                h: screen.height_in_pixels.into(),
            });
        let scale = bounds.menu_scale(scale);
        let rects = bounds.place(pos, scale, Submenu::Filters(r9view::view::Scale::Up));
        let ids = [conn.generate_id()?, conn.generate_id()?];
        for (id, r) in ids.into_iter().zip(rects) {
            conn.create_window(
                depth,
                id,
                screen.root,
                r.x.try_into()?,
                r.y.try_into()?,
                r.w.try_into()?,
                r.h.try_into()?,
                0,
                WindowClass::INPUT_OUTPUT,
                screen.root_visual,
                &CreateWindowAux::new()
                    .override_redirect(1)
                    .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION),
            )?
            .check()?;
        }
        let gc = conn.generate_id()?;
        conn.create_gc(gc, ids[0], &Default::default())?.check()?;
        Ok(Self {
            conn,
            gc,
            ids,
            rects,
            bounds,
            pos,
            scale,
            depth,
            last: None,
            grabbed: false,
            started: Instant::now(),
        })
    }

    fn paint(&self, i: usize, frame: &Frame, paint: &mut Paint<'_>) -> Result<()> {
        let r = self.rects[i];
        let id = self.ids[i];
        let mut data = paint(frame, i == 1, self.rects[1].x < self.rects[0].x)?;
        let stride = r.w as usize * 4;
        let mut shape = Vec::new();
        for (y, row) in data.chunks_exact_mut(stride).enumerate() {
            let inset = row.as_chunks::<4>().0.iter().take_while(|p| p[3] < 128).count() as i16;
            shape.push(Rectangle {
                x: inset,
                y: y as i16,
                width: (r.w - 2 * i32::from(inset)).max(1) as u16,
                height: 1,
            });
            for p in row.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
                p[3] = 255;
            }
        }
        shape::rectangles(
            &self.conn,
            shape::SO::SET,
            shape::SK::BOUNDING,
            ClipOrdering::Y_SORTED,
            id,
            0,
            0,
            &shape,
        )?
        .check()?;
        let rows = (240 * 1024 / stride).max(1);
        for (index, chunk) in data.chunks(rows * stride).enumerate() {
            self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                id,
                self.gc,
                r.w as u16,
                (chunk.len() / stride) as u16,
                0,
                (rows * index) as i16,
                0,
                self.depth,
                chunk,
            )?;
        }
        Ok(())
    }
}

impl NativeMenu for Popup {
    fn poll(&mut self, frame: Frame, paint: &mut Paint<'_>) -> Result<Vec<Input>> {
        let mut events = Vec::new();
        let mut dirty = self.last.as_ref() != Some(&frame);
        let expanded = frame.menu.expanded();
        if let Some(submenu) = frame.menu.submenu()
            && self.last.as_ref().and_then(|f| f.menu.submenu()) != Some(submenu)
        {
            let child = self.bounds.place(self.pos, self.scale, submenu)[1];
            self.conn.configure_window(
                self.ids[1],
                &ConfigureWindowAux::new().y(child.y).height(child.h as u32),
            )?;
            self.rects[1] = child;
        }

        while let Some(event) = self.conn.poll_for_event()? {
            let (x, y, button) = match event {
                Event::Expose(_) => {
                    dirty = true;
                    continue;
                }
                Event::ButtonPress(e) => (e.root_x, e.root_y, e.detail),
                Event::MotionNotify(e) => (e.root_x, e.root_y, 0),
                _ => continue,
            };
            let (x, y) = (i32::from(x), i32::from(y));
            let hit = (0..=usize::from(expanded))
                .rev()
                .find(|&i| self.rects[i].contains(x, y));
            if let Some(i) = hit
                && button <= 1
            {
                let r = self.rects[i];
                events.push(Input::Point {
                    child: i == 1,
                    x: (x - r.x) as f64 / self.scale,
                    y: (y - r.y) as f64 / self.scale,
                    click: button == 1,
                });
            } else if button != 0 {
                events.push(Input::Dismiss);
            }
        }

        if dirty {
            let previous = self.last.as_ref().is_some_and(|f| f.menu.expanded());
            if self.last.is_none() {
                self.conn.map_window(self.ids[0])?.check()?;
            }

            if expanded && !previous {
                self.conn.map_window(self.ids[1])?;
            } else if !expanded && previous {
                self.conn.unmap_window(self.ids[1])?;
            }
            self.paint(0, &frame, paint)?;
            if expanded {
                self.paint(1, &frame, paint)?;
            }
            self.last = Some(frame);
        }

        if !self.grabbed {
            let status = self
                .conn
                .grab_pointer(
                    false,
                    self.ids[0],
                    EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    NONE,
                    NONE,
                    CURRENT_TIME,
                )?
                .reply()?
                .status;
            self.grabbed = status == GrabStatus::SUCCESS;
            // A right-button press initially belongs to winit's implicit grab.
            if !self.grabbed && self.started.elapsed() > Duration::from_secs(5) {
                events.push(Input::Dismiss);
            }
        }
        self.conn.flush()?;
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn place_on_monitor_at_cursor() {
        let bounds = Rect {
            x: -1280,
            y: 0,
            w: 1280,
            h: 720,
        };
        let filters = Submenu::Filters(r9view::view::Scale::Up);
        let (row, height) = filters.branch_rect();
        let [root, _] = bounds.place((-3, 717), bounds.menu_scale(1.5), filters);
        assert!(root.y >= bounds.y && root.y + root.h <= bounds.y + bounds.h);
        let taller = Rect { h: 900, ..bounds };
        let [root, child] = taller.place((-3, 897), 1.5, filters);
        assert_eq!(root.w, 372);
        assert!(root.y + root.h <= 897 && root.x + root.w <= 0);
        assert_eq!(child.x + child.w, root.x);
        assert_eq!(child.y + child.h, root.y + ((row + height) as f64 * 1.5).round() as i32);
        assert!(child.y + child.h <= 900);
        let [root, child] = bounds.place((-1279, 0), 1., filters);
        assert_eq!(child.x, root.x + root.w);
        assert_eq!(child.y, root.y + row as i32);
        // On a shorter monitor neither edge of the zoom panel can align with its row.
        let short = Rect { h: 680, ..bounds };
        let [root, zoom] = short.place((-1279, 0), 1., Submenu::Zoom);
        let (row, height) = Submenu::Zoom.branch_rect();
        assert_eq!(zoom.y, short.y);
        assert!(zoom.y + zoom.h >= root.y + (row + height) as i32);
        assert!(zoom.y + zoom.h <= short.y + short.h);
        let tall = Rect { h: 1080, ..bounds };
        let [root, zoom] = tall.place((-1279, 0), 1., Submenu::Zoom);
        assert_eq!(zoom.y, root.y + row as i32);
        assert_eq!(zoom.h, 398);
    }
}
