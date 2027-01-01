#[cfg(windows)]
fn system_times() -> Option<[u64; 3]> {
    let (idle, kernel, user) = winsafe::GetSystemTimes().ok()?;
    Some([idle.into(), kernel.into(), user.into()])
}

// GetSystemTimes includes idle ticks in kernel time. Above 64 processors
// the result only represents the caller's primary processor group.
#[cfg(any(windows, test))]
fn busy_percent(start: [u64; 3], end: [u64; 3]) -> Option<f32> {
    let idle = end[0].checked_sub(start[0])?;
    let kernel = end[1].checked_sub(start[1])?;
    let user = end[2].checked_sub(start[2])?;
    let total = kernel.checked_add(user)?;
    if total == 0 || idle > kernel {
        return None;
    }
    Some((100.0 * (total - idle) as f64 / total as f64) as f32)
}

#[test]
fn kernel_ticks_include_idle() {
    assert_eq!(busy_percent([5, 10, 1], [80, 90, 21]), Some(25.0));
    assert_eq!(busy_percent([5, 10, 1], [5, 10, 1]), None);
    assert_eq!(busy_percent([5, 10, 1], [2, 15, 2]), None);
    assert_eq!(busy_percent([0; 3], [8, 7, 9]), None);
}

/// A pair of native snapshots, scoped to one sampling stream.
pub struct CpuCounter {
    #[cfg(windows)]
    previous: Option<[u64; 3]>,
}

impl CpuCounter {
    pub fn start() -> Self {
        Self {
            #[cfg(windows)]
            previous: system_times(),
        }
    }

    pub fn sample(&mut self, system: &sysinfo::System) -> Option<f32> {
        let count = system.cpus().len();
        if count == 0 {
            return None;
        }
        let reported = system.global_cpu_usage();
        #[cfg(windows)]
        if count <= 64 {
            let current = system_times();
            let old = std::mem::replace(&mut self.previous, current);
            if let Some((a, b)) = old.zip(current)
                && let Some(value) = busy_percent(a, b)
            {
                return Some(value);
            }
        }
        (0.0..=100.0).contains(&reported).then_some(reported)
    }
}
