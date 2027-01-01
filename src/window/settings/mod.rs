// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

// The language is selected once at startup. Cache static labels across frames.
macro_rules! tr {
    ($id:literal) => {{
        static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            use r9view::i18n::LOADER;
            i18n_embed_fl::fl!(LOADER, $id)
        });
        TEXT.as_str()
    }};
}

mod keys;
mod pages;
mod style;
#[cfg(test)]
mod ui_tests;

use std::sync::Arc;
use std::time::Instant;

use r9view::Result;
use r9view::config::Config;
use r9view::view::ScaleFilters;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;
use winit::window::WindowId;

use super::View;
use crate::platform::Backend;

#[derive(Default)]
enum Decision {
    #[default]
    Edit,
    Apply,
    Save,
    Cancel,
}

struct Editor {
    original: Config,
    draft: Config,
    keys: keys::Keys,
    page: usize,
    confirm: bool,
    error: Option<String>,
    decision: Decision,
}

impl Editor {
    fn new(defaults: &Config, page: usize) -> Self {
        Self {
            original: defaults.clone(),
            draft: defaults.clone(),
            keys: Default::default(),
            page,
            confirm: false,
            error: None,
            decision: Decision::Edit,
        }
    }

    fn dirty(&self) -> bool {
        self.original != self.draft || self.keys.dirty()
    }

    fn close(&mut self) {
        if self.dirty() {
            self.confirm = true;
        } else {
            self.decision = Decision::Cancel;
        }
    }

    fn can_reset(&self) -> bool {
        let draft = &self.draft;
        match self.page {
            0 => draft.general != Default::default() || draft.window != Default::default(),
            1 => draft.view != Default::default() || draft.checkerboard != Default::default(),
            2 => draft.navigation != Default::default(),
            3 => self.keys.can_reset(),
            _ => draft.prefetch != Default::default() || draft.memory != Default::default(),
        }
    }

    fn reset(&mut self) {
        let defaults = Config::default();
        match self.page {
            0 => {
                self.draft.general = defaults.general;
                self.draft.window = defaults.window;
            }
            1 => {
                self.draft.view = defaults.view;
                self.draft.checkerboard = defaults.checkerboard;
            }
            2 => self.draft.navigation = defaults.navigation,
            3 => self.keys.reset(),
            _ => {
                self.draft.prefetch = defaults.prefetch;
                self.draft.memory = defaults.memory;
            }
        }
    }

    fn save(&mut self) -> Result<()> {
        if self.original != self.draft {
            let path = r9view::config::path().ok_or("No config directory")?;
            if path.exists() && Config::load_or_create(&path)? != self.original {
                return Err(tr!("settings-changed-on-disk").into());
            }

            self.draft.save(&path)?;
            self.original = self.draft.clone();
        }

        self.keys.save()?;
        Ok(())
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        let p = style::palette(ui.visuals().dark_mode);
        let width = (ui.available_width() * 0.19).clamp(90., 140.);
        let button = |text| egui::Button::new(text).min_size(egui::vec2(width, style::BUTTON_HEIGHT));
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }

        if self.confirm {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!("settings-discard-unsaved-changes"));
                if ui.add(button(tr!("settings-keep-editing"))).clicked() {
                    self.confirm = false;
                }

