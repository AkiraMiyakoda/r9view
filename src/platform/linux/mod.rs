// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Linux desktop integration for the viewer.
mod options;
mod portal;
mod uri;
mod wayland;
mod x11;

use i18n_embed_fl::fl;
use r9view::Result;
use r9view::i18n::LOADER;
use winit::event_loop::EventLoop;
use winit::platform::wayland::EventLoopBuilderExtWayland;
use winit::platform::x11::EventLoopBuilderExtX11;
use winit::platform::x11::EventLoopExtX11;

pub(crate) use self::options::Options;
pub(crate) use self::portal::Portal as Desktop;
use super::Backend;
use super::CopyJob;
use super::DesktopEvent;
use super::Event;

pub(crate) fn connect<T: 'static>(options: Options) -> Result<(EventLoop<T>, Box<dyn Backend>)> {
    let mut builder = EventLoop::<T>::with_user_event();
    let hint = if options.x11 {
        builder.with_x11();
        "X11 (DISPLAY)"
    } else if options.wayland {
        builder.with_wayland();
        "Wayland (WAYLAND_DISPLAY / WAYLAND_SOCKET)"
    } else {
        "Wayland / X11 (WAYLAND_DISPLAY / WAYLAND_SOCKET / DISPLAY)"
    };
    let events = builder
        .build()
        .map_err(|e| fl!(LOADER, "error-display", hint = hint, reason = e.to_string()))?;
    let backend: Box<dyn Backend> = if events.is_x11() {
        eprintln!("window_system=X11");
        Box::new(x11::X11::default())
    } else {
        eprintln!("window_system=Wayland");
        Box::new(wayland::Wayland::new(events.owned_display_handle()))
    };
    Ok((events, backend))
}
