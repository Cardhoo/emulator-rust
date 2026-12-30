use std::time::Instant;

use crate::events::{HostInputEvent, InputError, InputSink, LatencyHistogram, TouchEvent};
use crate::profile::{AimBinding, DpadBinding, KeymapProfile};

pub const MAX_TOUCH_SLOTS: usize = 10;

#[derive(Debug, Clone)]
struct DpadRuntime {
    binding: DpadBinding,
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    slot: Option<u8>,
    last_x: f32,
    last_y: f32,
}

#[derive(Debug, Clone)]
struct AimRuntime {
    binding: AimBinding,
    active: bool,
    slot: Option<u8>,
    cur_x: f32,
    cur_y: f32,
}

#[derive(Debug, Clone)]
pub struct KeymapEngine {
    profile: KeymapProfile,
    game_mode: bool,
    slot_used: [bool; MAX_TOUCH_SLOTS],
    slot_pos: [(f32, f32); MAX_TOUCH_SLOTS],
    tap_slots: Vec<Option<u8>>,
    dpads: Vec<DpadRuntime>,
    aims: Vec<AimRuntime>,
    pointer_slot: Option<u8>,
    latency: LatencyHistogram,
}

impl KeymapEngine {
    pub fn new(profile: KeymapProfile) -> Result<Self, InputError> {
        profile.validate()?;
        let tap_slots = vec![None; profile.taps.len()];
        let dpads = profile
            .dpads
            .iter()
            .cloned()
            .map(|binding| DpadRuntime {
                binding,
                up: false,
                down: false,
                left: false,
                right: false,
                slot: None,
                last_x: 0.0,
                last_y: 0.0,
            })
            .collect();
        let aims = profile
            .aims
            .iter()
            .cloned()
            .map(|binding| {
                let cx = binding.center_x;
                let cy = binding.center_y;
                AimRuntime {
                    binding,
                    active: false,
                    slot: None,
                    cur_x: cx,
                    cur_y: cy,
                }
            })
            .collect();

        Ok(Self {
            profile,
            game_mode: true,
            slot_used: [false; MAX_TOUCH_SLOTS],
            slot_pos: [(0.0, 0.0); MAX_TOUCH_SLOTS],
            tap_slots,
            dpads,
            aims,
            pointer_slot: None,
            latency: LatencyHistogram::new(),
        })
    }

    pub fn profile(&self) -> &KeymapProfile {
        &self.profile
    }

    pub fn replace_profile(
        &mut self,
        profile: KeymapProfile,
        sink: &mut impl InputSink,
    ) -> Result<(), InputError> {
        profile.validate()?;
        self.release_all(sink)?;
        *self = Self::new(profile)?;
        Ok(())
    }

    pub fn is_game_mode(&self) -> bool {
        self.game_mode
    }

    pub fn active_slot_count(&self) -> usize {
        self.slot_used.iter().filter(|&&used| used).count()
    }

    pub fn active_touches(&self) -> Vec<(u8, f32, f32)> {
        let mut out = Vec::new();
        for slot in 0..MAX_TOUCH_SLOTS {
            if self.slot_used[slot] {
                let (x, y) = self.slot_pos[slot];
                out.push((slot as u8, x, y));
            }
        }
        out
    }

    pub fn set_game_mode(&mut self, enabled: bool, sink: &mut impl InputSink) -> Result<(), InputError> {
        if self.game_mode == enabled {
            return Ok(());
        }
        self.game_mode = enabled;
        if !enabled {
            self.release_all(sink)?;
        }
        Ok(())
    }

    pub fn latency_mut(&mut self) -> &mut LatencyHistogram {
        &mut self.latency
    }

    pub fn latency(&self) -> &LatencyHistogram {
        &self.latency
    }

    fn alloc_slot(&mut self) -> Result<u8, InputError> {
        for (idx, used) in self.slot_used.iter_mut().enumerate() {
            if !*used {
                *used = true;
                return Ok(idx as u8);
            }
        }
        Err(InputError::NoFreeSlot)
    }

    fn free_slot(&mut self, slot: u8) {
        if let Some(used) = self.slot_used.get_mut(slot as usize) {
            *used = false;
        }
    }

    pub fn release_all(&mut self, sink: &mut impl InputSink) -> Result<(), InputError> {
        let mut emitted = false;
        for slot in 0..MAX_TOUCH_SLOTS {
            if self.slot_used[slot] {
                sink.send(TouchEvent::Up { slot: slot as u8 })?;
                self.slot_used[slot] = false;
                emitted = true;
            }
        }
        self.tap_slots.fill(None);
        for d in &mut self.dpads {
            d.up = false;
            d.down = false;
            d.left = false;
            d.right = false;
            d.slot = None;
        }
        for a in &mut self.aims {
            a.active = false;
            a.slot = None;
            a.cur_x = a.binding.center_x;
            a.cur_y = a.binding.center_y;
        }
        self.pointer_slot = None;
        if emitted {
            sink.send(TouchEvent::Sync)?;
        }
        Ok(())
    }

