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
        }
    }
}

pub fn draw_perf_overlay(ctx: &Context, stats: &OverlayStats) {
    let panel = Frame::none()
        .fill(Color32::from_rgba_unmultiplied(12, 16, 22, 200))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(110, 160, 220, 90)))
        .rounding(Rounding::same(6.0_f32))
        .inner_margin(Margin::symmetric(10.0_f32, 7.0_f32));

    egui::Area::new(egui::Id::new("perf_overlay"))
        .anchor(Align2::LEFT_TOP, [10.0, 10.0])
        .interactable(false)
        .show(ctx, |ui| {
            panel.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new(format!("{:.1} FPS  ({:.2} ms)", stats.fps, stats.frame_time_ms))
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
                    .size(11.0)
                    .color(Color32::from_rgb(220, 230, 242)),
                );
                ui.label(
                    RichText::new(format!(
                        "{}x{}  {}  [{}]",
                        stats.frame_width, stats.frame_height, stats.present_mode, stats.source_name
                    ))
                    .monospace()
                    .size(11.0)
                    .color(Color32::from_rgb(185, 198, 214)),
                );
                ui.label(
                    RichText::new(format!("{} | {}", stats.backend_name, stats.adapter_name))
                        .monospace()
                        .size(10.5)
                        .color(Color32::from_rgb(155, 170, 190)),
                );
                ui.label(
                    RichText::new("F1: toggle overlay  Esc: quit")
                        .size(10.0)
                        .color(Color32::from_rgb(125, 140, 160)),
                );
            });
        });
}
