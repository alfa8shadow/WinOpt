use serde::{Deserialize, Serialize};
mod comparison;
pub use comparison::{Comparison, compare};
use std::{
    collections::BTreeMap,
    thread,
    time::{Duration, Instant},
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Debug, Deserialize, Serialize, Default)]
pub struct ProcessLoad {
    pub pid: u32,
    pub name: String,
    pub started_unix_s: u64,
    pub peak_cpu_percent: f32,
    /// CPU contribution divided by the entire window, including time absent.
    pub window_cpu_percent: f64,
    pub peak_ram_bytes: u64,
    pub io_bytes: u64,
    pub samples: usize,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct Window {
    pub elapsed_s: f64,
    pub cpu_percent: f32,
    pub busiest_core_percent: f32,
    pub available_bytes: u64,
    pub total_bytes: u64,
    pub top_cpu_pid: Option<u32>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct Activity {
    pub logical_cpus: usize,
    pub system: Vec<Window>,
    pub processes: Vec<ProcessLoad>,
}

pub fn observe(seconds: u32) -> std::io::Result<Activity> {
    observe_cancellable(seconds, || false)
}

pub fn observe_cancellable(
    seconds: u32,
    cancelled: impl FnMut() -> bool,
) -> std::io::Result<Activity> {
    observe_with_samples(seconds, cancelled, |_, _| {})
}

/// Reuse the refreshed process table without polling Windows a second time.
pub fn observe_with_samples(
    seconds: u32,
    mut cancelled: impl FnMut() -> bool,
    mut sample: impl FnMut(&System, f64),
) -> std::io::Result<Activity> {
    let check = |stop: bool| {
        if stop {
            Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "activity observation cancelled",
            ))
        } else {
            Ok(())
        }
    };
    check(cancelled())?;
    if !(2..=600).contains(&seconds) {
        return Err(std::io::Error::other("expected 2..600 seconds"));
    }
    let mut system = System::new().map_err(std::io::Error::other)?;
    let refresh = |s: &mut System| {
        s.refresh_cpu_usage();
        s.refresh_memory();
        s.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_disk_usage()
                .without_tasks(),
        );
    };
    refresh(&mut system);
    let mut counter = super::CpuCounter::start();
    let initial: std::collections::BTreeSet<_> = system
        .processes()
        .values()
        .map(|p| (p.pid().as_u32(), p.start_time()))
        .collect();
    let start = Instant::now();
    let mut rows = BTreeMap::new();
    let mut history = Vec::new();
    let mut previous = 0.;
    for _ in 0..seconds {
        check(cancelled())?;
        thread::sleep(Duration::from_secs(1));
        check(cancelled())?;
        refresh(&mut system);
        let elapsed_s = start.elapsed().as_secs_f64();
        sample(&system, elapsed_s);
        let delta = elapsed_s - previous;
        previous = elapsed_s;
        let mut top = None;
        let mut peak = 0.;
        let cores = system.cpus().len().max(1) as f32;
        for p in system.processes().values() {
            let pid = p.pid().as_u32();
            if pid == 0 {
                continue;
            }
            let key = (pid, p.start_time());
            let row = rows.entry(key).or_insert_with(|| ProcessLoad {
                pid,
                name: p.name().to_string_lossy().into_owned(),
                started_unix_s: key.1,
                ..Default::default()
            });
            let cpu = (p.cpu_usage() / cores).clamp(0., 100.);
            if cpu > peak {
                peak = cpu;
                top = Some(pid);
            }
            row.window_cpu_percent += f64::from(cpu) * delta;
            row.peak_cpu_percent = row.peak_cpu_percent.max(cpu);
            row.peak_ram_bytes = row.peak_ram_bytes.max(p.memory());
            let io = p.disk_usage();
            if row.samples > 0 || initial.contains(&key) {
                row.io_bytes = row
                    .io_bytes
                    .saturating_add(io.read_bytes)
                    .saturating_add(io.written_bytes);
            }
            row.samples += 1;
        }
        history.push(Window {
            elapsed_s,
            cpu_percent: counter
                .sample(&system)
                .ok_or_else(|| std::io::Error::other("CPU counter unavailable"))?,
            busiest_core_percent: system.cpus().iter().map(|c| c.usage()).fold(0., f32::max),
            available_bytes: system.available_memory(),
            total_bytes: system.total_memory(),
            top_cpu_pid: top,
        });
    }
    let mut processes: Vec<_> = rows.into_values().collect();
    for p in &mut processes {
        p.window_cpu_percent = (p.window_cpu_percent / previous).clamp(0., 100.);
    }
    processes.sort_by(|a, b| {
        b.peak_cpu_percent
            .total_cmp(&a.peak_cpu_percent)
            .then(b.peak_ram_bytes.cmp(&a.peak_ram_bytes))
    });
    Ok(Activity {
        logical_cpus: system.cpus().len(),
        system: history,
        processes,
    })
}
#[test]
fn rejects_unbounded_runs() {
    assert!(observe(0).is_err());
    assert!(observe(601).is_err());
}

#[test]
fn cancelled_observation_never_returns_partial_data() {
    assert_eq!(
        observe_cancellable(15, || true).unwrap_err().kind(),
        std::io::ErrorKind::Interrupted
    );
}
