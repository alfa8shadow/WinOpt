use super::target::GameProcess;
use super::{Storage, cancelled, detect_ac_power_status, unix_ms};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    io::Write,
    time::{Duration, Instant},
};
use winopt_power::{BALANCED_GUID, active_guid, epp};
use winopt_recovery::epp::Trial;

struct Options<'a> {
    process: Option<GameProcess>,
    proposed: u8,
    seconds: u64,
    approval: Option<(u8, &'a str)>,
}

fn percent(s: &str) -> Result<u8> {
    let value = s.parse::<u8>()?;
    ensure!(value <= 100, "EPP must be in 0..100");
    Ok(value)
}

fn parse(args: &[String]) -> Result<Options<'_>> {
    let mut args = args.iter().map(String::as_str);
    let proposed = percent(args.next().context("missing target EPP")?)?;
    let (mut seconds, mut expected, mut database) = (None, None, None);
    let mut process = None;
    let (mut approved, mut eof) = (false, false);
    while let Some(flag) = args.next() {
        match flag {
            "--seconds" if seconds.is_none() => {
                seconds = Some(args.next().context("missing duration")?.parse::<u64>()?)
            }
            "--expected-ac" if expected.is_none() => {
                expected = Some(percent(args.next().context("missing expected EPP")?)?)
            }
            "--database" if database.is_none() => {
                database = Some(
                    args.next()
                        .filter(|s| {
                            !s.trim().is_empty() && !s.starts_with("--") && *s != ":memory:"
                        })
                        .context("missing persistent database path")?,
                )
            }
            "--until-exit" if process.is_none() => {
                let pid = args.next().context("missing process ID")?.parse::<u32>()?;
                let started = args
                    .next()
                    .context("missing process start time")?
                    .parse::<u64>()?;
                let name = args.next().context("missing process name")?;
                ensure!(
                    pid != 0 && started != 0 && !name.trim().is_empty() && !name.starts_with("--"),
                    "invalid process identity"
                );
                process = Some(GameProcess {
                    pid,
                    started,
                    name: name.into(),
                });
            }
            "--approved" if !approved => approved = true,
            "--cancel-on-eof" if !eof => eof = true,
            _ => anyhow::bail!("unexpected or repeated argument {flag}"),
        }
    }
    let seconds = seconds.unwrap_or(60);
    ensure!(
        (10..=600).contains(&seconds),
        "duration must be 10..600 seconds"
    );
    let approval = match (approved, expected, database) {
        (false, None, None) => None,
        (true, Some(old), Some(path)) => Some((old, path)),
        _ => anyhow::bail!("a trial requires --approved, --expected-ac and --database together"),
    };
    Ok(Options {
        process,
        proposed,
        seconds,
        approval,
    })
}

fn balanced() -> bool {
    active_guid().is_ok_and(|s| s.eq_ignore_ascii_case(BALANCED_GUID))
}

fn allowed() -> bool {
    !cancelled() && detect_ac_power_status() == Some(true) && balanced()
}

pub fn run(args: &[String]) -> Result<()> {
    let Options {
        process,
        proposed,
        seconds,
        approval,
    } = parse(args)?;
    let original = epp::read()?;
    if let Some(target) = &process {
        target
            .verify()
            .context("selected process unavailable or restarted")?;
    }
    let identity = process
        .as_ref()
        .map(|p| (p.pid, p.started, p.name.as_str()));
    let still_running = || process.as_ref().is_none_or(|p| p.verify().is_ok());
    let Some((expected, path)) = approval else {
        println!(
            "{}",
            json!({"preview":true,"until_exit":identity,"original_ac":original,"proposed_ac":proposed,
            "seconds":seconds,"balanced_active":balanced(),"ac_power":detect_ac_power_status(),
            "unchanged":original==proposed,"may_increase_heat":proposed<original})
        );
        return Ok(());
    };
    ensure!(allowed(), "requires AC power and active Balanced plan");
    ensure!(
        original == expected && original != proposed,
        "stale preview or unchanged EPP"
    );
    let mut db = Storage::open(std::path::Path::new(path))?;
    ensure!(
        db.pending_transactions()?.is_empty(),
        "resolve pending changes first"
    );
    let started_ms = unix_ms()?;
    let id = format!("cpu-epp-{started_ms}");
    let mut reason = "completed";
    Trial {
        id: &id,
        original,
        proposed,
        started_ms,
    }
    .run(
        &mut db,
        || allowed() && still_running(),
        || {
            let start = Instant::now();
            if writeln!(
                std::io::stdout(),
                "{}",
                json!({"trial":id,"until_exit":identity,"applied_ac":proposed,"seconds":seconds})
            )
            .is_err()
            {
                reason = "output_closed";
                return;
            }
            let duration = Duration::from_secs(seconds);
            while start.elapsed() < duration {
                for _ in 0..4 {
                    if cancelled() {
                        reason = "cancelled";
                        return;
                    }
                    std::thread::sleep(
                        Duration::from_millis(250).min(duration.saturating_sub(start.elapsed())),
                    );
                }
                if !still_running() {
                    reason = "process_lost";
                    return;
                }
                if !allowed() {
                    reason = if cancelled() {
                        "cancelled"
                    } else {
                        "power_changed"
                    };
                    return;
                }
            }
        },
        || unix_ms().unwrap_or(started_ms),
    )
    .with_context(|| format!("check recovery state for {id}"))?;
    println!(
        "{}",
        json!({"trial":id,"reason":reason,"restored_ac_epp":original})
    );
    Ok(())
}

#[test]
fn preview_and_approval_are_distinct() {
    let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    assert!(parse(&args("15")).unwrap().approval.is_none());
    assert_eq!(
        parse(&args("0 --approved --expected-ac 33 --database test.db"))
            .unwrap()
            .approval,
        Some((33, "test.db"))
    );
    for s in [
        "15 --until-exit 0 3 test.exe",
        "15 --until-exit 1 0 test.exe",
        "15 --until-exit 1 2 --approved",
        "15 --until-exit 1 2",
        "15 --until-exit 1 2 test.exe --until-exit 1 2 test.exe",
        "101",
        "0 --seconds 601",
        "0 --seconds 9",
        "0 --approved",
        "0 --approved --database x",
        "0 --expected-ac 33 --approved",
        "0 --approved --expected-ac 33 --database :memory:",
        "10 --seconds 60 --seconds 10",
    ] {
        assert!(parse(&args(s)).is_err());
    }
}

#[test]
fn exit_guard_rejects_reused_pid_before_any_power_change() {
    let current = GameProcess::resolve(None, Some(std::process::id())).unwrap();
    let mut args = [
        "15".into(),
        "--until-exit".into(),
        current.pid.to_string(),
        current.started.to_string(),
        current.name,
    ];
    parse(&args).unwrap().process.unwrap().verify().unwrap();
    args[3] = (current.started + 1).to_string();
    assert!(parse(&args).unwrap().process.unwrap().verify().is_err());
}
