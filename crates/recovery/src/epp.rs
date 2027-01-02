//! A temporary AC-only trial. The caller owns the WinOpt writer lock.
use super::restore::{RestoreError, finish_log};
use serde_json::{Value, json};
use winopt_power::{boost, epp::KEY};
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
    restore_setting(provider, a, b)?;
    Ok(json!(a))
}

fn restore_setting(provider: &mut dyn Provider, a: u8, b: u8) -> Result<(), RestoreError> {
    for _ in 0..2 {
        let current = provider.read()?;
        if current == a {
            return Ok(());
        }
        if current != b {
            return Err(RestoreError::Conflict);
        }
    }
    provider.write(a)?;
    if provider.read()? != a {
        return Err(RestoreError::Unverified);
    }
    Ok(())
}

pub(super) struct Boost;
impl Provider for Boost {
    fn read(&mut self) -> Result<u8, RestoreError> {
        Ok(boost::read()?)
    }
    fn write(&mut self, value: u8) -> Result<(), RestoreError> {
        Ok(boost::write(value)?)
    }
}

pub(super) fn pair_values(old: &Value, new: &Value) -> Result<([u8; 2], [u8; 2]), RestoreError> {
    let parse =
        |v: &Value| serde_json::from_value::<[u8; 2]>(v.clone()).map_err(|_| RestoreError::Invalid);
    let a = parse(old)?;
    let b = parse(new)?;
    if a == b || a[0] > 100 || b[0] > 100 || a[1] > 6 || b[1] > 2 {
        return Err(RestoreError::Invalid);
    }
    Ok((a, b))
}

pub(super) struct Class1;
impl Provider for Class1 {
    fn read(&mut self) -> Result<u8, RestoreError> {
        Ok(winopt_power::epp::read_class1()?)
    }
    fn write(&mut self, value: u8) -> Result<(), RestoreError> {
        Ok(winopt_power::epp::write_class1(value)?)
    }
}

/// The separate key prevents confusing [EPP,EPP1] with legacy [EPP,Boost].
pub(super) fn class_values(old: &Value, new: &Value) -> Result<(Vec<u8>, Vec<u8>), RestoreError> {
    let parse =
        |v: &Value| serde_json::from_value::<Vec<u8>>(v.clone()).map_err(|_| RestoreError::Invalid);
    let a = parse(old)?;
    let b = parse(new)?;
    if a == b
        || !(2..=3).contains(&a.len())
        || a.len() != b.len()
        || a[..2].iter().chain(&b[..2]).any(|&v| v > 100)
        || a.get(2).is_some_and(|&n| n > 6)
        || b.get(2).is_some_and(|&n| n > 2)
    {
        return Err(RestoreError::Invalid);
    }
    Ok((a, b))
}

struct Change<'a> {
    provider: &'a mut dyn Provider,
    old: u8,
    new: u8,
    attempted: bool,
}

impl<'a> Change<'a> {
    fn planned(provider: &'a mut dyn Provider, old: u8, new: u8) -> Self {
        Self {
            provider,
            old,
            new,
            attempted: false,
        }
    }
    fn restore(&mut self) -> Result<(), RestoreError> {
        if self.attempted {
            restore_setting(self.provider, self.old, self.new)
        } else if self.provider.read()? == self.old {
            Ok(())
        } else {
            // A concurrent edit can even match the proposed value. Never
            // compensate a write we know was not attempted.
            Err(RestoreError::Conflict)
        }
    }
}

