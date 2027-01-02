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

#[cfg(windows)]
#[test]
#[ignore = "read-only Windows CPU sampling overhead"]
fn live_native_sampling_cost() {
    // Paired order, no process priority or system configuration changes.
    let mut counter = CpuCounter::start();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let observed = counter.sample_native().expect("native sample");
    assert!((0.0..=100.0).contains(&observed));
    eprintln!("CPU during first 500 ms: {observed:.2}%");
    for native in [false, false, true, false, false, true, true, false] {
        let start = std::time::Instant::now();
        for _ in 0..10000 {
            if std::hint::black_box(native) {
                std::hint::black_box(system_times()).expect("read native CPU times");
            }
        }
        eprintln!(
            "native={native} ns/iteration={}",
            start.elapsed().as_nanos() / 10000
        );
    }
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

    /// Strict native reading for a caller that verified a single processor group.
    /// No fallback to a possibly stale sysinfo sample on counter failure.
    pub fn sample_native(&mut self) -> Option<f32> {
        #[cfg(windows)]
        {
            let current = system_times();
            let old = std::mem::replace(&mut self.previous, current);
            busy_percent(old?, current?)
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    pub fn sample(&mut self, system: &sysinfo::System) -> Option<f32> {
        let count = system.cpus().len();
        if count == 0 {
            return None;
        }
        let reported = system.global_cpu_usage();
        #[cfg(windows)]
        if count <= 64
            && let Some(value) = self.sample_native()
        {
            return Some(value);
        }
        (0.0..=100.0).contains(&reported).then_some(reported)
    }
}
