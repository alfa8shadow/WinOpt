use super::{BenchmarkError, FrameRecord};
use serde::Serialize;

/// Compare the CSV clock with cumulative frame intervals, independently of FPS.
#[derive(Debug, Serialize)]
pub struct CaptureCoverage {
    pub requested_seconds: u32,
    pub timestamp_span_s: f64,
    pub measured_frame_s: f64,
    pub drift_ms: f64,
    pub drift_limit_ms: f64,
    pub duration_ok: bool,
    pub consistent: bool,
}

impl CaptureCoverage {
    pub fn assess(frames: &[FrameRecord], seconds: u32) -> Result<Self, BenchmarkError> {
        if frames.len() < 2 || seconds == 0 {
            return Err(BenchmarkError::InvalidFrame(
                "need two timestamps and a positive duration".into(),
            ));
        }
        let first = &frames[0];
        first.validate()?;
        let mut total_ms = first.frame_time_ms;
        let mut leading_ms = 0.0;
        let mut trailing_ms = 0.0;
        let mut leading_peak = 0.0_f64;
        let mut trailing_peak = 0.0_f64;
        for pair in frames.windows(2) {
            let [a, b] = [&pair[0], &pair[1]];
            b.validate()?;
            let elapsed = (b.timestamp_seconds - a.timestamp_seconds) * 1000.;
            total_ms += b.frame_time_ms;
            if elapsed <= 0. || !elapsed.is_finite() || !total_ms.is_finite() {
                return Err(BenchmarkError::InvalidFrame(
                    "invalid capture timeline".into(),
                ));
            }
            // A timestamp can mark a frame start or its end. Keep the same
            // convention throughout the file, including across genuine stalls.
            leading_ms += elapsed - a.frame_time_ms;
            trailing_ms += elapsed - b.frame_time_ms;
            leading_peak = leading_peak.max(leading_ms.abs());
            trailing_peak = trailing_peak.max(trailing_ms.abs());
        }
        let span = frames[frames.len() - 1].timestamp_seconds - first.timestamp_seconds;
        let requested = f64::from(seconds);
        let drift_ms = leading_peak.min(trailing_peak);
        let drift_limit_ms = (requested * 10.).min(100.);
        let range = requested * 0.9..=requested * 1.1;
        Ok(Self {
            requested_seconds: seconds,
            timestamp_span_s: span,
            measured_frame_s: total_ms / 1000.,
            drift_ms,
            drift_limit_ms,
            duration_ok: range.contains(&span) && range.contains(&(total_ms / 1000.)),
            consistent: drift_ms <= drift_limit_ms,
        })
    }

    pub fn usable(&self) -> bool {
        self.duration_ok && self.consistent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frames() -> Vec<FrameRecord> {
        (0..1000)
            .map(|i| FrameRecord {
                timestamp_seconds: i as f64 / 100.,
                frame_time_ms: 10.,
                dropped: false,
            })
            .collect()
    }

    #[test]
    fn genuine_stalls_are_preserved_with_either_timestamp_convention() {
        for index in [499, 500] {
            let mut rows = frames();
            for row in &mut rows[500..] {
                row.timestamp_seconds += 0.4;
            }
            rows[index].frame_time_ms += 400.;
            assert!(CaptureCoverage::assess(&rows, 10).unwrap().usable());
        }
    }

    #[test]
    fn endpoints_cannot_hide_a_gap_or_inflated_frame_count() {
        let mut rows = frames();
        for row in &mut rows[300..] {
            row.timestamp_seconds += 0.4;
        }
        rows[800].frame_time_ms += 400.;
        let report = CaptureCoverage::assess(&rows, 10).unwrap();
        assert!(report.duration_ok);
        assert!(!report.consistent);
        assert!(!report.usable());
        assert!(!CaptureCoverage::assess(&frames(), 8).unwrap().usable());
        assert!(!CaptureCoverage::assess(&frames(), 12).unwrap().usable());
    }

    #[test]
    fn reject_invalid_clocks_and_singletons() {
        let mut rows = frames();
        assert!(CaptureCoverage::assess(&rows[..1], 10).is_err());
        rows[1].timestamp_seconds = 0.;
        assert!(CaptureCoverage::assess(&rows, 10).is_err());
        rows[1].timestamp_seconds = f64::NAN;
        assert!(CaptureCoverage::assess(&rows, 10).is_err());
    }
}
