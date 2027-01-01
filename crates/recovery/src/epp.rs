//! A temporary AC-only trial. The caller owns the WinOpt writer lock.
use super::restore::{RestoreError, finish_log};
use serde_json::{Value, json};
use winopt_power::epp::KEY;
use winopt_storage::{SettingOperationInput, Storage};

pub(super) trait Provider {
    fn read(&mut self) -> Result<u8, RestoreError>;
    fn write(&mut self, value: u8) -> Result<(), RestoreError>;
}
pub(super) struct Windows;
impl Provider for Windows {
    fn read(&mut self) -> Result<u8, RestoreError> {
        Ok(winopt_power::epp::read()?)
    }
    fn write(&mut self, value: u8) -> Result<(), RestoreError> {
        Ok(winopt_power::epp::write(value)?)
    }
}

pub(super) fn values(old: &Value, new: &Value) -> Result<(u8, u8), RestoreError> {
    match (old.as_u64(), new.as_u64()) {
        (Some(a), Some(b)) if a <= 100 && b <= 100 && a != b => Ok((a as u8, b as u8)),
        _ => Err(RestoreError::Invalid),
    }
}

pub(super) fn restore(
    old: &Value,
    new: &Value,
    provider: &mut impl Provider,
) -> Result<Value, RestoreError> {
    let (a, b) = values(old, new)?;
    for _ in 0..2 {
        let current = provider.read()?;
        if current == a {
            return Ok(json!(a));
        }
        if current != b {
            return Err(RestoreError::Conflict);
        }
    }
    provider.write(a)?;
    if provider.read()? != a {
        return Err(RestoreError::Unverified);
    }
    Ok(json!(a))
}

pub struct Trial<'a> {
    pub id: &'a str,
    pub original: u8,
    pub proposed: u8,
    pub started_ms: u64,
}

