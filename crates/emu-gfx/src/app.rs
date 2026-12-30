use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use emu_ui::{draw_perf_overlay, OverlayStats};
use tracing::{error, info};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::frame::{FrameMetrics, FrameRingBuffer};
use crate::renderer::{GpuPresenter, PresentModePref};
use crate::source::GfxError;

#[derive(Debug, Clone)]
pub struct PreviewConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub present_mode: PresentModePref,
    pub show_overlay: bool,
    pub source_label: String,
    pub max_frames: Option<u64>,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            title: "emulator-rust".to_owned(),
            width: 1280,
            height: 720,
            present_mode: PresentModePref::Mailbox,
            show_overlay: true,
            source_label: "synthetic".to_owned(),
            max_frames: None,
        }
    }
}

struct PreviewApp {
    config: PreviewConfig,
    ring: FrameRingBuffer,
    stop_flag: Arc<AtomicBool>,
    window: Option<Arc<Window>>,
    presenter: Option<GpuPresenter>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    metrics: FrameMetrics,
    last_frame_at: Instant,
    rendered_frames: u64,
    show_overlay: bool,
    init_error: Option<GfxError>,
}

impl ApplicationHandler for PreviewApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title(&self.config.title)
            .with_inner_size(LogicalSize::new(self.config.width, self.config.height));

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                self.init_error = Some(GfxError::Window(err.to_string()));
                event_loop.exit();
                return;
            }
        };

        let presenter = match pollster::block_on(GpuPresenter::new(
            Arc::clone(&window),
            self.config.present_mode,
        )) {
            Ok(p) => p,
            Err(err) => {
                self.init_error = Some(err);
                event_loop.exit();
                return;
            }
        };

        info!(
            backend = %presenter.backend_name,
            adapter = %presenter.adapter_name,
            present_mode = %presenter.active_present_mode,
            "preview renderer initialized"
        );

        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        self.window = Some(window);
        self.presenter = Some(presenter);
        self.egui_state = Some(egui_state);
        self.last_frame_at = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let (Some(egui_state), Some(window)) = (self.egui_state.as_mut(), self.window.as_ref()) {
            let _ = egui_state.on_window_event(window.as_ref(), &event);
        }

        match event {
            WindowEvent::CloseRequested => {
                self.stop_flag.store(true, Ordering::Relaxed);
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    match code {
                        KeyCode::Escape => {
                            self.stop_flag.store(true, Ordering::Relaxed);
                            event_loop.exit();
                        }
                        KeyCode::F1 => {
                            self.show_overlay = !self.show_overlay;
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::Resized(new_size) => {
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.resize(new_size.width, new_size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let (Some(window), Some(presenter), Some(egui_state)) = (
                    self.window.as_ref(),
                    self.presenter.as_mut(),
                    self.egui_state.as_mut(),
                ) else {
                    return;
                };

                if let Some(frame) = self.ring.take_latest() {
                    presenter.upload_frame(&frame);
                    self.ring.recycle(frame.bytes);
                }

                let now = Instant::now();
                let dt = now.saturating_duration_since(self.last_frame_at);
                self.last_frame_at = now;
                if self.rendered_frames > 0 {
                    self.metrics.record(dt);
                }

                let (_, dropped) = self.ring.stats();
                let (fw, fh) = presenter.frame_dimensions();
                let stats = OverlayStats {
                    fps: self.metrics.avg_fps(),
                    frame_time_ms: self.metrics.last_ms(),
                    p95_ms: self.metrics.percentile_ms(95.0),
                    p99_ms: self.metrics.percentile_ms(99.0),
                    frame_width: fw,
                    frame_height: fh,
                    backend_name: presenter.backend_name.clone(),
                    adapter_name: presenter.adapter_name.clone(),
                    present_mode: presenter.active_present_mode.clone(),
                    source_name: self.config.source_label.clone(),
                    dropped_frames: dropped,
                };

                let raw_input = egui_state.take_egui_input(window.as_ref());
                let show_overlay = self.show_overlay;
                let full_output = self.egui_ctx.run(raw_input, |ctx| {
                    if show_overlay {
                        draw_perf_overlay(ctx, &stats);
                    }
                });
                egui_state.handle_platform_output(window.as_ref(), full_output.platform_output.clone());

                match presenter.render(window.as_ref(), &self.egui_ctx, full_output) {
                    Ok(()) => {
                        self.rendered_frames = self.rendered_frames.saturating_add(1);
                    }
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        let size = window.inner_size();
                        presenter.resize(size.width, size.height);
                    }
                    Err(wgpu::SurfaceError::OutOfMemory) => {
                        error!("GPU out of memory; shutting down preview");
                        self.stop_flag.store(true, Ordering::Relaxed);
                        event_loop.exit();
                    }
                    Err(wgpu::SurfaceError::Timeout) => {}
                }

                if let Some(limit) = self.config.max_frames {
                    if self.rendered_frames >= limit {
                        info!(
                            frames = self.rendered_frames,
                            avg_fps = format!("{:.1}", self.metrics.avg_fps()),
                            p95_ms = format!("{:.2}", self.metrics.percentile_ms(95.0)),
                            p99_ms = format!("{:.2}", self.metrics.percentile_ms(99.0)),
                            "preview frame limit reached"
                        );
                        self.stop_flag.store(true, Ordering::Relaxed);
                        event_loop.exit();
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}

pub fn run_preview_window(
    config: PreviewConfig,
    ring: FrameRingBuffer,
    stop_flag: Arc<AtomicBool>,
) -> Result<(), GfxError> {
    let event_loop = EventLoop::new().map_err(|e| GfxError::Window(e.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let show_overlay = config.show_overlay;
    let mut app = PreviewApp {
        config,
        ring,
        stop_flag,
        window: None,
        presenter: None,
        egui_ctx: egui::Context::default(),
        egui_state: None,
        metrics: FrameMetrics::new(),
        last_frame_at: Instant::now(),
        rendered_frames: 0,
        show_overlay,
        init_error: None,
    };

    event_loop
        .run_app(&mut app)
        .map_err(|e| GfxError::Window(e.to_string()))?;

    if let Some(err) = app.init_error {
        return Err(err);
    }
    Ok(())
}
