// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Draw the same egui widgets directly on the window or into a native popup buffer.

use egui_wgpu::ScreenDescriptor;
use wgpu::*;

use super::Gpu;
use super::Renderer;
use crate::Result;
use crate::menu::Frame;
use crate::menu::Menu;
use crate::ui::fonts;
use crate::view::ViewMode;

pub(super) struct UiRenderer {
    ctx: egui::Context,
    renderer: egui_wgpu::Renderer,
    format: TextureFormat,
}

impl UiRenderer {
    fn new(gpu: &Gpu, format: TextureFormat) -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts::definitions());
        Self {
            ctx,
            renderer: egui_wgpu::Renderer::new(
                &gpu.device,
                format,
                egui_wgpu::RendererOptions {
                    dithering: false,
                    ..Default::default()
                },
            ),
            format,
        }
    }

    pub(super) fn get<'a>(cache: &'a mut Option<Self>, gpu: &Gpu, format: TextureFormat) -> &'a mut Self {
        if cache.as_ref().is_none_or(|ui| ui.format != format) {
            *cache = Some(Self::new(gpu, format));
        }
        cache.as_mut().unwrap()
    }

    pub(super) fn draw(
        &mut self, gpu: &Gpu, target: &Texture, encoder: &mut CommandEncoder, scale: f32, load: LoadOp<Color>,
        mut show: impl FnMut(&egui::Context),
    ) {
        let screen = ScreenDescriptor {
            size_in_pixels: [target.width(), target.height()],
            pixels_per_point: scale,
        };
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(target.width() as f32, target.height() as f32) / screen.pixels_per_point,
            )),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(screen.pixels_per_point);
        let output = self.ctx.run_ui(input, |ui| show(ui.ctx()));
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        for (id, delta) in &output.textures_delta.set {
            self.renderer.update_texture(&gpu.device, &gpu.queue, *id, delta);
        }
        let commands = self
            .renderer
            .update_buffers(&gpu.device, &gpu.queue, encoder, &jobs, &screen);
        if !commands.is_empty() {
            gpu.queue.submit(commands);
        }
        let view = target.create_view(&Default::default());
        let mut pass = encoder
            .begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    depth_slice: None,
                    view: &view,
                    resolve_target: None,
                    ops: Operations {
                        load,
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            })
            .forget_lifetime();
        self.renderer.render(&mut pass, &jobs, &screen);
        drop(pass);
        for id in &output.textures_delta.free {
            self.renderer.free_texture(id);
        }
    }
}

impl Renderer {
    pub fn reset_fonts(&mut self) {
        self.ui = None;
        self.popup = None;
    }

    pub fn draw_menu(&mut self, gpu: &Gpu, target: &Texture, mode: ViewMode, menu: &Menu) -> Result<()> {
        let (width, height) = menu.size();
        let [x, y] = menu.origin();
        if x + width > target.width() || y + height > target.height() {
            return Ok(());
        }
        let surface = (target.width(), target.height());
        let content = self
            .status
            .as_ref()
            .filter(|s| s.surface == surface)
            .map_or(surface, |s| (surface.0, s.y));
        let frame = Frame {
            menu: menu.clone(),
            mode,
            scale_filters: self.scale_filters,
            active: self.active_scale(content, mode),
            theme: self.theme,
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        UiRenderer::get(&mut self.ui, gpu, target.format()).draw(
            gpu,
            target,
            &mut encoder,
            menu.scale(),
            LoadOp::Load,
            |ctx| frame.show(ctx, None),
        );
        gpu.queue.submit([encoder.finish()]);
        Ok(())
    }

    /// Both native backends consume tightly packed, premultiplied RGBA bytes.
    pub fn menu_pixels(&mut self, gpu: &Gpu, frame: &Frame, child: bool, left: bool) -> Result<Vec<u8>> {
        let (width, height) = frame.menu.panel_pixel_size(child);
        let d = &gpu.device;
        let size = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let format = TextureFormat::Rgba8Unorm;
        let target = d.create_texture(&TextureDescriptor {
            label: Some("Menu panel"),
            size,
            format,
            dimension: TextureDimension::D2,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            mip_level_count: 1,
            sample_count: 1,
            view_formats: &[],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        UiRenderer::get(&mut self.popup, gpu, format).draw(
            gpu,
            &target,
            &mut encoder,
            frame.menu.scale(),
            LoadOp::Clear(Color::TRANSPARENT),
            |ctx| frame.show(ctx, Some((child, left))),
        );
        let stride = (width * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = d.create_buffer(&BufferDescriptor {
            label: Some("Menu readback"),
            size: u64::from(stride) * u64::from(height),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &buffer,
                layout: TexelCopyBufferLayout {
                    bytes_per_row: Some(stride),
                    ..Default::default()
                },
            },
            size,
        );
        let submission = gpu.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        d.poll(PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })?;
        rx.recv()??;
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for row in slice.get_mapped_range().chunks_exact(stride as usize) {
            pixels.extend_from_slice(&row[..width as usize * 4]);
        }
        Ok(pixels)
    }
}
