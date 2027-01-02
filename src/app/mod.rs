// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Event loop and coordination between the window, decoder and file selection.
mod cli;
mod folder;
mod prefetch;

use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use i18n_embed_fl::fl;
use r9view::Result;
use r9view::decoder::Decoded;
use r9view::decoder::Decoder;
use r9view::decoder::RetiredDecoders;
use r9view::i18n::LOADER;
use r9view::view::Direction;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::event_loop::ControlFlow;
use winit::event_loop::EventLoopProxy;
use winit::window::Theme;
use winit::window::WindowId;

pub(crate) use self::cli::Cli;
use self::folder::Folder;
use self::folder::FolderScans;
use self::prefetch::Prefetch;
use crate::platform::Backend;
use crate::platform::Desktop;
use crate::platform::DesktopEvent;
use crate::platform::Event;
use crate::platform::{self};
use crate::window::Command;
use crate::window::View;
use crate::window::{self};

type MoveRequest = (Direction, bool);

// Only consume a queued move for the source that owns the delivered
// result. A delayed assignment failure belongs to the waiting ID.
fn accept_scan(
    current: Option<u64>, queued: &mut Option<MoveRequest>, delivery: Option<(u64, std::io::Result<Folder>)>,
) -> Option<(std::io::Result<Folder>, Option<MoveRequest>)> {
    let (id, result) = delivery?;
    (current == Some(id)).then(|| (result, queued.take()))
}

enum Load {
    StartupPipe,
    File,
    Folder(Folder),
    Navigate { direction: Direction, remaining: usize },
}

impl Load {
    fn navigate(folder: &Folder, origin: &Path, direction: Direction) -> Option<(PathBuf, Self)> {
        let path = folder.adjacent(origin, direction)?;
        // The first candidate is already selected. Only a listed origin
        // occupies another slot in this snapshot.
        let remaining = if folder.skip_errors() {
            folder.len() - 1 - usize::from(folder.contains(origin))
        } else {
            0
        };
        Some((path, Self::Navigate { direction, remaining }))
    }

    fn retry(&mut self, path: &Path, current: Option<&Folder>) -> Option<PathBuf> {
        match self {
            Self::Folder(folder) if folder.skip_errors() => folder.step(path, Direction::Next, false),
            Self::StartupPipe | Self::File | Self::Folder(_) => None,
            Self::Navigate { direction, remaining } => {
                *remaining = remaining.checked_sub(1)?;
                current?.adjacent(path, *direction)
            }
        }
    }
}

// Accumulate moves from the most recent target, even before its worker
// starts. A boundary leaves the pending decode and its retry policy intact.
fn step_navigation(
    folder: &Folder, current: &Path, direction: Direction, pending: &mut Option<(Source, Load)>,
    target: &mut Option<(PathBuf, Load)>, retired: &mut RetiredDecoders, prefetch: &mut Prefetch,
) -> bool {
    let origin = match pending {
        Some((source, Load::Navigate { .. })) => source.path.as_path(),
        Some(_) => return false,
        None => target.as_ref().map_or(current, |(path, _)| path.as_path()),
    };
    let Some((path, load)) = Load::navigate(folder, origin, direction) else {
        return false;
    };

    if let Some((source, _)) = pending.take() {
        retired.retire(source.decoder);
    }

    *target = (path != current).then_some((path, load));
    prefetch.retain_deferred(target.as_ref().map(|(path, _)| path.as_path()));
    true
}

enum Message {
    Desktop(DesktopEvent),
    Image(u64, Decoded),
    Dropped(std::result::Result<(PathBuf, Option<Folder>), String>),
    Scanned(u64, Option<std::io::Result<Folder>>),
    Prefetched(u64),
    DecoderIdle,
}

struct Source {
    id: u64,
    path: PathBuf,
    decoder: Decoder,
}

enum Replacement {
    Committed(Option<Source>),
    Rejected(Source, Box<dyn std::error::Error>),
}

impl Source {
    fn begin(
        pool: &mut Prefetch, path: PathBuf, id: u64, emit: impl Fn(Decoded) -> bool + Send + 'static,
    ) -> std::io::Result<Self> {
        let decoder = pool.display(&path, emit)?;
        Ok(Self { id, path, decoder })
    }

    // Discard the old navigation plan only after decoding and view setup
    // have both succeeded. Return the displaced or rejected source for retirement.
    fn commit(
        self, current: &mut Option<Source>, scans: &mut FolderScans, queued: &mut Option<MoveRequest>,
        ready: Result<()>,
    ) -> Replacement {
        match ready {
            Ok(()) => Replacement::Committed(self.install(current, scans, queued)),
            Err(error) => Replacement::Rejected(self, error),
        }
    }