    pub fn process(
        &mut self,
        event: &HostInputEvent,
        sink: &mut impl InputSink,
    ) -> Result<(), InputError> {
        let started = Instant::now();
        let result = match event {
            HostInputEvent::Key { code, pressed } => self.handle_key(code, *pressed, sink),
            HostInputEvent::MouseMove { dx, dy } => self.handle_mouse_move(*dx, *dy, sink),
            HostInputEvent::PointerAbsolute { x, y, pressed } => {
                self.handle_pointer_abs(*x, *y, *pressed, sink)
            }
        };
        self.latency.record(started.elapsed());
        result
    }

    fn handle_key(
        &mut self,
        code: &str,
        pressed: bool,
        sink: &mut impl InputSink,
    ) -> Result<(), InputError> {
        if pressed && code.eq_ignore_ascii_case(&self.profile.game_mode_toggle_key) {
            self.game_mode = !self.game_mode;
            if !self.game_mode {
                self.release_all(sink)?;
            }
            return Ok(());
        }

        if !self.game_mode {
            return Ok(());
        }

        let mut emitted = false;

        // 1. Tap bindings
        for idx in 0..self.profile.taps.len() {
            if !self.profile.taps[idx].key.eq_ignore_ascii_case(code) {
                continue;
            }
            if pressed && self.tap_slots[idx].is_none() {
                let slot = self.alloc_slot()?;
                let x = self.profile.taps[idx].x;
                let y = self.profile.taps[idx].y;
                self.tap_slots[idx] = Some(slot);
                self.slot_pos[slot as usize] = (x, y);
                sink.send(TouchEvent::Down { slot, x, y })?;
                emitted = true;
            } else if !pressed {
                if let Some(slot) = self.tap_slots[idx].take() {
                    sink.send(TouchEvent::Up { slot })?;
                    self.free_slot(slot);
                    emitted = true;
                }
            }
        }

        // 2. D-pad bindings (with diagonal unit-vector normalization)
        for idx in 0..self.dpads.len() {
            let mut matched = false;
            {
                let d = &mut self.dpads[idx];
                if code.eq_ignore_ascii_case(&d.binding.up) {
                    d.up = pressed;
                    matched = true;
                } else if code.eq_ignore_ascii_case(&d.binding.down) {
                    d.down = pressed;
                    matched = true;
                } else if code.eq_ignore_ascii_case(&d.binding.left) {
                    d.left = pressed;
                    matched = true;
                } else if code.eq_ignore_ascii_case(&d.binding.right) {
                    d.right = pressed;
                    matched = true;
                }
            }
            if !matched {
                continue;
            }

            let (up, down, left, right, cx, cy, rx, ry, existing_slot, last_x, last_y) = {
                let d = &self.dpads[idx];
                (
                    d.up,
                    d.down,
                    d.left,
                    d.right,
                    d.binding.center_x,
                    d.binding.center_y,
                    d.binding.radius_x,
                    d.binding.radius_y,
                    d.slot,
                    d.last_x,
                    d.last_y,
                )
            };

            let raw_x = (if right { 1.0_f32 } else { 0.0_f32 })
                - (if left { 1.0_f32 } else { 0.0_f32 });
            let raw_y = (if down { 1.0_f32 } else { 0.0_f32 })
                - (if up { 1.0_f32 } else { 0.0_f32 });
            let mag = (raw_x * raw_x + raw_y * raw_y).sqrt();

            if mag < f32::EPSILON {
                if let Some(slot) = existing_slot {
                    sink.send(TouchEvent::Up { slot })?;
                    self.dpads[idx].slot = None;
                    self.free_slot(slot);
                    emitted = true;
                }
            } else {
                let target_x = (cx + (raw_x / mag) * rx).clamp(0.0, 1.0);
                let target_y = (cy + (raw_y / mag) * ry).clamp(0.0, 1.0);
                match existing_slot {
                    None => {
                        let slot = self.alloc_slot()?;
                        let d = &mut self.dpads[idx];
                        d.slot = Some(slot);
                        d.last_x = target_x;
                        d.last_y = target_y;
                        self.slot_pos[slot as usize] = (target_x, target_y);
                        sink.send(TouchEvent::Down {
                            slot,
                            x: target_x,
                            y: target_y,
                        })?;
                        emitted = true;
                    }
                    Some(slot) => {
                        if (target_x - last_x).abs() > 1e-4 || (target_y - last_y).abs() > 1e-4 {
                            let d = &mut self.dpads[idx];
                            d.last_x = target_x;
                            d.last_y = target_y;
                            self.slot_pos[slot as usize] = (target_x, target_y);
                            sink.send(TouchEvent::Move {
                                slot,
                                x: target_x,
                                y: target_y,
                            })?;
                            emitted = true;
                        }
                    }
                }
            }
        }

        // 3. FPS aim toggle bindings
        if pressed {
            for idx in 0..self.aims.len() {
                if !self.aims[idx].binding.toggle_key.eq_ignore_ascii_case(code) {
                    continue;
                }
                let currently_active = self.aims[idx].active;
                if currently_active {
                    if let Some(slot) = self.aims[idx].slot.take() {
                        sink.send(TouchEvent::Up { slot })?;
                        self.free_slot(slot);
                        emitted = true;
                    }
                    self.aims[idx].active = false;
                } else {
                    let slot = self.alloc_slot()?;
                    let cx = self.aims[idx].binding.center_x;
                    let cy = self.aims[idx].binding.center_y;
                    let aim = &mut self.aims[idx];
                    aim.active = true;
                    aim.slot = Some(slot);
                    aim.cur_x = cx;
                    aim.cur_y = cy;
                    self.slot_pos[slot as usize] = (cx, cy);
                    sink.send(TouchEvent::Down {
                        slot,
                        x: cx,
                        y: cy,
                    })?;
                    emitted = true;
                }
            }
        }

        if emitted {
            sink.send(TouchEvent::Sync)?;
        }
        Ok(())
    }

