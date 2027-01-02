//! Foreground-only process defaults. Never change affinity or individual threads.
use super::{cancelled, priority, target::GameProcess};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{collections::BTreeSet, process::Stdio};
pub use winopt_cpu::{Core, physical_cores};
use winopt_optimizer::{MAX_FOCUS_JOBS, supports_background_trial};

const SCRIPT: &str = include_str!("cpu_sets.ps1");

pub fn classes(cores: &[Core]) -> Option<(u8, u8)> {
    let levels: BTreeSet<_> = cores.iter().map(|c| c.class).collect();
    if levels.len() != 2 {
        return None;
    }
    Some((*levels.first()?, *levels.last()?))
}

pub fn targets(cores: &[Core], mode: &str) -> Result<(Vec<u32>, Vec<u32>)> {
    let mut game = Vec::new();
    let mut jobs = Vec::new();
    if let Some(keys) = mode.strip_prefix("custom=") {
        let mut requested = BTreeSet::new();
        for word in keys.split(',') {
            ensure!(requested.insert(word.parse::<u32>()?), "Duplicate core");
        }
        for core in cores.iter().filter(|c| !c.reserved) {
            if requested.remove(&core.key()) {
                game.extend_from_slice(&core.ids);
            }
        }
        ensure!(requested.is_empty(), "Core unavailable or reserved");
    } else {
        ensure!(
            matches!(mode, "performance" | "split"),
            "Unknown CPU Set mode"
        );
        let (low, high) = classes(cores).context("Two distinct CPU efficiency classes required")?;
        for core in cores.iter().filter(|c| !c.reserved) {
            if core.class == high {
                game.extend_from_slice(&core.ids);
            }
            if mode == "split" && core.class == low {
                jobs.extend_from_slice(&core.ids);
            }
        }
    }
    ensure!(
        !game.is_empty() && (mode != "split" || !jobs.is_empty()),
        "No suitable CPU Sets"
    );
    game.sort_unstable();
    jobs.sort_unstable();
    Ok((game, jobs))
}

