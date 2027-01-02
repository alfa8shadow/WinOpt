//! Explicit, process-scoped CPU scheduling trial for selected background jobs.
mod demand;
mod load;
mod measurement;
use super::{cancelled, target::GameProcess};
use anyhow::{Context, Result, bail};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

use winopt_optimizer::{BACKGROUND_JOBS, MAX_FOCUS_JOBS, supports_background_trial};
const ECO: &str = include_str!("priority/eco.ps1");
const SCRIPT: &str = include_str!("priority.ps1");

pub fn valid_eco_masks(s: &str, jobs: usize) -> bool {
    (1..=MAX_FOCUS_JOBS).contains(&jobs)
        && s.split(',').count() == jobs
        && s.split(',').all(|pair| {
            pair.split_once(':')
                .is_some_and(|(a, b)| [a, b].iter().all(|n| matches!(*n, "0" | "1" | "4" | "5")))
        })
}

struct Trial {
    game: u32,
    job: u32,
    name: String,
    extra: Vec<(u32, u64, String)>,
    seconds: u32,
    approved: bool,
    adaptive: bool,
    pressure: bool,
    eco: bool,
    eco_masks: Option<String>,
    expected: Option<(u64, u64)>,
    creation: Option<String>,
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
        let mut extra = Vec::new();
        let mut seconds = None;
        let mut focused = false;
        let mut adaptive = false;
        let mut pressure = false;
        let mut eco = false;
        let mut eco_masks = None;
        let mut approved = false;
        let mut cancel_on_eof = false;
        let mut expected = None;
        let mut creation = None;
        let mut presentmon = None;
        let mut it = flags.iter();
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--also-job" => {
                    let pid = it
                        .next()
                        .context("missing additional PID")?
                        .parse::<u32>()?;
                    let start = it
                        .next()
                        .context("missing additional start")?
                        .parse::<u64>()?;
                    let exe = it
                        .next()
                        .context("missing additional executable")?
                        .to_ascii_lowercase();
                    if extra.len() >= MAX_FOCUS_JOBS - 1
                        || pid <= 4
                        || pid == std::process::id()
                        || pid == game
                        || pid == job
                        || start == 0
                        || !supports_background_trial(&exe)
                        || extra.iter().any(|(id, _, _)| *id == pid)
                    {
                        bail!(
                            "select distinct supported jobs with known start times, up to {MAX_FOCUS_JOBS} total"
                        );
                    }
                    extra.push((pid, start, exe));
                }
                "--while-focused" if !focused => focused = true,
                "--adaptive-cpu" if !adaptive => adaptive = true,
                "--eco-qos" if !eco => eco = true,
                "--expect-eco" if eco_masks.is_none() => {
                    eco_masks = Some(it.next().context("missing power masks")?.clone())
                }
                "--cpu-pressure" if !pressure => pressure = true,
                "--approved" if !approved => approved = true,
                "--cancel-on-eof" if !cancel_on_eof => cancel_on_eof = true,
                "--expect-created" if creation.is_none() => {
                    creation = Some(it.next().context("missing preview creation times")?.clone());
                }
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
        if eco && (!adaptive || (approved && creation.is_none())) {
            bail!("EcoQoS requires adaptive mode and reviewed process identities for approval");
        }
        if (eco && approved) != eco_masks.is_some()
            || eco_masks
                .as_ref()
                .is_some_and(|s| !valid_eco_masks(s, 1 + extra.len()))
        {
            bail!("provide --expect-eco with the reviewed masks only when approving EcoQoS");
        }
        if pressure && !adaptive {
            bail!("--cpu-pressure requires --adaptive-cpu");
        }
        if adaptive && !focused {
            bail!("adaptive CPU requires --while-focused");
        }
        if !focused && !extra.is_empty() {
            bail!("additional jobs require --while-focused");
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
            extra,
            game,
            job,
            name,
            seconds: if focused { 0 } else { seconds },
            approved,
            adaptive,
            pressure,
            eco,
            eco_masks,
            expected,
            creation,
        })
    }
}