    fn handle_mouse_move(
        &mut self,
        dx: f32,
        dy: f32,
        sink: &mut impl InputSink,
    ) -> Result<(), InputError> {
        if !self.game_mode {
            return Ok(());
        }
        let mut emitted = false;
        for aim in &mut self.aims {
            if !aim.active {
                continue;
            }
            let Some(slot) = aim.slot else {
                continue;
            };
            let next_x = aim.cur_x + dx * aim.binding.sensitivity_x;
            let next_y = aim.cur_y + dy * aim.binding.sensitivity_y;
            let min_x = (aim.binding.center_x - aim.binding.max_delta_x).clamp(0.0, 1.0);
            let max_x = (aim.binding.center_x + aim.binding.max_delta_x).clamp(0.0, 1.0);
            let min_y = (aim.binding.center_y - aim.binding.max_delta_y).clamp(0.0, 1.0);
            let max_y = (aim.binding.center_y + aim.binding.max_delta_y).clamp(0.0, 1.0);

            let out_of_bounds =
                next_x < min_x || next_x > max_x || next_y < min_y || next_y > max_y;
            if out_of_bounds && aim.binding.reset_on_bounds {
                sink.send(TouchEvent::Up { slot })?;
                sink.send(TouchEvent::Sync)?;
                aim.cur_x = aim.binding.center_x;
                aim.cur_y = aim.binding.center_y;
                self.slot_pos[slot as usize] = (aim.cur_x, aim.cur_y);
                sink.send(TouchEvent::Down {
                    slot,
                    x: aim.cur_x,
                    y: aim.cur_y,
                })?;
                sink.send(TouchEvent::Sync)?;
            } else {
                aim.cur_x = next_x.clamp(min_x, max_x);
                aim.cur_y = next_y.clamp(min_y, max_y);
                self.slot_pos[slot as usize] = (aim.cur_x, aim.cur_y);
                sink.send(TouchEvent::Move {
                    slot,
                    x: aim.cur_x,
                    y: aim.cur_y,
                })?;
                emitted = true;
            }
        }
        if emitted {
            sink.send(TouchEvent::Sync)?;
        }
        Ok(())
    }

