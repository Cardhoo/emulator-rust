use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum InputError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to parse keymap TOML: {0}")]
    TomlParse(#[from] toml::de::Error),

    #[error("failed to serialize keymap TOML: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    #[error("invalid keymap profile: {0}")]
    InvalidProfile(String),

    #[error("no free touch slots remaining")]
    NoFreeSlot,

    #[error("input sink error: {0}")]
    Sink(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostInputEvent {
    Key { code: String, pressed: bool },
    MouseMove { dx: f32, dy: f32 },
    PointerAbsolute { x: f32, y: f32, pressed: Option<bool> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TouchEvent {
    Down { slot: u8, x: f32, y: f32 },
    Move { slot: u8, x: f32, y: f32 },
    Up { slot: u8 },
    Sync,
}

pub trait InputSink {
    fn send(&mut self, event: TouchEvent) -> Result<(), InputError>;
}

#[derive(Debug, Default)]
pub struct RecordingSink {
    pub events: Vec<TouchEvent>,
}

impl RecordingSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            events: Vec::with_capacity(cap),
        }
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }
}

impl InputSink for RecordingSink {
    fn send(&mut self, event: TouchEvent) -> Result<(), InputError> {
        self.events.push(event);
        Ok(())
    }
}

/// Linux `evdev` / `virtio-input` compatible event tuple (multi-touch protocol B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinuxInputEvent {
    pub event_type: u16,
    pub code: u16,
    pub value: i32,
}

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_ABS: u16 = 0x03;
pub const SYN_REPORT: u16 = 0x00;
pub const BTN_TOUCH: u16 = 0x14A;
pub const ABS_MT_SLOT: u16 = 0x2F;
pub const ABS_MT_POSITION_X: u16 = 0x35;
pub const ABS_MT_POSITION_Y: u16 = 0x36;
pub const ABS_MT_TRACKING_ID: u16 = 0x39;

/// Encodes a normalized `TouchEvent` into Linux multi-touch protocol B events
/// scaled to `(max_x, max_y)` (for example `32767 x 32767` for `virtio-input`).
pub fn encode_virtio_touch(
    event: TouchEvent,
    max_x: u32,
    max_y: u32,
    out: &mut Vec<LinuxInputEvent>,
) {
    match event {
        TouchEvent::Down { slot, x, y } => {
            let px = (x.clamp(0.0, 1.0) * max_x as f32).round() as i32;
            let py = (y.clamp(0.0, 1.0) * max_y as f32).round() as i32;
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_SLOT,
                value: slot as i32,
            });
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_TRACKING_ID,
                value: slot as i32 + 1,
            });
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_POSITION_X,
                value: px,
            });
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_POSITION_Y,
                value: py,
            });
            out.push(LinuxInputEvent {
                event_type: EV_KEY,
                code: BTN_TOUCH,
                value: 1,
            });
        }
        TouchEvent::Move { slot, x, y } => {
            let px = (x.clamp(0.0, 1.0) * max_x as f32).round() as i32;
            let py = (y.clamp(0.0, 1.0) * max_y as f32).round() as i32;
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_SLOT,
                value: slot as i32,
            });
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_POSITION_X,
                value: px,
            });
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_POSITION_Y,
                value: py,
            });
        }
        TouchEvent::Up { slot } => {
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_SLOT,
                value: slot as i32,
            });
            out.push(LinuxInputEvent {
                event_type: EV_ABS,
                code: ABS_MT_TRACKING_ID,
                value: -1,
            });
        }
        TouchEvent::Sync => {
            out.push(LinuxInputEvent {
                event_type: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            });
        }
    }
}

const HIST_WINDOW: usize = 1024;

/// Fixed-size zero-allocation dispatch latency recorder (nanoseconds).
#[derive(Debug, Clone)]
pub struct LatencyHistogram {
    samples_ns: [u32; HIST_WINDOW],
    scratch_ns: [u32; HIST_WINDOW],
    count: usize,
    cursor: usize,
    total_events: u64,
    max_ns: u32,
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::new()
    }
}

impl LatencyHistogram {
    pub const fn new() -> Self {
        Self {
            samples_ns: [0; HIST_WINDOW],
            scratch_ns: [0; HIST_WINDOW],
            count: 0,
            cursor: 0,
            total_events: 0,
            max_ns: 0,
        }
    }

    pub fn record(&mut self, elapsed: Duration) {
        let ns = elapsed.as_nanos().min(u32::MAX as u128) as u32;
        self.samples_ns[self.cursor] = ns;
        self.cursor = (self.cursor + 1) % HIST_WINDOW;
        if self.count < HIST_WINDOW {
            self.count += 1;
        }
        if ns > self.max_ns {
            self.max_ns = ns;
        }
        self.total_events = self.total_events.saturating_add(1);
    }

    pub fn total_events(&self) -> u64 {
        self.total_events
    }

    pub fn max_us(&self) -> f64 {
        self.max_ns as f64 / 1000.0
    }

    pub fn percentile_us(&mut self, pct: f32) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        self.scratch_ns[..self.count].copy_from_slice(&self.samples_ns[..self.count]);
        let slice = &mut self.scratch_ns[..self.count];
        slice.sort_unstable();
        let clamped = pct.clamp(0.0, 100.0);
        let idx = ((clamped / 100.0) * (self.count.saturating_sub(1) as f32)).round() as usize;
        slice[idx] as f64 / 1000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_virtio_multitouch_protocol_b() {
        let mut out = Vec::new();
        encode_virtio_touch(
            TouchEvent::Down {
                slot: 2,
                x: 0.5,
                y: 0.25,
            },
            1000,
            2000,
            &mut out,
        );
        encode_virtio_touch(TouchEvent::Sync, 1000, 2000, &mut out);
        assert_eq!(out[0], LinuxInputEvent { event_type: EV_ABS, code: ABS_MT_SLOT, value: 2 });
        assert_eq!(out[2].value, 500);
        assert_eq!(out[3].value, 500);
        assert_eq!(out.last().unwrap().event_type, EV_SYN);
    }

    #[test]
    fn histogram_tracks_percentiles_and_max() {
        let mut h = LatencyHistogram::new();
        for us in 1..=100 {
            h.record(Duration::from_micros(us));
        }
        assert_eq!(h.total_events(), 100);
        assert!((h.percentile_us(50.0) - 50.0).abs() <= 1.0);
        assert!((h.percentile_us(99.0) - 99.0).abs() <= 1.0);
        assert!((h.max_us() - 100.0).abs() <= 0.1);
    }
}
