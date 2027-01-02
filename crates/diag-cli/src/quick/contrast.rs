// Sampling windows overlap several frames. Count each window once and exclude
// ambiguous boundaries from both groups, even if a single spike touches both.
use super::{Load, Value, json};

#[derive(Default)]
struct Group {
    count: usize,
    seconds: f64,
    core: f64,
    available: f64,
    game_bytes: f64,
    game_seconds: f64,
}
impl Group {
    fn add(&mut self, w: &Load) {
        let dt = w.to - w.from;
        self.count += 1;
        self.seconds += dt;
        self.core += f64::from(w.peak_core) * dt;
        self.available += w.available as f64 * dt;
        if let Some(io) = w.io.game {
            self.game_bytes += io.bytes() as f64;
            self.game_seconds += dt;
        }
    }
    fn report(&self) -> Value {
        // Never substitute zero for missing process counters.
        let rate = (self.game_seconds == self.seconds).then_some(self.game_bytes / self.seconds);
        json!({"windows":self.count,"seconds":self.seconds,"peak_core_percent":self.core/self.seconds,
          "available_bytes":self.available/self.seconds,"game_bytes_per_second":rate})
    }
}
pub(super) fn compare(
    load: &[Load],
    spikes: &[f64],
    first: f64,
    last: f64,
    slack: f64,
) -> Option<Value> {
    if !(0.0..=1.).contains(&slack)
        || !first.is_finite()
        || !last.is_finite()
        || first >= last
        || !spikes.is_sorted()
        || spikes.iter().any(|t| !(*t >= first && *t <= last))
    {
        return None;
    }
    let mut near = Group::default();
    let mut rest = Group::default();
    let mut previous = 0.;
    for w in load {
        if !w.from.is_finite() || !w.to.is_finite() || w.from < previous || w.to <= w.from {
            return None;
        }
        previous = w.to;
        if w.from < first + slack
            || w.to > last
            || !(0.5..=2.).contains(&(w.to - w.from))
            || !(0.0..=100.).contains(&w.peak_core)
        {
            continue;
        }
        let inside = spikes.partition_point(|&t| t < w.from);
        let possible = spikes.partition_point(|&t| t + slack < w.from);
        if spikes.get(inside).is_some_and(|&t| t + slack < w.to) {
            near.add(w);
        } else if spikes.get(possible).is_none_or(|&t| t >= w.to) {
            rest.add(w);
        }
    }
    (near.count >= 2 && rest.count >= 3).then(|| json!({"near":near.report(),"rest":rest.report()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quick::{Io, IoWindow};
    fn windows() -> Vec<Load> {
        (0..9)
            .map(|i| Load {
                from: i as f64,
                to: f64::from(i + 1),
                peak_core: i as f32 * 10.,
                available: 500,
                background: None,
                io: IoWindow {
                    game: Some(Io {
                        read: 200,
                        written: 100,
                    }),
                    other: None,
                },
            })
            .collect()
    }
    #[test]
    fn ambiguous_boundaries_and_duplicates_do_not_inflate_evidence() {
        let mut rows = windows();
        let data = compare(&rows, &[1.2, 1.3, 3.9, 6.1], 0., 9., 0.2).unwrap();
        assert_eq!(data["near"]["windows"], 2);
        assert_eq!(data["rest"]["windows"], 4);
        assert_eq!(data["near"]["peak_core_percent"], 35.);
        assert_eq!(data["near"]["game_bytes_per_second"], 300.);
        rows[1].io.game = None;
        let sparse = compare(&rows, &[1.2, 6.1], 0., 9., 0.2).unwrap();
        assert!(sparse["near"]["game_bytes_per_second"].is_null());
        assert_eq!(sparse["rest"]["game_bytes_per_second"], 300.);
    }
    #[test]
    fn reject_insufficient_or_overlapping_samples() {
        let mut rows = windows();
        assert!(compare(&rows, &[1.1, 1.2], 0., 9., 0.).is_none());
        assert!(compare(&rows, &[1.1, 2.1], 0., 4., 0.).is_none());
        assert!(compare(&rows, &[1.1, 2.1], 0., 9., 1.1).is_none());
        assert!(compare(&rows, &[2.1, 1.1], 0., 9., 0.).is_none());
        rows[2].from = 1.9;
        assert!(compare(&rows, &[1.1, 2.1], 0., 9., 0.).is_none());
    }
    #[test]
    fn weight_samples_by_duration() {
        let mut rows = windows();
        rows[1].to = 2.5;
        rows[2].from = 2.5;
        let r = compare(&rows, &[1.1, 2.6], 0., 9., 0.).unwrap();
        assert_eq!(r["near"]["peak_core_percent"], 12.5);
    }
}
