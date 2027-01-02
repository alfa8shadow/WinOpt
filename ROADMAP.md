# WinOpt roadmap

Windows 11 x64 is the primary target. Keep the offline path usable on HDD systems and 4 GiB RAM. Performance targets need measurements on real machines. See [product requirements](docs/REQUIREMENTS.ru.md).

## Implemented in dev

- [x] Suspend adaptive process CPU sampling outside the game while retaining focus, exit and conflict checks. Restart with fresh counters.
- [x] Measure per-process CPU time and concurrent demand in both timed priority captures. Check job priority, process creation and power source. Warn about limited overlap, supply changes and incomplete sampling. CPU time does not measure work completed.

- [x] Add an opt-in CPU Sets session to Games. Offer automatic scheduling, performance cores, P/E separation for selected background jobs and manual physical cores. Verify process ownership, creation time, original sets and target IDs before applying. Restore defaults on focus loss, game exit and control pipe closure.
- [ ] Compare CPU Sets against Windows defaults on real hybrid hardware, including frame tails, focus transitions, protected games and background completion time.

- [x] Split Balanced AC EPP on hybrid systems across activation, preview and guided captures. Set class 0 to 100 and cap class 1 without raising its EPP, except for Work which retains a common target. Require independent original values for preview, consent, resume, measurement, journal and rollback. Old single-class approvals do not authorize a second class. Battery settings remain untouched.
- [ ] Validate real writes and rollback on a consented hybrid Windows system with unequal initial EPP values. Compare frame times with Boost held constant against the previous shared target.

- [x] Verify each selected background process against the caller's primary token in Rust without CIM. Recheck exact Windows creation timestamps between GUI preview and approval, then on the held worker handles. Never serialize user SIDs. Verify denial and ownership across accounts in an isolated Windows lab before release.

- [x] Optional aggregate CPU guard for adaptive background sessions on single-group Windows systems. Two samples at or above 75% to engage, four below 55% to release. Uses the existing focus heartbeat and native CPU times. An exited worker no longer resets the decisions for other jobs.
- [ ] Compare the aggregate guard with per-job gating and unchanged priority on a repeatable scene. Include workloads limited by a single core. Thresholds are experimental, disabled by default.

- [x] Share Windows aggregate CPU time sampling across the dashboard, device check and activity windows. Suppress inconsistent all-zero thread bars in the GUI. Per-thread attribution still requires working Windows counters.

- [x] Read-only CPU architecture, physical core count, visible logical processors, observed SMT and Intel hybrid flag. No per-core type inference or affinity writes.
- [x] Optional load-aware background priority in focused sessions. Sample held process CPU times on the existing heartbeat, gate each selected job independently and reset on focus loss. Fixed mode and timed comparisons remain separate.
- [ ] Validate the experimental 50% / 20% thread thresholds against unchanged and fixed priority in alternating repeatable runs. Record game frame tails, job completion time, helper overhead, power and thermal conditions. Do not enable by default without independent confirmation.
- [ ] Combine verified CPU policies with individual presets only after testing independent rollback, AC/DC transitions and per-workload regressions.
- [x] Read Windows CPU Sets on demand, count physical cores per efficiency class and processor group, and report visible SMT. Use system time deltas for the Windows device check on systems with up to 64 logical processors. No affinity changes.
- [x] Offer Balanced AC EPP plus PERFBOOSTMODE for four desktop presets, with explicit review, optional Boost control, paired journal and partial-apply recovery. Keep existing saved approvals EPP-only. Block out-of-order restores across both formats.
- [ ] Validate paired settings on isolated Windows hardware, including cancellation, AC loss, offline recovery and external edits. Compare EPP alone to EPP plus Boost with alternating A/A and A/B runs and independent confirmation. The current guided game comparison covers EPP alone. No performance gain established.
- [x] Add optional per-job EcoQoS to adaptive game sessions with identity and policy checks, focus-loss restoration and independent priority rollback.
- [ ] Compare adaptive sessions with and without EcoQoS on Windows 11 under measured contention. Record frame times and background completion times. Evaluate CPU Sets only against an unrestricted baseline.

- [x] Offer an opt-in foreground-aware session for up to four selected background jobs from Games, including WinRAR and graphical 7-Zip. Check every process before applying changes and isolate rollback failures. Verify Normal → BelowNormal while playing, restore on focus loss or pipe closure and stop on conflicts. Exercise transitions on the Windows test helper itself.

