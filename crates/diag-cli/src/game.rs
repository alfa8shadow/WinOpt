use super::{
    Storage, change_plan, current_active_plan, detect_ac_power_status, load_profile,
    power_restore_report,
};
use anyhow::{Context, Result, bail};
use std::{fs::File, io::Write, path::Path, sync::mpsc, time::Duration};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

struct Options {
    desktop: bool,
    watch: bool,
    interval: Duration,
    database: Option<String>,
}
fn options(args: &[String]) -> Result<Options> {
    let mut desktop = false;
    let mut watch = false;
    let mut approved = false;
    let mut interval = None;
    let mut database = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--desktop" if !desktop => desktop = true,
            "--watch" if !watch => watch = true,
            "--approved" if !approved => approved = true,
            "--interval" if interval.is_none() => {
                interval = Some(it.next().context("missing interval")?.parse::<u64>()?)
            }
            "--database" if database.is_none() => {
                database = Some(
                    it.next()
                        .filter(|v| !v.starts_with("--") && !v.is_empty())
                        .context("missing database")?
                        .clone(),
                )
            }
            _ => bail!("unexpected or duplicate option {arg}"),
        }
    }
    let seconds = interval.unwrap_or(15);
    if !(5..=120).contains(&seconds) {
        bail!("interval must be 5 to 120 seconds");
    }
    if approved != database.is_some() {
        bail!("temporary changes require both --approved and --database");
    }
    Ok(Options {
        desktop,
        watch,
        interval: Duration::from_secs(seconds),
        database,
    })
}

fn running(system: &mut System, paths: &[String]) -> bool {
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .without_tasks(),
    );
    system.processes().values().any(|p| {
        p.exe()
            .and_then(Path::to_str)
            .is_some_and(|exe| paths.iter().any(|target| target.eq_ignore_ascii_case(exe)))
    })
}

