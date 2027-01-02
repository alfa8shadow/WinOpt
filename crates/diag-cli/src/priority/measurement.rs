//! Single exploratory priority comparison. Never retain a changed priority.
use super::{
    GameProcess, cancelled,
    load::{Processes, Window},
};
pub(super) use crate::pair::preflight;
use crate::pair::{comparison, read, record};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};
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

// Preserve the reason for stopping after the recorder has closed its ETW session.
fn monitored_record(
    exe: &Path,
    path: &Path,
    game: &GameProcess,
    mut poll: impl FnMut() -> Result<()>,
) -> Result<()> {
    let mut error = None;
    let capture = record(exe, path, game, || {
        error = poll().err();
        error.is_some()
    });
    if let Some(reason) = error {
        return Err(reason.context("priority measurement interrupted"));
    }
    capture
}

pub(super) fn run(
    mut cmd: Command,
    game: &GameProcess,
    job: &GameProcess,
    exe: &Path,
    seconds: u32,
    ids: [(u32, u64); 2],
) -> Result<()> {
    let processes = Processes::open(ids)?;
    let mut baseline = Window::default();
    let mut trial = Window::default();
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
    crate::focus::await_game(game.pid)?;
    verify()?;
    monitored_record(exe, &before, game, || baseline.poll(&processes, false))?;
    let series = winopt_benchmark::TrialSeries::default();
    let a = read(&before, game.pid, &series).context("baseline rejected before priority change")?;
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
        monitored_record(exe, &during, game, || {
            ensure!(child.try_wait()?.is_none(), "priority helper stopped");
            trial.poll(&processes, true)
        })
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
    let b = read(&during, game.pid, &series)
        .context("second capture rejected after verified restore")?;
    let mut report = comparison(&before, a, &during, b);
    let obj = report.as_object_mut().context("missing comparison")?;
    for (from, to) in [("before", "normal"), ("during", "below_normal")] {
        let sample = obj.remove(from).context("missing sample")?;
        obj.insert(to.into(), sample);
    }
    report["event"] = json!("priority_comparison");
    report["cpu_load"] = baseline.compare(&trial);
    report["restore"] = end;
    report["game_pid"] = json!(game.pid);
    report["job_pid"] = json!(job.pid);
    println!("{}", serde_json::to_string_pretty(&report)?);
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
