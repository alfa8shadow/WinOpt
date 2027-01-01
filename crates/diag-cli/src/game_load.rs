//! Read-only process load check without an ETW recorder or persistent report.
use super::{cancelled, option_text, target::GameProcess};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::ffi::OsStr;
use winopt_telemetry::activity::{Activity, observe_with_samples};

struct LowPoint {
    available: u64,
    detail: Value,
}

/// Keep one snapshot only. Peaks from different seconds cannot be added
/// together to reconstruct the system's lowest-memory observation.
fn low_point<'a>(
    lowest: &mut Option<LowPoint>,
    game: &GameProcess,
    helper: u32,
    elapsed: f64,
    available: u64,
    rows: impl Iterator<Item = (u32, u64, &'a OsStr, u64)>,
) {
    if lowest
        .as_ref()
        .is_some_and(|old| available >= old.available)
    {
        return;
    }
    let mut game_bytes = None;
    let mut others = Vec::new();
    for (pid, started, name, bytes) in rows {
        if pid == 0 || pid == helper || bytes == 0 {
            continue;
        }
        if pid == game.pid {
            if started == game.started && name.eq_ignore_ascii_case(OsStr::new(&game.name)) {
                game_bytes = Some(bytes);
            }
            continue;
        }
        others.push((std::cmp::Reverse(bytes), pid, started, name));
    }
    if others.len() > 5 {
        others.select_nth_unstable(5);
        others.truncate(5);
    }
    others.sort_unstable();
    let top:Vec<_>=others.into_iter().map(|(std::cmp::Reverse(bytes),pid,started,name)|
        json!({"pid":pid,"started_unix_s":started,"name":name.to_string_lossy(),"working_set_bytes":bytes})
    ).collect();
    *lowest = Some(LowPoint {
        available,
        detail: json!({
            "elapsed_s":elapsed,"available_bytes":available,"game_working_set_bytes":game_bytes,
            "top_other_ram":top
        }),
    });
}