                if ui.add(button(tr!("settings-discard"))).clicked() {
                    self.decision = Decision::Cancel;
                }
            });
        } else {
            ui.horizontal(|ui| {
                let reset = if ui.available_width() < 515. {
                    tr!("settings-reset-short")
                } else {
                    tr!("settings-reset-this-page")
                };
                if ui
                    .add_enabled(self.can_reset(), button(reset))
                    .on_hover_text(tr!("settings-reset-this-page"))
                    .clicked()
                {
                    self.reset();
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save = style::bold(tr!("settings-save"), 14.).color(egui::Color32::WHITE);
                    let button_save = egui::Button::new(save)
                        .min_size(egui::vec2(width, style::BUTTON_HEIGHT))
                        .fill(p.primary)
                        .stroke(egui::Stroke::NONE);
                    let save_response = ui.add(button_save);
                    if save_response.hovered() || save_response.has_focus() {
                        ui.painter().rect_stroke(
                            save_response.rect.expand(2.),
                            8,
                            egui::Stroke::new(1_f32, p.accent),
                            egui::StrokeKind::Outside,
                        );
                    }

                    if save_response.clicked() {
                        self.decision = Decision::Save;
                    }

                    if ui.add_enabled(self.dirty(), button(tr!("settings-apply"))).clicked() {
                        self.decision = Decision::Apply;
                    }

                    if ui.add(button(tr!("settings-cancel"))).clicked() {
                        self.decision = Decision::Cancel;
                    }
                });
            });
        }
    }

    fn show(&mut self, ctx: &egui::Context) {
        let titles = [
            tr!("settings-general"),
            tr!("settings-display"),
            tr!("settings-navigation"),
            tr!("settings-key-bindings"),
            tr!("settings-advanced"),
        ];
        let p = style::palette(ctx.style().visuals.dark_mode);
        let compact = ctx.screen_rect().width() < 550.;
        egui::TopBottomPanel::bottom("buttons")
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(18, 12)),
            )
            .show(ctx, |ui| self.footer(ui));
        egui::SidePanel::left("categories")
            .exact_width(if compact { 58. } else { 174. })
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(p.rail)
                    .inner_margin(egui::Margin::symmetric(10, 14)),
            )
            .show(ctx, |ui| {
                let selected = egui::ScrollArea::vertical()
                    .id_salt("sidebar")
                    .show(ui, |ui| style::sidebar(ui, &titles, self.page))
                    .inner;
                if selected != self.page {
                    self.keys.cancel_capture();
                    self.page = selected;
                }
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.canvas)
                    .inner_margin(egui::Margin::symmetric(if compact { 10 } else { 22 }, 16)),
            )
            .show(ctx, |ui| {
                ui.heading(style::bold(titles[self.page], 23.));
                let hint = match self.page {
                    0 => tr!("settings-font-preview"),
                    1 => tr!("settings-display-preview"),
                    3 => tr!("settings-keys-hint"),
                    _ => tr!("settings-restart"),
                };
                egui::ScrollArea::vertical().id_salt(self.page).show(ui, |ui| {
                    ui.colored_label(p.muted, hint);
                    ui.add_space(7.);
                    ui.push_id(self.page, |ui| {
                        if self.page == 3 {
                            self.keys.ui(ui);
                        } else {
                            pages::show(ui, self.page, &mut self.draft);
                        }
                    });
                });
            });
    }
}

pub(crate) struct Settings {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    ctx: egui::Context,
    input: egui_winit::State,
    painter: egui_wgpu::Renderer,
    repaint_at: Option<Instant>,
    editor: Editor,
    initial: ScaleFilters,
    previous: Config,
}

fn repaint_deadline(now: Instant, output: &egui::FullOutput) -> Option<Instant> {
    let delay = output.viewport_output.get(&egui::ViewportId::ROOT)?.repaint_delay;
    now.checked_add(delay)
}

fn settings_theme(theme: winit::window::Theme) -> egui::Theme {
    match theme {
        winit::window::Theme::Light => egui::Theme::Light,
        winit::window::Theme::Dark => egui::Theme::Dark,
    }
}

impl Settings {
    pub(crate) fn new(
        events: &ActiveEventLoop, backend: &dyn Backend, view: &View, defaults: &Config, page: usize,
    ) -> Result<Self> {
        let scale = r9view::fonts::settings_scale(defaults.general.font_size) as f64;
        let attrs = backend
            .window_attributes(None)?
            .with_title(tr!("settings-r9view-settings"))
            .with_inner_size(LogicalSize::new(720. * scale, 520. * scale))
            .with_min_inner_size(LogicalSize::new(560. * scale, 360. * scale));
        let window = Arc::new(events.create_window(attrs)?);
        let surface = view.instance.create_surface(window.clone())?;
        let mut config = view.config.clone();
        config.width = 0;
        let ctx = egui::Context::default();
        ctx.set_fonts(r9view::fonts::definitions());
        // Use the viewer's resolved desktop preference, including portal updates.
        ctx.set_theme(settings_theme(view.renderer.theme));
        style::configure(&ctx);
        ctx.set_zoom_factor(scale as f32);
        let input = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            Some(view.renderer.theme),
            None,
        );
        let painter = egui_wgpu::Renderer::new(&view.gpu.device, config.format, None, 1, false);
        let editor = Editor::new(defaults, page);

