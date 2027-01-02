use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionIntent {
    pub transaction_id: String,
    pub description: String,
    pub created_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingSnapshot {
    pub setting_id: String,
    pub original_value: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransactionState {
    Intent,
    Snapshotted,
    Cancelled,
    Verified,
    Committed,
    RollbackRequired,
    RolledBack,
    Failed,
}

impl TransactionState {
    pub fn is_pending(self) -> bool {
        !matches!(self, Self::Committed | Self::RolledBack | Self::Cancelled)
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Snapshotted, Self::Cancelled)
                | (Self::Intent, Self::Cancelled)
                | (Self::Intent, Self::Snapshotted)
                | (Self::Intent, Self::RollbackRequired)
                | (Self::Intent, Self::Failed)
                | (Self::Snapshotted, Self::Verified)
                | (Self::Snapshotted, Self::RollbackRequired)
                | (Self::Snapshotted, Self::Failed)
                | (Self::Verified, Self::Committed)
                | (Self::Verified, Self::RollbackRequired)
                | (Self::Verified, Self::Failed)
                | (Self::Committed, Self::RollbackRequired)
                | (Self::RollbackRequired, Self::RolledBack)
                | (Self::RollbackRequired, Self::Failed)
                | (Self::Failed, Self::RollbackRequired)
        )
    }

    pub fn as_db_value(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Intent => "intent",
            Self::Snapshotted => "snapshotted",
            Self::Verified => "verified",
            Self::Committed => "committed",
            Self::RollbackRequired => "rollback_required",
            Self::RolledBack => "rolled_back",
            Self::Failed => "failed",
        }
    }

    pub fn from_db_value(value: &str) -> Result<Self, TransactionStateError> {
        match value {
            "cancelled" => Ok(Self::Cancelled),
            "intent" => Ok(Self::Intent),
            "snapshotted" => Ok(Self::Snapshotted),
            "verified" => Ok(Self::Verified),
            "committed" => Ok(Self::Committed),
            "rollback_required" => Ok(Self::RollbackRequired),
            "rolled_back" => Ok(Self::RolledBack),
            "failed" => Ok(Self::Failed),
            _ => Err(TransactionStateError::Unknown(value.to_owned())),
        }
    }

    pub fn transition_to(self, next: Self) -> Result<Self, TransactionStateError> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(TransactionStateError::InvalidTransition {
                from: self,
                to: next,
            })
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TransactionStateError {
    #[error("invalid transaction state transition from {from:?} to {to:?}")]
    InvalidTransition {
        from: TransactionState,
        to: TransactionState,
    },
    #[error("unknown persisted transaction state: {0}")]
    Unknown(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transaction_requires_snapshot_and_verification_before_commit() {
        assert!(
            TransactionState::Intent
                .transition_to(TransactionState::Committed)
                .is_err()
        );
        assert_eq!(
            TransactionState::Intent
                .transition_to(TransactionState::Snapshotted)
                .expect("snapshot transition is valid")
                .transition_to(TransactionState::Verified)
                .expect("verification transition is valid")
                .transition_to(TransactionState::Committed)
                .expect("commit transition is valid"),
            TransactionState::Committed
        );
    }

    #[test]
    fn failed_transactions_remain_recoverable() {
        assert!(TransactionState::Failed.is_pending());
        assert!(
            TransactionState::Failed
                .transition_to(TransactionState::RollbackRequired)
                .is_ok()
        );
        assert!(!TransactionState::RolledBack.is_pending());
    }
}
