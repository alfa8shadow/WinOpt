# Stage 9–10 application integration

## Desktop application

Build and launch the native eframe/egui application with:

```powershell
cargo run -p winopt-gui
```

The GUI's status bar and Settings section identify the application as **LIVE —
READ-ONLY**. CPU and memory samples are collected from `sysinfo` every two
seconds. The NVIDIA GPU probe reports metrics only when NVML supplies them.
Hardware and OS fields that cannot be detected remain unknown; unsupported or
unavailable telemetry is labeled, never filled with example values. The History
section is a bounded, in-memory view of samples collected in this GUI session.

The panels for Latency, Benchmark, Optimizer, Profiles, and Restore Center do
not imply an active measurement or an applied optimization. Latency and process
observations are not wired to live sources; benchmarking requires an external
PresentMon capture; optimizer analysis requires explicit measured A/B blocks.
Restore Center can inspect an existing WinOpt database supplied by the user,
using a read-only SQLite connection. It only detects pending records and never
executes restore actions.

## Diagnostic CLI

```powershell
cargo run -p winopt-diag
cargo run -p winopt-diag -- --json
cargo run -p winopt-diag -- --benchmark .\capture.csv
cargo run -p winopt-diag -- --benchmark .\capture.json --format json
cargo run -p winopt-diag -- --restore-db .\winopt-transactions.db
```

Controlled power-plan commands:

```powershell
cargo run -p winopt-diag -- --power-status
cargo run -p winopt-diag -- --power-set <GUID> --approved --database .\winopt-transactions.db
cargo run -p winopt-diag -- --power-restore <transaction-id> --approved --database .\winopt-transactions.db
```

Power-plan writes use `powercfg`, snapshot the active scheme in SQLite, verify
the proposed scheme, and support exact restoration through the transaction ID.

Real PresentMon capture:

```powershell
cargo run -p winopt-diag -- --capture-presentmon `
  --executable "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" `
  --output .\capture.csv --process-name game.exe --timed 60
```

Diagnostics report live CPU/memory readings, detected hardware/OS information,
and the GPU probe result. The benchmark command summarizes frame data from the
specified PresentMon input and rejects invalid or missing measurements. The
restore inspection command opens an existing database read-only and lists
pending transaction records; it does not change database contents or Windows
settings. All commands are observational.

## Verified dependencies and release build

GUI dependencies are pinned to compatible egui 0.31 releases: `eframe 0.31.1`
and `egui_plot 0.31.0` (both declare Rust 1.81). The async runtime
`tokio 1.48.0` declares Rust 1.71; `tracing 0.1.41` and
`tracing-subscriber 0.3.20` declare Rust 1.63 and 1.65 respectively. These
minimums are below the workspace's Rust 1.85 floor.

Validate the optimized workspace profile on the current toolchain:

```powershell
cargo build --workspace --release
```

The release profile uses one codegen unit, thin LTO, and symbol stripping. This
build check validates compilation/linking in that profile; it is not a
performance benchmark.


## Повторяемый эксперимент

CLI поддерживает эксперимент baseline/A-A/candidate с сохранением всех
PresentMon-сессий в SQLite:

\`\`\`powershell
cargo run -p winopt-diag -- --experiment-run \`
  --presentmon "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" \`
  --process-name game.exe --candidate-power-plan <GUID> \`
  --timed 30 --repetitions 3 --approved --database .\winopt.db
\`\`\`

Запускай из повышенного PowerShell. Укажи установленный GUID схемы питания и
ровно один идентификатор процесса: \`--process-name\` или \`--process-id\`.
Калибровка A/A выполняет не менее четырёх замеров, исходное и изменённое
состояния — от трёх до десяти. Неопределённый результат не сохраняет изменение.
Откат выполняется только когда кандидат всё ещё активен; независимые изменения
не перезаписываются.
