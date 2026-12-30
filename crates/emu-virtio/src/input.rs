use std::collections::VecDeque;

use emu_input::{
    encode_virtio_touch, LinuxInputEvent, TouchEvent, ABS_MT_POSITION_X, ABS_MT_POSITION_Y,
    ABS_MT_SLOT, ABS_MT_TRACKING_ID,
};
use thiserror::Error;

/// Exact byte length of a VirtIO 1.2 `struct virtio_input_event`
/// (`le16 type`, `le16 code`, `le32 value`).
pub const VIRTIO_INPUT_EVENT_SIZE: usize = 8;

#[derive(Debug, Error)]
pub enum VirtioError {
    #[error("invalid virtio event queue capacity: {0}")]
    InvalidCapacity(usize),

    #[error("invalid virtio input buffer length: expected multiple of {VIRTIO_INPUT_EVENT_SIZE}, got {0}")]
    InvalidLength(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsAxisConfig {
    pub code: u16,
    pub min: i32,
    pub max: i32,
    pub fuzz: i32,
    pub flat: i32,
    pub res: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtioInputConfig {
    pub name: String,
    pub max_slots: u8,
    pub max_x: u32,
    pub max_y: u32,
    pub axes: Vec<AbsAxisConfig>,
}

impl VirtioInputConfig {
    pub fn multi_touch_default(max_slots: u8, max_x: u32, max_y: u32) -> Self {
        let slots = max_slots.max(1);
        let mx = max_x.max(1);
        let my = max_y.max(1);
        Self {
            name: "emu-rust-multitouch".to_owned(),
            max_slots: slots,
            max_x: mx,
            max_y: my,
            axes: vec![
                AbsAxisConfig {
                    code: ABS_MT_SLOT,
                    min: 0,
                    max: (slots - 1) as i32,
                    fuzz: 0,
                    flat: 0,
                    res: 0,
                },
                AbsAxisConfig {
                    code: ABS_MT_TRACKING_ID,
                    min: 0,
                    max: 65_535,
                    fuzz: 0,
                    flat: 0,
                    res: 0,
                },
                AbsAxisConfig {
                    code: ABS_MT_POSITION_X,
                    min: 0,
                    max: mx as i32,
                    fuzz: 0,
                    flat: 0,
                    res: 0,
                },
                AbsAxisConfig {
                    code: ABS_MT_POSITION_Y,
                    min: 0,
                    max: my as i32,
                    fuzz: 0,
                    flat: 0,
                    res: 0,
                },
            ],
        }
    }
}

pub fn encode_input_event(ev: LinuxInputEvent) -> [u8; VIRTIO_INPUT_EVENT_SIZE] {
    let mut out = [0u8; VIRTIO_INPUT_EVENT_SIZE];
    out[0..2].copy_from_slice(&ev.event_type.to_le_bytes());
    out[2..4].copy_from_slice(&ev.code.to_le_bytes());
    out[4..8].copy_from_slice(&ev.value.to_le_bytes());
    out
}

pub fn decode_input_event(bytes: &[u8; VIRTIO_INPUT_EVENT_SIZE]) -> LinuxInputEvent {
    LinuxInputEvent {
        event_type: u16::from_le_bytes([bytes[0], bytes[1]]),
        code: u16::from_le_bytes([bytes[2], bytes[3]]),
        value: i32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
    }
}

/// Bounded ring queue staging VirtIO 1.2 input events between the host keymapper
/// and a guest VMM transport without blocking the render/input loop.
#[derive(Debug)]
pub struct VirtioEventQueue {
    queue: VecDeque<LinuxInputEvent>,
    capacity: usize,
    scratch: Vec<LinuxInputEvent>,
    enqueued: u64,
    dropped: u64,
}

impl VirtioEventQueue {
    pub fn new(capacity: usize) -> Result<Self, VirtioError> {
        if capacity == 0 {
            return Err(VirtioError::InvalidCapacity(capacity));
        }
        Ok(Self {
            queue: VecDeque::with_capacity(capacity),
            capacity,
            scratch: Vec::with_capacity(8),
            enqueued: 0,
            dropped: 0,
        })
    }

    pub fn push_event(&mut self, event: LinuxInputEvent) -> bool {
        if self.queue.len() >= self.capacity {
            self.dropped = self.dropped.saturating_add(1);
            return false;
        }
        self.queue.push_back(event);
        self.enqueued = self.enqueued.saturating_add(1);
        true
    }

    pub fn push_touch(&mut self, touch: TouchEvent, max_x: u32, max_y: u32) -> usize {
        self.scratch.clear();
        encode_virtio_touch(touch, max_x, max_y, &mut self.scratch);
        let mut pushed = 0usize;
        for i in 0..self.scratch.len() {
            let ev = self.scratch[i];
            if self.queue.len() >= self.capacity {
                self.dropped = self.dropped.saturating_add(1);
            } else {
                self.queue.push_back(ev);
                self.enqueued = self.enqueued.saturating_add(1);
                pushed += 1;
            }
        }
        pushed
    }

    pub fn pop_event(&mut self) -> Option<LinuxInputEvent> {
        self.queue.pop_front()
    }

    pub fn drain_wire_bytes(&mut self, max_events: usize, out: &mut Vec<u8>) -> usize {
        let limit = max_events.min(self.queue.len());
        out.reserve(limit * VIRTIO_INPUT_EVENT_SIZE);
        for _ in 0..limit {
            if let Some(ev) = self.queue.pop_front() {
                out.extend_from_slice(&encode_input_event(ev));
            }
        }
        limit
    }

    pub fn decode_wire_batch(bytes: &[u8]) -> Result<Vec<LinuxInputEvent>, VirtioError> {
        if bytes.len() % VIRTIO_INPUT_EVENT_SIZE != 0 {
            return Err(VirtioError::InvalidLength(bytes.len()));
        }
        let mut out = Vec::with_capacity(bytes.len() / VIRTIO_INPUT_EVENT_SIZE);
        for chunk in bytes.chunks_exact(VIRTIO_INPUT_EVENT_SIZE) {
            let arr: [u8; VIRTIO_INPUT_EVENT_SIZE] = chunk.try_into().unwrap();
            out.push(decode_input_event(&arr));
        }
        Ok(out)
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn stats(&self) -> (u64, u64) {
        (self.enqueued, self.dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_input::{EV_ABS, EV_SYN, SYN_REPORT};

    #[test]
    fn wire_event_roundtrips_exactly_8_bytes() {
        let ev = LinuxInputEvent {
            event_type: EV_ABS,
            code: ABS_MT_POSITION_X,
            value: 16_384,
        };
        let encoded = encode_input_event(ev);
        assert_eq!(encoded.len(), VIRTIO_INPUT_EVENT_SIZE);
        assert_eq!(decode_input_event(&encoded), ev);
    }

    #[test]
    fn queue_encodes_touch_batch_and_drops_when_full() {
        let mut q = VirtioEventQueue::new(6).unwrap();
        let pushed = q.push_touch(
            TouchEvent::Down {
                slot: 0,
                x: 0.5,
                y: 0.5,
            },
            1000,
            1000,
        );
        assert_eq!(pushed, 5);
        assert!(q.push_event(LinuxInputEvent {
            event_type: EV_SYN,
            code: SYN_REPORT,
            value: 0,
        }));
        // Queue is now full (6/6).
        assert!(!q.push_event(LinuxInputEvent {
            event_type: EV_SYN,
            code: SYN_REPORT,
            value: 0,
        }));
        assert_eq!(q.stats(), (6, 1));

        let mut wire = Vec::new();
        let drained = q.drain_wire_bytes(10, &mut wire);
        assert_eq!(drained, 6);
        assert_eq!(wire.len(), 6 * VIRTIO_INPUT_EVENT_SIZE);

        let decoded = VirtioEventQueue::decode_wire_batch(&wire).unwrap();
        assert_eq!(decoded.len(), 6);
        assert_eq!(decoded.last().unwrap().event_type, EV_SYN);
        assert!(q.is_empty());
    }

    #[test]
    fn rejects_invalid_capacity_and_unaligned_wire_batch() {
        assert!(VirtioEventQueue::new(0).is_err());
        assert!(VirtioEventQueue::decode_wire_batch(&[0u8; 5]).is_err());
    }

    #[test]
    fn multi_touch_config_contains_all_mt_axes() {
        let cfg = VirtioInputConfig::multi_touch_default(10, 32_767, 32_767);
        assert_eq!(cfg.axes.len(), 4);
        assert_eq!(cfg.axes[0].max, 9);
        assert_eq!(cfg.axes[2].max, 32_767);
    }
}
