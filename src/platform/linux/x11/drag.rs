// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Xdnd source. Keep the selection on a separate connection so winit
//! cannot consume requests intended for the outgoing drag.
use std::time::Duration;
use std::time::Instant;

use r9view::Result;
use x11rb::CURRENT_TIME;
use x11rb::NONE;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

x11rb::atom_manager! {
    Atoms: Cookies {
        XdndAware, XdndProxy, XdndSelection, XdndEnter, XdndLeave, XdndPosition,
        XdndStatus, XdndDrop, XdndFinished, XdndActionCopy, XdndActionPrivate,
        XdndActionList, TARGETS, UriList: b"text/uri-list",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    window: Window,
    recipient: Window,
    version: u32,
}

// Xdnd permits one outstanding Position. Keep the last coordinates even
// when the button is released before the previous Status arrives.
#[derive(Default)]
struct Motion {
    latest: Option<u32>,
    sent: Option<u32>,
    accepted: Option<bool>,
}

impl Motion {
    fn next_position(&mut self) -> Option<u32> {
        if self.sent == self.latest || (self.sent.is_some() && self.accepted.is_none()) {
            return None;
        }
        self.sent = self.latest;
        self.accepted = None;
        self.sent
    }
}

pub(super) struct Drag {
    conn: RustConnection,
    atoms: Atoms,
    root: Window,
    viewer: Window,
    source: Window,
    uri: String,
    target: Option<Target>,
    motion: Motion,
    released: Option<Instant>,
    dropped: bool,
}

impl Drag {
    pub(super) fn start(viewer: Window, uri: String) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        let source = conn.generate_id()?;
        conn.create_window(
            0,
            source,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &Default::default(),
        )?
        .check()?;
        conn.change_property32(
            PropMode::REPLACE,
            source,
            atoms.XdndActionList,
            AtomEnum::ATOM,
            &[atoms.XdndActionCopy],
        )?;
        conn.set_selection_owner(source, atoms.XdndSelection, CURRENT_TIME)?
            .check()?;
        Ok(Self {
            conn,
            atoms,
            root,
            viewer,
            source,
            uri,
            target: None,
            motion: Motion::default(),
            released: None,
            dropped: false,
        })
    }

    fn property(&self, window: Window, atom: Atom, kind: AtomEnum) -> Result<Option<u32>> {
        let value = self.conn.get_property(false, window, atom, kind, 0, 1)?.reply()?;
        Ok(value.value32().and_then(|mut values| values.next()))
    }

    fn target_at(&self, mut window: Window) -> Result<Option<Target>> {
        // Walk through window-manager frames to the first Xdnd-aware client.
        for _ in 0..32 {
            if window == NONE || window == self.viewer {
                break;
            }
            let mut recipient = window;
            if let Some(proxy) = self.property(window, self.atoms.XdndProxy, AtomEnum::WINDOW)?
                && proxy != NONE
                && self.property(proxy, self.atoms.XdndProxy, AtomEnum::WINDOW)? == Some(proxy)
            {
                recipient = proxy;
            }

            if let Some(version) = self.property(recipient, self.atoms.XdndAware, AtomEnum::ATOM)?
                && version >= 3
            {
                return Ok(Some(Target {
                    window,
                    recipient,
                    version: version.min(5),
                }));
            }
            window = self.conn.query_pointer(window)?.reply()?.child;
        }
        Ok(None)
    }

    fn send(&self, target: Target, kind: Atom, fields: [u32; 4]) -> Result<()> {
        let [a, b, c, d] = fields;
        let msg = ClientMessageEvent::new(32, target.window, kind, [self.source, a, b, c, d]);
        self.conn
            .send_event(false, target.recipient, EventMask::NO_EVENT, msg)?
            .ignore_error();
        self.conn.flush()?;
        Ok(())
    }

    fn selection(&self, request: SelectionRequestEvent) -> Result<()> {
        let property = if request.property == NONE {
            request.target
        } else {
            request.property
        };
        let mut reply = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: NONE,
        };
        if request.target == self.atoms.UriList {
            self.conn
                .change_property8(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    request.target,
                    self.uri.as_bytes(),
                )?
                .check()?;
            reply.property = property;
        } else if request.target == self.atoms.TARGETS {
            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    AtomEnum::ATOM,
                    &[self.atoms.TARGETS, self.atoms.UriList],
                )?
                .check()?;
            reply.property = property;
        }
        self.conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, reply)?
            .ignore_error();
        self.conn.flush()?;
        Ok(())
    }

    pub(super) fn dragging(&self) -> bool {
        self.released.is_none()
    }

    pub(super) fn cancel(&self) -> Result<()> {
        if !self.dropped
            && let Some(target) = self.target
        {
            self.send(target, self.atoms.XdndLeave, [0; 4])?;
        }
        Ok(())
    }

    // Return true while the selection owner must stay alive.
    pub(super) fn poll(&mut self) -> Result<bool> {
        let a = self.atoms;
        while let Some(event) = self.conn.poll_for_event()? {
            match event {
                Event::SelectionClear(_) => return Ok(false),
                Event::SelectionRequest(req) if req.selection == a.XdndSelection => self.selection(req)?,
                Event::ClientMessage(msg) if msg.format == 32 && msg.window == self.source => {
                    let data = msg.data.as_data32();
                    if self.target.is_none_or(|t| t.window != data[0]) {
                        continue;
                    }

                    if msg.type_ == a.XdndFinished && self.dropped {
                        return Ok(false);
                    }

                    if msg.type_ == a.XdndStatus {
                        self.motion.accepted =
                            Some(data[1] & 1 != 0 && (data[4] == a.XdndActionCopy || data[4] == a.XdndActionPrivate));
                    }
                }
                _ => {}
            }
        }

        if self.dropped {
            return Ok(self.released.is_some_and(|t| t.elapsed() < Duration::from_secs(10)));
        }

        // Winit owns the implicit button grab. Observe the root coordinates
        // without trying to grab the pointer a second time.
        if self.released.is_none() {
            let pointer = self.conn.query_pointer(self.root)?.reply()?;
            if !pointer.mask.contains(KeyButMask::BUTTON1) {
                self.released = Some(Instant::now());
            }
            let position = ((pointer.root_x as u16 as u32) << 16) | pointer.root_y as u16 as u32;
            if self.motion.latest != Some(position) || self.released.is_some() {
                let target = self.target_at(pointer.child)?;
                if self.target != target {
                    self.cancel()?;
                    self.target = target;
                    self.motion = Motion::default();
                    if let Some(t) = target {
                        self.send(t, a.XdndEnter, [t.version << 24, a.UriList, 0, 0])?;
                    }
                }

                self.motion.latest = Some(position);
            }
        }

        if let Some(t) = self.target
            && let Some(position) = self.motion.next_position()
        {
            self.send(t, a.XdndPosition, [0, position, CURRENT_TIME, a.XdndActionCopy])?;
        }

        if let Some(released) = self.released {
            let Some(t) = self.target else { return Ok(false) };
            if self.motion.accepted == Some(true) {
                self.send(t, a.XdndDrop, [0, CURRENT_TIME, 0, 0])?;
                self.dropped = true;
            } else if self.motion.accepted == Some(false) || released.elapsed() > Duration::from_millis(500) {
                self.cancel()?;
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_for_status_before_sending_final_position() {
        let mut motion = Motion {
            latest: Some(1),
            ..Default::default()
        };
        assert_eq!(motion.next_position(), Some(1));
        motion.latest = Some(2);
        assert_eq!(motion.next_position(), None);
        motion.latest = Some(3);
        motion.accepted = Some(true);
        assert_eq!(motion.next_position(), Some(3));
        assert_eq!(motion.accepted, None);
        motion.accepted = Some(false);
        assert_eq!(motion.next_position(), None);
        assert_eq!(motion.accepted, Some(false));
    }
}
