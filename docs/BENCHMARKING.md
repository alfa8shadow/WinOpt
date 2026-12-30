# Benchmarking

Benchmark claims require measured raw data. WinOpt does not synthesize frame
measurements or substitute estimated FPS for a missing capture.

`winopt-benchmark` accepts externally captured PresentMon JSON or CSV. It
requires timestamps and measured frame-time values, computes FPS summaries
from those records, and retains per-frame raw samples in each comparison
block. Empty, malformed, or invalid measurements are rejected; there is no
synthetic source or fabricated fallback.

A/A blocks compare two periods under the same condition and quantify
measurement noise. A/B blocks represent distinct conditions in either order.
The benchmark model preserves condition labels even when capture order is
reversed.

`winopt-optimizer::analyze_comparison` accepts validated A/B blocks from
`winopt-benchmark`. `analyze_ab` and
`evaluate_paired_statistical_experiment` accept paired measurements and
bootstrap the within-pair percentage changes, preserving the relationship
between each original/candidate measurement. The seed makes resampling
reproducible; it does not create evidence.

## Repeated CLI experiment

The `--experiment-run` command now executes the full measured sequence:

1. Capture repeated baseline samples under the original power plan.
2. Run an A/A calibration with at least four samples to estimate environmental
   noise.
3. Capture counterbalanced A/B pairs. Each pair measures both the original and
   candidate power plan; order is randomized while the number of A→B and B→A
   pairs remains balanced (difference no greater than one).
4. Wait for the configured settle period before **each** sample and verify the
   active power plan before and after the capture.
5. Calculate a deterministic 5,000-resample paired bootstrap and persist all
   captures, operation transitions and the decision in SQLite.

The default settle period is 10 seconds and can be changed with
`--settle-seconds` (1–120). Each capture duration is controlled by
`--timed`.

Before the first change, WinOpt rejects excessive control noise and
inconsistent display timing sources. Eligible gains include both average
and 1% low FPS improving together, lower P95 or P99 frame time, or lower
display latency. Each gain must clear its confidence bound and A/A margin.
Low FPS, frame time, variance, display and sufficiently sampled input
measurements have independent regression limits. Significant regressions
trigger guarded rollback. An unrelated power-plan change is never overwritten.

This experiment tests one explicitly selected power-plan candidate. It is not
a universal system-tuning loop and it does not silently select or apply other
Windows settings.

## Automatic power-plan selection

The --automatic-run command reuses the same measured experiment for a
bounded set of installed Windows power schemes. It requires verified AC power,
an explicitly selected workload and an elevated PresentMon capture context.
Each candidate is compared with the same original scheme, and the original is
verified active again between trials. Only candidates whose paired confidence
bounds pass all smoothness guardrails are ranked; the leading candidate
must reproduce at least one of the same gains beyond control noise in a
fresh experiment before a separate reversible application. Failed captures,
external power-plan changes or unconfirmed restores stop the sweep.

This workflow deliberately does not extrapolate its results to registry,
scheduler, service, firmware or GPU-driver settings. Each of those requires
its own evidence model and rollback implementation before automatic application.

## Intel PresentMon 2.6.1 and legacy captures

Use the default clock when exporting a CSV. WinOpt converts the millisecond
clock `TimeInMs` to seconds for the timeline and uses `MsBetweenPresents`
for application FPS, including presents that never reached the screen.
`CPUStartTimeInMs` and the older `CPUStartTime` are fallback clocks in
milliseconds. Explicit seconds remain seconds. Raw QPC ticks require an
external frequency and cannot be substituted for seconds. The 2.6.1
`--qpc_time_ms` layout has a special case. When `CPUStartQPCTimeInMs`
and `MsBetweenPresents` are both present, the Intel CSV writer writes the
Present timestamp in milliseconds under the `TimeInSeconds` heading.
WinOpt distinguishes this layout by its columns, without guessing from
the magnitude of a timestamp.

`MsBetweenDisplayChange` measures the preceding display interval.
`MsUntilDisplayed` starts at Present, whereas `DisplayLatency` starts at CPU
frame start. Input and click distributions use separate positive observations
from displayed frames. Missing observations stay missing. A sparse click
distribution cannot establish physical input lag. An absent display timing
alone cannot confirm that a frame was dropped.

GPU total time includes wait. The GPU diagnostic requires measured busy
time and compares it with frame intervals. Total time alone cannot establish
GPU saturation. CPU and GPU busy, wait, GPU start
latency, display intervals and signed render completion offsets have separate
distributions. Compare trials with a consistent runtime, presentation mode,
clock and swap chain in the same repeatable scene.

See the [2.6.1 console guide](https://github.com/GameTechDev/PresentMon/blob/v2.6.1/README-ConsoleApplication.md)
and [CSV writer](https://github.com/GameTechDev/PresentMon/blob/v2.6.1/PresentMon/CsvOutput.cpp).


## Foreground and display continuity

Switch back to the game within 15 seconds when starting a quick check or
a comparison. During recording, WinOpt samples the visible foreground
window's owner about twice a second. A different PID, minimized window or
unavailable observation invalidates a comparison. The quick check withholds
frame-to-load attribution if foreground evidence is incomplete. Standalone
CSV import and direct recording do not require a live foreground window.

Trials require a consistent presentation stream and application frames when
`FrameType` is available. If display timing columns exist, at least one
second of continued presents without any evidence of display invalidates
the trial. Gaps over 250 ms restart that check so a single long frame cannot
trigger it. These are conservative screening thresholds pending calibration.
A missing observation alone does not establish a dropped frame. The raw CSV
is retained, including genuine stalls. These checks cannot identify arbitrary
scene changes, menus or brief focus switches between observations.
