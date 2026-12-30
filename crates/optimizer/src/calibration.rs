//! Reuse the exact same A/A thresholds before a trial and in final scoring.
use super::{
    AnalysisError, InputTiming, MAX_ACCEPTABLE_AA_FPS_NOISE_PERCENT,
    MAX_ACCEPTABLE_AA_P95_NOISE_PERCENT, MAX_ACCEPTABLE_AA_P99_NOISE_PERCENT,
    MAX_ACCEPTABLE_AA_VARIANCE_NOISE_PERCENT, RepetitionResult, paired_aa_noise,
    paired_aa_noise_nonnegative, validate_repetition,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ControlNoise {
    pub average_fps_percent: f64,
    pub low_fps_percent: f64,
    pub p95_frametime_percent: f64,
    pub p99_frametime_percent: f64,
    pub variance_percent: f64,
    pub display_percent: Option<f64>,
    pub input_percent: Option<f64>,
    pub click_percent: Option<f64>,
}

impl ControlNoise {
    pub fn assess(
        baseline: &[RepetitionResult],
        aa: &[RepetitionResult],
    ) -> Result<Self, AnalysisError> {
        if baseline.len() < 3 || aa.len() < 4 || !aa.len().is_multiple_of(2) {
            return Err(AnalysisError::InsufficientBlocks);
        }
        let first = &baseline[0];
        for sample in baseline.iter().chain(aa) {
            validate_repetition(sample)?;
            if sample.display_from_cpu != first.display_from_cpu
                || sample.display_p95_ms.is_some() != first.display_p95_ms.is_some()
                || sample
                    .display_p95_ms
                    .is_some_and(|v| !v.is_finite() || v <= 0.)
            {
                return Err(AnalysisError::InvalidComparison);
            }
        }
        let series = |get: fn(&RepetitionResult) -> f64| aa.iter().map(get).collect::<Vec<_>>();
        let input = |get: fn(&RepetitionResult) -> Option<InputTiming>| {
            aa.iter()
                .map(|r| {
                    get(r)
                        .filter(|v| v.observations >= winopt_benchmark::MIN_INPUT_OBSERVATIONS)
                        .map(|v| v.p95_ms)
                })
                .collect::<Option<Vec<_>>>()
                .as_deref()
                .map(paired_aa_noise)
                .transpose()
        };
        Ok(Self {
            average_fps_percent: paired_aa_noise(&series(|r| r.average_fps))?,
            low_fps_percent: paired_aa_noise(&series(|r| r.one_percent_low_fps))?,
            p95_frametime_percent: paired_aa_noise(&series(|r| r.p95_frametime_ms))?,
            p99_frametime_percent: paired_aa_noise(&series(|r| r.p99_frametime_ms))?,
            variance_percent: paired_aa_noise_nonnegative(&series(|r| r.frametime_variance_ms2))?,
            display_percent: aa
                .iter()
                .map(|r| r.display_p95_ms)
                .collect::<Option<Vec<_>>>()
                .as_deref()
                .map(paired_aa_noise)
                .transpose()?,
            input_percent: input(|r| r.input_timing)?,
            click_percent: input(|r| r.click_timing)?,
        })
    }

    pub fn acceptable(&self) -> bool {
        self.average_fps_percent <= MAX_ACCEPTABLE_AA_FPS_NOISE_PERCENT
            && self.low_fps_percent <= MAX_ACCEPTABLE_AA_FPS_NOISE_PERCENT
            && self.p95_frametime_percent <= MAX_ACCEPTABLE_AA_P95_NOISE_PERCENT
            && self.p99_frametime_percent <= MAX_ACCEPTABLE_AA_P99_NOISE_PERCENT
            && self.variance_percent <= MAX_ACCEPTABLE_AA_VARIANCE_NOISE_PERCENT
            && [self.display_percent, self.input_percent, self.click_percent]
                .into_iter()
                .flatten()
                .all(|n| n <= 5.)
    }
}

/// Only improvements clearing the corresponding confidence and A/A margin
/// can confirm a previous trial. Two unrelated wins cannot confirm each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct SupportedGains {
    pub fps: bool,
    pub display: bool,
    pub p95: bool,
    pub p99: bool,
}

impl SupportedGains {
    pub fn overlaps(self, other: Self) -> bool {
        (self.fps && other.fps)
            || (self.display && other.display)
            || (self.p95 && other.p95)
            || (self.p99 && other.p99)
    }

    pub fn any(self) -> bool {
        self.fps || self.display || self.p95 || self.p99
    }
}
