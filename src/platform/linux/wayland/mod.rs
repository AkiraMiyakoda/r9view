// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! winit 0.30 delivers DroppedFile on X11 only. On Wayland use a guest
//! queue on the same display: winit remains the sole socket reader.
mod clipboard;
mod drag;
mod popup;

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use r9view::Result;
use smithay_client_toolkit::reexports::protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use smithay_client_toolkit::shell::WaylandSurface;
use wayland_client::Connection;
use wayland_client::Dispatch;
use wayland_client::EventQueue;
use wayland_client::Proxy;
use wayland_client::QueueHandle;
use wayland_client::WEnum;
use wayland_client::backend::Backend as WaylandBackend;
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_keyboard::WlKeyboard;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_pointer::{self};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_registry::{self};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_seat::{self};
use wayland_client::protocol::wl_surface::WlSurface;
use winit::dpi::PhysicalPosition;
use winit::event_loop::OwnedDisplayHandle;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::raw_window_handle::HasDisplayHandle;
use winit::raw_window_handle::RawDisplayHandle;
use winit::window::Window;
use winit::window::WindowAttributes;
use winit::window::WindowId;

use super::Backend;
use super::Event;
use crate::platform::popup::NativeMenu;

pub(super) struct Wayland {
    guest: Option<Guest>,
}

impl Wayland {
    pub(super) fn new(display: OwnedDisplayHandle) -> Self {
        let guest = Guest::new(display).map_err(|e| eprintln!("Wayland queue: {e}")).ok();
        Self { guest }
    }
}

impl Backend for Wayland {
    fn activate(&mut self, window: &Window, token: String) {
        if !token.is_empty()
            && let Some(guest) = &mut self.guest
            && let Some(activation) = &guest.state.activation
            && let Ok(parent) = Guest::parent_window(&guest.connection, window)
        {
            activation.activate(token, parent.wl_surface());
            let _ = guest.connection.flush();
        } else {
            window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
        }
    }

    fn copy(&mut self, pixels: Arc<image::RgbaImage>, orientation: r9view::render::Orientation) -> Result<()> {
        self.guest
            .as_mut()
            .ok_or("missing Wayland queue")?
            .copy(pixels, orientation)
    }

    fn window_attributes(&self, _: Option<PhysicalPosition<i32>>) -> Result<WindowAttributes> {
        Ok(Window::default_attributes().with_name("r9view", "r9view"))
    }

    fn open_popup(&mut self, window: &Window, pos: (f64, f64)) -> Result<(Box<dyn NativeMenu>, f64)> {
        self.guest
            .as_mut()
            .ok_or("missing Wayland queue")?
            .open_popup(window, pos)
    }

    fn start_drag(&mut self, _: WindowId, path: &Path) -> Result<()> {
        if let Some(guest) = &mut self.guest {
            guest.start_drag(super::uri::uri_list(path)?)?;
        }
        Ok(())
    }

    fn poll(&mut self) -> Option<Event> {
        let guest = self.guest.as_mut()?;
        if let Some(result) = guest.copy_job.poll() {
            return Some(Event::Copied(result.and_then(|png| guest.publish(png))));
        }

        match guest.poll() {
            Ok(path) => path.map(Event::Dropped),
            Err(e) => {
                eprintln!("Wayland queue: {e}");
                Some(Event::Disconnected)
            }
        }
    }

    fn poll_interval(&self) -> Option<Duration> {
        self.guest.as_ref().map(|_| Duration::from_millis(50))
    }

    fn shutdown(&mut self) {
        self.guest = None;
    }
}

const BTN_LEFT: u32 = 0x110;

struct Guest {
    state: State,
    copy_job: super::CopyJob<Arc<Vec<u8>>>,
    queue: EventQueue<State>,
    connection: Connection,
    // Must outlive all guest proxies and the guest backend (field drop order).
    _display: OwnedDisplayHandle,
}

