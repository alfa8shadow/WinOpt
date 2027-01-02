mod study;
use super::{Storage, cancelled, detect_ac_power_status, unix_ms};
use super::{pair, target::GameProcess};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::{
    io::Write,
    time::{Duration, Instant},
};
use winopt_power::{BALANCED_GUID, active_guid, epp};
use winopt_recovery::epp::Trial;

// Power settings can exist on single-class systems too. Detect CPU classes
// independently of powercfg, then require a fresh AC value for each one.
pub(super) fn class1_required(
    sets: Option<&winopt_cpu::TopologySummary>,
    hybrid: Option<bool>,
) -> Option<bool> {
    match sets {
        Some(t) if !t.efficiency_classes.is_empty() => {
            Some(t.efficiency_classes.len() > 1 || t.efficiency_classes[0].0 == 1)
        }
        _ if hybrid == Some(true) => Some(true),
        _ => None,
    }
}

fn verify_approval(required: bool, observed: Option<u8>, approved: Option<u8>) -> Result<()> {
    ensure!(
        required == observed.is_some() && observed == approved,
        "EPP class 1 missing or changed. Preview again and approve its original value with --expected-ac1."
    );
    Ok(())
}

fn matches_epp(expected: u8, second: Option<u8>) -> Result<bool> {
    Ok(epp::read()? == expected
        && match second {
            Some(v) => epp::read_class1()? == v,
            None => true,
        })
}

struct Options<'a> {
    p_cap: Option<u8>,
    expected1: Option<u8>,
    boost: Option<(u8, u8)>,
    recorder: Option<&'a Path>,
    study_budget: Option<f64>,
    process: Option<GameProcess>,
    proposed: u8,
    seconds: u64,
    untimed: bool,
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
    let mut recorder = None;
    let mut boost = None;
    let mut p_cap = None;
    let mut expected1 = None;
    let (mut study, mut budget) = (false, None);
    let mut while_playing = false;
    let mut until_stopped = false;
    let mut process = None;
    let (mut approved, mut eof) = (false, false);
    while let Some(flag) = args.next() {
        match flag {
            "--hybrid-p-cap" if p_cap.is_none() => {
                p_cap = Some(percent(args.next().context("missing P-core EPP ceiling")?)?);
            }
            "--ac-boost" if boost.is_none() => {
                let old = args
                    .next()
                    .context("missing original Boost")?
                    .parse::<u8>()?;
                let new = args.next().context("missing target Boost")?.parse::<u8>()?;
                ensure!(
                    old <= 6 && new <= 2 && old != new,
                    "invalid Boost transition"
                );
                boost = Some((old, new));
            }
            "--study" if !study => study = true,
            "--max-fps-loss" if budget.is_none() => {
                let value = args
                    .next()
                    .context("missing FPS loss budget")?
                    .parse::<f64>()?;
                ensure!(
                    (0.0..=10.).contains(&value),
                    "FPS loss budget must be 0..10 percent"
                );
                budget = Some(value);
            }
            "--seconds" if seconds.is_none() => {
                seconds = Some(args.next().context("missing duration")?.parse::<u64>()?)
            }
            "--expected-ac" if expected.is_none() => {
                expected = Some(percent(args.next().context("missing expected EPP")?)?)
            }
            "--expected-ac1" if expected1.is_none() => {
                expected1 = Some(percent(args.next().context("missing class 1 EPP")?)?);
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
            "--measure-presentmon" if recorder.is_none() => {
                recorder = Some(Path::new(
                    args.next()
                        .filter(|v| !v.trim().is_empty() && !v.starts_with("--"))
                        .context("missing PresentMon path")?,
                ));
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
            "--while-playing" if !while_playing => while_playing = true,
            "--until-stopped" if !until_stopped => until_stopped = true,
            _ => anyhow::bail!("unexpected or repeated argument {flag}"),
        }
    }
    ensure!(study || budget.is_none(), "--max-fps-loss requires --study");
    ensure!(
        !study || (recorder.is_some() && seconds.is_none()),
        "--study requires a measured game and fixed capture duration. Omit --seconds."
    );
    ensure!(
        !while_playing || (process.is_some() && eof && recorder.is_none() && seconds.is_none()),
        "game sessions require a process and cancellation pipe, without a timer or measurement"
    );
    ensure!(
        !until_stopped || (eof && process.is_none() && recorder.is_none() && seconds.is_none()),
        "untimed profiles require a cancellation pipe and no game, measurement or timer"
    );
    let untimed = while_playing || until_stopped;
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
    ensure!(
        recorder.is_none() || (process.is_some() && seconds >= 50),
        "measurement requires --until-exit and a timeout of at least 50 seconds"
    );
    ensure!(
        boost.is_none() || (approval.is_some() && recorder.is_none() && eof),
        "Boost requires explicit profile approval and cancellation pipe"
    );
    ensure!(
        expected1.is_none() || approval.is_some(),
        "--expected-ac1 requires approval"
    );
    Ok(Options {
        p_cap,
        expected1,
        boost,
        study_budget: study.then(|| budget.unwrap_or(1.)),
        recorder,
        process,
        proposed,
        seconds,
        untimed,
        approval,
    })
}

fn balanced() -> bool {
    active_guid().is_ok_and(|s| s.eq_ignore_ascii_case(BALANCED_GUID))
}

fn allowed() -> bool {
    !cancelled() && detect_ac_power_status() == Some(true) && balanced()
}

struct Measurement<'a> {
    exe: &'a Path,
    game: &'a GameProcess,
    before: PathBuf,
    during: PathBuf,
    baseline: pair::Sample,
    series: winopt_benchmark::TrialSeries,
}

