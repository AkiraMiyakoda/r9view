// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Native popup surfaces on the same guest event queue as drag and drop.
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::rc::Rc;
use std::rc::Weak;

use r9view::Result;
use r9view::config::keymap;
use r9view::menu::Menu;
use r9view::menu::Submenu;
use rustix::fs::MemfdFlags;
use rustix::fs::memfd_create;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_popup;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_surface;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_wm_base;
use smithay_client_toolkit::shell::xdg::XdgSurface;
use smithay_client_toolkit::shell::xdg::window::Window as ShellWindow;
use wayland_client::Connection;
use wayland_client::Dispatch;
use wayland_client::Proxy;
use wayland_client::QueueHandle;
use wayland_client::WEnum;
use wayland_client::backend::ObjectId;
use wayland_client::delegate_noop;
use wayland_client::protocol::wl_buffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard;
use wayland_client::protocol::wl_pointer::{self};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_shm;
use wayland_client::protocol::wl_shm_pool;
use wayland_client::protocol::wl_surface::WlSurface;
use winit::keyboard::ModifiersState;
use winit::keyboard::NamedKey;
use winit::keyboard::PhysicalKey;
use winit::platform::scancode::PhysicalKeyExtScancode;
use winit::platform::wayland::WindowExtWayland;
use winit::window::Window;

use super::BTN_LEFT;
use super::Guest;
use super::State;
use crate::platform::popup::Frame;
use crate::platform::popup::Input;
use crate::platform::popup::NativeMenu;
use crate::platform::popup::Paint;

#[derive(Default)]
pub(super) struct Globals {
    compositor: Option<WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm: Option<xdg_wm_base::XdgWmBase>,
    pub(super) keyboards: HashSet<u32>,
    press: Option<(u32, u32)>,
    session: Weak<RefCell<Session>>,
}

impl Globals {
    pub(super) fn bind(
        &mut self, registry: &WlRegistry, name: u32, interface: &str, version: u32, qh: &QueueHandle<State>,
    ) {
        match interface {
            "wl_compositor" if version >= 3 => self.compositor = Some(registry.bind(name, 3, qh, ())),
            "wl_shm" => self.shm = Some(registry.bind(name, 1, qh, ())),
            "xdg_wm_base" => self.wm = Some(registry.bind(name, 1, qh, ())),
            _ => {}
        }
    }

    pub(super) fn pointer(&mut self, seat: u32, event: &wl_pointer::Event) {
        use wl_pointer::ButtonState::Pressed;
        use wl_pointer::Event::*;
        if let Button {
            serial,
            button: 0x111,
            state: WEnum::Value(Pressed),
            ..
        } = event
        {
            self.press = Some((seat, *serial));
        }
        let Some(session) = self.session.upgrade() else { return };
        let mut s = session.borrow_mut();
        if s.seat_id != seat {
            return;
        }

        match event {
            Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                s.cursor = s.index(surface).map(|child| (child, *surface_x, *surface_y));
            }
            Motion {
                surface_x, surface_y, ..
            } => {
                s.cursor = s.cursor.map(|(child, _, _)| (child, *surface_x, *surface_y));
            }
            Leave { .. } => {
                s.cursor = None;
                return;
            }
            Button {
                state: WEnum::Value(Pressed),
                button,
                ..
            } => {
                if *button != BTN_LEFT || s.cursor.is_none() {
                    s.inputs.push(Input::Dismiss);
                    return;
                }
            }
            _ => return,
        }

        if let Some((child, x, y)) = s.cursor {
            s.inputs.push(Input::Point {
                child,
                x,
                y,
                click: matches!(event, Button { .. }),
            });
        }
    }
}

struct Context {
    compositor: WlCompositor,
    shm: wl_shm::WlShm,
    wm: xdg_wm_base::XdgWmBase,
    seat: WlSeat,
    serial: u32,
    scale: i32,
    qh: QueueHandle<State>,
}

