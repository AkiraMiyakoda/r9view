// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! GPU rendering, resampling and view geometry.
pub(crate) mod compare;
mod motion;
mod transform;
pub use transform::Orientation;
pub use transform::Transform;
mod ui;
pub mod view;

use std::time::Duration;
use std::time::Instant;

use wgpu::*;
use winit::window::Theme;

use self::ui::UiRenderer;
use self::view::Direction;
use self::view::Filter;
use self::view::Scale;
use self::view::ScaleFilters;
use self::view::ViewMode;
use crate::Result;
use crate::scroll::Scroll;
use crate::status::Status;
use crate::ui::toast;
pub use crate::ui::toast::Hit as ToastHit;

fn fade_time() -> Duration {
    let nav = &crate::config::get().navigation;
    if nav.transition == crate::config::Transition::None {
        Duration::ZERO
    } else {
        Duration::from_millis(nav.transition_ms as u64)
    }
}

// The clear color, shader and JPEG export all composite in linear light.
pub(crate) fn linear(rgb: [u8; 3]) -> [f64; 3] {
    rgb.map(|channel| {
        let v = f64::from(channel) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn background(rgb: [u8; 3]) -> Color {
    let [r, g, b] = linear(rgb);
    Color { r, g, b, a: 1. }
}

fn opacity(elapsed: Duration) -> f32 {
    let duration = fade_time();
    if duration.is_zero() {
        return 0.;
    }
    1.0 - elapsed.min(duration).as_secs_f32() / duration.as_secs_f32()
}

#[derive(Clone, Copy)]
pub struct Transition {
    pub mode: ViewMode,
    pub size: (u32, u32),
    pub direction: Option<Direction>,
}

struct Fade {
    travel: f32,
    size: (u32, u32),
    start: Option<Instant>,
    opacity: f32,
    uniform: Buffer,
    input: BindGroup,
}

pub struct Gpu {
    pub device: Device,
    pub queue: Queue,
}

impl Gpu {
    pub async fn open(instance: &Instance, surface: Option<&Surface<'_>>) -> Result<(Self, Adapter)> {
        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                compatible_surface: surface,
                ..Default::default()
            })
            .await?;
        let info = adapter.get_info();
        eprintln!(
            "GPU={} backend={:?} type={:?}",
            info.name, info.backend, info.device_type
        );
        let (device, queue) = adapter
            .request_device(&DeviceDescriptor {
                required_limits: Limits::default().using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await?;
        Ok((Self { device, queue }, adapter))
    }
}

const FLOAT: TextureFormat = TextureFormat::Rgba16Float;

struct TwoPass {
    horizontal: RenderPipeline,
    vertical: RenderPipeline,
    horizontal_input: BindGroup,
}

struct RowPass {
    width: u32,
    key: (Filter, u32, u32),
    rows: TextureView,
    group: BindGroup,
}

struct RasterFilters {
    nearest: RenderPipeline,
    nearest_input: BindGroup,
    bilinear: RenderPipeline,
    bilinear_input: BindGroup,
    area: TwoPass,
    catmull_rom: TwoPass,
    mitchell: TwoPass,
    lanczos: TwoPass,
    // The vertical bind group keeps the horizontal result alive.
    cached_row_pass: Option<RowPass>,
}

pub struct Renderer {
    ui: Option<UiRenderer>,
    popup: Option<UiRenderer>,
    scale: f32,
    status: Option<Status>,
    toast: Option<toast::Toast>,
    pub scroll: Scroll,
    pub theme: Theme,
    pub scale_filters: ScaleFilters,
    pub background: [u8; 3],
    pub checkerboard: crate::config::Checkerboard,
    /// The transparent placeholder should show only the window background.
    pub empty: bool,
    source: Texture,
    rows_dirty: bool,
    fade_pipeline: RenderPipeline,
    fade: Option<Fade>,
    filters: Option<RasterFilters>,
    pipeline: RenderPipeline,
    group: BindGroup,
    offset: Buffer,
    motion: motion::Motion,
    orientation: Orientation,
    pub dimensions: (u32, u32),
}

impl Renderer {
    fn upload(gpu: &Gpu, image: &image::RgbaImage) -> Result<Texture> {
        let d = &gpu.device;
        let (width, height) = image.dimensions();
        let limit = d.limits().max_texture_dimension_2d;
        if width.max(height) > limit {
            return Err(format!("image {width}x{height} exceeds texture limit {limit}").into());
        }
        let size = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = d.create_texture(&TextureDescriptor {
            label: Some("Source image"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8UnormSrgb,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[TextureFormat::Rgba8Unorm],
        });
        gpu.queue.write_texture(
            texture.as_image_copy(),
            image,
            TexelCopyBufferLayout {
                bytes_per_row: Some(4 * width),
                ..Default::default()
            },
            size,
        );
        Ok(texture)
    }

    /// SVG uses the original dimensions for layout and the current texture 1:1.
    pub fn set_svg(&mut self, intrinsic: (u32, u32)) {
        self.filters = None;
        self.dimensions = intrinsic;
    }

    pub fn orientation(&self) -> Orientation {
        self.orientation
    }

    pub fn transform(&mut self, op: Transform) {
        let mut next = self.orientation;
        next.apply(op);
        self.set_orientation(next);
    }

    pub fn set_orientation(&mut self, orientation: Orientation) {
        self.motion = Default::default();
        if self.orientation == orientation {
            return;
        }
        let original = self.orientation.size(self.dimensions);
        self.dimensions = orientation.size(original);
        self.orientation = orientation;

        if let Some(filters) = &mut self.filters {
            filters.cached_row_pass = None;
        }
        self.scroll = Scroll::default();
        self.fade = None;
    }

    pub fn svg_size(&self) -> Option<(u32, u32)> {
        self.filters
            .is_none()
            .then(|| self.orientation.size((self.source.width(), self.source.height())))
    }

    pub fn update_svg(&mut self, gpu: &Gpu, image: &image::RgbaImage) -> Result<()> {
        if self.filters.is_some() {
            return Err("expected SVG renderer".into());
        }
        let texture = Self::upload(gpu, image)?;
        self.group = Self::bind(
            &gpu.device,
            &self.pipeline,
            &texture.create_view(&Default::default()),
            &self.offset,
        );
        self.source = texture;
        Ok(())
    }

    pub fn new(gpu: &Gpu, image: &image::RgbaImage, format: TextureFormat) -> Result<Self> {
        Self::new_image(gpu, image, format, false)
    }

    pub fn new_image(gpu: &Gpu, image: &image::RgbaImage, format: TextureFormat, animated: bool) -> Result<Self> {
        let d = &gpu.device;
        let texture = Self::upload(gpu, image)?;
        let offset = d.create_buffer(&BufferDescriptor {
            label: Some("display rect and orientation"),
            size: 112,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = d.create_shader_module(ShaderModuleDescriptor {
            label: Some("Image viewer"),
            source: ShaderSource::Wgsl(
                concat!(include_str!("pixel.wgsl"), "\n", include_str!("resample.wgsl")).into(),
            ),
        });
        let config = crate::config::get();

        let make_pipeline = |shader: &ShaderModule, entry, format: TextureFormat| {
            d.create_render_pipeline(&RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: VertexState {
                    module: shader,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: PipelineCompilationOptions { ..Default::default() },
                },
                fragment: Some(FragmentState {
                    module: shader,
                    entry_point: Some(entry),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend: (entry == "crossfade").then_some(BlendState::ALPHA_BLENDING),
                        write_mask: ColorWrites::ALL,
                    })],
                    compilation_options: PipelineCompilationOptions { ..Default::default() },
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let pipeline = make_pipeline(&shader, "fs", format);
        let nearest = make_pipeline(&shader, "nearest", format);
        let view = texture.create_view(&Default::default());
        let group = Self::bind(d, &pipeline, &view, &offset);
        let (bilinear, bilinear_input) = if !animated && image.pixels().all(|p| p[3] == 255) {
            let pipeline = make_pipeline(&shader, "bilinear", format);
            let sampler = d.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            });
            let group = d.create_bind_group(&BindGroupDescriptor {
                label: Some("Bilinear"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(&view),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: offset.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: BindingResource::Sampler(&sampler),
                    },
                ],
            });
            (pipeline, group)
        } else {
            let pipeline = make_pipeline(&shader, "bilinear_alpha", format);
            let group = Self::bind(d, &pipeline, &view, &offset);
            (pipeline, group)
        };
        // Read original bytes for precise sRGB decoding before negative lobes cancel.
        let raw = texture.create_view(&TextureViewDescriptor {
            format: Some(TextureFormat::Rgba8Unorm),
            ..Default::default()
        });
        let two_pass = |first, second| {
            let horizontal = make_pipeline(&shader, first, FLOAT);
            TwoPass {
                horizontal_input: Self::bind(d, &horizontal, &raw, &offset),
                horizontal,
                vertical: make_pipeline(&shader, second, format),
            }
        };
        Ok(Self {
            theme: config.general.theme.unwrap_or(Theme::Dark),
            scale_filters: ScaleFilters {
                upscale: config.view.upscale_filter,
                downscale: config.view.downscale_filter,
            },
            background: config.view.background_color,
            checkerboard: config.checkerboard.clone(),
            empty: false,
            source: texture,
            rows_dirty: false,
            fade: None,
            ui: None,
            popup: None,
            scale: 1.,
            status: None,
            toast: None,
            scroll: Scroll::default(),
            fade_pipeline: make_pipeline(&shader, "crossfade", format),
            pipeline,
            group,
            filters: Some(RasterFilters {
                nearest_input: Self::bind(d, &nearest, &view, &offset),
                nearest,
                bilinear,
                bilinear_input,
                area: two_pass("area_horizontal", "area_vertical"),
                catmull_rom: two_pass("catmull_rom_horizontal", "catmull_rom_vertical"),
                mitchell: two_pass("mitchell_horizontal", "mitchell_vertical"),
                lanczos: two_pass("horizontal_pass", "vertical_pass"),
                cached_row_pass: None,
            }),
            offset,
            motion: Default::default(),
            orientation: Orientation::default(),
            dimensions: image.dimensions(),
        })
    }

    /// Preserve the active filter and keep the current renderer on failure.
    pub fn replace_image(
        &mut self, gpu: &Gpu, first: &image::RgbaImage, format: TextureFormat, animated: bool,
        transition: Option<Transition>,
    ) -> Result<()> {
        let mut next = Self::new_image(gpu, first, format, animated)?;
        next.theme = self.theme;
        next.background = self.background;
        next.checkerboard = self.checkerboard.clone();
        next.scale_filters = self.scale_filters;
        if let Some(Transition {
            mode,
            size: size @ (width, height),
            direction,
        }) = transition
            && !fade_time().is_zero()
            && width > 0
            && height > 0
        {
            // Flatten the last blend, excluding UI. Rapid changes never
            // retain a chain of old renderers or require a CPU readback.
            let snapshot = gpu.device.create_texture(&TextureDescriptor {
                label: Some("Previous view"),
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            self.draw_frame(gpu, &snapshot, mode, false);
            let uniform = gpu.device.create_buffer(&BufferDescriptor {
                label: Some("Previous opacity and displacement"),
                size: 8,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let input = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("Crossfade"),
                layout: &next.fade_pipeline.get_bind_group_layout(0),
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(&snapshot.create_view(&Default::default())),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: next.offset.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 3,
                        resource: uniform.as_entire_binding(),
                    },
                ],
            });
            let travel = match direction {
                _ if crate::config::get().navigation.transition == crate::config::Transition::Fade => 0.,
                Some(Direction::Next) => width as f32 / 8.,
                Some(Direction::Previous) => -(width as f32) / 8.,
                None => 0.,
            };
            next.fade = Some(Fade {
                travel,
                size,
                start: None,
                opacity: 1.,
                uniform,
                input,
            });
        }
        next.ui = self.ui.take();
        next.popup = self.popup.take();
        *self = next;
        Ok(())
    }

    /// Drop the outgoing snapshot and show the current image at its final position.
    pub fn finish_transition(&mut self) -> bool {
        self.fade.take().is_some()
    }

    /// Start the clock on the first drawable frame, after loading and GPU setup.
    pub fn advance_fade(&mut self, now: Instant) -> bool {
        let Some(fade) = &mut self.fade else {
            return false;
        };
        let start = *fade.start.get_or_insert(now);
        fade.opacity = opacity(now.saturating_duration_since(start));
        if fade.opacity <= 0. {
            self.fade = None;
        }
        self.fade.is_some()
    }

    pub fn update_frame(&mut self, gpu: &Gpu, image: &image::RgbaImage) -> Result<()> {
        if self.orientation.size(image.dimensions()) != self.dimensions {
            return Err("animation canvas size changed".into());
        }
        gpu.queue.write_texture(
            self.source.as_image_copy(),
            image,
            TexelCopyBufferLayout {
                bytes_per_row: Some(4 * image.width()),
                ..Default::default()
            },
            self.source.size(),
        );
        self.rows_dirty = true;
        Ok(())
    }

    fn bind(d: &Device, pipeline: &RenderPipeline, view: &TextureView, offset: &Buffer) -> BindGroup {
        d.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: offset.as_entire_binding(),
                },
            ],
        })
    }

    fn pass(
        clear: Color, encoder: &mut CommandEncoder, view: &TextureView, pipeline: &RenderPipeline, group: &BindGroup,
        clip: Option<(u32, u32, u32, u32)>,
    ) {
        Self::render_pass(encoder, view, pipeline, group, clip, LoadOp::Clear(clear));
    }

    fn render_pass(
        encoder: &mut CommandEncoder, view: &TextureView, pipeline: &RenderPipeline, group: &BindGroup,
        clip: Option<(u32, u32, u32, u32)>, load: LoadOp<Color>,
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                depth_slice: None,
                view,
                resolve_target: None,
                ops: Operations {
                    load,
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if let Some((x, y, w, h)) = clip {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn active_scale(&self, content: (u32, u32), mode: ViewMode) -> Option<Scale> {
        self.filters.as_ref()?;
        Scale::between(self.dimensions, mode.size(content, self.dimensions))
    }

    pub fn set_status(&mut self, surface: (u32, u32), scale: f64, mode: ViewMode, info: &crate::status::Info) {
        let content = crate::status::content(surface, scale);
        let filter = self
            .active_scale(content, mode)
            .map(|scale| self.scale_filters.get(scale));
        self.set_status_fields(surface, scale, info.fields(self.dimensions, content, mode, filter));
    }

    pub fn set_status_text(&mut self, surface: (u32, u32), scale: f64, text: impl AsRef<str>) {
        // Loading lines end with a filename that may itself contain " | ".
        let fields = text.as_ref().splitn(3, " | ").map(str::to_owned).collect();
        self.set_status_fields(surface, scale, fields);
    }

    fn set_status_fields(&mut self, surface: (u32, u32), scale: f64, fields: Vec<String>) {
        let (w, y) = crate::status::content(surface, scale);
        self.scale = scale as f32;
        self.status = (w > 0 && y < surface.1).then_some(Status {
            surface,
            y,
            scale: self.scale,
            fields,
        });
    }

    pub fn set_toast(&mut self, viewport: (u32, u32), scale: f64, text: Option<&str>) {
        self.scale = scale as f32;
        self.toast = text.map(|text| toast::Toast {
            viewport,
            scale: self.scale,
            text: text.into(),
            opacity: 1.,
            layout: None,
        });
    }

    pub fn set_toast_opacity(&mut self, opacity: f32) {
        if let Some(toast) = &mut self.toast {
            toast.opacity = opacity;
        }
    }

    pub fn toast_hit(&self, pos: (f64, f64)) -> Option<ToastHit> {
        self.toast.as_ref()?.hit(pos)
    }

    pub fn prepare_scrollbars(&mut self, content: (u32, u32), scale: f64, mode: ViewMode) {
        self.motion.cancel_if_changed(content, mode);
        self.scale = scale as f32;
        let display = mode.size(content, self.dimensions);
        self.scroll.layout(content, display, scale);
    }

    pub fn draw(&mut self, gpu: &Gpu, target: &Texture, mode: ViewMode) {
        self.draw_frame(gpu, target, mode, true);
    }

    fn draw_frame(&mut self, gpu: &Gpu, target: &Texture, mode: ViewMode, show_ui: bool) {
        let surface = (target.width(), target.height());
        let status = self.status.as_ref().filter(|s| s.surface == surface);
        let content = status.map_or(surface, |s| (surface.0, s.y));
        // During a resize, keep the last complete SVG centered without filtering.
        let (w, h) = self.svg_size().unwrap_or_else(|| mode.size(content, self.dimensions));
        // A snapshot is in surface pixels. Discard it on resize rather than
        // stretching the old picture or reading beyond its edges.
        if self.fade.as_ref().is_some_and(|fade| fade.size != surface) {
            self.fade = None;
        }
        // Smoothstep keeps both ends at rest. Move by whole surface pixels
        // so Actual and Nearest retain their original pixel values.
        let (incoming, outgoing) = self.fade.as_ref().map_or((0, 0), |fade| {
            let a = fade.opacity;
            let remaining = a * a * (3. - 2. * a);
            let offset = (fade.travel * remaining).round() as i32;
            (offset, offset - fade.travel.round() as i32)
        });
        let [mut x, y] = self.scroll.origin(content, (w, h));
        x += incoming;
        let (orientation, motion, rect, projection) =
            self.motion
                .uniforms()
                .unwrap_or((self.orientation, 0, [0.; 4], [0.; 4]));
        let [fx, fy, transpose, _] = orientation.flags();
        let clear = background(self.background);
        let mut params = [0u8; 112];
        let board = &self.checkerboard;
        let rgb = |color| linear(color).map(|c| c as f32);
        let checker = |color| {
            rgb(if board.enabled && !self.empty {
                color
            } else {
                self.background
            })
            .into_iter()
            .chain([0.])
        };
        let words = [x, y, w as i32, h as i32, fx, fy, transpose, motion]
            .into_iter()
            .map(i32::to_ne_bytes)
            .chain(
                rect.into_iter()
                    .chain(projection)
                    .chain(rgb(self.background))
                    .map(f32::to_ne_bytes),
            )
            .chain([(board.size as i32).to_ne_bytes()])
            .chain(checker(board.color1).chain(checker(board.color2)).map(f32::to_ne_bytes));
        for (dst, word) in params.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = word;
        }
        gpu.queue.write_buffer(&self.offset, 0, &params);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let view = target.create_view(&Default::default());
        if motion != 0 {
            Self::pass(clear, &mut encoder, &view, &self.pipeline, &self.group, None);
        } else if let (Some(filters), Some(scale)) = (&mut self.filters, Scale::between(self.dimensions, (w, h))) {
            let filter = self.scale_filters.get(scale);
            // Clip the draw only, keeping the full image rect for filter coordinates.
            let left = x.clamp(0, surface.0 as i32) as u32;
            let top = y.clamp(0, surface.1 as i32) as u32;
            let right = (x + w as i32).clamp(0, surface.0 as i32) as u32;
            let bottom = (y + h as i32).clamp(0, surface.1 as i32) as u32;
            let clip = Some((left, top, right - left, bottom - top));
            let two_pass = match filter {
                Filter::Nearest | Filter::Bilinear => None,
                Filter::Area => Some(&filters.area),
                Filter::CatmullRom => Some(&filters.catmull_rom),
                Filter::Mitchell => Some(&filters.mitchell),
                Filter::Lanczos3 => Some(&filters.lanczos),
            };
            if let Some(passes) = two_pass {
                // Only resample columns that can reach the surface, even
                // when the zoomed image exceeds the GPU texture limit.
                let width = w.min(surface.0);
                let key = (filter, w, (-x).max(0) as u32);
                let cached = filters
                    .cached_row_pass
                    .take()
                    .filter(|pass| pass.width == width && pass.key.0 == filter);
                let refresh = self.rows_dirty || cached.as_ref().is_none_or(|pass| pass.key != key);
                let mut pass = cached.unwrap_or_else(|| {
                    let temp = gpu.device.create_texture(&TextureDescriptor {
                        label: Some("horizontal resampling"),
                        size: Extent3d {
                            width,
                            height: self.dimensions.1,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: TextureDimension::D2,
                        format: FLOAT,
                        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    });
                    let rows = temp.create_view(&Default::default());
                    let group = Self::bind(&gpu.device, &passes.vertical, &rows, &self.offset);
                    RowPass {
                        width,
                        key,
                        rows,
                        group,
                    }
                });
                if refresh {
                    Self::pass(
                        clear,
                        &mut encoder,
                        &pass.rows,
                        &passes.horizontal,
                        &passes.horizontal_input,
                        None,
                    );
                    pass.key = key;
                    self.rows_dirty = false;
                }
                Self::pass(clear, &mut encoder, &view, &passes.vertical, &pass.group, clip);
                filters.cached_row_pass = Some(pass);
            } else if filter == Filter::Nearest {
                Self::pass(
                    clear,
                    &mut encoder,
                    &view,
                    &filters.nearest,
                    &filters.nearest_input,
                    clip,
                );
            } else {
                Self::pass(
                    clear,
                    &mut encoder,
                    &view,
                    &filters.bilinear,
                    &filters.bilinear_input,
                    clip,
                );
            }
        } else {
            Self::pass(clear, &mut encoder, &view, &self.pipeline, &self.group, None);
        }

        if let Some(fade) = &self.fade {
            let params = [fade.opacity.to_ne_bytes(), outgoing.to_ne_bytes()].concat();
            gpu.queue.write_buffer(&fade.uniform, 0, &params);
            Self::render_pass(
                &mut encoder,
                &view,
                &self.fade_pipeline,
                &fade.input,
                None,
                LoadOp::Load,
            );
        }

        if show_ui && (status.is_some() || self.toast.is_some() || self.scroll.bars(self.theme).next().is_some()) {
            UiRenderer::get(&mut self.ui, gpu, target.format()).draw(
                gpu,
                target,
                &mut encoder,
                self.scale,
                LoadOp::Load,
                |ctx| {
                    let painter = ctx.layer_painter(egui::LayerId::background());
                    for bar in self.scroll.bars(self.theme) {
                        bar.show(&painter);
                    }

                    if let Some(toast) = &mut self.toast {
                        toast.show(&painter);
                    }

                    if let Some(status) = status {
                        status.show(&painter, self.theme);
                    }
                },
            );
        }
        gpu.queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previous_image_fades_in_a_quarter_second() {
        for (ms, expected) in [(0, 1.), (125, 0.5), (250, 0.), (900, 0.)] {
            assert_eq!(opacity(Duration::from_millis(ms)), expected);
        }
    }
}
