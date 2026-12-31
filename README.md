# WinOpt

WinOpt is an open-source, evidence-driven Windows performance optimizer for
Windows 10 and 11. It combines hardware discovery, live telemetry, PresentMon
benchmarking, reversible setting transactions and statistical experiment
analysis.

WinOpt is not a universal tweaker. It must discover supported capabilities,
explain candidates, require explicit approval and preserve exact rollback state.

## Launch

Open **WinOpt.exe**. The desktop starts a background copy of the same executable for diagnostics and reversible operations. Keep the application running in the tray for game detection. Frame recording still uses external PresentMon.

## Development status

The project has working power-plan and documented registry transaction
backends, SQLite history, external PresentMon capture support and a native
egui interface. Privileged service infrastructure, all-subsystem automatic
tuning, firmware operations and integrated latency capture are not yet complete.

No security feature is disabled automatically.

## Supported platforms

The implementation is intended for Windows 10/11 x64 and dynamically detects
CPU/RAM/OS telemetry plus every GPU adapter reported by Windows. NVIDIA live
utilization, VRAM and temperature are sampled through NVML where supported;
AMD/Intel adapters remain visible with unsupported live metrics left unknown.

Unavailable APIs, absent drivers and unsupported features are reported rather
than fabricated.

## CLI examples

See [CLI documentation](docs/CLI.md). Mutating commands require explicit
approval and generally require a SQLite transaction database.

PresentMon capture may require administrator/elevated privileges. WinOpt
reports elevation requirements and does not silently request elevation.

## Privacy

The desktop app saves theme, expert mode, monitoring, GPU polling, slow sampling and
pause-on-focus-loss in `%APPDATA%\WinOpt\desktop.json`. Language stays in
`locale.json`. Neither file stores approvals or game paths. The tray wakes
the app on click or menu commands. Dashboard samples trigger repaints instead
of a permanent one-second polling loop. Manual and automated captures suspend
dashboard sampling, as do minimized and hidden windows. On-demand recording
and diagnostic jobs run independently of the dashboard switch.

Live GPU polling can be disabled separately in Settings. It defaults to on
for compatibility. The monitor releases its NVML session on pause and reuses
the static adapter inventory. On resume it refreshes CPU, disk and network
baselines and waits one complete interval before displaying rates. Samples
from a previous monitoring interval are discarded.

WinOpt has no telemetry upload. Transaction databases and benchmark files stay
local unless the user exports or publishes them.

## Applications

- `crates/gui`: native eframe/egui desktop app with Dashboard, Hardware, CPU,
  GPU, Memory, Storage, Latency, Benchmark, Optimizer, Profiles, Settings,
  History and Restore Center sections. Storage shows per-volume capacity and
  disk I/O, plus per-interface network RX/TX rates; user-level Windows startup
  and system-tray controls are available on Windows builds.
- `crates/diag-cli`: live diagnostics, approved power-plan apply/restore,
  PresentMon capture/summarization, profile commands, and transaction history.
- `crates/telemetry`, `crates/gpu`, `crates/hardware`, `crates/osinfo`: live
  CPU/memory/disk telemetry, all Windows-reported GPU adapters, and NVIDIA
  NVML metrics where available; unsupported vendor metrics remain unavailable.
- `crates/benchmark`: real external PresentMon capture and CSV/JSON parsing,
  measured A/A or A/B comparison contracts.
- `crates/power`: native Windows power scheme discovery and verification with a powercfg fallback. Changes use powercfg.
- `crates/optimizer`, `crates/profiles`: evidence-gated investigation and
  explicit executable-path matching contracts.
- `crates/storage`, `crates/rollback`, `crates/recovery`: SQLite WAL transaction
  records, original/proposed/applied values, state transitions and rollback.
- Remaining inventory crates define read-only observation and inventory
  contracts; they are not setting writers or privileged system services.

## Development

```powershell
cargo fmt --check
cargo check --workspace
cargo test --workspace
cargo build --workspace --release
```

Launch WinOpt or use its built-in diagnostics:

```powershell
cargo run -p winopt-gui
cargo run -p winopt-gui -- --diag --json
```

## Release package

