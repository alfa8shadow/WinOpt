//! Input timing can veto a change but cannot justify keeping it on its own.
use super::{
    AnalysisError, BootstrapEstimate, PairedRepetitionResult, RepetitionResult,
    bootstrap_paired_median, paired_aa_noise, percent_change,
};
use serde::{Deserialize, Serialize};
use winopt_benchmark::{MIN_INPUT_OBSERVATIONS, TimingDistribution};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InputTiming {
    pub observations: usize,
    pub p95_ms: f64,
}

impl From<&TimingDistribution> for InputTiming {
    fn from(t: &TimingDistribution) -> Self {
        Self {
            observations: t.count,
            p95_ms: t.p95_ms,
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InputGuard {
    #[default]
    Insufficient,
    Incomplete,
    Measured {
        delta_percent: BootstrapEstimate,
        aa_noise_percent: Option<f64>,
    },
}

impl InputGuard {
    pub fn allows_keep(self) -> bool {
        match self {
            Self::Insufficient => true,
            Self::Incomplete => false,
            Self::Measured {
                delta_percent: d,
                aa_noise_percent: n,
            } => {
                d.lower_95.is_finite()
                    && d.upper_95.is_finite()
                    && d.lower_95 <= d.median
                    && d.median <= d.upper_95
                    && d.upper_95 <= 2.
                    && n.is_none_or(|v| (0.0..=5.).contains(&v))
            }
        }
    }

    pub(super) fn regression(self) -> bool {
        matches!(self,Self::Measured{delta_percent:d,aa_noise_percent:Some(n)} if n<=5. && d.lower_95>2.+n)
    }

    pub(super) fn assess(
        aa: &[RepetitionResult],
        pairs: &[PairedRepetitionResult],
        source: fn(&RepetitionResult) -> Option<InputTiming>,
        resamples: usize,
        seed: u64,
    ) -> Result<Self, AnalysisError> {
        let read = |r: &RepetitionResult| {
            source(r)
                .filter(|v| v.observations >= MIN_INPUT_OBSERVATIONS)
                .map(|v| v.p95_ms)
        };
        let control = aa.iter().map(read).collect::<Option<Vec<_>>>();
        let original = pairs
            .iter()
            .map(|p| read(&p.original))
            .collect::<Option<Vec<_>>>();
        // Sparse inputs are common. Only expect full coverage if the control
        // series or every original block establishes it. Never cherry-pick pairs.
        if control.is_none() && original.is_none() {
            return Ok(Self::Insufficient);
        }
        let candidate = pairs
            .iter()
            .map(|p| read(&p.candidate))
            .collect::<Option<Vec<_>>>();
        let (Some(a), Some(b)) = (original, candidate) else {
            return Ok(Self::Incomplete);
        };
        let changes = a
            .into_iter()
            .zip(b)
            .map(|(x, y)| percent_change(x, y))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::Measured {
            delta_percent: bootstrap_paired_median(&changes, resamples, seed)?,
            aa_noise_percent: control.as_deref().map(paired_aa_noise).transpose()?,
        })
    }
}
