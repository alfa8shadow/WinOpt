//! One diagnostic capture. No power changes and no persistent process history.
mod contrast;
use super::{cancelled, option_text, option_value, target::GameProcess};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{collections::HashMap, ffi::OsStr, fs, path::PathBuf, time::Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use winopt_benchmark::{FpsRecord, PresentMonCapture, TimingReport, parse_trial};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Io {
    read: u64,
    written: u64,
}

impl Io {
    fn since(self, old: Self) -> Option<Self> {
        Some(Self {
            read: self.read.checked_sub(old.read)?,
            written: self.written.checked_sub(old.written)?,
        })
    }

    fn bytes(self) -> u64 {
        self.read.saturating_add(self.written)
    }

    fn report(self) -> Value {
        json!({"read_bytes":self.read, "written_bytes":self.written})
    }
}

type Identity = (u32, u64);
#[derive(Default)]
struct IoWindow {
    game: Option<Io>,
    other: Option<(String, Identity, Io)>,
}

#[derive(Default)]
struct IoSampler {
    previous: HashMap<Identity, Io>,
    current: HashMap<Identity, Io>,
}

impl IoSampler {
    // Keep only consecutive observations. A first reading includes the
    // process lifetime and must never be treated as a one-second burst.
    fn observe<'a>(
        &mut self,
        rows: impl Iterator<Item = (Identity, &'a OsStr, Io)>,
        target: Identity,
        excluded: &[u32],
    ) -> IoWindow {
        let mut window = IoWindow::default();
        let mut leader = None;
        let mut max_bytes = 0;
        self.current.clear();
        for (key, name, totals) in rows {
            if key.1 == 0 || (key != target && excluded.contains(&key.0)) {
                continue;
            }
            self.current.insert(key, totals);
            let Some(delta) = self.previous.get(&key).and_then(|old| totals.since(*old)) else {
                continue;
            };
            if key == target {
                window.game = Some(delta);
            } else if delta.bytes() > max_bytes {
                max_bytes = delta.bytes();
                leader = Some((name, key, delta));
            }
        }
        window.other =
            leader.map(|(name, key, delta)| (name.to_string_lossy().into_owned(), key, delta));
        std::mem::swap(&mut self.previous, &mut self.current);
        window
    }

    fn update(&mut self, system: &System, target: &GameProcess, excluded: &[u32]) -> IoWindow {
        let rows = system.processes().values().map(|p| {
            let io = p.disk_usage();
            (
                (p.pid().as_u32(), p.start_time()),
                p.name(),
                Io {
                    read: io.total_read_bytes,
                    written: io.total_written_bytes,
                },
            )
        });
        self.observe(rows, (target.pid, target.started), excluded)
    }
}

struct Load {
    io: IoWindow,
    from: f64,
    to: f64,
    peak_core: f32,
    available: u64,
    background: Option<(String, Identity, f32)>,
}
fn refresh(system: &mut System) {
    system.refresh_cpu_usage();
    system.refresh_memory();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cpu()
            .with_disk_usage()
            .without_tasks(),
    );
}

fn sample(
    system: &mut System,
    start: Instant,
    from: f64,
    excluded: &[u32],
    target: &GameProcess,
    io: &mut IoSampler,
) -> Load {
    refresh(system);
    let to = start.elapsed().as_secs_f64();
    let cores = system.cpus().len().max(1) as f32;
    let background = system
        .processes()
        .values()
        .filter(|p| {
            !excluded.contains(&p.pid().as_u32()) && p.cpu_usage().is_finite() && p.cpu_usage() > 0.
        })
        .max_by(|a, b| a.cpu_usage().total_cmp(&b.cpu_usage()))
        .map(|p| {
            (
                p.name().to_string_lossy().into_owned(),
                (p.pid().as_u32(), p.start_time()),
                (p.cpu_usage() / cores).min(100.),
            )
        });
    Load {
        io: io.update(system, target, excluded),
        from,
        to,
        background,
        peak_core: system.cpus().iter().map(|c| c.usage()).fold(0., f32::max),
        available: system.available_memory(),
    }
}

