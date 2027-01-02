// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Worker-local display streams with independent snapshots for history.
mod pool;

use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::mpsc::SyncSender;
use std::sync::mpsc::{self};
use std::thread;
use std::time::Instant;

use image::RgbaImage;
pub use pool::DecoderPool;
pub use pool::PrefetchJob;
pub use pool::PrefetchPool;

use super::animation::Media;
use super::animation::Playback;
use super::animation::Replay;
use super::animation::TimedFrame;
use super::input::Cancel;
use super::input::Input;
use crate::formats;
use crate::formats::Prepared;
use crate::status::Info;
use crate::system::Stamp;
use crate::system::stamp;

type Size = (u32, u32);
enum Request {
    Stop,
    Next,
    Replay,
    Svg(Size),
}

pub enum Decoded {
    SvgReady(Size),
    SvgFrame(std::result::Result<Arc<RgbaImage>, String>),
    Loaded {
        first: Arc<RgbaImage>,
        svg_size: Option<Size>,
        info: Info,
        playback: Option<Playback>,
    },
    Next(Option<TimedFrame>),
    PlaybackFailed(String),
    Failed(String),
}

// The worker owns its event-loop proxy and never borrows the window.
pub struct Decoder {
    cancel: Cancel,
    document: Arc<OnceLock<formats::Svg>>,
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    request: Option<Arc<SyncSender<Request>>>,
    worker: Option<thread::JoinHandle<()>>,
    completion: mpsc::Receiver<()>,
    promotion: std::sync::Weak<pool::Handoff>,
}

/// Disconnect replaced decoders immediately, but only join finished threads
/// during normal operation. Dropping the collection joins any remaining workers.
#[derive(Default)]
pub struct RetiredDecoders(Vec<Decoder>);

impl RetiredDecoders {
    pub fn retire(&mut self, mut decoder: Decoder) {
        decoder.cancel();
        self.0.push(decoder);
    }

    /// Let one slow cancellation overlap the latest navigation. Coalesce
    /// further requests until a worker exits instead of growing the queue.
    pub fn can_navigate(&self) -> bool {
        self.0.len() < 2
    }

    /// Returns true while there are workers left to collect.
    pub fn reap(&mut self) -> bool {
        self.0.retain(|d| d.worker.as_ref().is_some_and(|w| !w.is_finished()));
        !self.0.is_empty()
    }

    /// Transfer cancelled threads to the viewer's shared exit deadline.
    /// Normal library shutdown still joins every worker.
    pub fn into_workers(self) -> impl Iterator<Item = thread::JoinHandle<()>> {
        self.0.into_iter().filter_map(|mut decoder| decoder.worker.take())
    }

    pub fn shutdown(&mut self) {
        for decoder in &mut self.0 {
            decoder.shutdown();
        }

        self.0.clear();
    }
}

/// A worker-independent image. Only SVG can be cached before rendering.
pub struct Snapshot {
    stamp: Stamp,
    image: Cached,
    info: Info,
    lease: Option<pool::Lease>,
}

enum Cached {
    Raster {
        first: Arc<RgbaImage>,
        replay: Option<Replay>,
    },
    Svg {
        document: formats::Svg,
        rendered: Option<Arc<RgbaImage>>,
    },
}

impl Cached {
    fn raster(media: &Media) -> Self {
        Self::Raster {
            first: media.first.clone(),
            replay: media.animation.as_ref().map(Replay::new),
        }
    }
}

impl Snapshot {
    #[cfg(test)]
    fn prepare(path: &Path, cancel: &Cancel) -> pool::Outcome {
        Self::speculate(path, cancel, &mut None)
    }

    fn speculate(path: &Path, cancel: &Cancel, local: &mut Option<Media>) -> pool::Outcome {
        if cancel.stopped() {
            return Err(pool::Failure::Cancelled);
        }

        let Some(before) = stamp(path).filter(|s| s.len <= crate::config::image_cache_limit() as u64) else {
            // Unstampable inputs and large files are display-only.
            return Ok(None);
        };
        let data = read(path, "prefetch", cancel);
        if cancel.stopped() {
            return Err(pool::Failure::Cancelled);
        }

        if stamp(path) != Some(before) {
            return Ok(None);
        }

        let (prepared, info) = data.map_err(|e| pool::Failure::Decode {
            stamp: before,
            message: e.to_string(),
        })?;
        let image = match prepared {
            Prepared::Svg(document) => Cached::Svg {
                document,
                rendered: None,
            },
            Prepared::Raster(media) => {
                let image = Cached::raster(&media);
                if media.animation.is_some() {
                    *local = Some(media);
                }

                image
            }
        };
        Ok(Some(Self {
            stamp: before,
            lease: None,
            image,
            info,
        }))
    }

    fn restore(self, path: &Path, cancel: &Cancel, rendered: &mut Option<Arc<RgbaImage>>) -> Option<(Prepared, Info)> {
        let prepared = match self.image {
            Cached::Svg {
                document,
                rendered: pixels,
            } => {
                *rendered = pixels;
                Prepared::Svg(document)
            }
            Cached::Raster { first, replay } => {
                let animation = match replay {
                    Some(replay) => Some(replay.restart(&first, || {
                        let file = super::input::open_input(path).ok()?;
                        let meta = file.metadata().ok()?;
                        if Stamp::from_metadata(&meta)? != self.stamp {
                            return None;
                        }

                        Input::file(file, &meta, cancel).ok()
                    })?),
                    None => None,
                };
                Prepared::Raster(Media { first, animation })
            }
        };
        Some((prepared, self.info))
    }

