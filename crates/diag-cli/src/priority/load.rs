//! Observe only the two approved processes on the recorder's existing poll loop.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) struct Processes {
    #[cfg(windows)]
    handles: [winsafe::guard::CloseHandleGuard<winsafe::HPROCESS>; 2],
}

impl Processes {
    #[cfg(windows)]
    pub fn open(ids: [(u32, u64); 2]) -> Result<Self> {
        use winsafe::{HPROCESS, co};
        let open = |(pid, created): (u32, u64)| -> Result<_> {
            let handle = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, pid)?;
            ensure!(
                created != 0 && u64::from(handle.GetProcessTimes()?.0) == created,
                "process changed before capture"
            );
            Ok(handle)
        };
        Ok(Self {
            handles: [open(ids[0])?, open(ids[1])?],
        })
    }

    #[cfg(windows)]
    fn ticks(&self, lowered: bool) -> Result<[u64; 2]> {
        use winsafe::co::PRIORITY_CLASS;
        let expected = if lowered {
            PRIORITY_CLASS::BELOW_NORMAL
        } else {
            PRIORITY_CLASS::NORMAL
        };
        ensure!(
            self.handles[1].GetPriorityClass()? == expected,
            "unexpected job priority during capture"
        );
        let read = |index: usize| -> Result<u64> {
            let (_, exit, kernel, user) = self.handles[index].GetProcessTimes()?;
            ensure!(u64::from(exit) == 0, "process exited during capture");
            Ok(u64::from(kernel).saturating_add(u64::from(user)))
        };
        Ok([read(0)?, read(1)?])
    }

    #[cfg(not(windows))]
    pub fn open(_: [(u32, u64); 2]) -> Result<Self> {
        anyhow::bail!("Windows required")
    }
    #[cfg(not(windows))]
    fn ticks(&self, _: bool) -> Result<[u64; 2]> {
        anyhow::bail!("Windows required")
    }
}

#[derive(Default)]
pub(super) struct Window {
    previous: Option<(Instant, [u64; 2])>,
    elapsed: Duration,
    shared: Duration,
    ticks: [u64; 2],
    gap: bool,
    supply: Option<bool>,
    uncertain: bool,
    changed: bool,
}

impl Window {
    pub fn poll(&mut self, processes: &Processes, lowered: bool) -> Result<()> {
        let now = Instant::now();
        if self
            .previous
            .is_some_and(|(then, _)| now.duration_since(then) < Duration::from_millis(500))
        {
            return Ok(());
        }
        self.observe(
            now,
            processes.ticks(lowered)?,
            crate::detect_ac_power_status(),
        )
    }

    fn observe(&mut self, now: Instant, ticks: [u64; 2], ac: Option<bool>) -> Result<()> {
        if let Some(power) = ac {
            self.changed |= *self.supply.get_or_insert(power) != power;
        } else {
            self.uncertain = true;
        }
        let Some((then, old)) = self.previous.replace((now, ticks)) else {
            return Ok(());
        };
        let dt = now.duration_since(then);
        if dt > Duration::from_millis(1500) {
            self.gap = true;
            return Ok(());
        }
        ensure!(
            ticks[0] >= old[0] && ticks[1] >= old[1],
            "CPU time moved backwards"
        );
        let delta = [ticks[0] - old[0], ticks[1] - old[1]];
        self.elapsed += dt;
        for (total, add) in self.ticks.iter_mut().zip(delta) {
            *total += add;
        }
        // Same per-process threshold as adaptive mode, without changing priority.
        if u128::from(delta[0].min(delta[1])) * 200 >= dt.as_nanos() {
            self.shared += dt;
        }
        Ok(())
    }

    fn report(&self) -> Value {
        let seconds = self.elapsed.as_secs_f64();
        let cores = |i: usize| (seconds > 0.).then(|| self.ticks[i] as f64 / 10_000_000. / seconds);
        json!({"seconds":seconds,"game_threads":cores(0),"job_threads":cores(1),
            "concurrent_seconds":self.shared.as_secs_f64(),"on_ac":self.supply})
    }

    pub fn compare(&self, other: &Self) -> Value {
        let both = [self, other];
        let status = if both.iter().any(|w| w.changed)
            || matches!((self.supply,other.supply),(Some(a),Some(b)) if a!=b)
        {
            "power_changed"
        } else if both.iter().any(|w| {
            w.gap || w.elapsed < Duration::from_secs(27) || w.elapsed > Duration::from_secs(33)
        }) {
            "incomplete"
        } else if both.iter().any(|w| w.uncertain || w.supply.is_none()) {
            "power_unknown"
        } else if both.iter().any(|w| w.shared * 2 < w.elapsed) {
            "limited_overlap"
        } else {
            "observed"
        };
        json!({"normal":self.report(),"below_normal":other.report(),"status":status})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn window(job: u64, ac: Option<bool>) -> Result<Window> {
        let mut w = Window::default();
        let start = Instant::now();
        for n in 0..=60 {
            w.observe(
                start + Duration::from_millis(500 * n),
                [n * 5_000_000, n * job],
                ac,
            )?;
        }
        Ok(w)
    }
    #[test]
    fn overlap_requires_both_processes_and_stable_power() -> Result<()> {
        let a = window(5_000_000, Some(true))?;
        let b = window(2_500_000, Some(true))?;
        let pair = a.compare(&b);
        assert_eq!(pair["status"], "observed");
        assert_eq!(pair["below_normal"]["job_threads"], 0.5);
        assert_eq!(pair["normal"]["concurrent_seconds"], 30.0);
        assert_eq!(
            a.compare(&window(0, Some(true))?)["status"],
            "limited_overlap"
        );
        assert_eq!(
            a.compare(&window(5_000_000, Some(false))?)["status"],
            "power_changed"
        );
        assert_eq!(
            a.compare(&window(5_000_000, None)?)["status"],
            "power_unknown"
        );
        Ok(())
    }
    #[test]
    fn gaps_and_counter_resets_are_not_load() -> Result<()> {
        let mut a = window(5_000_000, Some(true))?;
        let (last, ticks) = a.previous.unwrap();
        a.observe(last + Duration::from_secs(2), ticks, Some(true))?;
        assert_eq!(a.compare(&a)["status"], "incomplete");
        assert!(
            a.observe(last + Duration::from_millis(2500), [0, 0], Some(true))
                .is_err()
        );
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn native_sample_binds_creation_and_priority() -> Result<()> {
        use winsafe::{HPROCESS, co::PRIORITY_CLASS};
        let pid = std::process::id();
        let created = super::super::verified_creation(pid, true)?;
        assert!(Processes::open([(pid, created + 1); 2]).is_err());
        let p = Processes::open([(pid, created); 2])?;
        let class = HPROCESS::GetCurrentProcess().GetPriorityClass()?;
        if class == PRIORITY_CLASS::NORMAL {
            p.ticks(false)?;
            assert!(p.ticks(true).is_err());
        }
        Ok(())
    }
}
