// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! One backend per event loop. Native menus borrow the display and must
//! be dismissed before the backend releases its connection.
pub(crate) mod drag;
#[cfg(target_os = "linux")]
mod linux;
pub(crate) mod popup;

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use r9view::Result;
use winit::dpi::PhysicalPosition;
use winit::window::Window;
use winit::window::WindowAttributes;
use winit::window::WindowId;

#[cfg(target_os = "linux")]
pub(crate) use self::linux::Desktop;
#[cfg(target_os = "linux")]
pub(crate) use self::linux::Options;
#[cfg(target_os = "linux")]
pub(crate) use self::linux::connect;
use self::popup::NativeMenu;

pub(crate) enum DesktopEvent {
    Appearance(winit::window::Theme),
    Fonts(r9view::fonts::Fonts),
    RevealFailed(String),
    Saved(std::result::Result<Option<PathBuf>, String>),
    Selected(std::result::Result<Option<PathBuf>, String>),
}

pub(crate) enum Event {
    Copied(Result<()>),
    Dropped(PathBuf),
    Disconnected,
}

// Bound conversion memory to one snapshot even on repeated shortcuts.
struct CopyJob<T>(Option<JoinHandle<std::result::Result<T, String>>>);

impl<T> Default for CopyJob<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Send + 'static> CopyJob<T> {
    fn start(&mut self, prepare: impl FnOnce() -> Result<T> + Send + 'static) -> Result<()> {
        if self.0.is_none() {
            self.0 = Some(
                std::thread::Builder::new()
                    .name("image-copy".into())
                    .spawn(move || prepare().map_err(|e| e.to_string()))?,
            );
        }
        Ok(())
    }

    fn poll(&mut self) -> Option<Result<T>> {
        let worker = self.0.take_if(|w| w.is_finished())?;
        Some(match worker.join() {
            Ok(result) => result.map_err(Into::into),
            Err(_) => Err("clipboard worker stopped".into()),
        })
    }
}

pub(crate) trait Backend {
    fn copy(&mut self, pixels: Arc<image::RgbaImage>, orientation: r9view::render::Orientation) -> Result<()>;
    fn window_attributes(&self, position: Option<PhysicalPosition<i32>>) -> Result<WindowAttributes>;
    fn open_popup(&mut self, window: &Window, pos: (f64, f64)) -> Result<(Box<dyn NativeMenu>, f64)>;
    fn start_drag(&mut self, window: WindowId, path: &Path) -> Result<()>;
    fn poll(&mut self) -> Option<Event>;
    fn poll_interval(&self) -> Option<Duration>;
    fn shutdown(&mut self);

    fn drag_cursor(&self) -> bool {
        false
    }

    fn cancel_drag(&mut self) -> bool {
        false
    }
}
