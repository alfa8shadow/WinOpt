use anyhow::{Result, ensure};
use std::time::Duration;
use winopt_optimizer::MAX_FOCUS_JOBS;

#[derive(Default)]
pub(super) struct Gate {
    previous: Option<(Duration, [u64; MAX_FOCUS_JOBS + 1], usize)>,
    pressure: Option<f32>,
    busy: [u8; MAX_FOCUS_JOBS],
    quiet: [u8; MAX_FOCUS_JOBS],
    mask: u8,
}

impl Gate {
    /// Called only in the opt-in aggregate CPU mode. Missing data must release
    /// existing decisions, even if the last valid sample showed high demand.
    pub(super) fn observe_pressure(&mut self, percent: Option<f32>) -> anyhow::Result<()> {
        let Some(value) = percent.filter(|v| (0.0..=100.0).contains(v)) else {
            *self = Self::default();
            anyhow::bail!("System CPU counter unavailable. Stopping priority session.");
        };
        self.pressure = Some(value);
        Ok(())
    }

    // Cumulative CPU time from held handles, in 100 ns units. A full thread
    // consumes one wall interval regardless of the machine's processor count.
    pub(super) fn decide(
        &mut self,
        line: &str,
        count: usize,
        active: bool,
        now: Duration,
    ) -> Result<u8> {
        ensure!((1..=MAX_FOCUS_JOBS).contains(&count), "invalid job count");
        let mut fields = line.split_ascii_whitespace();
        ensure!(fields.next() == Some("cpu?"), "missing CPU counters");
        let mut current = [0; MAX_FOCUS_JOBS + 1];
        for value in &mut current[..=count] {
            *value = fields
                .next()
                .ok_or_else(|| anyhow::anyhow!("incomplete CPU counters"))?
                .parse()?;
        }
        ensure!(fields.next().is_none(), "unexpected CPU counters");
        let pressure = self.pressure.take();
        if !active {
            *self = Self::default();
            return Ok(0);
        }
        let Some((then, old, size)) = self.previous.replace((now, current, count)) else {
            return Ok(0);
        };
        let elapsed = now.saturating_sub(then);
        if !(Duration::from_millis(250)..=Duration::from_millis(1500)).contains(&elapsed)
            || size != count
            || current[0] < old[0]
        {
            *self = Self::default();
            return Ok(0);
        }
        let thread = elapsed.as_nanos() / 100;
        let load = |i: usize| u128::from(current[i] - old[i]) * 100 / thread;
        for i in 0..count {
            // An exited process reports zero ticks. Do not disturb live siblings.
            if current[i + 1] < old[i + 1] {
                self.busy[i] = 0;
                self.quiet[i] = 0;
                self.mask &= !(1 << i);
                continue;
            }
            let demand = load(0).min(load(i + 1));
            // Experimental thresholds per job, not evidence of an FPS gain.
            self.busy[i] = if demand >= 50 && pressure.is_none_or(|v| v >= 75.0) {
                self.busy[i].saturating_add(1)
            } else {
                0
            };
            self.quiet[i] = if demand < 20 || pressure.is_some_and(|v| v < 55.0) {
                self.quiet[i].saturating_add(1)
            } else {
                0
            };
            if self.busy[i] >= 2 {
                self.mask |= 1 << i;
            }
            if self.quiet[i] >= 4 {
                self.mask &= !(1 << i);
            }
        }
        Ok(self.mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_jobs_hysteresis_and_focus_loss() -> Result<()> {
        let mut gate = Gate::default();
        for (i, want) in [0, 0, 1, 1, 3, 3, 2].into_iter().enumerate() {
            let line = format!(
                "cpu? {} {} {}",
                i * 5000000,
                i.min(2) * 2500000,
                i.saturating_sub(2) * 3000000
            );
            assert_eq!(
                gate.decide(&line, 2, true, Duration::from_millis(i as u64 * 500))?,
                want
            );
        }
        assert_eq!(
            gate.decide("cpu? 1 1 1", 2, false, Duration::from_secs(4))?,
            0
        );
        assert_eq!(
            gate.decide("cpu? 9 9 9", 2, true, Duration::from_secs(5))?,
            0
        );
        Ok(())
    }
    #[test]
    fn pressure_requires_sustained_load_and_releases_with_hysteresis() -> Result<()> {
        let mut gate = Gate::default();
        for (i, (cpu, want)) in [
            (10., 0),
            (75., 0),
            (74., 0),
            (75., 0),
            (75., 1),
            (55., 1),
            (54., 1),
            (54., 1),
            (54., 1),
            (54., 0),
        ]
        .into_iter()
        .enumerate()
        {
            gate.observe_pressure(Some(cpu))?;
            let ticks = i * 5000000;
            assert_eq!(
                gate.decide(
                    &format!("cpu? {ticks} {ticks}"),
                    1,
                    true,
                    Duration::from_millis(i as u64 * 500)
                )?,
                want
            );
        }
        Ok(())
    }

    #[test]
    fn lost_counter_clears_active_jobs_and_fails_closed() {
        for value in [None, Some(f32::NAN), Some(101.), Some(-1.)] {
            let mut gate = Gate {
                mask: 3,
                ..Gate::default()
            };
            assert!(gate.observe_pressure(value).is_err());
            assert_eq!(gate.mask, 0);
        }
    }

    #[test]
    fn job_exit_does_not_restore_busy_sibling() -> Result<()> {
        let mut gate = Gate::default();
        for (i, want) in [0, 0, 3, 2, 2].into_iter().enumerate() {
            let ticks = i * 5000000;
            let first = if i < 3 { ticks } else { 0 };
            assert_eq!(
                gate.decide(
                    &format!("cpu? {ticks} {first} {ticks}"),
                    2,
                    true,
                    Duration::from_millis(i as u64 * 500)
                )?,
                want
            );
        }
        Ok(())
    }

    #[test]
    fn idle_game_bad_data_and_stale_samples_never_activate() -> Result<()> {
        let mut gate = Gate::default();
        for i in 0..5 {
            assert_eq!(
                gate.decide(
                    &format!("cpu? 0 {}", i * 5000000),
                    1,
                    true,
                    Duration::from_millis(i * 500)
                )?,
                0
            );
        }
        assert_eq!(
            gate.decide("cpu? 30000000 40000000", 1, true, Duration::from_secs(10))?,
            0
        );
        assert!(gate.decide("cpu? 1", 1, true, Duration::ZERO).is_err());
        assert!(gate.decide("cpu? 1 x", 1, true, Duration::ZERO).is_err());
        Ok(())
    }
}
