// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Wayland data offers, outgoing drags and asynchronous URI transfers.
use std::fs::File;
use std::io::Read;
use std::io::Write;
use std::io::{self};
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use r9view::Result;
use rustix::fs::OFlags;
use rustix::fs::fcntl_setfl;
use rustix::pipe::PipeFlags;
use rustix::pipe::pipe_with;
use wayland_client::Connection;
use wayland_client::Dispatch;
use wayland_client::Proxy;
use wayland_client::QueueHandle;
use wayland_client::delegate_noop;
use wayland_client::event_created_child;
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_client::protocol::wl_data_device::{self};
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_offer::{self};
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_data_source::{self};

use super::Guest;
use super::State;
use crate::platform::linux::uri;

const MIME: &str = "text/uri-list";

impl Guest {
    pub(super) fn start_drag(&mut self, uri: String) -> Result<()> {
        // The guest queue receives the same button serial as winit.
        self.queue.dispatch_pending(&mut self.state)?;
        let Some((seat, serial, surface)) = self.state.press.take() else {
            return Ok(());
        };
        let Some((_, Some(device))) = self.state.seats.get(&seat) else {
            return Ok(());
        };
        let manager = self
            .state
            .manager
            .as_ref()
            .ok_or("missing Wayland data device manager")?;
        let source = manager.create_data_source(&self.queue.handle(), uri);
        source.offer(MIME.into());
        if source.version() >= 3 {
            source.set_actions(DndAction::Copy);
        }
        device.start_drag(Some(&source), &surface, None, serial);
        if let Some(old) = self.state.source.replace(source) {
            old.destroy();
        }
        self.connection.flush()?;
        Ok(())
    }
}

pub(super) struct Transfer {
    offer: WlDataOffer,
    reader: File,
    bytes: Vec<u8>,
    start: Instant,
}

impl State {
    pub(super) fn read_drop(&mut self) -> Option<PathBuf> {
        let transfer = self.transfer.as_mut()?;
        let result = (&mut transfer.reader).take(65536).read_to_end(&mut transfer.bytes);
        if let Err(e) = &result
            && e.kind() == io::ErrorKind::WouldBlock
            && transfer.start.elapsed() < Duration::from_secs(5)
            && transfer.bytes.len() < 65536
        {
            return None;
        }
        let transfer = self.transfer.take()?;
        let path = result.ok().and_then(|_| first_path(&transfer.bytes));
        if path.is_some() && transfer.offer.version() >= 3 {
            transfer.offer.finish();
        }
        transfer.offer.destroy();
        path
    }
}

fn first_path(bytes: &[u8]) -> Option<PathBuf> {
    let line = bytes
        .split(|&b| b == b'\n')
        .map(|s| s.strip_suffix(b"\r").unwrap_or(s))
        .find(|s| !s.is_empty() && !s.starts_with(b"#"))?;
    uri::local_path(line)
}

