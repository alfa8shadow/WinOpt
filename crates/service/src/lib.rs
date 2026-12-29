use serde::{Deserialize, Serialize};

pub mod protocol;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperationMode {
    #[default]
    ProcessObservationOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitionState {
    Planned,
    Applied,
    RestorePlanned,
    Restored,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryTransition {
    pub setting_id: String,
    pub original_value: String,
    pub temporary_value: String,
    pub state: TransitionState,
}

impl TemporaryTransition {
    pub fn plan(
        setting_id: impl Into<String>,
        original_value: impl Into<String>,
        temporary_value: impl Into<String>,
    ) -> Self {
        Self {
            setting_id: setting_id.into(),
            original_value: original_value.into(),
            temporary_value: temporary_value.into(),
            state: TransitionState::Planned,
        }
    }

    /// Records an external result; this contract does not perform the transition.
    pub fn record_applied(&mut self, observed_value: &str) -> Result<(), TransitionError> {
        if self.state != TransitionState::Planned {
            return Err(TransitionError::InvalidState);
        }
        if observed_value != self.temporary_value {
            self.state = TransitionState::Conflict;
            return Err(TransitionError::UnexpectedObservedValue);
        }
        self.state = TransitionState::Applied;
        Ok(())
    }

    /// Creates a restore plan only if observation still matches the temporary value.
    pub fn plan_restore(&mut self, observed_value: &str) -> Result<&str, TransitionError> {
        if self.state != TransitionState::Applied {
            return Err(TransitionError::InvalidState);
        }
        if observed_value != self.temporary_value {
            self.state = TransitionState::Conflict;
            return Err(TransitionError::RestoreConflict);
        }
        self.state = TransitionState::RestorePlanned;
        Ok(&self.original_value)
    }

    /// Records confirmation that an external actor restored the preserved original value.
    pub fn record_restored(&mut self, observed_value: &str) -> Result<(), TransitionError> {
        if self.state != TransitionState::RestorePlanned {
            return Err(TransitionError::InvalidState);
        }
        if observed_value != self.original_value {
            self.state = TransitionState::Conflict;
            return Err(TransitionError::RestoreConflict);
        }
        self.state = TransitionState::Restored;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TransitionError {
    #[error("transition is not in the required state")]
    InvalidState,
    #[error("observed value does not match the planned temporary value")]
    UnexpectedObservedValue,
    #[error("restore refused because the observed value conflicts with the snapshot")]
    RestoreConflict,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_is_a_plan_and_restore_requires_unchanged_temporary_value() {
        let mut transition = TemporaryTransition::plan("display.mode", "original", "temporary");
        assert_eq!(transition.state, TransitionState::Planned);
        assert_eq!(transition.record_applied("temporary"), Ok(()));
        assert_eq!(transition.plan_restore("temporary"), Ok("original"));
        assert_eq!(transition.record_restored("original"), Ok(()));
        assert_eq!(transition.state, TransitionState::Restored);
    }

    #[test]
    fn concurrent_change_prevents_overwriting_during_restore() {
        let mut transition = TemporaryTransition::plan("setting", "before", "temporary");
        transition
            .record_applied("temporary")
            .expect("record the observed temporary value");
        assert_eq!(
            transition.plan_restore("changed-by-user"),
            Err(TransitionError::RestoreConflict)
        );
        assert_eq!(transition.state, TransitionState::Conflict);
    }

    #[test]
    fn service_defaults_to_process_observation_only() {
        assert_eq!(
            OperationMode::default(),
            OperationMode::ProcessObservationOnly
        );
    }

    #[test]
    fn mismatched_apply_marks_conflict_and_cannot_be_restored() {
        let mut transition = TemporaryTransition::plan("setting", "before", "temporary");
        assert_eq!(
            transition.record_applied("external-change"),
            Err(TransitionError::UnexpectedObservedValue)
        );
        assert_eq!(transition.state, TransitionState::Conflict);
        assert_eq!(
            transition.plan_restore("temporary"),
            Err(TransitionError::InvalidState)
        );
    }

    #[test]
    fn restore_confirmation_must_match_original_snapshot() {
        let mut transition = TemporaryTransition::plan("setting", "before", "temporary");
        transition.record_applied("temporary").unwrap();
        transition.plan_restore("temporary").unwrap();
        assert_eq!(
            transition.record_restored("external-change"),
            Err(TransitionError::RestoreConflict)
        );
        assert_eq!(transition.state, TransitionState::Conflict);
    }

    #[test]
    fn invalid_transition_order_does_not_change_state() {
        let mut transition = TemporaryTransition::plan("setting", "before", "temporary");
        assert_eq!(
            transition.record_restored("before"),
            Err(TransitionError::InvalidState)
        );
        assert_eq!(transition.state, TransitionState::Planned);
        transition.record_applied("temporary").unwrap();
        assert_eq!(
            transition.record_applied("temporary"),
            Err(TransitionError::InvalidState)
        );
        assert_eq!(transition.state, TransitionState::Applied);
    }

}