- [x] Check power, battery, CPU and RAM on demand from Diagnostics or `WinOpt.exe --diag --device-check` without collecting process names or device identifiers.
- [x] Flag observed changes in external power during game load and combined frame checks and suppress automatic suggestions for those runs.

- [x] Keep recent telemetry in a bounded queue on static pages. Wake the interface for the first sample, status changes and live views. Reject stale generations on pause or reconfiguration.

- [x] Open read-only process and frame checks, paired EPP captures and repeat studies directly from a preset. Keep review tied to the selected process instance, setting, recording method and journal.
- [x] Compare duration-weighted core, available RAM and game I/O in distinct intervals around long frames versus other intervals. Exclude ambiguous timing and incomplete I/O.
- [x] Report sampling worker CPU and peak memory separately in the process load report when the full window is available.

- [x] Verify that an older recovery journal cannot overwrite a newer conflicting EPP value in a separate database with an injected provider.

- [x] Support untimed work, performance, gaming and energy-saving AC profiles with optional one-shot timers, verified resume and separate Windows sign-in control.
- [x] Inject failures at all six EPP read boundaries for an energy-saving session and check retained snapshots and write counts.

- [x] Offer gaming and timed AC CPU presets with automatic journal management, optional sliders and inline help.

- [x] Package GUI, diagnostics and the Intel PresentMon 2.6.1 console in one Windows x64 file. Verify standalone recorder capabilities and cleanup in Windows CI.
- [x] Exercise failed EPP rollback and a concurrent external change during restoration with injected providers. Reopen the recovery journal after abrupt process exit.

- [x] Reserve the Windows settings writer across login sessions while retaining the per-user file lock for older copies.
- [x] Reject interrupted foreground trials, known generated frames and continuous loss of display timing during game comparisons.
- [x] Check A/A noise before changing power plans and require the same gain beyond noise for automatic confirmation.
- [x] Opt-in desktop and CLI Balanced AC EPP study with fresh controls, counterbalanced pairs, per-capture rollback and a separate confirmation pass.
- [x] Verify the original AC EPP and journal after an interrupted study. Attempt rollback before propagating a recorder panic during unwinding.
- [x] CPU and RAM sampling, GPU telemetry where supported, network interface rates and per-volume counters.
- [x] On-demand Windows counters, per-process GPU memory, process activity windows and single-target network measurements.
- [x] CSV/JSON timing summaries, long-frame episodes, GPU timing assessment, display percentiles and paired experiments.
- [x] Shared verified recovery for power trials and explicit power/registry restores. Persist original and proposed values before system writes.
- [x] Temporary game sessions, optional watcher, interruption handling and AC checks.
- [x] Desktop controls for theme, experience level, monitoring, process selection and cancellable power trials.
- [x] Atomic preparation of snapshots and proposed values, explicit closure of empty intents in GUI and CLI.
- [x] Select a single recorded process and swap chain in desktop and CLI summaries. Reject ambiguous CSV and JSON summaries.
- [x] Import Intel PresentMon 2.6.1 millisecond clocks and separate Present, GPU busy, wait, display, click and input timing distributions.
- [x] Probe advertised console switches, require independent ETW session names and reject empty or unreadable recordings in GUI and CLI.
- [x] PresentMon 2.x CPU timing, click and input percentiles, guard against mixed display timing origins.
- [x] Check timed capture duration and cumulative frame clock drift before comparing power plans or matching slow frames to system activity.
- [x] Pin one process by PID, name and start time for complete power experiments and automatic sweeps.
- [x] Repeat the leading power plan against a fresh baseline and require a shared gain. Restore each temporary trial before applying the confirmed plan.
- [x] Cancellable process load checks without elevation or PresentMon. Verify the selected process and show CPU, memory, I/O and background jobs in GUI and CLI.
- [x] Optional NVIDIA temperatures, graphics clocks and supported driver limit flags during load checks. Keep unavailable observations separate from inactive limits.
- [x] Record working sets at minimum available RAM, duration of low-memory observations and top process I/O. Show commit and physical disk counters on demand.
- [x] Single-capture quick check with approximate one-second core, RAM and background CPU observations for up to ten slow frames, GUI and CLI.
- [x] Show game and top background process I/O beside long frames. Match consecutive samples by PID and start time and reject counter resets.
- [x] Shared registry write and recovery path with timestamp-independent value checks, verified compensation and conflict tests.
- [x] Create application profiles from installed power plans and selected executables. Preserve existing files and require a matching preview for manual application.
- [x] Desktop controls for read-only detection, single temporary sessions and repeated watching. Verify reviewed profile data and signal stop when the desktop pipe closes.
- [x] Block saved restores superseded by later changes to the same setting within one journal. Check immutable planned values and snapshot order before rollback.
- [x] Independent GPU monitoring switch, suspended NVML session and fresh CPU, disk and network baselines after pause. Ignore samples queued before a monitoring change.
- [x] Desktop preferences, optional ten-second sampling, pause on focus loss or capture, event-driven tray and dashboard updates.
- [x] Opt-in CLI trial to temporarily lower one background encoder or archiver from Normal to BelowNormal. Preview by default, bounded lifetime and guarded readback.
- [x] Opt-in paired 30-second PresentMon captures before and during a background priority trial in GUI and CLI. Require verified restoration before reporting deltas.
- [x] Compare estimated click, input and display latency separately during priority trials. Skip sparse data and mismatched display sources.
- [x] Desktop background job picker with a separate preview, explicit one-shot approval, PID/start-time checks and cancellation.
- [x] Compare idle and game activity windows in GUI and CLI with duration-weighted CPU and per-process memory and I/O deltas.
- [x] Link measured background jobs to an optional priority preview by name, PID and start time. Show measured CPU and baseline delta when available.
- [x] Check the selected game before quick and automatic captures. Link aligned background CPU peaks near long frames to a separate job preview.
- [x] Separate pristine intents from incomplete legacy journals in GUI and CLI. Require a matching snapshot for restore review and open existing journals without migration.

