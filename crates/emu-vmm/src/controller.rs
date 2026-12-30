use emu_core::{InstanceConfig, InstanceState, InstanceStateMachine, StartupMetrics};

use crate::backend::{VmBackend, VmError};

pub struct InstanceController<B: VmBackend> {
    config: InstanceConfig,
    state_machine: InstanceStateMachine,
    backend: B,
    metrics: StartupMetrics,
}

impl<B: VmBackend> InstanceController<B> {
    pub fn new(config: InstanceConfig, backend: B) -> Result<Self, VmError> {
        config.validate()?;
        Ok(Self {
            config,
            state_machine: InstanceStateMachine::new(),
            backend,
            metrics: StartupMetrics::default(),
        })
    }

    pub fn config(&self) -> &InstanceConfig {
        &self.config
    }

    pub fn state(&self) -> &InstanceState {
        self.state_machine.state()
    }

    pub fn metrics(&self) -> &StartupMetrics {
        &self.metrics
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.backend_name()
    }

    pub fn pid(&self) -> Option<u32> {
        self.backend.pid()
    }

    pub fn is_running(&mut self) -> bool {
        self.backend.is_running()
    }

    pub async fn start(&mut self) -> Result<(), VmError> {
        self.state_machine.transition_to(InstanceState::Starting)?;
        self.metrics.mark_start_requested();

        match self.backend.start(&self.config).await {
            Ok(()) => {
                self.metrics.mark_vm_ready();
                self.state_machine.transition_to(InstanceState::Running)?;
                Ok(())
            }
            Err(err) => {
                let _ = self
                    .state_machine
                    .transition_to(InstanceState::Error(err.to_string()));
                Err(err)
            }
        }
    }

    pub async fn stop(&mut self) -> Result<(), VmError> {
        self.state_machine.transition_to(InstanceState::Stopping)?;
        match self.backend.stop().await {
            Ok(()) => {
                self.state_machine.transition_to(InstanceState::Stopped)?;
                Ok(())
            }
            Err(err) => {
                let _ = self
                    .state_machine
                    .transition_to(InstanceState::Error(err.to_string()));
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        running: bool,
        should_fail: bool,
    }

    impl VmBackend for FakeBackend {
        fn backend_name(&self) -> &'static str {
            "fake"
        }

        async fn start(&mut self, _config: &InstanceConfig) -> Result<(), VmError> {
            if self.should_fail {
                return Err(VmError::Backend("mock failure".to_owned()));
            }
            self.running = true;
            Ok(())
        }

        async fn stop(&mut self) -> Result<(), VmError> {
            self.running = false;
            Ok(())
        }

        fn is_running(&mut self) -> bool {
            self.running
        }

        fn pid(&self) -> Option<u32> {
            self.running.then_some(4242)
        }
    }

    #[tokio::test]
    async fn controller_start_and_stop_lifecycle() {
        let mut ctrl = InstanceController::new(
            InstanceConfig::default(),
            FakeBackend {
                running: false,
                should_fail: false,
            },
        )
        .unwrap();

        assert_eq!(ctrl.state(), &InstanceState::Stopped);
        ctrl.start().await.unwrap();
        assert_eq!(ctrl.state(), &InstanceState::Running);
        assert_eq!(ctrl.pid(), Some(4242));
        assert!(ctrl.metrics().vm_boot_duration().is_some());

        ctrl.stop().await.unwrap();
        assert_eq!(ctrl.state(), &InstanceState::Stopped);
        assert_eq!(ctrl.pid(), None);
    }

    #[tokio::test]
    async fn controller_records_error_state_on_failure() {
        let mut ctrl = InstanceController::new(
            InstanceConfig::default(),
            FakeBackend {
                running: false,
                should_fail: true,
            },
        )
        .unwrap();

        assert!(ctrl.start().await.is_err());
        assert!(matches!(ctrl.state(), InstanceState::Error(_)));
    }
}
