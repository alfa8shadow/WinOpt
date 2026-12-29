use super::{Activity, ProcessLoad};
use serde::Serialize;
use std::{collections::BTreeMap, io};

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub baseline_seconds: f64,
    pub current_seconds: f64,
    pub cpu_delta_pp: f64,
    pub busiest_core_delta_pp: f64,
    pub min_available_delta_bytes: i128,
    pub unmatched_baseline: usize,
    pub unmatched_current: usize,
    pub matched: Vec<Change>,
}
#[derive(Debug, Serialize)]
pub struct Change {
    pub name: String,
    pub pid: u32,
    pub started_unix_s: u64,
    pub cpu_delta_pp: f64,
    pub peak_ram_delta_bytes: i128,
    pub io_delta_bytes_s: f64,
}

struct Summary<'a> {
    seconds: f64,
    cpu: f64,
    core: f64,
    available: u64,
    ram: u64,
    processes: BTreeMap<(u32, u64), &'a ProcessLoad>,
}
fn invalid() -> io::Error {
    io::Error::other("invalid activity data or incompatible machine configuration")
}
fn summary(activity: &Activity) -> io::Result<Summary<'_>> {
    if !(2..=600).contains(&activity.system.len()) || activity.logical_cpus == 0 {
        return Err(invalid());
    }
    let mut seconds = 0.;
    let mut cpu = 0.;
    let mut core = 0.;
    let mut available = u64::MAX;
    let ram = activity.system[0].total_bytes;
    for w in &activity.system {
        let dt = w.elapsed_s - seconds;
        if !(0.5..=5.).contains(&dt)
            || w.total_bytes != ram
            || ram == 0
            || w.available_bytes > ram
            || !(0.0..=100.0).contains(&w.cpu_percent)
            || !(0.0..=100.0).contains(&w.busiest_core_percent)
        {
            return Err(invalid());
        }
        seconds = w.elapsed_s;
        cpu += dt * f64::from(w.cpu_percent);
        core += dt * f64::from(w.busiest_core_percent);
        available = available.min(w.available_bytes);
    }
    let mut processes = BTreeMap::new();
    for p in &activity.processes {
        if p.pid == 0
            || p.samples == 0
            || p.samples > activity.system.len()
            || !(0.0..=100.0).contains(&p.window_cpu_percent)
        {
            return Err(invalid());
        }
        if p.started_unix_s != 0 && processes.insert((p.pid, p.started_unix_s), p).is_some() {
            return Err(invalid());
        }
    }
    Ok(Summary {
        seconds,
        cpu: cpu / seconds,
        core: core / seconds,
        available,
        ram,
        processes,
    })
}

/// Compare two observations from the same computer. Never infer zero load
/// for an absent process or merge two runs of the same executable.
pub fn compare(baseline: &Activity, current: &Activity) -> io::Result<Comparison> {
    let a = summary(baseline)?;
    let b = summary(current)?;
    if a.ram != b.ram || baseline.logical_cpus != current.logical_cpus {
        return Err(invalid());
    }
    let mut matched = Vec::new();
    for (key, new) in &b.processes {
        let Some(old) = a.processes.get(key) else {
            continue;
        };
        if !old.name.eq_ignore_ascii_case(&new.name) {
            continue;
        }
        matched.push(Change {
            name: new.name.clone(),
            pid: new.pid,
            started_unix_s: new.started_unix_s,
            cpu_delta_pp: new.window_cpu_percent - old.window_cpu_percent,
            peak_ram_delta_bytes: i128::from(new.peak_ram_bytes) - i128::from(old.peak_ram_bytes),
            io_delta_bytes_s: new.io_bytes as f64 / b.seconds - old.io_bytes as f64 / a.seconds,
        });
    }
    matched.sort_by(|x, y| y.cpu_delta_pp.abs().total_cmp(&x.cpu_delta_pp.abs()));
    Ok(Comparison {
        baseline_seconds: a.seconds,
        current_seconds: b.seconds,
        cpu_delta_pp: b.cpu - a.cpu,
        busiest_core_delta_pp: b.core - a.core,
        min_available_delta_bytes: i128::from(b.available) - i128::from(a.available),
        unmatched_baseline: baseline.processes.len() - matched.len(),
        unmatched_current: current.processes.len() - matched.len(),
        matched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::Window;
    fn activity(duration: f64) -> Activity {
        Activity {
            logical_cpus: 4,
            system: vec![1., duration]
                .into_iter()
                .map(|t| Window {
                    elapsed_s: t,
                    cpu_percent: if t == 1. { 10. } else { 30. },
                    busiest_core_percent: 50.,
                    top_cpu_pid: None,
                    available_bytes: 40,
                    total_bytes: 100,
                })
                .collect(),
            processes: vec![ProcessLoad {
                pid: 7,
                name: "task".into(),
                started_unix_s: 1,
                samples: 2,
                io_bytes: (duration * 24.) as u64,
                ..Default::default()
            }],
        }
    }
    #[test]
    fn normalizes_rates_and_weights_real_intervals() {
        let a = activity(2.);
        let mut b = activity(4.);
        b.system[1].available_bytes = 10;
        let c = compare(&a, &b).unwrap();
        assert_eq!(c.cpu_delta_pp, 5.);
        assert_eq!(c.min_available_delta_bytes, -30);
        assert_eq!(c.matched[0].io_delta_bytes_s, 0.);
    }
    #[test]
    fn avoids_pid_reuse_and_incompatible_observations() {
        let a = activity(2.);
        let mut b = activity(2.);
        for start in [0, 2] {
            b.processes[0].started_unix_s = start;
            let c = compare(&a, &b).unwrap();
            assert!(c.matched.is_empty());
            assert_eq!(c.unmatched_current, 1);
        }
        b.logical_cpus = 8;
        assert!(compare(&a, &b).is_err());
        b.logical_cpus = 4;
        b.system[1].elapsed_s = 1.;
        assert!(compare(&a, &b).is_err());
    }
}