    /// The first two frames belong to both Replay and the live stream.
    /// Account for native scratch separately without counting those Arcs twice.
    fn estimate(&self, media: &Media) -> usize {
        use crate::formats::Format;
        let canvases: usize = match self.info.format {
            Format::Gif => 3,
            Format::Png => 4,
            Format::WebP => 5,
            Format::Avif => 12,
            Format::Jxl => 18,
            _ => 4,
        };
        let input = match &self.image {
            Cached::Raster {
                replay: Some(replay), ..
            } if replay.shares_encoded_input() => 0,
            _ => usize::try_from(self.stamp.len).unwrap_or(usize::MAX),
        };
        media
            .first
            .as_raw()
            .len()
            .saturating_mul(canvases)
            .saturating_add(input)
            .saturating_add(4 * 1024 * 1024)
    }

    pub fn live_bytes(&self) -> usize {
        self.lease.as_ref().map_or(0, |lease| lease.bytes)
    }

    pub fn release(&mut self) {
        drop(self.lease.take());
    }

    pub fn bytes(&self) -> usize {
        match &self.image {
            Cached::Raster { first, replay } => {
                replay.as_ref().map_or_else(|| first.as_raw().len(), |r| r.bytes(first))
            }
            Cached::Svg { rendered, .. } => usize::try_from(self.stamp.len)
                .unwrap_or(usize::MAX)
                .saturating_add(rendered.as_ref().map_or(0, |p| p.as_raw().len())),
        }
    }
}

fn timed<T, E>(
    cancel: &Cancel, path: &Path, source: &str, stage: &str, operation: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let start = Instant::now();
    let result = operation();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let status = if cancel.stopped() {
        "cancelled"
    } else if result.is_ok() {
        "ok"
    } else {
        "failed"
    };
    // A closed stdout pipe must not terminate the decoder worker.
    let _ = writeln!(std::io::stdout(), "[{source}] {stage} {status} {ms:.2} ms {path:?}");
    result
}

fn read(path: &Path, source: &str, cancel: &Cancel) -> crate::Result<(Prepared, Info)> {
    let input = timed(cancel, path, source, "read", || formats::read_image(path, cancel))?;
    cancel.check()?;
    let (format, len) = input.info()?;
    let image = timed(cancel, path, source, "decode", || formats::prepare(input))?;
    let animated = matches!(&image, Prepared::Raster(media) if media.animation.is_some());
    Ok((image, Info::new(format, path, animated, len)))
}

enum Initial {
    File,
    Snapshot(Snapshot),
    Promoted(pool::Outcome),
}

/// Sendable endpoints only. Native media is created inside run and stays local.
struct Display {
    path: PathBuf,
    emit: Box<dyn Fn(Decoded) -> bool + Send>,
    requests: mpsc::Receiver<Request>,
    shared: Arc<Mutex<Option<Snapshot>>>,
    export: Arc<OnceLock<formats::Svg>>,
    stop: Cancel,
    _completion: mpsc::Sender<()>,
    #[cfg(test)]
    fault: std::cell::Cell<Option<Fault>>,
}

impl Decoder {
    pub fn spawn(path: PathBuf, emit: impl Fn(Decoded) -> bool + Send + 'static) -> std::io::Result<Self> {
        Self::start(path, Initial::File, emit)
    }

    /// Detach the displayed data before retiring the worker. The next display
    /// will revalidate the file and use a fresh event ID on the next visit.
    pub fn take_snapshot(&self) -> Option<Snapshot> {
        self.snapshot.lock().ok()?.take()
    }

    pub fn restore(
        path: PathBuf, saved: Snapshot, emit: impl Fn(Decoded) -> bool + Send + 'static,
    ) -> std::io::Result<Self> {
        if saved.lease.is_some() {
            return pool::resume(path, saved, emit);
        }

        Self::start(path, Initial::Snapshot(saved), emit)
    }

    fn start(
        path: PathBuf, initial: Initial, emit: impl Fn(Decoded) -> bool + Send + 'static,
    ) -> std::io::Result<Self> {
        let (mut decoder, display) = Self::endpoints(path, Cancel::default(), emit);
        decoder.worker = Some(thread::Builder::new().name("image-decode".into()).spawn(move || {
            display.run(initial);
        })?);
        Ok(decoder)
    }

    fn endpoints(path: PathBuf, cancel: Cancel, emit: impl Fn(Decoded) -> bool + Send + 'static) -> (Self, Display) {
        let (request, requests) = mpsc::sync_channel(1);
        let (done, completion) = mpsc::channel();
        let decoder = Self {
            cancel,
            document: Arc::new(OnceLock::new()),
            snapshot: Arc::new(Mutex::new(None)),
            request: Some(Arc::new(request)),
            worker: None,
            completion,
            promotion: Default::default(),
        };
        let display = Display {
            path,
            emit: Box::new(emit),
            requests,
            shared: decoder.snapshot.clone(),
            export: decoder.document.clone(),
            stop: decoder.cancel.clone(),
            _completion: done,
            #[cfg(test)]
            fault: std::cell::Cell::new(FAULT.take()),
        };
        (decoder, display)
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Open,
    Restore,
    Promote,
    Next,
    Replay,
    FirstSvg,
    Redraw,
    Cancelled,
}

#[cfg(test)]
thread_local! {
    // Move a one-shot probe from the submitting test to its next display.
    static FAULT:std::cell::Cell<Option<Fault>>=const{std::cell::Cell::new(None)};
}

impl Display {
    #[cfg(test)]
    fn inject(&self, point: Fault) {
        if point == Fault::Open && self.fault.get() == Some(Fault::Cancelled) {
            self.stop.stop();
            panic!("cancelled decode");
        }

        if self.fault.get() == Some(point) {
            self.fault.take();
            panic!("injected decoder panic");
        }
    }

