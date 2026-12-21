# Benchmarking

Benchmark claims require measured raw data. The system will support A/A and A/B/A/B designs, randomized block order, confidence intervals, outlier control, and condition recording.

`winopt-benchmark` accepts externally captured PresentMon JSON or CSV. It
requires timestamps and measured frame-time values, computes FPS summaries
from those records, and retains per-frame raw samples in each comparison
block. Empty, malformed, or invalid measurements are rejected; there is no
synthetic source or fabricated fallback.

A/A blocks represent two measurement periods with condition A. A/B blocks
represent distinct A and B periods in either order. These models do not claim
that a performance run was performed.

`winopt-optimizer::analyze_comparison` accepts validated A/B blocks from
`winopt-benchmark`, preserving their A/B condition labels even when measurement
order is reversed. `winopt-optimizer::analyze_ab` also accepts at least two
paired A/B blocks whose frame-time samples (and, optionally, latency samples)
are actual observations. Each block is reduced to its median, and paired
percent changes are bootstrapped across blocks to report the median and
2.5th/97.5th percentile interval. The seed makes resampling reproducible, not
measured data. Candidate generation requires explicit evidence identifiers
and creates investigation hypotheses, not setting changes. Scoring vetoes
candidates when the upper 95% interval exceeds configured frame-time or
latency regression guardrails.