fn report(activity: &Activity, game: &GameProcess, helper: u32) -> Result<Value> {
    let target = activity
        .processes
        .iter()
        .find(|p| {
            p.pid == game.pid
                && p.started_unix_s == game.started
                && p.name.eq_ignore_ascii_case(&game.name)
        })
        .context("selected process not observed")?;
    ensure!(
        !activity.system.is_empty() && target.samples == activity.system.len(),
        "selected process missing during observation"
    );
    let mut previous = 0.;
    let mut core_peak = 0.0_f32;
    let mut core_busy_s = 0.;
    let mut min_available = u64::MAX;
    let total = activity.system[0].total_bytes;
    let mut low_s = 0.;
    let mut streak = 0.0_f64;
    let mut longest = 0.0_f64;
    for w in &activity.system {
        let dt = w.elapsed_s - previous;
        ensure!(
            (0.5..=2.).contains(&dt),
            "sampling interrupted; repeat the measurement"
        );
        ensure!(
            total > 0 && w.total_bytes == total && w.available_bytes <= total,
            "inconsistent RAM counters"
        );
        if w.available_bytes <= total / 10 {
            low_s += dt;
            streak += dt;
            longest = longest.max(streak);
        } else {
            streak = 0.;
        }
        previous = w.elapsed_s;
        min_available = min_available.min(w.available_bytes);
        core_peak = core_peak.max(w.busiest_core_percent);
        if w.busiest_core_percent >= 90. {
            core_busy_s += dt;
        }
    }
    let mut others: Vec<_> = activity
        .processes
        .iter()
        .filter(|p| {
            p.pid != game.pid && p.pid != helper && p.pid != 0 && p.window_cpu_percent >= 0.05
        })
        .collect();
    others.sort_by(|a, b| {
        b.window_cpu_percent
            .total_cmp(&a.window_cpu_percent)
            .then(a.pid.cmp(&b.pid))
    });
    others.truncate(5);
    let mut io: Vec<_> = activity
        .processes
        .iter()
        .filter(|p| p.pid != 0 && p.pid != game.pid && p.pid != helper && p.io_bytes > 0)
        .collect();
    io.sort_unstable_by_key(|p| (std::cmp::Reverse(p.io_bytes), p.pid, p.started_unix_s));
    io.truncate(5);
    // The helper lives across the whole observation. Partial data is not a zero-cost result.
    let sampler = activity
        .processes
        .iter()
        .find(|p| p.pid == helper && p.samples == activity.system.len());
    Ok(json!({
        "total_ram_bytes":total,"available_at_most_10_percent_s":low_s,
        "longest_low_memory_s":longest,"top_other_io":io,
        "status":"game_load","pid":game.pid,"game_name":game.name,"game_started_unix_s":game.started,
        "duration_s":previous,"sampler":sampler,"game":target,"top_other_cpu":others,
        "logical_cpus":activity.logical_cpus,"peak_core_percent":core_peak,
        "core_at_least_90_s":core_busy_s,"min_available_bytes":min_available,
        "note":"Sampled process load only. No FPS, latency or stall attribution."
    }))
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let pid = option_text(args, "--process-id")
        .context("expected --process-id")?
        .parse::<u32>()?;
    let seconds = option_text(args, "--timed")
        .map(|v| v.parse::<u32>())
        .transpose()?
        .unwrap_or(15);
    ensure!(
        (2..=120).contains(&seconds) && pid > 0,
        "expected positive PID and 2..120 seconds"
    );
    let game = GameProcess::resolve(None, Some(pid))?;
    game.check_selection(args)?;
    let gpu_requested = args.iter().any(|a| a == "--gpu");
    let mut monitor = gpu_requested
        .then(winopt_gpu::limits::Monitor::open)
        .flatten();
    let mut supply = crate::device::SupplyTrace::default();
    supply.sample();
    let mut lowest = None;
    let helper = std::process::id();
    let activity = observe_with_samples(seconds, cancelled, |system, elapsed| {
        supply.sample();
        if let Some(gpu) = &mut monitor {
            gpu.sample(elapsed);
        }
        let rows = system
            .processes()
            .values()
            .map(|p| (p.pid().as_u32(), p.start_time(), p.name(), p.memory()));
        low_point(
            &mut lowest,
            &game,
            helper,
            elapsed,
            system.available_memory(),
            rows,
        );
    })?;
    game.verify()?;
    ensure!(!cancelled(), "cancelled");
    let mut output = report(&activity, &game, helper)?;
    if gpu_requested {
        output["gpu_limits"] =
            serde_json::to_value(monitor.map(|m| m.finish()).unwrap_or_default())?;
    }
    output["supply"] = supply.report();
    output["memory_low_point"] = lowest.context("missing memory observation")?.detail;
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use winopt_telemetry::activity::{ProcessLoad, Window};

    #[test]
    fn memory_snapshot_uses_the_first_minimum_and_ignores_helper_and_reused_game_pid() {
        let game = GameProcess {
            pid: 42,
            started: 10,
            name: "game.exe".into(),
        };
        let mut lowest = None;
        let mut sample = |time, available, started, bytes| {
            let rows =
                (40..50).map(|id| (id, started, OsStr::new("game.exe"), bytes + u64::from(id)));
            low_point(&mut lowest, &game, 49, time, available, rows);
        };
        sample(1., 500, 10, 5000_u64);
        sample(2., 200, 11, 1000);
        sample(3., 200, 10, 8000);
        let detail = lowest.unwrap().detail;
        assert_eq!(detail["elapsed_s"], 2.);
        assert!(detail["game_working_set_bytes"].is_null());
        assert_eq!(detail["top_other_ram"][0]["working_set_bytes"], 1048);
        assert_eq!(detail["top_other_ram"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn checks_identity_and_sample_continuity_and_excludes_runner() {
        let game = GameProcess {
            pid: 42,
            started: 10,
            name: "game.exe".into(),
        };
        let process = |pid, cpu| ProcessLoad {
            pid,
            started_unix_s: 10,
            name: "game.exe".into(),
            window_cpu_percent: cpu,
            samples: 2,
            ..Default::default()
        };
        let window = |elapsed_s, busiest_core_percent| Window {
            elapsed_s,
            busiest_core_percent,
            cpu_percent: 40.,
            available_bytes: 1024,
            total_bytes: 4096,
            top_cpu_pid: None,
        };
        let mut data = Activity {
            logical_cpus: 4,
            system: vec![window(1., 92.), window(2., 40.)],
            processes: vec![
                process(42, 50.),
                process(43, 12.),
                process(44, 8.),
                process(45, 9.),
            ],
        };
        let result = report(&data, &game, 43).unwrap();
        assert_eq!(result["top_other_cpu"][0]["pid"], 45);
        assert_eq!(result["sampler"]["pid"], 43);
        assert_eq!(result["sampler"]["window_cpu_percent"], 12.);
        data.processes[1].samples = 1;
        assert!(report(&data, &game, 43).unwrap()["sampler"].is_null());
        data.processes[1].samples = 2;
        assert_eq!(result["core_at_least_90_s"], 1.);
        assert!(result.get("fps").is_none());
        data.system[0].available_bytes = 409;
        data.system[1].available_bytes = 300;
        data.processes[2].io_bytes = 100;
        data.processes[1].io_bytes = 200;
        let result = report(&data, &game, 43).unwrap();
        assert_eq!(result["longest_low_memory_s"], 2.);
        assert_eq!(result["top_other_io"][0]["pid"], 44);
        data.system[1].elapsed_s = 4.;
        assert!(report(&data, &game, 43).is_err());
        data.system[1].elapsed_s = 2.;
        data.processes[0].samples = 1;
        assert!(report(&data, &game, 43).is_err());
        data.processes[0].samples = 2;
        data.processes[0].started_unix_s = 11;
        assert!(report(&data, &game, 43).is_err());
    }
}