struct Panel {
    surface: WlSurface,
    shell: xdg_surface::XdgSurface,
    popup: xdg_popup::XdgPopup,
    ready: bool,
    dirty: bool,
    left: bool,
}

enum Placement {
    Cursor(i32, i32),
    Branch(Submenu),
}

impl Context {
    fn panel(&self, parent: &xdg_surface::XdgSurface, placement: Placement) -> Panel {
        use xdg_positioner::Anchor;
        use xdg_positioner::ConstraintAdjustment as Adjust;
        use xdg_positioner::Gravity;
        let (w, h) = Menu::panel_size(match placement {
            Placement::Cursor(..) => None,
            Placement::Branch(submenu) => Some(submenu),
        });
        let position = self.wm.create_positioner(&self.qh, ());
        position.set_size(w as i32, h as i32);
        match placement {
            Placement::Cursor(x, y) => {
                position.set_anchor_rect(x, y, 1, 1);
                position.set_anchor(Anchor::BottomRight);
            }
            Placement::Branch(submenu) => {
                let (row, height) = submenu.branch_rect();
                position.set_anchor_rect(0, row as i32, w as i32, height as i32);
                position.set_anchor(Anchor::TopRight);
            }
        }
        position.set_gravity(Gravity::BottomRight);
        position.set_constraint_adjustment(Adjust::FlipX | Adjust::FlipY | Adjust::SlideX | Adjust::SlideY);
        let surface = self.compositor.create_surface(&self.qh, ());
        let shell = self.wm.get_xdg_surface(&surface, &self.qh, ());
        let popup = shell.get_popup(Some(parent), &position, &self.qh, ());
        position.destroy();
        popup.grab(&self.seat, self.serial);
        surface.set_buffer_scale(self.scale);
        surface.commit();
        Panel {
            surface,
            shell,
            popup,
            ready: false,
            dirty: true,
            left: false,
        }
    }

    fn paint(&self, panel: &mut Panel, child: bool, left: bool, frame: &Frame, paint: &mut Paint<'_>) -> Result<()> {
        if !panel.ready || !panel.dirty {
            return Ok(());
        }
        let (w, h) = Menu::panel_size(if child { frame.menu.submenu() } else { None });
        let (width, height) = (w as i32 * self.scale, h as i32 * self.scale);
        let mut pixels = paint(frame, child, left)?;
        // wl_shm ARGB8888 uses native-endian premultiplied components.
        for p in pixels.as_chunks_mut::<4>().0 {
            let argb = u32::from_be_bytes([p[3], p[0], p[1], p[2]]);
            p.copy_from_slice(&argb.to_ne_bytes());
        }
        let mut file = File::from(memfd_create(c"r9view-menu", MemfdFlags::CLOEXEC)?);
        file.write_all(&pixels)?;
        let pool = self
            .shm
            .create_pool(file.as_fd(), pixels.len().try_into()?, &self.qh, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        panel.surface.attach(Some(&buffer), 0, 0);
        panel.surface.damage(0, 0, w as i32, h as i32);
        panel.surface.commit();
        buffer.destroy();
        panel.dirty = false;
        Ok(())
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.popup.destroy();
        self.shell.destroy();
        self.surface.destroy();
    }
}

fn modifier(code: u32) -> Option<ModifiersState> {
    match code {
        29 | 97 => Some(ModifiersState::CONTROL),
        42 | 54 => Some(ModifiersState::SHIFT),
        56 | 100 => Some(ModifiersState::ALT),
        125 | 126 => Some(ModifiersState::SUPER),
        _ => None,
    }
}

struct Session {
    // Protocol requires destroying the innermost popup first.
    child: Option<Panel>,
    root: Panel,
    seat_id: u32,
    cursor: Option<(bool, f64, f64)>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    focused: bool,
    modifiers: Vec<u32>,
    inputs: Vec<Input>,
}

impl Session {
    fn index(&self, surface: &WlSurface) -> Option<bool> {
        if self.root.surface == *surface {
            Some(false)
        } else if self.child.as_ref().is_some_and(|c| c.surface == *surface) {
            Some(true)
        } else {
            None
        }
    }