impl Guest {
    fn new(display: OwnedDisplayHandle) -> Result<Self> {
        let RawDisplayHandle::Wayland(raw) = display.display_handle()?.as_raw() else {
            return Err("expected a Wayland display".into());
        };
        // SAFETY: _display owns the connection for the lifetime of the guest.
        // App dismisses popups before dropping the guest. All proxies stay on the event-loop thread.
        let backend = unsafe { WaylandBackend::from_foreign_display(raw.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        connection.flush()?;
        Ok(Self {
            state: State::default(),
            copy_job: Default::default(),
            queue,
            connection,
            _display: display,
        })
    }

    fn poll(&mut self) -> Result<Option<PathBuf>> {
        self.queue.dispatch_pending(&mut self.state)?;
        let path = self.state.read_drop();
        self.connection.flush()?;
        Ok(path)
    }
}

#[derive(Default)]
struct State {
    activation: Option<XdgActivationV1>,
    menus: popup::Globals,
    manager: Option<WlDataDeviceManager>,
    seats: HashMap<u32, (WlSeat, Option<WlDataDevice>)>,
    keyboards: HashMap<u32, WlKeyboard>,
    selection_serial: Option<(u32, u32)>,
    clipboard: Option<WlDataSource>,
    pointers: HashMap<u32, WlPointer>,
    focus: HashMap<u32, WlSurface>,
    press: Option<(u32, u32, WlSurface)>,
    source: Option<WlDataSource>,
    active: HashMap<u32, WlDataOffer>,
    transfer: Option<drag::Transfer>,
}

wayland_client::delegate_noop!(State: ignore XdgActivationV1);

impl State {
    fn remove_pointer(&mut self, seat: u32) {
        self.focus.remove(&seat);
        self.press.take_if(|(name, _, _)| *name == seat);
        if let Some(pointer) = self.pointers.remove(&seat)
            && pointer.version() >= 3
        {
            pointer.release();
        }
    }
}

impl Dispatch<WlSeat, u32> for State {
    fn event(
        state: &mut Self, seat: &WlSeat, event: wl_seat::Event, name: &u32, _: &Connection, qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Keyboard) {
                state.menus.keyboards.insert(*name);
                state
                    .keyboards
                    .entry(*name)
                    .or_insert_with(|| seat.get_keyboard(qh, *name));
            } else {
                state.remove_keyboard(*name);
            }

            if caps.contains(wl_seat::Capability::Pointer) {
                state
                    .pointers
                    .entry(*name)
                    .or_insert_with(|| seat.get_pointer(qh, *name));
            } else {
                state.remove_pointer(*name);
            }
        }
    }
}

impl Dispatch<WlPointer, u32> for State {
    fn event(
        state: &mut Self, _: &WlPointer, event: wl_pointer::Event, seat: &u32, _: &Connection, _: &QueueHandle<Self>,
    ) {
        state.menus.pointer(*seat, &event);
        if let wl_pointer::Event::Button { serial, .. } = &event {
            state.selection_serial = Some((*seat, *serial));
        }

        match event {
            wl_pointer::Event::Enter { surface, .. } => {
                state.focus.insert(*seat, surface);
            }
            wl_pointer::Event::Leave { .. } => {
                state.focus.remove(seat);
                state.press.take_if(|(name, _, _)| name == seat);
            }
            wl_pointer::Event::Button {
                serial,
                button: BTN_LEFT,
                state: button_state,
                ..
            } => {
                state.press.take_if(|(name, _, _)| name == seat);
                if button_state == WEnum::Value(wl_pointer::ButtonState::Pressed)
                    && let Some(surface) = state.focus.get(seat)
                {
                    state.press = Some((*seat, serial, surface.clone()));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self, registry: &WlRegistry, event: wl_registry::Event, _: &(), _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                state.menus.bind(registry, name, &interface, version, qh);
                match interface.as_str() {
                    "xdg_activation_v1" => state.activation = Some(registry.bind(name, 1, qh, ())),
                    "wl_data_device_manager" => state.manager = Some(registry.bind(name, version.min(3), qh, ())),
                    "wl_seat" => {
                        state
                            .seats
                            .insert(name, (registry.bind(name, version.min(5), qh, name), None));
                    }
                    _ => return,
                }

                if let Some(manager) = &state.manager {
                    for (&name, (seat, device)) in &mut state.seats {
                        device.get_or_insert_with(|| manager.get_data_device(seat, qh, name));
                    }
                }
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.remove_keyboard(name);
                state.selection_serial.take_if(|(seat, _)| *seat == name);
                state.remove_pointer(name);
                if let Some((seat, device)) = state.seats.remove(&name) {
                    if let Some(offer) = state.active.remove(&name) {
                        offer.destroy();
                    }

                    if let Some(device) = device
                        && device.version() >= 2
                    {
                        device.release();
                    }

                    if seat.version() >= 5 {
                        seat.release();
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_queue_keeps_wayland_window_settings() -> Result<()> {
        let mut backend = Wayland { guest: None };
        let attrs = backend.window_attributes(Some(PhysicalPosition::new(240, 120)))?;
        assert_eq!(attrs.position, None);
        assert!(backend.poll_interval().is_none());
        assert!(backend.poll().is_none());
        assert!(!backend.cancel_drag());
        Ok(())
    }
}
