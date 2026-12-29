//! Read-only process load check without an ETW recorder or persistent report.
use super::{cancelled, option_text, target::GameProcess};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use winopt_telemetry::activity::{Activity, observe_cancellable};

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
    for w in &activity.system {
        let dt = w.elapsed_s - previous;
        ensure!(
            (0.5..=2.).contains(&dt),
            "sampling interrupted; repeat the measurement"
        );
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
    Ok(json!({
        "status":"game_load","pid":game.pid,"game_name":game.name,"game_started_unix_s":game.started,
        "duration_s":previous,"game":target,"top_other_cpu":others,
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
    let activity = observe_cancellable(seconds, cancelled)?;
    game.verify()?;
    ensure!(!cancelled(), "cancelled");
    println!(
        "{}",
        serde_json::to_string_pretty(&report(&activity, &game, std::process::id())?)?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use winopt_telemetry::activity::{ProcessLoad, Window};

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
        assert_eq!(result["core_at_least_90_s"], 1.);
        assert!(result.get("fps").is_none());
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