        window.request_redraw();
        Ok(Self {
            window,
            surface,
            config,
            ctx,
            input,
            painter,
            repaint_at: None,
            editor,
            initial: view.renderer.scale_filters,
            previous: defaults.clone(),
        })
    }

    pub(crate) fn config(&self) -> &Config {
        &self.editor.original
    }

    pub(crate) fn id(&self) -> WindowId {
        self.window.id()
    }

    pub(crate) fn next_repaint(&mut self) -> Option<Instant> {
        if self.repaint_at.take_if(|due| *due <= Instant::now()).is_some() {
            self.window.request_redraw();
        }

        self.repaint_at
    }

    pub(crate) fn fonts_changed(&self) {
        self.ctx.set_fonts(r9view::fonts::definitions());
        self.ctx
            .set_zoom_factor(r9view::fonts::settings_scale(self.editor.draft.general.font_size));
        self.window.request_redraw();
    }

    pub(crate) fn set_theme(&self, theme: winit::window::Theme) {
        let theme = settings_theme(theme);
        if self.ctx.theme() != theme {
            self.ctx.set_theme(theme);
            self.window.request_redraw();
        }
    }

    pub(crate) fn focus(&mut self, page: usize) {
        self.editor.keys.cancel_capture();
        self.editor.page = page;
        self.window.set_minimized(false);
        self.window.focus_window();
        self.window.request_redraw();
    }

    fn preview(&mut self, view: &mut View) {
        let c = &self.editor.draft;
        if c.general.font_size != self.previous.general.font_size {
            self.previous.general.font_size = c.general.font_size;
            self.ctx
                .set_zoom_factor(r9view::fonts::settings_scale(c.general.font_size));
            self.window.request_redraw();
        }

        let before = &self.previous.view;
        let filters = &mut view.renderer.scale_filters;
        update_filters(filters, before, &c.view);
        if c.view != *before || c.checkerboard != self.previous.checkerboard {
            view.renderer.background = c.view.background_color;
            view.renderer.checkerboard = c.checkerboard.clone();
            self.previous = c.clone();
            view.last = None;
            view.window.request_redraw();
        }
    }

    pub(crate) fn cancel(&self, view: &mut View) {
        view.renderer.scale_filters = self.initial;
        view.renderer.background = self.editor.original.view.background_color;
        view.renderer.checkerboard = self.editor.original.checkerboard.clone();
        view.last = None;
        view.window.request_redraw();
    }

    pub(crate) fn event(&mut self, event: WindowEvent, view: &mut View) -> Result<bool> {
        if !self.editor.confirm && self.editor.page == 3 && self.editor.keys.capture(&event) {
            self.window.request_redraw();
            return Ok(false);
        }

        match event {
            WindowEvent::CloseRequested => {
                self.editor.close();
                self.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                self.repaint_at = None;
                self.draw(view)?;
                self.preview(view);
            }
            _ if self.input.on_window_event(&self.window, &event).repaint => self.window.request_redraw(),
            _ => {}
        }

        match std::mem::take(&mut self.editor.decision) {
            Decision::Cancel => {
                self.cancel(view);
                Ok(true)
            }
            action @ (Decision::Save | Decision::Apply) => {
                let result = self.editor.save();
                if result.is_ok() {
                    self.initial = view.renderer.scale_filters;
                    view.last = None;
                    view.window.request_redraw();
                }

                self.editor.error = result.err().map(|error| error.to_string());
                self.window.request_redraw();
                Ok(self.editor.error.is_none() && matches!(action, Decision::Save))
            }
            Decision::Edit => Ok(false),
        }
    }

    fn draw(&mut self, view: &View) -> Result<()> {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let gpu = &view.gpu;
        if (self.config.width, self.config.height) != (size.width, size.height) {
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&gpu.device, &self.config);
        }
        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Timeout) => {
                self.config.width = 0;
                self.window.request_redraw();
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let input = self.input.take_egui_input(&self.window);
        let output = self.ctx.run(input, |ctx| self.editor.show(ctx));
        self.repaint_at = repaint_deadline(Instant::now(), &output);
        self.input.handle_platform_output(&self.window, output.platform_output);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [size.width, size.height],
            pixels_per_point: output.pixels_per_point,
        };
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        for (id, delta) in &output.textures_delta.set {
            self.painter.update_texture(&gpu.device, &gpu.queue, *id, delta);
        }
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let commands = self
            .painter
            .update_buffers(&gpu.device, &gpu.queue, &mut encoder, &jobs, &screen);
        let target = frame.texture.create_view(&Default::default());
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.painter.render(&mut pass, &jobs, &screen);
        }
        gpu.queue.submit(commands.into_iter().chain([encoder.finish()]));
        self.window.pre_present_notify();
        frame.present();
        for id in &output.textures_delta.free {
            self.painter.free_texture(id);
        }
        Ok(())
    }
}

