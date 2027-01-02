// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Window state, input, presentation and redraw scheduling.
pub(crate) mod settings;
mod state;
mod toast;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use r9view::Result;
use r9view::animation::Playback;
use r9view::config::keymap;
use r9view::config::keymap::Action as Binding;
use r9view::config::keymap::Input as Trigger;
use r9view::decoder::Decoder;
use r9view::menu::Action;
use r9view::menu::Menu;
use r9view::menu::Navigation;
use r9view::render::Gpu;
use r9view::render::Renderer;
use r9view::render::ToastHit;
use r9view::status;
use r9view::view::Direction;
use r9view::view::Scale;
use r9view::view::ScaleFilters;
use r9view::view::ViewMode;
use winit::event::ElementState;
use winit::event::MouseButton;
use winit::event::MouseScrollDelta;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::event_loop::ControlFlow;
use winit::keyboard::Key;
use winit::keyboard::ModifiersState;
use winit::keyboard::NamedKey;
use winit::keyboard::PhysicalKey;
use winit::monitor::MonitorHandle;
use winit::window::CursorIcon;
use winit::window::Theme;
use winit::window::Window;
use winit::window::WindowId;

use self::toast::Toast;
use crate::platform::Backend;
use crate::platform::drag::Gesture;
use crate::platform::drag::Motion;
use crate::platform::popup::Frame;
use crate::platform::popup::Input;
use crate::platform::popup::NativeMenu;

pub(crate) enum Command {
    Settings(usize),
    Open,
    Copy(Arc<image::RgbaImage>, r9view::render::Orientation),
    ShowInFolder,
    SaveAs,
    Drag,
    Navigate { direction: Direction, repeat: bool },
    Replay,
    Exit,
    Redraw,
}

#[derive(PartialEq)]
struct Conditions {
    size: (u32, u32),
    scale: f64,
    monitor: Option<MonitorHandle>,
}

pub(crate) struct InitialWindow {
    pub(crate) window: Arc<Window>,
    state: state::State,
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    svg_mode: Option<ViewMode>,
}

impl InitialWindow {
    pub(crate) fn svg_target(&mut self, intrinsic: (u32, u32)) -> (u32, u32) {
        let (mode, target) = svg_layout(
            r9view::config::get().view.mode,
            ViewMode::Fit,
            status::content(self.window.inner_size().into(), self.window.scale_factor()),
            intrinsic,
            self.gpu.device.limits().max_texture_dimension_2d,
        );
        self.svg_mode = Some(mode);
        target
    }
}

// Both windows configure the surface on a size change. Invalidate its
// width to request reconfiguration on the next drawable frame.
fn acquire_frame(
    instance: &wgpu::Instance, window: &Arc<Window>, surface: &mut wgpu::Surface<'static>,
    config: &mut wgpu::SurfaceConfiguration,
) -> Result<Option<wgpu::SurfaceTexture>> {
    use wgpu::CurrentSurfaceTexture as Frame;

    let frame = match surface.get_current_texture() {
        Frame::Success(frame) => return Ok(Some(frame)),
        Frame::Occluded => return Ok(None),
        Frame::Timeout => {
            window.request_redraw();
            return Ok(None);
        }
        Frame::Validation => return Err("surface validation failed".into()),
        Frame::Lost => {
            *surface = instance.create_surface(window.clone())?;
            None
        }
        Frame::Outdated => None,
        Frame::Suboptimal(frame) => Some(frame),
    };
    config.width = 0;
    window.request_redraw();
    Ok(frame)
}

#[derive(Default)]
struct NavigationPace {
    last: Option<Instant>,
    rapid: bool,
}

impl NavigationPace {
    // Decide on input, so slow decodes and automatic retries keep the same policy.
    fn record(&mut self, now: Instant, repeat: bool) {
        const INTERVAL: Duration = Duration::from_millis(250);
        self.rapid = repeat || self.last.is_some_and(|last| now.duration_since(last) < INTERVAL);
        self.last = Some(now);
    }
}

#[derive(Default)]
struct LoadingStatus {
    text: Option<String>,
    deadline: Option<Instant>,
}

impl LoadingStatus {
    // Only the first move in an uninterrupted sequence starts the delay.
    // Return true when a previously visible line needs replacing or clearing.
    fn update(&mut self, text: Option<String>, now: Instant) -> bool {
        if self.text == text {
            return false;
        }

        let visible = self.text.is_some() && self.deadline.is_none();
        if text.is_none() {
            self.deadline = None;
        } else if self.text.is_none() {
            self.deadline = Some(now + Duration::from_millis(100));
        }

        self.text = text;
        visible
    }

    fn visible(&mut self, now: Instant) -> Option<&str> {
        if self.deadline.is_some_and(|due| now < due) {
            return None;
        }

        self.deadline = None;
        self.text.as_deref()
    }
}