    fn run(self, initial: Initial) {
        self.present(initial, None);
    }

    fn panic_message(&self) -> String {
        format!("{}: decoder panicked", self.path.display())
    }

    fn present(self, initial: Initial, live: Option<Media>) {
        // Keep the endpoints outside the unwind boundary. Disarm before
        // invoking user code so a panicking callback never calls itself.
        type FailureEvent = fn(String) -> Decoded;
        let mut failure: Option<FailureEvent> = Some(Decoded::Failed);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.decode(initial, live, |event| {
                if self.stop.stopped() {
                    return false;
                }

                let next: Option<FailureEvent> = match &event {
                    Decoded::SvgReady(_) => Some(Decoded::Failed),
                    Decoded::Loaded { playback: Some(_), .. } | Decoded::Next(_) => Some(Decoded::PlaybackFailed),
                    _ => None,
                };
                failure = None;
                let sent = (self.emit)(event);
                if sent {
                    failure = next;
                }

                sent
            });
        }));
        if result.is_err()
            && !self.stop.stopped()
            && let Some(event) = failure
        {
            (self.emit)(event(self.panic_message()));
        }
    }

    fn decode(&self, initial: Initial, mut live: Option<Media>, mut emit: impl FnMut(Decoded) -> bool) {
        let Self {
            path,
            requests,
            shared,
            export,
            stop,
            ..
        } = self;
        if stop.stopped() {
            return;
        }

        #[cfg(test)]
        if live.is_some() || matches!(initial, Initial::Promoted(_)) {
            self.inject(Fault::Promote);
        }

        let saved = match initial {
            Initial::File => None,
            Initial::Snapshot(saved) => Some(saved),
            Initial::Promoted(outcome) => match outcome {
                Ok(saved) => saved,
                Err(pool::Failure::Decode { stamp: failed, message }) => {
                    if !stop.stopped() && stamp(path) == Some(failed) {
                        emit(Decoded::Failed(format!("{}: {message}", path.display())));
                        return;
                    }

                    None
                }
                Err(pool::Failure::Cancelled) => return,
                Err(pool::Failure::Worker(e)) => {
                    emit(Decoded::Failed(format!("{}: {e}", path.display())));
                    return;
                }
            },
        };
        if stop.stopped() {
            return;
        }

        let mut rendered = None;
        let before = stamp(path);
        let loaded = saved
            .filter(|saved| Some(saved.stamp) == before)
            .and_then(|saved| match live.take() {
                Some(media) => Some((Prepared::Raster(media), saved.info)),
                None => {
                    #[cfg(test)]
                    self.inject(Fault::Restore);
                    saved.restore(path, stop, &mut rendered)
                }
            })
            .map(|data| {
                let _ = writeln!(std::io::stdout(), "[display] reuse snapshot {path:?}");
                Ok(data)
            });
        // Release any stale codec before reopening the path.
        drop(live);
        let (prepared, info) = match loaded.unwrap_or_else(|| {
            #[cfg(test)]
            self.inject(Fault::Open);
            read(path, "display", stop)
        }) {
            Ok(data) => data,
            Err(e) => {
                emit(Decoded::Failed(format!("{}: {e}", path.display())));
                return;
            }
        };
        if stop.stopped() {
            return;
        }

        let (media, document) = match prepared {
            Prepared::Raster(media) => (media, None),
            Prepared::Svg(svg) => {
                if !emit(Decoded::SvgReady(svg.dimensions())) {
                    return;
                }
                let Ok(Request::Svg(size)) = requests.recv() else {
                    return;
                };
                if stop.stopped() {
                    return;
                }

                #[cfg(test)]
                self.inject(Fault::FirstSvg);
                let pixels = rendered.filter(|p| p.dimensions() == size).map_or_else(
                    || timed(stop, path, "display", "render-svg", || svg.render(size)).map(Arc::new),
                    Ok,
                );
                match pixels {
                    Ok(first) => (Media { first, animation: None }, Some(svg)),
                    Err(e) => {
                        emit(Decoded::Failed(format!("{}: {e}", path.display())));
                        return;
                    }
                }
            }
        };
        if let Some(svg) = &document {
            let _ = export.set(svg.clone());
        }

        if let Some(stamp) = before {
            let saved = Snapshot {
                lease: None,
                stamp,
                image: match &document {
                    Some(svg) => Cached::Svg {
                        document: svg.clone(),
                        rendered: Some(media.first.clone()),
                    },
                    None => Cached::raster(&media),
                },
                info: info.clone(),
            };
            if saved.bytes() <= crate::config::image_cache_limit() {
                *shared.lock().unwrap() = Some(saved);
            }
        }
        let (playback, animation) = media.animation.unzip();
        if !emit(Decoded::Loaded {
            first: media.first,
            svg_size: document.as_ref().map(|svg| svg.dimensions()),
            info,
            playback,
        }) {
            return;
        }

        if let Some(svg) = document {
            while let Ok(Request::Svg(size)) = requests.recv()
                && !stop.stopped()
            {
                // The tree is immutable. Each request owns a fresh pixmap,
                // so an unwind can discard this attempt and keep the tree.
                let frame = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    #[cfg(test)]
                    self.inject(Fault::Redraw);
                    let pixels = Arc::new(svg.render(size).map_err(|e| e.to_string())?);
                    if let Ok(mut snapshot) = shared.lock()
                        && let Some(saved) = snapshot.as_mut()
                        && let Cached::Svg { rendered, .. } = &mut saved.image
                    {
                        *rendered = Some(pixels.clone());
                    }

                    Ok(pixels)
                }))
                .unwrap_or_else(|_| Err(self.panic_message()));

                if !emit(Decoded::SvgFrame(frame)) {
                    break;
                }
            }
            return;
        }
        let Some(mut animation) = animation else {
            return;
        };
        while let Ok(request) = requests.recv()
            && !stop.stopped()
        {
            let cached = animation.is_cached();
            let frame = match request {
                Request::Next => {
                    #[cfg(test)]
                    self.inject(Fault::Next);
                    animation.read_next()
                }
                Request::Replay => {
                    #[cfg(test)]
                    self.inject(Fault::Replay);
                    animation.replay().map(Some)
                }
                _ => break,
            };
            if !cached
                && animation.is_cached()
                && let Some(saved) = shared.lock().unwrap().as_mut()
                && let Cached::Raster {
                    replay: Some(replay), ..
                } = &mut saved.image
            {
                replay.complete(&animation);
            }

            match frame {
                Ok(next) => {
                    if !emit(Decoded::Next(next)) {
                        break;
                    }
                }
                Err(e) => {
                    emit(Decoded::PlaybackFailed(format!("{}: {e}", path.display())));
                    break;
                }
            }
        }
    }
}

