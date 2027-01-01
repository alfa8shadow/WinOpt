//! Explicit, process-scoped CPU scheduling trial for a single background job.
mod measurement;
use super::{cancelled, target::GameProcess};
use anyhow::{Context, Result, bail};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

use winopt_optimizer::{BACKGROUND_JOBS, supports_background_trial};
const SCRIPT: &str = include_str!("priority.ps1");

struct Trial {
    game: u32,
    job: u32,
    name: String,
    seconds: u32,
    approved: bool,
    expected: Option<(u64, u64)>,
    presentmon: Option<PathBuf>,
}
impl Trial {
    fn parse(args: &[String]) -> Result<Self> {
        let [game, job, name, flags @ ..] = args else {
            bail!("expected game PID, background PID and executable name")
        };
        let game = game.parse::<u32>()?;
        let job = job.parse::<u32>()?;
        let name = name.to_ascii_lowercase();
        if game <= 4
            || job <= 4
            || game == job
            || job == std::process::id()
            || game == std::process::id()
        {
            bail!("select two distinct application PIDs");
        }
        if !supports_background_trial(&name) {
            bail!("supported background jobs: {}", BACKGROUND_JOBS.join(", "));
        }
        let mut seconds = None;
        let mut focused = false;
        let mut approved = false;
        let mut cancel_on_eof = false;
        let mut expected = None;
        let mut presentmon = None;
        let mut it = flags.iter();
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--while-focused" if !focused => focused = true,
                "--approved" if !approved => approved = true,
                "--cancel-on-eof" if !cancel_on_eof => cancel_on_eof = true,
                "--expect-starts" if expected.is_none() => {
                    let a = it.next().context("missing game start")?.parse::<u64>()?;
                    let b = it.next().context("missing job start")?.parse::<u64>()?;
                    if a == 0 || b == 0 {
                        bail!("unknown process start");
                    }
                    expected = Some((a, b));
                }
                "--measure-presentmon" if presentmon.is_none() => {
                    let path = it
                        .next()
                        .filter(|v| !v.starts_with("--") && !v.trim().is_empty())
                        .context("missing PresentMon executable")?;
                    presentmon = Some(PathBuf::from(path));
                }
                "--seconds" if seconds.is_none() => {
                    seconds = Some(it.next().context("missing duration")?.parse::<u32>()?)
                }
                _ => bail!("unknown or duplicate option {flag}"),
            }
        }
        if focused
            && (seconds.is_some() || presentmon.is_some() || expected.is_none() || !cancel_on_eof)
        {
            bail!(
                "focus mode requires --expect-starts and --cancel-on-eof, without timing or recording"
            );
        }
        let seconds = seconds.unwrap_or(60);
        if !(10..=600).contains(&seconds) {
            bail!("trial duration must be 10..600 seconds");
        }
        if presentmon.is_some() && seconds < 50 {
            bail!("measured trials require a priority timeout of at least 50 seconds");
        }
        Ok(Self {
            presentmon,
            game,
            job,
            name,
            seconds: if focused { 0 } else { seconds },
            approved,
            expected,
        })
    }
}