    fn handle_pointer_abs(
        &mut self,
        x: f32,
        y: f32,
        pressed: Option<bool>,
        sink: &mut impl InputSink,
    ) -> Result<(), InputError> {
        if self.game_mode {
            return Ok(());
        }
        let cx = x.clamp(0.0, 1.0);
        let cy = y.clamp(0.0, 1.0);
        match pressed {
            Some(true) => {
                if self.pointer_slot.is_none() {
                    let slot = self.alloc_slot()?;
                    self.pointer_slot = Some(slot);
                    self.slot_pos[slot as usize] = (cx, cy);
                    sink.send(TouchEvent::Down { slot, x: cx, y: cy })?;
                    sink.send(TouchEvent::Sync)?;
                }
            }
            Some(false) => {
                if let Some(slot) = self.pointer_slot.take() {
                    sink.send(TouchEvent::Up { slot })?;
                    self.free_slot(slot);
                    sink.send(TouchEvent::Sync)?;
                }
            }
            None => {
                if let Some(slot) = self.pointer_slot {
                    self.slot_pos[slot as usize] = (cx, cy);
                    sink.send(TouchEvent::Move { slot, x: cx, y: cy })?;
                    sink.send(TouchEvent::Sync)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::RecordingSink;
    use crate::profile::{TapBinding, AimBinding, DpadBinding};

    fn sample_profile() -> KeymapProfile {
        KeymapProfile {
            name: "test".to_owned(),
            game_mode_toggle_key: "F2".to_owned(),
            taps: vec![TapBinding {
                id: "fire".to_owned(),
                key: "MouseLeft".to_owned(),
                x: 0.8,
                y: 0.7,
            }],
            dpads: vec![DpadBinding {
                id: "move".to_owned(),
                up: "W".to_owned(),
                down: "S".to_owned(),
                left: "A".to_owned(),
                right: "D".to_owned(),
                center_x: 0.2,
                center_y: 0.7,
                radius_x: 0.1,
                radius_y: 0.1,
            }],
            aims: vec![AimBinding {
                id: "cam".to_owned(),
                toggle_key: "F3".to_owned(),
                center_x: 0.5,
                center_y: 0.5,
                sensitivity_x: 0.01,
                sensitivity_y: 0.01,
                max_delta_x: 0.1,
                max_delta_y: 0.1,
                reset_on_bounds: true,
            }],
            repeated_taps: Vec::new(),
            swipes: Vec::new(),
        }
    }

    #[test]
    fn dpad_normalizes_diagonal_vector_to_unit_radius() {
        let mut engine = KeymapEngine::new(sample_profile()).unwrap();
        let mut sink = RecordingSink::new();

        engine
            .process(
                &HostInputEvent::Key {
                    code: "W".to_owned(),
                    pressed: true,
                },
                &mut sink,
            )
            .unwrap();
        engine
            .process(
                &HostInputEvent::Key {
                    code: "D".to_owned(),
                    pressed: true,
                },
                &mut sink,
            )
            .unwrap();

        let last_move = sink
            .events
            .iter()
            .rev()
            .find_map(|e| match *e {
                TouchEvent::Move { x, y, .. } => Some((x, y)),
                _ => None,
            })
            .expect("move event");

        let dx = last_move.0 - 0.2;
        let dy = last_move.1 - 0.7;
        let dist = (dx * dx + dy * dy).sqrt();
        assert!((dist - 0.1).abs() < 1e-3, "expected unit radius 0.1, got {dist}");

        engine
            .process(
                &HostInputEvent::Key {
                    code: "W".to_owned(),
                    pressed: false,
                },
                &mut sink,
            )
            .unwrap();
        engine
            .process(
                &HostInputEvent::Key {
                    code: "D".to_owned(),
                    pressed: false,
                },
                &mut sink,
            )
            .unwrap();
        assert_eq!(engine.active_slot_count(), 0);
    }

    #[test]
    fn aim_recenters_when_hitting_virtual_bounds() {
        let mut engine = KeymapEngine::new(sample_profile()).unwrap();
        let mut sink = RecordingSink::new();

        engine
            .process(
                &HostInputEvent::Key {
                    code: "F3".to_owned(),
                    pressed: true,
                },
                &mut sink,
            )
            .unwrap();
        sink.clear();

        engine
            .process(&HostInputEvent::MouseMove { dx: 20.0, dy: 0.0 }, &mut sink)
            .unwrap();

        assert!(sink.events.iter().any(|e| matches!(e, TouchEvent::Up { .. })));
        assert!(sink
            .events
            .iter()
            .any(|e| matches!(e, TouchEvent::Down { x, y, .. } if (x - 0.5).abs() < 1e-4 && (y - 0.5).abs() < 1e-4)));
    }

    #[test]
    fn toggling_cursor_mode_releases_all_active_slots() {
        let mut engine = KeymapEngine::new(sample_profile()).unwrap();
        let mut sink = RecordingSink::new();

        engine
            .process(
                &HostInputEvent::Key {
                    code: "MouseLeft".to_owned(),
                    pressed: true,
                },
                &mut sink,
            )
            .unwrap();
        assert_eq!(engine.active_slot_count(), 1);

        engine
            .process(
                &HostInputEvent::Key {
                    code: "F2".to_owned(),
                    pressed: true,
                },
                &mut sink,
            )
            .unwrap();
        assert!(!engine.is_game_mode());
        assert_eq!(engine.active_slot_count(), 0);
    }
}
