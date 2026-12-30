use std::path::PathBuf;

use egui::{
    Align2, Color32, Context, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke,
    Vec2,
};
use emu_input::{AimBinding, DpadBinding, KeymapProfile, RepeatedTapBinding, SwipeBinding, TapBinding};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTab {
    KeyboardMouse,
    Gamepad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectedControl {
    Tap(usize),
    Dpad(usize),
    Aim(usize),
    RepeatedTap(usize),
    Swipe(usize),
}

#[derive(Debug, Clone)]
pub struct ControlsEditorState {
    pub open: bool,
    pub show_hints: bool,
    pub tab: EditorTab,
    pub selected: Option<SelectedControl>,
    pub dirty: bool,
    pub status_msg: Option<String>,
    pub profile_path: PathBuf,
    next_id: u32,
}

impl Default for ControlsEditorState {
    fn default() -> Self {
        Self {
            open: false,
            show_hints: true,
            tab: EditorTab::KeyboardMouse,
            selected: None,
            dirty: false,
            status_msg: None,
            profile_path: PathBuf::from("configs/default-keymap.toml"),
            next_id: 1,
        }
    }
}

impl ControlsEditorState {
    pub fn with_path(path: PathBuf, open: bool) -> Self {
        Self {
            open,
            profile_path: path,
            ..Self::default()
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}_{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }
}

#[derive(Debug, Clone, Default)]
pub struct EditorActions {
    pub save_requested: bool,
    pub reset_requested: bool,
    pub close_requested: bool,
    pub profile_changed: bool,
}

fn short_key_label(key: &str) -> &str {
    match key {
        "MouseLeft" => "LMB",
        "MouseRight" => "RMB",
        "MouseMiddle" => "MMB",
        "Space" => "SPC",
        other => other,
    }
}

fn to_screen(rect: Rect, nx: f32, ny: f32) -> Pos2 {
    egui::pos2(
        rect.left() + nx.clamp(0.0, 1.0) * rect.width(),
        rect.top() + ny.clamp(0.0, 1.0) * rect.height(),
    )
}

fn to_norm(rect: Rect, pos: Pos2) -> (f32, f32) {
    let w = rect.width().max(1.0);
    let h = rect.height().max(1.0);
    (
        ((pos.x - rect.left()) / w).clamp(0.0, 1.0),
        ((pos.y - rect.top()) / h).clamp(0.0, 1.0),
    )
}

fn viewport_rect(ctx: &Context, content_rect: Option<[f32; 4]>) -> Rect {
    match content_rect {
        Some([x, y, w, h]) => Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
        None => ctx.screen_rect(),
    }
}

/// Draws semi-transparent on-screen keymapping badges over the guest viewport during play.
pub fn draw_keymap_hints(
    ctx: &Context,
    profile: &KeymapProfile,
    content_rect: Option<[f32; 4]>,
    selected: Option<SelectedControl>,
) {
    let rect = viewport_rect(ctx, content_rect);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("keymap_hints"),
    ));

    // D-pads
    for (i, d) in profile.dpads.iter().enumerate() {
        let is_sel = selected == Some(SelectedControl::Dpad(i));
        let center = to_screen(rect, d.center_x, d.center_y);
        let rx = (d.radius_x * rect.width()).max(26.0);
        let ry = (d.radius_y * rect.height()).max(26.0);
        let r = rx.min(ry);
        let fill = if is_sel {
            Color32::from_rgba_unmultiplied(64, 156, 255, 58)
        } else {
            Color32::from_rgba_unmultiplied(18, 22, 30, 115)
        };
        let stroke = if is_sel {
            Stroke::new(2.0_f32, Color32::from_rgb(96, 185, 255))
        } else {
            Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(210, 222, 238, 175))
        };
        painter.circle_filled(center, r, fill);
        painter.circle_stroke(center, r, stroke);

        let font = FontId::monospace(11.0_f32);
        let txt_col = Color32::from_rgb(240, 245, 252);
        painter.text(center + Vec2::new(0.0, -r * 0.62), Align2::CENTER_CENTER, short_key_label(&d.up), font.clone(), txt_col);
        painter.text(center + Vec2::new(0.0, r * 0.62), Align2::CENTER_CENTER, short_key_label(&d.down), font.clone(), txt_col);
        painter.text(center + Vec2::new(-r * 0.62, 0.0), Align2::CENTER_CENTER, short_key_label(&d.left), font.clone(), txt_col);
        painter.text(center + Vec2::new(r * 0.62, 0.0), Align2::CENTER_CENTER, short_key_label(&d.right), font, txt_col);
    }

    // Tap spots
    for (i, t) in profile.taps.iter().enumerate() {
        let is_sel = selected == Some(SelectedControl::Tap(i));
        let pos = to_screen(rect, t.x, t.y);
        let stroke = if is_sel {
            Stroke::new(2.2_f32, Color32::from_rgb(96, 185, 255))
        } else {
            Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(220, 232, 245, 195))
        };
        painter.circle_filled(pos, 18.0_f32, Color32::from_rgba_unmultiplied(16, 20, 28, 165));
        painter.circle_stroke(pos, 18.0_f32, stroke);
        painter.text(
            pos,
            Align2::CENTER_CENTER,
            short_key_label(&t.key),
            FontId::monospace(10.5_f32),
            Color32::WHITE,
        );
    }

    // Repeated tap spots
    for (i, rt) in profile.repeated_taps.iter().enumerate() {
        let is_sel = selected == Some(SelectedControl::RepeatedTap(i));
        let pos = to_screen(rect, rt.x, rt.y);
        let color = if is_sel {
            Color32::from_rgb(96, 185, 255)
        } else {
            Color32::from_rgb(255, 168, 92)
        };
        painter.circle_filled(pos, 19.0_f32, Color32::from_rgba_unmultiplied(28, 20, 14, 165));
        painter.circle_stroke(pos, 19.0_f32, Stroke::new(1.5_f32, color));
        painter.circle_stroke(pos, 14.0_f32, Stroke::new(1.0_f32, color));
        painter.text(
            pos,
            Align2::CENTER_CENTER,
            short_key_label(&rt.key),
            FontId::monospace(10.0_f32),
            Color32::WHITE,
        );
    }

    // FPS aim / pan reticles
    for (i, aim) in profile.aims.iter().enumerate() {
        let is_sel = selected == Some(SelectedControl::Aim(i));
        let pos = to_screen(rect, aim.center_x, aim.center_y);
        let stroke = if is_sel {
            Stroke::new(2.0_f32, Color32::from_rgb(96, 185, 255))
        } else {
            Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(235, 240, 250, 210))
        };
        painter.circle_filled(pos, 22.0_f32, Color32::from_rgba_unmultiplied(16, 20, 28, 120));
        painter.circle_stroke(pos, 22.0_f32, stroke);
        painter.line_segment([pos + Vec2::new(-28.0, 0.0), pos + Vec2::new(28.0, 0.0)], stroke);
        painter.line_segment([pos + Vec2::new(0.0, -28.0), pos + Vec2::new(0.0, 28.0)], stroke);
        painter.text(
            pos + Vec2::new(0.0, -32.0),
            Align2::CENTER_CENTER,
            format!("AIM ({})", short_key_label(&aim.toggle_key)),
            FontId::monospace(10.0_f32),
            Color32::from_rgb(235, 242, 252),
        );
        painter.text(
            pos + Vec2::new(0.0, 32.0),
            Align2::CENTER_CENTER,
            format!("X {:.4}  Y {:.4}", aim.sensitivity_x, aim.sensitivity_y),
            FontId::monospace(9.5_f32),
            Color32::from_rgb(185, 200, 220),
        );
    }

    // Swipes
    for (i, sw) in profile.swipes.iter().enumerate() {
        let is_sel = selected == Some(SelectedControl::Swipe(i));
        let start = to_screen(rect, sw.start_x, sw.start_y);
        let end = to_screen(rect, sw.end_x, sw.end_y);
        let col = if is_sel {
            Color32::from_rgb(96, 185, 255)
        } else {
            Color32::from_rgb(130, 225, 195)
        };
        painter.line_segment([start, end], Stroke::new(2.0_f32, col));
        painter.circle_filled(start, 14.0_f32, Color32::from_rgba_unmultiplied(14, 24, 22, 180));
        painter.circle_stroke(start, 14.0_f32, Stroke::new(1.5_f32, col));
        painter.circle_filled(end, 5.0_f32, col);
        painter.text(
            start,
            Align2::CENTER_CENTER,
            short_key_label(&sw.key),
            FontId::monospace(10.0_f32),
            Color32::WHITE,
        );
    }
}