    fn panels(&mut self) -> impl Iterator<Item = &mut Panel> {
        std::iter::once(&mut self.root).chain(&mut self.child)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(keyboard) = &self.keyboard
            && keyboard.version() >= 3
        {
            keyboard.release();
        }
    }
}

struct Popup {
    session: Rc<RefCell<Session>>,
    ctx: Context,
    last: Option<Frame>,
}

impl Guest {
    pub(super) fn parent_window(connection: &wayland_client::Connection, window: &Window) -> Result<ShellWindow> {
        let raw = window.xdg_toplevel().ok_or("missing Wayland toplevel")?;
        // SAFETY: winit owns this live xdg_toplevel on this display. The
        // borrowed parent is used synchronously before the window can close.
        let id = unsafe { ObjectId::from_ptr(XdgToplevel::interface(), raw.as_ptr().cast()) }?;
        let top = XdgToplevel::from_id(connection, id)?;
        let parent = ShellWindow::from_xdg_toplevel(&top).ok_or("missing parent xdg_surface")?;
        Ok(parent)
    }

    pub(super) fn open_popup(&mut self, window: &Window, pos: (f64, f64)) -> Result<(Box<dyn NativeMenu>, f64)> {
        self.queue.dispatch_pending(&mut self.state)?;
        let globals = &mut self.state.menus;
        let (seat_id, serial) = globals.press.take().ok_or("missing menu press")?;
        let seat = self.state.seats.get(&seat_id).ok_or("missing menu seat")?.0.clone();
        let parent = Self::parent_window(&self.connection, window)?;
        let scale = window.scale_factor();
        let ctx = Context {
            wm: globals.wm.clone().ok_or("missing xdg_wm_base")?,
            compositor: globals.compositor.clone().ok_or("missing wl_compositor")?,
            shm: globals.shm.clone().ok_or("missing wl_shm")?,
            seat,
            serial,
            scale: scale.ceil() as i32,
            qh: self.queue.handle(),
        };
        let keyboard = globals
            .keyboards
            .contains(&seat_id)
            .then(|| ctx.seat.get_keyboard(&ctx.qh, ()));
        let title = window.outer_size().height.saturating_sub(window.inner_size().height);
        let point = (
            (pos.0 / scale).floor() as i32,
            ((pos.1 + title as f64) / scale).floor() as i32,
        );
        let root = ctx.panel(parent.xdg_surface(), Placement::Cursor(point.0, point.1));
        let session = Rc::new(RefCell::new(Session {
            child: None,
            root,
            seat_id,
            cursor: None,
            keyboard,
            focused: false,
            modifiers: Vec::new(),
            inputs: vec![],
        }));
        globals.session = Rc::downgrade(&session);
        self.connection.flush()?;
        Ok((
            Box::new(Popup {
                ctx,
                session,
                last: None,
            }),
            scale.ceil(),
        ))
    }
}

impl NativeMenu for Popup {
    fn takes_focus(&self) -> bool {
        true
    }

