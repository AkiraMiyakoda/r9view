// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

mod drag;
mod popup;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use r9view::Result;
use resvg::tiny_skia::Pixmap;
use resvg::tiny_skia::Transform;
use resvg::usvg::Tree;
use winit::dpi::PhysicalPosition;
use winit::window::Icon;
use winit::window::Window;
use winit::window::WindowAttributes;
use winit::window::WindowId;

use super::Backend;
use super::Event;
use crate::platform::popup::NativeMenu;

#[derive(Default)]
pub(super) struct X11 {
    drag: Option<drag::Drag>,
    copy: super::CopyJob<arboard::Clipboard>,
    // Keep the X selection owner alive while other applications request PNG.
    clipboard: Option<arboard::Clipboard>,
}

impl Backend for X11 {
    fn copy(&mut self, pixels: Arc<image::RgbaImage>, orientation: r9view::render::Orientation) -> Result<()> {
        self.copy.start(move || {
            let pixels = orientation.pixels(pixels);
            let mut clipboard = arboard::Clipboard::new()?;
            clipboard.set_image(arboard::ImageData {
                width: pixels.width() as usize,
                height: pixels.height() as usize,
                bytes: pixels.as_raw().as_slice().into(),
            })?;
            Ok(clipboard)
        })
    }

    fn window_attributes(&self, position: Option<PhysicalPosition<i32>>) -> Result<WindowAttributes> {
        let mut attrs = Window::default_attributes().with_window_icon(Some(window_icon()?));
        if let Some(position) = position {
            attrs = attrs.with_position(position);
        }
        Ok(attrs)
    }

    fn open_popup(&mut self, window: &Window, _: (f64, f64)) -> Result<(Box<dyn NativeMenu>, f64)> {
        let popup = popup::Popup::open(window, window.scale_factor())?;
        let scale = popup.scale;
        Ok((Box::new(popup), scale))
    }

    fn start_drag(&mut self, window: WindowId, path: &Path) -> Result<()> {
        let uri = super::uri::uri_list(path)?;
        self.drag = Some(drag::Drag::start(u64::from(window).try_into()?, uri)?);
        Ok(())
    }

    fn drag_cursor(&self) -> bool {
        self.drag.as_ref().is_some_and(drag::Drag::dragging)
    }

    fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take_if(|d| d.dragging()) else {
            return false;
        };
        let _ = drag.cancel();
        true
    }

    fn poll(&mut self) -> Option<Event> {
        if let Some(result) = self.copy.poll() {
            return Some(Event::Copied(result.map(|clipboard| self.clipboard = Some(clipboard))));
        }
        let drag = self.drag.as_mut()?;
        match drag.poll() {
            Ok(true) => {}
            Ok(false) => self.drag = None,
            Err(e) => {
                eprintln!("X11 drag: {e}");
                self.drag = None;
            }
        }

        None
    }

    fn poll_interval(&self) -> Option<Duration> {
        (self.drag.is_some() || self.copy.0.is_some()).then_some(Duration::from_millis(16))
    }

    fn shutdown(&mut self) {
        self.drag = None;
    }
}

fn icon_pixels() -> Result<Pixmap> {
    const SIDE: u32 = 128;
    let svg = include_bytes!("../../../../assets/icon.svg");
    let tree = Tree::from_data(svg, &Default::default(), &Default::default())?;
    let mut pixels = Pixmap::new(SIDE, SIDE).ok_or("invalid icon size")?;
    let scale = SIDE as f32 / tree.size().width();
    let transform = Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixels.as_mut());
    Ok(pixels)
}

fn window_icon() -> Result<Icon> {
    let pixels = icon_pixels()?;
    let (width, height) = (pixels.width(), pixels.height());
    Ok(Icon::from_rgba(pixels.take_demultiplied(), width, height)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_backend_applies_window_position_without_drag_polling() -> Result<()> {
        let mut backend = X11::default();
        let position = PhysicalPosition::new(-1400, 120);
        let attrs = backend.window_attributes(Some(position))?;
        assert_eq!(attrs.position, Some(position.into()));
        assert!(attrs.window_icon.is_some());
        assert!(backend.poll_interval().is_none());
        assert!(backend.poll().is_none());
        assert!(!backend.cancel_drag());
        Ok(())
    }

    #[test]
    fn embedded_svg_creates_window_icon() -> r9view::Result<()> {
        let pixels = super::icon_pixels()?;
        assert_eq!((pixels.width(), pixels.height()), (128, 128));
        for (x, y) in [(0, 0), (64, 0), (64, 127), (0, 64), (127, 64)] {
            assert_eq!(pixels.pixel(x, y).unwrap().alpha(), 0);
        }

        for (x, y) in [(64, 64), (64, 5), (64, 122), (5, 64), (122, 64)] {
            assert_eq!(pixels.pixel(x, y).unwrap().alpha(), 255);
        }

        super::window_icon()?;
        Ok(())
    }
}