/// Draws the interactive drag-and-drop overlay canvas + right-hand dark Controls Editor panel.
pub fn draw_controls_editor(
    ctx: &Context,
    profile: &mut KeymapProfile,
    state: &mut ControlsEditorState,
    content_rect: Option<[f32; 4]>,
) -> EditorActions {
    let mut actions = EditorActions::default();
    let rect = viewport_rect(ctx, content_rect);

    // 1. Interactive drag handles on top of the game viewport.
    draw_keymap_hints(ctx, profile, content_rect, state.selected);

    for i in 0..profile.taps.len() {
        let pos = to_screen(rect, profile.taps[i].x, profile.taps[i].y);
        let handle = Rect::from_center_size(pos, Vec2::splat(40.0));
        let resp = egui::Area::new(egui::Id::new(("drag_tap", i)))
            .fixed_pos(handle.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| ui.allocate_exact_size(handle.size(), Sense::click_and_drag()).1)
            .inner;
        if resp.clicked() || resp.drag_started() {
            state.selected = Some(SelectedControl::Tap(i));
        }
        if resp.dragged() {
            let (nx, ny) = to_norm(rect, pos + resp.drag_delta());
            profile.taps[i].x = nx;
            profile.taps[i].y = ny;
            state.dirty = true;
            actions.profile_changed = true;
        }
    }

    for i in 0..profile.dpads.len() {
        let pos = to_screen(rect, profile.dpads[i].center_x, profile.dpads[i].center_y);
        let handle = Rect::from_center_size(pos, Vec2::splat(64.0));
        let resp = egui::Area::new(egui::Id::new(("drag_dpad", i)))
            .fixed_pos(handle.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| ui.allocate_exact_size(handle.size(), Sense::click_and_drag()).1)
            .inner;
        if resp.clicked() || resp.drag_started() {
            state.selected = Some(SelectedControl::Dpad(i));
        }
        if resp.dragged() {
            let (nx, ny) = to_norm(rect, pos + resp.drag_delta());
            profile.dpads[i].center_x = nx;
            profile.dpads[i].center_y = ny;
            state.dirty = true;
            actions.profile_changed = true;
        }
    }

    for i in 0..profile.aims.len() {
        let pos = to_screen(rect, profile.aims[i].center_x, profile.aims[i].center_y);
        let handle = Rect::from_center_size(pos, Vec2::splat(52.0));
        let resp = egui::Area::new(egui::Id::new(("drag_aim", i)))
            .fixed_pos(handle.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| ui.allocate_exact_size(handle.size(), Sense::click_and_drag()).1)
            .inner;
        if resp.clicked() || resp.drag_started() {
            state.selected = Some(SelectedControl::Aim(i));
        }
        if resp.dragged() {
            let (nx, ny) = to_norm(rect, pos + resp.drag_delta());
            profile.aims[i].center_x = nx;
            profile.aims[i].center_y = ny;
            state.dirty = true;
            actions.profile_changed = true;
        }
    }

    for i in 0..profile.repeated_taps.len() {
        let pos = to_screen(rect, profile.repeated_taps[i].x, profile.repeated_taps[i].y);
        let handle = Rect::from_center_size(pos, Vec2::splat(42.0));
        let resp = egui::Area::new(egui::Id::new(("drag_rtap", i)))
            .fixed_pos(handle.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| ui.allocate_exact_size(handle.size(), Sense::click_and_drag()).1)
            .inner;
        if resp.clicked() || resp.drag_started() {
            state.selected = Some(SelectedControl::RepeatedTap(i));
        }
        if resp.dragged() {
            let (nx, ny) = to_norm(rect, pos + resp.drag_delta());
            profile.repeated_taps[i].x = nx;
            profile.repeated_taps[i].y = ny;
            state.dirty = true;
            actions.profile_changed = true;
        }
    }

    for i in 0..profile.swipes.len() {
        let pos = to_screen(rect, profile.swipes[i].start_x, profile.swipes[i].start_y);
        let handle = Rect::from_center_size(pos, Vec2::splat(36.0));
        let resp = egui::Area::new(egui::Id::new(("drag_swipe", i)))
            .fixed_pos(handle.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| ui.allocate_exact_size(handle.size(), Sense::click_and_drag()).1)
            .inner;
        if resp.clicked() || resp.drag_started() {
            state.selected = Some(SelectedControl::Swipe(i));
        }
        if resp.dragged() {
            let delta_x = resp.drag_delta().x / rect.width().max(1.0);
            let delta_y = resp.drag_delta().y / rect.height().max(1.0);
            let sw = &mut profile.swipes[i];
            sw.start_x = (sw.start_x + delta_x).clamp(0.0, 1.0);
            sw.start_y = (sw.start_y + delta_y).clamp(0.0, 1.0);
            sw.end_x = (sw.end_x + delta_x).clamp(0.0, 1.0);
            sw.end_y = (sw.end_y + delta_y).clamp(0.0, 1.0);
            state.dirty = true;
            actions.profile_changed = true;
        }
    }

    // 2. Right-hand dark Controls Editor panel.
    let panel_frame = Frame::none()
        .fill(Color32::from_rgb(18, 22, 30))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(44, 52, 68)))
        .inner_margin(Margin::symmetric(12.0_f32, 10.0_f32));

    egui::SidePanel::right("controls_editor_panel")
        .resizable(false)
        .default_width(272.0_f32)
        .frame(panel_frame)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Controls editor")
                        .size(16.0_f32)
                        .strong()
                        .color(Color32::from_rgb(238, 243, 250)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("X").clicked() {
                        actions.close_requested = true;
                    }
                });
            });

            ui.separator();

            // Tabs
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(state.tab == EditorTab::KeyboardMouse, "Keyboard & Mouse")
                    .clicked()
                {
                    state.tab = EditorTab::KeyboardMouse;
                }
                if ui
                    .selectable_label(state.tab == EditorTab::Gamepad, "Gamepad")
                    .clicked()
                {
                    state.tab = EditorTab::Gamepad;
                }
            });

            ui.add_space(4.0_f32);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Scheme:").size(11.5_f32).color(Color32::from_rgb(165, 178, 196)));
                ui.monospace(format!(
                    "{}{}",
                    profile.name,
                    if state.dirty { " *" } else { "" }
                ));
            });

            ui.add_space(8.0_f32);
            ui.separator();

            if state.tab == EditorTab::Gamepad {
                ui.add_space(10.0_f32);
                ui.label(
                    RichText::new("Gamepad mapping support is queued for the next input update.")
                        .size(11.5_f32)
                        .color(Color32::from_rgb(165, 178, 196)),
                );
                return;
            }

            ui.label(
                RichText::new("Add controls")
                    .strong()
                    .size(12.5_f32)
                    .color(Color32::from_rgb(225, 232, 242)),
            );
            ui.label(
                RichText::new("Click to add, then drag directly on screen to position.")
                    .size(10.5_f32)
                    .color(Color32::from_rgb(145, 158, 176)),
            );
            ui.add_space(6.0_f32);

            egui::Grid::new("add_controls_grid")
                .num_columns(2)
                .spacing([8.0_f32, 8.0_f32])
                .show(ui, |ui| {
                    let tile = Vec2::new(118.0_f32, 42.0_f32);
                    if ui.add_sized(tile, egui::Button::new("Tap spot")).clicked() {
                        let id = state.alloc_id("tap");
                        profile.taps.push(TapBinding {
                            id,
                            key: "F".to_owned(),
                            x: 0.5,
                            y: 0.5,
                        });
                        state.selected = Some(SelectedControl::Tap(profile.taps.len() - 1));
                        state.dirty = true;
                        actions.profile_changed = true;
                    }
                    if ui.add_sized(tile, egui::Button::new("Repeated tap")).clicked() {
                        let id = state.alloc_id("rtap");
                        profile.repeated_taps.push(RepeatedTapBinding {
                            id,
                            key: "E".to_owned(),
                            x: 0.58,
                            y: 0.58,
                            interval_ms: 80,
                        });
                        state.selected =
                            Some(SelectedControl::RepeatedTap(profile.repeated_taps.len() - 1));
                        state.dirty = true;
                        actions.profile_changed = true;
                    }
                    ui.end_row();

                    if ui.add_sized(tile, egui::Button::new("D-pad (WASD)")).clicked() {
                        let id = state.alloc_id("dpad");
                        profile.dpads.push(DpadBinding {
                            id,
                            up: "W".to_owned(),
                            down: "S".to_owned(),
                            left: "A".to_owned(),
                            right: "D".to_owned(),
                            center_x: 0.18,
                            center_y: 0.72,
                            radius_x: 0.08,
                            radius_y: 0.13,
                        });
                        state.selected = Some(SelectedControl::Dpad(profile.dpads.len() - 1));
                        state.dirty = true;
                        actions.profile_changed = true;
                    }
                    if ui.add_sized(tile, egui::Button::new("Aim / pan")).clicked() {
                        let id = state.alloc_id("aim");
                        profile.aims.push(AimBinding {
                            id,
                            toggle_key: "F3".to_owned(),
                            center_x: 0.62,
                            center_y: 0.48,
                            sensitivity_x: 0.0018,
                            sensitivity_y: 0.0024,
                            max_delta_x: 0.18,
                            max_delta_y: 0.18,
                            reset_on_bounds: true,
                        });
                        state.selected = Some(SelectedControl::Aim(profile.aims.len() - 1));
                        state.dirty = true;
                        actions.profile_changed = true;
                    }
                    ui.end_row();

                    if ui.add_sized(tile, egui::Button::new("Swipe")).clicked() {
                        let id = state.alloc_id("swipe");
                        profile.swipes.push(SwipeBinding {
                            id,
                            key: "Q".to_owned(),
                            start_x: 0.45,
                            start_y: 0.62,
                            end_x: 0.45,
                            end_y: 0.35,
                            duration_ms: 180,
                        });
                        state.selected = Some(SelectedControl::Swipe(profile.swipes.len() - 1));
                        state.dirty = true;
                        actions.profile_changed = true;
                    }
                    if ui.add_sized(tile, egui::Button::new("Toggle hints (F7)")).clicked() {
                        state.show_hints = !state.show_hints;
                    }
                    ui.end_row();
                });

            ui.add_space(10.0_f32);
            ui.separator();

            // Inspector for selected control
            let mut remove_selected = false;
            if let Some(sel) = state.selected {
                ui.label(RichText::new("Selected control").strong().size(12.0_f32));
                match sel {
                    SelectedControl::Tap(i) if i < profile.taps.len() => {
                        let t = &mut profile.taps[i];
                        if ui.text_edit_singleline(&mut t.id).changed() {
                            state.dirty = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label("Key:");
                            if ui.text_edit_singleline(&mut t.key).changed() {
                                state.dirty = true;
                                actions.profile_changed = true;
                            }
                        });
                        if ui.add(egui::Slider::new(&mut t.x, 0.0..=1.0).text("X")).changed() {
                            state.dirty = true;
                            actions.profile_changed = true;
                        }
                        if ui.add(egui::Slider::new(&mut t.y, 0.0..=1.0).text("Y")).changed() {
                            state.dirty = true;
                            actions.profile_changed = true;
                        }
                    }
                    SelectedControl::Dpad(i) if i < profile.dpads.len() => {
                        let d = &mut profile.dpads[i];
                        ui.horizontal(|ui| {
                            ui.label("Up:");
                            ui.text_edit_singleline(&mut d.up);
                            ui.label("Down:");
                            ui.text_edit_singleline(&mut d.down);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Left:");
                            ui.text_edit_singleline(&mut d.left);
                            ui.label("Right:");
                            ui.text_edit_singleline(&mut d.right);
                        });
                        if ui.add(egui::Slider::new(&mut d.radius_x, 0.02..=0.25).text("Radius X")).changed()
                            || ui.add(egui::Slider::new(&mut d.radius_y, 0.02..=0.25).text("Radius Y")).changed()
                        {
                            state.dirty = true;
                            actions.profile_changed = true;
                        }
                    }
                    SelectedControl::Aim(i) if i < profile.aims.len() => {
                        let a = &mut profile.aims[i];
                        ui.horizontal(|ui| {
                            ui.label("Toggle:");
                            if ui.text_edit_singleline(&mut a.toggle_key).changed() {
                                state.dirty = true;
                                actions.profile_changed = true;
                            }
                        });
                        if ui.add(egui::Slider::new(&mut a.sensitivity_x, 0.0002..=0.01).text("Sens X")).changed()
                            || ui.add(egui::Slider::new(&mut a.sensitivity_y, 0.0002..=0.01).text("Sens Y")).changed()
                        {
                            state.dirty = true;
                            actions.profile_changed = true;
                        }
                        if ui.checkbox(&mut a.reset_on_bounds, "Auto-recenter").changed() {
                            state.dirty = true;
                            actions.profile_changed = true;
                        }
                    }
                    SelectedControl::RepeatedTap(i) if i < profile.repeated_taps.len() => {
                        let rt = &mut profile.repeated_taps[i];
                        ui.horizontal(|ui| {
                            ui.label("Key:");
                            if ui.text_edit_singleline(&mut rt.key).changed() {
                                state.dirty = true;
                                actions.profile_changed = true;
                            }
                        });
                        if ui.add(egui::Slider::new(&mut rt.interval_ms, 15..=500).text("Interval ms")).changed() {
                            state.dirty = true;
                            actions.profile_changed = true;
                        }
                    }
                    SelectedControl::Swipe(i) if i < profile.swipes.len() => {
                        let sw = &mut profile.swipes[i];
                        ui.horizontal(|ui| {
                            ui.label("Key:");
                            if ui.text_edit_singleline(&mut sw.key).changed() {
                                state.dirty = true;
                                actions.profile_changed = true;
                            }
                        });
                        if ui.add(egui::Slider::new(&mut sw.end_x, 0.0..=1.0).text("End X")).changed()
                            || ui.add(egui::Slider::new(&mut sw.end_y, 0.0..=1.0).text("End Y")).changed()
                            || ui.add(egui::Slider::new(&mut sw.duration_ms, 30..=1000).text("Duration ms")).changed()
                        {
                            state.dirty = true;
                            actions.profile_changed = true;
                        }
                    }
                    _ => {}
                }
                ui.add_space(4.0_f32);
                if ui
                    .button(RichText::new("Delete control").color(Color32::from_rgb(255, 130, 130)))
                    .clicked()
                {
                    remove_selected = true;
                }
            } else {
                ui.label(
                    RichText::new("Select a control on screen to edit its key or sensitivity.")
                        .size(11.0_f32)
                        .color(Color32::from_rgb(140, 154, 174)),
                );
            }

            if remove_selected {
                if let Some(sel) = state.selected.take() {
                    match sel {
                        SelectedControl::Tap(i) if i < profile.taps.len() => {
                            profile.taps.remove(i);
                        }
                        SelectedControl::Dpad(i) if i < profile.dpads.len() => {
                            profile.dpads.remove(i);
                        }
                        SelectedControl::Aim(i) if i < profile.aims.len() => {
                            profile.aims.remove(i);
                        }
                        SelectedControl::RepeatedTap(i) if i < profile.repeated_taps.len() => {
                            profile.repeated_taps.remove(i);
                        }
                        SelectedControl::Swipe(i) if i < profile.swipes.len() => {
                            profile.swipes.remove(i);
                        }
                        _ => {}
                    }
                    state.dirty = true;
                    actions.profile_changed = true;
                }
            }

            if let Some(msg) = &state.status_msg {
                ui.add_space(6.0_f32);
                ui.label(
                    RichText::new(msg)
                        .size(10.5_f32)
                        .color(Color32::from_rgb(130, 235, 175)),
                );
            }

            // Bottom Save / Reset actions
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    let btn_size = Vec2::new(118.0_f32, 30.0_f32);
                    if ui.add_sized(btn_size, egui::Button::new("Reset")).clicked() {
                        actions.reset_requested = true;
                    }
                    if ui
                        .add_sized(
                            btn_size,
                            egui::Button::new(RichText::new("Save").strong()),
                        )
                        .clicked()
                    {
                        actions.save_requested = true;
                    }
                });
                ui.separator();
            });
        });

    actions
}