impl Decoder {
    // Only the consumption of a ready frame grants another decode.
    pub fn request_next(&self) -> crate::Result<()> {
        self.send(Request::Next)
    }

    pub fn request_replay(&self) -> crate::Result<()> {
        self.send(Request::Replay)
    }

    pub fn export(
        &self, pixels: Arc<RgbaImage>, orientation: crate::render::Orientation, info: &Info,
    ) -> super::save::Image {
        super::save::Image::new(pixels, self.document.get().cloned(), orientation, info.format)
    }

    pub fn request_svg(&self, size: Size) -> crate::Result<()> {
        self.send(Request::Svg(size))
    }

    fn send(&self, request: Request) -> crate::Result<()> {
        self.request
            .as_ref()
            .ok_or("decoder stopped")?
            .try_send(request)
            .map_err(|e| format!("decoder: {e}").into())
    }

    /// Signal running work and wake a parked worker without joining it.
    fn cancel(&mut self) {
        self.cancel.stop();
        if let Some(handoff) = self.promotion.upgrade() {
            handoff.cancel();
        }

        drop(self.request.take());
    }

    pub fn shutdown(&mut self) {
        self.cancel();
        let _ = self.completion.recv();
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("image-decode thread panicked during shutdown");
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.shutdown();
        } else {
            self.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    pub(super) const GIF: &str = "tests/fixtures/decode/cycle.gif";
    const SVG: &str = "tests/fixtures/formats/embedded.svg";

    pub(super) fn events() -> (impl Fn(Decoded) -> bool + Send + 'static, mpsc::Receiver<Decoded>) {
        let (tx, rx) = mpsc::channel();
        (move |e| tx.send(e).is_ok(), rx)
    }

    pub(super) fn failure(rx: mpsc::Receiver<Decoded>, path: &str, playback: bool) -> crate::Result<()> {
        let message = match rx.recv_timeout(TIMEOUT)? {
            Decoded::Failed(s) if !playback => s,
            Decoded::PlaybackFailed(s) if playback => s,
            _ => panic!("unexpected event"),
        };
        assert!(message.contains(path) && message.contains("panic"));
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        Ok(())
    }

    #[test]
    fn panic_loading_and_restoring_releases_the_same_worker() -> crate::Result<()> {
        let (wake, idle) = mpsc::channel();
        let mut pool = DecoderPool::new(1, move || {
            let _ = wake.send(thread::current().id());
        });
        let path = "tests/fixtures/oriented.jpg";
        let (emit, rx) = events();
        FAULT.set(Some(Fault::Open));
        let _failed = pool.display(path.into(), None, emit)?;
        failure(rx, path, false)?;
        let owner = idle.recv_timeout(TIMEOUT)?;
        let (tx, done) = mpsc::channel();
        let display = pool.display(path.into(), None, move |e| tx.send((thread::current().id(), e)).is_ok())?;
        let (worker, Decoded::Loaded { .. }) = done.recv_timeout(TIMEOUT)? else {
            panic!()
        };
        assert_eq!(worker, owner);
        let saved = display.take_snapshot().unwrap();
        idle.recv_timeout(TIMEOUT)?;
        let (emit, rx) = events();
        FAULT.set(Some(Fault::Restore));
        let _restore = pool.display(path.into(), Some(saved), emit)?;
        failure(rx, path, false)?;
        assert_eq!(owner, idle.recv_timeout(TIMEOUT)?);
        Ok(())
    }

    #[test]
    fn panic_reloading_invalid_snapshot_is_a_load_failure() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("changed.gif");
        std::fs::copy(GIF, &path)?;
        let (emit, rx) = events();
        let original = Decoder::spawn(path.clone(), emit)?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
        let saved = original.take_snapshot().unwrap();
        drop(original);
        std::fs::write(&path, b"replaced")?;
        let (emit, rx) = events();
        FAULT.set(Some(Fault::Open));
        let _decoder = Decoder::restore(path.clone(), saved, emit)?;
        failure(rx, path.to_str().unwrap(), false)
    }

