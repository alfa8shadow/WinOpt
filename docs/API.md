# API

Stage 0 establishes the setting-state and value contracts in `winopt-core`.

Stage 2 adds read-only host samples through `winopt-telemetry::sample` and an
NVML GPU probe through `winopt-gpu::probe`. CPU and memory samples contain values
reported by `sysinfo`; the CPU sample measures usage across two refreshes.
The GPU probe returns an available sample, an explicit unavailable result when
NVML cannot be used, or an unsupported result when no NVIDIA GPU is present.
GPU metrics unsupported by the device remain absent and are listed explicitly.

Additional public interfaces for tunables, frame sources, benchmarks,
transactions, and profiles will be documented as their crates are implemented.

Stage 3 exposes `winopt_benchmark::FrameSource`, PresentMon JSON/CSV parsers,
`FrameRecord`, `FpsRecord`, and raw-sample A/A or A/B block models. The parser
requires measured frame timing fields and never supplies fallback measurements.

Stage 4 crates expose inventory record types and read-only probe traits. No
Windows setting mutation is implemented.

Stage 5 exposes a SQLite WAL `winopt_storage::Storage`, a validated
`winopt_rollback::TransactionState` lifecycle, and
`winopt_recovery::detect_pending`. Recovery detection is observational only.

Stage 6–8 APIs are in `winopt_optimizer`, `winopt_profiles`, `winopt_network`,
`winopt_kernel`, and `winopt_service`. The optimizer accepts explicit
observations and validated measured benchmark comparisons (or paired
`AbBlock`s), returns median and percentile bootstrap intervals, and applies
explicit regression vetoes when scoring. Competitive, Balanced, GPU-bound,
and CPU-bound modes weight FPS, 1% lows, frame-time, and latency differently.
Profile detection requires caller-supplied observations and exact configured
executable paths.
`winopt_service::TemporaryTransition` only records a lifecycle and returns a
restore plan after checking the observed value; it performs no setting I/O.
The service defaults to `ProcessObservationOnly`.