    fn poll(&mut self, frame: Frame, paint: &mut Paint<'_>) -> Result<Vec<Input>> {
        let mut s = self.session.borrow_mut();
        let inputs = std::mem::take(&mut s.inputs);
        if inputs.iter().any(|e| matches!(e, Input::Dismiss)) {
            return Ok(inputs);
        }

        let submenu = frame.menu.submenu();
        if self.last.as_ref().and_then(|f| f.menu.submenu()) != submenu {
            s.child = None;
            if s.cursor.is_some_and(|(child, _, _)| child) {
                s.cursor = None;
            }
        }

        if let Some(submenu) = submenu
            && s.child.is_none()
            && s.root.ready
        {
            s.child = Some(self.ctx.panel(&s.root.shell, Placement::Branch(submenu)));
        }

        if self.last.as_ref() != Some(&frame) {
            for panel in s.panels() {
                panel.dirty = true;
            }
        }
        let left = s.child.as_ref().is_some_and(|p| p.left);
        self.ctx.paint(&mut s.root, false, left, &frame, paint)?;
        if let Some(child) = &mut s.child {
            self.ctx.paint(child, true, left, &frame, paint)?;
        }
        self.last = Some(frame);
        Ok(inputs)
    }
}

delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore xdg_positioner::XdgPositioner);

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _: &mut Self, wm: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(
        state: &mut Self, surface: &xdg_surface::XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event
            && let Some(session) = state.menus.session.upgrade()
            && let Some(p) = session.borrow_mut().panels().find(|p| p.shell == *surface)
        {
            surface.ack_configure(serial);
            p.ready = true;
            p.dirty = true;
        }
    }
}