    #[test]
    fn panic_playback_ends_after_one_failure() -> crate::Result<()> {
        for point in [Fault::Next, Fault::Replay] {
            let (emit, rx) = events();
            FAULT.set(Some(point));
            let decoder = Decoder::spawn(GIF.into(), emit)?;
            let Decoded::Loaded {
                first,
                playback: Some(_),
                ..
            } = rx.recv_timeout(TIMEOUT)?
            else {
                panic!()
            };
            if point == Fault::Next {
                decoder.request_next()?;
            } else {
                decoder.request_replay()?;
            }

            failure(rx, GIF, true)?;

            // The event sink drops before the request receiver. Completion drops last.
            assert!(matches!(
                decoder.completion.recv_timeout(TIMEOUT),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            assert!(decoder.request_next().is_err());
            let Cached::Raster { first: saved, .. } = decoder.take_snapshot().unwrap().image else {
                panic!()
            };
            assert!(Arc::ptr_eq(&saved, &first));
        }

        Ok(())
    }

    #[test]
    fn panic_svg_distinguishes_first_render_and_recovers_on_resize() -> crate::Result<()> {
        for point in [Fault::FirstSvg, Fault::Redraw] {
            let (emit, rx) = events();
            FAULT.set(Some(point));
            let decoder = Decoder::spawn(SVG.into(), emit)?;
            assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::SvgReady(_)));
            decoder.request_svg((120, 90))?;
            if point == Fault::FirstSvg {
                failure(rx, SVG, false)?;
                continue;
            }

            let Decoded::Loaded { first, .. } = rx.recv_timeout(TIMEOUT)? else {
                panic!()
            };
            decoder.request_svg((80, 60))?;
            let Decoded::SvgFrame(Err(message)) = rx.recv_timeout(TIMEOUT)? else {
                panic!()
            };
            assert!(message.contains(SVG) && message.contains("panic"));
            let Cached::Svg {
                rendered: Some(saved), ..
            } = decoder.take_snapshot().unwrap().image
            else {
                panic!()
            };
            assert!(Arc::ptr_eq(&saved, &first));
            decoder.request_svg((160, 120))?;
            let Decoded::SvgFrame(Ok(next)) = rx.recv_timeout(TIMEOUT)? else {
                panic!()
            };
            assert_eq!(next.dimensions(), (160, 120));
        }

        Ok(())
    }

    #[test]
    fn panic_after_cancel_or_in_callback_is_silent() -> crate::Result<()> {
        let (emit, rx) = events();
        FAULT.set(Some(Fault::Cancelled));
        let _decoder = Decoder::spawn(GIF.into(), emit)?;
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        let (tx, rx) = mpsc::channel();
        let _decoder = Decoder::spawn(GIF.into(), move |_| {
            tx.send(()).unwrap();
            panic!("event sink stopped");
        })?;
        rx.recv_timeout(TIMEOUT)?;
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        Ok(())
    }