fn capture(
    exe: &Path,
    path: &Path,
    game: &GameProcess,
    expected: u8,
    second: Option<u8>,
) -> Result<()> {
    let check = || -> Result<()> {
        game.verify()?;
        ensure!(
            allowed() && matches_epp(expected, second)?,
            "power settings changed during measurement"
        );
        Ok(())
    };
    check()?;
    let mut last = Instant::now();
    pair::record(exe, path, game, || {
        if last.elapsed() < Duration::from_secs(1) {
            return false;
        }
        last = Instant::now();
        game.verify().is_err() || !allowed()
    })?;
    check()
}

impl<'a> Measurement<'a> {
    fn begin(
        exe: &'a Path,
        game: &'a GameProcess,
        original: u8,
        second: Option<u8>,
    ) -> Result<Self> {
        let dir =
            Path::new("winopt-captures").join(format!("epp-{}-{}", unix_ms()?, std::process::id()));
        std::fs::create_dir_all("winopt-captures")?;
        std::fs::create_dir(&dir)?;
        let before = dir.join("original.csv");
        let during = dir.join("trial.csv");
        crate::focus::await_game(game.pid)?;
        capture(exe, &before, game, original, second)?;
        let series = winopt_benchmark::TrialSeries::default();
        let baseline = pair::read(&before, game.pid, &series)?;
        Ok(Self {
            exe,
            game,
            before,
            during,
            baseline,
            series,
        })
    }
    fn finish(self) -> Result<serde_json::Value> {
        let candidate = pair::read(&self.during, self.game.pid, &self.series)?;
        Ok(pair::comparison(
            &self.before,
            self.baseline,
            &self.during,
            candidate,
        ))
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let Options {
        p_cap,
        expected1,
        boost,
        study_budget,
        recorder,
        process,
        proposed,
        seconds,
        untimed,
        approval,
    } = parse(args)?;
    if let Some(exe) = recorder {
        pair::preflight(exe)?;
    }
    let original = epp::read()?;
    let sets = winopt_cpu::topology_summary().ok();
    let fallback = if sets.is_none() {
        winopt_cpu::CpuTopology::detect(0).intel_hybrid
    } else {
        None
    };
    let required = class1_required(sets.as_ref(), fallback)
        .context("Cannot verify Windows CPU classes. No power settings changed.")?;
    let original1 = required
        .then(epp::read_class1)
        .transpose()
        .context("Cannot read Balanced AC PERFEPP1")?;
    let (proposed, proposed1) = epp::targets(proposed, original1, p_cap);
    let unchanged = original == proposed && original1 == proposed1;
    let heat = proposed < original || original1.zip(proposed1).is_some_and(|(old, new)| new < old);
    if let Some(target) = &process {
        target
            .verify()
            .context("selected process unavailable or restarted")?;
    }
    let identity = process
        .as_ref()
        .map(|p| (p.pid, p.started, p.name.as_str()));
    let still_running = || process.as_ref().is_none_or(|p| p.verify().is_ok());
    let timer = (!untimed).then_some(seconds);
    let Some((expected, path)) = approval else {
        if let Some(budget) = study_budget {
            println!(
                "{}",
                json!({"preview":true,"study":true,"until_exit":identity,"original_ac":original,"class1_required":required,"current_ac1":original1,"proposed_ac1":proposed1,
                "proposed_ac":proposed,"max_fps_loss_percent":budget,"balanced_active":balanced(),
                "ac_power":detect_ac_power_status(),"max_captures":study::MAX_CAPTURES,
                "max_temporary_changes":8,"seconds_per_capture":30,"settle_seconds":study::SETTLE_SECONDS,
                "may_increase_heat":heat,"keep_setting":false})
            );
            return Ok(());
        }
        println!(
            "{}",
            json!({"preview":true,"until_exit":identity,"measured":recorder.is_some(),"original_ac":original,"class1_required":required,"current_ac1":original1,"proposed_ac1":proposed1,"proposed_ac":proposed,
            "seconds":timer,"balanced_active":balanced(),"ac_power":detect_ac_power_status(),
            "unchanged":unchanged,"may_increase_heat":heat})
        );
        return Ok(());
    };
    verify_approval(required, original1, expected1)?;
    ensure!(allowed(), "requires AC power and active Balanced plan");
    ensure!(
        original == expected && (!unchanged || boost.is_some()),
        "stale preview or unchanged EPP"
    );
    let mut db = Storage::open(std::path::Path::new(path))?;
    ensure!(
        db.pending_transactions()?.is_empty(),
        "resolve pending changes first"
    );
    if let Some(budget) = study_budget {
        return study::run(
            &mut db,
            recorder.context("missing recorder")?,
            process.as_ref().context("missing target")?,
            original,
            proposed,
            original1.zip(proposed1),
            budget,
        );
    }
    let measurement = match (recorder, process.as_ref()) {
        (Some(exe), Some(game)) => match Measurement::begin(exe, game, original, original1) {
            Ok(m) => Some(m),
            Err(error) => {
                println!(
                    "{}",
                    json!({"event":"baseline_rejected","error":error.to_string(),"unchanged":true})
                );
                return Ok(());
            }
        },
        _ => None,
    };
    let mut capture_error = None;
    let started_ms = unix_ms()?;
    let id = format!("cpu-epp-{started_ms}");
    let mut reason = "completed";
    Trial {
        id: &id,
        original,
        proposed,
        started_ms,
    }
    .run_with_classes(
        &mut db,
        || allowed() && still_running(),
        || {
            let start = Instant::now();
            if writeln!(
                std::io::stdout(),
                "{}",
                json!({"trial":id,"until_exit":identity,"measured":recorder.is_some(),"applied_boost":boost.map(|(_,b)|b),"applied_ac":proposed,"applied_ac1":proposed1,"seconds":timer})
            )
            .and_then(|_|std::io::stdout().flush()).is_err()
            {
                reason = "output_closed";
                return;
            }
            if let Some(m) = &measurement {
                if let Err(e) = capture(m.exe, &m.during, m.game, proposed,proposed1) {
                    capture_error = Some(e.to_string());
                    reason = if cancelled() { "cancelled" } else { "capture_failed" };
                }
                return;
            }
            let duration = Duration::from_secs(seconds);
            while untimed || start.elapsed() < duration {
                for _ in 0..4 {
                    if cancelled() {
                        reason = "cancelled";
                        return;
                    }
                    std::thread::sleep(
                        if untimed {Duration::from_millis(250)}else{Duration::from_millis(250).min(duration.saturating_sub(start.elapsed()))},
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
        boost,
        original1.zip(proposed1),
    )
    .with_context(|| format!("check recovery state for {id}"))?;
    // Parsing the second CSV can be expensive. Always restore first.
    let mut comparison = None;
    if let Some(m) = measurement
        && reason == "completed"
        && !cancelled()
    {
        match m.finish() {
            Ok(report) => comparison = Some(report),
            Err(error) => {
                capture_error = Some(error.to_string());
                reason = "capture_failed";
            }
        }
    }
    println!(
        "{}",
        json!({"trial":id,"reason":reason,"restored_boost":boost.map(|(b,_)|b),"restored_ac_epp":original,"restored_ac_epp1":original1,"comparison":comparison,"capture_error":capture_error})
    );
    Ok(())
}

#[test]
fn hybrid_approval_cannot_be_inferred_from_the_base_value() {
    let mut sets = winopt_cpu::TopologySummary {
        physical_cores: 4,
        logical_processors: 6,
        smt_cores: 2,
        groups: 1,
        efficiency_classes: vec![(0, 4)],
    };
    assert_eq!(class1_required(Some(&sets), None), Some(false));
    sets.efficiency_classes = vec![(0, 2), (1, 2)];
    assert_eq!(class1_required(Some(&sets), None), Some(true));
    assert_eq!(class1_required(None, Some(true)), Some(true));
    assert_eq!(class1_required(None, None), None);
    assert!(verify_approval(true, Some(40), Some(40)).is_ok());
    assert!(verify_approval(false, None, None).is_ok());
    for stale in [None, Some(33)] {
        assert!(verify_approval(true, Some(40), stale).is_err());
    }
    assert!(verify_approval(true, None, None).is_err());
    assert!(verify_approval(false, None, Some(40)).is_err());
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
    assert!(
        parse(&args(
            "15 --until-exit 2 3 game.exe --measure-presentmon pm.exe"
        ))
        .unwrap()
        .approval
        .is_none()
    );
    assert!(
        parse(&args(
            "15 --until-exit 2 3 game.exe --while-playing --cancel-on-eof"
        ))
        .unwrap()
        .untimed
    );
    assert!(
        parse(&args("80 --until-stopped --cancel-on-eof"))
            .unwrap()
            .untimed
    );
    assert!(!parse(&args("80")).unwrap().untimed);
    assert_eq!(
        parse(&args("80 --hybrid-p-cap 20")).unwrap().p_cap,
        Some(20)
    );
    for v in ["101", "", "20 --hybrid-p-cap 10"] {
        assert!(parse(&args(&format!("80 --hybrid-p-cap {v}"))).is_err());
    }
    let valid = "25 --approved --expected-ac 33 --database test.db --cancel-on-eof --ac-boost 2 1";
    assert_eq!(parse(&args(valid)).unwrap().boost, Some((2, 1)));
    assert_eq!(
        parse(&args(&format!("{valid} --expected-ac1 45")))
            .unwrap()
            .expected1,
        Some(45)
    );
    for bad in ["101", "0 --expected-ac1 20", "-1", ""] {
        assert!(parse(&args(&format!("{valid} --expected-ac1 {bad}"))).is_err());
    }
    assert!(parse(&args("15 --expected-ac1 33")).is_err());
    for bad in ["7 1", "2 3", "1 1", "1", "2 1 --ac-boost 2 1"] {
        assert!(parse(&args(&valid.replace("2 1", bad))).is_err());
    }
    assert!(parse(&args("25 --ac-boost 2 1")).is_err());
    assert!(parse(&args(&valid.replace("--cancel-on-eof", ""))).is_err());
    for s in [
        "80 --until-stopped",
        "80 --until-stopped --cancel-on-eof --seconds 60",
        "80 --until-stopped --cancel-on-eof --until-exit 2 3 game.exe",
        "80 --until-stopped --cancel-on-eof --until-stopped",
        "15 --while-playing --cancel-on-eof",
        "15 --until-exit 2 3 game.exe --while-playing",
        "15 --until-exit 2 3 game.exe --while-playing --cancel-on-eof --seconds 60",
        "15 --until-exit 2 3 game.exe --while-playing --cancel-on-eof --measure-presentmon pm.exe",
        "15 --measure-presentmon pm.exe",
        "15 --until-exit 2 3 game.exe --measure-presentmon pm.exe --seconds 49",
        "15 --until-exit 2 3 game.exe --measure-presentmon --approved",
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