impl Dispatch<xdg_popup::XdgPopup, ()> for State {
    fn event(
        state: &mut Self, popup: &xdg_popup::XdgPopup, event: xdg_popup::Event, _: &(), _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(session) = state.menus.session.upgrade() else {
            return;
        };
        let mut s = session.borrow_mut();
        if !s.panels().any(|p| p.popup == *popup) {
            return;
        }

        match event {
            xdg_popup::Event::PopupDone => s.inputs.push(Input::Dismiss),
            xdg_popup::Event::Configure { x, .. } if s.child.as_ref().is_some_and(|p| p.popup == *popup) => {
                s.child.as_mut().unwrap().left = x < 0;
                s.root.dirty = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self, kbd: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(session) = state.menus.session.upgrade() else {
            return;
        };
        let mut s = session.borrow_mut();
        if s.keyboard.as_ref() != Some(kbd) {
            return;
        }

        match event {
            wl_keyboard::Event::Enter { surface, keys, .. } => {
                s.focused = s.index(&surface).is_some();
                s.modifiers = keys
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|k| u32::from_ne_bytes(*k))
                    .filter(|&code| modifier(code).is_some())
                    .collect();
            }
            wl_keyboard::Event::Key { key, state, .. } if modifier(key).is_some() => {
                s.modifiers.retain(|&k| k != key);
                if state == WEnum::Value(wl_keyboard::KeyState::Pressed) {
                    s.modifiers.push(key);
                }
            }
            wl_keyboard::Event::Leave { .. } => s.focused = false,
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } if s.focused => {
                let key = match key {
                    1 => NamedKey::Escape,
                    28 | 96 => NamedKey::Enter,
                    103 => NamedKey::ArrowUp,
                    108 => NamedKey::ArrowDown,
                    105 => NamedKey::ArrowLeft,
                    106 => NamedKey::ArrowRight,
                    _ => {
                        let mods = s
                            .modifiers
                            .iter()
                            .filter_map(|&k| modifier(k))
                            .fold(ModifiersState::empty(), |m, flag| m | flag);
                        if let PhysicalKey::Code(code) = PhysicalKey::from_scancode(key)
                            && let Some(action) = keymap::get().lookup(mods, keymap::Input::Key(code))
                        {
                            s.inputs.push(Input::Shortcut(action));
                        }
                        return;
                    }
                };
                s.inputs.push(Input::Key(key));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use winit::window::Theme;

    use super::*;

    #[test]
    fn popup_configure_paint_and_dismiss() -> Result<()> {
        let (client, _peer) = UnixStream::pair()?;
        let connection = Connection::from_socket(client)?;
        let queue = connection.new_event_queue::<State>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let ctx = Context {
            compositor: registry.bind(1, 3, &qh, ()),
            wm: registry.bind(2, 1, &qh, ()),
            shm: registry.bind(3, 1, &qh, ()),
            seat: registry.bind(4, 5, &qh, 4),
            serial: 9,
            scale: 2,
            qh: qh.clone(),
        };
        let parent = ctx.compositor.create_surface(&qh, ());
        let shell = ctx.wm.get_xdg_surface(&parent, &qh, ());
        let root = ctx.panel(&shell, Placement::Cursor(3, 4));
        let surface = root.surface.clone();
        let session = Rc::new(RefCell::new(Session {
            root,
            child: None,
            seat_id: 4,
            cursor: None,
            keyboard: None,
            focused: false,
            modifiers: Vec::new(),
            inputs: vec![],
        }));
        let mut state = State::default();
        state.menus.session = Rc::downgrade(&session);
        let mut popup = Popup {
            ctx,
            session,
            last: None,
        };
        let mut menu = Menu::popup(2.);
        let frame = |m: &Menu| Frame {
            menu: m.clone(),
            mode: Default::default(),
            scale_filters: Default::default(),
            active: None,
            theme: Theme::Dark,
        };
        let mut paint = |frame: &Frame, child, _| {
            let (w, h) = frame.menu.panel_pixel_size(child);
            Ok(vec![0; (w * h * 4) as usize])
        };
        let configure = |state: &mut State, surface: xdg_surface::XdgSurface| {
            <State as Dispatch<xdg_surface::XdgSurface, ()>>::event(
                state,
                &surface,
                xdg_surface::Event::Configure { serial: 11 },
                &(),
                &connection,
                &qh,
            );
        };
        popup.poll(frame(&menu), &mut paint)?;
        assert!(!popup.session.borrow().root.ready);
        let root_shell = popup.session.borrow().root.shell.clone();
        configure(&mut state, root_shell);
        popup.poll(frame(&menu), &mut paint)?;
        assert!(!popup.session.borrow().root.dirty);
        state.menus.pointer(
            4,
            &wl_pointer::Event::Enter {
                surface,
                serial: 12,
                surface_x: 32.,
                surface_y: f64::from(Submenu::Filters(r9view::view::Scale::Up).branch_rect().0) + 12.,
            },
        );
        let events = popup.poll(frame(&menu), &mut paint)?;
        let Input::Point { child, x, y, .. } = events[0] else {
            panic!("missing pointer event")
        };
        assert!(menu.panel_point(child, x, y));
        popup.poll(frame(&menu), &mut paint)?;
        let (sub, role) = {
            let s = popup.session.borrow();
            let child = s.child.as_ref().unwrap();
            (child.shell.clone(), child.popup.clone())
        };
        configure(&mut state, sub);
        <State as Dispatch<xdg_popup::XdgPopup, ()>>::event(
            &mut state,
            &role,
            xdg_popup::Event::Configure {
                x: -248,
                y: 14,
                width: 248,
                height: Menu::panel_size(Some(Submenu::Filters(r9view::view::Scale::Up))).1 as i32,
            },
            &(),
            &connection,
            &qh,
        );
        popup.poll(frame(&menu), &mut paint)?;
        assert!(popup.session.borrow().child.as_ref().unwrap().left);
        assert!(menu.panel_point(false, 32., f64::from(Submenu::Zoom.branch_rect().0) + 12.));
        popup.poll(frame(&menu), &mut paint)?;
        assert!(!role.is_alive());
        let zoom = popup.session.borrow().child.as_ref().unwrap().shell.clone();
        configure(&mut state, zoom);
        popup.poll(frame(&menu), &mut paint)?;
        assert!(!popup.session.borrow().child.as_ref().unwrap().dirty);
        menu.back();
        popup.poll(frame(&menu), &mut paint)?;
        assert!(popup.session.borrow().child.is_none());
        let role = popup.session.borrow().root.popup.clone();
        <State as Dispatch<xdg_popup::XdgPopup, ()>>::event(
            &mut state,
            &role,
            xdg_popup::Event::PopupDone,
            &(),
            &connection,
            &qh,
        );
        assert!(matches!(
            popup.poll(frame(&menu), &mut paint)?.as_slice(),
            [Input::Dismiss]
        ));
        drop(popup);
        assert!(!role.is_alive());
        Ok(())
    }
}
