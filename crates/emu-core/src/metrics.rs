use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct StartupMetrics {
    pub start_requested: Option<Instant>,
    pub vm_ready: Option<Instant>,
    pub adb_ready: Option<Instant>,
}

impl StartupMetrics {
    pub fn mark_start_requested(&mut self) {
        self.start_requested = Some(Instant::now());
        self.vm_ready = None;
        self.adb_ready = None;
    }

    pub fn mark_vm_ready(&mut self) {
        self.vm_ready = Some(Instant::now());
    }

    pub fn mark_adb_ready(&mut self) {
        self.adb_ready = Some(Instant::now());
    }

    pub fn vm_boot_duration(&self) -> Option<Duration> {
        match (self.start_requested, self.vm_ready) {
            (Some(s), Some(e)) => Some(e.saturating_duration_since(s)),
            _ => None,
        }
    }

    pub fn adb_ready_duration(&self) -> Option<Duration> {
        match (self.start_requested, self.adb_ready) {
            (Some(s), Some(e)) => Some(e.saturating_duration_since(s)),
            _ => None,
        }
    }
}
