// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::fs::File;
use std::io::Write;
use std::sync::Arc;

use image::ImageEncoder;
use image::RgbaImage;
use image::codecs::png::PngEncoder;
use rustix::fs::OFlags;
use rustix::fs::fcntl_getfl;
use rustix::fs::fcntl_setfl;
use wayland_client::protocol::wl_data_source;
use wayland_client::protocol::wl_keyboard;

use super::*;

const MIME: &str = "image/png";

fn encode(pixels: &RgbaImage) -> Result<Arc<Vec<u8>>> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(
        pixels.as_raw(),
        pixels.width(),
        pixels.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(Arc::new(png))
}

fn send_png(mut writer: File, png: &[u8]) -> std::io::Result<()> {
    // Some receivers supply a nonblocking pipe. On the dedicated sender
    // thread we can wait for space instead of truncating the PNG on EAGAIN.
    let flags = fcntl_getfl(&writer)?;
    if flags.contains(OFlags::NONBLOCK) {
        fcntl_setfl(&writer, flags - OFlags::NONBLOCK)?;
    }
    writer.write_all(png)
}

impl Guest {
    pub(super) fn copy(&mut self, pixels: Arc<RgbaImage>, orientation: r9view::render::Orientation) -> Result<()> {
        self.copy_job.start(move || encode(&orientation.pixels(pixels)))
    }

    pub(super) fn publish(&mut self, png: Arc<Vec<u8>>) -> Result<()> {
        self.queue.dispatch_pending(&mut self.state)?;
        let (seat, serial) = self.state.selection_serial.ok_or("missing Wayland input serial")?;
        let (_, Some(device)) = self.state.seats.get(&seat).ok_or("missing Wayland seat")? else {
            return Err("missing Wayland data device".into());
        };
        let manager = self
            .state
            .manager
            .as_ref()
            .ok_or("missing Wayland data device manager")?;
        let source = manager.create_data_source(&self.queue.handle(), png);
        source.offer(MIME.into());
        device.set_selection(Some(&source), serial);
        // Drag and clipboard selections have independent lifetimes.
        if let Some(old) = self.state.clipboard.replace(source) {
            old.destroy();
        }
        self.connection.flush()?;
        Ok(())
    }
}

impl State {
    pub(super) fn remove_keyboard(&mut self, seat: u32) {
        self.menus.keyboards.remove(&seat);
        if let Some(keyboard) = self.keyboards.remove(&seat)
            && keyboard.version() >= 3
        {
            keyboard.release();
        }
    }
}

// The shared display delivers the same input serials to winit and our queue.
impl Dispatch<WlKeyboard, u32> for State {
    fn event(
        state: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, seat: &u32, _: &Connection, _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key { serial, .. } = event {
            state.selection_serial = Some((*seat, serial));
        }
    }
}

impl Dispatch<WlDataSource, Arc<Vec<u8>>> for State {
    fn event(
        state: &mut Self, source: &WlDataSource, event: wl_data_source::Event, png: &Arc<Vec<u8>>, _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } if mime_type == MIME => {
                let png = png.clone();
                if let Err(e) = std::thread::Builder::new()
                    .name("clipboard-send".into())
                    .spawn(move || {
                        if let Err(e) = send_png(File::from(fd), &png) {
                            eprintln!("Wayland clipboard: failed to send PNG ({} bytes): {e}", png.len());
                        }
                    })
                {
                    eprintln!("Wayland clipboard: failed to start sender: {e}");
                }
            }
            wl_data_source::Event::Cancelled if state.clipboard.as_ref() == Some(source) => {
                state.clipboard = None;
                source.destroy();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_serves_rgba_until_cancelled() -> Result<()> {
        use std::io::Read;
        use std::os::unix::net::UnixStream;

        let (client, _server) = UnixStream::pair()?;
        let connection = Connection::from_socket(client)?;
        let queue = connection.new_event_queue::<State>();
        let handle = queue.handle();
        let registry = connection.display().get_registry(&handle, ());
        let manager: WlDataDeviceManager = registry.bind(1, 3, &handle, ());
        let mut pixels = image::open("tests/fixtures/checker.png")?.into_rgba8();
        pixels.put_pixel(0, 0, image::Rgba([12, 34, 56, 0]));
        pixels.put_pixel(1, 0, image::Rgba([240, 30, 10, 128]));
        let png = encode(&pixels)?;
        let source = manager.create_data_source(&handle, png.clone());
        let mut state = State {
            clipboard: Some(source.clone()),
            ..Default::default()
        };
        let dispatch = |state: &mut State, event| {
            <State as Dispatch<WlDataSource, Arc<Vec<u8>>>>::event(state, &source, event, &png, &connection, &handle);
        };
        for nonblocking in [true, false] {
            let (reader, writer) = rustix::pipe::pipe()?;
            if nonblocking {
                fcntl_setfl(&writer, OFlags::NONBLOCK)?;
                assert!(png.len() > rustix::pipe::fcntl_getpipe_size(&writer)?);
            }
            dispatch(
                &mut state,
                wl_data_source::Event::Send {
                    mime_type: MIME.into(),
                    fd: writer,
                },
            );
            let mut data = Vec::new();
            File::from(reader).read_to_end(&mut data)?;
            assert_eq!(data.len(), png.len());
            assert_eq!(image::load_from_memory(&data)?.into_rgba8(), pixels);
        }
        dispatch(&mut state, wl_data_source::Event::Cancelled);
        assert!(state.clipboard.is_none());
        assert!(!source.is_alive());
        Ok(())
    }
}