    fn install(
        self, current: &mut Option<Source>, scans: &mut FolderScans, queued: &mut Option<MoveRequest>,
    ) -> Option<Source> {
        scans.cancel();
        *queued = None;
        current.replace(self)
    }

    fn start(pool: &mut Prefetch, path: PathBuf, id: u64, proxy: &EventLoopProxy<Message>) -> Result<Self> {
        let tx = proxy.clone();
        let emit = move |event| tx.send_event(Message::Image(id, event)).is_ok();
        Ok(Self::begin(pool, path, id, emit)?)
    }
}

// Only for process exit. A filesystem call can outlive cancellation. Give
// all read-only workers one shared grace period, regardless of their count.
fn finish_reads(workers: impl Iterator<Item = std::thread::JoinHandle<()>>, timeout: Duration) {
    let mut workers: Vec<_> = workers.collect();
    let deadline = Instant::now() + timeout;
    while !workers.is_empty() {
        for worker in workers.extract_if(.., |worker| worker.is_finished()) {
            if worker.join().is_err() {
                eprintln!("shutdown: image or folder worker panicked");
            }
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if workers.is_empty() {
            break;
        }

        if remaining.is_zero() {
            eprintln!("shutdown: detaching {} unfinished read workers", workers.len());
            break;
        }

        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

struct App {
    settings: Option<window::settings::Settings>,
    defaults: Option<r9view::config::Config>,
    theme: Option<Theme>,
    desktop: Option<Desktop>,
    initial_window: Option<window::InitialWindow>,
    proxy: EventLoopProxy<Message>,
    current: Option<Source>,
    next_id: u64,
    prefetch: Prefetch,
    folder_scans: FolderScans,
    queued_navigation: Option<MoveRequest>,
    navigation_target: Option<(PathBuf, Load)>,
    retired: RetiredDecoders,
    pending: Option<(Source, Load)>,
    folder: Option<Folder>,
    scan: Option<std::thread::JoinHandle<()>>,
    choosing: bool,
    external_path: Option<PathBuf>,
    activation: Option<String>,
    view: Option<View>,
    // Native popups in the view must be dropped before their display.
    backend: Box<dyn Backend>,
    error: Option<Box<dyn std::error::Error>>,
}

impl App {
    fn install_view(&mut self, events: &ActiveEventLoop, result: Result<View>) {
        match result {
            Ok(mut view) => {
                if let Some(theme) = self.theme {
                    view.set_theme(theme);
                }
                self.view = Some(view);
            }
            Err(e) => {
                self.error = Some(e);
                events.exit();
            }
        }
    }

    fn svg_ready(&mut self, events: &ActiveEventLoop, id: u64, intrinsic: (u32, u32)) -> Result<()> {
        if let Some((source, _)) = self.pending.as_ref().filter(|(s, _)| s.id == id) {
            let view = self.view.as_ref().ok_or("missing active window")?;
            source.decoder.request_svg(view.svg_target(intrinsic))
        } else if let Some(current) = self.current.as_ref().filter(|s| s.id == id) {
            let window = self.initial_window.insert(View::window(events, self.backend.as_ref())?);
            current.decoder.request_svg(window.svg_target(intrinsic))
        } else {
            Ok(())
        }
    }

    fn update_navigation(&mut self) {
        let Some(source) = &self.current else { return };
        if let Some(view) = &mut self.view {
            let position = self.folder.as_ref().and_then(|folder| folder.position(&source.path));
            let candidate = match (&self.navigation_target, &self.pending) {
                (Some((path, _)), _) => Some(path),
                (_, Some((pending, Load::Navigate { .. }))) => Some(&pending.path),
                _ => None,
            };
            let origin = candidate.unwrap_or(&source.path);
            let loading = candidate.and_then(|path| {
                let position = self.folder.as_ref()?.position(path)?;
                Some(r9view::status::loading(position, path))
            });
            let available = |direction| {
                self.folder
                    .as_ref()
                    .is_none_or(|folder| folder.adjacent(origin, direction).is_some())
            };
            view.set_navigation(
                position,
                loading,
                r9view::menu::Navigation {
                    previous: available(Direction::Previous),
                    next: available(Direction::Next),
                },
            );
        }
    }

    fn source_changed(&mut self) {
        self.update_navigation();
        let Some(source) = &self.current else { return };
        self.prefetch.plan(self.folder.as_ref(), &source.path);
        if self.folder.is_none() {
            self.scan_folder();
        }
    }

    fn scan_folder(&mut self) {
        let Some(source) = &self.current else { return };
        let id = source.id;
        let tx = self.proxy.clone();
        if let Err(e) = self.folder_scans.start(id, &source.path, move |id, result| {
            let _ = tx.send_event(Message::Scanned(id, result));
        }) && self.queued_navigation.take().is_some()
        {
            self.open_error(e.to_string());
        }
    }

    fn busy(&self) -> bool {
        self.choosing
            || self.pending.is_some()
            || self.scan.is_some()
            || self.queued_navigation.is_some()
            || self.navigation_target.is_some()
    }

    fn load(&mut self, path: PathBuf, load: Load) {
        let id = self.next_id;
        self.next_id += 1;
        let tx = self.proxy.clone();
        match Source::begin(&mut self.prefetch, path.clone(), id, move |event| {
            tx.send_event(Message::Image(id, event)).is_ok()
        }) {
            Ok(source) => self.pending = Some((source, load)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => self.navigation_target = Some((path, load)),
            Err(e) => self.open_error(e.to_string()),
        }
    }

    fn navigate(&mut self, direction: Direction, repeat: bool) {
        if self.choosing || self.scan.is_some() || self.queued_navigation.is_some() {
            return;
        }

        let Some(current) = &self.current else { return };
        if let Some(folder) = &self.folder
            && !self.folder_scans.pending(current.id)
        {
            if step_navigation(
                folder,
                &current.path,
                direction,
                &mut self.pending,
                &mut self.navigation_target,
                &mut self.retired,
                &mut self.prefetch,
            ) && let Some(view) = &mut self.view
            {
                view.navigation_started(repeat);
            }

            self.update_navigation();
            return;
        }

        if self.pending.is_some() {
            return;
        }

        self.queued_navigation = Some((direction, repeat));
        self.scan_folder();
    }

    fn command(&mut self, events: &ActiveEventLoop, command: Command) {
        let Some(view) = &mut self.view else { return };
        match command {
            Command::Exit if self.backend.cancel_drag() => {}
            Command::Exit => events.exit(),
            Command::Drag => {
                let window = view.parent_window().id();
                if let Err(e) = self.start_drag(window) {
                    self.show_error(fl!(LOADER, "error-drag", reason = e.to_string()));
                }
            }
            Command::Navigate { direction, repeat } => self.navigate(direction, repeat),
            Command::Replay => {
                if let Some(source) = &self.current
                    && let Err(error) = source.decoder.request_replay()
                {
                    view.stop_playback();
                    self.show_error(fl!(LOADER, "error-playback", reason = error.to_string()));
                }
            }
            Command::Open => self.open_dialog(),
            Command::Settings(page) => {
                if let Some(settings) = &mut self.settings {
                    settings.focus(page);
                } else if let Some(view) = &self.view {
                    let defaults = self.defaults.get_or_insert_with(|| r9view::config::get().clone());
                    match window::settings::Settings::new(events, self.backend.as_ref(), view, defaults, page) {
                        Ok(settings) => self.settings = Some(settings),
                        Err(error) => self.show_error(error.to_string()),
                    }
                }
            }
            Command::Copy(pixels, orientation) => self.copy(pixels, orientation),
            Command::SaveAs => self.save_as(),
            Command::ShowInFolder => {
                let Some(current) = &self.current else { return };
                if let Some(desktop) = &self.desktop {
                    desktop.show_in_folder(view.parent_window(), &current.path);
                } else {
                    self.show_error(fl!(LOADER, "error-reveal-init"));
                }
            }
            Command::Redraw => {
                if let Err(e) = view.redraw(self.current.as_ref().map(|s| (s.path.as_path(), &s.decoder))) {
                    self.error = Some(e);
                    events.exit();
                }
            }
        }
    }

    fn start_drag(&mut self, window: WindowId) -> Result<()> {
        let Some(current) = &self.current else { return Ok(()) };
        if self.busy() {
            return Ok(());
        }

        self.backend.start_drag(window, &current.path)
    }

    fn dropped(&mut self, path: PathBuf) {
        if self.busy() {
            return;
        }

        if let Some(view) = &mut self.view {
            view.dismiss();
        }
        self.scan_path(move || Message::Dropped(Folder::resolve(path).map_err(|e| e.to_string())));
    }

    fn scan_path(&mut self, scan: impl FnOnce() -> Message + Send + 'static) {
        let tx = self.proxy.clone();
        match std::thread::Builder::new().name("folder-scan".into()).spawn(move || {
            let _ = tx.send_event(scan());
        }) {
            Ok(worker) => self.scan = Some(worker),
            Err(e) => self.open_error(e.to_string()),
        }
    }

    fn finish_scan(&mut self) {
        if let Some(worker) = self.scan.take() {
            let _ = worker.join();
        }
    }

    fn open_error(&mut self, message: String) {
        self.update_navigation();
        self.show_error(fl!(LOADER, "error-open", reason = message));
    }

    fn show_error(&mut self, message: String) {
        eprintln!("{message}");
        if let Some(view) = &mut self.view {
            view.show_toast(message);
        }
    }

    fn copy(&mut self, pixels: std::sync::Arc<image::RgbaImage>, orientation: r9view::render::Orientation) {
        if let Err(e) = self.backend.copy(pixels, orientation) {
            self.show_error(fl!(LOADER, "error-copy", reason = e.to_string()));
        }
    }

    fn save_as(&mut self) {
        if self.busy() {
            return;
        }

        let (Some(source), Some(view)) = (&self.current, &self.view) else {
            return;
        };
        let Some(desktop) = &self.desktop else {
            self.show_error(fl!(LOADER, "error-chooser-init"));
            return;
        };
        if let Some(mut image) = view.export(&source.decoder) {
            // Capture the last saved background, even during an unsaved preview.
            if let Some(saved) = self
                .settings
                .as_ref()
                .map(window::settings::Settings::config)
                .or(self.defaults.as_ref())
            {
                image.background = saved.view.background_color;
            }

            self.choosing = true;
            desktop.save_as(view.parent_window(), source.path.clone(), image);
        }
    }

    fn open_dialog(&mut self) {
        if self.busy() {
            return;
        }
        let Some(view) = &self.view else { return };
        let Some(desktop) = &self.desktop else {
            self.show_error(fl!(LOADER, "error-chooser-init"));
            return;
        };
        self.choosing = true;
        desktop.open(
            view.parent_window(),
            self.current.as_ref().map(|s| s.path.as_path()),
            view.open_directory(),
        );
    }
}

impl ApplicationHandler<Message> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.current.is_none() && self.view.is_none() {
            let result = View::window(events, self.backend.as_ref()).and_then(View::empty);
            self.install_view(events, result);
            if matches!(self.pending, Some((_, Load::StartupPipe)))
                && let Some(view) = &mut self.view
            {
                view.set_navigation(None, Some(fl!(LOADER, "status-loading")), Default::default());
            }
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // run_app consumes the event loop, so dropping App after it returns
        // would leave native resources alive past the display connection.
        self.settings = None;
        self.desktop = None;
        if let Some(view) = &mut self.view {
            view.dismiss();
        }
        self.backend.shutdown();
        self.initial_window = None;
        if let Some((pending, _)) = self.pending.take() {
            self.retired.retire(pending.decoder);
        }

        if let Some(current) = self.current.take() {
            self.retired.retire(current.decoder);
        }

        let workers = std::mem::take(&mut self.retired)
            .into_workers()
            .chain(std::mem::take(&mut self.prefetch).into_workers())
            .chain(std::mem::take(&mut self.folder_scans).into_workers())
            .chain(self.scan.take());
        finish_reads(workers, Duration::from_millis(500));
        if let Some(view) = self.view.take() {
            view.shutdown();
        }
        eprintln!("shutdown: view released");
    }

    fn user_event(&mut self, events: &ActiveEventLoop, message: Message) {
        if events.exiting() {
            return;
        }

        let (id, event) = match message {
            Message::Desktop(DesktopEvent::Activate(path, token)) => {
                self.activation = Some(token);
                if path.is_some() {
                    self.external_path = path;
                }
                return;
            }
            Message::Desktop(DesktopEvent::Fonts(fonts)) => {
                fonts.install();
                if let Some(settings) = &self.settings {
                    settings.fonts_changed();
                }
                if let Some(view) = &mut self.view {
                    view.fonts_changed();
                }
                return;
            }
            Message::Desktop(DesktopEvent::Appearance(theme)) => {
                self.theme = Some(theme);
                if let Some(view) = &mut self.view {
                    view.set_theme(theme);
                    if let Some(settings) = &self.settings {
                        settings.set_theme(view.renderer_theme());
                    }
                }
                return;
            }
            Message::Desktop(DesktopEvent::RevealFailed(reason)) => {
                self.show_error(fl!(LOADER, "error-reveal", reason = reason));
                return;
            }
            Message::Desktop(DesktopEvent::Saved(result)) => {
                self.choosing = false;
                match result {
                    Ok(Some(path)) => {
                        if let Some(view) = &mut self.view {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            view.show_toast(fl!(LOADER, "save-success", name = name.to_string()));
                        }

                        if let Some(source) = &self.current {
                            self.folder_scans.invalidate(source.id);
                            self.scan_folder();
                        }
                    }
                    Ok(None) => {}
                    Err(reason) => self.show_error(fl!(LOADER, "error-save", reason = reason)),
                }
                return;
            }
            Message::Desktop(DesktopEvent::Selected(result)) => {
                self.choosing = false;
                match result {
                    Ok(Some(path)) => {
                        if let Some(view) = &mut self.view {
                            view.remember_selection(&path);
                        }

                        self.load(path, Load::File);
                    }
                    Ok(None) => {}
                    Err(e) => self.show_error(fl!(LOADER, "error-chooser", reason = e)),
                }
                return;
            }
            Message::Image(id, event) => (id, event),
            Message::Dropped(result) => {
                self.finish_scan();
                match result {
                    Ok((path, folder)) => self.load(path, folder.map_or(Load::File, Load::Folder)),
                    Err(e) => self.open_error(e),
                }
                return;
            }
            Message::DecoderIdle => return,
            Message::Prefetched(id) => {
                self.prefetch.ready(id);
                return;
            }
            Message::Scanned(id, result) => {
                // Refill capacity even when the event belongs to an old source.
                let delivery = self.folder_scans.finish(id, result);
                let Some((result, queued)) = accept_scan(
                    self.current.as_ref().map(|s| s.id),
                    &mut self.queued_navigation,
                    delivery,
                ) else {
                    return;
                };
                match result {
                    Ok(folder) => {
                        self.folder = Some(folder);
                        self.source_changed();
                        if let Some((direction, repeat)) = queued {
                            self.navigate(direction, repeat);
                        }
                    }
                    Err(e) if queued.is_some() => self.open_error(fl!(LOADER, "error-folder", reason = e.to_string())),
                    Err(_) => {}
                }
                return;
            }
        };
        let event = match event {
            Decoded::SvgReady(size) => match self.svg_ready(events, id, size) {
                Ok(()) => return,
                Err(e) => Decoded::Failed(e.to_string()),
            },
            other => other,
        };
        // Commit a replacement only once decoding and GPU setup both succeed.
        if let Some((pending, mut load)) = self.pending.take_if(|(source, _)| source.id == id) {
            let Some(view) = self.view.as_mut() else {
                return;
            };
            let result = match event {
                Decoded::Loaded {
                    first,
                    svg_size,
                    info,
                    playback,
                } => {
                    let direction = match load {
                        Load::StartupPipe | Load::File | Load::Folder(_) => None,
                        Load::Navigate { direction, .. } => Some(direction),
                    };
                    view.replace(first, svg_size, info, playback, direction)
                }
                Decoded::Failed(message) => Err(message.into()),
                Decoded::Next(_) | Decoded::PlaybackFailed(_) | Decoded::SvgReady(_) | Decoded::SvgFrame(_) => return,
            };
            let result = pending.commit(
                &mut self.current,
                &mut self.folder_scans,
                &mut self.queued_navigation,
                result,
            );
            match result {
                Replacement::Committed(retired) => {
                    match load {
                        Load::StartupPipe | Load::File => self.folder = None,
                        Load::Folder(folder) => self.folder = Some(folder),
                        Load::Navigate { .. } => {}
                    }
                    if let Some(previous) = retired {
                        self.prefetch.remember(previous, &mut self.retired);
                    }

                    self.source_changed();
                }
                Replacement::Rejected(pending, e) => {
                    self.retired.retire(pending.decoder);
                    if matches!(load, Load::StartupPipe) {
                        self.error = Some(e);
                        events.exit();
                        return;
                    }

                    if let Some(path) = load.retry(&pending.path, self.folder.as_ref())
                        && !(matches!(load, Load::Navigate { .. })
                            && self.current.as_ref().is_some_and(|s| s.path == path))
                    {
                        eprintln!("Skipping image: {}: {e}", pending.path.display());
                        self.load(path, load);
                        self.update_navigation();
                    } else {
                        self.open_error(e.to_string());
                    }
                }
            }
            return;
        }
        // A frame queued by the previous animation can arrive after replacement.
        let Some(current) = self.current.as_ref().filter(|s| s.id == id) else {
            return;
        };

        match event {
            Decoded::SvgReady(_) => unreachable!(),
            Decoded::SvgFrame(result) => {
                if let Some(view) = &mut self.view
                    && let Err(e) = view.svg_frame(result)
                {
                    self.open_error(e.to_string());
                }
            }
            Decoded::Loaded {
                first,
                info,
                playback,
                svg_size,
            } => {
                let result = self
                    .initial_window
                    .take()
                    .map_or_else(|| View::window(events, self.backend.as_ref()), Ok)
                    .and_then(|window| View::new(window, svg_size, first, Some(info), playback));
                self.install_view(events, result);
                if self.view.is_some() {
                    self.source_changed();
                }
            }
            Decoded::Next(frame) => {
                if let Some(view) = &mut self.view {
                    view.supply(frame);
                }
            }
            Decoded::PlaybackFailed(message) => {
                self.show_error(fl!(LOADER, "error-playback", reason = message));
                if let Some(view) = &mut self.view {
                    // End playback without replacing the last uploaded frame.
                    view.stop_playback();
                }
            }
            Decoded::Failed(message) => {
                if self.view.is_none()
                    && let Some(folder) = &self.folder
                    && folder.skip_errors()
                {
                    let path = &current.path;
                    if let Some(next) = folder.step(path, Direction::Next, false) {
                        eprintln!("Skipping image: {}: {message}", path.display());
                        let next_id = self.next_id;
                        self.next_id += 1;
                        match Source::start(&mut self.prefetch, next, next_id, &self.proxy) {
                            Ok(source) => {
                                let previous = source.install(
                                    &mut self.current,
                                    &mut self.folder_scans,
                                    &mut self.queued_navigation,
                                );
                                if let Some(previous) = previous {
                                    self.prefetch.remember(previous, &mut self.retired);
                                }

                                return;
                            }
                            Err(e) => self.error = Some(e),
                        }
                    } else {
                        self.error = Some(
                            fl!(
                                LOADER,
                                "error-no-readable-images",
                                path = path.display().to_string(),
                                reason = message
                            )
                            .into(),
                        );
                    }
                } else {
                    self.error = Some(message.into());
                }
                events.exit();
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if events.exiting() {
            return;
        }

        if let Some(settings) = &mut self.settings
            && settings.id() == id
        {
            if let Some(view) = &mut self.view {
                match settings.event(event, view) {
                    Ok(true) => {
                        self.defaults = Some(settings.config().clone());
                        self.settings = None;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        settings.cancel(view);
                        self.defaults = Some(settings.config().clone());
                        self.settings = None;
                        self.show_error(error.to_string());
                    }
                }
            }
            return;
        }

        // An SVG can have a window before the decoder delivers its first frame.
        let viewer_id = self
            .view
            .as_ref()
            .map(View::id)
            .or_else(|| self.initial_window.as_ref().map(|initial| initial.window.id()));
        if viewer_id != Some(id) {
            return;
        }

        if matches!(event, WindowEvent::CloseRequested) {
            events.exit();
            return;
        }

        let Some(view) = &mut self.view else { return };

        if let WindowEvent::DroppedFile(path) = event {
            self.dropped(path);
            return;
        }

        if let WindowEvent::ThemeChanged(theme) = event {
            view.set_theme(self.theme.unwrap_or(theme));
            if let Some(settings) = &self.settings {
                settings.set_theme(view.renderer_theme());
            }
            return;
        }

        if let Some(command) = view.input(event, self.backend.as_mut()) {
            self.command(events, command);
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if events.exiting() {
            return;
        }

        match self.backend.poll() {
            Some(Event::Copied(Ok(()))) => {
                if let Some(view) = &mut self.view {
                    view.show_toast(fl!(LOADER, "copy-success"));
                }
            }
            Some(Event::Copied(Err(e))) => self.show_error(fl!(LOADER, "error-copy", reason = e.to_string())),
            Some(Event::Dropped(path)) => self.dropped(path),
            Some(Event::Disconnected) => {
                if let Some(view) = &mut self.view {
                    view.dismiss();
                }
                self.backend.shutdown();
            }
            None => {}
        }

        if let Some(command) = self.view.as_mut().and_then(View::poll_popup) {
            self.command(events, command);
        }

        if let Some(view) = &self.view {
            if let Some(token) = self.activation.take() {
                self.backend.activate(&view.parent_window(), token);
            }

            if !self.busy()
                && let Some(path) = self.external_path.take()
            {
                self.dropped(path);
            }
        }

        let retiring = self.retired.reap();
        if let Some((path, load)) = self
            .prefetch
            .retry_target(&mut self.navigation_target, self.retired.can_navigate())
        {
            self.load(path, load);
        }

        let retiring = self.prefetch.trim_idle() | retiring;
        if !retiring && !self.busy() {
            let id = self.next_id;
            let tx = self.proxy.clone();
            if self.prefetch.start(id, move || {
                let _ = tx.send_event(Message::Prefetched(id));
            }) {
                self.next_id += 1;
            }
        }

        if let Some(view) = &mut self.view {
            view.update_cursor(self.backend.drag_cursor());
        }
        let popup = self.view.as_ref().is_some_and(View::has_popup);
        let mut flow = self.view.as_ref().map_or(ControlFlow::Wait, View::control_flow);
        let interval = if self.navigation_target.is_some() && retiring {
            Some(Duration::from_millis(5))
        } else if popup {
            Some(Duration::from_millis(16))
        } else {
            self.backend
                .poll_interval()
                .or_else(|| retiring.then_some(Duration::from_millis(50)))
        };
        let repaint = self
            .settings
            .as_mut()
            .and_then(window::settings::Settings::next_repaint);
        let poll = interval.map(|delay| Instant::now() + delay);
        if let Some(poll) = poll.into_iter().chain(repaint).min()
            && !matches!(flow, ControlFlow::WaitUntil(t) if t < poll)
        {
            flow = ControlFlow::WaitUntil(poll);
        }
        events.set_control_flow(flow);
    }
}

pub(crate) fn run(cli: Cli) -> Result<()> {
    let (events, backend) = platform::connect::<Message>(cli.platform)?;
    let proxy = events.create_proxy();
    let tx = proxy.clone();
    let mut desktop = Desktop::new(move |event| tx.send_event(Message::Desktop(event)).is_ok())
        .map_err(|e| eprintln!("Desktop: {e}"))
        .ok();
    if !cli.new_window
        && r9view::config::get().window.single_instance
        && let Some(desktop) = &mut desktop
        && desktop.forward_or_register(cli.path.as_deref())
    {
        return Ok(());
    }

    if let Some(desktop) = &desktop {
        desktop.watch_settings();
    }
    let wake = proxy.clone();
    let mut prefetch = Prefetch::new(move || {
        let _ = wake.send_event(Message::DecoderIdle);
    });
    let initial = cli.path.map(Folder::resolve).transpose()?;
    let (current, folder, pending) = match initial {
        // Give the user a window to close while waiting for a pipe writer.
        Some((path, None)) if path.metadata().is_ok_and(|m| m.file_type().is_fifo()) => (
            None,
            None,
            Some((Source::start(&mut prefetch, path, 0, &proxy)?, Load::StartupPipe)),
        ),
        Some((path, folder)) => (Some(Source::start(&mut prefetch, path, 0, &proxy)?), folder, None),
        None => (None, None, None),
    };
    let mut app = App {
        theme: None,
        desktop,
        initial_window: None,
        proxy,
        current,
        next_id: 1,
        prefetch,
        folder_scans: FolderScans::default(),
        queued_navigation: None,
        navigation_target: None,
        retired: RetiredDecoders::default(),
        pending,
        folder,
        scan: None,
        choosing: false,
        external_path: None,
        activation: None,
        settings: None,
        defaults: None,
        view: None,
        backend,
        error: None,
    };
    events.run_app(&mut app)?;
    eprintln!("shutdown: event loop finished");
    app.error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use r9view::render::Gpu;
    use r9view::render::Renderer;
    use r9view::view::ViewMode;

    use super::*;

    #[test]
    fn exit_does_not_wait_indefinitely_for_stalled_reads() -> Result<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (done, finished) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            if rx.recv_timeout(Duration::from_secs(5)).is_ok() {
                let _ = done.send(());
            }
        });

        finish_reads(std::iter::once(worker), Duration::from_millis(10));
        tx.send(())?;
        finished.recv_timeout(Duration::from_secs(5))?;
        Ok(())
    }

    #[test]
    fn dropped_folder_uses_its_own_list_until_success() -> Result<()> {
        let current = Folder::scan(std::path::Path::new("tests/fixtures/bounce.gif"))?;
        let dir = std::env::temp_dir().join(format!("r9view-drop-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        assert!(Folder::resolve(dir.clone()).is_err());
        std::fs::write(dir.join("2.jpg"), b"bad image")?;
        std::fs::copy("tests/fixtures/checker.png", dir.join("10.PNG"))?;
        let (first, folder) = Folder::resolve(dir.clone())?;
        let mut load = Load::Folder(folder.unwrap());
        assert_eq!(first, dir.join("2.jpg"));
        let next = load.retry(&first, Some(&current)).unwrap();
        assert_eq!(next, dir.join("10.PNG"));
        assert_eq!(load.retry(&next, Some(&current)), None);
        assert_eq!(
            current.adjacent(std::path::Path::new("tests/fixtures/bounce.gif"), Direction::Next),
            Some("tests/fixtures/checker.png".into())
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn rapid_navigation_tracks_the_candidate_and_preserves_boundaries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let [first, second, third, last] = ["1.png", "2.png", "3.png", "4.png"].map(|n| dir.path().join(n));
        for path in [&first, &second, &third, &last] {
            std::fs::copy("tests/fixtures/checker.png", path)?;
        }

        let order = r9view::config::Navigation {
            wrap: false,
            ..Default::default()
        };
        let folder = Folder::read_with(dir.path(), &order)?;
        let mut retired = RetiredDecoders::default();
        let mut prefetch = Prefetch::default();
        let mut target = None;
        let (path, load) = Load::navigate(&folder, &first, Direction::Next).unwrap();
        let decoder = Decoder::spawn(path.clone(), |_| true)?;
        let mut pending = Some((Source { id: 5, path, decoder }, load));
        for (direction, expected) in [
            (Direction::Next, Some(&third)),
            (Direction::Next, Some(&last)),
            (Direction::Next, Some(&last)),
            (Direction::Previous, Some(&third)),
            (Direction::Previous, Some(&second)),
            (Direction::Previous, None),
            (Direction::Previous, None),
        ] {
            step_navigation(
                &folder,
                &first,
                direction,
                &mut pending,
                &mut target,
                &mut retired,
                &mut prefetch,
            );
            assert!(pending.is_none());
            assert_eq!(target.as_ref().map(|(p, _)| p), expected);
        }

        let (path, load) = Load::navigate(&folder, &third, Direction::Next).unwrap();
        let decoder = Decoder::spawn(path.clone(), |_| true)?;
        pending = Some((Source { id: 6, path, decoder }, load));
        step_navigation(
            &folder,
            &third,
            Direction::Next,
            &mut pending,
            &mut target,
            &mut retired,
            &mut prefetch,
        );
        assert_eq!(pending.as_ref().unwrap().0.id, 6);
        assert!(target.is_none());
        Ok(())
    }

    #[test]
    fn navigation_wraps_after_errors_from_an_unlisted_image() -> Result<()> {
        use r9view::config::Navigation;

        let dir = tempfile::tempdir()?;
        let [first, origin, last] = ["1.png", "2.dat", "3.png"].map(|name| dir.path().join(name));
        std::fs::copy("tests/fixtures/checker.png", &origin)?;
        r9view::load_media(&origin)?;
        for (direction, broken, readable) in [(Direction::Next, &last, &first), (Direction::Previous, &first, &last)] {
            std::fs::write(broken, b"broken")?;
            std::fs::copy(&origin, readable)?;
            let order = Navigation {
                wrap: true,
                skip_errors: true,
                ..Default::default()
            };
            let folder = Folder::read_with(dir.path(), &order)?;
            assert!(!folder.contains(&origin));
            let (path, mut load) = Load::navigate(&folder, &origin, direction).unwrap();
            assert_eq!(&path, broken);
            assert!(r9view::load_media(&path).is_err());
            let next = load.retry(&path, Some(&folder)).unwrap();
            assert_eq!(&next, readable);
            r9view::load_media(&next)?;
            assert_eq!(load.retry(&next, Some(&folder)), None);
        }
        Ok(())
    }

    #[test]
    fn navigation_stops_at_the_retry_limit_or_folder_boundary() -> Result<()> {
        use r9view::config::Navigation;

        let dir = tempfile::tempdir()?;
        for name in ["1.png", "3.png", "4.png"] {
            std::fs::write(dir.path().join(name), b"broken")?;
        }

        for (origin, wrap, skip_errors, expected) in [
            ("2.dat", true, true, &["3.png", "4.png", "1.png"][..]),
            ("1.png", true, true, &["3.png", "4.png"]),
            ("2.dat", false, true, &["3.png", "4.png"]),
            ("2.dat", true, false, &["3.png"]),
        ] {
            let order = Navigation {
                wrap,
                skip_errors,
                ..Default::default()
            };
            let folder = Folder::read_with(dir.path(), &order)?;
            let (first, mut load) = Load::navigate(&folder, &dir.path().join(origin), Direction::Next).unwrap();
            let mut candidate = Some(first);
            for name in expected {
                let path = candidate.unwrap();
                assert_eq!(path, dir.path().join(name));
                candidate = load.retry(&path, Some(&folder));
            }
            assert_eq!(candidate, None);
        }
        Ok(())
    }

    #[test]
    fn direct_file_does_not_skip_failed_files() -> Result<()> {
        let path = std::path::Path::new("tests/fixtures/bounce.gif");
        let folder = Folder::scan(path)?;
        assert_eq!(Load::File.retry(path, Some(&folder)), None);
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn shutdown_during_render() -> Result<()> {
        use std::sync::mpsc;
        use std::time::Duration;
        // Reproduce the reported render size without requiring a desktop.
        for _ in 0..3 {
            let (tx, rx) = mpsc::channel();
            let mut decoder = Decoder::spawn("tests/fixtures/bounce.gif".into(), move |e| tx.send(e).is_ok())?;
            let Decoded::Loaded { first, .. } = rx.recv_timeout(Duration::from_secs(5))? else {
                return Err("GIF load failed".into());
            };
            let (gpu, _) = pollster::block_on(Gpu::open(&wgpu::Instance::default(), None))?;
            let format = wgpu::TextureFormat::Bgra8UnormSrgb;
            let mut renderer = Renderer::new_image(&gpu, &first, format, true)?;
            let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("shutdown test"),
                size: wgpu::Extent3d {
                    width: 3840,
                    height: 2060,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            renderer.draw(&gpu, &target, ViewMode::Fit);
            decoder.request_next()?;
            decoder.shutdown();
            gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
            drop(renderer);
            drop(target);
            drop(gpu);
        }
        Ok(())
    }
}