pub(crate) struct View {
    state: state::State,
    modifiers: ModifiersState,
    wheel_remainder: f64,
    svg_pending: Option<(u32, u32)>,
    svg_failed: Option<(u32, u32)>,
    pixels: Arc<image::RgbaImage>,
    info: Option<status::Info>,
    toast: Option<Toast>,
    loading: LoadingStatus,
    pace: NavigationPace,
    playback: Option<Playback>,
    drag: Gesture,
    cursor_icon: CursorIcon,
    cursor: Option<(f64, f64)>,
    menu: Option<Menu>,
    navigation: Navigation,
    popup: Option<Box<dyn NativeMenu>>,
    mode: ViewMode,
    last_fit: ViewMode,
    // Include viewer shortcuts and menu selections, but exclude unsaved previews.
    session_filters: ScaleFilters,
    window: Arc<Window>,
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    renderer: Renderer,
    last: Option<Conditions>,
    configured: bool,
}

impl View {
    pub(crate) fn window(events: &ActiveEventLoop, backend: &dyn Backend) -> Result<InitialWindow> {
        let state = state::State::load();
        let (size, position) = state.geometry(events);
        let attributes = backend
            .window_attributes(position)?
            .with_theme(r9view::config::get().general.theme)
            .with_inner_size(size)
            .with_maximized(state.maximized)
            .with_title("r9view")
            .with_resizable(true);
        // Check the actual device limit before requesting the first SVG raster.
        let window = Arc::new(events.create_window(attributes)?);
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone())?;
        let (gpu, adapter) = pollster::block_on(Gpu::open(&instance, Some(&surface)))?;
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or("unsupported surface")?;
        config.format = surface
            .get_capabilities(&adapter)
            .formats
            .into_iter()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                )
            })
            .ok_or("no 8-bit sRGB surface")?;
        eprintln!("surface_format={:?}", config.format);
        Ok(InitialWindow {
            window,
            state,
            instance,
            surface,
            config,
            gpu,
            svg_mode: None,
        })
    }

    pub(crate) fn empty(window: InitialWindow) -> Result<Self> {
        let blank = image::RgbaImage::new(1, 1);
        let mut view = Self::new(window, None, Arc::new(blank), None, None)?;
        view.renderer.empty = true;
        Ok(view)
    }

    pub(crate) fn new(
        initial: InitialWindow, svg_size: Option<(u32, u32)>, first: Arc<image::RgbaImage>,
        info: Option<status::Info>, playback: Option<Playback>,
    ) -> Result<Self> {
        let InitialWindow {
            window,
            state,
            instance,
            surface,
            config,
            gpu,
            svg_mode,
        } = initial;
        let mode = svg_size.and(svg_mode).unwrap_or(r9view::config::get().view.mode);
        let mut renderer = Renderer::new_image(&gpu, &first, config.format, playback.is_some())?;
        if let Some(size) = svg_size {
            renderer.set_svg(size);
        }
        window.request_redraw();
        Ok(Self {
            state,
            modifiers: ModifiersState::empty(),
            wheel_remainder: 0.,
            svg_pending: None,
            svg_failed: None,
            pixels: first,
            info,
            toast: None,
            loading: LoadingStatus::default(),
            pace: NavigationPace::default(),
            playback,
            drag: Default::default(),
            cursor_icon: CursorIcon::Default,
            cursor: None,
            menu: None,
            navigation: Navigation::default(),
            popup: None,
            mode,
            last_fit: match mode {
                ViewMode::ShrinkOnly => ViewMode::ShrinkOnly,
                _ => ViewMode::Fit,
            },
            session_filters: renderer.scale_filters,
            window,
            instance,
            surface,
            config,
            gpu,
            renderer,
            last: None,
            configured: false,
        })
    }

    pub(crate) fn shutdown(mut self) {
        self.state.update(&self.conditions(), self.window.is_maximized());
        self.state.save();
        // The Vulkan surface must go away while both the native display
        // (owned by winit) and the window are still available.
        if let Err(e) = self.gpu.device.poll(wgpu::PollType::wait_indefinitely()) {
            eprintln!("shutdown: GPU wait failed: {e}");
        }
        eprintln!("shutdown: GPU work complete");
        drop(self.renderer);
        drop(self.surface);
        eprintln!("shutdown: surface released");
        drop(self.gpu);
        drop(self.window);
    }

    pub(crate) fn export(&self, decoder: &Decoder) -> Option<r9view::save::Image> {
        Some(decoder.export(self.pixels.clone(), self.renderer.orientation(), self.info.as_ref()?))
    }

    pub(crate) fn id(&self) -> WindowId {
        self.window.id()
    }

    pub(crate) fn open_directory(&self) -> Option<&Path> {
        self.state.open_directory.as_deref()
    }

    pub(crate) fn remember_selection(&mut self, file: &Path) {
        self.state.open_directory = file.parent().map(Path::to_owned);
    }

    pub(crate) fn parent_window(&self) -> Arc<Window> {
        self.window.clone()
    }

    pub(crate) fn show_toast(&mut self, message: String) {
        self.toast = Some(Toast::new(message));
        self.last = None;
        self.window.request_redraw();
    }

    fn dismiss_toast(&mut self) {
        if let Some(toast) = &mut self.toast {
            toast.dismiss(Instant::now());
            self.window.request_redraw();
        }
    }

    pub(crate) fn set_navigation(
        &mut self, position: Option<(usize, usize)>, loading: Option<String>, navigation: Navigation,
    ) {
        if r9view::config::get().view.show_status_bar && self.loading.update(loading, Instant::now()) {
            if self.loading.text.is_none() {
                self.last = None;
            }

            self.window.request_redraw();
        }

        self.navigation = navigation;
        if let Some(menu) = &mut self.menu {
            menu.navigation = navigation;
            self.window.request_redraw();
        }

        if let Some(info) = &mut self.info
            && info.position != position
        {
            info.position = position;
            self.last = None;
            self.window.request_redraw();
        }
    }

    pub(crate) fn fonts_changed(&mut self) {
        self.dismiss();
        self.renderer.reset_fonts();
        self.last = None;
        self.window.request_redraw();
    }

    pub(crate) fn renderer_theme(&self) -> Theme {
        self.renderer.theme
    }

    pub(crate) fn set_theme(&mut self, theme: Theme) {
        let theme = r9view::config::get().general.theme.unwrap_or(theme);
        if self.renderer.theme != theme {
            self.renderer.theme = theme;
            self.last = None;
            self.window.request_redraw();
        }
    }

    pub(crate) fn dismiss(&mut self) {
        self.popup = None;
        if self.menu.take().is_some() {
            self.window.request_redraw();
        }
    }

    pub(crate) fn navigation_started(&mut self, repeat: bool) {
        self.pace.record(Instant::now(), repeat);
        if self.pace.rapid && self.renderer.finish_transition() {
            self.window.request_redraw();
        }
    }

    pub(crate) fn replace(
        &mut self, first: Arc<image::RgbaImage>, svg_size: Option<(u32, u32)>, info: status::Info,
        playback: Option<Playback>, direction: Option<Direction>,
    ) -> Result<()> {
        let animate = direction.is_none() || !self.pace.rapid;
        self.renderer.replace_image(
            &self.gpu,
            &first,
            self.config.format,
            playback.is_some(),
            (animate && self.configured && self.info.is_some()).then_some(r9view::render::Transition {
                mode: self.mode,
                size: (self.config.width, self.config.height),
                direction,
            }),
        )?;
        if let Some(size) = svg_size {
            self.mode = self.svg_layout(size).0;
            self.renderer.set_svg(size);
        }
        self.svg_pending = None;
        self.svg_failed = None;
        self.drag.cancel();
        self.pixels = first;
        self.info = Some(info);
        self.dismiss_toast();
        self.playback = playback;
        if direction.is_none() {
            self.pace = NavigationPace::default();
            self.dismiss();
        } else if let Some(menu) = &mut self.menu {
            menu.set_orientation(self.renderer.orientation());
        }

        self.last = None;
        self.window.request_redraw();
        Ok(())
    }

    fn conditions(&self) -> Conditions {
        Conditions {
            size: self.window.inner_size().into(),
            scale: self.window.scale_factor(),
            monitor: self.window.current_monitor(),
        }
    }

    pub(crate) fn redraw(&mut self, source: Option<(&Path, &Decoder)>) -> Result<()> {
        let state = self.conditions();
        let (w, h) = state.size;
        if w == 0 || h == 0 {
            self.last = Some(state);
            return Ok(());
        }
        if self.toast.take_if(|toast| toast.expired(Instant::now())).is_some() {
            self.last = None;
        }

        let content = status::content(state.size, state.scale);
        self.renderer.prepare_scrollbars(content, state.scale, self.mode);
        // The loading line can change without invalidating the image or title.
        let loading = self.loading.visible(Instant::now());
        if let Some(text) = loading {
            self.renderer.set_status_text(state.size, state.scale, text);
        }

        if self.last.as_ref() != Some(&state) {
            self.state.update(&state, self.window.is_maximized());
            self.renderer.set_toast(
                self.renderer.scroll.viewport(),
                state.scale,
                self.toast.as_ref().map(|toast| toast.text.as_str()),
            );
            if let (Some((path, _)), Some(info)) = (source, &self.info) {
                let dims = self.renderer.dimensions;
                if loading.is_none() {
                    self.renderer.set_status(state.size, state.scale, self.mode, info);
                }

                let display = self.mode.size(content, dims);
                self.window.set_title(&format!(
                    "{} — r9view",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
                eprintln!(
                    "scale={} surface={w}x{h} content={content:?} image={}x{} mode={:?} filter={:?} display={:?} origin={:?} monitor={:?}",
                    state.scale,
                    dims.0,
                    dims.1,
                    self.mode,
                    self.renderer
                        .active_scale(content, self.mode)
                        .map(|scale| self.renderer.scale_filters.get(scale)),
                    display,
                    self.renderer.scroll.origin(content, display),
                    state.monitor.as_ref().and_then(|m| m.name())
                );
            } else if loading.is_none() {
                self.renderer
                    .set_status_text(state.size, state.scale, status::open_hint());
            }
            self.last = Some(state);
        }

        // Only one request at a time. The completion redraw checks the latest size.
        if let Some((_, decoder)) = source
            && self.svg_pending.is_none()
            && let Some(ready) = self.renderer.svg_size()
        {
            let desired = self.mode.size(content, self.renderer.dimensions);
            let target = self.renderer.orientation().size(desired);
            if self.svg_failed != Some(target) {
                self.svg_failed = None;
            }

            if desired != ready && self.svg_failed.is_none() {
                match decoder.request_svg(target) {
                    Ok(()) => self.svg_pending = Some(target),
                    Err(error) => {
                        // A closed worker cannot acknowledge this size.
                        // Keep the uploaded texture and allow navigation.
                        self.svg_failed = Some(target);
                        eprintln!("SVG redraw: {error}");
                    }
                }
            }
        }

        if !self.configured || (w, h) != (self.config.width, self.config.height) {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.gpu.device, &self.config);
            self.configured = true;
        }
        let Some(frame) = acquire_frame(&self.instance, &self.window, &mut self.surface, &mut self.config)? else {
            return Ok(());
        };
        if let Some((_, decoder)) = source
            && let Some(playback) = &mut self.playback
            && let Some(image) = playback.advance(Instant::now())
        {
            decoder.request_next()?;
            self.renderer.update_frame(&self.gpu, &image)?;
            self.pixels = image;
        }
        let now = Instant::now();
        let mut animating = self.renderer.advance_fade(now);
        animating |= self.renderer.advance_transform(now);
        if let Some(toast) = &mut self.toast {
            let alpha = toast.opacity(now);
            self.renderer.set_toast_opacity(alpha);
            animating |= alpha < 1.;
        }

        self.renderer.draw(&self.gpu, &frame.texture, self.mode);
        if self.popup.is_none()
            && let Some(menu) = &self.menu
            && let Err(e) = self.renderer.draw_menu(&self.gpu, &frame.texture, self.mode, menu)
        {
            eprintln!("menu: {e}");
            self.menu = None;
        }
        self.window.pre_present_notify();
        frame.present();
        if animating {
            self.window.request_redraw();
        }

        if let Some(playback) = &mut self.playback {
            playback.start(Instant::now());
        }
        Ok(())
    }

    pub(crate) fn svg_target(&self, intrinsic: (u32, u32)) -> (u32, u32) {
        self.svg_layout(intrinsic).1
    }

    fn svg_layout(&self, intrinsic: (u32, u32)) -> (ViewMode, (u32, u32)) {
        svg_layout(
            self.mode,
            self.last_fit,
            status::content(self.window.inner_size().into(), self.window.scale_factor()),
            intrinsic,
            self.gpu.device.limits().max_texture_dimension_2d,
        )
    }

    pub(crate) fn svg_frame(&mut self, result: std::result::Result<Arc<image::RgbaImage>, String>) -> Result<()> {
        let requested = self.svg_pending.take();
        let state = self.conditions();
        let content = status::content(state.size, state.scale);
        let desired = self.mode.size(content, self.renderer.dimensions);
        // Do not flash a stale result after switching back to a cached size.
        if self.renderer.svg_size() == Some(desired)
            || requested != Some(self.renderer.orientation().size(desired)) && (!self.mode.is_fit() || result.is_err())
        {
            self.window.request_redraw();
            return Ok(());
        }

        match result.map_err(Into::into).and_then(|pixels| {
            self.renderer.update_svg(&self.gpu, &pixels)?;
            self.pixels = pixels;
            Ok(())
        }) {
            Ok(()) => self.window.request_redraw(),
            Err(e) => {
                self.svg_failed = requested;
                if !self.mode.is_fit() {
                    self.mode = self.last_fit;
                    self.last = None;
                    self.window.request_redraw();
                }
                return Err(e);
            }
        }

        Ok(())
    }

    pub(crate) fn supply(&mut self, frame: Option<r9view::animation::TimedFrame>) {
        if let Some(playback) = &mut self.playback {
            match frame {
                Some(frame) => playback.supply(frame),
                None => playback.finish(),
            }
        }
    }

    pub(crate) fn stop_playback(&mut self) {
        self.playback = None;
    }

    pub(crate) fn control_flow(&self) -> ControlFlow {
        let state = self.conditions();
        if self.last.as_ref() != Some(&state) {
            self.window.request_redraw();
        }
        let mut flow = ControlFlow::Wait;
        let animation = self.playback.as_ref().and_then(Playback::deadline);
        let toast = self.toast.as_ref().and_then(Toast::fade_out);
        if state.size.0 > 0
            && state.size.1 > 0
            && let Some(due) = animation.into_iter().chain(toast).chain(self.loading.deadline).min()
        {
            if Instant::now() >= due {
                self.window.request_redraw();
            } else {
                flow = ControlFlow::WaitUntil(due);
            }
        }
        flow
    }

    fn zoom(&mut self, mode: ViewMode, cursor: Option<(f64, f64)>) {
        if mode == self.mode {
            return;
        }
        let scale = self.window.scale_factor();
        let content = status::content(self.window.inner_size().into(), scale);
        if content.0 == 0 || content.1 == 0 {
            return;
        }
        let display = mode.size(content, self.renderer.dimensions);
        if self.renderer.svg_size().is_some()
            && !mode.is_fit()
            && !svg_fits(display, self.gpu.device.limits().max_texture_dimension_2d)
        {
            self.show_toast(i18n_embed_fl::fl!(r9view::i18n::LOADER, "error-zoom-limit"));
            return;
        }
        self.drag.cancel();
        self.renderer.prepare_scrollbars(content, scale, self.mode);
        self.renderer.scroll.zoom(display, scale, cursor);
        self.mode = mode;
    }

    fn active_scale(&self) -> Option<Scale> {
        self.info.as_ref()?;
        let content = status::content(self.window.inner_size().into(), self.window.scale_factor());
        self.renderer.active_scale(content, self.mode)
    }

    fn cycle_filter(&mut self) -> Option<Command> {
        let scale = self.active_scale()?;
        let filter = self.renderer.scale_filters.get(scale).toggle();
        self.choose(Action::Filter(scale, filter))
    }

    fn choose(&mut self, action: Action) -> Option<Command> {
        self.choose_at(action, None)
    }

    fn choose_at(&mut self, action: Action, cursor: Option<(f64, f64)>) -> Option<Command> {
        if matches!(action, Action::ResetEdits | Action::SaveAs) && self.renderer.orientation() == Default::default() {
            return None;
        }

        if !action.keeps_menu_open() {
            self.dismiss();
        }
        self.dismiss_toast();
        self.last = None;
        self.window.request_redraw();
        match action {
            Action::Open => return Some(Command::Open),
            Action::GeneralSettings => return Some(Command::Settings(0)),
            Action::KeyBindings => return Some(Command::Settings(3)),
            Action::Copy => {
                return self
                    .info
                    .as_ref()
                    .map(|_| Command::Copy(self.pixels.clone(), self.renderer.orientation()));
            }
            Action::SaveAs => return self.info.as_ref().map(|_| Command::SaveAs),
            Action::ShowInFolder => return self.info.as_ref().map(|_| Command::ShowInFolder),
            Action::Previous => {
                return Some(Command::Navigate {
                    direction: Direction::Previous,
                    repeat: false,
                });
            }
            Action::Next => {
                return Some(Command::Navigate {
                    direction: Direction::Next,
                    repeat: false,
                });
            }

            Action::Transform(_) | Action::ResetEdits => {
                self.info.as_ref()?;
                self.drag.cancel();
                if let Action::Transform(op) = action {
                    let state = self.conditions();
                    let content = status::content(state.size, state.scale);
                    self.renderer.animate_transform(op, content, state.scale, self.mode);
                } else {
                    self.renderer.set_orientation(Default::default());
                }

                if let Some(menu) = &mut self.menu {
                    menu.set_orientation(self.renderer.orientation());
                }
                self.svg_failed = None;
            }
            Action::Mode(mode) => {
                if mode.is_fit() {
                    self.last_fit = mode;
                }

                if self.info.is_none() {
                    self.mode = mode;
                } else {
                    self.zoom(mode, cursor);
                }
            }
            Action::Filter(scale, filter) => {
                self.session_filters.set(scale, filter);
                self.renderer.scale_filters.set(scale, filter);
            }
        }
        None
    }

    fn over_image(&self, pos: (f64, f64)) -> bool {
        self.info.is_some()
            && self.menu.is_none()
            && self.popup.is_none()
            && !(self.toast.is_some() && self.renderer.toast_hit(pos).is_some())
            && self.renderer.scroll.contains(pos, self.renderer.svg_size())
    }

    pub(crate) fn update_cursor(&mut self, file_drag: bool) {
        let icon = if file_drag {
            CursorIcon::Grabbing
        } else {
            let over_image = !self.renderer.scroll.dragging() && self.cursor.is_some_and(|pos| self.over_image(pos));
            self.drag
                .cursor(over_image, self.modifiers.control_key(), self.renderer.scroll.can_pan())
        };
        if icon != self.cursor_icon {
            self.window.set_cursor(icon);
            self.cursor_icon = icon;
        }
    }

    fn execute(&mut self, binding: Binding, steps: i32, wheel: bool, repeat: bool) -> Option<Command> {
        let scale = self.window.scale_factor();
        match binding {
            Binding::Next => {
                return Some(Command::Navigate {
                    direction: Direction::Next,
                    repeat,
                });
            }
            Binding::Previous => {
                return Some(Command::Navigate {
                    direction: Direction::Previous,
                    repeat,
                });
            }
            Binding::ZoomIn | Binding::ZoomOut => {
                let content = status::content(self.window.inner_size().into(), scale);
                let delta = if binding == Binding::ZoomIn { steps } else { -steps };
                let mode = self.mode.zoom_by(content, self.renderer.dimensions, delta);
                if self.info.is_some() && mode != self.mode {
                    return self.choose_at(Action::Mode(mode), if wheel { self.cursor } else { None });
                }
            }
            Binding::Left | Binding::Right | Binding::Up | Binding::Down => {
                let d = 48. * scale * f64::from(steps);
                let (dx, dy) = match binding {
                    Binding::Left => (d, 0.),
                    Binding::Right => (-d, 0.),
                    Binding::Up => (0., d),
                    _ => (0., -d),
                };
                if !self.renderer.scroll.dragging() && self.renderer.scroll.pan(dx, dy) {
                    self.window.request_redraw();
                }
            }
            _ if repeat => {}
            Binding::Open => return self.choose(Action::Open),
            Binding::ShowInFolder => return self.choose(Action::ShowInFolder),
            Binding::SaveAs => return self.choose(Action::SaveAs),
            Binding::Copy => return self.choose(Action::Copy),
            Binding::Filter => return self.cycle_filter(),
            Binding::ResetEdits => return self.choose(Action::ResetEdits),
            Binding::Transform(op) => return self.choose(Action::Transform(op)),
            Binding::Mode(mode) => return self.choose(Action::Mode(mode)),
            Binding::Pause => {
                if let Some(playback) = &mut self.playback {
                    let now = Instant::now();
                    if playback.request_replay(now) {
                        return Some(Command::Replay);
                    }

                    playback.toggle_pause(now);
                }
            }
            Binding::Exit => return self.named_key(NamedKey::Escape, false),
        }
        None
    }

    fn named_key(&mut self, key: NamedKey, repeat: bool) -> Option<Command> {
        match key {
            NamedKey::Escape if !repeat => {
                if self.menu.as_mut().is_some_and(Menu::back) {
                    self.window.request_redraw();
                } else if self.menu.is_some() {
                    self.dismiss()
                } else if self.toast.is_some() {
                    self.dismiss_toast();
                } else {
                    return Some(Command::Exit);
                }
            }
            key @ (NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                if let Some(menu) = &mut self.menu {
                    menu.step(key == NamedKey::ArrowDown);
                    self.window.request_redraw();
                }
            }
            key @ (NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                let next = key == NamedKey::ArrowRight;
                if let Some(menu) = &mut self.menu
                    && !repeat
                    && menu.horizontal(next)
                {
                    self.window.request_redraw();
                }
            }
            NamedKey::Enter if !repeat => {
                if let Some(action) = self.menu.as_ref().and_then(Menu::selected) {
                    return self.choose(action);
                } else if self.menu.as_mut().is_some_and(Menu::enter) {
                    self.window.request_redraw();
                }
            }
            _ => {}
        }
        None
    }

    fn open_menu(&mut self, pos: (f64, f64), backend: &mut dyn Backend) {
        let state = self.conditions();
        match backend.open_popup(&self.window, pos) {
            Ok((popup, scale)) => {
                self.menu = Some(Menu::popup(scale));
                self.popup = Some(popup);
            }
            Err(e) => {
                eprintln!("Native menu: {e}");
                self.menu = Some(Menu::open(pos, status::content(state.size, state.scale), state.scale));
            }
        }
        if let Some(menu) = &mut self.menu {
            menu.set_image_enabled(self.info.is_some());
            menu.set_orientation(self.renderer.orientation());
            menu.navigation = self.navigation;
        }
        self.window.request_redraw();
    }

    pub(crate) fn has_popup(&self) -> bool {
        self.popup.is_some()
    }

    pub(crate) fn poll_popup(&mut self) -> Option<Command> {
        let frame = Frame {
            menu: self.menu.as_ref()?.clone(),
            mode: self.mode,
            scale_filters: self.renderer.scale_filters,
            active: self.active_scale(),
            theme: self.renderer.theme,
        };
        let events = match self.popup.as_mut()?.poll(frame, &mut |f, child, left| {
            self.renderer.menu_pixels(&self.gpu, f, child, left)
        }) {
            Ok(inputs) => inputs,
            Err(e) => {
                eprintln!("Native menu: {e}");
                self.dismiss();
                return None;
            }
        };
        for input in events {
            let menu = self.menu.as_mut()?;
            match input {
                Input::Dismiss => self.dismiss(),
                Input::Point { child, x, y, click } => {
                    let keep_open = menu.panel_point(child, x, y);
                    if click && !keep_open {
                        if let Some(action) = menu.selected() {
                            return self.choose(action);
                        }
                        self.dismiss();
                    }
                }
                Input::Key(key) => {
                    if let Some(command) = self.named_key(key, false) {
                        return Some(command);
                    }
                }
                Input::Shortcut(binding) => return self.execute(binding, 1, false, false),
            }
        }
        None
    }

    pub(crate) fn input(&mut self, event: WindowEvent, backend: &mut dyn Backend) -> Option<Command> {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let pos = (position.x, position.y);
                self.cursor = Some(pos);
                if self.renderer.scroll.motion(pos) {
                    self.window.request_redraw();
                    return None;
                }

                match self.drag.moved(pos, self.window.scale_factor()) {
                    Some(Motion::File) => return Some(Command::Drag),
                    Some(Motion::Pan(dx, dy)) => {
                        if self.renderer.scroll.pan(dx, dy) {
                            self.window.request_redraw();
                        }
                        return None;
                    }
                    None => {}
                }

                if self.popup.is_none()
                    && let Some(menu) = &mut self.menu
                    && menu.point(pos)
                {
                    self.window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                self.drag.cancel();
                if self.popup.is_none()
                    && let Some(menu) = &mut self.menu
                    && menu.point((-1., -1.))
                {
                    self.window.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button,
                ..
            } => {
                self.drag.release(button);
                if button == MouseButton::Left {
                    self.renderer.scroll.release();
                    self.window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } if self.menu.is_none() && !self.renderer.scroll.dragging() => {
                let scale = self.window.scale_factor();
                match wheel_action(delta, self.modifiers, scale, &mut self.wheel_remainder) {
                    Wheel::Bound(binding, steps) => return self.execute(binding, steps, true, false),
                    Wheel::Scroll(dx, dy) => {
                        if self.renderer.scroll.wheel(dx, dy, self.modifiers.shift_key()) {
                            self.window.request_redraw();
                        }
                    }
                    Wheel::Idle => {}
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } => {
                if self.renderer.scroll.dragging() || !matches!(self.drag, Gesture::Idle) {
                    return None;
                }

                if let Some(pos) = self.cursor {
                    if self.popup.is_some() {
                        self.dismiss();
                    } else if button == MouseButton::Right {
                        self.open_menu(pos, backend);
                    } else if let Some(menu) = &mut self.menu {
                        menu.point(pos);
                        if button == MouseButton::Left && menu.keeps_open(pos) {
                            self.window.request_redraw();
                        } else if button == MouseButton::Left
                            && let Some(action) = menu.selected()
                        {
                            return self.choose(action);
                        } else {
                            self.dismiss();
                        }
                    } else if button == MouseButton::Left
                        && self.toast.is_some()
                        && let Some(hit) = self.renderer.toast_hit(pos)
                    {
                        if hit == ToastHit::Close {
                            self.dismiss_toast();
                        }
                    } else if button == MouseButton::Left && self.info.is_some() && self.renderer.scroll.press(pos) {
                        self.window.request_redraw();
                    } else if self.over_image(pos) {
                        self.drag.press(
                            button,
                            pos,
                            self.modifiers.control_key(),
                            self.renderer.scroll.can_pan(),
                        );
                    }
                }
            }
            WindowEvent::Focused(false) => {
                self.drag.cancel();
                self.renderer.scroll.release();
                self.window.request_redraw();
                self.modifiers = ModifiersState::empty();
                self.wheel_remainder = 0.;
                if !self.popup.as_ref().is_some_and(|p| p.takes_focus()) {
                    self.dismiss();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                if self.modifiers != modifiers.state() {
                    self.wheel_remainder = 0.;
                    self.modifiers = modifiers.state();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if self.menu.is_some()
                    && let Key::Named(
                        key @ (NamedKey::ArrowUp
                        | NamedKey::ArrowDown
                        | NamedKey::ArrowLeft
                        | NamedKey::ArrowRight
                        | NamedKey::Enter
                        | NamedKey::Escape),
                    ) = event.logical_key
                {
                    return self.named_key(key, event.repeat);
                }

                if let PhysicalKey::Code(code) = event.physical_key
                    && let Some(binding) = keymap::get().lookup(self.modifiers, Trigger::Key(code))
                {
                    return self.execute(binding, 1, false, event.repeat);
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.dismiss();
                self.window.request_redraw();
            }
            WindowEvent::Moved(_) | WindowEvent::Occluded(false) => self.window.request_redraw(),
            WindowEvent::RedrawRequested => return Some(Command::Redraw),
            _ => {}
        }
        None
    }
}

fn svg_fits((width, height): (u32, u32), limit: u32) -> bool {
    let bytes = r9view::config::get().memory.max_frame_mib * r9view::config::MIB;
    width.max(height) <= limit && u64::from(width) * u64::from(height) <= (bytes / 4) as u64
}

// Keep the requested raster size and the viewer's effective mode in sync.
fn svg_layout(
    mode: ViewMode, last_fit: ViewMode, (w, h): (u32, u32), intrinsic: (u32, u32), limit: u32,
) -> (ViewMode, (u32, u32)) {
    let content = (w.max(1), h.max(1));
    let target = mode.size(content, intrinsic);
    if !mode.is_fit() && !svg_fits(target, limit) {
        (last_fit, last_fit.size(content, intrinsic))
    } else {
        (mode, target)
    }
}

#[derive(Debug, PartialEq)]
enum Wheel {
    Bound(Binding, i32),
    Scroll(f64, f64),
    Idle,
}

fn wheel_action(delta: MouseScrollDelta, modifiers: ModifiersState, scale: f64, remainder: &mut f64) -> Wheel {
    let lines = match delta {
        MouseScrollDelta::LineDelta(x, y) => f64::from(if y == 0. && modifiers.shift_key() { x } else { y }),
        MouseScrollDelta::PixelDelta(p) if modifiers.control_key() => p.y / (48. * scale),
        MouseScrollDelta::PixelDelta(p) => return Wheel::Scroll(p.x, p.y),
    };
    let steps = wheel_steps(remainder, lines);
    let input = match steps {
        1.. => Trigger::WheelUp,
        ..=-1 => Trigger::WheelDown,
        _ => return Wheel::Idle,
    };
    match keymap::get().lookup(modifiers, input) {
        Some(action) => Wheel::Bound(action, steps.saturating_abs()),
        None => Wheel::Idle,
    }
}

// High-resolution wheels and touchpads can send a notch in several events.
fn wheel_steps(remainder: &mut f64, delta: f64) -> i32 {
    if !delta.is_finite() {
        return 0;
    }

    if *remainder * delta < 0. {
        *remainder = 0.;
    }
    let sum = *remainder + delta;
    *remainder = sum.fract();
    sum.trunc() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_moves_skip_transitions_until_a_pause() {
        let mut pace = NavigationPace::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        pace.record(start, false);
        assert!(!pace.rapid);
        pace.record(at(249), false);
        assert!(pace.rapid);
        pace.record(at(450), false);
        assert!(pace.rapid);
        pace.record(at(700), false);
        assert!(!pace.rapid);
        // The OS may wait longer than the interval before the first repeat.
        pace.record(at(1300), true);
        assert!(pace.rapid);
        pace.record(at(1600), false);
        assert!(!pace.rapid);
    }

    #[test]
    fn navigation_delay_survives_repeats_and_clears_on_return() {
        let mut status = LoadingStatus::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!status.update(Some("second".into()), start));
        assert!(!status.update(Some("third".into()), at(80)));
        assert_eq!(status.deadline, Some(at(100)));
        assert_eq!(status.visible(at(99)), None);
        assert_eq!(status.visible(at(100)), Some("third"));
        assert_eq!(status.deadline, None);
        assert!(status.update(Some("fourth".into()), at(110)));
        assert_eq!(status.visible(at(110)), Some("fourth"));
        assert!(status.update(None, at(120)));
        assert_eq!(status.visible(at(120)), None);
        assert!(!status.update(Some("second".into()), at(130)));
        assert_eq!(status.deadline, Some(at(230)));
    }

    #[test]
    fn fast_navigation_cancels_the_timer_without_a_redraw() {
        let mut status = LoadingStatus::default();
        let start = Instant::now();
        assert!(!status.update(Some("second".into()), start));
        assert!(!status.update(None, start + Duration::from_millis(30)));
        assert_eq!(status.deadline, None);
        assert_eq!(status.visible(start + Duration::from_secs(1)), None);
    }

    #[test]
    fn startup_svg_zoom_selects_a_safe_raster_and_matching_mode() {
        use ViewMode::*;

        let layout = |image, limit| svg_layout(Zoom(9.), Fit, (800, 600), image, limit);
        assert_eq!(layout((2000, 2000), 32768), (Fit, (600, 600)));
        assert_eq!(layout((2000, 100), 16384), (Fit, (800, 40)));
        assert_eq!(layout((100, 100), 16384), (Zoom(9.), (900, 900)));
    }

    #[test]
    fn svg_navigation_falls_back_only_when_fixed_scale_exceeds_limits() {
        use ViewMode::*;

        let content = (800, 600);
        let select = |mode: ViewMode, last_fit, image| svg_layout(mode, last_fit, content, image, 16384).0;
        for last_fit in [Fit, ShrinkOnly] {
            // Exceed the texture dimension and the 512 MiB frame budget independently.
            assert_eq!(select(Actual, last_fit, (16385, 100)), last_fit);
            assert_eq!(select(Actual, last_fit, (16384, 8193)), last_fit);
            assert_eq!(select(Actual, last_fit, (16384, 8192)), Actual);
            assert_eq!(select(Zoom(2.), last_fit, (9000, 100)), last_fit);
            assert_eq!(select(Zoom(0.5), last_fit, (20000, 10000)), Zoom(0.5));
        }
    }

    #[test]
    fn wheel_navigation_is_separate_from_pixel_scrolling_and_zoom() {
        use MouseScrollDelta::LineDelta;
        use MouseScrollDelta::PixelDelta;
        let mut remainder = 0.;
        let mut action = |delta, modifiers| wheel_action(delta, modifiers, 2., &mut remainder);
        let plain = ModifiersState::empty();
        let up = LineDelta(0., 1.);
        let pixels = PixelDelta((3., -96.).into());
        assert!(matches!(action(up, plain), Wheel::Bound(Binding::Previous, 1)));
        assert!(matches!(
            action(LineDelta(0., -1.), plain),
            Wheel::Bound(Binding::Next, 1)
        ));
        assert!(matches!(action(LineDelta(1., 0.), plain), Wheel::Idle));
        assert!(matches!(action(pixels, plain), Wheel::Scroll(3., -96.)));
        assert!(matches!(
            action(up, ModifiersState::SHIFT),
            Wheel::Bound(Binding::Left, 1)
        ));
        assert!(matches!(
            action(up, ModifiersState::CONTROL),
            Wheel::Bound(Binding::ZoomIn, 1)
        ));
        assert!(matches!(
            action(pixels, ModifiersState::CONTROL),
            Wheel::Bound(Binding::ZoomOut, 1)
        ));
    }

    #[test]
    fn wheel_accumulates_partial_notches_and_resets_on_reversal() {
        let mut remainder = 0.;
        assert_eq!(wheel_steps(&mut remainder, 0.25), 0);
        assert_eq!(wheel_steps(&mut remainder, 0.75), 1);
        assert_eq!(wheel_steps(&mut remainder, 2.5), 2);
        assert_eq!(wheel_steps(&mut remainder, -1.), -1);
        assert_eq!(remainder, 0.);
    }
}
