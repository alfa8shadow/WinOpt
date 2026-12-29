//! One diagnostic capture. No power changes and no persistent process history.
use super::{cancelled, option_text, option_value, target::GameProcess};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use winopt_benchmark::{FpsRecord, PresentMonCapture, TimingReport, parse_trial};

struct Load {
    from: f64,
    to: f64,
    peak_core: f32,
    available: u64,
    background: Option<(String, u32, f32)>,
}
fn refresh(system: &mut System) {
    system.refresh_cpu_usage();
    system.refresh_memory();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cpu().without_tasks(),
    );
}

fn sample(system: &mut System, start: Instant, from: f64, excluded: &[u32]) -> Load {
    refresh(system);
    let to = start.elapsed().as_secs_f64();
    let cores = system.cpus().len().max(1) as f32;
    let background = system
        .processes()
        .values()
        .filter(|p| {
            !excluded.contains(&p.pid().as_u32()) && p.cpu_usage().is_finite() && p.cpu_usage() > 0.
        })
        .max_by(|a, b| a.cpu_usage().total_cmp(&b.cpu_usage()))
        .map(|p| {
            (
                p.name().to_string_lossy().into_owned(),
                p.pid().as_u32(),
                (p.cpu_usage() / cores).min(100.),
            )
        });
    Load {
        from,
        to,
        background,
        peak_core: system.cpus().iter().map(|c| c.usage()).fold(0., f32::max),
        available: system.available_memory(),
    }
}

// PresentMon timestamps are relative to its own session. Include every overlapping
// sample across the startup/exit uncertainty instead of claiming exact alignment.
fn nearby(load: &[Load], time: f64, slack: f64) -> Vec<Value> {
    load.iter()
        .filter(|w| w.from <= time + slack && w.to > time && w.to - w.from <= 2.)
        .map(|w| {
            json!({"from_s":w.from,"to_s":w.to,"busy_core_percent":w.peak_core,
        "available_bytes":w.available,"top_other_cpu":w.background.as_ref().map(|(name,pid,cpu)|
        json!({"name":name,"pid":pid,"cpu_percent":cpu}))})
        })
        .collect()
}

fn alignment(seconds: u32, elapsed: f64, first: f64, last: f64) -> Option<f64> {
    let slack = elapsed - f64::from(seconds);
    if !(0.0..=1.0).contains(&slack)
        || first < 0.
        || last > elapsed
        || last - first < 0.9 * f64::from(seconds)
    {
        return None;
    }
    Some(slack)
}

pub fn run(args: &[String]) -> Result<()> {
    let pid = option_text(args, "--process-id")
        .context("expected --process-id")?
        .parse::<u32>()?;
    let seconds = option_text(args, "--timed")
        .map(|v| v.parse::<u32>())
        .transpose()?
        .unwrap_or(30);
    if !(10..=120).contains(&seconds) || pid == 0 {
        bail!("expected positive PID and 10..120 seconds");
    }
    let exe = option_value(args, "--presentmon").context("expected --presentmon")?;
    let target = GameProcess::resolve(None, Some(pid))?;
    if !exe.is_file() {
        bail!("PresentMon executable not found");
    }
    if let Some(reason) = winopt_benchmark::diagnose_presentmon_elevation(&exe).exact_blocker {
        bail!("{reason}");
    }
    let dir =
        option_value(args, "--capture-dir").unwrap_or_else(|| PathBuf::from("winopt-captures"));
    fs::create_dir_all(&dir)?;
    let output = dir.join(format!(
        "quick-{}-{}.csv",
        super::unix_ms()?,
        std::process::id()
    ));
    if output.try_exists()? {
        bail!("capture already exists");
    }
    let arguments = vec![
        "--output_file".into(),
        output.display().to_string(),
        "--process_id".into(),
        pid.to_string(),
        "--timed".into(),
        seconds.to_string(),
        "--terminate_after_timed".into(),
    ];
    let mut system = System::new()?;
    refresh(&mut system);
    if cancelled() {
        bail!("cancelled");
    }
    let mut load = Vec::new();
    let mut previous = 0.;
    let start = Instant::now();
    let mut capture = PresentMonCapture::start(&exe, &output, &arguments)?;
    let excluded = [
        0,
        pid,
        std::process::id(),
        capture.recorder_pid().unwrap_or_default(),
    ];
    let status = capture.wait_cancellable(seconds, || {
        if cancelled() {
            return true;
        }
        if start.elapsed().as_secs_f64() - previous >= 1. {
            let w = sample(&mut system, start, previous, &excluded);
            previous = w.to;
            load.push(w);
        }
        false
    })?;
    let elapsed = start.elapsed().as_secs_f64();
    if !status.success() || cancelled() {
        bail!("capture failed or cancelled");
    }
    if elapsed - previous >= 0.3 {
        load.push(sample(&mut system, start, previous, &excluded));
    }
    target.verify()?;
    let metrics = parse_trial(fs::File::open(&output)?, Some(pid))?;
    if metrics.len() < 120 {
        bail!("insufficient data for spike detection (120 frames required)");
    }
    let frames: Vec<_> = metrics.iter().map(|m| m.frame.clone()).collect();
    let summary = FpsRecord::from_frames(&frames)?;
    let timings = TimingReport::from_metrics(&metrics);
    let slack = alignment(
        seconds,
        elapsed,
        frames[0].timestamp_seconds,
        frames[frames.len() - 1].timestamp_seconds,
    );
    let spikes: Vec<_> = timings
        .pacing
        .worst
        .iter()
        .map(|spike| {
            let windows = slack
                .map(|s| nearby(&load, spike.timestamp_seconds, s))
                .unwrap_or_default();
            json!({"spike":spike,"windows":windows})
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"status":"quick_check","pid":pid,
        "capture":output,"summary":summary,"timings":timings,"spikes":spikes,"alignment_slack_s":slack,
        "note":"Approximate one-second sampling. Overlap does not establish cause."}))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skip_ambiguous_clocks_or_partial_capture() {
        assert_eq!(alignment(30, 30.5, 0.1, 29.9), Some(0.5));
        assert_eq!(alignment(30, 32., 0., 30.), None);
        assert_eq!(alignment(30, 30.2, 0., 20.), None);
        assert_eq!(alignment(30, 30.2, 500., 530.), None);
    }
    #[test]
    fn includes_neighbor_at_uncertain_boundary_but_skips_stale_samples() {
        let window = |from, to| Load {
            from,
            to,
            peak_core: 0.,
            available: 100,
            background: None,
        };
        let load = [window(0., 1.), window(1., 2.), window(2., 6.)];
        assert_eq!(nearby(&load, 0.9, 0.2).len(), 2);
        assert_eq!(nearby(&load, 1., 0.2).len(), 1);
        assert!(nearby(&load, 3., 0.1).is_empty());
    }
}
