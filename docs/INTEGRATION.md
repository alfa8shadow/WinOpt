# Application integration

## Desktop application

Build and launch the native eframe/egui application:

```powershell
cargo run -p winopt-gui
```

The GUI provides Dashboard, Hardware, CPU, GPU, Memory, Storage, Latency, Benchmark,
Optimizer, Profiles, Settings, History and Restore Center sections. CPU and
memory readings use a persistent `sysinfo` sampler on a dedicated worker
thread, with per-logical-processor utilization, used/available memory, and
per-volume read/write throughput. The same worker keeps a persistent network
counter sampler and shows per-interface RX/TX throughput in the Storage page.
Disk and network rates use actual OS counter deltas over the elapsed interval;
capacity information is refreshed less often to avoid unnecessary storage
queries. CLI JSON diagnostics also include a CPU inventory
snapshot with each logical processor's reported frequency; physical-core
mapping, NUMA placement, hybrid efficiency class and microcode stay explicitly
unknown until a platform-specific provider exists. The CLI memory inventory
reports physical RAM and, when available, Windows commit charge/limit through
GetPerformanceInfo; unavailable fields remain unknown rather than being
estimated from pagefile size. The CLI network inventory uses the same reusable per-interface counter
sampler and returns RX/TX totals and throughput. Neither GUI nor CLI infers
TCP connection states or process ownership from these counters. Samples are collected on a two-second cadence
without rebuilding sampler state or blocking the UI thread. Missed intervals are skipped rather than
queued as catch-up work. The GPU page lists all adapters reported by Windows,
including hybrid integrated/discrete configurations. NVML enriches matching
NVIDIA entries with utilization, VRAM and temperature where supported; AMD and
Intel inventory is retained, and unavailable live metrics remain unknown
rather than being fabricated. The slower WMI inventory is cached rather than
queried on every telemetry interval.

The GUI can launch a PresentMon capture, inspect registry values, apply an
explicitly approved power plan, and restore recorded power/registry operations
through transaction safeguards. The Restore Center itself opens an existing
database read-only. The CLI report from --restore-db also lists closable_intents
and reviewable_restores by transaction ID. Closing an empty intent only updates
the journal after rechecking the original state event and absence of snapshots,
operations and operation history under a write lock. Restore review requires
a single matching snapshot and a supported operation. Restoring requires
separate approval and a check of the live setting. Restore commands do not
create missing files or migrate older databases. A database without the
operation history table remains available for inspection only in these flows.

The Optimizer page performs read-only
candidate assessment and explicit reversible power-plan operations. Repeated
paired experiments and the bounded automatic power-plan sweep are currently
available through the diagnostic CLI, not as background GUI automation.

On Windows, the GUI creates a system-tray icon. A left click opens the main
window; a right click opens the bilingual **Открыть WinOpt / Open WinOpt** and
**Выход / Exit WinOpt** menu. Closing the main window hides it in the tray
rather than terminating the process. The Exit command fully quits WinOpt.

The Settings page includes **Start WinOpt with Windows (hidden in the tray)**.
When enabled, WinOpt writes only its own value under the current user's
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` key, using the
current executable path, the `--background` argument and a WinOpt-specific
ownership marker. The setting is read back from that key on every launch, so
it remains selected after a reboot.
No administrator permission or Windows service is required. If the executable
is moved, the GUI reports that the saved path is stale so the entry can be
refreshed. If another command already owns the WinOpt value name, WinOpt
refuses to overwrite or delete it. If tray creation fails during a background
launch, the application shows its main window instead of remaining invisible.

## Diagnostic CLI

```powershell
cargo run -p winopt-gui -- --diag
cargo run -p winopt-gui -- --diag --json
cargo run -p winopt-gui -- --diag --processes
cargo run -p winopt-gui -- --diag --power-status
cargo run -p winopt-gui -- --diag --benchmark .\capture.csv
cargo run -p winopt-gui -- --diag --benchmark .\capture.json --format json
cargo run -p winopt-gui -- --diag --restore-db .\winopt-transactions.db
```

Controlled power-plan commands:

```powershell
cargo run -p winopt-gui -- --diag --power-status
cargo run -p winopt-gui -- --diag --power-set <GUID> --approved --database .\winopt.db
cargo run -p winopt-gui -- --diag --power-restore <transaction-id> --approved --database .\winopt.db
```

Registry inspection and reversible registry writes:

```powershell
cargo run -p winopt-gui -- --diag --registry-status HKCU <key> <value>
cargo run -p winopt-gui -- --diag --registry-set HKCU <key> <value> dword <number> --approved --database .\winopt.db
cargo run -p winopt-gui -- --diag --registry-restore <transaction-id> --approved --database .\winopt.db
```

Every mutation command requires explicit `--approved`. Power-plan changes
snapshot the original active scheme in SQLite, apply the selected installed
GUID, verify the result and retain a transaction ID for restoration. Registry
writes preserve the original value and data type before changing it, then
verify or roll back the mutation. Do not treat a successful command exit as a
replacement for checking the recorded verification/rollback state.

PresentMon capture and experiment runs need an elevated shell where required
by the installed PresentMon/ETW version:

```powershell
cargo run -p winopt-gui -- --diag --capture-presentmon `
  --executable "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" `
  --output .\capture.csv --process-name game.exe --timed 60
```

A repeated experiment with an explicit candidate power plan:

```powershell
cargo run -p winopt-gui -- --diag --experiment-run `
  --presentmon "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" `
  --process-name game.exe --candidate-power-plan <GUID> `
  --timed 30 --repetitions 3 --settle-seconds 10 `
  --approved --database .\winopt.db
