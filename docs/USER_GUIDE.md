# WinOpt User Guide

## Launch

```powershell
cargo run -p winopt-gui
```

Or launch `target/release/winopt-gui.exe`.

## Safety

Telemetry is local. WinOpt never silently requests elevation or disables
security infrastructure. Mutating operations require explicit approval.

## Benchmarking

Select a running process, PresentMon executable and duration in Benchmark.
PresentMon capture requires an elevated shell. The imported CSV is validated
before metrics are shown.

## Restore

Use Restore Center or the CLI transaction inspection command with an existing
SQLite database. Pending and completed operations remain visible without
discarding an uncertain state.