impl Dispatch<WlDataSource, String> for State {
    fn event(
        state: &mut Self, source: &WlDataSource, event: wl_data_source::Event, uri: &String, _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } if mime_type == MIME => {
                let uri = uri.clone();
                // A slow receiver must not block the window event loop.
                let _ = std::thread::Builder::new().name("drag-uri".into()).spawn(move || {
                    let _ = File::from(fd).write_all(uri.as_bytes());
                });
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished
                if state.source.as_ref() == Some(source) =>
            {
                state.source = None;
                source.destroy();
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlDataDeviceManager);

impl Dispatch<WlDataOffer, AtomicBool> for State {
    fn event(
        _: &mut Self, _: &WlDataOffer, event: wl_data_offer::Event, supported: &AtomicBool, _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event
            && mime_type == MIME
        {
            supported.store(true, Ordering::Relaxed);
        }
    }
}

impl Dispatch<WlDataDevice, u32> for State {
    event_created_child!(State, WlDataDevice, [0 => (WlDataOffer, AtomicBool::new(false))]);

    fn event(
        state: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, seat: &u32, _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // Clipboard offers are unrelated to drops. Never request their data.
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            wl_data_device::Event::Enter {
                serial,
                id: Some(offer),
                ..
            } => {
                let supported = offer
                    .data::<AtomicBool>()
                    .is_some_and(|flag| flag.load(Ordering::Relaxed));
                // Only v3 reports completion. A legacy source can outlive its drag.
                let own_drag = state.source.as_ref().is_some_and(|source| source.version() >= 3);
                if supported && state.transfer.is_none() && !own_drag {
                    if offer.version() >= 3 {
                        offer.set_actions(DndAction::Copy, DndAction::Copy);
                    }
                    offer.accept(serial, Some(MIME.into()));
                    state.active.insert(*seat, offer);
                } else {
                    offer.accept(serial, None);
                    offer.destroy();
                }
            }
            wl_data_device::Event::Leave => {
                if let Some(offer) = state.active.remove(seat) {
                    offer.destroy();
                }
            }
            wl_data_device::Event::Drop => {
                let Some(offer) = state.active.remove(seat) else { return };
                match receive(&offer) {
                    Ok(reader) => {
                        state.transfer = Some(Transfer {
                            offer,
                            reader,
                            bytes: Vec::new(),
                            start: Instant::now(),
                        })
                    }
                    Err(e) => {
                        eprintln!("Wayland drop: {e}");
                        offer.destroy();
                    }
                }
            }
            _ => {}
        }
    }
}

fn receive(offer: &WlDataOffer) -> io::Result<File> {
    let (read, write) = pipe_with(PipeFlags::CLOEXEC)?;
    fcntl_setfl(&read, OFlags::NONBLOCK)?;
    offer.receive(MIME.into(), write.as_fd());
    Ok(read.into())
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn send_file_and_finish_without_a_display() -> Result<()> {
        use std::os::unix::net::UnixStream;
        // Local proxies let us exercise the source callback without a compositor.
        let (client, _server) = UnixStream::pair()?;
        let connection = Connection::from_socket(client)?;
        let queue = connection.new_event_queue::<State>();
        let handle = queue.handle();
        let registry = connection.display().get_registry(&handle, ());
        let manager: WlDataDeviceManager = registry.bind(1, 3, &handle, ());
        let path = PathBuf::from("/tmp/画像 #100%?+ A.png");
        let uri = uri::uri_list(&path)?;
        let source = manager.create_data_source(&handle, uri.clone());
        let mut state = State {
            source: Some(source.clone()),
            ..Default::default()
        };
        let (read, fd) = pipe_with(PipeFlags::CLOEXEC)?;
        <State as Dispatch<WlDataSource, String>>::event(
            &mut state,
            &source,
            wl_data_source::Event::Send {
                mime_type: MIME.into(),
                fd,
            },
            &uri,
            &connection,
            &handle,
        );
        let mut payload = Vec::new();
        File::from(read).read_to_end(&mut payload)?;
        assert_eq!(first_path(&payload), Some(path));
        <State as Dispatch<WlDataSource, String>>::event(
            &mut state,
            &source,
            wl_data_source::Event::DndFinished,
            &uri,
            &connection,
            &handle,
        );
        assert!(state.source.is_none());
        assert!(!source.is_alive());
        Ok(())
    }

    #[test]
    fn local_uri_list() {
        assert_eq!(
            first_path(b"# files\r\n\r\nfile:///tmp/%E7%94%BB%E5%83%8F%20A%23.png\r\nfile:///tmp/2.png\r\n"),
            Some(PathBuf::from("/tmp/画像 A#.png"))
        );
        assert_eq!(
            first_path(b"file://localhost/tmp/My%20Folder/"),
            Some(PathBuf::from("/tmp/My Folder"))
        );
        assert_eq!(
            first_path(b"file:/tmp/%FF+1.gif")
                .unwrap()
                .as_os_str()
                .as_encoded_bytes(),
            b"/tmp/\xff+1.gif"
        );
    }

    #[test]
    fn rejects_nonlocal_or_invalid_paths() {
        for uri in [
            "",
            "# comment",
            "https://example.org/a.png",
            "file://remote/a",
            "file:relative",
            "file:///a%00b",
        ] {
            assert!(first_path(uri.as_bytes()).is_none(), "{uri}");
        }
    }
}