// PresentMon timestamps are relative to its own session. Include every overlapping
// sample across the startup/exit uncertainty instead of claiming exact alignment.
fn nearby(load: &[Load], time: f64, slack: f64) -> Vec<Value> {
    load.iter()
        .filter(|w| w.from <= time + slack && w.to > time && w.to - w.from <= 2.)
        .map(|w| {
            json!({"from_s":w.from,"to_s":w.to,"busy_core_percent":w.peak_core,
        "game_io":w.io.game.map(Io::report),
        "top_other_io":w.io.other.as_ref().map(|(name,(pid,started),io)| json!({
            "name":name,"pid":pid,"started_unix_s":started,
            "read_bytes":io.read,"written_bytes":io.written
        })),
        "available_bytes":w.available,"top_other_cpu":w.background.as_ref().map(|(name,(pid,started),cpu)|
        json!({"name":name,"pid":pid,"started_unix_s":started,"cpu_percent":cpu}))})
        })
        .collect()
}

fn alignment(seconds: u32, elapsed: f64, first: f64, last: f64) -> Option<f64> {
    let slack = elapsed - f64::from(seconds);
    if !(0.0..=1.0).contains(&slack)
        || first < 0.
        || last > elapsed
        || last - first < 0.9 * f64::from(seconds)
    {
        return None;
    }
    Some(slack)
}

