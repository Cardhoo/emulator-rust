pub mod editor;

pub use editor::{
    draw_controls_editor, draw_keymap_hints, ControlsEditorState, EditorActions, EditorTab,
    SelectedControl,
};

use egui::{Align2, Color32, Context, Frame, Margin, RichText, Rounding, Stroke};

#[derive(Debug, Clone)]
pub struct OverlayStats {
    pub fps: f32,
    pub frame_time_ms: f32,
    pub p95_ms: f32,
    pub p99_ms: f32,
    pub frame_width: u32,
    pub frame_height: u32,
    pub backend_name: String,
    pub adapter_name: String,
    pub present_mode: String,
    pub source_name: String,
    pub dropped_frames: u64,
    pub rss_mb: Option<f32>,
    pub target_fps: u32,
    pub game_mode: bool,
    pub pinned_cores: Option<String>,
    pub show_overlay: bool,
    pub active_touches: Vec<(u8, f32, f32)>,
    pub input_events_sent: u64,
    pub input_sink_label: String,
    pub content_rect: Option<[f32; 4]>,
    pub audio_enabled: bool,
    pub audio_muted: bool,
    pub audio_volume_pct: u32,
    pub audio_underruns: u64,
}

impl Default for OverlayStats {
    fn default() -> Self {
        Self {
            fps: 0.0,
            frame_time_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
            frame_width: 0,
            frame_height: 0,
            backend_name: "unknown".to_owned(),
            adapter_name: "unknown".to_owned(),
            present_mode: "unknown".to_owned(),
            source_name: "none".to_owned(),
            dropped_frames: 0,
            rss_mb: None,
            target_fps: 120,
            game_mode: true,
            pinned_cores: None,
            show_overlay: true,
            active_touches: Vec::new(),
            input_events_sent: 0,
            input_sink_label: "local".to_owned(),
            content_rect: None,
            audio_enabled: false,
            audio_muted: false,
            audio_volume_pct: 100,
            audio_underruns: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlActions {
    pub toggle_overlay: bool,
    pub toggle_game_mode: bool,
    pub toggle_editor: bool,
    pub toggle_mute: bool,
    pub new_volume_pct: Option<u32>,
    pub request_quit: bool,
    pub new_target_fps: Option<u32>,
}

pub fn draw_perf_overlay(ctx: &Context, stats: &OverlayStats) {
    let panel = Frame::none()
        .fill(Color32::from_rgba_unmultiplied(12, 16, 22, 200))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(110, 160, 220, 90),
        ))
        .rounding(Rounding::same(6.0_f32))
        .inner_margin(Margin::symmetric(10.0_f32, 7.0_f32));

    egui::Area::new(egui::Id::new("perf_overlay"))
        .anchor(Align2::LEFT_TOP, [10.0_f32, 10.0_f32])
        .interactable(false)
        .show(ctx, |ui| {
            panel.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0_f32;
                let rss_text = stats
                    .rss_mb
                    .map(|m| format!("  RSS {m:.1} MiB"))
                    .unwrap_or_default();
                ui.label(
                    RichText::new(format!(
                        "{:.1} FPS  ({:.2} ms){rss_text}",
                        stats.fps, stats.frame_time_ms
                    ))
                    .monospace()
                    .strong()
                    .color(Color32::from_rgb(130, 240, 170)),
                );
                ui.label(
                    RichText::new(format!(
                        "p95 {:.2} ms  p99 {:.2} ms  drop {}",
                        stats.p95_ms, stats.p99_ms, stats.dropped_frames
                    ))
                    .monospace()
                    .size(11.0_f32)
                    .color(Color32::from_rgb(220, 230, 242)),
                );
                ui.label(
                    RichText::new(format!(
                        "{}x{}  {}  [{}]",
                        stats.frame_width, stats.frame_height, stats.present_mode, stats.source_name
                    ))
                    .monospace()
                    .size(11.0_f32)
                    .color(Color32::from_rgb(185, 198, 214)),
                );
                ui.label(
                    RichText::new(format!("{} | {}", stats.backend_name, stats.adapter_name))
                        .monospace()
                        .size(10.5_f32)
                        .color(Color32::from_rgb(155, 170, 190)),
                );
                ui.label(
                    RichText::new("F1: HUD  F2: mode  F4: panel  F5: mute  F6: editor  F7: hints  Esc: quit")
                        .size(10.0_f32)
                        .color(Color32::from_rgb(125, 140, 160)),
                );
            });
        });
}

