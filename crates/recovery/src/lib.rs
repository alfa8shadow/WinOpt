use winopt_storage::{Storage, StorageError, TransactionRecord};

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryReport {
    pub pending_transactions: Vec<TransactionRecord>,
}

impl RecoveryReport {
    pub fn has_pending_transactions(&self) -> bool {
        !self.pending_transactions.is_empty()
    }
}

pub fn detect_pending(storage: &Storage) -> Result<RecoveryReport, RecoveryError> {
    Ok(RecoveryReport {
        pending_transactions: storage.pending_transactions()?,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    #[error("failed to inspect transaction storage: {0}")]
    Storage(#[from] StorageError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use winopt_rollback::TransactionIntent;

    #[test]
    fn detects_unfinished_transactions_without_executing_recovery() {
        let mut storage = Storage::open_in_memory().expect("storage should initialize");
        storage
            .create_intent(&TransactionIntent {
                transaction_id: "unfinished".to_owned(),
                description: "Pending recovery detection test".to_owned(),
                created_at_unix_ms: 1,
            })
            .expect("intent should persist");
        let report = detect_pending(&storage).expect("pending scan should succeed");
        assert!(report.has_pending_transactions());
        assert_eq!(report.pending_transactions.len(), 1);
    }
}

pub mod restore;
pub mod writer;
