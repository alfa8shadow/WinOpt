use winopt_storage::{Storage, StorageError, TransactionRecord};

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryReport {
    pub pending_transactions: Vec<TransactionRecord>,
    pub closable_intents: std::collections::BTreeSet<String>,
    pub reviewable_restores: std::collections::BTreeSet<String>,
}

impl RecoveryReport {
    pub fn has_pending_transactions(&self) -> bool {
        !self.pending_transactions.is_empty()
    }
}

pub fn detect_pending(storage: &Storage) -> Result<RecoveryReport, RecoveryError> {
    let mut report = RecoveryReport {
        pending_transactions: storage.pending_transactions()?,
        closable_intents: Default::default(),
        reviewable_restores: Default::default(),
    };
    if storage.has_recovery_tables()? {
        for record in &report.pending_transactions {
            let id = &record.intent.transaction_id;
            if record.state == winopt_rollback::TransactionState::Intent {
                if storage.can_cancel_empty_intent(id)? {
                    report.closable_intents.insert(id.clone());
                }
            } else if restore::reviewable(record) {
                report.reviewable_restores.insert(id.clone());
            }
        }
    }
    Ok(report)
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
        assert!(report.closable_intents.contains("unfinished"));
        assert!(report.reviewable_restores.is_empty());
        storage
            .prepare_change(
                "unfinished",
                "power.active_scheme",
                &serde_json::json!("381b4222-f694-41f0-9685-ff5bb260df2e"),
                &serde_json::json!("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"),
                2,
            )
            .unwrap();
        let report = detect_pending(&storage).unwrap();
        assert!(report.closable_intents.is_empty());
        assert!(report.reviewable_restores.contains("unfinished"));
        let mut record = report.pending_transactions[0].clone();
        record.snapshots.push(record.snapshots[0].clone());
        assert!(!restore::reviewable(&record));
        record.snapshots.pop();
        record.snapshots[0].original_value = serde_json::Value::Null;
        assert!(!restore::reviewable(&record));
    }
}

pub mod restore;
pub mod writer;