#[derive(Default)]
struct Session {
    active: bool,
    blocked: bool,
    misses: u8,
}
#[derive(Debug, PartialEq)]
enum Action {
    Start,
    End,
    Idle,
}
impl Session {
    fn tick(&mut self, playing: bool, powered: bool) -> Action {
        if !playing {
            self.misses = self.misses.saturating_add(1);
            if self.misses >= 2 {
                self.blocked = false;
            }
        } else {
            self.misses = 0;
        }
        if self.active && (!powered || self.misses >= 2) {
            self.active = false;
            self.blocked = playing;
            Action::End
        } else if playing && powered && !self.active && !self.blocked {
            self.active = true;
            Action::Start
        } else {
            Action::Idle
        }
    }
}
fn restore(id: &mut Option<String>, db: &str) -> Result<()> {
    if let Some(tx) = id.take() {
        let report = power_restore_report(&[
            tx.clone(),
            "--approved".into(),
            "--database".into(),
            db.into(),
        ])
        .with_context(|| format!("check transaction {tx} in {db}"))?;
        if report["restored"] != true {
            bail!("unverified restore for {tx}");
        }
    }
    Ok(())
}
fn verify_reviewed(profile: &winopt_profiles::PerformanceProfile, line: &str) -> Result<()> {
    let reviewed: winopt_profiles::PerformanceProfile = serde_json::from_str(line)?;
    if profile != &reviewed {
        bail!("profile changed after review; open it again");
    }
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    let (path, flags) = args.split_first().context("expected profile.json")?;
    let opts = options(flags)?;
    let profile = load_profile(path)?;
    if opts.desktop {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        verify_reviewed(&profile, &line)?;
    }
    let paths = &profile.executable_paths;
    if paths.is_empty()
        || paths
            .iter()
            .any(|s| !Path::new(s).is_absolute() || !s.to_ascii_lowercase().ends_with(".exe"))
    {
        bail!("provide absolute game executable paths");
    }
    let target = profile
        .power_plan_guid
        .context("profile requires a power plan GUID")?;
    let mut system = System::new()?;
    let (send, stop) = mpsc::sync_channel(1);
    if opts.desktop {
        let disconnect = send.clone();
        std::thread::spawn(move || {
            // EOF also arrives if the desktop process exits unexpectedly.
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            let _ = disconnect.try_send(());
        });
    }
    ctrlc::set_handler(move || {
        let _ = send.try_send(());
    })?;
    let mut session = Session::default();
    let mut transaction = None;
    let mut lock: Option<(File, File)> = None;
    let db = opts.database.as_deref().unwrap_or_default();
    let result = (|| -> Result<()> {
        loop {
            if stop.try_recv().is_ok() {
                break;
            }
            let playing = running(&mut system, paths);
            let supply = if playing || session.active {
                detect_ac_power_status()
            } else {
                None
            };
            let powered = opts.database.is_none() || supply == Some(true);
            match session.tick(playing, powered) {
                Action::Start => {
                    if opts.database.is_some() {
                        let writer = winopt_recovery::writer::acquire()?;
                        let file = File::options()
                            .create(true)
                            .truncate(false)
                            .write(true)
                            .open(format!("{db}.session.lock"))?;
                        file.try_lock()
                            .context("another session owns this database")?;
                        lock = Some((writer, file));
                        if !Storage::open(db)?.pending_transactions()?.is_empty() {
                            bail!("inspect pending transactions with --restore-db before starting");
                        }
                        let original = current_active_plan()?;
                        if !running(&mut system, paths)
                            || detect_ac_power_status() != Some(true)
                            || stop.try_recv().is_ok()
                        {
                            break;
                        }
                        let report = change_plan(
                            &[
                                target.clone(),
                                "--approved".into(),
                                "--database".into(),
                                db.into(),
                                "--expected-current".into(),
                                original,
                            ],
                            true,
                        )?;
                        if report["changed"] == true {
                            transaction = Some(
                                report["transaction_id"]
                                    .as_str()
                                    .context("missing transaction")?
                                    .to_owned(),
                            );
                        }
                    }
                    writeln!(
                        std::io::stdout(),
                        "{}",
                        serde_json::json!({"event":"game_started","profile":profile.id,"target":target,"adequate_power":supply,"preview":opts.database.is_none(),"transaction":transaction})
                    )?;
                    if opts.database.is_none() && !opts.watch {
                        break;
                    }
                }
                Action::End => {
                    restore(&mut transaction, db)?;
                    lock.take();
                    writeln!(
                        std::io::stdout(),
                        "{}",
                        serde_json::json!({"event":"session_ended","adequate_power":supply})
                    )?;
                    if !opts.watch {
                        break;
                    }
                }
                Action::Idle if !opts.watch && !session.active => {
                    writeln!(
                        std::io::stdout(),
                        "{}",
                        serde_json::json!({"event":"skipped","game_running":playing,"adequate_power":supply})
                    )?;
                    break;
                }
                Action::Idle => {
                    if opts.desktop && playing && !session.active && !powered {
                        writeln!(
                            std::io::stdout(),
                            "{}",
                            serde_json::json!({"event":"waiting_for_power"})
                        )?;
                    }
                }
            }
            if stop.recv_timeout(opts.interval).is_ok() {
                break;
            }
        }
        Ok(())
    })();
    restore(&mut transaction, db)?;
    result?;
    if opts.desktop {
        writeln!(
            std::io::stdout(),
            "{}",
            serde_json::json!({"event":"session_closed"})
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_requires_an_exact_preview_and_separate_approval() {
        let mut profile = winopt_profiles::built_in_profiles().remove(0);
        let line = serde_json::to_string(&profile).unwrap();
        assert!(verify_reviewed(&profile, &line).is_ok());
        profile.executable_paths.push("changed.exe".into());
        assert!(verify_reviewed(&profile, &line).is_err());
        assert!(verify_reviewed(&profile, "").is_err());
        assert!(
            options(&["--desktop".into(), "--watch".into()])
                .unwrap()
                .database
                .is_none()
        );
        assert!(options(&["--desktop".into(), "--desktop".into()]).is_err());
    }
    #[test]
    fn executable_matching_requires_full_path() {
        let path = std::env::current_exe().unwrap();
        let mut system = System::new().unwrap();
        assert!(running(&mut system, &[path.to_string_lossy().to_string()]));
        assert!(!running(
            &mut system,
            &[path.file_name().unwrap().to_string_lossy().to_string()]
        ));
    }
    #[test]
    fn permission_is_explicit_and_polling_is_bounded() {
        assert!(options(&[]).unwrap().database.is_none());
        for arg in ["--approved", "--database", "--approve"] {
            assert!(options(&[arg.into()]).is_err());
        }
        assert!(options(&["--interval".into(), "1".into()]).is_err());
        assert!(options(&["--database".into(), "--approved".into()]).is_err());
    }
    #[test]
    fn transient_miss_does_not_toggle_plan() {
        let mut s = Session::default();
        for (playing, action) in [
            (true, Action::Start),
            (false, Action::Idle),
            (true, Action::Idle),
            (false, Action::Idle),
            (false, Action::End),
            (true, Action::Start),
        ] {
            assert_eq!(s.tick(playing, true), action);
        }
    }
    #[test]
    fn losing_power_blocks_reapplication_until_exit() {
        let mut s = Session::default();
        assert_eq!(s.tick(true, true), Action::Start);
        assert_eq!(s.tick(true, false), Action::End);
        assert_eq!(s.tick(true, true), Action::Idle);
        s.tick(false, true);
        s.tick(false, true);
        assert_eq!(s.tick(true, true), Action::Start);
    }
}
