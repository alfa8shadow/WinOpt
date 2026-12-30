//! On-demand foreground checks for game measurements. Never read window titles
//! or record the identity of the application that took focus.
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

#[cfg(windows)]
pub(super) fn foreground(pid: u32) -> Option<bool> {
    let window = winsafe::HWND::GetForegroundWindow()?;
    let (_, owner) = window.GetWindowThreadProcessId();
    (owner != 0).then(|| owner == pid && window.IsWindowVisible() && !window.IsIconic())
}

#[cfg(not(windows))]
pub(super) fn foreground(_pid: u32) -> Option<bool> {
    None
}

/// Give the user time to switch back from the desktop or terminal before the
/// first recording. Never extend the lifetime of a temporary setting here.
pub(super) fn await_game(pid: u32) -> Result<()> {
    let start = Instant::now();
    if foreground(pid) == Some(true) {
        return Ok(());
    }
    eprintln!("Switch to the game within 15 seconds and keep it in the foreground.");
    loop {
        ensure!(!super::cancelled(), "cancelled");
        if foreground(pid) == Some(true) {
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "Game window not in the foreground. Verify the selected process and switch back to the game."
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Keep the entire raw recording for diagnosis and let a timed recorder
/// close its own ETW session before refusing an interrupted trial.
pub(super) fn watch(
    capture: &mut winopt_benchmark::PresentMonCapture,
    pid: u32,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Focus> {
    let mut focus = Focus::default();
    let start = Instant::now();
    capture.wait_until(|| {
        focus.sample(pid, start.elapsed());
        cancelled()
    })?;
    focus.verify()?;
    Ok(focus)
}

#[derive(Default)]
pub(super) struct Focus {
    next: Duration,
    samples: u32,
    away: u32,
    unknown: u32,
}

impl Focus {
    pub fn sample(&mut self, pid: u32, elapsed: Duration) {
        self.observe(elapsed, || foreground(pid));
    }

    fn observe(&mut self, elapsed: Duration, read: impl FnOnce() -> Option<bool>) {
        if elapsed < self.next {
            return;
        }
        self.next = elapsed + Duration::from_millis(500);
        self.samples += 1;
        match read() {
            Some(true) => {}
            Some(false) => self.away += 1,
            None => self.unknown += 1,
        }
    }

    pub fn valid(&self) -> bool {
        self.samples > 0 && self.away == 0 && self.unknown == 0
    }

    pub fn report(&self) -> serde_json::Value {
        serde_json::json!({"samples":self.samples, "outside_game":self.away, "unavailable":self.unknown, "consistent":self.valid()})
    }

    pub fn verify(&self) -> Result<()> {
        ensure!(
            self.valid(),
            "Game foreground unconfirmed ({} outside game, {} unavailable, {} checks). Repeat in the same scene without switching windows or minimizing.",
            self.away,
            self.unknown,
            self.samples
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_or_unavailable_focus_invalidates_the_entire_run() {
        for interruption in [Some(false), None] {
            let mut monitor = Focus::default();
            assert!(monitor.verify().is_err());
            monitor.observe(Duration::ZERO, || Some(true));
            monitor.observe(Duration::from_millis(499), || panic!("polled too soon"));
            monitor.verify().unwrap();
            monitor.observe(Duration::from_millis(500), || interruption);
            monitor.observe(Duration::from_secs(1), || Some(true));
            assert!(monitor.verify().is_err());
            assert_eq!(monitor.samples, 3);
            assert_eq!(monitor.unknown, u32::from(interruption.is_none()));
            assert_eq!(monitor.away, u32::from(interruption == Some(false)));
            assert_eq!(monitor.report()["consistent"], false);
        }
    }
    #[test]
    fn no_catch_up_reads_after_a_stall() {
        let mut monitor = Focus::default();
        for ms in [0, 100, 500, 1300, 5000, 5100, 5200] {
            monitor.observe(Duration::from_millis(ms), || Some(true));
        }
        assert_eq!(monitor.samples, 4);
        monitor.verify().unwrap();
    }
}
