use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path};
use winopt_rollback::{SettingSnapshot, TransactionIntent, TransactionState};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS transactions (
    transaction_id TEXT PRIMARY KEY NOT NULL,
    intent_json TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS snapshots (
    transaction_id TEXT NOT NULL REFERENCES transactions(transaction_id),
    setting_id TEXT NOT NULL,
    original_value_json TEXT NOT NULL,
    PRIMARY KEY (transaction_id, setting_id)
);
CREATE TABLE IF NOT EXISTS state_history (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    transaction_id TEXT NOT NULL REFERENCES transactions(transaction_id),
    previous_state TEXT,
    current_state TEXT NOT NULL,
    recorded_at_unix_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS setting_operations (
    operation_id TEXT PRIMARY KEY NOT NULL,
    transaction_id TEXT NOT NULL REFERENCES transactions(transaction_id),
    setting_id TEXT NOT NULL,
    original_value_json TEXT NOT NULL,
    proposed_value_json TEXT NOT NULL,
    applied_value_json TEXT,
    status TEXT NOT NULL,
    recorded_at_unix_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS setting_operation_history (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    operation_id TEXT NOT NULL,
    transaction_id TEXT NOT NULL REFERENCES transactions(transaction_id),
    setting_id TEXT NOT NULL,
    original_value_json TEXT NOT NULL,
    proposed_value_json TEXT NOT NULL,
    applied_value_json TEXT,
    status TEXT NOT NULL,
    recorded_at_unix_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_setting_operation_history_transaction
    ON setting_operation_history(transaction_id, sequence);
CREATE TABLE IF NOT EXISTS benchmark_sessions (
    session_id TEXT PRIMARY KEY NOT NULL,
    game_name TEXT,
    executable_path TEXT,
    process_id INTEGER,
    capture_path TEXT NOT NULL,
    captured_at_unix_ms INTEGER NOT NULL,
    duration_seconds REAL,
    resolution TEXT,
    active_power_plan TEXT,
    driver_version TEXT,
    summary_json TEXT,
    validity_json TEXT NOT NULL,
    capture_start_unix_ms INTEGER,
    capture_end_unix_ms INTEGER,
    median_fps REAL,
    p95_frametime_ms REAL,
    p99_frametime_ms REAL,
    frametime_variance_ms2 REAL,
    cpu_timing_metrics_json TEXT,
    gpu_timing_metrics_json TEXT,
    configuration_snapshot_json TEXT,
    experiment_decision_json TEXT
);
CREATE TABLE IF NOT EXISTS experiments (
    experiment_id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL,
    game_name TEXT,
    executable_path TEXT,
    process_id INTEGER,
    candidate_json TEXT NOT NULL,
    original_configuration_json TEXT NOT NULL,
    proposed_configuration_json TEXT NOT NULL,
    baseline_session_ids_json TEXT NOT NULL,
    aa_session_ids_json TEXT NOT NULL,
    changed_session_ids_json TEXT NOT NULL,
    statistical_analysis_json TEXT,
    verification_json TEXT,
    final_decision_json TEXT,
    rollback_json TEXT,
    created_at_unix_ms INTEGER NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS configuration_outcomes (
    outcome_id TEXT PRIMARY KEY NOT NULL,
    candidate_id TEXT NOT NULL,
    hardware_fingerprint TEXT NOT NULL,
    windows_build TEXT NOT NULL,
    workload TEXT,
    decision TEXT NOT NULL,
    average_fps_delta_percent REAL,
    measured_at_unix_ms INTEGER NOT NULL
);
";

pub struct Storage {
    connection: Connection,
}

impl Storage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let connection = Connection::open(path)?;
        Self::initialize(connection)
    }

    /// Recovery must not create a new database or migrate an unrelated file.
    pub fn open_for_restore(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let db = Self { connection };
        if !db.has_recovery_tables()? {
            return Err(StorageError::IncompleteHistory);
        }
        Ok(db)
    }

    pub fn has_recovery_tables(&self) -> Result<bool, StorageError> {
        Self::recovery_tables(&self.connection)
    }

    fn recovery_tables(connection: &Connection) -> Result<bool, StorageError> {
        Ok(connection.query_row(
            "SELECT count(*)=5 FROM sqlite_master WHERE type='table' AND name IN
            ('transactions','snapshots','setting_operations','setting_operation_history','state_history')",
            [], |row| row.get(0))?)
    }

    pub fn can_cancel_empty_intent(&self, id: &str) -> Result<bool, StorageError> {
        Self::empty_intent(&self.connection, id)
    }

    fn empty_intent(connection: &Connection, id: &str) -> Result<bool, StorageError> {
        if !Self::recovery_tables(connection)? {
            return Ok(false);
        }
        let raw: Option<String> = connection.query_row(
            "SELECT intent_json FROM transactions WHERE transaction_id=?1 AND state=?2
            AND NOT EXISTS(SELECT 1 FROM snapshots WHERE transaction_id=?1)
            AND NOT EXISTS(SELECT 1 FROM setting_operations WHERE transaction_id=?1)
            AND NOT EXISTS(SELECT 1 FROM setting_operation_history WHERE transaction_id=?1)
            AND (SELECT COUNT(*) FROM state_history WHERE transaction_id=?1)=1
            AND EXISTS(SELECT 1 FROM state_history WHERE transaction_id=?1 AND previous_state IS NULL AND current_state=?2)",
            params![id, TransactionState::Intent.as_db_value()], |row| row.get(0)).optional()?;
        let Some(raw) = raw else {
            return Ok(false);
        };
        let intent: TransactionIntent = serde_json::from_str(&raw)?;
        Ok(intent.transaction_id == id && validate_intent(&intent).is_ok())
    }

    /// Never create, migrate or initialize a file while resolving a stranded intent.
    pub fn cancel_empty_intent(
        path: impl AsRef<Path>,
        id: &str,
        now: u64,
    ) -> Result<(), StorageError> {
        let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !Self::empty_intent(&tx, id)? {
            return Err(StorageError::InvalidIntent);
        }
        update_state(
            &tx,
            id,
            TransactionState::Intent,
            TransactionState::Cancelled,
            now,
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.pragma_update(None, "query_only", true)?;
        Ok(Self { connection })
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let connection = Connection::open_in_memory()?;
        Self::initialize(connection)
    }

    fn initialize(connection: Connection) -> Result<Self, StorageError> {
        connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        connection.execute_batch(SCHEMA)?;
        let benchmark_columns = [
            ("capture_start_unix_ms", "INTEGER"),
            ("capture_end_unix_ms", "INTEGER"),
            ("median_fps", "REAL"),
            ("p95_frametime_ms", "REAL"),
            ("p99_frametime_ms", "REAL"),
            ("frametime_variance_ms2", "REAL"),
            ("cpu_timing_metrics_json", "TEXT"),
            ("gpu_timing_metrics_json", "TEXT"),
            ("configuration_snapshot_json", "TEXT"),
            ("experiment_decision_json", "TEXT"),
        ];
        for (name, kind) in benchmark_columns {
            let exists = connection
                .prepare("PRAGMA table_info(benchmark_sessions)")?
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, rusqlite::Error>>()?
                .iter()
                .any(|column| column == name);
            if !exists {
                connection.execute(
                    &format!("ALTER TABLE benchmark_sessions ADD COLUMN {name} {kind}"),
                    [],
                )?;
            }
        }
        Ok(Self { connection })
    }

    pub fn create_intent(&mut self, intent: &TransactionIntent) -> Result<(), StorageError> {
        let transaction = self.connection.transaction()?;
        Self::insert_intent(&transaction, intent)?;
        transaction.commit()?;
        Ok(())
    }

    fn insert_intent(
        transaction: &Transaction<'_>,
        intent: &TransactionIntent,
    ) -> Result<(), StorageError> {
        validate_intent(intent)?;
        let intent_json = serde_json::to_string(intent)?;
        transaction.execute(
            "INSERT INTO transactions (transaction_id, intent_json, state, updated_at_unix_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                intent.transaction_id,
                intent_json,
                TransactionState::Intent.as_db_value(),
                to_i64(intent.created_at_unix_ms)?
            ],
        )?;
        record_state(
            transaction,
            &intent.transaction_id,
            None,
            TransactionState::Intent,
            intent.created_at_unix_ms,
        )?;
        Ok(())
    }

    /// Persist both sides of a reversible operation before calling the OS.
    pub fn prepare_change(
        &mut self,
        id: &str,
        key: &str,
        before: &serde_json::Value,
        after: &serde_json::Value,
        now: u64,
    ) -> Result<(), StorageError> {
        let tx = self.connection.transaction()?;
        Self::prepare_in(&tx, id, key, before, after, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Publish the complete recovery record in a single commit before any OS write.
    /// A failed snapshot or history insert must not leave an empty pending intent.
    pub fn create_change(
        &mut self,
        intent: &TransactionIntent,
        key: &str,
        before: &serde_json::Value,
        after: &serde_json::Value,
    ) -> Result<(), StorageError> {
        let tx = self.connection.transaction()?;
        Self::insert_intent(&tx, intent)?;
        Self::prepare_in(
            &tx,
            &intent.transaction_id,
            key,
            before,
            after,
            intent.created_at_unix_ms,
        )?;
        tx.commit()?;
        Ok(())
    }

    fn prepare_in(
        tx: &Transaction<'_>,
        id: &str,
        key: &str,
        before: &serde_json::Value,
        after: &serde_json::Value,
        now: u64,
    ) -> Result<(), StorageError> {
        Self::record_snapshots_in(
            tx,
            id,
            &[SettingSnapshot {
                setting_id: key.into(),
                original_value: before.clone(),
            }],
            now,
        )?;
        Self::record_setting_operation_in(
            tx,
            id,
            SettingOperationInput {
                setting_id: key,
                original_value: before,
                proposed_value: after,
                applied_value: None,
                status: "planned",
                recorded_at_unix_ms: now,
            },
        )?;
        Ok(())
    }
    pub fn record_snapshots(
        &mut self,
        transaction_id: &str,
        snapshots: &[SettingSnapshot],
        recorded_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        let transaction = self.connection.transaction()?;
        Self::record_snapshots_in(&transaction, transaction_id, snapshots, recorded_at_unix_ms)?;
        transaction.commit()?;
        Ok(())
    }
    fn record_snapshots_in(
        transaction: &Transaction<'_>,
        transaction_id: &str,
        snapshots: &[SettingSnapshot],
        recorded_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        if snapshots.is_empty() {
            return Err(StorageError::EmptySnapshots);
        }
        let mut setting_ids = HashSet::new();
        for snapshot in snapshots {
            if snapshot.setting_id.trim().is_empty() {
                return Err(StorageError::InvalidSnapshot);
            }
            if !setting_ids.insert(&snapshot.setting_id) {
                return Err(StorageError::DuplicateSnapshot(snapshot.setting_id.clone()));
            }
        }

        let current = load_state(transaction, transaction_id)?
            .ok_or_else(|| StorageError::NotFound(transaction_id.to_owned()))?;
        let next = current.transition_to(TransactionState::Snapshotted)?;
        for snapshot in snapshots {
            transaction.execute(
                "INSERT INTO snapshots (transaction_id, setting_id, original_value_json)
                 VALUES (?1, ?2, ?3)",
                params![
                    transaction_id,
                    snapshot.setting_id,
                    serde_json::to_string(&snapshot.original_value)?
                ],
            )?;
        }
        update_state(
            transaction,
            transaction_id,
            current,
            next,
            recorded_at_unix_ms,
        )?;
        Ok(())
    }

    pub fn mark_verified(
        &mut self,
        transaction_id: &str,
        verified_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        self.transition(
            transaction_id,
            TransactionState::Verified,
            verified_at_unix_ms,
        )
    }

    pub fn commit(
        &mut self,
        transaction_id: &str,
        committed_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        self.transition(
            transaction_id,
            TransactionState::Committed,
            committed_at_unix_ms,
        )
    }

    /// Order saved restores by the first persisted snapshot, independent of
    /// timestamps and later retries. A completed rollback releases the older entry.
    pub fn check_restore_order(&self, record: &TransactionRecord) -> Result<(), StorageError> {
        let [op] = record.operations.as_slice() else {
            return Err(StorageError::IncompleteHistory);
        };
        let id = &record.intent.transaction_id;
        let events = self.setting_operation_events(id)?;
        let Some(last) = events.last() else {
            return Err(StorageError::IncompleteHistory);
        };
        if events[0].status != "planned"
            || events.iter().any(|e| {
                e.operation_id != op.operation_id
                    || e.setting_id != op.setting_id
                    || e.original_value != op.original_value
                    || e.proposed_value != op.proposed_value
            })
            || last.status != op.status
            || last.applied_value != op.applied_value
        {
            return Err(StorageError::IncompleteHistory);
        }
        let sequence: Option<i64> = self.connection.query_row(
            "SELECT MIN(sequence) FROM state_history WHERE transaction_id=?1 AND current_state='snapshotted'",
            [id], |r| r.get(0))?;
        let sequence = sequence.ok_or(StorageError::IncompleteHistory)?;
        // All three formats include the same AC EPP setting. Keep overlap
        // checks inside the transaction used by begin_saved_restore.
        let keys = [
            "power.balanced.processor.epp.ac",
            "power.balanced.processor.epp_boost.ac",
            "power.balanced.processor.epp_classes.ac",
        ];
        let overlap = if keys
            .iter()
            .any(|key| op.setting_id.eq_ignore_ascii_case(key))
        {
            keys
        } else {
            [op.setting_id.as_str(); 3]
        };
        let blocker: Option<(String,Option<i64>)> = self.connection.query_row(
            "SELECT s.transaction_id, MIN(h.sequence) AS first_snapshot
             FROM snapshots s JOIN transactions t ON t.transaction_id=s.transaction_id
             LEFT JOIN state_history h ON h.transaction_id=s.transaction_id AND h.current_state='snapshotted'
             WHERE s.setting_id COLLATE NOCASE IN (?1,?4,?5) AND s.transaction_id<>?2
               AND t.state NOT IN ('cancelled','rolled_back')
             GROUP BY s.transaction_id
             HAVING first_snapshot IS NULL OR first_snapshot>?3
             ORDER BY first_snapshot DESC LIMIT 1",
             params![overlap[0],id,sequence,overlap[1],overlap[2]],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        match blocker {
            Some((other, Some(_))) => Err(StorageError::NewerChange(other)),
            Some((_, None)) => Err(StorageError::IncompleteHistory),
            None => Ok(()),
        }
    }

    /// Re-read the approved record and reserve rollback in the same SQLite
    /// write transaction. In-flight compensation uses a separate path.
    pub fn begin_saved_restore(
        &mut self,
        record: &TransactionRecord,
        now: u64,
    ) -> Result<(), StorageError> {
        let tx =
            Transaction::new_unchecked(&self.connection, rusqlite::TransactionBehavior::Immediate)?;
        let id = &record.intent.transaction_id;
        if self.get_transaction(id)?.as_ref() != Some(record) {
            return Err(StorageError::RestoreChanged);
        }
        self.check_restore_order(record)?;
        if record.state != TransactionState::RollbackRequired {
            let next = record
                .state
                .transition_to(TransactionState::RollbackRequired)?;
            update_state(&tx, id, record.state, next, now)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn require_rollback(
        &mut self,
        transaction_id: &str,
        recorded_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        self.transition(
            transaction_id,
            TransactionState::RollbackRequired,
            recorded_at_unix_ms,
        )
    }

    /// Only call when the OS write has not been attempted.
    pub fn cancel_before_write(&mut self, id: &str, now: u64) -> Result<(), StorageError> {
        self.transition(id, TransactionState::Cancelled, now)
    }
    pub fn mark_rolled_back(
        &mut self,
        transaction_id: &str,
        recorded_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        self.transition(
            transaction_id,
            TransactionState::RolledBack,
            recorded_at_unix_ms,
        )
    }

    pub fn mark_failed(
        &mut self,
        transaction_id: &str,
        recorded_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        self.transition(
            transaction_id,
            TransactionState::Failed,
            recorded_at_unix_ms,
        )
    }

    pub fn record_setting_operation(
        &mut self,
        transaction_id: &str,
        operation: SettingOperationInput<'_>,
    ) -> Result<(), StorageError> {
        let transaction = self.connection.transaction()?;
        Self::record_setting_operation_in(&transaction, transaction_id, operation)?;
        transaction.commit()?;
        Ok(())
    }
    fn record_setting_operation_in(
        transaction: &Transaction<'_>,
        transaction_id: &str,
        operation: SettingOperationInput<'_>,
    ) -> Result<(), StorageError> {
        if operation.setting_id.trim().is_empty() {
            return Err(StorageError::InvalidSnapshot);
        }
        if operation.status.trim().is_empty() {
            return Err(StorageError::InvalidOperation);
        }
        let applied_json = operation
            .applied_value
            .map(serde_json::to_string)
            .transpose()?;
        let original_json = serde_json::to_string(operation.original_value)?;
        let proposed_json = serde_json::to_string(operation.proposed_value)?;
        let operation_id = format!("{transaction_id}:{}", operation.setting_id);
        let recorded_at = to_i64(operation.recorded_at_unix_ms)?;
        let written = transaction.execute(
            "INSERT INTO setting_operations
             (operation_id, transaction_id, setting_id, original_value_json,
              proposed_value_json, applied_value_json, status, recorded_at_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(operation_id) DO UPDATE SET
               applied_value_json = excluded.applied_value_json,
               status = excluded.status,
               recorded_at_unix_ms = excluded.recorded_at_unix_ms
             WHERE setting_operations.transaction_id = excluded.transaction_id
               AND setting_operations.setting_id = excluded.setting_id
               AND setting_operations.original_value_json = excluded.original_value_json
               AND setting_operations.proposed_value_json = excluded.proposed_value_json",
            params![
                &operation_id,
                transaction_id,
                operation.setting_id,
                &original_json,
                &proposed_json,
                applied_json.as_deref(),
                operation.status,
                recorded_at,
            ],
        )?;
        if written != 1 {
            return Err(StorageError::RestoreChanged);
        }
        transaction.execute(
            "INSERT INTO setting_operation_history
             (operation_id, transaction_id, setting_id, original_value_json,
              proposed_value_json, applied_value_json, status, recorded_at_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                operation_id,
                transaction_id,
                operation.setting_id,
                original_json,
                proposed_json,
                applied_json,
                operation.status,
                recorded_at,
            ],
        )?;
        Ok(())
    }

    pub fn setting_operations(
        &self,
        transaction_id: &str,
    ) -> Result<Vec<SettingOperation>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT operation_id, setting_id, original_value_json, proposed_value_json,
                    applied_value_json, status, recorded_at_unix_ms
             FROM setting_operations
             WHERE transaction_id = ?1
             ORDER BY recorded_at_unix_ms, operation_id",
        )?;
        let rows = statement.query_map([transaction_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (
                operation_id,
                setting_id,
                original_json,
                proposed_json,
                applied_json,
                status,
                recorded,
            ) = row?;
            Ok(SettingOperation {
                operation_id,
                setting_id,
                original_value: serde_json::from_str(&original_json)?,
                proposed_value: serde_json::from_str(&proposed_json)?,
                applied_value: applied_json
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                status,
                recorded_at_unix_ms: from_i64(recorded)?,
            })
        })
        .collect()
    }

    pub fn setting_operation_events(
        &self,
        transaction_id: &str,
    ) -> Result<Vec<SettingOperationEvent>, StorageError> {
        // Read-only access to databases created by older WinOpt builds must
        // remain safe: those databases have no operation-history table yet.
        let history_exists: bool = self.connection.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM sqlite_master
                WHERE type = 'table' AND name = 'setting_operation_history'
             )",
            [],
            |row| row.get(0),
        )?;
        if !history_exists {
            return Ok(Vec::new());
        }

        let mut statement = self.connection.prepare(
            "SELECT sequence, operation_id, setting_id, original_value_json,
                    proposed_value_json, applied_value_json, status, recorded_at_unix_ms
             FROM setting_operation_history
             WHERE transaction_id = ?1
             ORDER BY sequence",
        )?;
        let rows = statement.query_map([transaction_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (
                sequence,
                operation_id,
                setting_id,
                original_json,
                proposed_json,
                applied_json,
                status,
                recorded,
            ) = row?;
            Ok(SettingOperationEvent {
                sequence: from_i64(sequence)?,
                operation_id,
                setting_id,
                original_value: serde_json::from_str(&original_json)?,
                proposed_value: serde_json::from_str(&proposed_json)?,
                applied_value: applied_json
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                status,
                recorded_at_unix_ms: from_i64(recorded)?,
            })
        })
        .collect()
    }

    pub fn record_benchmark_session(
        &mut self,
        session: &BenchmarkSession,
    ) -> Result<(), StorageError> {
        session.validate()?;
        self.connection.execute(
            "INSERT INTO benchmark_sessions
             (session_id, game_name, executable_path, process_id, capture_path,
              captured_at_unix_ms, duration_seconds, resolution, active_power_plan,
              driver_version, summary_json, validity_json, capture_start_unix_ms,
              capture_end_unix_ms, median_fps, p95_frametime_ms, p99_frametime_ms,
              frametime_variance_ms2, cpu_timing_metrics_json, gpu_timing_metrics_json,
              configuration_snapshot_json, experiment_decision_json)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)
             ON CONFLICT(session_id) DO UPDATE SET
              game_name=excluded.game_name,
              executable_path=excluded.executable_path,
              process_id=excluded.process_id,
              capture_path=excluded.capture_path,
              captured_at_unix_ms=excluded.captured_at_unix_ms,
              duration_seconds=excluded.duration_seconds,
              resolution=excluded.resolution,
              active_power_plan=excluded.active_power_plan,
              driver_version=excluded.driver_version,
              summary_json=excluded.summary_json,
              validity_json=excluded.validity_json,
              capture_start_unix_ms=excluded.capture_start_unix_ms,
              capture_end_unix_ms=excluded.capture_end_unix_ms,
              median_fps=excluded.median_fps,
              p95_frametime_ms=excluded.p95_frametime_ms,
              p99_frametime_ms=excluded.p99_frametime_ms,
              frametime_variance_ms2=excluded.frametime_variance_ms2,
              cpu_timing_metrics_json=excluded.cpu_timing_metrics_json,
              gpu_timing_metrics_json=excluded.gpu_timing_metrics_json,
              configuration_snapshot_json=excluded.configuration_snapshot_json,
              experiment_decision_json=excluded.experiment_decision_json",
            params![
                session.session_id,
                session.game_name,
                session.executable_path,
                session.process_id,
                session.capture_path,
                to_i64(session.captured_at_unix_ms)?,
                session.duration_seconds,
                session.resolution,
                session.active_power_plan,
                session.driver_version,
                session
                    .summary
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                serde_json::to_string(&session.validity)?,
                session.capture_start_unix_ms.map(to_i64).transpose()?,
                session.capture_end_unix_ms.map(to_i64).transpose()?,
                session.median_fps,
                session.p95_frametime_ms,
                session.p99_frametime_ms,
                session.frametime_variance_ms2,
                session
                    .cpu_timing_metrics
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                session
                    .gpu_timing_metrics
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                session
                    .configuration_snapshot
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                session
                    .experiment_decision
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
            ],
        )?;
        Ok(())
    }

    pub fn create_experiment(&mut self, experiment: &ExperimentRecord) -> Result<(), StorageError> {
        if experiment.experiment_id.trim().is_empty() {
            return Err(StorageError::InvalidIntent);
        }
        self.connection.execute(
            "INSERT INTO experiments
             (experiment_id,state,game_name,executable_path,process_id,candidate_json,
              original_configuration_json,proposed_configuration_json,
              baseline_session_ids_json,aa_session_ids_json,changed_session_ids_json,
              statistical_analysis_json,verification_json,final_decision_json,rollback_json,
              created_at_unix_ms,updated_at_unix_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            params![
                experiment.experiment_id,
                experiment.state,
                experiment.game_name,
                experiment.executable_path,
                experiment.process_id,
                serde_json::to_string(&experiment.candidate)?,
                serde_json::to_string(&experiment.original_configuration)?,
                serde_json::to_string(&experiment.proposed_configuration)?,
                serde_json::to_string(&experiment.baseline_session_ids)?,
                serde_json::to_string(&experiment.aa_session_ids)?,
                serde_json::to_string(&experiment.changed_session_ids)?,
                experiment
                    .statistical_analysis
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                experiment
                    .verification
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                experiment
                    .final_decision
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                experiment
                    .rollback
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                to_i64(experiment.created_at_unix_ms)?,
                to_i64(experiment.updated_at_unix_ms)?,
            ],
        )?;
        Ok(())
    }

    pub fn update_experiment(&mut self, experiment: &ExperimentRecord) -> Result<(), StorageError> {
        let changes = self.connection.execute(
            "UPDATE experiments SET
             state=?2, game_name=?3, executable_path=?4, process_id=?5,
             candidate_json=?6, original_configuration_json=?7, proposed_configuration_json=?8,
             baseline_session_ids_json=?9, aa_session_ids_json=?10, changed_session_ids_json=?11,
             statistical_analysis_json=?12, verification_json=?13, final_decision_json=?14,
             rollback_json=?15, updated_at_unix_ms=?16
             WHERE experiment_id=?1",
            params![
                experiment.experiment_id,
                experiment.state,
                experiment.game_name,
                experiment.executable_path,
                experiment.process_id,
                serde_json::to_string(&experiment.candidate)?,
                serde_json::to_string(&experiment.original_configuration)?,
                serde_json::to_string(&experiment.proposed_configuration)?,
                serde_json::to_string(&experiment.baseline_session_ids)?,
                serde_json::to_string(&experiment.aa_session_ids)?,
                serde_json::to_string(&experiment.changed_session_ids)?,
                experiment
                    .statistical_analysis
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                experiment
                    .verification
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                experiment
                    .final_decision
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                experiment
                    .rollback
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                to_i64(experiment.updated_at_unix_ms)?,
            ],
        )?;
        if changes == 0 {
            return Err(StorageError::NotFound(experiment.experiment_id.clone()));
        }
        Ok(())
    }

    pub fn experiments(&self) -> Result<Vec<ExperimentRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT experiment_id,state,game_name,executable_path,process_id,candidate_json,
                    original_configuration_json,proposed_configuration_json,
                    baseline_session_ids_json,aa_session_ids_json,changed_session_ids_json,
                    statistical_analysis_json,verification_json,final_decision_json,rollback_json,
                    created_at_unix_ms,updated_at_unix_ms
             FROM experiments ORDER BY created_at_unix_ms,experiment_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<u32>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, Option<String>>(11)?,
                row.get::<_, Option<String>>(12)?,
                row.get::<_, Option<String>>(13)?,
                row.get::<_, Option<String>>(14)?,
                row.get::<_, i64>(15)?,
                row.get::<_, i64>(16)?,
            ))
        })?;
        rows.map(|row| {
            let (
                experiment_id,
                state,
                game_name,
                executable_path,
                process_id,
                candidate,
                original,
                proposed,
                baseline,
                aa,
                changed,
                analysis,
                verification,
                decision,
                rollback,
                created,
                updated,
            ) = row?;
            Ok(ExperimentRecord {
                experiment_id,
                state,
                game_name,
                executable_path,
                process_id,
                candidate: serde_json::from_str(&candidate)?,
                original_configuration: serde_json::from_str(&original)?,
                proposed_configuration: serde_json::from_str(&proposed)?,
                baseline_session_ids: serde_json::from_str(&baseline)?,
                aa_session_ids: serde_json::from_str(&aa)?,
                changed_session_ids: serde_json::from_str(&changed)?,
                statistical_analysis: analysis
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                verification: verification
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                final_decision: decision
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                rollback: rollback
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                created_at_unix_ms: from_i64(created)?,
                updated_at_unix_ms: from_i64(updated)?,
            })
        })
        .collect()
    }

    pub fn record_configuration_outcome(
        &mut self,
        outcome: &ConfigurationOutcome,
    ) -> Result<(), StorageError> {
        if outcome.outcome_id.trim().is_empty()
            || outcome.candidate_id.trim().is_empty()
            || outcome.hardware_fingerprint.trim().is_empty()
            || outcome.windows_build.trim().is_empty()
        {
            return Err(StorageError::InvalidSnapshot);
        }
        self.connection.execute(
            "INSERT INTO configuration_outcomes
             (outcome_id,candidate_id,hardware_fingerprint,windows_build,workload,
              decision,average_fps_delta_percent,measured_at_unix_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(outcome_id) DO UPDATE SET
              candidate_id=excluded.candidate_id,
              hardware_fingerprint=excluded.hardware_fingerprint,
              windows_build=excluded.windows_build,
              workload=excluded.workload,
              decision=excluded.decision,
              average_fps_delta_percent=excluded.average_fps_delta_percent,
              measured_at_unix_ms=excluded.measured_at_unix_ms",
            params![
                outcome.outcome_id,
                outcome.candidate_id,
                outcome.hardware_fingerprint,
                outcome.windows_build,
                outcome.workload,
                outcome.decision,
                outcome.average_fps_delta_percent,
                to_i64(outcome.measured_at_unix_ms)?,
            ],
        )?;
        Ok(())
    }

    pub fn configuration_outcomes(
        &self,
        hardware_fingerprint: &str,
        windows_build: &str,
    ) -> Result<Vec<ConfigurationOutcome>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT outcome_id,candidate_id,hardware_fingerprint,windows_build,workload,
                    decision,average_fps_delta_percent,measured_at_unix_ms
             FROM configuration_outcomes
             WHERE hardware_fingerprint=?1 AND windows_build=?2
             ORDER BY measured_at_unix_ms DESC",
        )?;
        let rows = statement.query_map(params![hardware_fingerprint, windows_build], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<f64>>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (
                outcome_id,
                candidate_id,
                fingerprint,
                build,
                workload,
                decision,
                fps_delta,
                measured,
            ) = row?;
            Ok(ConfigurationOutcome {
                outcome_id,
                candidate_id,
                hardware_fingerprint: fingerprint,
                windows_build: build,
                workload,
                decision,
                average_fps_delta_percent: fps_delta,
                measured_at_unix_ms: from_i64(measured)?,
            })
        })
        .collect()
    }

    pub fn benchmark_sessions(&self) -> Result<Vec<BenchmarkSession>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT session_id, game_name, executable_path, process_id, capture_path,
                    captured_at_unix_ms, duration_seconds, resolution,
                    active_power_plan, driver_version, summary_json, validity_json,
                    capture_start_unix_ms, capture_end_unix_ms, median_fps,
                    p95_frametime_ms, p99_frametime_ms, frametime_variance_ms2,
                    cpu_timing_metrics_json, gpu_timing_metrics_json,
                    configuration_snapshot_json, experiment_decision_json
             FROM benchmark_sessions
             ORDER BY captured_at_unix_ms, session_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<u32>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<f64>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<String>>(10)?,
                row.get::<_, String>(11)?,
                row.get::<_, Option<i64>>(12)?,
                row.get::<_, Option<i64>>(13)?,
                row.get::<_, Option<f64>>(14)?,
                row.get::<_, Option<f64>>(15)?,
                row.get::<_, Option<f64>>(16)?,
                row.get::<_, Option<f64>>(17)?,
                row.get::<_, Option<String>>(18)?,
                row.get::<_, Option<String>>(19)?,
                row.get::<_, Option<String>>(20)?,
                row.get::<_, Option<String>>(21)?,
            ))
        })?;
        rows.map(|row| {
            let (
                session_id,
                game_name,
                executable_path,
                process_id,
                capture_path,
                captured,
                duration,
                resolution,
                power,
                driver,
                summary,
                validity,
                capture_start,
                capture_end,
                median_fps,
                p95_frametime_ms,
                p99_frametime_ms,
                frametime_variance_ms2,
                cpu_timing_metrics,
                gpu_timing_metrics,
                configuration_snapshot,
                experiment_decision,
            ) = row?;
            Ok(BenchmarkSession {
                session_id,
                game_name,
                executable_path,
                process_id,
                capture_path,
                captured_at_unix_ms: from_i64(captured)?,
                duration_seconds: duration,
                resolution,
                active_power_plan: power,
                driver_version: driver,
                summary: summary
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                validity: serde_json::from_str(&validity)?,
                capture_start_unix_ms: capture_start.map(from_i64).transpose()?,
                capture_end_unix_ms: capture_end.map(from_i64).transpose()?,
                median_fps,
                p95_frametime_ms,
                p99_frametime_ms,
                frametime_variance_ms2,
                cpu_timing_metrics: cpu_timing_metrics
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                gpu_timing_metrics: gpu_timing_metrics
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                configuration_snapshot: configuration_snapshot
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                experiment_decision: experiment_decision
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
            })
        })
        .collect()
    }

    fn transition(
        &mut self,
        transaction_id: &str,
        next: TransactionState,
        recorded_at_unix_ms: u64,
    ) -> Result<(), StorageError> {
        let transaction = self.connection.transaction()?;
        let current = load_state(&transaction, transaction_id)?
            .ok_or_else(|| StorageError::NotFound(transaction_id.to_owned()))?;
        if next == TransactionState::RollbackRequired && current == next {
            return Ok(());
        }
        let next = current.transition_to(next)?;
        update_state(
            &transaction,
            transaction_id,
            current,
            next,
            recorded_at_unix_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn get_transaction(
        &self,
        transaction_id: &str,
    ) -> Result<Option<TransactionRecord>, StorageError> {
        let row: Option<(String, String, i64)> = self
            .connection
            .query_row(
                "SELECT intent_json, state, updated_at_unix_ms
                 FROM transactions WHERE transaction_id = ?1",
                [transaction_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(intent_json, state, updated_at)| {
            let intent: TransactionIntent = serde_json::from_str(&intent_json)?;
            if intent.transaction_id != transaction_id {
                return Err(StorageError::MismatchedIntent);
            }
            let state = TransactionState::from_db_value(&state)?;
            let snapshots = self.load_snapshots(transaction_id)?;
            let operations = self.setting_operations(transaction_id)?;
            Ok(TransactionRecord {
                intent,
                state,
                snapshots,
                operations,
                updated_at_unix_ms: from_i64(updated_at)?,
            })
        })
        .transpose()
    }

    pub fn all_transactions(&self) -> Result<Vec<TransactionRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT transaction_id FROM transactions
             ORDER BY updated_at_unix_ms, transaction_id",
        )?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.iter()
            .map(|id| {
                self.get_transaction(id)?
                    .ok_or_else(|| StorageError::NotFound(id.clone()))
            })
            .collect()
    }

    pub fn pending_transactions(&self) -> Result<Vec<TransactionRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT transaction_id FROM transactions
             WHERE state NOT IN (?1, ?2, ?3)
             ORDER BY updated_at_unix_ms, transaction_id",
        )?;
        let ids = statement
            .query_map(
                params![
                    TransactionState::Committed.as_db_value(),
                    TransactionState::RolledBack.as_db_value(),
                    TransactionState::Cancelled.as_db_value()
                ],
                |row| row.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        ids.iter()
            .map(|id| {
                self.get_transaction(id)?
                    .ok_or_else(|| StorageError::NotFound(id.clone()))
            })
            .collect()
    }

    fn load_snapshots(&self, transaction_id: &str) -> Result<Vec<SettingSnapshot>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT setting_id, original_value_json FROM snapshots
             WHERE transaction_id = ?1 ORDER BY setting_id",
        )?;
        statement
            .query_map([transaction_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .map(|row| {
                let (setting_id, value_json) = row?;
                Ok(SettingSnapshot {
                    setting_id,
                    original_value: serde_json::from_str(&value_json)?,
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentRecord {
    pub experiment_id: String,
    pub state: String,
    pub game_name: Option<String>,
    pub executable_path: Option<String>,
    pub process_id: Option<u32>,
    pub candidate: serde_json::Value,
    pub original_configuration: serde_json::Value,
    pub proposed_configuration: serde_json::Value,
    pub baseline_session_ids: Vec<String>,
    pub aa_session_ids: Vec<String>,
    pub changed_session_ids: Vec<String>,
    pub statistical_analysis: Option<serde_json::Value>,
    pub verification: Option<serde_json::Value>,
    pub final_decision: Option<serde_json::Value>,
    pub rollback: Option<serde_json::Value>,
    pub created_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigurationOutcome {
    pub outcome_id: String,
    pub candidate_id: String,
    pub hardware_fingerprint: String,
    pub windows_build: String,
    pub workload: Option<String>,
    pub decision: String,
    pub average_fps_delta_percent: Option<f64>,
    pub measured_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkSession {
    pub session_id: String,
    pub game_name: Option<String>,
    pub executable_path: Option<String>,
    pub process_id: Option<u32>,
    pub capture_path: String,
    pub captured_at_unix_ms: u64,
    pub duration_seconds: Option<f64>,
    pub resolution: Option<String>,
    pub active_power_plan: Option<String>,
    pub driver_version: Option<String>,
    pub summary: Option<serde_json::Value>,
    pub validity: serde_json::Value,
    pub capture_start_unix_ms: Option<u64>,
    pub capture_end_unix_ms: Option<u64>,
    pub median_fps: Option<f64>,
    pub p95_frametime_ms: Option<f64>,
    pub p99_frametime_ms: Option<f64>,
    pub frametime_variance_ms2: Option<f64>,
    pub cpu_timing_metrics: Option<serde_json::Value>,
    pub gpu_timing_metrics: Option<serde_json::Value>,
    pub configuration_snapshot: Option<serde_json::Value>,
    pub experiment_decision: Option<serde_json::Value>,
}

impl BenchmarkSession {
    pub fn validate(&self) -> Result<(), StorageError> {
        if self.session_id.trim().is_empty() || self.capture_path.trim().is_empty() {
            return Err(StorageError::InvalidSnapshot);
        }
        Ok(())
    }
}

pub struct SettingOperationInput<'a> {
    pub setting_id: &'a str,
    pub original_value: &'a serde_json::Value,
    pub proposed_value: &'a serde_json::Value,
    pub applied_value: Option<&'a serde_json::Value>,
    pub status: &'a str,
    pub recorded_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingOperation {
    pub operation_id: String,
    pub setting_id: String,
    pub original_value: serde_json::Value,
    pub proposed_value: serde_json::Value,
    pub applied_value: Option<serde_json::Value>,
    pub status: String,
    pub recorded_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingOperationEvent {
    pub sequence: u64,
    pub operation_id: String,
    pub setting_id: String,
    pub original_value: serde_json::Value,
    pub proposed_value: serde_json::Value,
    pub applied_value: Option<serde_json::Value>,
    pub status: String,
    pub recorded_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransactionRecord {
    pub intent: TransactionIntent,
    pub state: TransactionState,
    pub snapshots: Vec<SettingSnapshot>,
    pub operations: Vec<SettingOperation>,
    pub updated_at_unix_ms: u64,
}

fn validate_intent(intent: &TransactionIntent) -> Result<(), StorageError> {
    if intent.transaction_id.trim().is_empty() || intent.description.trim().is_empty() {
        return Err(StorageError::InvalidIntent);
    }
    Ok(())
}

fn load_state(
    transaction: &Transaction<'_>,
    transaction_id: &str,
) -> Result<Option<TransactionState>, StorageError> {
    transaction
        .query_row(
            "SELECT state FROM transactions WHERE transaction_id = ?1",
            [transaction_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|value| TransactionState::from_db_value(&value).map_err(StorageError::from))
        .transpose()
}

fn update_state(
    transaction: &Transaction<'_>,
    transaction_id: &str,
    previous: TransactionState,
    current: TransactionState,
    recorded_at_unix_ms: u64,
) -> Result<(), StorageError> {
    transaction.execute(
        "UPDATE transactions SET state = ?1, updated_at_unix_ms = ?2
         WHERE transaction_id = ?3",
        params![
            current.as_db_value(),
            to_i64(recorded_at_unix_ms)?,
            transaction_id
        ],
    )?;
    record_state(
        transaction,
        transaction_id,
        Some(previous),
        current,
        recorded_at_unix_ms,
    )
}

fn record_state(
    transaction: &Transaction<'_>,
    transaction_id: &str,
    previous: Option<TransactionState>,
    current: TransactionState,
    recorded_at_unix_ms: u64,
) -> Result<(), StorageError> {
    transaction.execute(
        "INSERT INTO state_history
         (transaction_id, previous_state, current_state, recorded_at_unix_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            transaction_id,
            previous.map(TransactionState::as_db_value),
            current.as_db_value(),
            to_i64(recorded_at_unix_ms)?
        ],
    )?;
    Ok(())
}

fn to_i64(value: u64) -> Result<i64, StorageError> {
    i64::try_from(value).map_err(|_| StorageError::TimestampOutOfRange(value))
}

fn from_i64(value: i64) -> Result<u64, StorageError> {
    u64::try_from(value).map_err(|_| StorageError::InvalidTimestamp(value))
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("SQLite storage error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("transaction serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("A newer change to this setting must be reviewed first: {0}")]
    NewerChange(String),
    #[error("The saved operation changed. Review the history again.")]
    RestoreChanged,
    #[error("Recovery history is incomplete. Inspect the database read-only.")]
    IncompleteHistory,
    #[error("invalid transaction transition: {0}")]
    State(#[from] winopt_rollback::TransactionStateError),
    #[error("transaction {0} was not found")]
    NotFound(String),
    #[error("Stored transaction ID does not match the journal entry")]
    MismatchedIntent,
    #[error("transaction intent requires a non-empty ID and description")]
    InvalidIntent,
    #[error("at least one snapshot is required")]
    EmptySnapshots,
    #[error("snapshot setting ID must not be empty")]
    InvalidSnapshot,
    #[error("setting operation status must not be empty")]
    InvalidOperation,
    #[error("duplicate snapshot for setting {0}")]
    DuplicateSnapshot(String),
    #[error("timestamp is outside SQLite's supported integer range: {0}")]
    TimestampOutOfRange(u64),
    #[error("persisted timestamp is invalid: {0}")]
    InvalidTimestamp(i64),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, fs, path::PathBuf};

    fn store() -> Storage {
        Storage::open_in_memory().expect("SQLite storage should initialize")
    }

    struct TestDatabase(PathBuf);

    impl TestDatabase {
        fn new() -> Self {
            Self::named("storage-test")
        }

        fn named(name: &str) -> Self {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!(".winopt-{name}-{}.db", std::process::id()));
            Self(path)
        }
    }

    impl Drop for TestDatabase {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let mut file_name: OsString = self.0.as_os_str().to_owned();
                file_name.push(suffix);
                let _ = fs::remove_file(PathBuf::from(file_name));
            }
        }
    }

    fn intent(id: &str) -> TransactionIntent {
        TransactionIntent {
            transaction_id: id.to_owned(),
            description: "Read-only transaction lifecycle test".to_owned(),
            created_at_unix_ms: 100,
        }
    }

    #[test]
    fn new_change_survives_as_a_complete_plan_or_not_at_all() {
        let mut db = store();
        let change = intent("new-plan");
        let old = serde_json::json!(33);
        let new = serde_json::json!(15);
        for table in [
            "state_history",
            "snapshots",
            "setting_operations",
            "setting_operation_history",
        ] {
            db.connection.execute_batch(&format!("CREATE TEMP TRIGGER fail_plan BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT, 'injected plan failure'); END;")).unwrap();
            assert!(db.create_change(&change, "test", &old, &new).is_err());
            assert!(db.get_transaction("new-plan").unwrap().is_none());
            assert!(db.pending_transactions().unwrap().is_empty());
            db.connection
                .execute_batch("DROP TRIGGER fail_plan")
                .unwrap();
        }
        db.create_change(&change, "test", &old, &new).unwrap();
        let record = db.get_transaction("new-plan").unwrap().unwrap();
        assert_eq!(record.state, TransactionState::Snapshotted);
        assert_eq!(record.snapshots[0].original_value, old);
        assert_eq!(record.operations[0].proposed_value, new);
        assert!(db.create_change(&change, "test", &new, &old).is_err());
        assert_eq!(db.get_transaction("new-plan").unwrap().unwrap(), record);
    }

    #[test]
    fn configuration_outcomes_are_hardware_and_build_scoped() {
        let mut storage = store();
        storage
            .record_configuration_outcome(&ConfigurationOutcome {
                outcome_id: "outcome-1".to_owned(),
                candidate_id: "power-balanced-gaming".to_owned(),
                hardware_fingerprint: "cpu-intel-gpu-nvidia-ram16".to_owned(),
                windows_build: "26300".to_owned(),
                workload: Some("benchmark".to_owned()),
                decision: "Successful".to_owned(),
                average_fps_delta_percent: Some(3.0),
                measured_at_unix_ms: 100,
            })
            .expect("outcome persists");
        let outcomes = storage
            .configuration_outcomes("cpu-intel-gpu-nvidia-ram16", "26300")
            .expect("outcomes load");
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].decision, "Successful");
        assert!(
            storage
                .configuration_outcomes("different-hardware", "26300")
                .expect("different scope loads")
                .is_empty()
        );
    }

    #[test]
    fn persists_and_updates_complete_experiment_state() {
        let mut storage = store();
        let now = 1234;
        let mut experiment = ExperimentRecord {
            experiment_id: "experiment-test".to_owned(),
            state: "baseline".to_owned(),
            game_name: Some("Test Game".to_owned()),
            executable_path: Some(r"C:\Games\Test.exe".to_owned()),
            process_id: Some(42),
            candidate: serde_json::json!({"setting":"power.active_scheme"}),
            original_configuration: serde_json::json!({"power":"high"}),
            proposed_configuration: serde_json::json!({"power":"balanced"}),
            baseline_session_ids: vec!["baseline-1".to_owned()],
            aa_session_ids: vec![],
            changed_session_ids: vec![],
            statistical_analysis: None,
            verification: None,
            final_decision: None,
            rollback: None,
            created_at_unix_ms: now,
            updated_at_unix_ms: now,
        };
        storage
            .create_experiment(&experiment)
            .expect("experiment creates");
        experiment.state = "changed".to_owned();
        experiment.aa_session_ids = vec!["aa-1".to_owned()];
        experiment.changed_session_ids = vec!["changed-1".to_owned()];
        experiment.updated_at_unix_ms = 1235;
        storage
            .update_experiment(&experiment)
            .expect("experiment updates");
        let experiments = storage.experiments().expect("experiment history loads");
        assert_eq!(experiments.len(), 1);
        assert_eq!(experiments[0].state, "changed");
        assert_eq!(experiments[0].aa_session_ids, ["aa-1"]);
        assert_eq!(experiments[0].changed_session_ids, ["changed-1"]);
    }

    fn snapshot() -> SettingSnapshot {
        SettingSnapshot {
            setting_id: "example.setting".to_owned(),
            original_value: serde_json::json!({"value": 42}),
        }
    }

    #[test]
    fn persists_intent_snapshots_and_verified_commit_states() {
        let mut storage = store();
        storage
            .create_intent(&intent("commit"))
            .expect("intent persists");
        storage
            .record_snapshots("commit", &[snapshot()], 110)
            .expect("snapshot persists");
        storage
            .mark_verified("commit", 120)
            .expect("verification state persists");
        storage
            .commit("commit", 130)
            .expect("commit state persists");

        let record = storage
            .get_transaction("commit")
            .expect("transaction lookup succeeds")
            .expect("transaction exists");
        assert_eq!(record.state, TransactionState::Committed);
        assert_eq!(record.snapshots, vec![snapshot()]);
    }

    #[test]
    fn rejects_commit_without_snapshot_and_verification() {
        let mut storage = store();
        storage
            .create_intent(&intent("invalid"))
            .expect("intent persists");
        assert!(matches!(
            storage.commit("invalid", 110),
            Err(StorageError::State(_))
        ));
        assert!(storage.record_snapshots("invalid", &[], 110).is_err());
    }

    #[test]
    fn identifies_incomplete_and_failed_transactions_as_pending() {
        let mut storage = store();
        storage
            .create_intent(&intent("pending"))
            .expect("intent persists");
        storage
            .create_intent(&intent("failed"))
            .expect("intent persists");
        storage
            .mark_failed("failed", 110)
            .expect("failure persists");
        let pending = storage
            .pending_transactions()
            .expect("pending transactions should load");
        assert_eq!(pending.len(), 2);
        assert!(
            pending
                .iter()
                .any(|item| item.state == TransactionState::Intent)
        );
        assert!(
            pending
                .iter()
                .any(|item| item.state == TransactionState::Failed)
        );
    }

    #[test]
    fn failed_plan_insert_preserves_only_intent() {
        let mut db = Storage::open_in_memory().unwrap();
        db.create_intent(&intent("failure")).unwrap();
        db.connection.execute_batch("CREATE TRIGGER reject_plan BEFORE INSERT ON setting_operation_history BEGIN SELECT RAISE(ABORT,'test failure'); END;").unwrap();
        assert!(
            db.prepare_change(
                "failure",
                "key",
                &serde_json::json!(1),
                &serde_json::json!(2),
                4
            )
            .is_err()
        );
        let record = db.get_transaction("failure").unwrap().unwrap();
        assert_eq!(record.state, TransactionState::Intent);
        assert!(record.snapshots.is_empty() && record.operations.is_empty());
    }
    #[test]
    fn rejects_redirected_and_missing_history_entries() {
        let mut db = Storage::open_in_memory().unwrap();
        db.create_intent(&intent("a")).unwrap();
        db.create_intent(&intent("b")).unwrap();
        db.connection.execute("UPDATE transactions SET intent_json=(SELECT intent_json FROM transactions WHERE transaction_id='b') WHERE transaction_id='a'", []).unwrap();
        assert!(matches!(
            db.get_transaction("a"),
            Err(StorageError::MismatchedIntent)
        ));
        assert!(!db.can_cancel_empty_intent("a").unwrap());
        db.connection
            .execute("DELETE FROM state_history WHERE transaction_id='b'", [])
            .unwrap();
        assert!(!db.can_cancel_empty_intent("b").unwrap());
    }

    #[test]
    fn resolves_only_pristine_intents_in_existing_files() {
        let dir = TestDatabase::named("recover-empty");
        let path = dir.0.clone();
        assert!(Storage::cancel_empty_intent(&path, "empty", 4).is_err());
        assert!(Storage::open_for_restore(&path).is_err());
        assert!(!path.exists());
        let mut db = Storage::open(&path).unwrap();
        for id in ["empty", "prepared", "ambiguous"] {
            db.create_intent(&intent(id)).unwrap();
        }
        db.prepare_change(
            "prepared",
            "power.active_scheme",
            &serde_json::json!("old"),
            &serde_json::json!("new"),
            2,
        )
        .unwrap();
        db.connection
            .execute(
                "INSERT INTO snapshots VALUES ('ambiguous','key','null')",
                [],
            )
            .unwrap();
        let reader = Storage::open_read_only(&path).unwrap();
        assert!(reader.can_cancel_empty_intent("empty").unwrap());
        assert!(!reader.can_cancel_empty_intent("prepared").unwrap());
        assert!(!reader.can_cancel_empty_intent("ambiguous").unwrap());
        Storage::cancel_empty_intent(&path, "empty", 4).unwrap();
        assert!(!reader.can_cancel_empty_intent("empty").unwrap());
        for id in ["empty", "prepared", "ambiguous", "missing"] {
            assert!(Storage::cancel_empty_intent(&path, id, 5).is_err());
        }
        assert_eq!(db.pending_transactions().unwrap().len(), 2);
        assert_eq!(
            db.get_transaction("empty").unwrap().unwrap().state,
            TransactionState::Cancelled
        );
    }
    #[test]
    fn cancelled_before_write_is_terminal() {
        let mut db = Storage::open_in_memory().unwrap();
        db.create_intent(&intent("cancel")).unwrap();
        db.prepare_change(
            "cancel",
            "power.active_scheme",
            &serde_json::json!("old"),
            &serde_json::json!("new"),
            2,
        )
        .unwrap();
        db.cancel_before_write("cancel", 3).unwrap();
        assert!(db.pending_transactions().unwrap().is_empty());
        assert!(db.require_rollback("cancel", 4).is_err());
    }
    #[test]
    fn interrupted_write_keeps_restore_target_and_can_resume() {
        let mut db = Storage::open_in_memory().unwrap();
        db.create_intent(&intent("retry")).unwrap();
        db.prepare_change(
            "retry",
            "power.active_scheme",
            &serde_json::json!("old"),
            &serde_json::json!("new"),
            2,
        )
        .unwrap();
        let pending = db.pending_transactions().unwrap();
        assert_eq!(pending[0].operations[0].proposed_value, "new");
        assert_eq!(pending[0].snapshots[0].original_value, "old");
        db.require_rollback("retry", 3).unwrap();
        db.require_rollback("retry", 4).unwrap();
        db.mark_rolled_back("retry", 5).unwrap();
        assert!(db.pending_transactions().unwrap().is_empty());
    }
    #[test]
    fn saved_restore_uses_snapshot_order_and_ignores_cancelled_or_restored_changes() {
        let mut db = store();
        let old = serde_json::json!("old");
        let new = serde_json::json!("new");
        for (id, key, time) in [
            ("older", "registry:HKCU:key:value", 300),
            ("unrelated", "registry:HKCU:key:other", 301),
            ("newer", "registry:hkcu:KEY:VALUE", 200),
            ("cancelled", "registry:HKCU:key:value", 100),
        ] {
            db.create_intent(&intent(id)).unwrap();
            db.prepare_change(id, key, &old, &new, time).unwrap();
        }
        db.cancel_before_write("cancelled", 500).unwrap();
        db.mark_verified("newer", 501).unwrap();
        db.commit("newer", 502).unwrap();
        let older = db.get_transaction("older").unwrap().unwrap();
        assert!(
            matches!(db.begin_saved_restore(&older,503),Err(StorageError::NewerChange(id)) if id=="newer")
        );
        assert_eq!(db.get_transaction("older").unwrap().as_ref(), Some(&older));
        let newer = db.get_transaction("newer").unwrap().unwrap();
        db.begin_saved_restore(&newer, 504).unwrap();
        assert!(matches!(
            db.begin_saved_restore(&newer, 505),
            Err(StorageError::RestoreChanged)
        ));
        let interrupted = db.get_transaction("newer").unwrap().unwrap();
        db.begin_saved_restore(&interrupted, 506).unwrap();
        db.mark_rolled_back("newer", 507).unwrap();
        db.begin_saved_restore(&older, 508).unwrap();
    }

    #[test]
    fn cannot_replace_planned_values_or_restore_without_the_initial_event() {
        let mut db = store();
        db.create_intent(&intent("test")).unwrap();
        let old = serde_json::json!("old");
        let new = serde_json::json!("new");
        db.prepare_change("test", "key", &old, &new, 120).unwrap();
        assert!(matches!(
            db.record_setting_operation(
                "test",
                SettingOperationInput {
                    setting_id: "key",
                    original_value: &old,
                    proposed_value: &old,
                    applied_value: None,
                    status: "changed",
                    recorded_at_unix_ms: 121
                }
            ),
            Err(StorageError::RestoreChanged)
        ));
        assert_eq!(db.setting_operation_events("test").unwrap().len(), 1);
        let record = db.get_transaction("test").unwrap().unwrap();
        db.connection
            .execute("DELETE FROM setting_operation_history", [])
            .unwrap();
        assert!(matches!(
            db.begin_saved_restore(&record, 122),
            Err(StorageError::IncompleteHistory)
        ));
        assert_eq!(db.get_transaction("test").unwrap().as_ref(), Some(&record));
    }

    #[test]
    fn setting_operation_updates_keep_an_append_only_event_history() {
        let mut storage = store();
        let transaction_id = "operation-history";
        storage
            .create_intent(&intent(transaction_id))
            .expect("intent persists");
        storage
            .record_snapshots(transaction_id, &[snapshot()], 110)
            .expect("snapshot persists");

        let original = serde_json::json!({"power_plan":"balanced"});
        let proposed = serde_json::json!({"power_plan":"high-performance"});
        let applied = serde_json::json!({"power_plan":"high-performance"});
        storage
            .record_setting_operation(
                transaction_id,
                SettingOperationInput {
                    setting_id: "power.active_scheme",
                    original_value: &original,
                    proposed_value: &proposed,
                    applied_value: None,
                    status: "planned",
                    recorded_at_unix_ms: 120,
                },
            )
            .expect("planned operation persists");
        storage
            .record_setting_operation(
                transaction_id,
                SettingOperationInput {
                    setting_id: "power.active_scheme",
                    original_value: &original,
                    proposed_value: &proposed,
                    applied_value: Some(&applied),
                    status: "applied_verified",
                    recorded_at_unix_ms: 130,
                },
            )
            .expect("verified operation persists");

        let current = storage
            .setting_operations(transaction_id)
            .expect("current operation loads");
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].status, "applied_verified");
        assert_eq!(current[0].applied_value, Some(applied.clone()));

        let events = storage
            .setting_operation_events(transaction_id)
            .expect("operation event history loads");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].sequence + 1, events[1].sequence);
        assert_eq!(events[0].status, "planned");
        assert_eq!(events[0].applied_value, None);
        assert_eq!(events[1].status, "applied_verified");
        assert_eq!(events[1].applied_value, Some(applied));
    }

    #[test]
    fn records_rollback_as_a_state_only_operation() {
        let mut storage = store();
        storage
            .create_intent(&intent("rollback"))
            .expect("intent persists");
        storage
            .record_snapshots("rollback", &[snapshot()], 110)
            .expect("snapshot persists");
        storage
            .require_rollback("rollback", 120)
            .expect("rollback requirement persists");
        storage
            .mark_rolled_back("rollback", 130)
            .expect("rollback completion persists");
        assert!(
            storage
                .pending_transactions()
                .expect("pending transactions load")
                .is_empty()
        );
    }

    #[test]
    fn file_storage_uses_wal_and_persists_transaction_intents() {
        let database = TestDatabase::new();
        {
            let mut storage = Storage::open(&database.0).expect("file storage should initialize");
            let journal_mode: String = storage
                .connection
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .expect("SQLite should report a journal mode");
            assert_eq!(journal_mode, "wal");
            storage
                .create_intent(&intent("persistent"))
                .expect("intent should persist");
        }

        let storage = Storage::open(&database.0).expect("database should reopen");
        let record = storage
            .get_transaction("persistent")
            .expect("transaction lookup should succeed")
            .expect("persisted intent should exist");
        assert_eq!(record.state, TransactionState::Intent);
    }

    #[test]
    fn read_only_open_handles_legacy_schema_without_operation_history() {
        let database = TestDatabase::named("legacy-operation-history");
        {
            let mut storage = Storage::open(&database.0).expect("database should initialize");
            storage
                .create_intent(&intent("legacy-history"))
                .expect("legacy transaction should persist");
            storage
                .connection
                .execute_batch("DROP TABLE setting_operation_history")
                .expect("simulate a database from before operation history existed");
        }

        let storage =
            Storage::open_read_only(&database.0).expect("legacy database should open read-only");
        assert!(!storage.can_cancel_empty_intent("legacy-history").unwrap());
        assert!(matches!(
            Storage::open_for_restore(&database.0),
            Err(StorageError::IncompleteHistory)
        ));
        assert!(Storage::cancel_empty_intent(&database.0, "legacy-history", 4).is_err());
        assert!(!storage.has_recovery_tables().unwrap());
        assert!(
            storage
                .setting_operation_events("legacy-history")
                .expect("missing history table should be treated as empty")
                .is_empty()
        );
        assert!(
            storage
                .get_transaction("legacy-history")
                .expect("legacy transaction should remain readable")
                .is_some()
        );
    }

    #[test]
    fn read_only_open_does_not_create_databases_or_allow_writes() {
        let missing = TestDatabase::named("readonly-missing");
        assert!(Storage::open_read_only(&missing.0).is_err());
        assert!(!missing.0.exists());

        let database = TestDatabase::named("readonly-existing");
        {
            let mut storage = Storage::open(&database.0).expect("database should initialize");
            storage
                .create_intent(&intent("read-only"))
                .expect("test intent should persist");
        }

        let mut storage =
            Storage::open_read_only(&database.0).expect("existing database should open read-only");
        assert_eq!(
            storage
                .pending_transactions()
                .expect("pending records should remain inspectable")
                .len(),
            1
        );
        assert!(matches!(
            storage.create_intent(&intent("must-not-write")),
            Err(StorageError::Sqlite(_))
        ));
    }
}