impl Trial<'_> {
    pub fn run(
        &self,
        db: &mut Storage,
        allowed: impl Fn() -> bool,
        hold: impl FnOnce(),
        now: impl Fn() -> u64,
    ) -> Result<(), RestoreError> {
        self.execute(db, &mut Windows, allowed, hold, now)
    }
    fn execute(
        &self,
        db: &mut Storage,
        provider: &mut impl Provider,
        allowed: impl Fn() -> bool,
        hold: impl FnOnce(),
        now: impl Fn() -> u64,
    ) -> Result<(), RestoreError> {
        let id = self.id;
        let old = json!(self.original);
        let new = json!(self.proposed);
        values(&old, &new)?;
        if !allowed() || provider.read()? != self.original {
            return Err(RestoreError::Conflict);
        }
        db.create_change(
            &winopt_rollback::TransactionIntent {
                transaction_id: id.into(),
                created_at_unix_ms: self.started_ms,
                description: format!(
                    "Temporary Balanced AC processor EPP {} to {}",
                    self.original, self.proposed
                ),
            },
            KEY,
            &old,
            &new,
        )?;
        let check = provider.read();
        if !matches!(check,Ok(n) if n==self.original) || !allowed() {
            db.cancel_before_write(id, now())?;
            check?;
            return Err(RestoreError::Conflict);
        }
        let result = (|| -> Result<std::thread::Result<()>, RestoreError> {
            provider.write(self.proposed)?;
            if provider.read()? != self.proposed {
                return Err(RestoreError::Unverified);
            }
            db.record_setting_operation(
                id,
                SettingOperationInput {
                    setting_id: KEY,
                    original_value: &old,
                    proposed_value: &new,
                    applied_value: Some(&new),
                    status: "applied_verified",
                    recorded_at_unix_ms: now(),
                },
            )?;
            db.mark_verified(id, now())?;
            if !allowed() {
                return Err(RestoreError::Conflict);
            }
            // Isolate only the callback. Never resume the study after a panic.
            Ok(std::panic::catch_unwind(std::panic::AssertUnwindSafe(hold)))
        })();
        // Keep the original in memory even if the operation log failed.
        let errors = db
            .require_rollback(id, now())
            .err()
            .map(|e| e.to_string())
            .into_iter()
            .collect();
        let recovered = restore(&old, &new, provider);
        finish_log(db, id, KEY, (&old, &new), now(), errors, recovered)?;
        if let Err(payload) = result? {
            std::panic::resume_unwind(payload);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winopt_rollback::TransactionState;
    struct Fake {
        value: u8,
        writes: Vec<u8>,
        fail_first: bool,
    }
    impl Provider for Fake {
        fn read(&mut self) -> Result<u8, RestoreError> {
            Ok(self.value)
        }
        fn write(&mut self, value: u8) -> Result<(), RestoreError> {
            self.value = value;
            self.writes.push(value);
            if self.fail_first && self.writes.len() == 1 {
                return Err(RestoreError::Unverified);
            }
            Ok(())
        }
    }
    #[test]
    fn recorder_panic_propagates_after_verified_rollback() {
        let mut db = Storage::open_in_memory().unwrap();
        let mut fake = Fake {
            value: 40,
            writes: vec![],
            fail_first: false,
        };
        let trial = Trial {
            id: "panic",
            original: 40,
            proposed: 20,
            started_ms: 1,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            trial.execute(
                &mut db,
                &mut fake,
                || true,
                || panic!("recorder interrupted"),
                || 2,
            )
        }));
        let payload = result.unwrap_err();
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"recorder interrupted")
        );
        assert_eq!(fake.writes, [20, 40]);
        assert_eq!(
            db.get_transaction("panic").unwrap().unwrap().state,
            TransactionState::RolledBack
        );
    }

    #[test]
    fn restores_even_if_the_write_reports_failure_after_changing_the_value() {
        for fail_first in [false, true] {
            let mut db = Storage::open_in_memory().unwrap();
            let mut fake = Fake {
                value: 33,
                writes: vec![],
                fail_first,
            };
            let t = Trial {
                id: "trial",
                original: 33,
                proposed: 10,
                started_ms: 1,
            };
            let r = t.execute(&mut db, &mut fake, || true, || assert!(!fail_first), || 2);
            assert_eq!(r.is_err(), fail_first);
            assert_eq!(fake.writes, [10, 33]);
            assert_eq!(
                db.get_transaction("trial").unwrap().unwrap().state,
                TransactionState::RolledBack
            );
        }
    }
    #[test]
    fn history_failures_after_write_do_not_skip_or_repeat_compensation() {
        // Force timestamp conversion to fail at each persistence boundary in turn.
        for fail_at in 1..=4 {
            let mut db = Storage::open_in_memory().unwrap();
            let mut fake = Fake {
                value: 33,
                writes: vec![],
                fail_first: false,
            };
            let t = Trial {
                id: "trial",
                original: 33,
                proposed: 10,
                started_ms: 1,
            };
            let clock = std::cell::Cell::new(0);
            let result = t.execute(
                &mut db,
                &mut fake,
                || true,
                || assert!(fail_at > 2),
                || {
                    clock.set(clock.get() + 1);
                    if clock.get() == fail_at { u64::MAX } else { 2 }
                },
            );
            assert!(result.is_err());
            assert_eq!(fake.writes, [10, 33]);
            let record = db.get_transaction("trial").unwrap().unwrap();
            assert_eq!(record.snapshots[0].original_value, json!(33));
            if fail_at <= 2 {
                assert_eq!(record.state, TransactionState::RolledBack);
            } else {
                assert_eq!(db.pending_transactions().unwrap(), [record]);
            }
        }
    }

    #[test]
    fn failed_restore_or_external_change_keeps_snapshot_without_retry() {
        struct Fault {
            writes: Vec<u8>,
            external: bool,
            reads: usize,
        }
        impl Provider for Fault {
            fn read(&mut self) -> Result<u8, RestoreError> {
                self.reads += 1;
                // Simulate an external change between the two pre-restore checks.
                if self.external && self.reads == 5 {
                    return Ok(73);
                }
                Ok(self.writes.last().copied().unwrap_or(40))
            }
            fn write(&mut self, value: u8) -> Result<(), RestoreError> {
                self.writes.push(value);
                if value == 40 {
                    return Err(RestoreError::Unverified);
                }
                Ok(())
            }
        }
        for external in [false, true] {
            let mut db = Storage::open_in_memory().unwrap();
            let mut provider = Fault {
                writes: vec![],
                external,
                reads: 0,
            };
            let trial = Trial {
                id: "interrupted",
                original: 40,
                proposed: 15,
                started_ms: 1,
            };
            let result = trial.execute(&mut db, &mut provider, || true, || {}, || 2);
            if external {
                assert!(matches!(result, Err(RestoreError::Conflict)));
                assert_eq!(provider.writes, [15]);
            } else {
                assert!(matches!(result, Err(RestoreError::Unverified)));
                assert_eq!(provider.writes, [15, 40]);
            }
            let pending = db.pending_transactions().unwrap();
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].state, TransactionState::Failed);
            assert_eq!(pending[0].snapshots[0].original_value, json!(40));
            assert_eq!(
                pending[0].operations[0].status,
                if external {
                    "restore_conflict"
                } else {
                    "rollback_failed"
                }
            );
        }
    }

    #[test]
    fn read_failure_at_each_boundary_of_energy_saving_session() {
        struct Fault {
            inner: Fake,
            reads: u8,
            fail_at: u8,
        }
        impl Provider for Fault {
            fn read(&mut self) -> Result<u8, RestoreError> {
                self.reads += 1;
                if self.reads == self.fail_at {
                    Err(RestoreError::Unverified)
                } else {
                    self.inner.read()
                }
            }
            fn write(&mut self, value: u8) -> Result<(), RestoreError> {
                self.inner.write(value)
            }
        }
        // Original, pre-write guard, readback, both rollback guards, final readback.
        for fail_at in 1..=6 {
            let mut db = Storage::open_in_memory().unwrap();
            let mut provider = Fault {
                inner: Fake {
                    value: 33,
                    writes: vec![],
                    fail_first: false,
                },
                reads: 0,
                fail_at,
            };
            let t = Trial {
                id: "saving",
                original: 33,
                proposed: 80,
                started_ms: 1,
            };
            let outcome = t.execute(
                &mut db,
                &mut provider,
                || true,
                || assert!(fail_at >= 4),
                || 2,
            );
            assert!(outcome.is_err());
            let expected: &[u8] = match fail_at {
                1 | 2 => &[],
                4 | 5 => &[80],
                _ => &[80, 33],
            };
            assert_eq!(provider.inner.writes, expected);
            let pending = db.pending_transactions().unwrap();
            if fail_at >= 4 {
                assert_eq!(pending.len(), 1);
                assert_eq!(pending[0].snapshots[0].original_value, json!(33));
                assert_eq!(pending[0].state, TransactionState::Failed);
            } else {
                assert!(pending.is_empty());
            }
        }
    }

    #[test]
    fn stale_journal_cannot_undo_a_different_profiles_change() {
        // Simulate two interrupted runs in different journals against the same AC setting.
        fn interrupted(old: u8, new: u8) -> Storage {
            let mut db = Storage::open_in_memory().unwrap();
            let old = json!(old);
            let new = json!(new);
            db.create_change(
                &winopt_rollback::TransactionIntent {
                    transaction_id: "session".into(),
                    created_at_unix_ms: 1,
                    description: "CPU profile".into(),
                },
                KEY,
                &old,
                &new,
            )
            .unwrap();
            db.record_setting_operation(
                "session",
                SettingOperationInput {
                    setting_id: KEY,
                    original_value: &old,
                    proposed_value: &new,
                    applied_value: Some(&new),
                    status: "applied_verified",
                    recorded_at_unix_ms: 2,
                },
            )
            .unwrap();
            db.mark_verified("session", 2).unwrap();
            db
        }
        fn recover(db: &mut Storage, provider: &mut Fake) -> Result<Value, RestoreError> {
            let record = db.get_transaction("session")?.unwrap();
            db.begin_saved_restore(&record, 3)?;
            let op = &record.operations[0];
            let values = (&op.original_value, &op.proposed_value);
            finish_log(
                db,
                "session",
                KEY,
                values,
                4,
                vec![],
                restore(values.0, values.1, provider),
            )
        }
        let mut earlier = interrupted(40, 15);
        let mut later = interrupted(15, 80);
        let mut provider = Fake {
            value: 80,
            writes: vec![],
            fail_first: false,
        };
        assert!(matches!(
            recover(&mut earlier, &mut provider),
            Err(RestoreError::Conflict)
        ));
        assert!(provider.writes.is_empty());
        assert_eq!(recover(&mut later, &mut provider).unwrap(), json!(15));
        assert_eq!(provider.writes, [15]);
        assert!(later.pending_transactions().unwrap().is_empty());
        let unresolved = earlier.pending_transactions().unwrap();
        assert_eq!(unresolved.len(), 1);
        assert_eq!(unresolved[0].operations[0].status, "restore_conflict");
        assert_eq!(unresolved[0].snapshots[0].original_value, json!(40));
    }

    #[test]
    fn abrupt_exit_preserves_reviewable_trial() {
        use std::{env, fs, process};
        const CHILD: &str = "WINOPT_TEST_ABRUPT_EPP";
        if let Some(dir) = env::var_os(CHILD) {
            let path = std::path::PathBuf::from(dir).join("trial.db");
            let mut db = Storage::open(path).unwrap();
            let mut fake = Fake {
                value: 40,
                writes: vec![],
                fail_first: false,
            };
            let trial = Trial {
                id: "interrupted",
                original: 40,
                proposed: 15,
                started_ms: 1,
            };
            // Terminate with the transaction active, without unwinding or closing SQLite.
            trial
                .execute(&mut db, &mut fake, || true, || process::exit(42), || 2)
                .unwrap();
            panic!("trial returned before exit");
        }
        let dir = env::temp_dir().join(format!("winopt-epp-exit-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let status = process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "epp::tests::abrupt_exit_preserves_reviewable_trial",
            ])
            .env(CHILD, &dir)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(42));
        let path = dir.join("trial.db");
        let report = crate::detect_pending(&Storage::open_read_only(&path).unwrap()).unwrap();
        assert!(report.reviewable_restores.contains("interrupted"));
        assert!(report.closable_intents.is_empty());
        let record = &report.pending_transactions[0];
        assert_eq!(record.state, TransactionState::Verified);
        let op = &record.operations[0];
        assert_eq!(op.original_value, json!(40));
        assert_eq!(op.proposed_value, json!(15));
        let mut db = Storage::open_for_restore(&path).unwrap();
        db.begin_saved_restore(record, 3).unwrap();
        let mut fake = Fake {
            value: 15,
            writes: vec![],
            fail_first: false,
        };
        let result = restore(&op.original_value, &op.proposed_value, &mut fake);
        finish_log(
            &mut db,
            "interrupted",
            KEY,
            (&op.original_value, &op.proposed_value),
            4,
            vec![],
            result,
        )
        .unwrap();
        assert_eq!(fake.writes, [40]);
        assert!(db.pending_transactions().unwrap().is_empty());
        assert!(db.begin_saved_restore(record, 5).is_err());
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lost_approval_after_preparation_cancels_without_a_write() {
        let mut db = Storage::open_in_memory().unwrap();
        let mut fake = Fake {
            value: 33,
            writes: vec![],
            fail_first: false,
        };
        let t = Trial {
            id: "trial",
            original: 33,
            proposed: 10,
            started_ms: 1,
        };
        let allowed = std::cell::Cell::new(true);
        assert!(
            t.execute(
                &mut db,
                &mut fake,
                || allowed.replace(false),
                || panic!("trial must not start"),
                || 2
            )
            .is_err()
        );
        assert!(fake.writes.is_empty());
        assert_eq!(
            db.get_transaction("trial").unwrap().unwrap().state,
            TransactionState::Cancelled
        );
    }

    #[test]
    fn rejects_invalid_data_and_preserves_a_third_value() {
        let mut fake = Fake {
            value: 50,
            writes: vec![],
            fail_first: false,
        };
        assert!(matches!(
            restore(&json!(33), &json!(10), &mut fake),
            Err(RestoreError::Conflict)
        ));
        assert!(values(&json!(101), &json!(0)).is_err());
        assert!(values(&json!(10), &json!(10)).is_err());
        assert!(fake.writes.is_empty());
    }
}
