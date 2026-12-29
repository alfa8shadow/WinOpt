//! Single exploratory priority comparison. Never retain a changed priority.
use super::{GameProcess, cancelled};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};
use winopt_benchmark::{CaptureCoverage, FpsRecord, PresentMonCapture, TimingReport, parse_trial};

const SECONDS: u32 = 30;

pub(super) fn preflight(exe: &Path) -> Result<()> {
    ensure!(exe.is_file(), "PresentMon executable not found");
    if let Some(reason) = winopt_benchmark::diagnose_presentmon_elevation(exe).exact_blocker {
        bail!("{reason}");
    }
    Ok(())
}

fn record(
    exe: &Path,
    path: &Path,
    game: &GameProcess,
    mut ended: impl FnMut() -> bool,
) -> Result<()> {
    ensure!(!cancelled() && !ended(), "trial stopped before recording");
    let args = [
        "--output_file".into(),
        path.display().to_string(),
        "--process_id".into(),
        game.pid.to_string(),
        "--timed".into(),
        SECONDS.to_string(),
        "--terminate_after_timed".into(),
    ];
    let mut capture = PresentMonCapture::start(exe, path, &args)?;
    let status = capture.wait_cancellable(SECONDS, || cancelled() || ended())?;
    ensure!(status.success() && !cancelled(), "recording stopped");
    Ok(())
}

struct Sample {
    summary: FpsRecord,
    timings: TimingReport,
    coverage: CaptureCoverage,
}

fn read(path: &Path, pid: u32) -> Result<Sample> {
    let metrics = parse_trial(File::open(path)?, Some(pid))?;
    ensure!(metrics.len() >= 1000, "need 1000 frames per capture");
    let frames: Vec<_> = metrics.iter().map(|m| m.frame.clone()).collect();
    let coverage = CaptureCoverage::assess(&frames, SECONDS)?;
    ensure!(
        coverage.usable(),
        "unreliable frame clock or incomplete capture"
    );
    Ok(Sample {
        summary: FpsRecord::from_frames(&frames)?,
        timings: TimingReport::from_metrics(&metrics),
        coverage,
    })
}

fn event(reader: &mut impl BufRead) -> Result<Value> {
    let mut line = String::new();
    ensure!(reader.read_line(&mut line)? > 0, "priority helper stopped");
    Ok(serde_json::from_str(&line)?)
}

fn check_preview(r: &Value, game: u32, job: u32, seconds: u32, approved: bool) -> Result<()> {
    ensure!(
        r["event"] == "preview"
            && r["game_pid"] == game
            && r["job_pid"] == job
            && r["seconds"] == seconds
            && r["approved"] == approved
            && r["original"] == "Normal"
            && r["proposed"] == "BelowNormal",
        "priority preview mismatch"
    );
    Ok(())
}

fn check_end(end: &Value) -> Result<()> {
    ensure!(
        end["event"] == "restored_verified",
        "restore unverified; inspect the job priority"
    );
    ensure!(
        end["reason"] == "cancelled",
        "priority trial ended before the capture completed"
    );
    Ok(())
}

pub(super) fn run(
    mut cmd: Command,
    game: &GameProcess,
    job: &GameProcess,
    exe: &Path,
    seconds: u32,
) -> Result<()> {
    // Reuse the helper's ownership and priority checks without permitting a write.
    let preview = cmd
        .env("WINOPT_APPROVED", "no")
        .stdout(Stdio::piped())
        .output()?;
    ensure!(preview.status.success(), "priority preflight failed");
    check_preview(
        &serde_json::from_slice(&preview.stdout)?,
        game.pid,
        job.pid,
        seconds,
        false,
    )?;
    let plan = winopt_power::active_guid()?;
    let verify = || -> Result<()> {
        game.verify()?;
        job.verify()?;
        ensure!(
            !cancelled() && winopt_power::active_guid()? == plan,
            "cancelled or power plan changed"
        );
        Ok(())
    };
    verify()?;
    let dir = Path::new("winopt-captures").join(format!(
        "priority-{}-{}",
        crate::unix_ms()?,
        std::process::id()
    ));
    fs::create_dir_all("winopt-captures")?;
    fs::create_dir(&dir)?;
    let before = dir.join("normal.csv");
    let during = dir.join("below-normal.csv");
    record(exe, &before, game, || false)?;
    let a = read(&before, game.pid).context("baseline rejected before priority change")?;
    verify()?;

    let mut child = cmd
        .env("WINOPT_APPROVED", "yes")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut reader = BufReader::new(child.stdout.take().context("missing helper output")?);
    let result = (|| -> Result<()> {
        check_preview(&event(&mut reader)?, game.pid, job.pid, seconds, true)?;
        ensure!(
            event(&mut reader)?["event"] == "trial_started",
            "priority not confirmed"
        );
        record(exe, &during, game, || !matches!(child.try_wait(), Ok(None)))
    })();
    // Always signal restoration before propagating recorder/parse errors.
    drop(child.stdin.take());
    let status = child.wait()?;
    ensure!(
        status.success(),
        "priority helper failed; inspect job priority in Task Manager"
    );
    let end = event(&mut reader).context("missing priority restore confirmation")?;
    check_end(&end)?;
    result.context("capture stopped; original priority verified")?;
    verify()?;
    let b = read(&during, game.pid).context("second capture rejected after verified restore")?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "event":"priority_comparison", "restore":end, "game_pid":game.pid, "job_pid":job.pid,
            "normal":{"path":before,"summary":a.summary,"timings":a.timings,"coverage":a.coverage},
            "below_normal":{"path":during,"summary":b.summary,"timings":b.timings,"coverage":b.coverage},
            "latency":winopt_benchmark::LatencyComparison::between(&a.timings,&b.timings),
            "delta_during_minus_before":{
                "average_fps":b.summary.average_fps-a.summary.average_fps,
                "one_percent_low_fps":b.summary.one_percent_low_fps-a.summary.one_percent_low_fps,
                "p99_frametime_ms":b.summary.p99_frametime_ms-a.summary.p99_frametime_ms,
                "frames_at_least_50_ms":b.timings.pacing.over_50_ms as i64-a.timings.pacing.over_50_ms as i64
            },
            "note":"One sequential pair. Scene and background workload may differ. No setting retained."
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_score_after_matching_start_and_explicit_restore() {
        let preview = json!({"event":"preview","game_pid":10,"job_pid":11,"seconds":60,
            "approved":true,"original":"Normal","proposed":"BelowNormal"});
        assert!(check_preview(&preview, 10, 11, 60, true).is_ok());
        assert!(check_preview(&preview, 10, 12, 60, true).is_err());
        assert!(check_preview(&preview, 10, 11, 60, false).is_err());
        assert!(check_end(&json!({"event":"restored_verified","reason":"cancelled"})).is_ok());
        for reason in ["job_exited", "game_exited", "external_change", "timeout"] {
            assert!(check_end(&json!({"event":"restored_verified","reason":reason})).is_err());
        }
        assert!(check_end(&json!({"event":"job_exited","reason":"cancelled"})).is_err());
    }
}
