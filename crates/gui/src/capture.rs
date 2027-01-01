//! Run recorder probing and capture off the UI thread, even with monitoring paused.
use super::ProcessRow;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use winopt_benchmark::{PresentMonCapture, probe_presentmon};

pub(super) struct Job {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<String, String>>>,
}

fn verify(target: &ProcessRow) -> Result<(), String> {
    let pid = Pid::from_u32(target.pid);
    let mut system = System::new().map_err(|e| e.to_string())?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().without_tasks(),
    );
    if target.started == 0
        || !system.process(pid).is_some_and(|p| {
            p.start_time() == target.started
                && p.name()
                    .eq_ignore_ascii_case(std::ffi::OsStr::new(&target.name))
        })
    {
        return Err(
            "Process changed or exited. Refresh the list and select the game again.".into(),
        );
    }
    Ok(())
}

impl Job {
    pub(super) fn start(exe: String, output: String, target: ProcessRow, seconds: u32) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let worker = thread::spawn(move || {
            let recorder = crate::recorder::Recorder::open(&exe).map_err(|e| e.to_string())?;
            probe_presentmon(&recorder.path)
                .and_then(|caps| caps.check_timed_pid())
                .map_err(|e| e.to_string())?;
            verify(&target)?;
            if cancelled.load(Ordering::Acquire) {
                return Err("Cancelled".into());
            }
            let mut capture = PresentMonCapture::timed_pid(
                &recorder.path,
                Path::new(&output),
                target.pid,
                seconds,
            )
            .map_err(|e| e.to_string())?;
            capture
                .wait_until(|| cancelled.load(Ordering::Acquire))
                .map_err(|e| e.to_string())?;
            verify(&target)?;
            Ok(output)
        });
        Self {
            stop,
            worker: Some(worker),
        }
    }

    pub(super) fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub(super) fn poll(&mut self) -> Option<Result<String, String>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        let result = self
            .worker
            .take()?
            .join()
            .unwrap_or_else(|_| Err("PresentMon worker failed".into()));
        Some(result)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
