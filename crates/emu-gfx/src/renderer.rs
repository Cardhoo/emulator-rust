use std::num::NonZeroU32;
use std::sync::Arc;

use egui::Context as EguiContext;
use egui_wgpu::{Renderer as EguiRenderer, ScreenDescriptor};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::frame::{Frame, PixelFormat};
use crate::source::GfxError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentModePref {
    #[default]
    Mailbox,
    Immediate,
    Fifo,
}

impl PresentModePref {
    fn select(self, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
        let order: &[wgpu::PresentMode] = match self {
            PresentModePref::Mailbox => &[
                wgpu::PresentMode::Mailbox,
                wgpu::PresentMode::Immediate,
                wgpu::PresentMode::AutoNoVsync,
                wgpu::PresentMode::Fifo,
            ],
            PresentModePref::Immediate => &[
                wgpu::PresentMode::Immediate,
                wgpu::PresentMode::Mailbox,
                wgpu::PresentMode::AutoNoVsync,
                wgpu::PresentMode::Fifo,
            ],
            PresentModePref::Fifo => &[wgpu::PresentMode::Fifo, wgpu::PresentMode::AutoVsync],
        };
        order
            .iter()
            .copied()
            .find(|m| supported.contains(m))
            .unwrap_or(wgpu::PresentMode::Fifo)
    }
}

/// Computes normalized scale factors `(scale_x, scale_y)` to fit a guest frame
/// inside the host surface while preserving aspect ratio (letterbox/pillarbox).
pub fn compute_aspect_scale(win_w: u32, win_h: u32, frame_w: u32, frame_h: u32) -> (f32, f32) {
    if win_w == 0 || win_h == 0 || frame_w == 0 || frame_h == 0 {
        return (1.0, 1.0);
    }
    let win_aspect = win_w as f32 / win_h as f32;
    let frame_aspect = frame_w as f32 / frame_h as f32;
    if win_aspect > frame_aspect {
        (frame_aspect / win_aspect, 1.0)
    } else {
        (1.0, win_aspect / frame_aspect)
    }
}

fn encode_params(scale_x: f32, scale_y: f32, is_bgra: bool) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&scale_x.to_le_bytes());
    out[4..8].copy_from_slice(&scale_y.to_le_bytes());
    out[8..12].copy_from_slice(&(if is_bgra { 1.0f32 } else { 0.0f32 }).to_le_bytes());
    out
}

pub struct GpuPresenter {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_buffer: wgpu::Buffer,
    frame_texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    frame_width: u32,
    frame_height: u32,
    frame_format: PixelFormat,
    egui_renderer: EguiRenderer,
    pub backend_name: String,
    pub adapter_name: String,
    pub active_present_mode: String,
}

