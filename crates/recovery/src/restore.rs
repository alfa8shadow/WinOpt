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
    if key == "power.active_scheme" {
        return guarded_power(
            before.as_str().ok_or(RestoreError::Invalid)?,
            proposed.as_str().ok_or(RestoreError::Invalid)?,
            || {
                winopt_power::get_state()?
                    .active_guid
                    .ok_or(RestoreError::Unverified)
            },
            |v| Ok(winopt_power::set_active(v)?),
        );
    }
    let old: RegistryState = serde_json::from_value(before.clone())?;
    if key != format!("registry:{}:{}:{}", old.hive, old.key, old.value_name) {
        return Err(RestoreError::Invalid);
    }
    let applied: RegistryData = serde_json::from_value(proposed.clone())?;
    let read = || WindowsRegistry.inspect(&old.hive, &old.key, &old.value_name);
    if read()? != old {
        WindowsRegistry.restore_if_unchanged(&old, &applied)?;
    }
    let observed = read()?;
    if observed != old {
        return Err(RestoreError::Unverified);
    }
    Ok(serde_json::to_value(observed)?)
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
    if record.state == TransactionState::RolledBack
        || (op.setting_id == "power.active_scheme") != power
        || !record
            .snapshots
            .iter()
            .any(|s| s.setting_id == op.setting_id && s.original_value == op.original_value)
    {
        return Err(RestoreError::Invalid);
    }
    db.require_rollback(id, now)?;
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
    mut errors: Vec<String>,
) -> Result<Value, RestoreError> {
    let result = restore_value(key, before, proposed);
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
