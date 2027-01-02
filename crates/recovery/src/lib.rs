pub mod epp;
use winopt_storage::{Storage, StorageError, TransactionRecord};

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryReport {
    pub pending_transactions: Vec<TransactionRecord>,
    pub closable_intents: std::collections::BTreeSet<String>,
    pub blocked_by_newer: std::collections::BTreeMap<String, String>,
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
        blocked_by_newer: Default::default(),
    };
    if storage.has_recovery_tables()? {
        for record in &report.pending_transactions {
            let id = &record.intent.transaction_id;
            if record.state == winopt_rollback::TransactionState::Intent {
                if storage.can_cancel_empty_intent(id)? {
                    report.closable_intents.insert(id.clone());
                }
            } else if restore::reviewable(record) {
                match storage.check_restore_order(record) {
                    Ok(()) => {
                        report.reviewable_restores.insert(id.clone());
                    }
                    Err(StorageError::NewerChange(other)) => {
                        report.blocked_by_newer.insert(id.clone(), other);
                    }
                    Err(StorageError::IncompleteHistory) => {}
                    Err(e) => return Err(e.into()),
                }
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
    fn block_overlapping_cpu_changes_in_both_orders() {
        use serde_json::json;
        let one = (winopt_power::epp::KEY, json!(33), json!(15));
        let pair = (winopt_power::boost::KEY, json!([33, 2]), json!([25, 1]));
        let classes = (
            winopt_power::epp::CLASS_KEY,
            json!([33, 25]),
            json!([33, 15]),
        );
        let combined = (
            winopt_power::epp::CLASS_KEY,
            json!([33, 25, 2]),
            json!([15, 15, 1]),
        );
        let formats = [&one, &pair, &classes, &combined];
        for (first, second) in formats
            .into_iter()
            .flat_map(|first| formats.map(|second| (first, second)))
        {
            let mut db = Storage::open_in_memory().unwrap();
            for (id, (key, old, new)) in [("older", first), ("later", second)] {
                db.create_change(
                    &TransactionIntent {
                        transaction_id: id.into(),
                        description: "profile".into(),
                        created_at_unix_ms: 1,
                    },
                    key,
                    old,
                    new,
                )
                .unwrap();
            }
            let report = detect_pending(&db).unwrap();
            assert_eq!(report.blocked_by_newer["older"], "later");
            assert!(report.reviewable_restores.contains("later"));
            let record = db.get_transaction("older").unwrap().unwrap();
            assert!(matches!(
                db.begin_saved_restore(&record, 2),
                Err(StorageError::NewerChange(_))
            ));
        }
    }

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
        storage
            .create_intent(&TransactionIntent {
                transaction_id: "later".into(),
                description: "same setting".into(),
                created_at_unix_ms: 3,
            })
            .unwrap();
        let op = &record.operations[0];
        storage
            .prepare_change(
                "later",
                &op.setting_id,
                &op.original_value,
                &op.proposed_value,
                4,
            )
            .unwrap();
        let report = detect_pending(&storage).unwrap();
        assert!(report.reviewable_restores.contains("later"));
        assert!(!report.reviewable_restores.contains("unfinished"));
        assert_eq!(report.blocked_by_newer["unfinished"], "later");
        let unchanged = storage.get_transaction("unfinished").unwrap().unwrap();
        assert!(matches!(
            storage.begin_saved_restore(&unchanged, 5),
            Err(StorageError::NewerChange(_))
        ));
    }
}

pub mod restore;
pub mod writer;