pub fn draw_control_sidebar(ctx: &Context, stats: &OverlayStats) -> ControlActions {
    let mut actions = ControlActions::default();

    let panel_frame = Frame::none()
        .fill(Color32::from_rgba_unmultiplied(15, 20, 28, 230))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(90, 120, 160, 90),
        ))
        .inner_margin(Margin::symmetric(12.0_f32, 10.0_f32));

    egui::SidePanel::right("control_sidebar")
        .resizable(false)
        .default_width(210.0_f32)
        .frame(panel_frame)
        .show(ctx, |ui| {
            ui.heading(
                RichText::new("emulator-rust")
                    .size(15.0_f32)
                    .color(Color32::from_rgb(225, 235, 248)),
            );
            ui.separator();

            ui.label(RichText::new("Runtime").strong().size(12.0_f32));
            ui.monospace(format!("GPU: {}", stats.backend_name));
            ui.monospace(format!("Mode: {}", stats.present_mode));
            if let Some(rss) = stats.rss_mb {
                ui.monospace(format!("Host RSS: {rss:.1} MiB"));
            }
            if let Some(cores) = &stats.pinned_cores {
                ui.monospace(format!("CPU Pin: {cores}"));
            }
            ui.monospace(format!(
                "Input: {}",
                if stats.game_mode { "Game" } else { "Cursor" }
            ));
            ui.monospace(format!("Sink: {}", stats.input_sink_label));
            ui.monospace(format!(
                "Touches: {}  Sent: {}",
                stats.active_touches.len(),
                stats.input_events_sent
            ));

            ui.add_space(8.0_f32);
            ui.separator();
            ui.label(RichText::new("Target FPS").strong().size(12.0_f32));
            ui.horizontal_wrapped(|ui| {
                for preset in [60u32, 90, 120, 144, 240] {
                    let selected = stats.target_fps == preset;
                    if ui.selectable_label(selected, format!("{preset}")).clicked() && !selected {
                        actions.new_target_fps = Some(preset);
                    }
                }
            });

            ui.add_space(8.0_f32);
            ui.separator();
            ui.label(RichText::new("Controls").strong().size(12.0_f32));
            let overlay_label = if stats.show_overlay {
                "Hide Overlay (F1)"
            } else {
                "Show Overlay (F1)"
            };
            if ui.button(overlay_label).clicked() {
                actions.toggle_overlay = true;
            }
            let mode_label = if stats.game_mode {
                "Switch to Cursor (F2)"
            } else {
                "Switch to Game (F2)"
            };
            if ui.button(mode_label).clicked() {
                actions.toggle_game_mode = true;
            }
            if ui.button("Controls Editor (F6)").clicked() {
                actions.toggle_editor = true;
            }

            if stats.audio_enabled {
                ui.add_space(8.0_f32);
                ui.separator();
                ui.label(RichText::new("Audio").strong().size(12.0_f32));
                let mute_label = if stats.audio_muted {
                    "Unmute (F5)"
                } else {
                    "Mute (F5)"
                };
                if ui.button(mute_label).clicked() {
                    actions.toggle_mute = true;
                }
                let mut vol = stats.audio_volume_pct;
                if ui
                    .add(egui::Slider::new(&mut vol, 0..=200).suffix("%"))
                    .changed()
                {
                    actions.new_volume_pct = Some(vol);
                }
                ui.monospace(format!("Underruns: {}", stats.audio_underruns));
            }

            ui.add_space(12.0_f32);
            if ui
                .button(RichText::new("Quit (Esc)").color(Color32::from_rgb(255, 130, 130)))
                .clicked()
            {
                actions.request_quit = true;
            }
        });

    actions
}

/// Renders translucent touch-point indicators over the active guest viewport.
pub fn draw_touch_indicators(ctx: &Context, stats: &OverlayStats) {
    if stats.active_touches.is_empty() {
        return;
    }
    let rect = match stats.content_rect {
        Some([x, y, w, h]) => egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
        None => ctx.screen_rect(),
    };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("touch_indicators"),
    ));
    for &(slot, nx, ny) in &stats.active_touches {
        let pos = egui::pos2(
            rect.left() + nx.clamp(0.0, 1.0) * rect.width(),
            rect.top() + ny.clamp(0.0, 1.0) * rect.height(),
        );
        painter.circle_filled(
            pos,
            14.0_f32,
            Color32::from_rgba_unmultiplied(110, 225, 175, 70),
        );
        painter.circle_stroke(
            pos,
            14.0_f32,
            Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(150, 245, 200, 210)),
        );
        painter.text(
            pos,
            Align2::CENTER_CENTER,
            format!("{slot}"),
            egui::FontId::monospace(10.0_f32),
            Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_clean_and_sensible() {
        let stats = OverlayStats::default();
        assert!(stats.show_overlay);
        assert!(stats.game_mode);
        let actions = ControlActions::default();
        assert!(!actions.toggle_overlay && !actions.request_quit);
    }
}