fn update_filters(filters: &mut ScaleFilters, before: &r9view::config::View, after: &r9view::config::View) {
    if after.upscale_filter != before.upscale_filter {
        filters.upscale = after.upscale_filter;
    }

    if after.downscale_filter != before.downscale_filter {
        filters.downscale = after.downscale_filter;
    }
}

#[cfg(test)]
mod tests {
    use r9view::view::Filter;

    use super::*;

    #[test]
    fn idle_settings_sleep_until_egui_requests_another_frame() {
        use std::time::Duration;

        let ctx = egui::Context::default();
        let now = Instant::now();
        let frame = |delay| ctx.run(Default::default(), |ctx| ctx.request_repaint_after(delay));
        assert_eq!(repaint_deadline(now, &frame(Duration::ZERO)), Some(now));
        let _ = frame(Duration::MAX);
        let idle = ctx.run(Default::default(), |_| {});
        assert_eq!(repaint_deadline(now, &idle), None);
        let later = repaint_deadline(now, &frame(Duration::from_secs(1))).unwrap();
        assert!(later > now && later <= now + Duration::from_secs(1));
    }

    #[test]
    fn editing_one_direction_preserves_the_other_session_filter() {
        let saved = Config::default().view;
        let mut current = ScaleFilters::both(Filter::Nearest);
        let mut draft = saved.clone();
        draft.background_color = [90; 3];
        update_filters(&mut current, &saved, &draft);
        assert_eq!(current, ScaleFilters::both(Filter::Nearest));
        draft.downscale_filter = Filter::Area;
        update_filters(&mut current, &saved, &draft);
        assert_eq!(current.upscale, Filter::Nearest);
        assert_eq!(current.downscale, Filter::Area);
    }

    #[test]
    fn reset_compares_saved_customizations_to_builtin_defaults() {
        let mut saved = Config::default();
        saved.window.remember_size = !saved.window.remember_size;
        saved.memory.image_cache_mib += 1;
        let mut editor = Editor::new(&saved, 0);
        assert!(!editor.dirty());
        assert!(editor.can_reset());
        editor.reset();
        assert!(!editor.can_reset());
        assert!(editor.dirty());
        editor.page = 4;
        assert!(editor.can_reset());
        editor.draft.memory = Default::default();
        assert!(!editor.can_reset());
    }

    #[test]
    fn render_pages_and_reset_only_display() {
        let ctx = egui::Context::default();
        ctx.set_fonts(r9view::fonts::definitions());
        style::configure(&ctx);
        let mut editor = Editor::new(&Config::default(), 0);
        for page in 0..5 {
            editor.page = page;
            assert!(!editor.can_reset());
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720., 520.))),
                    ..Default::default()
                },
                |ctx| editor.show(ctx),
            );
            assert!(!output.shapes.is_empty());
        }

        assert_eq!(editor.original, editor.draft);
        editor.page = 1;
        editor.draft.navigation.wrap = true;
        assert!(!editor.can_reset());
        editor.draft.checkerboard.enabled = false;
        assert!(editor.can_reset());
        editor.draft.view.background_color = [99; 3];
        editor.reset();
        assert!(!editor.can_reset());
        assert_eq!(editor.draft.view, editor.original.view);
        assert_eq!(editor.draft.checkerboard, editor.original.checkerboard);
        assert!(editor.draft.navigation.wrap);
        editor.close();
        assert!(editor.confirm);
    }
}
