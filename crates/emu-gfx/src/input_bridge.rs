use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::renderer::compute_aspect_scale;

/// Converts a `winit::keyboard::KeyCode` into the canonical key name used by TOML keymaps.
pub fn map_keycode(code: KeyCode) -> Option<&'static str> {
    Some(match code {
        KeyCode::KeyA => "A",
        KeyCode::KeyB => "B",
        KeyCode::KeyC => "C",
        KeyCode::KeyD => "D",
        KeyCode::KeyE => "E",
        KeyCode::KeyF => "F",
        KeyCode::KeyG => "G",
        KeyCode::KeyH => "H",
        KeyCode::KeyI => "I",
        KeyCode::KeyJ => "J",
        KeyCode::KeyK => "K",
        KeyCode::KeyL => "L",
        KeyCode::KeyM => "M",
        KeyCode::KeyN => "N",
        KeyCode::KeyO => "O",
        KeyCode::KeyP => "P",
        KeyCode::KeyQ => "Q",
        KeyCode::KeyR => "R",
        KeyCode::KeyS => "S",
        KeyCode::KeyT => "T",
        KeyCode::KeyU => "U",
        KeyCode::KeyV => "V",
        KeyCode::KeyW => "W",
        KeyCode::KeyX => "X",
        KeyCode::KeyY => "Y",
        KeyCode::KeyZ => "Z",
        KeyCode::Digit0 => "0",
        KeyCode::Digit1 => "1",
        KeyCode::Digit2 => "2",
        KeyCode::Digit3 => "3",
        KeyCode::Digit4 => "4",
        KeyCode::Digit5 => "5",
        KeyCode::Digit6 => "6",
        KeyCode::Digit7 => "7",
        KeyCode::Digit8 => "8",
        KeyCode::Digit9 => "9",
        KeyCode::Space => "Space",
        KeyCode::Enter => "Enter",
        KeyCode::Tab => "Tab",
        KeyCode::ShiftLeft | KeyCode::ShiftRight => "Shift",
        KeyCode::ControlLeft | KeyCode::ControlRight => "Ctrl",
        KeyCode::AltLeft | KeyCode::AltRight => "Alt",
        KeyCode::ArrowUp => "Up",
        KeyCode::ArrowDown => "Down",
        KeyCode::ArrowLeft => "Left",
        KeyCode::ArrowRight => "Right",
        KeyCode::F1 => "F1",
        KeyCode::F2 => "F2",
        KeyCode::F3 => "F3",
        KeyCode::F4 => "F4",
        KeyCode::F5 => "F5",
        KeyCode::F6 => "F6",
        KeyCode::F7 => "F7",
        KeyCode::F8 => "F8",
        KeyCode::F9 => "F9",
        KeyCode::F10 => "F10",
        KeyCode::F11 => "F11",
        KeyCode::F12 => "F12",
        _ => return None,
    })
}

pub fn map_mouse_button(button: MouseButton) -> Option<&'static str> {
    Some(match button {
        MouseButton::Left => "MouseLeft",
        MouseButton::Right => "MouseRight",
        MouseButton::Middle => "MouseMiddle",
        _ => return None,
    })
}

/// Computes the logical content rect `[x, y, w, h]` of the letterboxed guest frame
/// inside a window of logical size `(win_w, win_h)`.
pub fn guest_content_rect(win_w: f32, win_h: f32, frame_w: u32, frame_h: u32) -> [f32; 4] {
    let (sx, sy) = compute_aspect_scale(win_w.max(1.0) as u32, win_h.max(1.0) as u32, frame_w, frame_h);
    let content_w = win_w * sx;
    let content_h = win_h * sy;
    let x = (win_w - content_w) * 0.5;
    let y = (win_h - content_h) * 0.5;
    [x, y, content_w, content_h]
}

/// Normalizes a physical/logical cursor coordinate into guest `0.0..=1.0` space,
/// accounting for letterboxing/pillarboxing. Returns `None` if outside the content rect.
pub fn normalize_pointer(
    px: f32,
    py: f32,
    win_w: f32,
    win_h: f32,
    frame_w: u32,
    frame_h: u32,
) -> Option<(f32, f32)> {
    let [x, y, w, h] = guest_content_rect(win_w, win_h, frame_w, frame_h);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let nx = (px - x) / w;
    let ny = (py - y) / h;
    if !(0.0..=1.0).contains(&nx) || !(0.0..=1.0).contains(&ny) {
        return None;
    }
    Some((nx, ny))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_gaming_keys_and_buttons() {
        assert_eq!(map_keycode(KeyCode::KeyW), Some("W"));
        assert_eq!(map_keycode(KeyCode::Space), Some("Space"));
        assert_eq!(map_keycode(KeyCode::F2), Some("F2"));
        assert_eq!(map_mouse_button(MouseButton::Left), Some("MouseLeft"));
    }

    #[test]
    fn normalizes_pointer_inside_pillarboxed_guest_rect() {
        // 1600x900 window with 900x900 square guest frame -> x in [350, 1250].
        assert!(normalize_pointer(100.0, 450.0, 1600.0, 900.0, 900, 900).is_none());
        let (nx, ny) = normalize_pointer(800.0, 450.0, 1600.0, 900.0, 900, 900).unwrap();
        assert!((nx - 0.5).abs() < 1e-3);
        assert!((ny - 0.5).abs() < 1e-3);
    }
}
