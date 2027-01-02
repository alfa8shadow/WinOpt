# WinOpt CLI

Launch WinOpt.exe without arguments for the desktop. Use the same binary for diagnostics. In PowerShell, pipe the output of the Windows GUI build, e.g. `.\WinOpt.exe --diag --json | Out-String`.

On Windows x64, recording commands and `--presentmon-status` default to the embedded Intel PresentMon 2.6.1 console. To measure temporary CPU or background trials, specify `--measure-presentmon @builtin` (quote `'@builtin'` in PowerShell). An explicit recorder path overrides the bundled copy. See [desktop packaging](DESKTOP.ru.md).

All mutation commands require explicit approval.

```powershell
cargo run -p winopt-gui -- --diag
cargo run -p winopt-gui -- --diag --json
cargo run -p winopt-gui -- --diag --presentmon-status
cargo run -p winopt-gui -- --diag --processes
cargo run -p winopt-gui -- --diag --candidates
cargo run -p winopt-gui -- --diag --power-status
cargo run -p winopt-gui -- --diag --profile-detect .\profiles
cargo run -p winopt-gui -- --diag --benchmark .\capture.csv
cargo run -p winopt-gui -- --diag --automatic-status --enabled --policy balanced
cargo run -p winopt-gui -- --diag --automatic-run --enabled --approved `
  --presentmon "C:\Tools\PresentMon\PresentMon.exe" `
  --process-name game.exe --database .\winopt.db `
  --policy balanced --max-candidates 4 --timed 30 --repetitions 3 --settle-seconds 10
```

## Game-profile detection

Place versioned profile JSON files in a directory and run
`WinOpt.exe --diag --profile-detect <directory>`. WinOpt scans running processes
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
cargo run -p winopt-gui -- --diag --power-set <GUID> --approved --database .\winopt.db
cargo run -p winopt-gui -- --diag --power-restore <transaction-id> --approved --database .\winopt.db
```

Registry changes:

```powershell
cargo run -p winopt-gui -- --diag --registry-status HKCU <key> <value>
cargo run -p winopt-gui -- --diag --registry-set HKCU <key> <value> dword <number> --approved --database .\winopt.db
cargo run -p winopt-gui -- --diag --registry-restore <transaction-id> --approved --database .\winopt.db
```

## Select a stream in a saved file

The CSV and JSON summary commands require one recorded process and one
swap chain. For a system-wide trace, copy the identifiers from the file,
even if the game has since exited. The same filters are available under
**Process and swap chain selection** on the desktop Benchmark page.

```powershell
.\WinOpt.exe --diag --benchmark .\capture.csv --process-id <recorded-pid> --swap-chain "<SwapChainAddress>"
```

Omit the swap chain if the process has only one. Matching is case-insensitive.
The report counts only selected rows. A missing match or an ambiguous stream
produces an error. Trials still check the entire original recording and
cannot use these filters to remove unwanted frames.

## Check the recorder and capture one process

Choose a trusted console executable. The paths below are examples. Run
`--presentmon-status` first. It invokes the executable with `--help`,
reads both output streams and reports the advertised options, version when
available, elevation and any blocker for timed PID capture. Some versions
return a nonzero help status. A compatible option list does not guarantee
ETW access or any frames from the selected game.

```powershell
cargo run -p winopt-gui -- --diag --presentmon-status --executable "C:\Tools\PresentMon\PresentMon.exe"
```

For recording, use an elevated PowerShell session, a fresh CSV path and
the PID of the running game. WinOpt does not request elevation automatically.

```powershell
cargo run -p winopt-gui -- --diag --capture-presentmon `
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
cargo run -p winopt-gui -- --diag --experiment-run `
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

## Balanced AC EPP on hybrid processors

A preview such as `WinOpt.exe --diag --cpu-epp-trial 15` reads the [Windows EPP settings](https://learn.microsoft.com/windows-hardware/customize/power-settings/options-for-perf-state-engine-perfenergypreference).
When `class1_required` is true, the default CLI target applies to PERFEPP and PERFEPP1. Add `--hybrid-p-cap 15` to set PERFEPP to 100 and PERFEPP1 to the lower of its original value and 15. Use the same flag for preview and application. On single-class CPUs the positional target still applies.
Approval requires both `--expected-ac <original_ac>` and `--expected-ac1 <current_ac1>`, even if one class is already at the target. For a single class omit `--expected-ac1`. Re-run the preview after any mismatch.
Each original is verified independently on restore. Only the Balanced scheme's AC settings are in scope.

## Repeated Balanced AC EPP study

Use this option or **Extended EPP study** in the desktop Balanced CPU trial
for a repeatable foreground workload such as a
looped demo. A study tests one user-selected AC processor energy preference
on the built-in Balanced plan. Choose an integer from 0 to 100. A lower
value can increase heat and power use. The study leaves battery preferences
alone and never retains a candidate. The existing single-pair command
without `--study` remains available for exploration.

A cancelled or failed study exits with a nonzero status. The CLI emits a
`study_stopped` JSON event on stdout only if all attempted trials completed
successfully, the journal has no pending transactions and a fresh read matches
the original AC EPP. A rollback can complete before the CSV is accepted, so
`completed_trials` includes that rollback even if import fails. This event
makes no performance claim. If verification is missing, inspect the recovery
journal and current EPP before retrying.

Use `--processes` to identify the game by `pid`, `started_unix_s` and `name`.
Skip entries whose start time is zero. Fill the placeholders, then run a preview from an
elevated PowerShell session with a trusted PresentMon console executable.

```powershell
$study = @('--cpu-epp-trial', '<candidate>', '--study',
  '--until-exit', '<pid>', '<start-unix-s>', '<game.exe>',
  '--measure-presentmon', 'C:\Tools\PresentMon\PresentMon.exe',
  '--max-fps-loss', '1')
.\WinOpt.exe --diag @study
```

Check `original_ac`, the target, AC supply and Balanced status. To explicitly
authorize the series, replace the placeholder with that original value and
supply a persistent journal. Use the same arguments as in the preview.

```powershell
# Single class
.\WinOpt.exe --diag @study --expected-ac <original_ac> --database .\winopt.db --approved
# Two classes
.\WinOpt.exe --diag @study --expected-ac <original_ac> --expected-ac1 <current_ac1> --database .\winopt.db --approved
```

Return to the game within 15 seconds. Each capture follows five seconds
of settling and records 30 seconds. Each pass has three baseline captures,
four A/A controls, then four balanced pairs. A qualifying result gets a
second independent pass in reversed order. Allow about nine minutes per
pass plus recorder startup and analysis. There are at most 30 captures and
eight temporary changes. Use Ctrl+C for cancellation and wait for recovery.

Each candidate uses a separate journal entry. WinOpt verifies restoration
before analysing the candidate CSV. Unstable controls stop a pass before
its first candidate. Failure, cancellation or loss of the selected game or
AC power ends the study. If recovery is unverified, review the journal
before another attempt. Raw files stay under `winopt-captures`.

The JSON report includes ordered observations, transaction IDs, A/A noise,
paired confidence bounds and the confirmation result. `Keep` is the
statistical outcome for one pass. Check `confirmed_gain` for repeated
evidence and `verified_final_ac` for the final setting. A budget above 1%
(up to 10%) requires an improvement in display latency beyond control noise.
Do not infer physical input latency from these software estimates.
