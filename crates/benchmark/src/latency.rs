//! Descriptive timing comparisons only. These never enter the optimizer score.
use super::{TimingDistribution, TimingReport};
use serde::Serialize;

/// A floor for exploratory P95 reporting, not a significance test.
pub const MIN_INPUT_OBSERVATIONS: usize = 40;

#[derive(Debug, Serialize)]
pub struct LatencyComparison {
    pub display: Comparison,
    pub click_to_photon: Comparison,
    pub input_to_photon: Comparison,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Comparison {
    Missing,
    MixedOrigin,
    Insufficient,
    Measured {
        source: &'static str,
        before_count: usize,
        during_count: usize,
        before_p95_ms: f64,
        during_p95_ms: f64,
        delta_p95_ms: f64,
        delta_p50_ms: f64,
    },
}

fn compare(
    source: &'static str,
    before: Option<&TimingDistribution>,
    during: Option<&TimingDistribution>,
    minimum: [usize; 2],
) -> Comparison {
    let (Some(a), Some(b)) = (before, during) else {
        return Comparison::Missing;
    };
    if a.count < minimum[0] || b.count < minimum[1] {
        return Comparison::Insufficient;
    }
    Comparison::Measured {
        source,
        before_count: a.count,
        during_count: b.count,
        before_p95_ms: a.p95_ms,
        during_p95_ms: b.p95_ms,
        delta_p95_ms: b.p95_ms - a.p95_ms,
        delta_p50_ms: b.p50_ms - a.p50_ms,
    }
}

impl LatencyComparison {
    pub fn between(a: &TimingReport, b: &TimingReport) -> Self {
        let minimum = [a.frames, b.frames].map(|n| (n - n / 10).max(1));
        let display = match (
            &a.cpu_to_display,
            &a.present_to_display,
            &b.cpu_to_display,
            &b.present_to_display,
        ) {
            (Some(x), None, Some(y), None) => compare("cpu_to_display", Some(x), Some(y), minimum),
            (None, Some(x), None, Some(y)) => {
                compare("present_to_display", Some(x), Some(y), minimum)
            }
            (None, None, _, _) | (_, _, None, None) => Comparison::Missing,
            _ => Comparison::MixedOrigin,
        };
        Self {
            display,
            click_to_photon: compare(
                "click_to_photon",
                a.click_to_photon.as_ref(),
                b.click_to_photon.as_ref(),
                [MIN_INPUT_OBSERVATIONS; 2],
            ),
            input_to_photon: compare(
                "input_to_photon",
                a.input_to_photon.as_ref(),
                b.input_to_photon.as_ref(),
                [MIN_INPUT_OBSERVATIONS; 2],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn timing(count: usize, ms: f64) -> Option<TimingDistribution> {
        Some(TimingDistribution {
            count,
            p50_ms: ms / 2.,
            p95_ms: ms,
            p99_ms: ms,
        })
    }

    #[test]
    fn require_same_display_source_and_coverage_in_both_runs() {
        let mut a = TimingReport::from_metrics(&[]);
        a.frames = 101;
        a.cpu_to_display = timing(91, 15.);
        let mut b = a.clone();
        b.cpu_to_display = timing(90, 10.);
        assert_eq!(
            LatencyComparison::between(&a, &b).display,
            Comparison::Insufficient
        );
        b.cpu_to_display = timing(91, 10.);
        assert!(matches!(
            LatencyComparison::between(&a, &b).display,
            Comparison::Measured {
                source: "cpu_to_display",
                delta_p95_ms: -5.,
                delta_p50_ms: -2.5,
                ..
            }
        ));
        b.present_to_display = timing(101, 12.);
        assert_eq!(
            LatencyComparison::between(&a, &b).display,
            Comparison::MixedOrigin
        );
        b.cpu_to_display = None;
        assert_eq!(
            LatencyComparison::between(&a, &b).display,
            Comparison::MixedOrigin
        );
    }

    #[test]
    fn sparse_clicks_never_borrow_other_input_samples() {
        let mut a = TimingReport::from_metrics(&[]);
        a.click_to_photon = timing(39, 7.);
        a.input_to_photon = timing(40, 8.);
        let mut b = a.clone();
        b.click_to_photon = timing(45, 5.);
        b.input_to_photon = timing(100, 10.);
        let pair = LatencyComparison::between(&a, &b);
        assert_eq!(pair.display, Comparison::Missing);
        assert_eq!(pair.click_to_photon, Comparison::Insufficient);
        assert!(matches!(
            pair.input_to_photon,
            Comparison::Measured {
                source: "input_to_photon",
                before_count: 40,
                during_count: 100,
                delta_p95_ms: 2.,
                ..
            }
        ));
    }
}
