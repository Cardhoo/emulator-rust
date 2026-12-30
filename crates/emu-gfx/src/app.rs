use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use emu_audio::{AudioControl, AudioRingBuffer};
use emu_core::{
    apply_current_thread_affinity, boost_current_thread_priority, process_rss_mb,
};
use emu_input::{HostInputEvent, InputError, InputSink, KeymapEngine, KeymapProfile, TouchEvent};
use emu_ui::{
    draw_control_sidebar, draw_controls_editor, draw_keymap_hints, draw_perf_overlay,
    draw_touch_indicators, ControlsEditorState, OverlayStats,
};
use emu_virtio::TcpVirtioInputSink;
use tracing::{error, info, warn};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::frame::{FrameMetrics, FrameRingBuffer};
use crate::input_bridge::{guest_content_rect, map_keycode, map_mouse_button, normalize_pointer};
use crate::renderer::{GpuPresenter, PresentModePref};
use crate::source::GfxError;

struct CountingNullSink {
    sent: u64,
}

impl InputSink for CountingNullSink {
    fn send(&mut self, _event: TouchEvent) -> Result<(), InputError> {
        self.sent = self.sent.saturating_add(1);
        Ok(())
    }
}

enum ActiveInputSink {
    Local(CountingNullSink),
    Tcp(TcpVirtioInputSink),
}

impl ActiveInputSink {
    fn sent_count(&self) -> u64 {
        match self {
            Self::Local(s) => s.sent,
            Self::Tcp(s) => s.stats().0,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Local(_) => "local",
            Self::Tcp(_) => "tcp:EIN1",
        }
    }
}

impl InputSink for ActiveInputSink {
    fn send(&mut self, event: TouchEvent) -> Result<(), InputError> {
        match self {
            Self::Local(s) => s.send(event),
            Self::Tcp(s) => s.send(event),
        }
    }
}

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
    pub keymap_engine: Option<KeymapEngine>,
    pub keymap_path: Option<PathBuf>,
    pub open_editor: bool,
    pub input_tcp_addr: Option<String>,
    pub audio_control: Option<AudioControl>,
    pub audio_ring: Option<AudioRingBuffer>,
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
            keymap_engine: None,
            keymap_path: None,
            open_editor: false,
            input_tcp_addr: None,
            audio_control: None,
            audio_ring: None,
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
    fallback_game_mode: bool,
    cached_rss_mb: Option<f32>,
    pinned_label: Option<String>,
    keymap: Option<KeymapEngine>,
    editor_profile: KeymapProfile,
    saved_profile: KeymapProfile,
    editor: ControlsEditorState,
    input_sink: ActiveInputSink,
    audio_control: Option<AudioControl>,
    audio_ring: Option<AudioRingBuffer>,
    last_cursor: (f32, f32),
    init_error: Option<GfxError>,
}

impl PreviewApp {
    fn is_game_mode(&self) -> bool {
        if self.editor.open {
            return false;
        }
        self.keymap
            .as_ref()
            .map(KeymapEngine::is_game_mode)
            .unwrap_or(self.fallback_game_mode)
    }

