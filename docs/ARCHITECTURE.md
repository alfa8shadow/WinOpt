# Architecture

WinOpt is organized as a Cargo workspace. Initial crates establish the foundation and shared contracts.

## Process boundaries

- `winopt-gui`: native eframe/egui user process for live diagnostics, graphs,
  profiles, and reports. The current GUI is strictly read-only.
- `optimizer-svc`: privileged service limited to approved operations and transaction recovery.
- `optimizer-recovery`: restricted recovery executable for unfinished transactions.

The GUI and service communicate through a named pipe protected by ACLs and strictly typed allow-listed messages.

## Stage 0

Stage 0 provides workspace configuration, shared setting states, initial CLI output, lint settings, and build documentation.

## Stage 3: benchmarking

`winopt-benchmark` reads external PresentMon JSON or CSV frame records through
`FrameSource`. FPS summaries are derived from supplied frame times; raw samples
remain attached to A/A and A/B blocks. No benchmark samples are synthesized.

## Stage 4: read-only inventories

`winopt-registry`, `winopt-services`, `winopt-scheduler`, `winopt-memory`,
`winopt-interrupts`, `winopt-cpu`, and `winopt-capabilities` provide inventory
records and probe interfaces. This stage defines contracts, not concrete
Windows probes or setting writers.

## Stage 5: transaction records and recovery discovery

`winopt-storage` stores transaction intents, original-value snapshots, state
history, and transaction states in SQLite WAL mode. `winopt-rollback` enforces
the state graph. `winopt-recovery` only identifies pending transactions; it
does not apply settings or execute rollback actions.

## Stages 6–8: evidence, profiles, and observation-only service contracts

`winopt-optimizer` generates investigation candidates only when matching
observations are supplied. It computes paired block-level A/B changes and
deterministic 95% percentile bootstrap intervals from measured values; it does
not synthesize runs. Competitive, Balanced, GPU-bound, and CPU-bound modes score
measured outcomes, while the upper confidence bound for 95th-percentile frame
time and latency can veto a candidate for regression. The mode weights trade
average FPS, 1% lows, frame time, and latency differently rather than treating
higher resource utilization as an improvement.

`winopt-profiles` matches explicitly configured executable paths against
caller-supplied process observations. `winopt-network`, `winopt-cpu`,
`winopt-gpu`, `winopt-memory`, `winopt-scheduler`, and `winopt-kernel` expose
observation or inventory contracts, not tuning operations. No kernel module,
hook, or driver-control code is provided.

`winopt-service` defaults to process-observation-only mode. Its temporary
setting lifecycle is a pure plan/state contract: it preserves the original
value, checks the observed temporary value before proposing restoration, and
detects conflicts. There is no system-setting writer, process enumerator,
service endpoint, or rollback executor in this stage. No Windows settings are
changed.

## Stages 9–10: read-only GUI and CLI integration

`winopt-gui` presents Dashboard, Hardware, CPU, GPU, Memory, Latency,
Benchmark, Optimizer, Profiles, Settings, History, and Restore Center sections.
CPU/memory plots and the session history contain only locally sampled values;
unavailable sources are labeled rather than populated with placeholders.
Restore Center may inspect a user-selected existing transaction database via a
read-only connection, but cannot apply a restore. The CLI exposes live
diagnostics, PresentMon input summaries, and read-only pending-record
inspection. Neither application has a Windows setting writer, privileged
service connection, process enumerator, or rollback executor.
