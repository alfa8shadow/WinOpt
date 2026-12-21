# WinOpt Performance Budget

WinOpt telemetry and UI work is designed to avoid becoming a game benchmarking
resource:

- CPU/memory/GPU telemetry is collected every 2 seconds.
- GUI repaint is requested once per second, not continuously.
- Live telemetry history is capped at 60 samples.
- The first CPU/GPU/memory sample may take additional startup time.
- SQLite operations run only for explicit imports, captures or settings.
- Benchmark capture is external and not continuous application polling.

These are implementation budgets, not measured benchmark claims. Before a
release, compare WinOpt overhead in an actual game benchmark with telemetry
sources enabled and disabled.
