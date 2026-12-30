# WinOpt CLI

All mutation commands require explicit approval.

```powershell
cargo run -p winopt-diag
cargo run -p winopt-diag -- --json
cargo run -p winopt-diag -- --presentmon-status
cargo run -p winopt-diag -- --processes
cargo run -p winopt-diag -- --candidates
cargo run -p winopt-diag -- --power-status
cargo run -p winopt-diag -- --profile-detect .\profiles
cargo run -p winopt-diag -- --benchmark .\capture.csv
cargo run -p winopt-diag -- --automatic-status --enabled --policy balanced
cargo run -p winopt-diag -- --automatic-run --enabled --approved `
  --presentmon "C:\Tools\PresentMon\PresentMon.exe" `
  --process-name game.exe --database .\winopt.db `
  --policy balanced --max-candidates 4 --timed 30 --repetitions 3 --settle-seconds 10
```

## Game-profile detection

Place versioned profile JSON files in a directory and run
`winopt-diag --profile-detect <directory>`. WinOpt scans running processes
and matches only exact full executable paths (case-insensitive). Invalid
profiles are reported instead of being silently loaded. Detection is
read-only: a match never applies a profile. Apply a selected profile
separately with `--profile-apply <file> --approved --database <file>`;
currently only profiles with a validated power-plan GUID have an implemented
reversible operation.

## Memory inventory

The `--json` diagnostics include physical total/available RAM. On Windows,
WinOpt also asks the read-only `GetPerformanceInfo` API for commit charge,
commit limit and system page size. If that API is unavailable, those fields
remain `null`; swap size is not substituted for commit data. The memory
provider never changes pagefile or compression settings.

## Network inventory

The `--json` diagnostics sample each reported network interface over a short
window and return total RX/TX byte counters plus observed bytes per second.
This is read-only interface telemetry. The portable sysinfo provider does not
enumerate TCP connection states or associate sockets with process IDs; those
fields remain empty until a dedicated OS-specific provider exists. No routing,
DNS, MTU or QoS settings are changed.

## CPU inventory

The `--json` diagnostics include a read-only CPU inventory snapshot. The
portable sysinfo provider reports the model, vendor, logical-processor indices
and per-logical-processor frequency when available. It intentionally leaves
physical-core mapping, NUMA placement, hybrid efficiency class and microcode
unknown; do not infer P-core/E-core placement from the processor list.

## Automatic power-plan sweep

Run from an elevated PowerShell session while connected to AC power. The
command requires --enabled, --approved, a PresentMon executable, exactly
one workload selector (--process-name or --process-id) and a transaction
database.

The automatic sweep tests only power plans already installed in Windows; it
does not edit the registry, disable services, change CPU affinity, modify GPU
driver policies or touch firmware. The default balanced policy tests up to
four plans; conservative tests one and low-risk tests two. Use
--max-candidates to lower the limit, but it cannot exceed the policy cap.

Each candidate uses the same measured baseline and A/A calibration followed by
counterbalanced paired A/B captures. After every trial, WinOpt verifies that
the original power plan is active before continuing. A candidate is eligible
only when the paired confidence bounds show an FPS and 1% low improvement and
the p95/p99 frame-time and frame-time-variance guardrails all pass. If a
candidate passes, WinOpt restores the original plan before testing the next
one, ranks the measured winners, and applies the best one through a separate
reversible transaction. If no candidate passes, the original plan remains
active.

The sweep stops on lost/unknown AC power, an independent power-plan change,
a capture/verification error or an unconfirmed rollback. It will not continue
to the next candidate after a failed experiment or a failed restore. This
automatic mode is a measured power-plan selector, not yet an automatic
all-settings Windows optimizer.

Power-plan changes:

```powershell
cargo run -p winopt-diag -- --power-set <GUID> --approved --database .\winopt.db
cargo run -p winopt-diag -- --power-restore <transaction-id> --approved --database .\winopt.db
```

Registry changes:

```powershell
cargo run -p winopt-diag -- --registry-status HKCU <key> <value>
cargo run -p winopt-diag -- --registry-set HKCU <key> <value> dword <number> --approved --database .\winopt.db
cargo run -p winopt-diag -- --registry-restore <transaction-id> --approved --database .\winopt.db
```

## Check the recorder and capture one process

Choose a trusted console executable. The paths below are examples. Run
`--presentmon-status` first. It invokes the executable with `--help`,
reads both output streams and reports the advertised options, version when
available, elevation and any blocker for timed PID capture. Some versions
return a nonzero help status. A compatible option list does not guarantee
ETW access or any frames from the selected game.

```powershell
cargo run -p winopt-diag -- --presentmon-status --executable "C:\Tools\PresentMon\PresentMon.exe"
```

For recording, use an elevated PowerShell session, a fresh CSV path and
the PID of the running game. WinOpt does not request elevation automatically.

```powershell
cargo run -p winopt-diag -- --capture-presentmon `
  --executable "C:\Tools\PresentMon\PresentMon.exe" `
  --output .\capture.csv --process-id <pid> --timed 60
```

Every recording gets a new `--session_name`. The console statistics switch
`--no_console_stats` is added when available. Keep other monitors running.
WinOpt will refuse a recorder that lacks named sessions. If the FrameView
build exits successfully with an empty file, check the PID and try the
standalone Intel PresentMon 2.6.1 console. Existing files are protected.
A cancelled or failed capture can leave an incomplete file. Use a new name
for the retry. Diagnostics include the session, exit status, CSV path and
a bounded excerpt of recorder output when available.

## Repeated experiment with persisted results

Run from an elevated PowerShell session. Choose the candidate GUID explicitly
from `--power-status`; WinOpt does not select a power plan silently.

```powershell
cargo run -p winopt-diag -- --experiment-run `
  --presentmon "C:\Tools\PresentMon\PresentMon.exe" `
  --process-name game.exe --candidate-power-plan <GUID> `
  --timed 30 --repetitions 3 --settle-seconds 10 `
  --capture-dir .\winopt-captures `
  --approved --database .\winopt.db
```

Use `--process-id` instead of `--process-name` when needed. The workflow
collects an initial baseline, A/A noise calibration, then counterbalanced
paired A/B captures. Each pair measures the original and candidate power
plans in a randomized order; the order counts differ by at most one and the
last pair finishes on the candidate plan for final verification. The system
waits `--settle-seconds` (default 10, allowed 1–120) before each capture so a
power-plan transition does not immediately contaminate its measurement.
Every benchmark session, operation transition and final decision are
persisted in SQLite.

The decision uses a seeded 5,000-resample paired bootstrap. A change is kept
only when FPS and 1% lows improve with confidence, A/A noise remains within
limits, and p95/p99 frame times plus frame-time variance stay within their
smoothness guardrails. Large regressions trigger rollback; uncertain results
are inconclusive and also trigger a guarded rollback. If the active power plan
changes independently during the experiment, WinOpt refuses to overwrite
that change.
