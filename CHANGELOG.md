# Changelog

## Unreleased

- Added display-time confidence bounds, guarded FPS tradeoffs, long-frame episodes, and a per-stream validation path for measured trials.
- Added user-initiated network checks, Windows performance counters and bounded process activity reports.
- Added a cancellable desktop power comparison, process search, light and dark themes, basic and expert navigation and Russian control labels.
- Added game session monitoring, temporary plans and explicit opt-in for changes. Suspended GUI probes when hidden.
- Added write-ahead operation records, conflict-aware recovery, per-user writer exclusion and a terminal cancelled state for abandoned pre-write operations.
- Restored missing CSV and JSON adapters and corrected CPU brand reporting.


- Persistent low-overhead CPU and memory telemetry with per-logical-processor utilization.
- Added a read-only sysinfo CPU inventory provider for the CLI, including logical-processor frequency while leaving unavailable core/NUMA/hybrid/microcode details unknown.
- Added read-only physical-memory and Windows commit-charge inventory; unsupported counters stay unknown and are never inferred from swap size.
- Added reusable per-interface network RX/TX counters to the CLI and GUI Storage page; throughput uses the elapsed counter interval and does not infer TCP/PID ownership.
- Raised the declared Rust MSRV to 1.95 to match sysinfo 0.40.5's crate metadata.
- GUI telemetry runs on a cancellable worker thread and reuses system counters instead of rebuilding sampler state each cycle.
- Updated SQLite and JSON dependencies to patched releases; removed the GUI Tokio runtime dependency.
- Added an append-only SQLite event journal for setting-operation transitions while retaining the latest operation snapshot for recovery queries.
- Read-only restore/history views remain compatible with older databases that predate the operation-event table.
- Optimizer scoring now has hard vetoes for 1% low FPS, p95/p99 frametime and frametime-variance regressions.
- Repeated experiments refuse to accept changes when A/A noise exceeds conservative FPS and p99 frametime limits.
- PresentMon CSV/JSON parsing and external capture launcher.
- SQLite benchmark and experiment persistence.
- Power-plan discovery, application, verification and rollback.
- Registry snapshot and rollback primitives.
- Bootstrap and A/A experiment analysis foundations.
- Repeated baseline/A/A/candidate PresentMon workflow with per-session SQLite persistence and guarded rollback.
- Native GUI and diagnostic CLI.
- Public documentation and Windows CI.
- The optimizer supports paired-block bootstrap analysis with counterbalanced capture-order validation and separate confidence intervals for 1% low FPS, p95/p99 frame times and frame-time variance.
- The CLI experiment now uses randomized, balanced A/B pairs with a configurable settle interval before each capture; candidate decisions are based on paired confidence intervals.
- Removed the GUI direct power-plan interrupt path that bypassed transaction rollback; GUI restoration now uses the persisted, guarded transaction workflow only.
- Use PowerShell 5.1-compatible AC-line detection through GetSystemPowerStatus for notebook-safe automatic power-plan selection.
- Added a persistent Windows startup toggle that registers only WinOpt under the current user Run key and launches with --background.
- Added a system-tray icon with Open and Exit actions; closing the main window hides it in the tray, while tray Exit fully terminates the application.
- Startup registration verifies the written command, uses a WinOpt-specific ownership marker, protects conflicting Run values, and reports stale executable paths.
- Added an approved automatic sweep of installed Windows power plans: verified AC power, common baseline/A/A, counterbalanced paired captures, restoration between candidates and guarded application of the measured winner.
- Automatic power-plan selection stops on external state changes, unknown AC power, failed captures or unconfirmed rollback; it does not apply unmeasured registry, CPU, GPU, service or firmware changes.
- A left click on the tray icon opens WinOpt; right click opens the bilingual Open/Exit menu. Tray click routing has unit coverage for left/right buttons and icon ownership.
- Automatic power-plan selection reads Windows AC-line state through `GetSystemPowerStatus`; unknown or failed readings stop automatic changes.
- Added per-volume disk capacity and interval read/write throughput from sysinfo OS counters, refreshed without rebuilding telemetry state; the GUI has a dedicated Storage section.
- Added read-only performance-profile detection against exact executable paths for all valid JSON profiles in a configured directory. A match does not apply or switch a profile.
- GPU inventory now retains all Windows-reported adapters and enriches matching NVIDIA devices through NVML, including hybrid iGPU+dGPU systems. Unsupported AMD/Intel live metrics remain explicitly unavailable; WMI inventory is cached once rather than queried on every telemetry sample.