fn worker() -> Result<Command> {
    let shell = PathBuf::from(std::env::var_os("SystemRoot").context("missing SystemRoot")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !shell.is_absolute() || !shell.is_file() {
        bail!("Windows PowerShell unavailable");
    }
    let mut command = Command::new(shell);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    Ok(command)
}

pub fn run(args: &[String]) -> Result<()> {
    let trial = Trial::parse(args)?;
    if !cfg!(windows) {
        bail!("background trials require Windows");
    }
    let game = GameProcess::resolve(None, Some(trial.game))?;
    let job = GameProcess::resolve(Some(&trial.name), Some(trial.job))?;
    if trial
        .expected
        .is_some_and(|starts| starts != (game.started, job.started))
    {
        bail!("process changed since selection; refresh the process list");
    }
    let mut command = worker()?;
    // Never interpolate user input into the script. Closing stdin signals
    // cancellation, including if this process exits unexpectedly.
    if cancelled() {
        bail!("trial cancelled");
    }
    command
        .arg(SCRIPT)
        .env("WINOPT_GAME_ID", game.pid.to_string())
        .env("WINOPT_GAME_START", game.started.to_string())
        .env("WINOPT_JOB_ID", job.pid.to_string())
        .env("WINOPT_JOB_START", job.started.to_string())
        .env("WINOPT_JOB_NAME", &trial.name)
        .env("WINOPT_DURATION", trial.seconds.to_string())
        .env("WINOPT_APPROVED", if trial.approved { "yes" } else { "no" })
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some(exe) = &trial.presentmon {
        measurement::preflight(exe)?;
        if trial.approved {
            return measurement::run(command, &game, &job, exe, trial.seconds);
        }
    }
    if trial.seconds == 0 && trial.approved {
        let mut child = command.stdout(Stdio::piped()).spawn()?;
        let result = supervise(&mut child, game.pid);
        drop(child.stdin.take());
        let status = child.wait()?;
        result?;
        if !status.success() {
            bail!("session failed or restore unverified. Check the selected task");
        }
        return Ok(());
    }
    let mut child = command.spawn()?;
    loop {
        if cancelled() {
            drop(child.stdin.take());
        }
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                bail!(
                    "trial failed or restoration was not verified. Check the selected job in Task Manager"
                );
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

// The helper requests one fresh reading at a time. Never queue stale
// foreground decisions or forward heartbeats into the GUI's output buffer.
fn supervise(child: &mut std::process::Child, pid: u32) -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    let reader = BufReader::new(child.stdout.take().context("missing helper output")?);
    let mut output = std::io::stdout().lock();
    for line in reader.lines() {
        let line = line?;
        if line == "focus?" {
            if cancelled() {
                drop(child.stdin.take());
            } else if let Some(pipe) = &mut child.stdin {
                let active = super::focus::foreground(pid) == Some(true);
                pipe.write_all(&[u8::from(active)])?;
            }
        } else {
            writeln!(output, "{line}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(input: &str) -> Result<Trial> {
        Trial::parse(
            &input
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    }
    #[test]
    fn trial_is_preview_unless_explicit_and_bounded() {
        let t = parse("101 102 7z.exe").unwrap();
        assert!(!t.approved);
        assert_eq!(t.seconds, 60);
        assert!(
            parse("101 102 HandBrakeCLI.exe --seconds 10 --approved")
                .unwrap()
                .approved
        );
        assert_eq!(
            parse("101 102 7z.exe --cancel-on-eof --expect-starts 5 6")
                .unwrap()
                .expected,
            Some((5, 6))
        );
        let measured = parse("101 102 7z.exe --measure-presentmon pm.exe").unwrap();
        assert!(!measured.approved);
        assert!(measured.presentmon.is_some());
        let session = "101 102 7z.exe --while-focused --expect-starts 1 2 --cancel-on-eof";
        assert_eq!(parse(session).unwrap().seconds, 0);
        assert!(!parse(session).unwrap().approved);
        assert!(parse(&format!("{session} --approved")).unwrap().approved);
        for extra in [
            "--seconds 60",
            "--measure-presentmon pm.exe",
            "--while-focused",
        ] {
            assert!(parse(&format!("{session} {extra}")).is_err());
        }
        for invalid in [
            "101 102 7z.exe --while-focused --cancel-on-eof",
            "101 102 7z.exe --while-focused --expect-starts 1 2",
            "101 102 7z.exe --measure-presentmon pm.exe --seconds 49",
            "101 102 7z.exe --measure-presentmon --approved",
            "101 102 7z.exe --measure-presentmon a --measure-presentmon b",
            "101 102 7z.exe --expect-starts 5 0",
            "101 102 7z.exe --expect-starts 5",
            "101 101 ffmpeg.exe",
            "101 4 7z.exe",
            "101 102 explorer.exe",
            "101 102 7z.exe --seconds 601",
            "101 102 7z.exe --seconds 0",
            "101 102 7z.exe --approved --approved",
            "101 102 7z.exe --high",
        ] {
            assert!(parse(invalid).is_err());
        }
    }
    #[test]
    #[cfg(windows)]
    fn helper_changes_only_its_own_priority_and_restores_on_pipe_close() {
        // Use the short-lived test helper itself, never a desktop user's job.
        use std::io::Write;
        let (functions, _) = SCRIPT.split_once("$game = Get-TrialProcess").unwrap();
        let fixture = r#"
        $game = [pscustomobject]@{Id=11;HasExited=$false}
        $job = [Diagnostics.Process]::GetCurrentProcess()
        $job.PriorityClass = 'Normal'
        $states = [Collections.Generic.List[string]]::new()
        function Start-Sleep {param($Milliseconds) $states.Add((Read-TrialPriority $job))}
        Invoke-Trial $game $job ([Console]::OpenStandardInput()) 0 $true
        if (($states -join ',') -ne 'BelowNormal,Normal,BelowNormal') {throw 'real priority transition failed'}
        if ((Read-TrialPriority $job) -ne 'Normal') {throw 'pipe close did not restore'}
        "#;
        let mut child = worker()
            .unwrap()
            .arg(format!("{functions}\n{fixture}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&[1, 0, 1]).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let out = String::from_utf8_lossy(&result.stdout);
        assert!(out.contains("restored_verified"));
        assert_eq!(out.matches("focus?").count(), 4);
    }

    #[test]
    #[cfg(windows)]
    fn worker_rolls_back_fake_job_and_respects_external_changes() {
        // Run only the functions with in-memory objects. No application is opened.
        let (functions, _) = SCRIPT.split_once("$game = Get-TrialProcess").unwrap();
        let fixture = r#"
        $game=[pscustomobject]@{Id=11;HasExited=$false}
        $job=[pscustomobject]@{Id=12;ProcessName='test';PriorityClass='Normal';HasExited=$false;Reads=0}
        $job | Add-Member -MemberType ScriptMethod -Name Refresh -Value { $this.Reads++ }
        $stop=[pscustomobject]@{IsCompleted=$false}
        Invoke-Trial $game $job $stop 0 $false
        if ($job.Reads -ne 1 -or $job.PriorityClass -ne 'Normal') {throw 'preview failed'}
        $signals = [IO.MemoryStream]::new([byte[]]@(0,1,1,0,1))
        $states = [Collections.Generic.List[string]]::new()
        function Start-Sleep {param($Milliseconds) $states.Add($job.PriorityClass)}
        Invoke-Trial $game $job $signals 0 $true
        if (($states -join ',') -ne 'Normal,BelowNormal,BelowNormal,Normal,BelowNormal') {throw 'bad focus transitions'}
        if ($job.PriorityClass -ne 'Normal') {throw 'EOF restore failed'}
        function Start-Sleep {param($Milliseconds) $game.HasExited=$true}
        Invoke-Trial $game $job ([IO.MemoryStream]::new([byte[]]@(1))) 0 $true
        if ($job.PriorityClass -ne 'Normal') {throw 'exit restore failed'}
        $game.HasExited=$false
        function Start-Sleep {param($Milliseconds) $stop.IsCompleted=$true}
        Invoke-Trial $game $job $stop 10 $true
        $stop.IsCompleted=$false
        if ($job.PriorityClass -ne 'Normal') {throw 'restore failed'}
        function Start-Sleep {param($Milliseconds) $job.PriorityClass='Idle'}
        $conflict=$false
        try {Invoke-Trial $game $job $stop 10 $true} catch {$conflict=$true}
        if (-not $conflict -or $job.PriorityClass -ne 'Idle') {throw 'lost independent change'}
        $job.PriorityClass='Normal'
        $conflict=$false
        try {Invoke-Trial $game $job ([IO.MemoryStream]::new([byte[]]@(1,0))) 0 $true} catch {$conflict=$true}
        if (-not $conflict -or $job.PriorityClass -ne 'Idle') {throw 'lost change in session'}
        "#;
        let result = worker()
            .unwrap()
            .arg(format!("{functions}\n{fixture}"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let out = String::from_utf8_lossy(&result.stdout);
        assert!(out.contains("restored_verified"));
        assert_eq!(out.matches("trial_started").count(), 5);
    }
}
