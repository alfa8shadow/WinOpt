//! Bind a complete comparison to one running process, including automatic sweeps.
use anyhow::{Context, Result, bail};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Debug, PartialEq, Eq)]
pub struct GameProcess {
    pub pid: u32,
    pub name: String,
    pub(super) started: u64,
}

impl GameProcess {
    pub fn resolve(name: Option<&str>, pid: Option<u32>) -> Result<Self> {
        let mut system = System::new()?;
        let ids = pid.map(|id| [Pid::from_u32(id)]);
        let scope = match &ids {
            Some(ids) => ProcessesToUpdate::Some(ids),
            None => ProcessesToUpdate::All,
        };
        system.refresh_processes_specifics(
            scope,
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );
        let matches = system
            .processes()
            .values()
            .filter(|p| {
                pid.is_none_or(|id| p.pid().as_u32() == id)
                    && name.is_none_or(|n| p.name().eq_ignore_ascii_case(std::ffi::OsStr::new(n)))
            })
            .map(|p| Self {
                pid: p.pid().as_u32(),
                name: p.name().to_string_lossy().into_owned(),
                started: p.start_time(),
            });
        Self::unique(matches)
    }
    fn unique(mut matches: impl Iterator<Item = Self>) -> Result<Self> {
        let target = matches.next().context("target process is not running")?;
        if matches.next().is_some() {
            bail!("multiple processes match the name; select --process-id");
        }
        if target.started == 0 || target.pid == 0 || target.name.is_empty() {
            bail!("cannot verify process identity");
        }
        Ok(target)
    }
    fn check(&self, current: Self) -> Result<()> {
        if *self != current {
            bail!("target process changed or restarted; repeat the entire comparison");
        }
        Ok(())
    }
    /// Bind the GUI selection before the first measurement, even when the PID was reused.
    pub fn check_selection(&self, args: &[String]) -> Result<()> {
        let mut flags = args
            .iter()
            .enumerate()
            .filter(|(_, s)| *s == "--expect-game");
        let Some((index, _)) = flags.next() else {
            return Ok(());
        };
        let [start, name, ..] = &args[index + 1..] else {
            bail!("--expect-game requires start time and executable name");
        };
        if flags.next().is_some()
            || start.parse::<u64>().ok() != Some(self.started)
            || !self.name.eq_ignore_ascii_case(name)
        {
            bail!("selected game changed; refresh the process list and select the game again");
        }
        Ok(())
    }

    pub fn verify(&self) -> Result<()> {
        self.check(Self::resolve(None, Some(self.pid))?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn game(pid: u32, started: u64) -> GameProcess {
        GameProcess {
            pid,
            started,
            name: "game.exe".into(),
        }
    }
    #[test]
    fn rejects_ambiguous_names_and_unverifiable_processes() {
        assert!(GameProcess::unique([game(1, 2), game(2, 2)].into_iter()).is_err());
        assert!(GameProcess::unique([game(1, 0)].into_iter()).is_err());
        assert!(GameProcess::unique(std::iter::empty()).is_err());
    }
    #[test]
    fn rejects_restarts_even_with_reused_pid() {
        let original = game(42, 1);
        assert!(original.check(game(42, 1)).is_ok());
        assert!(original.check(game(42, 2)).is_err());
        assert!(original.check(game(43, 1)).is_err());
    }
    #[test]
    fn selection_is_checked_before_the_first_capture() {
        let target = game(42, 123);
        let check = |text: &str| {
            target.check_selection(
                &text
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            )
        };
        assert!(check("").is_ok());
        assert!(check("--expect-game 123 GAME.exe").is_ok());
        for args in [
            "--expect-game 124 game.exe",
            "--expect-game 123 other.exe",
            "--expect-game 123",
            "--expect-game 123 game.exe --expect-game 123 game.exe",
        ] {
            assert!(check(args).is_err());
        }
    }

    #[test]
    fn current_test_process_is_stable() {
        let pid = std::process::id();
        let target = GameProcess::resolve(None, Some(pid)).unwrap();
        assert_eq!(target.pid, pid);
        target.verify().unwrap();
    }
}