// Bind the owner's primary token and creation time to the same process handle.
// No SID is serialized, logged or sent to the worker.
#[cfg(windows)]
pub(super) fn verified_creation(pid: u32, require_owner: bool) -> Result<u64> {
    use winsafe::{EqualSid, HPROCESS, TokenInfo, co};
    let process = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, pid)
        .context("Cannot verify process handle")?;
    if require_owner {
        let own = HPROCESS::GetCurrentProcess().OpenProcessToken(co::TOKEN::QUERY)?;
        let other = process.OpenProcessToken(co::TOKEN::QUERY)?;
        let TokenInfo::User(a) = own.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::User)? else {
            bail!("Missing current user")
        };
        let TokenInfo::User(b) = other.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::User)?
        else {
            bail!("Missing job user")
        };
        if !EqualSid(
            a.User.Sid().context("Missing current SID")?,
            b.User.Sid().context("Missing job SID")?,
        )? {
            bail!("The background process must belong to this user");
        }
    }
    let creation: u64 = process.GetProcessTimes()?.0.into();
    if creation == 0 {
        bail!("Missing process creation time");
    }
    Ok(creation)
}

#[cfg(not(windows))]
pub(super) fn verified_creation(_: u32, _: bool) -> Result<u64> {
    bail!("Windows required")
}

pub(super) fn worker() -> Result<Command> {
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
    command
        .env_remove("WINOPT_ECO")
        .env_remove("WINOPT_EXPECT_ECO");
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    Ok(command)
}

