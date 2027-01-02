//! One exploratory pair of 30-second captures. Score only after verified restoration.
use crate::{cancelled, target::GameProcess};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{fs::File, path::Path};
use winopt_benchmark::{CaptureCoverage, FpsRecord, PresentMonCapture, TimingReport, TrialSeries};
use winopt_optimizer::RepetitionResult;

const SECONDS: u32 = 30;

pub(super) fn preflight(exe: &Path) -> Result<()> {
    ensure!(exe.is_file(), "PresentMon executable not found");
    if let Some(reason) = winopt_benchmark::diagnose_presentmon_elevation(exe).exact_blocker {
        bail!("{reason}");
    }
    winopt_benchmark::probe_presentmon(exe)?.check_timed_pid()?;
    Ok(())
}

pub(super) fn record(
    exe: &Path,
    path: &Path,
    game: &GameProcess,
    mut ended: impl FnMut() -> bool,
) -> Result<()> {
    ensure!(!cancelled() && !ended(), "trial stopped before recording");
    game.verify()?;
    let mut capture = PresentMonCapture::timed_pid(exe, path, game.pid, SECONDS)?;
    crate::focus::watch(&mut capture, game.pid, || cancelled() || ended())?;
    ensure!(!cancelled(), "recording stopped");
    game.verify()?;
    Ok(())
}

pub(super) struct Sample {
    summary: FpsRecord,
    timings: TimingReport,
    coverage: CaptureCoverage,
}

impl Sample {
    pub(super) fn repetition(&self) -> Result<RepetitionResult> {
        repetition(&self.summary, &self.timings)
    }
}

pub(super) fn repetition(summary: &FpsRecord, timings: &TimingReport) -> Result<RepetitionResult> {
    ensure!(
        timings.present_to_display.is_none() || timings.cpu_to_display.is_none(),
        "ambiguous display timing origin"
    );
    let display = timings
        .present_to_display
        .as_ref()
        .or(timings.cpu_to_display.as_ref());
    ensure!(
        display.is_none_or(|d| d.count * 10 >= timings.frames * 9),
        "insufficient display timing coverage"
    );
    Ok(RepetitionResult {
        input_timing: timings.input_to_photon.as_ref().map(Into::into),
        click_timing: timings.click_to_photon.as_ref().map(Into::into),
        display_p95_ms: display.map(|d| d.p95_ms),
        display_from_cpu: timings.cpu_to_display.is_some(),
        average_fps: summary.average_fps,
        one_percent_low_fps: summary.one_percent_low_fps,
        point_one_percent_low_fps: summary.point_one_percent_low_fps,
        p95_frametime_ms: summary.p95_frametime_ms,
        p99_frametime_ms: summary.p99_frametime_ms,
        frametime_variance_ms2: summary.frametime_variance_ms2,
    })
}

pub(super) fn read(path: &Path, pid: u32, series: &TrialSeries) -> Result<Sample> {
    let metrics = series.parse(File::open(path)?, pid)?;
    ensure!(metrics.len() >= 1000, "need 1000 frames per capture");
    let frames: Vec<_> = metrics.iter().map(|m| m.frame.clone()).collect();
    let coverage = CaptureCoverage::assess(&frames, SECONDS)?;
    ensure!(
        coverage.usable(),
        "unreliable frame clock or incomplete capture"
    );
    let timings = TimingReport::from_metrics(&metrics);
    Ok(Sample {
        summary: FpsRecord::from_timed_frames(&frames, &timings)?,
        timings,
        coverage,
    })
}

pub(super) fn comparison(before: &Path, a: Sample, during: &Path, b: Sample) -> Value {
    json!({
        "before":{"path":before,"summary":a.summary,"timings":a.timings,"coverage":a.coverage},
        "during":{"path":during,"summary":b.summary,"timings":b.timings,"coverage":b.coverage},
        "latency":winopt_benchmark::LatencyComparison::between(&a.timings,&b.timings),
        "delta_during_minus_before":{
            "average_fps":b.summary.average_fps-a.summary.average_fps,
            "one_percent_low_fps":b.summary.one_percent_low_fps-a.summary.one_percent_low_fps,
            "p99_frametime_ms":b.summary.p99_frametime_ms-a.summary.p99_frametime_ms,
            "frames_at_least_50_ms":b.timings.pacing.over_50_ms as i64-a.timings.pacing.over_50_ms as i64
        },
        "note":"One sequential pair. Scene and background workload may differ. No setting retained."
    })
}