pub fn run(args: &[String]) -> Result<()> {
    let pid = option_text(args, "--process-id")
        .context("expected --process-id")?
        .parse::<u32>()?;
    let seconds = option_text(args, "--timed")
        .map(|v| v.parse::<u32>())
        .transpose()?
        .unwrap_or(30);
    if !(10..=120).contains(&seconds) || pid == 0 {
        bail!("expected positive PID and 10..120 seconds");
    }
    let exe = option_value(args, "--presentmon").context("expected --presentmon")?;
    let target = GameProcess::resolve(None, Some(pid))?;
    target.check_selection(args)?;
    crate::pair::preflight(&exe)?;
    crate::focus::await_game(pid)?;
    let dir =
        option_value(args, "--capture-dir").unwrap_or_else(|| PathBuf::from("winopt-captures"));
    fs::create_dir_all(&dir)?;
    let output = dir.join(format!(
        "quick-{}-{}.csv",
        super::unix_ms()?,
        std::process::id()
    ));
    if output.try_exists()? {
        bail!("capture already exists");
    }
    let mut system = System::new()?;
    refresh(&mut system);
    if cancelled() {
        bail!("cancelled");
    }
    let mut io = IoSampler::default();
    io.update(&system, &target, &[0, pid, std::process::id()]);
    let mut load = Vec::new();
    let mut previous = 0.;
    target.verify()?;
    let mut supply = crate::device::SupplyTrace::default();
    supply.sample();
    let mut capture = PresentMonCapture::timed_pid(&exe, &output, pid, seconds)?;
    let start = Instant::now();
    let excluded = [
        0,
        pid,
        std::process::id(),
        capture.recorder_pid().unwrap_or_default(),
    ];
    let mut focus = crate::focus::Focus::default();
    capture.wait_until(|| {
        focus.sample(pid, start.elapsed());
        if cancelled() {
            return true;
        }
        if start.elapsed().as_secs_f64() - previous >= 1. {
            supply.sample();
            let w = sample(&mut system, start, previous, &excluded, &target, &mut io);
            previous = w.to;
            load.push(w);
        }
        false
    })?;
    let elapsed = start.elapsed().as_secs_f64();
    supply.sample();
    if cancelled() {
        bail!("capture failed or cancelled");
    }
    if elapsed - previous >= 0.3 {
        load.push(sample(
            &mut system,
            start,
            previous,
            &excluded,
            &target,
            &mut io,
        ));
    }
    target.verify()?;
    let metrics = parse_trial(fs::File::open(&output)?, Some(pid))?;
    if metrics.len() < 120 {
        bail!("insufficient data for spike detection (120 frames required)");
    }
    let frames: Vec<_> = metrics.iter().map(|m| m.frame.clone()).collect();
    let timings = TimingReport::from_metrics(&metrics);
    let summary = FpsRecord::from_timed_frames(&frames, &timings)?;
    let coverage = winopt_benchmark::CaptureCoverage::assess(&frames, seconds)?;
    let slack = alignment(
        seconds,
        elapsed,
        frames[0].timestamp_seconds,
        frames[frames.len() - 1].timestamp_seconds,
    )
    .filter(|_| coverage.usable() && focus.valid());
    let contrast = slack.filter(|_| !supply.changed()).and_then(|s| {
        // The details list contains only the ten worst frames. Keep every
        // qualifying frame out of the reference group, including smaller spikes.
        let threshold = timings.pacing.threshold_ms?;
        let times: Vec<_> = frames
            .iter()
            .filter(|f| f.frame_time_ms >= threshold)
            .map(|f| f.timestamp_seconds)
            .collect();
        contrast::compare(
            &load,
            &times,
            frames[0].timestamp_seconds,
            frames[frames.len() - 1].timestamp_seconds,
            s,
        )
    });
    let spikes: Vec<_> = timings
        .pacing
        .worst
        .iter()
        .map(|spike| {
            let windows = slack
                .map(|s| nearby(&load, spike.timestamp_seconds, s))
                .unwrap_or_default();
            json!({"spike":spike,"windows":windows})
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"status":"quick_check","supply":supply.report(),"pid":pid,"game_name":target.name,"game_started_unix_s":target.started,
        "capture":output,"coverage":coverage,"foreground":focus.report(),"summary":summary,"timings":timings,"spikes":spikes,"alignment_slack_s":slack,"load_contrast":contrast,
        "note":"Approximate one-second sampling. Process I/O counters include cached and non-disk activity. Overlap does not establish cause."})
        )?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_game_and_background_io_without_counting_first_samples_or_helpers() {
        let mut sampler = IoSampler::default();
        let row = |pid, started, name: &'static str, read, written| {
            ((pid, started), OsStr::new(name), Io { read, written })
        };
        let mut sample = |n: u64| {
            sampler.observe(
                [
                    row(1, 10, "game", 500 + n, 50),
                    row(2, 20, "worker", 100, 20 + n * 2),
                    row(3, 30, "recorder", 0, n * 500),
                    row(4, 40 + n, "reused", 10000 * n, 0),
                    row(5, 50, "reset", 100 - n, n * 10),
                ]
                .into_iter(),
                (1, 10),
                &[0, 1, 3],
            )
        };
        let first = sample(0);
        assert!(first.game.is_none() && first.other.is_none());
        let next = sample(10);
        assert_eq!(
            next.game,
            Some(Io {
                read: 10,
                written: 0
            })
        );
        assert_eq!(
            next.other,
            Some((
                "worker".into(),
                (2, 20),
                Io {
                    read: 0,
                    written: 20
                }
            ))
        );
        let idle = sample(10);
        assert_eq!(idle.game, Some(Io::default()));
        assert!(idle.other.is_none());
    }

    #[test]
    fn skip_ambiguous_clocks_or_partial_capture() {
        assert_eq!(alignment(30, 30.5, 0.1, 29.9), Some(0.5));
        assert_eq!(alignment(30, 32., 0., 30.), None);
        assert_eq!(alignment(30, 30.2, 0., 20.), None);
        assert_eq!(alignment(30, 30.2, 500., 530.), None);
    }
    #[test]
    fn includes_neighbor_at_uncertain_boundary_but_skips_stale_samples() {
        let window = |from, to| Load {
            io: IoWindow::default(),
            from,
            to,
            peak_core: 0.,
            available: 100,
            background: None,
        };
        let load = [window(0., 1.), window(1., 2.), window(2., 6.)];
        assert_eq!(nearby(&load, 0.9, 0.2).len(), 2);
        assert_eq!(nearby(&load, 1., 0.2).len(), 1);
        assert!(nearby(&load, 3., 0.1).is_empty());
    }
}