fn compensate(old: &Value, changes: &mut [Change<'_>]) -> Result<Value, RestoreError> {
    // Isolate failures: a conflict on one setting must not strand the others.
    let mut result = Ok(());
    for change in changes.iter_mut().rev() {
        let restored = change.restore();
        result = result.and(restored);
    }
    result?;
    // The first item was checked last. Re-read all earlier restorations
    // because reactivating a scheme can affect sibling settings.
    for change in changes.iter_mut().skip(1) {
        if change.provider.read()? != change.old {
            return Err(RestoreError::Conflict);
        }
    }
    Ok(old.clone())
}

pub(super) fn restore_pair(
    old: &Value,
    new: &Value,
    epp: &mut dyn Provider,
    boost: &mut dyn Provider,
    boost_attempted: bool,
) -> Result<Value, RestoreError> {
    let (a, b) = pair_values(old, new)?;
    let mut changes = [
        Change::planned(epp, a[0], b[0]),
        Change::planned(boost, a[1], b[1]),
    ];
    changes[0].attempted = true;
    changes[1].attempted = boost_attempted;
    compensate(old, &mut changes)
}

pub(super) fn restore_classes(
    old: &Value,
    new: &Value,
    epp: &mut dyn Provider,
    class1: &mut dyn Provider,
    boost: &mut dyn Provider,
) -> Result<Value, RestoreError> {
    let (a, b) = class_values(old, new)?;
    let mut changes = vec![
        Change::planned(epp, a[0], b[0]),
        Change::planned(class1, a[1], b[1]),
    ];
    if a.len() == 3 {
        changes.push(Change::planned(boost, a[2], b[2]));
    }
    // A saved journal may have been interrupted at any write boundary.
    for step in &mut changes {
        step.attempted = step.old != step.new;
    }
    compensate(old, &mut changes)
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
        self.execute_profile(db, provider, allowed, hold, now, None)
    }

    /// The caller must own the same writer lock as for a single EPP trial.
    /// Both original values are durably prepared before either can change.
    pub fn run_with_boost(
        &self,
        db: &mut Storage,
        allowed: impl Fn() -> bool,
        hold: impl FnOnce(),
        now: impl Fn() -> u64,
        boost: Option<(u8, u8)>,
    ) -> Result<(), RestoreError> {
        match boost {
            None => self.run(db, allowed, hold, now),
            Some((a, b)) => self.execute_profile(
                db,
                &mut Windows,
                allowed,
                hold,
                now,
                Some((a, b, &mut Boost)),
            ),
        }
    }

    /// Use the caller-approved original and target for each efficiency class.
    /// No implicit expansion of a legacy approval or trial.
    pub fn run_with_classes(
        &self,
        db: &mut Storage,
        allowed: impl Fn() -> bool,
        hold: impl FnOnce(),
        now: impl Fn() -> u64,
        boost: Option<(u8, u8)>,
        class1: Option<(u8, u8)>,
    ) -> Result<(), RestoreError> {
        let Some((old, new)) = class1 else {
            return self.run_with_boost(db, allowed, hold, now, boost);
        };
        let mut base = Windows;
        let mut second = Class1;
        let mut turbo = Boost;
        let mut changes = vec![
            Change::planned(&mut base, self.original, self.proposed),
            Change::planned(&mut second, old, new),
        ];
        if let Some((a, b)) = boost {
            changes.push(Change::planned(&mut turbo, a, b));
        }
        self.execute_plan(
            db,
            allowed,
            hold,
            now,
            winopt_power::epp::CLASS_KEY,
            &mut changes,
        )
    }

    fn execute_profile(
        &self,
        db: &mut Storage,
        provider: &mut impl Provider,
        allowed: impl Fn() -> bool,
        hold: impl FnOnce(),
        now: impl Fn() -> u64,
        boost: Option<(u8, u8, &mut dyn Provider)>,
    ) -> Result<(), RestoreError> {
        let base = Change::planned(provider, self.original, self.proposed);
        if let Some((a, b, p)) = boost {
            self.execute_plan(
                db,
                allowed,
                hold,
                now,
                boost::KEY,
                &mut [base, Change::planned(p, a, b)],
            )
        } else {
            self.execute_plan(db, allowed, hold, now, KEY, &mut [base])
        }
    }

    fn execute_plan(
        &self,
        db: &mut Storage,
        allowed: impl Fn() -> bool,
        hold: impl FnOnce(),
        now: impl Fn() -> u64,
        key: &str,
        changes: &mut [Change<'_>],
    ) -> Result<(), RestoreError> {
        let id = self.id;
        let (old, new, name) = if key == KEY {
            let old = json!(self.original);
            let new = json!(self.proposed);
            values(&old, &new)?;
            (old, new, "EPP")
        } else {
            let old = json!(changes.iter().map(|c| c.old).collect::<Vec<_>>());
            let new = json!(changes.iter().map(|c| c.new).collect::<Vec<_>>());
            if key == boost::KEY {
                pair_values(&old, &new)?;
                (old, new, "[EPP, Boost]")
            } else {
                class_values(&old, &new)?;
                (
                    old,
                    new,
                    if changes.len() == 3 {
                        "[EPP, EPP1, Boost]"
                    } else {
                        "[EPP, EPP1]"
                    },
                )
            }
        };
        let mut unchanged = || -> Result<bool, RestoreError> {
            for step in changes.iter_mut().rev() {
                if step.provider.read()? != step.old {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        if !allowed() || !unchanged()? {
            return Err(RestoreError::Conflict);
        }
        db.create_change(
            &winopt_rollback::TransactionIntent {
                transaction_id: id.into(),
                created_at_unix_ms: self.started_ms,
                description: format!("Temporary Balanced AC processor {name} {old} to {new}"),
            },
            key,
            &old,
            &new,
        )?;
        let check = unchanged();
        if !matches!(check, Ok(true)) || !allowed() {
            db.cancel_before_write(id, now())?;
            check?;
            return Err(RestoreError::Conflict);
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || -> Result<(), RestoreError> {
                for (index, step) in changes.iter_mut().enumerate() {
                    if index != 0 && (step.provider.read()? != step.old || !allowed()) {
                        return Err(RestoreError::Conflict);
                    }
                    if step.old != step.new {
                        step.attempted = true;
                        step.provider.write(step.new)?;
                    }
                    if step.provider.read()? != step.new {
                        return Err(RestoreError::Unverified);
                    }
                }
                // Verify earlier writes again before publishing the joint result.
                for step in changes.iter_mut().rev().skip(1) {
                    if step.provider.read()? != step.new {
                        return Err(RestoreError::Unverified);
                    }
                }
                db.record_setting_operation(
                    id,
                    SettingOperationInput {
                        setting_id: key,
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
                hold();
                Ok(())
            },
        ));
        let errors = db
            .require_rollback(id, now())
            .err()
            .map(|e| e.to_string())
            .into_iter()
            .collect();
        let recovered = compensate(&old, changes);
        finish_log(db, id, key, (&old, &new), now(), errors, recovered)?;
        match result {
            Ok(outcome) => outcome,
            Err(payload) => std::panic::resume_unwind(payload),
        }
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

    fn fake(value: u8, fail_first: bool) -> Fake {
        Fake {
            value,
            writes: vec![],
            fail_first,
        }
    }

    #[test]
    fn dual_class_snapshot_precedes_all_writes_and_compensates_partial_application() {
        for failure in [None, Some(0), Some(1), Some(2)] {
            let mut db = Storage::open_in_memory().unwrap();
            let mut base = fake(40, failure == Some(0));
            let mut second = fake(33, failure == Some(1));
            let mut boost = fake(6, failure == Some(2));
            let trial = Trial {
                id: "classes",
                original: 40,
                proposed: 60,
                started_ms: 1,
            };
            let result = trial.execute_plan(
                &mut db,
                || true,
                || assert!(failure.is_none()),
                || 2,
                winopt_power::epp::CLASS_KEY,
                &mut [
                    Change::planned(&mut base, 40, 60),
                    Change::planned(&mut second, 33, 15),
                    Change::planned(&mut boost, 6, 1),
                ],
            );
            assert_eq!(result.is_err(), failure.is_some());
            assert_eq!(base.writes, [60, 40]);
            assert_eq!(second.writes.is_empty(), failure == Some(0));
            assert_eq!(boost.writes.is_empty(), matches!(failure, Some(0 | 1)));
            assert_eq!((base.value, second.value, boost.value), (40, 33, 6));
            let record = db.get_transaction("classes").unwrap().unwrap();
            assert_eq!(record.state, TransactionState::RolledBack);
            assert_eq!(record.snapshots[0].original_value, json!([40, 33, 6]));
            assert_eq!(record.operations[0].proposed_value, json!([60, 15, 1]));
            assert_eq!(
                record.operations[0].setting_id,
                winopt_power::epp::CLASS_KEY
            );
        }
    }

    #[test]
    fn only_class_one_changes_and_is_restored_on_panic() {
        let mut db = Storage::open_in_memory().unwrap();
        let mut base = fake(15, false);
        let mut second = fake(33, false);
        let trial = Trial {
            id: "class-one",
            original: 15,
            proposed: 15,
            started_ms: 1,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            trial.execute_plan(
                &mut db,
                || true,
                || panic!("measurement failed"),
                || 2,
                winopt_power::epp::CLASS_KEY,
                &mut [
                    Change::planned(&mut base, 15, 15),
                    Change::planned(&mut second, 33, 15),
                ],
            )
        }));
        assert!(result.is_err());
        assert!(base.writes.is_empty());
        assert_eq!(second.writes, [15, 33]);
        assert!(db.pending_transactions().unwrap().is_empty());
    }

    #[test]
    fn external_change_matching_unattempted_class_target_is_not_overwritten() {
        struct External {
            reads: u8,
        }
        impl Provider for External {
            fn read(&mut self) -> Result<u8, RestoreError> {
                self.reads += 1;
                Ok(if self.reads < 3 { 33 } else { 15 })
            }
            fn write(&mut self, _: u8) -> Result<(), RestoreError> {
                panic!("external setting must not be overwritten")
            }
        }
        let mut db = Storage::open_in_memory().unwrap();
        let mut base = fake(40, false);
        let mut second = External { reads: 0 };
        let trial = Trial {
            id: "external",
            original: 40,
            proposed: 15,
            started_ms: 1,
        };
        let result = trial.execute_plan(
            &mut db,
            || true,
            || panic!("unexpected hold"),
            || 2,
            winopt_power::epp::CLASS_KEY,
            &mut [
                Change::planned(&mut base, 40, 15),
                Change::planned(&mut second, 33, 15),
            ],
        );
        assert!(matches!(result, Err(RestoreError::Conflict)));
        assert_eq!(base.writes, [15, 40]);
        let record = db.get_transaction("external").unwrap().unwrap();
        assert_eq!(record.operations[0].status, "restore_conflict");
    }

    #[test]
    fn class_journal_rejects_bad_shapes_and_restores_uncontested_settings() {
        let before = json!([33, 40, 6]);
        for bad in [
            json!([15, 20]),
            json!([15, 20, 3]),
            json!([15, 101, 2]),
            json!([101, 15, 2]),
            json!([15, 20, 1, 1]),
            json!([15, null, 1]),
        ] {
            assert!(class_values(&before, &bad).is_err());
        }
        assert!(class_values(&json!([33, 40]), &json!([33, 40])).is_err());
        assert!(class_values(&json!([33, 40, 7]), &json!([15, 15, 1])).is_err());
        assert!(crate::restore::is_power_operation(
            winopt_power::epp::CLASS_KEY
        ));
        let mut base = fake(15, false);
        let mut second = fake(92, false);
        let mut boost = fake(1, false);
        assert!(matches!(
            restore_classes(
                &before,
                &json!([15, 15, 1]),
                &mut base,
                &mut second,
                &mut boost
            ),
            Err(RestoreError::Conflict)
        ));
        assert_eq!((base.value, second.value, boost.value), (33, 92, 6));
        assert!(second.writes.is_empty());
        boost.writes.clear();
        second.value = 15;
        assert_eq!(
            restore_classes(
                &json!([33, 40]),
                &json!([15, 15]),
                &mut base,
                &mut second,
                &mut boost
            )
            .unwrap(),
            json!([33, 40])
        );
        assert_eq!(second.writes, [40]);
        assert!(boost.writes.is_empty());
    }

    #[test]
    fn pair_journal_covers_partial_apply_and_failed_readback() {
        for (fail_epp, fail_boost) in [(true, false), (false, true), (false, false)] {
            let mut db = Storage::open_in_memory().unwrap();
            let mut epp = fake(40, fail_epp);
            let mut boost = fake(6, fail_boost);
            let trial = Trial {
                id: "pair",
                original: 40,
                proposed: 25,
                started_ms: 1,
            };
            let result = trial.execute_profile(
                &mut db,
                &mut epp,
                || true,
                || assert!(!fail_epp && !fail_boost),
                || 2,
                Some((6, 1, &mut boost)),
            );
            assert_eq!(result.is_err(), fail_epp || fail_boost);
            assert_eq!(epp.writes, [25, 40]);
            if fail_epp {
                assert!(boost.writes.is_empty());
            } else {
                assert_eq!(boost.writes, [1, 6]);
            }
            let record = db.get_transaction("pair").unwrap().unwrap();
            assert_eq!(record.snapshots[0].original_value, json!([40, 6]));
            assert_eq!(record.operations[0].proposed_value, json!([25, 1]));
            assert_eq!(record.operations[0].setting_id, boost::KEY);
            assert_eq!(record.state, TransactionState::RolledBack);
        }
    }

    #[test]
    fn compound_profile_skips_identical_values_and_checks_approval_between_writes() {
        for (old_epp, old_boost, cancel) in [(25, 2, false), (40, 1, false), (40, 2, true)] {
            let mut db = Storage::open_in_memory().unwrap();
            let mut epp = fake(old_epp, false);
            let mut boost = fake(old_boost, false);
            let trial = Trial {
                id: "pair",
                original: old_epp,
                proposed: 25,
                started_ms: 1,
            };
            let checks = std::cell::Cell::new(0);
            let result = trial.execute_profile(
                &mut db,
                &mut epp,
                || {
                    checks.set(checks.get() + 1);
                    !cancel || checks.get() < 3
                },
                || assert!(!cancel),
                || 2,
                Some((old_boost, 1, &mut boost)),
            );
            assert_eq!(result.is_err(), cancel);
            assert_eq!(epp.writes.is_empty(), old_epp == 25);
            assert_eq!(boost.writes.is_empty(), cancel || old_boost == 1);
            assert_eq!((epp.value, boost.value), (old_epp, old_boost));
        }
    }

    #[test]
    fn saved_pair_rejects_malformed_values_and_isolates_conflicts() {
        let old = json!([40, 2]);
        let new = json!([25, 1]);
        for invalid in [
            json!([25, 3]),
            json!([25, 1, 1]),
            json!([101, 1]),
            old.clone(),
            json!(25),
        ] {
            assert!(pair_values(&old, &invalid).is_err());
        }
        assert!(pair_values(&json!([40, 7]), &new).is_err());
        for (x, y) in [(25, 2), (40, 1), (25, 1), (25, 4), (77, 1)] {
            let mut epp = fake(x, false);
            let mut boost = fake(y, false);
            let result = restore_pair(&old, &new, &mut epp, &mut boost, true);
            assert_eq!(result.is_err(), x == 77 || y == 4);
            assert_eq!(epp.value, if x == 77 { 77 } else { 40 });
            assert_eq!(boost.value, if y == 4 { 4 } else { 2 });
        }
        let mut db = Storage::open_in_memory().unwrap();
        db.create_change(
            &winopt_rollback::TransactionIntent {
                transaction_id: "pair".into(),
                created_at_unix_ms: 1,
                description: "pair".into(),
            },
            boost::KEY,
            &old,
            &new,
        )
        .unwrap();
        assert!(crate::restore::is_power_operation(boost::KEY));
        assert!(
            crate::detect_pending(&db)
                .unwrap()
                .reviewable_restores
                .contains("pair")
        );
    }
}