pub fn run(args: &[String]) -> Result<()> {
    let trial = Trial::parse(args)?;
    if !cfg!(windows) {
        bail!("background trials require Windows");
    }
    if trial.pressure {
        let topology = winopt_cpu::topology_summary().context("Cannot verify CPU groups")?;
        if topology.groups != 1 || topology.logical_processors > 64 {
            bail!("System CPU pressure mode requires a single processor group");
        }
    }
    let game = GameProcess::resolve(None, Some(trial.game))?;
    let job = GameProcess::resolve(Some(&trial.name), Some(trial.job))?;
    if trial
        .expected
        .is_some_and(|starts| starts != (game.started, job.started))
    {
        bail!("process changed since selection; refresh the process list");
    }
    let mut extra = Vec::new();
    let game_created = verified_creation(game.pid, false)?;
    let job_created = verified_creation(job.pid, true)?;
    let mut creation = format!("{game_created},{job_created}");
    for (pid, start, name) in &trial.extra {
        let other = GameProcess::resolve(Some(name), Some(*pid))?;
        if other.started != *start {
            bail!("background job changed since selection; refresh the process list");
        }
        let created = verified_creation(*pid, true)?;
        creation.push(',');
        creation.push_str(&created.to_string());
        extra.push(serde_json::json!({"pid":pid,"started":start,"name":name,"created":created}));
    }
    if trial
        .creation
        .as_ref()
        .is_some_and(|expected| expected != &creation)
    {
        bail!("Process changed after preview. Refresh and review the jobs again.");
    }
    let mut command = worker()?;
    // Never interpolate user input into the script. Closing stdin signals
    // cancellation, including if this process exits unexpectedly.
    if cancelled() {
        bail!("trial cancelled");
    }
    if trial.eco {
        command
            .arg(format!("{ECO}\n{SCRIPT}"))
            .env("WINOPT_ECO", "yes");
        if let Some(value) = &trial.eco_masks {
            command.env("WINOPT_EXPECT_ECO", value);
        }
    } else {
        command.arg(SCRIPT);
    }
    command
        .env("WINOPT_ADAPTIVE", if trial.adaptive { "yes" } else { "no" })
        .env("WINOPT_PRESSURE", if trial.pressure { "yes" } else { "no" })
        .env("WINOPT_GAME_CREATED", game_created.to_string())
        .env("WINOPT_JOB_CREATED", job_created.to_string())
        .env("WINOPT_CREATED", creation)
        .env("WINOPT_GAME_ID", game.pid.to_string())
        .env("WINOPT_GAME_START", game.started.to_string())
        .env("WINOPT_JOB_ID", job.pid.to_string())
        .env("WINOPT_JOB_START", job.started.to_string())
        .env("WINOPT_EXTRA_JOBS", serde_json::to_string(&extra)?)
        .env("WINOPT_JOB_NAME", &trial.name)
        .env("WINOPT_DURATION", trial.seconds.to_string())
        .env("WINOPT_APPROVED", if trial.approved { "yes" } else { "no" })
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some(exe) = &trial.presentmon {
        measurement::preflight(exe)?;
        if trial.approved {
            return measurement::run(
                command,
                &game,
                &job,
                exe,
                trial.seconds,
                [(game.pid, game_created), (job.pid, job_created)],
            );
        }
    }
    if trial.seconds == 0 && trial.approved {
        let mut child = command.stdout(Stdio::piped()).spawn()?;
        let result = supervise(
            &mut child,
            game.pid,
            trial.adaptive.then_some(1 + trial.extra.len()),
            trial.pressure,
        );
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
pub(super) fn supervise(
    child: &mut std::process::Child,
    pid: u32,
    jobs: Option<usize>,
    pressure: bool,
) -> Result<()> {
    let mut counter = None;
    let mut gate = demand::Gate::default();
    let start = std::time::Instant::now();
    use std::io::{BufRead, BufReader, Write};
    let reader = BufReader::new(child.stdout.take().context("missing helper output")?);
    let mut output = std::io::stdout().lock();
    for line in reader.lines() {
        let line = line?;
        if line == "focus?" || line.starts_with("cpu? ") || (jobs.is_some() && line == "idle?") {
            if cancelled() {
                drop(child.stdin.take());
            } else if let Some(pipe) = &mut child.stdin {
                let active = super::focus::foreground(pid) == Some(true);
                // 0x80 is outside all four-job masks. Only the adaptive worker
                // understands it. A wakeup requests a fresh baseline immediately.
                const PAUSE: u8 = 0x80;
                if line == "idle?" {
                    pipe.write_all(&[if active { 0 } else { PAUSE }])?;
                    continue;
                }
                if pressure {
                    if !active {
                        counter = None;
                    } else if let Some(native) = &mut counter {
                        gate.observe_pressure(winopt_telemetry::CpuCounter::sample_native(native))?;
                    } else {
                        // Start at the first focused heartbeat, excluding helper startup.
                        counter = Some(winopt_telemetry::CpuCounter::start());
                    }
                }
                let mask = match jobs {
                    Some(count) => gate.decide(&line, count, active, start.elapsed())?,
                    None if line == "focus?" => u8::from(active),
                    None => bail!("unexpected CPU request"),
                };
                pipe.write_all(&[if jobs.is_some() && !active {
                    PAUSE
                } else {
                    mask
                }])?;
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
    fn multiple_jobs_are_limited_to_distinct_explicit_focus_targets() {
        let base = "101 102 7zG.exe --while-focused --expect-starts 1 2 --cancel-on-eof";
        let three = format!("{base} --also-job 103 3 WinRAR.exe --also-job 104 4 rar.exe");
        let four = format!("{three} --also-job 105 5 ffmpeg.exe");
        let t = parse(&four).unwrap();
        assert_eq!(t.extra.len(), 3);
        assert!(!t.approved);
        assert!(parse(&format!("{four} --also-job 106 6 7za.exe")).is_err());
        for bad in [
            "101 1 7z.exe",
            "102 3 rar.exe",
            "103 9 ffmpeg.exe",
            "105 0 rar.exe",
            "105 2 explorer.exe",
            "105 2",
            "4 1 7z.exe",
        ] {
            assert!(parse(&format!("{three} --also-job {bad}")).is_err());
        }
        assert!(parse("101 102 rar.exe --also-job 103 2 7z.exe").is_err());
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
        assert!(
            parse(&format!("{session} --adaptive-cpu"))
                .unwrap()
                .adaptive
        );
        assert!(parse("101 102 7z.exe --adaptive-cpu").is_err());
        assert!(parse(&format!("{session} --cpu-pressure")).is_err());
        assert!(
            parse(&format!("{session} --adaptive-cpu --cpu-pressure"))
                .unwrap()
                .pressure
        );
        assert!(
            parse(&format!(
                "{session} --adaptive-cpu --cpu-pressure --cpu-pressure"
            ))
            .is_err()
        );
        assert!(parse(&format!("{session} --adaptive-cpu --adaptive-cpu")).is_err());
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
    fn owner_and_creation_are_bound_to_the_same_process() -> Result<()> {
        let pid = std::process::id();
        let created = verified_creation(pid, true)?;
        assert_eq!(verified_creation(pid, false)?, created);
        assert!(verified_creation(0, true).is_err());
        let (functions, _) = SCRIPT
            .split_once("$game = Get-TrialProcess")
            .context("script layout")?;
        let fixture = r#"
        $p = [Diagnostics.Process]::GetProcessById([int]$env:TEST_PID)
        $time = ([DateTimeOffset]$p.StartTime).ToUnixTimeSeconds()
        $created = [long]$env:TEST_CREATION
        if ($p.StartTime.ToFileTimeUtc() -ne $created) {throw 'creation does not match'}
        if ($p.SessionId -ne 0) {
            $null = Get-TrialProcess $p.Id $time $created
        }
        foreach ($invalid in @(0, ($created + 1))) {
            $accepted = $true
            try { $null = Get-TrialProcess $p.Id $time $invalid } catch { $accepted = $false }
            if ($accepted) {throw 'accepted a stale identity'}
        }
        "#;
        let output = worker()?
            .env("TEST_PID", pid.to_string())
            .env("TEST_CREATION", created.to_string())
            .arg(format!("{functions}\n{fixture}"))
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn group_checks_every_job_and_isolates_restore_failures() {
        let (functions, _) = SCRIPT.split_once("$game = Get-TrialProcess").unwrap();
        let fixture = r#"
        function New-TestJob([int]$Number) {
            $p=[pscustomobject]@{Id=$Number;ProcessName='test';PriorityClass='Normal';HasExited=$false;Reads=0}
            $p | Add-Member -MemberType ScriptMethod -Name Refresh -Value { $this.Reads++ }
            return $p
        }
        $game=[pscustomobject]@{Id=11;HasExited=$false}
        $a=New-TestJob 12
        $b=New-TestJob 13
        $pair=@($a,$b)
        $b.PriorityClass='Idle'
        $failed=$false
        try {Invoke-Trial $game $pair ([IO.MemoryStream]::new([byte[]]@(1))) 0 $true} catch {$failed=$true}
        if (-not $failed -or $a.Reads -ne 1 -or $a.PriorityClass -ne 'Normal') {throw 'partial preflight'}
        $b.PriorityClass='Normal'
        function Start-Sleep {param($Milliseconds) $a.PriorityClass='Idle'}
        $failed=$false
        try {Invoke-Trial $game $pair ([IO.MemoryStream]::new([byte[]]@(1,0))) 0 $true} catch {$failed=$true}
        if (-not $failed -or $a.PriorityClass -ne 'Idle' -or $b.PriorityClass -ne 'Normal') {throw 'isolated rollback failed'}
        $a.PriorityClass='Normal'
        $states = [Collections.Generic.List[string]]::new()
        function Start-Sleep {param($Milliseconds) $a.HasExited=$true; $states.Add($b.PriorityClass)}
        Invoke-Trial $game $pair ([IO.MemoryStream]::new([byte[]]@(1,0,1))) 0 $true
        if (($states -join ',') -ne 'BelowNormal,Normal,BelowNormal' -or $b.PriorityClass -ne 'Normal') {throw 'remaining job stopped'}
        "#;
        let output = worker()
            .unwrap()
            .arg(format!("{functions}\n{fixture}"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let out = String::from_utf8_lossy(&output.stdout);
        let events: Vec<serde_json::Value> = out
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        assert_eq!(events[0]["job_pids"], serde_json::json!([12, 13]));
        let end = events.last().unwrap();
        assert_eq!(end["restored"], serde_json::json!([13]));
        assert_eq!(end["exited"], serde_json::json!([12]));
    }

    #[test]
    fn eco_requires_adaptive_session_and_reviewed_masks() {
        let session =
            "101 102 7z.exe --while-focused --expect-starts 1 2 --cancel-on-eof --eco-qos";
        assert!(parse(session).is_err());
        let preview = format!("{session} --adaptive-cpu");
        assert!(parse(&preview).unwrap().eco);
        assert!(parse(&format!("{preview} --approved --expect-eco 0:0")).is_err());
        let apply = format!("{preview} --approved --expect-created 123,456");
        assert!(parse(&apply).is_err());
        assert!(parse(&format!("{apply} --expect-eco 5:4")).is_ok());
        assert!(valid_eco_masks("0:0,5:4", 2));
        for masks in ["0:0,5:4", "0:2", "7:1", "5:04", "1:1:0"] {
            assert!(parse(&format!("{apply} --expect-eco {masks}")).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn eco_worker_roundtrip_and_external_changes() {
        let (functions, _) = SCRIPT.split_once("$game = Get-TrialProcess").unwrap();
        let fixture = r#"
        $game = [pscustomobject]@{Id=1;HasExited=$false;TotalProcessorTime=[TimeSpan]::Zero}
        $game | Add-Member -MemberType ScriptMethod -Name Refresh -Value {}
        $job = [Diagnostics.Process]::GetCurrentProcess()
        $job.PriorityClass = 'Normal'
        $original = Read-EcoPolicy $job
        $speed = Get-SpeedPolicy $original
        $env:WINOPT_EXPECT_ECO = ('{0}:{1}' -f $original.ControlMask,$original.StateMask)
        $states = [Collections.Generic.List[string]]::new()
        function Start-Sleep {param($Milliseconds) $states.Add((Get-SpeedPolicy (Read-EcoPolicy $job)).ToString())}
        Invoke-Trial $game $job ([IO.MemoryStream]::new([byte[]]@(1,0,1))) 0 $true
        if (($states -join ',') -ne "3,$speed,3" -or (Get-SpeedPolicy (Read-EcoPolicy $job)) -ne $speed -or
            (Read-TrialPriority $job) -ne 'Normal') {throw 'incorrect transition'}

        function Read-EcoPolicy($App) {return [pscustomobject]@{ControlMask=$App.Control;StateMask=$App.State}}
        function Write-EcoPolicy($App,$Policy) {$App.Control=$Policy.ControlMask;$App.State=$Policy.StateMask}
        $job=[pscustomobject]@{Id=12;ProcessName='job';PriorityClass='Normal';HasExited=$false;TotalProcessorTime=[TimeSpan]::Zero;Control=5;State=4}
        $job | Add-Member -MemberType ScriptMethod -Name Refresh -Value {}
        $env:WINOPT_EXPECT_ECO='0:0'
        try {
            Invoke-Trial $game $job ([IO.MemoryStream]::new([byte[]]@(1))) 0 $true
            throw 'accepted stale preview'
        } catch { if ($_.Exception.Message -notlike 'Power policy changed*') { throw } }
        $env:WINOPT_EXPECT_ECO='5:4'
        function Start-Sleep {param($Milliseconds) if ($job.Control -ne 5 -or $job.State -ne 5) {throw 'lost timer flag'}}
        Invoke-Trial $game $job ([IO.MemoryStream]::new([byte[]]@(1))) 0 $true
        if ($job.Control -ne 5 -or $job.State -ne 4) {throw 'lost original policy'}
        function Start-Sleep {param($Milliseconds) $job.Control=4;$job.State=4}
        try {
            Invoke-Trial $game $job ([IO.MemoryStream]::new([byte[]]@(1))) 0 $true
            throw 'ignored external change'
        } catch { if ($_.Exception.Message -notlike 'Check priority or EcoQoS*') { throw } }
        if ($job.Control -ne 4 -or $job.State -ne 4 -or $job.PriorityClass -ne 'Normal') {throw 'incorrect conflict rollback'}
        # A handled terminating error can leave $? false for powershell -Command.
        Write-Output 'verified policy and priority rollback'
        "#;
        let output = worker()
            .unwrap()
            .env("WINOPT_ECO", "yes")
            .env("WINOPT_ADAPTIVE", "yes")
            .arg(format!("{ECO}\n{functions}\n{fixture}"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("verified policy and priority rollback"),
            "{}\n{stdout}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(windows)]
    #[test]
    fn adaptive_pause_restores_before_skipping_counters_and_resumes_fresh() -> Result<()> {
        let (functions, _) = SCRIPT
            .split_once("$game = Get-TrialProcess")
            .context("script layout")?;
        let fixture = r#"
        $game=[pscustomobject]@{Id=1;HasExited=$false;TotalProcessorTime=[TimeSpan]::Zero;Reads=0}
        $game | Add-Member -MemberType ScriptMethod -Name Refresh -Value { $this.Reads++ }
        $job=[pscustomobject]@{Id=2;HasExited=$false;PriorityClass='Normal';TotalProcessorTime=[TimeSpan]::Zero}
        $job | Add-Member -MemberType ScriptMethod -Name Refresh -Value {}
        $states=[Collections.Generic.List[string]]::new()
        function Start-Sleep {param($Milliseconds) $states.Add($job.PriorityClass)}
        Invoke-Trial $game $job ([IO.MemoryStream]::new([byte[]]@(1,128,128,128,0,0,1))) 0 $true
        if (($states -join ',') -ne 'BelowNormal,Normal,Normal,Normal,Normal,BelowNormal') {throw 'incorrect pause or restart'}
        if ($game.Reads -ne 5 -or $job.PriorityClass -ne 'Normal') {throw 'unexpected sampling or missing restore'}
        "#;
        let output = worker()?
            .env("WINOPT_ADAPTIVE", "yes")
            .arg(format!("{functions}\n{fixture}"))
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .matches("idle?")
                .count(),
            3
        );
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn adaptive_worker_routes_masks_and_restores_on_disconnect() {
        let (functions, _) = SCRIPT.split_once("$game = Get-TrialProcess").unwrap();
        let fixture = r#"
        $game = [Diagnostics.Process]::GetCurrentProcess()
        $job = [pscustomobject]@{Id=0;HasExited=$false;PriorityClass='Normal';TotalProcessorTime=[TimeSpan]::Zero}
        $job | Add-Member -MemberType ScriptMethod -Name Refresh -Value {}
        $other = [Diagnostics.Process]::GetCurrentProcess()
        $other.PriorityClass = 'Normal'
        $mockGame = [pscustomobject]@{Id=1;HasExited=$false;TotalProcessorTime=$game.TotalProcessorTime}
        $mockGame | Add-Member -MemberType ScriptMethod -Name Refresh -Value {}
        $states = [Collections.Generic.List[string]]::new()
        function Start-Sleep {param($Milliseconds) $states.Add($job.PriorityClass + '/' + (Read-TrialPriority $other))}
        Invoke-Trial $mockGame @($job,$other) ([IO.MemoryStream]::new([byte[]]@(1,2,0,3))) 0 $true
        if (($states -join ',') -ne 'BelowNormal/Normal,Normal/BelowNormal,Normal/Normal,BelowNormal/BelowNormal') {throw 'wrong mask'}
        if ($job.PriorityClass -ne 'Normal' -or (Read-TrialPriority $other) -ne 'Normal') {throw 'missing restore'}
        "#;
        let output = worker()
            .unwrap()
            .env("WINOPT_ADAPTIVE", "yes")
            .arg(format!("{functions}\n{fixture}"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .matches("cpu? ")
                .count(),
            5
        );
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