    #[test]
    fn fifo_shutdown_before_and_during_input() -> crate::Result<()> {
        use rustix::fs::CWD;
        use rustix::fs::Mode;
        use rustix::fs::mkfifoat;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("image");
        mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR)?;
        for partial in [false, true] {
            let (tx, rx) = mpsc::channel();
            let mut decoder = Decoder::spawn(path.clone(), move |event| tx.send(event).is_ok())?;
            // Observe the open reader without connecting a writer or waking poll.
            let deadline = Instant::now() + TIMEOUT;
            while !std::fs::read_dir("/proc/self/fd")?
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target == path))
            {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            }

            let mut writer = None;
            if partial {
                let mut pipe = std::fs::File::options().write(true).open(&path)?;
                pipe.write_all(b"GIF89a")?;
                writer = Some(pipe);
            }

            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(60)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            let join = thread::spawn(move || decoder.shutdown());
            assert!(matches!(
                rx.recv_timeout(TIMEOUT),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            join.join().unwrap();
            drop(writer);
        }

        Ok(())
    }

    #[test]
    fn fifo_decodes_after_writer_closes() -> crate::Result<()> {
        use rustix::fs::CWD;
        use rustix::fs::Mode;
        use rustix::fs::mkfifoat;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("image");
        mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR)?;
        let (tx, rx) = mpsc::channel();
        let decoder = Decoder::spawn(path.clone(), move |event| tx.send(event).is_ok())?;
        let writer = thread::spawn(move || std::fs::write(path, include_bytes!("../../tests/fixtures/bounce.gif")));
        assert!(matches!(
            rx.recv_timeout(TIMEOUT)?,
            Decoded::Loaded { playback: Some(_), .. }
        ));
        writer.join().unwrap()?;
        drop(decoder);
        Ok(())
    }

    #[test]
    fn activation_reloads_changed_file() -> crate::Result<()> {
        let path = std::env::temp_dir().join(format!("r9view-prefetch-{}.png", std::process::id()));
        let mut file = std::fs::File::create_new(&path)?;
        std::io::copy(&mut std::fs::File::open("tests/fixtures/checker.png")?, &mut file)?;
        drop(file);
        let (ready, done) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let mut pool = PrefetchPool::default();
        let job = pool.submit(path.clone(), move || ready.send(()).unwrap())?.unwrap();
        done.recv_timeout(TIMEOUT)?;
        let saved = job.snapshot().unwrap();
        assert_eq!(saved.bytes(), 512 * 512 * 4);
        std::fs::copy("tests/fixtures/oriented.jpg", &path)?;
        let _decoder = Decoder::restore(path.clone(), saved, move |e| tx.send(e).is_ok())?;
        let event = rx.recv_timeout(TIMEOUT)?;
        std::fs::remove_file(path)?;
        let Decoded::Loaded { first, .. } = event else {
            panic!("expected updated file")
        };
        assert_eq!(first.dimensions(), (320, 480));
        Ok(())
    }

    #[test]
    fn completed_prefetch_reuses_pixels_and_revalidates_on_promotion() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.png");
        std::fs::copy("tests/fixtures/position.png", &path)?;
        let mut pool = PrefetchPool::default();
        let (tx, rx) = mpsc::channel();
        let job = pool.submit(path.clone(), move || tx.send(()).unwrap())?.unwrap();
        rx.recv_timeout(TIMEOUT)?;
        let saved = job.snapshot().unwrap();
        let Cached::Raster { first, .. } = &saved.image else {
            panic!()
        };
        let expected = first.clone();
        let (tx, rx) = mpsc::channel();
        let _decoder = Decoder::restore(path.clone(), saved, move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded { first, .. } = rx.recv_timeout(TIMEOUT)? else {
            panic!()
        };
        assert!(Arc::ptr_eq(&first, &expected));

        for deleted in [false, true] {
            let (done, ready) = mpsc::channel();
            let job = pool.submit(path.clone(), move || done.send(()).unwrap())?.unwrap();
            ready.recv_timeout(TIMEOUT)?;
            if deleted {
                std::fs::remove_file(&path)?;
            } else {
                std::fs::copy("tests/fixtures/oriented.jpg", &path)?;
            }

            let (tx, rx) = mpsc::channel();
            let _decoder = job.activate(move |e| tx.send(e).is_ok())?;
            let event = rx.recv_timeout(TIMEOUT)?;
            if deleted {
                assert!(matches!(event, Decoded::Failed(_)));
            } else {
                assert!(matches!(event, Decoded::Loaded { first, .. } if first.dimensions() == (320,480)));
            }
        }
        Ok(())
    }

    #[test]
    fn detached_animation_replays_and_finishes_without_occupying_the_pool() -> crate::Result<()> {
        let (idle, released) = mpsc::channel();
        let mut pool = PrefetchPool::new(1, move || {
            let _ = idle.send(());
        });
        let (ready, done) = mpsc::channel();
        let path = PathBuf::from("tests/fixtures/decode/cycle.gif");
        let job = pool.submit(path.clone(), move || ready.send(()).unwrap())?.unwrap();
        done.recv_timeout(TIMEOUT)?;
        let mut saved = job.snapshot().unwrap();
        // Exercise the worker-free fallback, including pause and manual replay.
        assert!(saved.live_bytes() > 0);
        saved.release();
        released.recv_timeout(TIMEOUT)?;
        let frame_bytes = 48 * 32 * 4;
        assert_eq!(saved.bytes(), frame_bytes * 2);
        let (tx, rx) = mpsc::channel();
        let display = Decoder::restore(path, saved, move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded {
            playback: Some(mut clock),
            ..
        } = rx.recv_timeout(TIMEOUT)?
        else {
            panic!()
        };
        let now = Instant::now();
        clock.start(now);
        clock.toggle_pause(now);
        assert!(clock.deadline().is_none());
        let (ready, done) = mpsc::channel();
        let next = pool
            .submit("tests/fixtures/oriented.jpg".into(), move || ready.send(()).unwrap())?
            .unwrap();
        done.recv_timeout(TIMEOUT)?;
        assert!(next.snapshot().is_some());
        let handles = pool.into_workers().collect::<Vec<_>>();
        assert_eq!(handles.len(), 1);
        for handle in handles {
            handle.join().unwrap();
        }

        clock.toggle_pause(now);
        for _ in 1..6 {
            let deadline = clock.deadline().unwrap();
            assert!(clock.advance(deadline).is_some());
            display.request_next()?;
            match rx.recv_timeout(TIMEOUT)? {
                Decoded::Next(Some(frame)) => clock.supply(frame),
                Decoded::Next(None) => clock.finish(),
                _ => panic!("playback failed"),
            }
        }

        assert!(clock.deadline().is_none());
        assert!(clock.request_replay(now));
        display.request_replay()?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Next(Some(_))));
        assert_eq!(display.take_snapshot().unwrap().bytes(), frame_bytes * 3);
        Ok(())
    }

    #[test]
    fn history_revalidates_updated_and_deleted_files() -> crate::Result<()> {
        let path = std::env::temp_dir().join(format!("r9view-history-{}.png", std::process::id()));
        let mut file = std::fs::File::create_new(&path)?;
        std::io::copy(&mut std::fs::File::open("tests/fixtures/checker.png")?, &mut file)?;
        drop(file);
        let (tx, rx) = mpsc::channel();
        let decoder = Decoder::spawn(path.clone(), move |e| tx.send(e).is_ok())?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
        let saved = decoder.take_snapshot().unwrap();
        std::fs::copy("tests/fixtures/oriented.jpg", &path)?;
        let (tx, rx) = mpsc::channel();
        let updated = Decoder::restore(path.clone(), saved, move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded { first, .. } = rx.recv_timeout(TIMEOUT)? else {
            panic!("missing replacement")
        };
        assert_eq!(first.dimensions(), (320, 480));
        std::fs::remove_file(&path)?;
        let (tx, rx) = mpsc::channel();
        let _deleted = Decoder::restore(path, updated.take_snapshot().unwrap(), move |e| tx.send(e).is_ok())?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Failed(_)));
        Ok(())
    }

    #[test]
    fn prefetched_svg_waits_for_display_size() -> crate::Result<()> {
        let (ready, done) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let mut pool = PrefetchPool::default();
        let job = pool
            .submit("tests/fixtures/formats/embedded.svg".into(), move || {
                ready.send(()).unwrap()
            })?
            .unwrap();
        done.recv_timeout(TIMEOUT)?;
        let saved = job.snapshot().unwrap();
        assert!(matches!(saved.image, Cached::Svg { rendered: None, .. }));
        assert_eq!(
            saved.bytes() as u64,
            std::fs::metadata("tests/fixtures/formats/embedded.svg")?.len()
        );
        assert!(rx.try_recv().is_err());
        let decoder = Decoder::restore("tests/fixtures/formats/embedded.svg".into(), saved, move |e| {
            tx.send(e).is_ok()
        })?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::SvgReady(_)));
        decoder.request_svg((120, 90))?;
        let Decoded::Loaded { first, .. } = rx.recv_timeout(TIMEOUT)? else {
            panic!("expected rendered SVG")
        };
        assert_eq!(first.dimensions(), (120, 90));
        let mut worker = decoder;
        for size in [(120, 90), (80, 60)] {
            let (tx, rx) = mpsc::channel();
            worker = Decoder::restore(
                "tests/fixtures/formats/embedded.svg".into(),
                worker.take_snapshot().unwrap(),
                move |e| tx.send(e).is_ok(),
            )?;
            assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::SvgReady(_)));
            worker.request_svg(size)?;
            let Decoded::Loaded { first: pixels, .. } = rx.recv_timeout(TIMEOUT)? else {
                panic!("expected SVG")
            };
            assert_eq!(pixels.dimensions(), size);
            assert_eq!(Arc::ptr_eq(&first, &pixels), size == (120, 90));
        }
        Ok(())
    }

    #[test]
    fn failed_prefetch_is_silent_until_selected() -> crate::Result<()> {
        let (ready, done) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let mut pool = PrefetchPool::default();
        let job = pool
            .submit("Cargo.toml".into(), move || ready.send(()).unwrap())?
            .unwrap();
        done.recv_timeout(TIMEOUT)?;
        assert!(rx.try_recv().is_err());
        let _decoder = job.activate(move |e| tx.send(e).is_ok())?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Failed(_)));
        Ok(())
    }

    #[test]
    fn static_files_decode_on_worker() {
        for (name, size) in [
            ("tests/fixtures/checker.png", (512, 512)),
            ("tests/fixtures/oriented.jpg", (320, 480)),
        ] {
            let (tx, rx) = mpsc::channel();
            let _worker = Decoder::spawn(name.into(), move |event| {
                tx.send((thread::current().id(), event)).is_ok()
            })
            .unwrap();
            let (id, event) = rx.recv_timeout(TIMEOUT).unwrap();
            assert_ne!(id, thread::current().id());
            let Decoded::Loaded {
                first, playback: None, ..
            } = event
            else {
                panic!("expected still image")
            };
            assert_eq!(first.dimensions(), size);
            assert!(matches!(
                rx.recv_timeout(TIMEOUT),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
        }
    }

    #[test]
    fn error_reaches_caller() {
        let (tx, rx) = mpsc::channel();
        let _worker = Decoder::spawn("Cargo.toml".into(), move |event| tx.send(event).is_ok()).unwrap();
        let Decoded::Failed(message) = rx.recv_timeout(TIMEOUT).unwrap() else {
            panic!("expected a decode failure");
        };
        assert_eq!(message, "Cargo.toml: Unsupported format");
    }

    #[test]
    fn in_place_changes_stop_playback_even_with_buffered_input() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        for truncate in [true, false] {
            let path = dir.path().join("input.gif");
            std::fs::copy("tests/fixtures/decode/cycle.gif", &path)?;
            let (tx, rx) = mpsc::channel();
            let worker = Decoder::spawn(path.clone(), move |e| tx.send(e).is_ok())?;
            assert!(matches!(
                rx.recv_timeout(TIMEOUT)?,
                Decoded::Loaded { playback: Some(_), .. }
            ));
            let mut file = std::fs::File::options().write(true).open(&path)?;
            if truncate {
                file.set_len(10)?;
            } else {
                file.write_all(b"changed")?;
                file.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
            }

            worker.request_next()?;
            assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::PlaybackFailed(msg)
                if msg.contains("file changed")));
        }

        Ok(())
    }

    #[test]
    fn single_play_replays_from_the_open_file_after_unlink() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("single.webp");
        let mut bytes = include_bytes!("../../tests/fixtures/decode/cycle.webp").to_vec();
        let anim = bytes.windows(4).position(|w| w == b"ANIM").unwrap();
        bytes[anim + 12..anim + 14].copy_from_slice(&1u16.to_le_bytes());
        std::fs::write(&path, bytes)?;
        let (tx, rx) = mpsc::channel();
        let worker = Decoder::spawn(path.clone(), move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded {
            first,
            playback: Some(mut clock),
            ..
        } = rx.recv_timeout(TIMEOUT)?
        else {
            panic!("expected an animation")
        };
        let mut now = Instant::now();
        clock.start(now);
        for pass in 0..3 {
            if pass > 0 {
                assert!(clock.request_replay(now));
                assert!(!clock.request_replay(now));
                assert!(clock.deadline().is_none());
                worker.request_replay()?;
                let Decoded::Next(Some(frame)) = rx.recv_timeout(TIMEOUT)? else {
                    panic!()
                };
                clock.supply(frame);
                assert_eq!(clock.advance(now).unwrap(), first);
                worker.request_next()?;
                let Decoded::Next(Some(frame)) = rx.recv_timeout(TIMEOUT)? else {
                    panic!()
                };
                clock.supply(frame);
            }

            for frame_no in 1..=2 {
                now = clock.deadline().unwrap();
                assert_ne!(clock.advance(now).unwrap(), first);
                worker.request_next()?;
                match rx.recv_timeout(TIMEOUT)? {
                    Decoded::Next(Some(frame)) if frame_no == 1 => clock.supply(frame),
                    Decoded::Next(None) if frame_no == 2 => clock.finish(),
                    _ => panic!("unexpected frame on pass {pass}"),
                }
            }

            if pass == 0 {
                std::fs::remove_file(&path)?;
            }

            now += Duration::from_secs(1);
            clock.start(now);
            assert!(clock.deadline().is_none());
        }

        Ok(())
    }

    #[test]
    fn file_history_reopens_only_the_same_animation() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cycle.gif");
        std::fs::copy("tests/fixtures/decode/cycle.gif", &path)?;
        let (tx, rx) = mpsc::channel();
        let worker = Decoder::spawn(path.clone(), move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded { first, .. } = rx.recv_timeout(TIMEOUT)? else {
            panic!()
        };
        let saved = worker.take_snapshot().unwrap();
        drop(worker);
        let (tx, rx) = mpsc::channel();
        let restored = Decoder::restore(path.clone(), saved, move |e| tx.send(e).is_ok())?;
        let Decoded::Loaded { first: again, .. } = rx.recv_timeout(TIMEOUT)? else {
            panic!()
        };
        assert!(Arc::ptr_eq(&first, &again));
        restored.request_next()?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Next(Some(_))));
        let saved = restored.take_snapshot().unwrap();
        drop(restored);
        std::fs::copy("tests/fixtures/position.png", &path)?;
        let (tx, rx) = mpsc::channel();
        let _updated = Decoder::restore(path, saved, move |e| tx.send(e).is_ok())?;
        assert!(matches!(
            rx.recv_timeout(TIMEOUT)?,
            Decoded::Loaded { playback: None, .. }
        ));
        Ok(())
    }

    #[test]
    fn truncated_gif_reports_playback_failure_after_two_frames() -> crate::Result<()> {
        let path = std::env::temp_dir().join(format!("r9view-truncated-{}.gif", std::process::id()));
        // The first two frames are complete, but the third is truncated.
        std::fs::File::create_new(&path)?.write_all(&include_bytes!("../../tests/fixtures/bounce.gif")[..2100])?;
        let (tx, rx) = mpsc::channel();
        let worker = Decoder::spawn(path.clone(), move |event| tx.send(event).is_ok())?;
        let loaded = rx.recv_timeout(TIMEOUT);
        std::fs::remove_file(&path)?;
        let Decoded::Loaded {
            playback: Some(mut playback),
            ..
        } = loaded?
        else {
            panic!("expected a playable GIF");
        };
        playback.start(Instant::now());
        playback.advance(playback.deadline().unwrap()).unwrap();
        worker.request_next()?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::PlaybackFailed(message)
            if message.contains(&path.display().to_string())));
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        Ok(())
    }

    #[test]
    fn slow_decoder_pause_and_shutdown() {
        let (tx, rx) = mpsc::channel();
        let worker = Decoder::spawn("tests/fixtures/bounce.gif".into(), move |event| tx.send(event).is_ok()).unwrap();
        let Decoded::Loaded {
            playback: Some(mut p), ..
        } = rx.recv_timeout(TIMEOUT).unwrap()
        else {
            panic!("expected GIF")
        };
        let start = Instant::now();
        p.start(start);
        let due = p.deadline().unwrap();
        p.advance(due).unwrap();
        // Simulate a late frame by withholding the next request.
        let late = due + Duration::from_secs(1);
        assert!(p.advance(late).is_none());
        assert!(p.deadline().is_none());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        worker.request_next().unwrap();
        p.toggle_pause(late);
        let Decoded::Next(Some(frame)) = rx.recv_timeout(TIMEOUT).unwrap() else {
            panic!("expected next GIF frame")
        };
        p.supply(frame);
        assert!(p.deadline().is_none());
        assert!(p.advance(late).is_none());
        p.toggle_pause(late);
        assert!(p.advance(late).is_some());
        assert!(p.deadline().is_none());
        drop(worker);
        assert!(matches!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn retirement_does_not_wait_for_an_in_flight_frame() -> crate::Result<()> {
        let (tx, rx) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let decoder = Decoder::spawn("tests/fixtures/bounce.gif".into(), move |event| {
            let next = matches!(event, Decoded::Next(Some(_)));
            if tx.send(event).is_err() {
                return false;
            }

            if next {
                // Hold the worker until the caller has retired it and reaped its peers.
                return blocked.recv_timeout(TIMEOUT).is_ok();
            }
            true
        })?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
        decoder.request_next()?;
        assert!(matches!(rx.recv_timeout(TIMEOUT)?, Decoded::Next(Some(_))));

        let mut retired = RetiredDecoders::default();
        decoder.request_next()?;
        retired.retire(decoder);
        assert!(retired.reap());
        assert!(retired.can_navigate());

        let (tx, idle) = mpsc::channel();
        let peer = Decoder::spawn("tests/fixtures/bounce.gif".into(), move |event| tx.send(event).is_ok())?;
        assert!(matches!(idle.recv_timeout(TIMEOUT)?, Decoded::Loaded { .. }));
        retired.retire(peer);
        assert!(!retired.can_navigate());
        let deadline = Instant::now() + TIMEOUT;
        while retired.0.len() > 1 {
            assert!(retired.reap());
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(retired.can_navigate());
        release.send(())?;
        retired.shutdown();
        assert!(!retired.reap());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
        Ok(())
    }

    #[test]
    fn shutdown_joins_pending_decode_and_releases_callback() {
        for _ in 0..32 {
            let (tx, rx) = mpsc::channel();
            let mut decoder =
                Decoder::spawn("tests/fixtures/bounce.gif".into(), move |event| tx.send(event).is_ok()).unwrap();
            assert!(matches!(rx.recv_timeout(TIMEOUT), Ok(Decoded::Loaded { .. })));
            decoder.request_next().unwrap();
            decoder.shutdown();
            // A result already sent before cancellation may still be queued.
            if let Ok(event) = rx.try_recv() {
                assert!(matches!(event, Decoded::Next(Some(_))));
            }

            assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
            assert!(decoder.request_next().is_err());
            decoder.shutdown();
        }
    }
}
