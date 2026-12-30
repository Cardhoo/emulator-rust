use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl Default for PcmFormat {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
        }
    }
}

#[derive(Debug)]
struct RingState {
    buf: Vec<f32>,
    read_pos: usize,
    write_pos: usize,
    len: usize,
    underruns: u64,
    overruns: u64,
}

/// Bounded interleaved PCM ring buffer designed for low-latency playback.
///
/// The consumer side (`try_pop_into`) uses `try_lock()` so the OS audio callback
/// never blocks on producer contention; missing samples are zero-filled as silence.
#[derive(Debug, Clone)]
pub struct AudioRingBuffer {
    inner: Arc<Mutex<RingState>>,
    capacity: usize,
}

impl AudioRingBuffer {
    pub fn new(capacity_samples: usize) -> Self {
        let capacity = capacity_samples.max(256);
        Self {
            inner: Arc::new(Mutex::new(RingState {
                buf: vec![0.0; capacity],
                read_pos: 0,
                write_pos: 0,
                len: 0,
                underruns: 0,
                overruns: 0,
            })),
            capacity,
        }
    }

    pub fn for_latency_ms(format: PcmFormat, latency_ms: u32) -> Self {
        let frames = (format.sample_rate as u64 * latency_ms.max(5) as u64) / 1000;
        let samples = (frames as usize) * (format.channels.max(1) as usize);
        Self::new(samples)
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn push_f32(&self, samples: &[f32]) -> usize {
        let mut guard = self.inner.lock().expect("audio ring mutex poisoned");
        let mut written = 0usize;
        for &s in samples {
            if guard.len >= self.capacity {
                guard.overruns = guard.overruns.saturating_add(1);
                break;
            }
            let pos = guard.write_pos;
            guard.buf[pos] = s;
            guard.write_pos = (pos + 1) % self.capacity;
            guard.len += 1;
            written += 1;
        }
        written
    }

    pub fn push_i16(&self, samples: &[i16]) -> usize {
        let mut guard = self.inner.lock().expect("audio ring mutex poisoned");
        let mut written = 0usize;
        const INV_I16: f32 = 1.0_f32 / 32_768.0_f32;
        for &s in samples {
            if guard.len >= self.capacity {
                guard.overruns = guard.overruns.saturating_add(1);
                break;
            }
            let pos = guard.write_pos;
            guard.buf[pos] = (s as f32) * INV_I16;
            guard.write_pos = (pos + 1) % self.capacity;
            guard.len += 1;
            written += 1;
        }
        written
    }

    /// Non-blocking pop for the real-time audio callback.
    /// Applies `gain` in place and pads any remaining output with silence on underrun.
    pub fn try_pop_into(&self, out: &mut [f32], gain: f32) -> usize {
        let Ok(mut guard) = self.inner.try_lock() else {
            out.fill(0.0);
            return 0;
        };

        let mut popped = 0usize;
        let to_read = out.len().min(guard.len);
        for slot in out.iter_mut().take(to_read) {
            let pos = guard.read_pos;
            *slot = (guard.buf[pos] * gain).clamp(-1.0, 1.0);
            guard.read_pos = (pos + 1) % self.capacity;
            popped += 1;
        }
        guard.len -= popped;

        if popped < out.len() {
            out[popped..].fill(0.0);
            guard.underruns = guard.underruns.saturating_add(1);
        }
        popped
    }

    pub fn fill_ratio(&self) -> f32 {
        let guard = self.inner.lock().expect("audio ring mutex poisoned");
        guard.len as f32 / self.capacity as f32
    }

    pub fn stats(&self) -> (u64, u64) {
        let guard = self.inner.lock().expect("audio ring mutex poisoned");
        (guard.underruns, guard.overruns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraparound_and_i16_conversion_work_accurately() {
        let ring = AudioRingBuffer::new(256);
        assert_eq!(ring.push_i16(&[0, 16_384, -16_384, 32_767]), 4);

        let mut out = [0.0_f32; 4];
        let popped = ring.try_pop_into(&mut out, 1.0);
        assert_eq!(popped, 4);
        assert!((out[0] - 0.0).abs() < 1e-4);
        assert!((out[1] - 0.5).abs() < 1e-4);
        assert!((out[2] + 0.5).abs() < 1e-4);
        assert!(out[3] > 0.99);
    }

    #[test]
    fn tracks_underruns_and_overruns() {
        let ring = AudioRingBuffer::new(256);
        let big = vec![0.25_f32; 300];
        let pushed = ring.push_f32(&big);
        assert_eq!(pushed, 256);

        let mut out = vec![1.0_f32; 300];
        let popped = ring.try_pop_into(&mut out, 0.5);
        assert_eq!(popped, 256);
        assert!((out[0] - 0.125).abs() < 1e-4);
        assert_eq!(out[299], 0.0);

        let (underruns, overruns) = ring.stats();
        assert_eq!(underruns, 1);
        assert!(overruns >= 1);
    }
}