Create a Windows x64 package and SHA-256 checksums:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\package-release.ps1 -Version v0.1.0
```

The package is written to `release/WinOpt-v0.1.0-windows-x64.zip` with
`release/SHA256SUMS.txt`. Extract the ZIP and launch `WinOpt.exe`.

See [integration documentation](docs/INTEGRATION.md) for CLI commands,
measurement input requirements, and verified dependency versions.

## Status and limitations

- Real power-plan and REG_DWORD operations are connected to SQLite transactions.
- Real `GameDVR\AppCaptureEnabled` was changed from `0` to `1` and restored to
  `0` on the target machine; both verification and exact rollback succeeded.
- Running process detection, optimization candidates and process-based
  PresentMon CLI capture are implemented.
- Read-only `--json` diagnostics include CPU model/vendor and per-logical-
  processor frequency where exposed by the OS provider, plus physical RAM and
  Windows commit charge/limit where the OS API exposes them, and read-only
  per-interface network throughput counters.
- Create an application profile in Profiles using a selected process or
  an absolute executable path and an installed power plan. Desktop exports
  only create new JSON files. Manual application is system-wide and checks
  the reviewed contents again. See [game sessions](docs/GAME_SESSION.ru.md).
- Profiles also supports a single temporary session or repeated watching
  every 15 seconds. Read-only detection is the default. Temporary switching
  requires explicit approval and AC power. Stop the watcher before editing.
- Versioned profiles can be matched against the exact full paths of running
  executables with the read-only `--profile-detect <dir>` command; applying
  a profile remains a separate approved operation.
- CLI experiment workflow performs repeated baseline and A/A noise calibration,
  then randomized counterbalanced paired A/B captures with a 5,000-resample
  bootstrap. It persists per-session captures and setting-operation events,
  applies smoothness guardrails and uses guarded keep/rollback decisions.
  Candidate power plans are explicit.
- `--background-trial <game-pid> <background-pid> <background.exe>` previews a
  temporary CPU priority change for one explicitly selected encoding or archive
  job. The GUI offers the same trial under Optimizer after a read-only
  preview. The CLI requires `--approved` for changes. See [limits and recovery](docs/LATENCY.ru.md#приоритет-фоновой-задачи).
- `--game-load --process-id <pid>` samples the selected process for 15 seconds
  without elevation or PresentMon. Reports CPU, memory, process I/O and up to
  five other CPU users. Add `--gpu` for opt-in device-wide NVIDIA temperatures,
  graphics clocks and driver-reported thermal and software power limits.
  No frame or latency estimates. Also available in Optimizer.
- `--quick-check --presentmon <exe> --process-id <pid>` records one 30-second
  diagnostic capture with approximate per-second CPU, memory and process I/O
  context for long frames. Each aligned window reports game_io and top_other_io
  as read and write byte deltas. Process counters may include cached and
  non-disk activity. No power plan changes. The GUI offers this separately from
  in-depth comparison. See [timing and privacy notes](docs/LATENCY.ru.md).
- --automatic-run performs an approved, AC-powered measurement sweep of
  installed Windows power plans only. It runs baseline/A/A plus paired A/B
  captures and verifies restoration after every trial. The best eligible plan
  gets a fresh baseline, A/A and paired A/B comparison. Only a repeated gain
  on a common metric with consistent display timing and all guardrails passing
  can be applied. See [measurement details](docs/LATENCY.ru.md).
- The Optimizer page can start a cancellable measured power-plan sweep using
  the built-in diagnostic worker. Pick a running process in Benchmark,
  use a repeatable scene and explicitly approve the trial. A session requires
  a compatible PresentMon build, adequate AC and capture permissions.
- Use `--compare-activity idle.json game.json` with two UTF-8 reports from
  this version's `--activity` on the same PC. The GUI can retain the first
  observation in memory. Only matching process instances get individual deltas.
- Use `--activity 15` for a bounded local process report, `--counters` for Windows
  counters and `--link-test 127.0.0.1 5` for a loopback-only ICMP smoke test.
  Results may contain process names. Keep them private.
- Registry writes and recovery use the same guarded implementation in the
  desktop app and CLI. Observation timestamps remain in the audit trail but
  do not count as changes. If a failed write left the proposed value in place,
  recovery checks it again before restoring and reading back the snapshot.
  An unrelated value blocks recovery. Review conflicting transactions manually.
- A per-user file lock serializes power and registry writers. Unfinished
  operations appear in Restore Center. Verify the database and settings
  before confirming a restore. Older builds cannot read the new cancelled state.
- See [roadmap](ROADMAP.md) and [Russian requirements](docs/REQUIREMENTS.ru.md).

- Native GUI and CLI are compiled and launchable.
- One reversible Windows power-plan operation has been applied and rolled back
  on the target machine. The original High Performance scheme was verified as active.
- PresentMon capture can start an installed PresentMon executable with caller
  supplied process/timing arguments and parse the resulting real CSV.
- Automatic measured selection is currently limited to installed Windows
  power plans. Registry, CPU scheduling, GPU policy, services, firmware and
  other system-wide settings are not part of the automatic apply loop yet.
- Privileged named-pipe service and a complete background service are not
  implemented.
- The GUI's own per-user startup registration and system-tray integration are
  implemented; left-click opens the window, right-click exposes Open/Exit, and
  the integration does not enable or modify startup entries for other apps.
- GUI charts and in-session history contain only samples collected on this
  machine. Missing or unsupported metrics are reported as such, not estimated.
- Integrated DPC/ISR/ETW latency analysis, automatic optimization of registry,
  CPU/GPU, services, firmware and other Windows subsystems, privileged service
  communication and a complete background service are not implemented.
- PresentMon file analysis accepts external CSV/JSON; the experiment workflow
  can also launch an installed PresentMon executable for timed captures.
- Restore Center itself inspects an existing transaction database read-only.
  Explicit approved power-plan and registry rollback commands are implemented;
  this does not mean every pending record is automatically restored.

[Сравнение задержек и измерений вне игр](docs/LATENCY.ru.md)

[Игровые сессии и управление фоновой нагрузкой](docs/GAME_SESSION.ru.md)

## Windows Balanced

Open Optimizer and refresh the plans. Select Balanced, review the target,
approve the change and apply. Keep the transaction database and ID for
restore. An active or missing Balanced plan requires no write. WinOpt
identifies the standard scheme by GUID even when renamed. It does not
recreate missing schemes or reset customized settings.

Use WinOpt.exe --diag --power-status to inspect installed schemes. Both
--power-set balanced --approved --database <file> and the experiment
option --candidate-power-plan balanced accept the alias. Automatic
comparisons skip the active scheme and try Balanced first when available.