    fn process_input(&mut self, event: HostInputEvent) {
        if let Some(engine) = self.keymap.as_mut() {
            if let Err(err) = engine.process(&event, &mut self.input_sink) {
                warn!(error = %err, "input dispatch error");
            }
        }
    }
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
            input_sink = %self.input_sink.label(),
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

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            if self.is_game_mode() {
                self.process_input(HostInputEvent::MouseMove {
                    dx: dx as f32,
                    dy: dy as f32,
                });
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let mut egui_wants_pointer = false;
        if let (Some(egui_state), Some(window)) = (self.egui_state.as_mut(), self.window.as_ref()) {
            let _ = egui_state.on_window_event(window.as_ref(), &event);
            egui_wants_pointer = self.egui_ctx.wants_pointer_input();
        }

        match event {
            WindowEvent::CloseRequested => {
                self.stop_flag.store(true, Ordering::Relaxed);
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = event.physical_key {
                    if pressed {
                        match code {
                            KeyCode::Escape => {
                                self.stop_flag.store(true, Ordering::Relaxed);
                                event_loop.exit();
                                return;
                            }
                            KeyCode::F1 => {
                                self.show_overlay = !self.show_overlay;
                                return;
                            }
                            KeyCode::F4 => {
                                self.show_sidebar = !self.show_sidebar;
                                return;
                            }
                            KeyCode::F5 => {
                                if let Some(ctrl) = self.audio_control.as_ref() {
                                    ctrl.toggle_muted();
                                }
                                return;
                            }
                            KeyCode::F6 => {
                                self.editor.open = !self.editor.open;
                                if self.editor.open {
                                    if let Some(engine) = self.keymap.as_mut() {
                                        let _ = engine.release_all(&mut self.input_sink);
                                    }
                                }
                                return;
                            }
                            KeyCode::F7 => {
                                self.editor.show_hints = !self.editor.show_hints;
                                return;
                            }
                            KeyCode::F2 if self.keymap.is_none() => {
                                self.fallback_game_mode = !self.fallback_game_mode;
                                return;
                            }
                            _ => {}
                        }
                    }
                    if !event.repeat {
                        if let Some(name) = map_keycode(code) {
                            self.process_input(HostInputEvent::Key {
                                code: name.to_owned(),
                                pressed,
                            });
                        }
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let (Some(window), Some(presenter)) =
                    (self.window.as_ref(), self.presenter.as_ref())
                {
                    let scale = window.scale_factor() as f32;
                    let lx = position.x as f32 / scale;
                    let ly = position.y as f32 / scale;
                    let size = window.inner_size();
                    let lw = size.width as f32 / scale;
                    let lh = size.height as f32 / scale;
                    let (fw, fh) = presenter.frame_dimensions();
                    if let Some((nx, ny)) = normalize_pointer(lx, ly, lw, lh, fw, fh) {
                        self.last_cursor = (nx, ny);
                        if !self.is_game_mode() && !egui_wants_pointer {
                            self.process_input(HostInputEvent::PointerAbsolute {
                                x: nx,
                                y: ny,
                                pressed: None,
                            });
                        }
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if !egui_wants_pointer {
                    let pressed = state == ElementState::Pressed;
                    if self.is_game_mode() {
                        if let Some(name) = map_mouse_button(button) {
                            self.process_input(HostInputEvent::Key {
                                code: name.to_owned(),
                                pressed,
                            });
                        }
                    } else if button == winit::event::MouseButton::Left {
                        let (nx, ny) = self.last_cursor;
                        self.process_input(HostInputEvent::PointerAbsolute {
                            x: nx,
                            y: ny,
                            pressed: Some(pressed),
                        });
                    }
                }
            }
            WindowEvent::Resized(new_size) => {
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.resize(new_size.width, new_size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let game_mode = self.is_game_mode();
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
                let scale = window.scale_factor() as f32;
                let size = window.inner_size();
                let content_rect = guest_content_rect(
                    size.width as f32 / scale,
                    size.height as f32 / scale,
                    fw,
                    fh,
                );
                let active_touches = self
                    .keymap
                    .as_ref()
                    .map(KeymapEngine::active_touches)
                    .unwrap_or_default();
                let (audio_enabled, audio_muted, audio_volume_pct) = match self.audio_control.as_ref() {
                    Some(ctrl) => (true, ctrl.is_muted(), ctrl.volume_pct()),
                    None => (false, false, 100),
                };
                let audio_underruns = self
                    .audio_ring
                    .as_ref()
                    .map(|r| r.stats().0)
                    .unwrap_or(0);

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
                    game_mode,
                    pinned_cores: self.pinned_label.clone(),
                    show_overlay: self.show_overlay,
                    active_touches,
                    input_events_sent: self.input_sink.sent_count(),
                    input_sink_label: self.input_sink.label().to_owned(),
                    content_rect: Some(content_rect),
                    audio_enabled,
                    audio_muted,
                    audio_volume_pct,
                    audio_underruns,
                };

                let raw_input = egui_state.take_egui_input(window.as_ref());
                let show_overlay = self.show_overlay;
                let show_sidebar = self.show_sidebar;
                let editor_open = self.editor.open;
                let show_hints = self.editor.show_hints;
                let mut sidebar_actions = None;
                let mut editor_actions = None;
                let editor_profile = &mut self.editor_profile;
                let editor_state = &mut self.editor;
                let full_output = self.egui_ctx.run(raw_input, |ctx| {
                    if editor_open {
                        editor_actions = Some(draw_controls_editor(
                            ctx,
                            editor_profile,
                            editor_state,
                            stats.content_rect,
                        ));
                    } else {
                        if show_hints {
                            draw_keymap_hints(ctx, editor_profile, stats.content_rect, None);
                        }
                        if show_sidebar {
                            sidebar_actions = Some(draw_control_sidebar(ctx, &stats));
                        }
                    }
                    draw_touch_indicators(ctx, &stats);
                    if show_overlay {
                        draw_perf_overlay(ctx, &stats);
                    }
                });
                egui_state
                    .handle_platform_output(window.as_ref(), full_output.platform_output.clone());

                if let Some(ea) = editor_actions {
                    if ea.close_requested {
                        self.editor.open = false;
                    }
                    if ea.reset_requested {
                        self.editor_profile = self.saved_profile.clone();
                        self.editor.dirty = false;
                        self.editor.selected = None;
                        self.editor.status_msg = Some("Reset to saved profile.".to_owned());
                        if let Some(engine) = self.keymap.as_mut() {
                            let _ = engine.replace_profile(
                                self.editor_profile.clone(),
                                &mut self.input_sink,
                            );
                        }
                    }
                    if ea.profile_changed {
                        if let Some(engine) = self.keymap.as_mut() {
                            if let Err(err) = engine.replace_profile(
                                self.editor_profile.clone(),
                                &mut self.input_sink,
                            ) {
                                self.editor.status_msg = Some(format!("Validation: {err}"));
                            }
                        }
                    }
                    if ea.save_requested {
                        match self.editor_profile.validate().and_then(|()| {
                            self.editor_profile.to_toml_file(&self.editor.profile_path)
                        }) {
                            Ok(()) => {
                                self.saved_profile = self.editor_profile.clone();
                                self.editor.dirty = false;
                                self.editor.status_msg = Some(format!(
                                    "Saved to {}",
                                    self.editor.profile_path.display()
                                ));
                                if let Some(engine) = self.keymap.as_mut() {
                                    let _ = engine.replace_profile(
                                        self.editor_profile.clone(),
                                        &mut self.input_sink,
                                    );
                                }
                            }
                            Err(err) => {
                                self.editor.status_msg = Some(format!("Save failed: {err}"));
                            }
                        }
                    }
                }

                if let Some(actions) = sidebar_actions {
                    if actions.toggle_overlay {
                        self.show_overlay = !self.show_overlay;
                    }
                    if actions.toggle_editor {
                        self.editor.open = !self.editor.open;
                        if self.editor.open {
                            if let Some(engine) = self.keymap.as_mut() {
                                let _ = engine.release_all(&mut self.input_sink);
                            }
                        }
                    }
                    if actions.toggle_game_mode {
                        let next_mode = !game_mode;
                        if let Some(engine) = self.keymap.as_mut() {
                            let _ = engine.set_game_mode(next_mode, &mut self.input_sink);
                        } else {
                            self.fallback_game_mode = next_mode;
                        }
                    }
                    if let Some(new_fps) = actions.new_target_fps {
                        self.config.target_fps.store(new_fps, Ordering::Relaxed);
                    }
                    if actions.toggle_mute {
                        if let Some(ctrl) = self.audio_control.as_ref() {
                            ctrl.toggle_muted();
                        }
                    }
                    if let Some(vol) = actions.new_volume_pct {
                        if let Some(ctrl) = self.audio_control.as_ref() {
                            ctrl.set_volume_pct(vol);
                        }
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
    mut config: PreviewConfig,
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

    let input_sink = match config.input_tcp_addr.take() {
        Some(addr) => ActiveInputSink::Tcp(TcpVirtioInputSink::spawn(addr, 512, 32_767, 32_767)),
        None => ActiveInputSink::Local(CountingNullSink { sent: 0 }),
    };

    let keymap = config.keymap_engine.take();
    let keymap_path = config
        .keymap_path
        .take()
        .unwrap_or_else(|| PathBuf::from("configs/default-keymap.toml"));
    let editor_profile = keymap
        .as_ref()
        .map(|k| k.profile().clone())
        .unwrap_or_else(|| KeymapProfile {
            name: "default".to_owned(),
            game_mode_toggle_key: "F2".to_owned(),
            taps: Vec::new(),
            dpads: Vec::new(),
            aims: Vec::new(),
            repeated_taps: Vec::new(),
            swipes: Vec::new(),
        });
    let saved_profile = editor_profile.clone();
    let editor = ControlsEditorState::with_path(keymap_path, config.open_editor);
    let audio_control = config.audio_control.take();
    let audio_ring = config.audio_ring.take();
    let show_overlay = config.show_overlay;
    let show_sidebar = config.show_sidebar;

    let event_loop = EventLoop::new().map_err(|e| GfxError::Window(e.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Poll);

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
        fallback_game_mode: true,
        cached_rss_mb: None,
        pinned_label,
        keymap,
        editor_profile,
        saved_profile,
        editor,
        input_sink,
        audio_control,
        audio_ring,
        last_cursor: (0.5, 0.5),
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
