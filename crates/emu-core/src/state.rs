use std::fmt;
use std::time::Instant;

use crate::error::CoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Error(String),
}

impl InstanceState {
    pub fn can_transition_to(&self, next: &InstanceState) -> bool {
        matches!(
            (self, next),
            (InstanceState::Stopped, InstanceState::Starting)
                | (InstanceState::Starting, InstanceState::Running)
                | (InstanceState::Starting, InstanceState::Stopping)
                | (InstanceState::Starting, InstanceState::Error(_))
                | (InstanceState::Running, InstanceState::Stopping)
                | (InstanceState::Running, InstanceState::Error(_))
                | (InstanceState::Stopping, InstanceState::Stopped)
                | (InstanceState::Stopping, InstanceState::Error(_))
                | (InstanceState::Error(_), InstanceState::Stopped)
                | (InstanceState::Error(_), InstanceState::Starting)
        )
    }
}

impl fmt::Display for InstanceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstanceState::Stopped => write!(f, "stopped"),
            InstanceState::Starting => write!(f, "starting"),
            InstanceState::Running => write!(f, "running"),
            InstanceState::Stopping => write!(f, "stopping"),
            InstanceState::Error(msg) => write!(f, "error({msg})"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstanceStateMachine {
    state: InstanceState,
    last_changed: Instant,
}

impl Default for InstanceStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl InstanceStateMachine {
    pub fn new() -> Self {
        Self {
            state: InstanceState::Stopped,
            last_changed: Instant::now(),
        }
    }

    pub fn state(&self) -> &InstanceState {
        &self.state
    }

    pub fn last_changed(&self) -> Instant {
        self.last_changed
    }

    pub fn transition_to(&mut self, next: InstanceState) -> Result<(), CoreError> {
        if !self.state.can_transition_to(&next) {
            return Err(CoreError::InvalidTransition {
                from: self.state.clone(),
                to: next,
            });
        }
        self.state = next;
        self.last_changed = Instant::now();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_lifecycle_transitions() {
        let mut sm = InstanceStateMachine::new();
        assert_eq!(sm.state(), &InstanceState::Stopped);
        sm.transition_to(InstanceState::Starting).unwrap();
        sm.transition_to(InstanceState::Running).unwrap();
        sm.transition_to(InstanceState::Stopping).unwrap();
        sm.transition_to(InstanceState::Stopped).unwrap();
    }

    #[test]
    fn invalid_transition_is_rejected() {
        let mut sm = InstanceStateMachine::new();
        let err = sm.transition_to(InstanceState::Running).unwrap_err();
        assert!(matches!(err, CoreError::InvalidTransition { .. }));
    }

    #[test]
    fn error_state_can_recover_to_stopped_or_starting() {
        let mut sm = InstanceStateMachine::new();
        sm.transition_to(InstanceState::Starting).unwrap();
        sm.transition_to(InstanceState::Error("boom".to_owned()))
            .unwrap();
        sm.transition_to(InstanceState::Stopped).unwrap();
        sm.transition_to(InstanceState::Starting).unwrap();
    }
}
