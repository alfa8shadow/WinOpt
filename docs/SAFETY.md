# Safety

WinOpt must be reversible by default.

- No registry or system-state change may occur without explicit user authorization.
- Security-related settings require explicit confirmation and must not be disabled automatically.
- Every setting needs a snapshot, intent, apply, verify, commit, and rollback path.
- Recovery must not execute arbitrary commands.
- Anti-cheat processes must not be modified or injected into.
- Stages 3–5 provide measurement parsing, inventory contracts, and transaction
  record/recovery-detection scaffolding only. They do not mutate Windows state
  or perform rollback operations.
- Stages 6–8 add evidence-based analysis, profile matching over supplied
  observations, and pure temporary-setting lifecycle contracts. The service
  defaults to process-observation-only mode; no Windows setting writer,
  process enumerator, or rollback executor is provided.
- Stages 9–10 add a read-only eframe/egui application and diagnostic CLI
  integration. GUI telemetry is locally measured; unavailable GPU, latency,
  profile, and benchmark sources are not fabricated. Restore Center and the
  CLI may inspect an existing transaction database through a read-only
  connection, but do not execute restore actions. No Windows settings are
  changed.
- A restore plan is only produced when the observed setting still equals the
  recorded temporary value; otherwise the transition is marked conflicted to
  avoid overwriting an intervening change.
- Candidates are investigation hypotheses, not recommendations to apply
  settings. A/B estimates use only supplied measured blocks and are not
  generated benchmark results.

## Settings writer coordination

On Windows, cooperating GUI and CLI writers acquire the same named auto-reset
event in the global namespace before opening the per-user file lock. The
first successful zero-time wait consumes the only signal. Other writers
fail immediately. An access error also prevents a write. Windows removes
the reservation once all handles close, including after process termination.
The guard spans verification and any compensation. A crash can still leave
a change pending in the journal. Closing the handle does not restore settings.

Older builds share only the per-user lock. External utilities do not
participate. Always check the current setting before a write or restore.
The reservation cannot order historical transactions in separate databases.
