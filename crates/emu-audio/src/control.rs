use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// Lock-free host audio volume and mute controls safe to read from the real-time callback.
#[derive(Debug, Clone)]
pub struct AudioControl {
    muted: Arc<AtomicBool>,
    volume_pct: Arc<AtomicU32>,
}

impl Default for AudioControl {
    fn default() -> Self {
        Self::new(100, false)
    }
}

impl AudioControl {
    pub fn new(volume_pct: u32, muted: bool) -> Self {
        Self {
            muted: Arc::new(AtomicBool::new(muted)),
            volume_pct: Arc::new(AtomicU32::new(volume_pct.min(200))),
        }
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn toggle_muted(&self) -> bool {
        !self.muted.fetch_xor(true, Ordering::Relaxed)
    }

    pub fn volume_pct(&self) -> u32 {
        self.volume_pct.load(Ordering::Relaxed)
    }

    pub fn set_volume_pct(&self, pct: u32) {
        self.volume_pct.store(pct.min(200), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        if self.is_muted() {
            return 0.0;
        }
        self.volume_pct() as f32 / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_and_volume_clamp_properly() {
        let ctrl = AudioControl::default();
        assert!((ctrl.gain() - 1.0).abs() < 1e-4);

        ctrl.set_volume_pct(300);
        assert_eq!(ctrl.volume_pct(), 200);
        assert!((ctrl.gain() - 2.0).abs() < 1e-4);

        assert!(ctrl.toggle_muted());
        assert_eq!(ctrl.gain(), 0.0);
        assert!(!ctrl.toggle_muted());
        assert!((ctrl.gain() - 2.0).abs() < 1e-4);
    }
}
