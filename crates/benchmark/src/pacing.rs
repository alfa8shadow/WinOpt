use super::PresentMonFrameMetrics;
use serde::Serialize;

#[derive(Debug, Serialize, Clone)]
pub struct Spike {
    pub timestamp_seconds: f64,
    pub frametime_ms: f64,
    pub gpu_ms: Option<f64>,
    pub display_ms: Option<f64>,
}
#[derive(Debug, Serialize, Clone, Default)]
pub struct Pacing {
    pub median_ms: Option<f64>,
    pub threshold_ms: Option<f64>,
    pub long_frames: usize,
    pub episodes: usize,
    pub over_50_ms: usize,
    pub worst: Vec<Spike>,
}
impl Pacing {
    pub fn analyze(frames: &[PresentMonFrameMetrics]) -> Self {
        let mut times: Vec<_> = frames.iter().map(|m| m.frame.frame_time_ms).collect();
        let mut result = Self {
            over_50_ms: times.iter().filter(|x| **x >= 50.).count(),
            ..Self::default()
        };
        if times.len() < 120 {
            return result;
        }
        let mid = times.len() / 2;
        let median = *times.select_nth_unstable_by(mid, f64::total_cmp).1;
        let limit = (median * 2.5).max(16.67);
        result.median_ms = Some(median);
        result.threshold_ms = Some(limit);
        let mut previous = false;
        for m in frames {
            let slow = m.frame.frame_time_ms >= limit;
            if slow {
                result.long_frames += 1;
                if !previous {
                    result.episodes += 1;
                }
                if result.worst.len() < 10 || result.worst[9].frametime_ms < m.frame.frame_time_ms {
                    result.worst.push(Spike {
                        timestamp_seconds: m.frame.timestamp_seconds,
                        frametime_ms: m.frame.frame_time_ms,
                        gpu_ms: m.gpu_time_ms,
                        display_ms: m
                            .until_displayed_ms
                            .or(m.cpu_to_display_ms)
                            .filter(|v| !m.frame.dropped && *v > 0.),
                    });
                    result
                        .worst
                        .sort_by(|a, b| b.frametime_ms.total_cmp(&a.frametime_ms));
                    result.worst.truncate(10);
                }
            }
            previous = slow;
        }
        result
    }
}
#[test]
fn clusters_adjacent_spikes_and_limits_timeline() {
    let csv = format!(
        "TimeInSeconds,MsBetweenPresents\n{}",
        (0..200)
            .map(|i| format!(
                "{i},{}\n",
                match i {
                    9 | 10 => 80,
                    111 => 60,
                    _ => 8,
                }
            ))
            .collect::<String>()
    );
    let frames = super::parse_presentmon_metrics_csv(csv.as_bytes()).unwrap();
    let report = Pacing::analyze(&frames);
    assert_eq!(
        (report.long_frames, report.episodes, report.over_50_ms),
        (3, 2, 3)
    );
    assert_eq!(report.worst[2].timestamp_seconds, 111.);
    assert!(Pacing::analyze(&frames[..90]).threshold_ms.is_none());
}
