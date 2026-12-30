use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::source::GfxError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum PixelFormat {
    Rgba8 = 1,
    Bgra8 = 2,
}

impl PixelFormat {
    pub fn from_u32(v: u32) -> Option<Self> {
        match v {
            1 => Some(Self::Rgba8),
            2 => Some(Self::Bgra8),
            _ => None,
        }
    }

    pub const fn bytes_per_pixel(self) -> usize {
        4
    }
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub bytes: Vec<u8>,
    pub seq: u64,
    pub captured_at: Instant,
}

impl Frame {
    pub fn expected_len(width: u32, height: u32, format: PixelFormat) -> Option<usize> {
        (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(format.bytes_per_pixel())
    }

    pub fn validate(&self) -> Result<(), GfxError> {
        if self.width == 0 || self.height == 0 {
            return Err(GfxError::InvalidFrame(
                "frame dimensions must be non-zero".to_owned(),
            ));
        }
        let expected = Self::expected_len(self.width, self.height, self.format).ok_or_else(|| {
            GfxError::InvalidFrame("frame dimensions overflow byte length".to_owned())
        })?;
        if self.bytes.len() != expected {
            return Err(GfxError::InvalidFrame(format!(
                "frame byte length mismatch: expected {expected}, got {}",
                self.bytes.len()
            )));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct RingInner {
    latest: Option<Frame>,
    pool: VecDeque<Vec<u8>>,
    pool_limit: usize,
    published: u64,
    dropped: u64,
}

/// Triple-buffer friendly latest-frame mailbox with reusable byte buffers.
///
/// The producer always overwrites any unconsumed older frame so the display
/// thread presents the freshest image with minimal queuing latency.
#[derive(Debug, Clone)]
pub struct FrameRingBuffer {
    inner: Arc<Mutex<RingInner>>,
}

impl FrameRingBuffer {
    pub fn new(pool_limit: usize) -> Self {
        let limit = pool_limit.max(1);
        Self {
            inner: Arc::new(Mutex::new(RingInner {
                latest: None,
                pool: VecDeque::with_capacity(limit),
                pool_limit: limit,
                published: 0,
                dropped: 0,
            })),
        }
    }

    pub fn publish(&self, frame: Frame) {
        let mut guard = self.inner.lock().expect("frame ring mutex poisoned");
        guard.published = guard.published.saturating_add(1);
        if let Some(prev) = guard.latest.replace(frame) {
            guard.dropped = guard.dropped.saturating_add(1);
            if guard.pool.len() < guard.pool_limit {
                guard.pool.push_back(prev.bytes);
            }
        }
    }

    pub fn take_latest(&self) -> Option<Frame> {
        let mut guard = self.inner.lock().expect("frame ring mutex poisoned");
        guard.latest.take()
    }

    pub fn recycle(&self, buf: Vec<u8>) {
        let mut guard = self.inner.lock().expect("frame ring mutex poisoned");
        if guard.pool.len() < guard.pool_limit {
            guard.pool.push_back(buf);
        }
    }

    pub fn take_reusable(&self, required_len: usize) -> Vec<u8> {
        let mut guard = self.inner.lock().expect("frame ring mutex poisoned");
        if let Some(mut buf) = guard.pool.pop_front() {
            if buf.len() != required_len {
                buf.resize(required_len, 0);
            }
            return buf;
        }
        vec![0u8; required_len]
    }

    pub fn stats(&self) -> (u64, u64) {
        let guard = self.inner.lock().expect("frame ring mutex poisoned");
        (guard.published, guard.dropped)
    }
}

const METRIC_WINDOW: usize = 240;

/// Fixed-capacity rolling frame-time tracker with zero allocations per frame.
#[derive(Debug, Clone)]
pub struct FrameMetrics {
    samples_us: [u32; METRIC_WINDOW],
    scratch_us: [u32; METRIC_WINDOW],
    count: usize,
    cursor: usize,
    last_us: u32,
}

impl Default for FrameMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameMetrics {
    pub const fn new() -> Self {
        Self {
            samples_us: [0; METRIC_WINDOW],
            scratch_us: [0; METRIC_WINDOW],
            count: 0,
            cursor: 0,
            last_us: 0,
        }
    }

    pub fn record(&mut self, dt: Duration) {
        let us = dt.as_micros().min(u32::MAX as u128) as u32;
        self.last_us = us;
        self.samples_us[self.cursor] = us;
        self.cursor = (self.cursor + 1) % METRIC_WINDOW;
        if self.count < METRIC_WINDOW {
            self.count += 1;
        }
    }

    pub fn last_ms(&self) -> f32 {
        self.last_us as f32 / 1000.0
    }

    pub fn avg_fps(&self) -> f32 {
        if self.count == 0 {
            return 0.0;
        }
        let sum_us: u64 = self.samples_us[..self.count]
            .iter()
            .map(|&v| v as u64)
            .sum();
        if sum_us == 0 {
            return 0.0;
        }
        let avg_us = sum_us as f32 / self.count as f32;
        1_000_000.0 / avg_us
    }

    pub fn percentile_ms(&mut self, pct: f32) -> f32 {
        if self.count == 0 {
            return 0.0;
        }
        self.scratch_us[..self.count].copy_from_slice(&self.samples_us[..self.count]);
        let slice = &mut self.scratch_us[..self.count];
        slice.sort_unstable();
        let clamped = pct.clamp(0.0, 100.0);
        let idx = ((clamped / 100.0) * (self.count.saturating_sub(1) as f32)).round() as usize;
        slice[idx] as f32 / 1000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_validation_checks_dimensions_and_size() {
        let ok = Frame {
            width: 4,
            height: 2,
            format: PixelFormat::Rgba8,
            bytes: vec![0u8; 32],
            seq: 1,
            captured_at: Instant::now(),
        };
        assert!(ok.validate().is_ok());

        let bad_len = Frame {
            bytes: vec![0u8; 10],
            ..ok.clone()
        };
        assert!(bad_len.validate().is_err());

        let zero = Frame {
            width: 0,
            height: 2,
            bytes: Vec::new(),
            ..ok
        };
        assert!(zero.validate().is_err());
    }

    #[test]
    fn ring_buffer_keeps_latest_and_counts_drops() {
        let ring = FrameRingBuffer::new(3);
        for seq in 1..=3 {
            ring.publish(Frame {
                width: 2,
                height: 2,
                format: PixelFormat::Rgba8,
                bytes: vec![seq as u8; 16],
                seq,
                captured_at: Instant::now(),
            });
        }
        let (published, dropped) = ring.stats();
        assert_eq!(published, 3);
        assert_eq!(dropped, 2);

        let latest = ring.take_latest().expect("latest frame");
        assert_eq!(latest.seq, 3);
        assert!(ring.take_latest().is_none());

        ring.recycle(latest.bytes);
        let reused = ring.take_reusable(16);
        assert_eq!(reused.len(), 16);
    }

    #[test]
    fn metrics_compute_fps_and_percentiles() {
        let mut m = FrameMetrics::new();
        for ms in 1..=100 {
            m.record(Duration::from_millis(ms));
        }
        assert!((m.percentile_ms(50.0) - 50.0).abs() <= 1.0);
        assert!((m.percentile_ms(95.0) - 95.0).abs() <= 1.0);
        assert!((m.percentile_ms(99.0) - 99.0).abs() <= 1.0);
        assert!(m.avg_fps() > 0.0);
    }
}
