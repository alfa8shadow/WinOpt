use anyhow::{Result, ensure};
use std::time::Duration;
use winopt_optimizer::MAX_FOCUS_JOBS;

#[derive(Default)]
pub(super) struct Gate {
    previous: Option<(Duration, Vec<u64>)>,
    busy: [u8; MAX_FOCUS_JOBS],
    quiet: [u8; MAX_FOCUS_JOBS],
    mask: u8,
}

impl Gate {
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
        let current = fields
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()?;
        ensure!(current.len() == count + 1, "incomplete CPU counters");
        if !active {
            *self = Self::default();
            return Ok(0);
        }
        let Some((then, old)) = self.previous.replace((now, current.clone())) else {
            return Ok(0);
        };
        let elapsed = now.saturating_sub(then);
        if !(Duration::from_millis(250)..=Duration::from_millis(1500)).contains(&elapsed)
            || current.len() != old.len()
            || current.iter().zip(&old).any(|(a, b)| a < b)
        {
            *self = Self::default();
            return Ok(0);
        }
        let thread = elapsed.as_nanos() / 100;
        let load = |i: usize| u128::from(current[i] - old[i]) * 100 / thread;
        for i in 0..count {
            let demand = load(0).min(load(i + 1));
            // Experimental thresholds per job, not evidence of an FPS gain.
            self.busy[i] = if demand >= 50 {
                self.busy[i].saturating_add(1)
            } else {
                0
            };
            self.quiet[i] = if demand < 20 {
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
