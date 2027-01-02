use serde_json::{Value, json};
use winopt_registry::{RegistryData, RegistryState, WindowsRegistry};
use winopt_rollback::TransactionState;
use winopt_storage::{SettingOperationInput, Storage, StorageError};

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error(transparent)]
    Database(#[from] StorageError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Power(#[from] winopt_power::PowerError),
    #[error(transparent)]
    Registry(#[from] winopt_registry::RegistryProbeError),
    #[error("Registry change failed ({cause}). Recovery: {outcome}")]
    ApplyFailed { cause: String, outcome: String },
    #[error("Invalid or already completed restore request")]
    Invalid,
    #[error("The setting changed independently. No overwrite was attempted.")]
    Conflict,
    #[error("Restoration could not be verified")]
    Unverified,
    #[error("Restore result: {outcome}. History errors: {errors:?}")]
    History {
        outcome: String,
        errors: Vec<String>,
    },
}

fn guarded_power(
    original: &str,
    proposed: &str,
    mut read: impl FnMut() -> Result<String, RestoreError>,
    mut set: impl FnMut(&str) -> Result<(), RestoreError>,
) -> Result<Value, RestoreError> {
    for _ in 0..2 {
        let current = read()?;
        if current.eq_ignore_ascii_case(original) {
            return Ok(json!(current));
        }
        if !current.eq_ignore_ascii_case(proposed) {
            return Err(RestoreError::Conflict);
        }
    }
    set(original)?;
    let final_value = read()?;
    if !final_value.eq_ignore_ascii_case(original) {
        return Err(RestoreError::Unverified);
    }
    Ok(json!(final_value))
}

fn restore_value(key: &str, before: &Value, proposed: &Value) -> Result<Value, RestoreError> {
    if key == winopt_power::epp::CLASS_KEY {
        return super::epp::restore_classes(
            before,
            proposed,
            &mut super::epp::Windows,
            &mut super::epp::Class1,
            &mut super::epp::Boost,
        );
    }
    if key == winopt_power::boost::KEY {
        return super::epp::restore_pair(
            before,
            proposed,
            &mut super::epp::Windows,
            &mut super::epp::Boost,
            true,
        );
    }
    if key == winopt_power::epp::KEY {
        return super::epp::restore(before, proposed, &mut super::epp::Windows);
    }
    if key == "power.active_scheme" {
        return guarded_power(
            before.as_str().ok_or(RestoreError::Invalid)?,
            proposed.as_str().ok_or(RestoreError::Invalid)?,
            || Ok(winopt_power::active_guid()?),
            |v| Ok(winopt_power::set_active(v)?),
        );
    }
    let old: RegistryState = serde_json::from_value(before.clone())?;
    if !key.eq_ignore_ascii_case(&old.setting_id()) {
        return Err(RestoreError::Invalid);
    }
    let applied: RegistryData = serde_json::from_value(proposed.clone())?;
    guarded_registry(
        &old,
        &applied,
        || Ok(WindowsRegistry.inspect(&old.hive, &old.key, &old.value_name)?),
        || Ok(WindowsRegistry.restore_if_unchanged(&old, &applied)?),
    )
}

fn guarded_registry(
    old: &RegistryState,
    applied: &RegistryData,
    mut read: impl FnMut() -> Result<RegistryState, RestoreError>,
    restore: impl FnOnce() -> Result<(), RestoreError>,
) -> Result<Value, RestoreError> {
    let current = read()?;
    if !current.same_setting_and_value(old) {
        if !current.contains_value(applied) {
            return Err(RestoreError::Conflict);
        }
        restore()?;
    }
    let observed = read()?;
    if !observed.same_setting_and_value(old) {
        return Err(RestoreError::Unverified);
    }
    Ok(serde_json::to_value(observed)?)
}

/// The caller must own the writer lock and provide a fresh transaction identifier.
pub fn apply_registry(
    db: &mut Storage,
    intent: &winopt_rollback::TransactionIntent,
    old: &RegistryState,
    proposed: &RegistryData,
) -> Result<RegistryState, RestoreError> {
    let id = intent.transaction_id.as_str();
    let now = intent.created_at_unix_ms;
    let key = old.setting_id();
    let before = serde_json::to_value(old)?;
    let after = serde_json::to_value(proposed)?;
    db.create_change(intent, &key, &before, &after)?;
    let read = || WindowsRegistry.inspect(&old.hive, &old.key, &old.value_name);
    match read() {
        Ok(current) if current.same_setting_and_value(old) => {}
        other => {
            db.cancel_before_write(id, now)?;
            other?;
            return Err(RestoreError::Conflict);
        }
    }
    let result = (|| -> Result<RegistryState, RestoreError> {
        WindowsRegistry.set(&old.hive, &old.key, &old.value_name, proposed)?;
        let observed = read()?;
        if !observed.contains_value(proposed) {
            return Err(RestoreError::Unverified);
        }
        db.record_setting_operation(
            id,
            SettingOperationInput {
                setting_id: &key,
                original_value: &before,
                proposed_value: &after,
                applied_value: Some(&serde_json::to_value(&observed)?),
                status: "applied_verified",
                recorded_at_unix_ms: now,
            },
        )?;
        db.mark_verified(id, now)?;
        db.commit(id, now)?;
        Ok(observed)
    })();
    result.map_err(|cause| {
        // Even a failed write may have taken effect. Journal failure cannot
        // short-circuit the guarded readback of the in-memory snapshot.
        let errors = db
            .require_rollback(id, now)
            .err()
            .map(|e| e.to_string())
            .into_iter()
            .collect();
        let outcome = match finish(db, id, &key, &before, &after, now, errors) {
            Ok(_) => "original value verified".to_owned(),
            Err(error) => error.to_string(),
        };
        RestoreError::ApplyFailed {
            cause: cause.to_string(),
            outcome,
        }
    })
}

/// Shared by the read-only preview and the final check under the writer lock.
pub(crate) fn reviewable(record: &winopt_storage::TransactionRecord) -> bool {
    let ([op], [snapshot]) = (record.operations.as_slice(), record.snapshots.as_slice()) else {
        return false;
    };
    if matches!(
        record.state,
        TransactionState::Intent | TransactionState::Cancelled | TransactionState::RolledBack
    ) || snapshot.setting_id != op.setting_id
        || snapshot.original_value != op.original_value
    {
        return false;
    }
    if op.setting_id == winopt_power::epp::CLASS_KEY {
        return super::epp::class_values(&op.original_value, &op.proposed_value).is_ok();
    }
    if op.setting_id == winopt_power::boost::KEY {
        return super::epp::pair_values(&op.original_value, &op.proposed_value).is_ok();
    }
    if op.setting_id == winopt_power::epp::KEY {
        return super::epp::values(&op.original_value, &op.proposed_value).is_ok();
    }
    if op.setting_id == "power.active_scheme" {
        return [&op.original_value, &op.proposed_value]
            .into_iter()
            .all(|v| v.as_str().is_some_and(winopt_power::is_scheme_guid));
    }
    serde_json::from_value::<RegistryState>(op.original_value.clone())
        .is_ok_and(|old| op.setting_id.eq_ignore_ascii_case(&old.setting_id()))
        && serde_json::from_value::<RegistryData>(op.proposed_value.clone()).is_ok()
}

pub fn is_power_operation(key: &str) -> bool {
    matches!(
        key,
        "power.active_scheme"
            | winopt_power::epp::KEY
            | winopt_power::boost::KEY
            | winopt_power::epp::CLASS_KEY
    )
}

/// A user-selected operation must match its immutable snapshot.
pub fn restore_saved(
    db: &mut Storage,
    id: &str,
    power: bool,
    now: u64,
) -> Result<Value, RestoreError> {
    let record = db.get_transaction(id)?.ok_or(RestoreError::Invalid)?;
    let [op] = record.operations.as_slice() else {
        return Err(RestoreError::Invalid);
    };
    if !reviewable(&record) || is_power_operation(&op.setting_id) != power {
        return Err(RestoreError::Invalid);
    }
    db.begin_saved_restore(&record, now)?;
    finish(
        db,
        id,
        &op.setting_id,
        &op.original_value,
        &op.proposed_value,
        now,
        Vec::new(),
    )
}

/// During an in-flight write, retain the in-memory snapshot even if SQLite fails.
pub fn compensate_power(
    db: &mut Storage,
    id: &str,
    before: &Value,
    proposed: &Value,
    now: u64,
) -> Result<Value, RestoreError> {
    let mut errors = Vec::new();
    if let Err(e) = db.require_rollback(id, now) {
        errors.push(e.to_string());
    }
    finish(db, id, "power.active_scheme", before, proposed, now, errors)
}

fn finish(
    db: &mut Storage,
    id: &str,
    key: &str,
    before: &Value,
    proposed: &Value,
    now: u64,
    errors: Vec<String>,
) -> Result<Value, RestoreError> {
    let result = restore_value(key, before, proposed);
    finish_log(db, id, key, (before, proposed), now, errors, result)
}

pub(super) fn finish_log(
    db: &mut Storage,
    id: &str,
    key: &str,
    values: (&Value, &Value),
    now: u64,
    mut errors: Vec<String>,
    result: Result<Value, RestoreError>,
) -> Result<Value, RestoreError> {
    let (before, proposed) = values;
    let status = match &result {
        Ok(_) => "restored_verified",
        Err(RestoreError::Conflict) => "restore_conflict",
        Err(_) => "rollback_failed",
    };
    let log = db.record_setting_operation(
        id,
        SettingOperationInput {
            setting_id: key,
            original_value: before,
            proposed_value: proposed,
            applied_value: result.as_ref().ok(),
            status,
            recorded_at_unix_ms: now,
        },
    );
    if let Err(e) = log {
        errors.push(e.to_string());
    }
    let state = if result.is_ok() && errors.is_empty() {
        db.mark_rolled_back(id, now)
    } else {
        db.mark_failed(id, now)
    };
    if let Err(e) = state {
        errors.push(e.to_string());
    }
    if !errors.is_empty() {
        return Err(RestoreError::History {
            outcome: result
                .err()
                .map_or_else(|| "verified".into(), |e| e.to_string()),
            errors,
        });
    }
    result
}

#[test]
fn prevents_race_and_checks_readback() {
    let mut values = ["new", "other"].into_iter();
    let result = guarded_power(
        "old",
        "new",
        || Ok(values.next().unwrap().into()),
        |_| panic!("conflict must not write"),
    );
    assert!(matches!(result, Err(RestoreError::Conflict)));
    assert!(matches!(
        guarded_power("old", "new", || Ok("new".into()), |_| Ok(())),
        Err(RestoreError::Unverified)
    ));
    assert_eq!(
        guarded_power(
            "old",
            "new",
            || Ok("old".into()),
            |_| panic!("already restored")
        )
        .unwrap(),
        "old"
    );
}

#[cfg(test)]
mod registry_tests {
    use super::*;
    use winopt_registry::RegistryKind;
    fn state(value: u32, at: u64) -> RegistryState {
        RegistryState {
            hive: "HKCU".into(),
            key: "Test".into(),
            value_name: "Level".into(),
            existed: true,
            kind: Some(RegistryKind::DWord),
            value: Some(RegistryData::U32(value)),
            observed_at_unix_ms: at,
        }
    }
    #[test]
    fn later_observation_is_not_a_change() {
        let old = state(1, 1);
        let mut later = state(1, 100);
        later.hive = "hkcu".into();
        assert_ne!(old, later);
        assert!(old.same_setting_and_value(&later));
        assert!(
            guarded_registry(
                &old,
                &RegistryData::U32(2),
                || Ok(later.clone()),
                || panic!("unnecessary write")
            )
            .is_ok()
        );
        later.kind = Some(RegistryKind::QWord);
        assert!(!old.same_setting_and_value(&later));
        assert!(!later.contains_value(&RegistryData::U32(1)));
    }
    #[test]
    fn verifies_restore_and_preserves_independent_changes() {
        let old = state(1, 1);
        let proposed = RegistryData::U32(2);
        let mut reads = [state(2, 2), state(1, 3)].into_iter();
        let mut wrote = false;
        guarded_registry(
            &old,
            &proposed,
            || Ok(reads.next().unwrap()),
            || {
                wrote = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(wrote);
        assert!(matches!(
            guarded_registry(&old, &proposed, || Ok(state(3, 4)), || panic!("conflict")),
            Err(RestoreError::Conflict)
        ));
        assert!(matches!(
            guarded_registry(&old, &proposed, || Ok(state(2, 5)), || Ok(())),
            Err(RestoreError::Unverified)
        ));
    }
}
