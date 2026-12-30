use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use emu_core::{
    apply_current_thread_affinity, boost_current_thread_priority, process_rss_mb,
};
use emu_ui::{draw_control_sidebar, draw_perf_overlay, OverlayStats};
use tracing::{error, info, warn};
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
    pub show_sidebar: bool,
    pub source_label: String,
    pub max_frames: Option<u64>,
    pub target_fps: Arc<AtomicU32>,
    pub pin_cores: Option<Vec<usize>>,
    pub high_priority: bool,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            title: "emulator-rust".to_owned(),
            width: 1280,
            height: 720,
            present_mode: PresentModePref::Mailbox,
            show_overlay: true,
            show_sidebar: false,
            source_label: "synthetic".to_owned(),
            max_frames: None,
            target_fps: Arc::new(AtomicU32::new(120)),
            pin_cores: None,
            high_priority: false,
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
    show_sidebar: bool,
    game_mode: bool,
    cached_rss_mb: Option<f32>,
    pinned_label: Option<String>,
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
        self.cached_rss_mb = process_rss_mb();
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
                        KeyCode::F2 => {
                            self.game_mode = !self.game_mode;
                        }
                        KeyCode::F4 => {
                            self.show_sidebar = !self.show_sidebar;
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
                if self.rendered_frames % 30 == 0 {
                    self.cached_rss_mb = process_rss_mb();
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
                    rss_mb: self.cached_rss_mb,
                    target_fps: self.config.target_fps.load(Ordering::Relaxed),
                    game_mode: self.game_mode,
                    pinned_cores: self.pinned_label.clone(),
                    show_overlay: self.show_overlay,
                };

                let raw_input = egui_state.take_egui_input(window.as_ref());
                let show_overlay = self.show_overlay;
                let show_sidebar = self.show_sidebar;
                let mut sidebar_actions = None;
                let full_output = self.egui_ctx.run(raw_input, |ctx| {
                    if show_overlay {
                        draw_perf_overlay(ctx, &stats);
                    }
                    if show_sidebar {
                        sidebar_actions = Some(draw_control_sidebar(ctx, &stats));
                    }
                });
                egui_state
                    .handle_platform_output(window.as_ref(), full_output.platform_output.clone());

                if let Some(actions) = sidebar_actions {
                    if actions.toggle_overlay {
                        self.show_overlay = !self.show_overlay;
                    }
                    if actions.toggle_game_mode {
                        self.game_mode = !self.game_mode;
                    }
                    if let Some(new_fps) = actions.new_target_fps {
                        self.config.target_fps.store(new_fps, Ordering::Relaxed);
                    }
                    if actions.request_quit {
                        self.stop_flag.store(true, Ordering::Relaxed);
                        event_loop.exit();
                        return;
                    }
                }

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
                        let rss = process_rss_mb().unwrap_or(0.0);
                        info!(
                            frames = self.rendered_frames,
                            avg_fps = format!("{:.1}", self.metrics.avg_fps()),
                            p95_ms = format!("{:.2}", self.metrics.percentile_ms(95.0)),
                            p99_ms = format!("{:.2}", self.metrics.percentile_ms(99.0)),
                            rss_mb = format!("{rss:.1}"),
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
    let pinned_label = if let Some(cores) = &config.pin_cores {
        match apply_current_thread_affinity(cores) {
            Ok(mask) => {
                info!(cores = ?cores, mask = format!("0x{mask:X}"), "render thread CPU affinity applied");
                Some(
                    cores
                        .iter()
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                )
            }
            Err(err) => {
                warn!(error = %err, "failed to apply render thread CPU affinity");
                None
            }
        }
    } else {
        None
    };

    if config.high_priority {
        if let Err(err) = boost_current_thread_priority() {
            warn!(error = %err, "failed to raise render thread priority");
        }
    }

    let event_loop = EventLoop::new().map_err(|e| GfxError::Window(e.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let show_overlay = config.show_overlay;
    let show_sidebar = config.show_sidebar;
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
        show_sidebar,
        game_mode: true,
        cached_rss_mb: None,
        pinned_label,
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