impl GpuPresenter {
    pub async fn new(
        window: Arc<Window>,
        present_pref: PresentModePref,
    ) -> Result<Self, GfxError> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::util::backend_bits_from_env().unwrap_or(wgpu::Backends::PRIMARY),
            ..Default::default()
        });

        let surface = instance
            .create_surface(window)
            .map_err(|e| GfxError::Gpu(format!("failed to create surface: {e}")))?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| GfxError::Gpu("no compatible GPU adapter found".to_owned()))?;

        let adapter_info = adapter.get_info();
        let backend_name = format!("{:?}", adapter_info.backend);
        let adapter_name = adapter_info.name.clone();

        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("emu-gfx-device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::default(),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            )
            .await
            .map_err(|e| GfxError::Gpu(format!("failed to request device: {e}")))?;

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| GfxError::Gpu("surface reported no supported formats".to_owned()))?;

        let present_mode = present_pref.select(&caps.present_modes);
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("emu-present-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/present.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("emu-present-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("emu-present-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("emu-present-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("emu-frame-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let initial_params = encode_params(1.0, 1.0, false);
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("emu-present-uniform"),
            contents: &initial_params,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let frame_texture = create_frame_texture(&device, 1, 1);
        let bind_group =
            create_bind_group(&device, &bind_group_layout, &frame_texture, &sampler, &uniform_buffer);

        let egui_renderer = EguiRenderer::new(&device, surface_format, None, 1, false);

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_group_layout,
            sampler,
            uniform_buffer,
            frame_texture,
            bind_group,
            frame_width: 1,
            frame_height: 1,
            frame_format: PixelFormat::Rgba8,
            egui_renderer,
            backend_name,
            adapter_name,
            active_present_mode: format!("{present_mode:?}"),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.update_uniforms();
    }

    pub fn frame_dimensions(&self) -> (u32, u32) {
        (self.frame_width, self.frame_height)
    }

    pub fn upload_frame(&mut self, frame: &Frame) {
        if frame.validate().is_err() {
            return;
        }
        if frame.width != self.frame_width || frame.height != self.frame_height {
            self.frame_texture = create_frame_texture(&self.device, frame.width, frame.height);
            self.bind_group = create_bind_group(
                &self.device,
                &self.bind_group_layout,
                &self.frame_texture,
                &self.sampler,
                &self.uniform_buffer,
            );
            self.frame_width = frame.width;
            self.frame_height = frame.height;
        }
        self.frame_format = frame.format;
        self.update_uniforms();

        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &self.frame_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &frame.bytes,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: NonZeroU32::new(frame.width * 4).map(NonZeroU32::get),
                rows_per_image: NonZeroU32::new(frame.height).map(NonZeroU32::get),
            },
            wgpu::Extent3d {
                width: frame.width,
                height: frame.height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn update_uniforms(&self) {
        let (sx, sy) = compute_aspect_scale(
            self.config.width,
            self.config.height,
            self.frame_width,
            self.frame_height,
        );
        let is_bgra = matches!(self.frame_format, PixelFormat::Bgra8);
        let data = encode_params(sx, sy, is_bgra);
        self.queue.write_buffer(&self.uniform_buffer, 0, &data);
    }

    pub fn render(
        &mut self,
        window: &Window,
        egui_ctx: &EguiContext,
        full_output: egui::FullOutput,
    ) -> Result<(), wgpu::SurfaceError> {
        let output = self.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let screen = ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point: window.scale_factor() as f32,
        };

        let clipped = egui_ctx.tessellate(full_output.shapes, screen.pixels_per_point);
        for (id, delta) in &full_output.textures_delta.set {
            self.egui_renderer
                .update_texture(&self.device, &self.queue, *id, delta);
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("emu-present-encoder"),
            });

        self.egui_renderer
            .update_buffers(&self.device, &self.queue, &mut encoder, &clipped, &screen);

        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("emu-present-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    occlusion_query_set: None,
                    timestamp_writes: None,
                })
                .forget_lifetime();

            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);

            self.egui_renderer.render(&mut pass, &clipped, &screen);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        for id in &full_output.textures_delta.free {
            self.egui_renderer.free_texture(id);
        }

        Ok(())
    }
}

fn create_frame_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("emu-guest-framebuffer"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    texture: &wgpu::Texture,
    sampler: &wgpu::Sampler,
    uniform_buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("emu-present-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform_buffer.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_scale_letterboxes_and_pillarboxes() {
        let (sx, sy) = compute_aspect_scale(1600, 900, 1600, 900);
        assert!((sx - 1.0).abs() < 1e-4 && (sy - 1.0).abs() < 1e-4);

        let (sx, sy) = compute_aspect_scale(1600, 900, 900, 900);
        assert!(sx < 1.0 && (sy - 1.0).abs() < 1e-4);

        let (sx, sy) = compute_aspect_scale(800, 800, 1600, 900);
        assert!((sx - 1.0).abs() < 1e-4 && sy < 1.0);
    }

    #[test]
    fn present_mode_fallback_picks_supported_mode() {
        assert_eq!(
            PresentModePref::Mailbox.select(&[wgpu::PresentMode::Immediate, wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::Immediate
        );
        assert_eq!(
            PresentModePref::Immediate.select(&[wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::Fifo
        );
    }
}