/// Compare the helper's exact per-process targets with the UI inventory.
/// If the topology changed since rendering, the UI must not offer approval.
pub fn matches_preview(cores: &[Core], args: &[String], token: &str) -> bool {
    let Some((mode, rows)) = args.split_first() else {
        return false;
    };
    let Ok((game, jobs)) = targets(cores, mode) else {
        return false;
    };
    let (rows, tail) = rows.as_chunks::<3>();
    if !tail.is_empty() || rows.is_empty() || rows.len() != token.split(';').count() {
        return false;
    }
    rows.iter()
        .zip(token.split(';'))
        .enumerate()
        .all(|(i, (row, part))| {
            let mut fields = part.split(':');
            let expected = if i == 0 { &game } else { &jobs };
            fields.next() == Some(row[0].as_str())
                && fields
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .is_some_and(|t| t > 0)
                && fields.next().is_some_and(|old| {
                    old.is_empty() || old.split(',').all(|id| id.parse::<u32>().is_ok())
                })
                && fields.next().is_some_and(|ids| {
                    ids.split(',')
                        .map(|v| v.parse::<u32>().ok())
                        .eq(expected.iter().copied().map(Some))
                })
                && fields.next().is_none()
        })
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let [mode, rest @ ..] = args else {
        anyhow::bail!("Missing CPU Set mode")
    };
    let (review, rest) = match rest {
        [rest @ .., approved, token, eof]
            if approved == "--approved" && eof == "--cancel-on-eof" =>
        {
            ensure!(
                !token.is_empty()
                    && token.len() <= 16000
                    && token
                        .bytes()
                        .all(|c| c.is_ascii_digit() || b":,;".contains(&c)),
                "Invalid review"
            );
            (Some(token), rest)
        }
        [rest @ .., eof] if eof == "--cancel-on-eof" => (None, rest),
        _ => anyhow::bail!("CPU Set sessions require a control pipe"),
    };
    ensure!(
        rest.len().is_multiple_of(3)
            && (1..=MAX_FOCUS_JOBS + 1).contains(&(rest.len() / 3))
            && (mode == "split") == (rest.len() > 3),
        "Expected game and selected jobs"
    );
    let (game, background) = targets(&physical_cores()?, mode)?;
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for (index, row) in rest.as_chunks::<3>().0.iter().enumerate() {
        let pid = row[0].parse::<u32>()?;
        let start = row[1].parse::<u64>()?;
        let name = &row[2];
        ensure!(
            pid > 4
                && pid != std::process::id()
                && seen.insert(pid)
                && (index == 0 || supports_background_trial(name)),
            "Invalid or duplicate process"
        );
        let process = GameProcess::resolve(Some(name), Some(pid))?;
        ensure!(process.started == start, "Process restarted");
        let created = priority::verified_creation(pid, true)?;
        items.push(json!({"pid":pid,"created":created.to_string(),"name":name,"ids":if index==0 {&game}else{&background}}));
    }
    ensure!(!cancelled(), "Cancelled");
    let mut command = priority::worker()?;
    command
        .arg(SCRIPT)
        .env("WINOPT_SETS", serde_json::to_string(&items)?)
        .env_remove("WINOPT_SET_REVIEW")
        .stderr(Stdio::inherit());
    if let Some(token) = review {
        command.env("WINOPT_SET_REVIEW", token);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let result = priority::supervise(&mut child, rest[0].parse()?, None, false);
        drop(child.stdin.take());
        let status = child.wait()?;
        result?;
        ensure!(
            status.success(),
            "CPU Set session failed or restore unverified"
        );
    } else {
        ensure!(
            command.stdin(Stdio::null()).status()?.success(),
            "CPU Set preview unavailable"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn core(index: u8, class: u8, ids: &[u32]) -> Core {
        Core {
            group: 0,
            index,
            class,
            ids: ids.to_vec(),
            reserved: false,
        }
    }
    #[test]
    fn only_known_cores_and_all_smt_siblings() {
        let mut rows = vec![core(3, 2, &[71, 90]), core(0, 0, &[39]), core(4, 0, &[23])];
        rows[2].reserved = true;
        assert_eq!(targets(&rows, "split").unwrap(), (vec![71, 90], vec![39]));
        assert_eq!(
            targets(&rows, "performance").unwrap(),
            (vec![71, 90], vec![])
        );
        assert_eq!(targets(&rows, "custom=0,3").unwrap().0, [39, 71, 90]);
        for mode in ["custom=", "custom=4", "custom=7", "custom=3,3", "auto"] {
            assert!(targets(&rows, mode).is_err());
        }
        assert!(targets(&rows[..1], "performance").is_err());
        rows.push(core(7, 1, &[22]));
        assert!(targets(&rows, "split").is_err());
    }
    #[test]
    fn preview_matches_game_jobs_and_current_topology() {
        let cores = [core(0, 0, &[8]), core(1, 1, &[20, 24])];
        let args = "split 100 1 game.exe 200 2 7z.exe"
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert!(matches_preview(
            &cores,
            &args,
            "100:123::20,24;200:321:20:8"
        ));
        for bad in [
            "100:123::20,24",
            "100:123::20;200:321:20:8",
            "100:123::20,24;201:321:20:8",
            "100:123::20,24;200:0::8",
        ] {
            assert!(!matches_preview(&cores, &args, bad));
        }
    }

    #[test]
    fn rejects_missing_pipe_and_unreviewed_or_inconsistent_requests() {
        for args in [
            "performance 101 1 game.exe --approved",
            "performance 101 1 game.exe --approved --cancel-on-eof",
            "split 101 1 game.exe --cancel-on-eof",
            "custom=3 101 1 game.exe 102 2 7z.exe --cancel-on-eof",
            "performance 101 1 game.exe --approved bad --cancel-on-eof",
        ] {
            assert!(
                run(&args
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>())
                .is_err()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn real_cpu_sets_on_disposable_helper_only() -> Result<()> {
        // This helper changes only its own process defaults. No desktop app is targeted.
        let id = physical_cores()?
            .into_iter()
            .find(|c| !c.reserved)
            .context("no available core")?
            .ids[0];
        let (functions, _) = SCRIPT.split_once("Open-Session (ConvertFrom-Json").unwrap();
        let fixture = r#"
        $app=[Diagnostics.Process]::GetCurrentProcess()
        $original=[uint32[]]@(Read-Sets $app)
        $target=[uint32[]]@([uint32]$env:TEST_SET)
        if (($original -join ',') -eq ($target -join ',')) {throw 'already selected'}
        $entry=[pscustomobject]@{App=$app;Before=$original;After=$target;Changed=$false}
        $history=[Collections.Generic.List[string]]::new()
        function Start-Sleep {param($Milliseconds) $history.Add((@(Read-Sets $app) -join ','))}
        Invoke-Session @($entry) ([IO.MemoryStream]::new([byte[]]@(1,0,1)))
        if ($history.Count -ne 3 -or $history[0] -ne $env:TEST_SET -or
            $history[1] -ne ($original -join ',') -or $history[2] -ne $env:TEST_SET -or
            (@(Read-Sets $app) -join ',') -ne ($original -join ',')) {throw 'CPU Set restore failed'}
        "#;
        let out = priority::worker()?
            .env("TEST_SET", id.to_string())
            .arg(format!("{functions}\n{fixture}"))
            .output()?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        ensure!(
            String::from_utf8_lossy(&out.stdout).contains("restored"),
            "No receipt"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn external_change_is_preserved_and_other_job_is_restored() -> Result<()> {
        let (functions, _) = SCRIPT.split_once("Open-Session (ConvertFrom-Json").unwrap();
        let fixture = r#"
        function Read-Sets($App) { return $App.Value }
        function Write-Sets($App,$Ids) { $App.Value=$Ids }
        $a=[pscustomobject]@{Id=11;HasExited=$false;Value=@(3)}
        $b=[pscustomobject]@{Id=12;HasExited=$false;Value=@(5)}
        $rows=@(
            [pscustomobject]@{App=$a;Before=@(3);After=@(7);Changed=$false}
            [pscustomobject]@{App=$b;Before=@(5);After=@(9);Changed=$false}
        )
        function Start-Sleep {param($Milliseconds) $a.Value=@(99)}
        $failed=$false
        try {Invoke-Session $rows ([IO.MemoryStream]::new([byte[]]@(1,0)))} catch {$failed=$true}
        if (-not $failed -or $a.Value[0] -ne 99 -or $b.Value[0] -ne 5) {throw 'rollback conflict'}
        "#;
        let out = priority::worker()?
            .arg(format!("{functions}\n{fixture}"))
            .output()?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    }
}