## Next milestones in priority order

1. **Recovery and correctness.** Validate the machine reservation with separate Windows accounts, integrity levels and sessions. Test failures at every database transition and before/after system writes using injected providers. Do not retry unconfirmed restores automatically. Check conflicts across databases and recovery after forced shutdown.
2. **Capture validity.** Test simultaneous Intel and FrameView sessions on Windows, including cleanup after interruption. Check scene changes and calibrate clock drift limits with real captures. Validate process restarts with a real game in an isolated test session. CSV trial parsing already rejects mixed PIDs, conflicting swap chains and non-increasing timestamps within one file. Validate repeatability across different scenes and machines. Preserve raw observations and confidence bounds.
3. **Game diagnostics.** Validate quick-check timing on a live game and improve clock alignment. Identify possible CPU/GPU, disk, paging and thermal pressure. Treat correlations as hypotheses. Add ETW DPC/ISR driver attribution and input report timing with explicit consent and overhead checks.
4. **Practical optimization.** Add documented reversible candidates one at a time. Validate repeated EPP studies on a looped workload with AC power and a known recovery path. Validate priority trials on an isolated Windows machine, measure helper overhead and verify GUI cancellation with a controlled workload. Validate measured priority comparisons under repeatable load on an isolated machine. Restore on process exit. Respect CPU topology and application restrictions. Benchmark Windows responsiveness and professional workloads as well as games.
5. **Application experience.** Finish Russian and English messages including failure paths. Test tray wake, focus loss and preference persistence on a live desktop. Add onboarding, keyboard and scaling support. Visual review on real Windows, including small screens. Validate watcher lifecycle and tray exit with a controlled workload. Enable advanced options on demand.
6. **Compatibility and delivery.** Measure idle memory and CPU in release builds. Test Windows 10 separately, laptops on battery, AMD and Intel graphics, multi-GPU and low-memory machines. Validate recovery on isolated Windows test machines. Review dependency licensing, build a signed installer and portable package. Release only after testing.
7. **Later.** Opt-in batched startup update check, signed manifests, local learning keyed to hardware and software versions, driver comparisons, network load diagnostics. Pricing and paid profiles remain undecided.

## Test discipline

Run cargo fmt --all -- --check, cargo check --workspace, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace and cargo build --release --workspace. Registry integration tests use disposable HKCU fixtures. Use generated fixtures only in tests. Keep captures, databases and machine-specific diagnostics out of git.