```

The experiment performs baseline and A/A captures followed by randomized,
counterbalanced paired A/B captures. It waits for the configured settle period,
checks the active plan before and after captures, persists every session and
operation transition to SQLite, and uses paired bootstrap confidence intervals.
Only a statistically supported improvement that passes the smoothness checks
can be kept. Inconclusive or regressive results trigger a guarded restore
attempt; an independent power-plan change is never overwritten.

## Automatic measured power-plan sweep

The CLI can test the existing power schemes returned by powercfg and
select a measured winner:

```powershell
cargo run -p winopt-gui -- --diag --automatic-run --enabled --approved `
  --presentmon "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" `
  --process-name game.exe --database .\winopt.db `
  --policy balanced --max-candidates 4 --timed 30 --repetitions 3 --settle-seconds 10
```

Run elevated and on verified AC power. WinOpt reads AC-line status through
the Windows `GetSystemPowerStatus` API; an unknown result stops the sweep.
The sweep captures one baseline/A/A calibration, performs paired A/B captures
for each selected power-plan candidate and restores the original scheme
between tests. A winning scheme is
applied only after every candidate has been measured, with a new reversible
transaction. The final choice must pass the same confidence and smoothness
criteria used by the individual experiment: average FPS and 1% lows must
improve, while p95/p99 frame time and frame-time variance remain within bounds.

--policy conservative|low-risk|balanced limits the number of schemes
examined to one, two or four respectively. --max-candidates can lower that
cap. WinOpt stops rather than continuing if the AC state becomes unknown, a
user/other process changes the active plan, an experiment fails or a restore
cannot be confirmed. At present this automatic workflow applies only to
existing Windows power schemes; other Windows settings remain explicit,
individually measured operations.

## Data and safety model

- Benchmark files and SQLite transaction data remain local by default.
- All mutation commands require explicit approval.
- Original settings are snapshotted before an operation is applied.
- The active setting is checked before rollback to avoid overwriting a change
  made independently by the user or another application.
- Hardware APIs that are unavailable are reported as unavailable; they are not
  populated with guessed values.
- The GUI's Restore Center is read-only inspection; specific approved rollback
  actions remain explicit controls and CLI commands.
- The append-only SQLite operation history retains each state transition while
  the current-operation table stores the latest recovery state.
- Read-only inspection remains compatible with existing databases that do not
  yet contain the operation-history table.

## Dependencies and release build

The workspace requires Rust 1.95 or newer. The GUI uses the eframe/egui 0.31
series, `tray-icon 0.24.1` for the Windows tray icon and `winreg 0.56.0` for
the current-user startup entry. The GUI no longer starts a Tokio runtime for
telemetry; a dedicated worker thread samples the persistent system telemetry
provider.

Validate the optimized workspace profile:

```powershell
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
cargo audit
```

The release profile uses link-time optimization and symbol stripping. A
successful release build confirms compilation and linking; it is not itself a
benchmark proving faster Windows or game performance.

## Timed capture quality

Quick checks expose a coverage object. Use the summary only if duration_ok
and consistent are both true. The timestamp span and summed frame times
must each cover 90–110% of the requested duration. WinOpt computes the
maximum absolute cumulative clock discrepancy for both frame-start and
frame-end timestamp conventions and takes the smaller maximum. The current
tolerance is 1% of the requested duration capped at 100 ms. This heuristic
requires validation on live captures and cannot detect scene changes.

Unreliable quick checks retain raw measurements and omit load matching.
Power comparisons reject these captures before scoring. Accepted sessions
store coverage alongside the active power plan in configuration_snapshot.

## Process selection for timed checks

The GUI supplies --expect-game <start-unix-s> <executable-name> together
with --process-id for quick checks and automatic power comparisons. The
runner checks the selection before capture. The CLI flag is optional.
Quick reports include game_name and game_started_unix_s alongside pid.
The top_other_cpu observation includes started_unix_s. These fields help
match the same instances in the desktop picker. Start times have one-second
resolution. A matching report never authorizes a priority change.

## Measured background priority trial

With --background-trial, --measure-presentmon <exe> opts into two sequential
30-second captures. A preview checks prerequisites only. An approved run
requires a timeout of 50–600 seconds. The helper is asked to restore as
soon as recording ends. Its internal reason cancelled indicates that the
controller closed the input pipe, including normal early release after
the second capture. An actual user cancellation suppresses the comparison.

On success the measured mode emits one priority_comparison JSON object
with normal and below_normal records, raw CSV paths, timing summaries,
coverage, verified restore and delta_during_minus_before. Positive frame
time deltas indicate slower frames. Each record requires 1000 frames.
This exploratory pair does not establish a causal improvement. Test the
complete helper and recorder lifecycle on an isolated Windows machine.

### Latency in priority comparisons

The latency object has independent display, click_to_photon and
input_to_photon entries. Only status measured carries before and during
P95 values, counts, source, and signed P50 and P95 deltas in milliseconds.
Each delta is the second value minus the first. Other statuses are missing,
mixed_origin and insufficient. Display timing requires matching origins and
90% frame coverage in each capture. Input and click estimates each need at
least 40 valid events per capture. This reporting threshold does not imply
statistical confidence. These estimates never affect automatic selection.

### Ordering saved restores

The read-only --restore-db report includes blocked_by_newer, mapping a
pending transaction ID to a later unresolved or committed transaction
for the same setting. Snapshot event sequence determines order within
one database. Cancelled and rolled-back entries release earlier changes.
Registry setting IDs are compared using SQLite NOCASE (ASCII).

Before restoring a saved operation, an immediate SQLite transaction
checks the reviewed record, the planned and latest operation events and
the order of snapshots. A stale record cannot enter rollback_required.
Immediate compensation after a failed write still uses the original
in-memory snapshot, including when journal writes fail. This check
cannot detect changes in other databases or all external edits.
