use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
};

#[derive(Debug)]
pub struct PresentMonCapture {
    executable: PathBuf,
    output: PathBuf,
    child: Option<Child>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevationDiagnostic {
    pub present_elevated: bool,
    pub presentmon_path: String,
    pub exit_code: Option<i32>,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub exact_blocker: Option<String>,
}

pub fn diagnose_presentmon_elevation(presentmon: impl AsRef<Path>) -> ElevationDiagnostic {
    let presentmon_path = presentmon.as_ref().display().to_string();
    let elevated = is_elevated();
    ElevationDiagnostic {
        present_elevated: elevated,
        presentmon_path,
        exit_code: None,
        stdout: None,
        stderr: None,
        exact_blocker: if elevated {
            None
        } else {
            Some(
                "PresentMon ETW capture requires an administrator/elevated process. \
                 Launch PowerShell as Administrator and run WinOpt or PresentMon there."
                    .to_owned(),
            )
        },
    }
}

fn is_elevated() -> bool {
    static ELEVATION: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ELEVATION.get_or_init(query_elevation)
}
fn query_elevation() -> bool {
    let mut command = Command::new("powershell.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)",
        ])
        .output();
    match output {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .trim()
            .eq_ignore_ascii_case("True"),
        _ => false,
    }
}

fn session_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "WinOpt-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

impl PresentMonCapture {
    pub fn start(
        executable: impl Into<PathBuf>,
        output: impl Into<PathBuf>,
        arguments: &[String],
    ) -> Result<Self, BenchmarkError> {
        let executable = executable.into();
        let output = output.into();
        if !executable.is_file() {
            return Err(BenchmarkError::CaptureUnavailable(format!(
                "PresentMon executable was not found: {}",
                executable.display()
            )));
        }
        if !is_elevated() {
            let diagnostic = diagnose_presentmon_elevation(&executable);
            return Err(BenchmarkError::CaptureUnavailable(
                diagnostic.exact_blocker.unwrap_or_else(|| {
                    "PresentMon requires elevated ETW capture permissions".to_owned()
                }),
            ));
        }
        if output.as_os_str().is_empty() {
            return Err(BenchmarkError::CaptureUnavailable(
                "capture output path is empty".to_owned(),
            ));
        }
        let mut command = Command::new(&executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        command
            .args(arguments)
            .arg("--session_name")
            .arg(session_name())
            .arg("--no_console_stats")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        let child = command
            .spawn()
            .map_err(|error| BenchmarkError::CaptureUnavailable(error.to_string()))?;
        Ok(Self {
            executable,
            output,
            child: Some(child),
        })
    }

    pub fn recorder_pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn output(&self) -> &Path {
        &self.output
    }

    pub fn wait_timed(&mut self, seconds: u32) -> Result<ExitStatus, BenchmarkError> {
        self.wait_cancellable(seconds, || false)
    }
    pub fn wait_cancellable(
        &mut self,
        seconds: u32,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<ExitStatus, BenchmarkError> {
        let started = std::time::Instant::now();
        loop {
            if cancel() {
                self.stop()?;
                return Err(BenchmarkError::CaptureUnavailable(
                    "capture cancelled".into(),
                ));
            }
            let child = self
                .child
                .as_mut()
                .ok_or(BenchmarkError::CaptureNotRunning)?;
            if let Some(status) = child.try_wait()? {
                self.child = None;
                return Ok(status);
            }
            if started.elapsed().as_secs() >= u64::from(seconds) + 15 {
                self.stop()?;
                return Err(BenchmarkError::CaptureUnavailable(
                    "PresentMon timed out".into(),
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    pub fn wait(&mut self) -> Result<ExitStatus, BenchmarkError> {
        let child = self
            .child
            .as_mut()
            .ok_or(BenchmarkError::CaptureNotRunning)?;
        child
            .wait()
            .map_err(|error| BenchmarkError::CaptureUnavailable(error.to_string()))
    }

    pub fn stop(&mut self) -> Result<(), BenchmarkError> {
        let child = self
            .child
            .as_mut()
            .ok_or(BenchmarkError::CaptureNotRunning)?;
        child
            .kill()
            .map_err(|error| BenchmarkError::CaptureUnavailable(error.to_string()))?;
        let _ = child.wait();
        self.child = None;
        Ok(())
    }

    pub fn is_running(&mut self) -> bool {
        match &mut self.child {
            Some(child) => match child.try_wait() {
                Ok(Some(_)) => {
                    self.child = None;
                    false
                }
                Ok(None) => true,
                Err(_) => false,
            },
            None => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameRecord {
    pub timestamp_seconds: f64,
    pub frame_time_ms: f64,
    pub dropped: bool,
}

impl FrameRecord {
    pub fn validate(&self) -> Result<(), BenchmarkError> {
        if !self.timestamp_seconds.is_finite() || self.timestamp_seconds < 0.0 {
            return Err(BenchmarkError::InvalidFrame(
                "timestamp must be finite and non-negative".to_owned(),
            ));
        }
        if !self.frame_time_ms.is_finite() || self.frame_time_ms <= 0.0 {
            return Err(BenchmarkError::InvalidFrame(
                "frame time must be finite and greater than zero".to_owned(),
            ));
        }
        Ok(())
    }
}

mod coverage;
mod latency;
pub use coverage::CaptureCoverage;
pub use latency::{LatencyComparison, MIN_INPUT_OBSERVATIONS};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FpsRecord {
    pub frame_count: usize,
    pub elapsed_seconds: f64,
    pub average_fps: f64,
    pub median_fps: f64,
    pub one_percent_low_fps: f64,
    pub point_one_percent_low_fps: f64,
    pub p95_frametime_ms: f64,
    pub p99_frametime_ms: f64,
    pub frametime_variance_ms2: f64,
    pub cpu_timing_metrics_available: bool,
    pub gpu_timing_metrics_available: bool,
}

impl FpsRecord {
    pub fn from_frames(frames: &[FrameRecord]) -> Result<Self, BenchmarkError> {
        if frames.is_empty() {
            return Err(BenchmarkError::NoFrames);
        }
        for frame in frames {
            frame.validate()?;
        }

        let mut frame_times: Vec<f64> = frames.iter().map(|frame| frame.frame_time_ms).collect();
        frame_times.sort_by(f64::total_cmp);
        let elapsed_ms: f64 = frame_times.iter().sum();
        let median_frame_time = {
            let middle = frame_times.len() / 2;
            if frame_times.len().is_multiple_of(2) {
                frame_times[middle - 1] * 0.5 + frame_times[middle] * 0.5
            } else {
                frame_times[middle]
            }
        };
        let mean_ms = elapsed_ms / frames.len() as f64;
        let variance_ms2 = frame_times
            .iter()
            .map(|value| (value - mean_ms) * (value - mean_ms))
            .sum::<f64>()
            / frames.len() as f64;
        let percentile_frame_time = |percentile: f64| {
            let rank = ((frame_times.len() as f64 * percentile).ceil() as usize)
                .saturating_sub(1)
                .min(frame_times.len() - 1);
            frame_times[rank]
        };
        // A low-percentile FPS metric is the mean FPS of the slowest frames,
        // not the reciprocal of a single percentile frame-time sample.
        let low_fps = |fraction: f64| {
            let tail_count = ((frame_times.len() as f64 * fraction).ceil() as usize)
                .max(1)
                .min(frame_times.len());
            frame_times[frame_times.len() - tail_count..]
                .iter()
                .map(|frame_time| 1000.0 / frame_time)
                .sum::<f64>()
                / tail_count as f64
        };

        Ok(Self {
            frame_count: frames.len(),
            elapsed_seconds: elapsed_ms / 1000.0,
            average_fps: frames.len() as f64 / (elapsed_ms / 1000.0),
            median_fps: 1000.0 / median_frame_time,
            one_percent_low_fps: low_fps(0.01),
            point_one_percent_low_fps: low_fps(0.001),
            p95_frametime_ms: percentile_frame_time(0.95),
            p99_frametime_ms: percentile_frame_time(0.99),
            frametime_variance_ms2: variance_ms2,
            cpu_timing_metrics_available: false,
            gpu_timing_metrics_available: false,
        })
    }
}

/// Optional timing fields exported by PresentMon. Missing fields remain
/// unknown; they are never synthesized from frame time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresentMonFrameMetrics {
    pub frame: FrameRecord,
    /// Time spent inside the application's Present API call.
    pub present_api_ms: Option<f64>,
    #[serde(default)]
    pub gpu_busy_ms: Option<f64>,
    #[serde(default)]
    pub gpu_wait_ms: Option<f64>,
    #[serde(default)]
    pub cpu_busy_ms: Option<f64>,
    #[serde(default)]
    pub cpu_wait_ms: Option<f64>,
    #[serde(default)]
    pub gpu_latency_ms: Option<f64>,
    #[serde(default)]
    pub render_present_ms: Option<f64>,
    #[serde(default)]
    pub display_interval_ms: Option<f64>,
    pub gpu_time_ms: Option<f64>,
    /// Time from present to render completion, when exported by the provider.
    pub until_render_complete_ms: Option<f64>,
    /// Time from present to display, when exported by the provider.
    pub until_displayed_ms: Option<f64>,
    #[serde(default)]
    pub cpu_to_display_ms: Option<f64>,
    #[serde(default)]
    pub click_ms: Option<f64>,
    #[serde(default)]
    pub input_ms: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuBottleneck {
    /// GPU execution time is close to or above the observed frame interval.
    LikelyGpuBound,
    /// GPU execution time is materially below the frame interval.
    LikelyCpuOrSubmissionBound,
    /// The measurements do not support a confident classification.
    MixedOrUnclear,
    /// Too few usable GPU timing samples were available.
    InsufficientData,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GpuBottleneckAssessment {
    pub classification: GpuBottleneck,
    pub usable_samples: usize,
    pub median_gpu_to_frame_ratio: Option<f64>,
}

/// Classify a capture conservatively using paired per-frame GPU and frame time.
/// This is diagnostic evidence, not proof: overlap, queueing and PresentMon
/// provider differences can make CPU/GPU bottlenecks coexist.
pub fn assess_gpu_bottleneck(frames: &[PresentMonFrameMetrics]) -> GpuBottleneckAssessment {
    const MIN_SAMPLES: usize = 120;
    const GPU_BOUND_RATIO: f64 = 0.90;
    const CPU_OR_SUBMISSION_RATIO: f64 = 0.70;

    let busy_available = frames.iter().any(|m| m.gpu_busy_ms.is_some());
    let mut ratios: Vec<f64> = frames
        .iter()
        .filter_map(|sample| {
            let gpu = if busy_available {
                sample.gpu_busy_ms
            } else {
                sample.gpu_time_ms
            }?;
            let frame = sample.frame.frame_time_ms;
            (gpu.is_finite() && gpu >= 0.0 && frame.is_finite() && frame > 0.0)
                .then_some(gpu / frame)
        })
        .filter(|ratio| ratio.is_finite())
        .collect();
    if ratios.len() < MIN_SAMPLES {
        return GpuBottleneckAssessment {
            classification: GpuBottleneck::InsufficientData,
            usable_samples: ratios.len(),
            median_gpu_to_frame_ratio: None,
        };
    }

    ratios.sort_by(f64::total_cmp);
    let middle = ratios.len() / 2;
    let median_ratio = if ratios.len().is_multiple_of(2) {
        ratios[middle - 1] * 0.5 + ratios[middle] * 0.5
    } else {
        ratios[middle]
    };
    let classification = if median_ratio >= GPU_BOUND_RATIO {
        GpuBottleneck::LikelyGpuBound
    } else if median_ratio <= CPU_OR_SUBMISSION_RATIO {
        GpuBottleneck::LikelyCpuOrSubmissionBound
    } else {
        GpuBottleneck::MixedOrUnclear
    };
    GpuBottleneckAssessment {
        classification,
        usable_samples: ratios.len(),
        median_gpu_to_frame_ratio: Some(median_ratio),
    }
}

impl PresentMonFrameMetrics {
    fn validate(&self) -> Result<(), BenchmarkError> {
        self.frame.validate()?;
        for (name, value) in [
            ("MsInPresentAPI", self.present_api_ms),
            ("MsGPUBusy", self.gpu_busy_ms),
            ("MsGPUWait", self.gpu_wait_ms),
            ("MsCPUBusy", self.cpu_busy_ms),
            ("MsCPUWait", self.cpu_wait_ms),
            ("MsGPULatency", self.gpu_latency_ms),
            ("MsRenderPresentLatency", self.render_present_ms),
            ("MsBetweenDisplayChange", self.display_interval_ms),
            ("MsInGPU", self.gpu_time_ms),
            ("MsUntilRenderComplete", self.until_render_complete_ms),
            ("MsUntilDisplayed", self.until_displayed_ms),
            ("DisplayLatency", self.cpu_to_display_ms),
            ("ClickToPhotonLatency", self.click_ms),
            ("AllInputToPhotonLatency", self.input_ms),
        ] {
            if value.is_some_and(|number| !number.is_finite() || number < 0.0) {
                return Err(BenchmarkError::InvalidOptionalMetric(name));
            }
        }
        Ok(())
    }
}

/// Parse frame timing plus optional CPU/GPU timing columns from PresentMon CSV.
pub fn parse_presentmon_metrics_csv(
    reader: impl Read,
) -> Result<Vec<PresentMonFrameMetrics>, BenchmarkError> {
    parse_csv(reader, None, None)
}
/// Experiments require an identifiable single stream over the full capture.
pub fn parse_trial(
    reader: impl Read,
    pid: Option<u32>,
) -> Result<Vec<PresentMonFrameMetrics>, BenchmarkError> {
    parse_csv(reader, Some(pid), None)
}
const SECONDS_FIELDS: &[&str] = &["TimeInSeconds", "timestamp_seconds", "timestamp"];
// With both clocks available, align MsBetweenPresents to the actual presentation time.
const MILLIS_FIELDS: &[&str] = &["TimeInMs", "CPUStartTimeInMs", "CPUStartTime"];
fn unavailable(s: &str) -> bool {
    let s = s.trim();
    s.is_empty() || s.eq_ignore_ascii_case("NA") || s.eq_ignore_ascii_case("N/A")
}
mod series;
pub use series::TrialSeries;
fn parse_csv(
    reader: impl Read,
    trial: Option<Option<u32>>,
    series: Option<&TrialSeries>,
) -> Result<Vec<PresentMonFrameMetrics>, BenchmarkError> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(reader);
    let headers = reader.headers()?.clone();
    let pid_index = find_header(&headers, &["ProcessID", "ProcessId", "PID"]);
    let chain_index = find_header(&headers, &["SwapChainAddress", "SwapChain"]);
    let mut signature = series.map(|_| series::Signature::new(&headers));
    let mut observed_pid = trial.flatten();
    let mut chain: Option<String> = None;
    let mut previous: Option<f64> = None;
    let (timestamp_index, scale) = find_header(&headers, SECONDS_FIELDS)
        .map(|i| (i, 1.0))
        .or_else(|| find_header(&headers, MILLIS_FIELDS).map(|i| (i, 1000.0)))
        .ok_or(BenchmarkError::MissingField("TimeInSeconds"))?;
    let frame_time_index = find_header(
        &headers,
        &[
            "MsBetweenPresents",
            "FrameTime",
            "frame_time_ms",
            "MsBetweenDisplayChange",
        ],
    )
    .ok_or(BenchmarkError::MissingField("MsBetweenPresents"))?;
    let dropped_index = find_header(&headers, &["Dropped", "dropped"]);
    let optional_index = |aliases: &[&str]| find_header(&headers, aliases);
    let present_api_index = optional_index(&["MsInPresentAPI", "present_api_ms"]);
    let gpu_busy_index = optional_index(&["MsGPUBusy"]);
    let gpu_wait_index = optional_index(&["MsGPUWait"]);
    let cpu_busy_index = optional_index(&["MsCPUBusy"]);
    let cpu_wait_index = optional_index(&["MsCPUWait"]);
    let gpu_latency_index = optional_index(&["MsGPULatency"]);
    let render_present_index = optional_index(&["MsRenderPresentLatency"]);
    let display_interval_index = optional_index(&["MsBetweenDisplayChange"]);
    let gpu_time_index = optional_index(&["MsInGPU", "gpu_time_ms", "MsGPUTime", "GPUTime"]);
    let render_complete_index =
        optional_index(&["MsUntilRenderComplete", "until_render_complete_ms"]);
    let latency = optional_index(&["DisplayLatency"]);
    let shown = optional_index(&["DisplayedTime"]);
    let click = optional_index(&["ClickToPhotonLatency", "MsClickToPhotonLatency"]);
    let input = optional_index(&["AllInputToPhotonLatency", "MsAllInputToPhotonLatency"]);
    let displayed_index = optional_index(&["MsUntilDisplayed", "until_displayed_ms"]);

    let metrics = reader
        .records()
        .map(|row| {
            let row = row?;
            let optional_number = |index: Option<usize>, name: &'static str| {
                index
                    .and_then(|column| row.get(column))
                    .filter(|value| !unavailable(value))
                    .map(parse_number_text)
                    .transpose()
                    .map_err(|error| match error {
                        BenchmarkError::InvalidNumber => {
                            BenchmarkError::InvalidOptionalMetric(name)
                        }
                        other => other,
                    })
            };
            let frame = FrameRecord {
                timestamp_seconds: parse_number_text(
                    row.get(timestamp_index)
                        .ok_or(BenchmarkError::InvalidFrameRow)?,
                )? / scale,
                frame_time_ms: parse_number_text(
                    row.get(frame_time_index)
                        .ok_or(BenchmarkError::InvalidFrameRow)?,
                )?,
                dropped: dropped_index
                    .and_then(|index| row.get(index))
                    .map(parse_bool_text)
                    .transpose()?
                    .unwrap_or_else(|| {
                        shown
                            .and_then(|i| row.get(i))
                            .is_some_and(|s| s.trim().eq_ignore_ascii_case("NA"))
                    }),
            };
            let metrics = PresentMonFrameMetrics {
                frame,
                present_api_ms: optional_number(present_api_index, "MsInPresentAPI")?,
                gpu_busy_ms: optional_number(gpu_busy_index, "MsGPUBusy")?,
                gpu_wait_ms: optional_number(gpu_wait_index, "MsGPUWait")?,
                cpu_busy_ms: optional_number(cpu_busy_index, "MsCPUBusy")?,
                cpu_wait_ms: optional_number(cpu_wait_index, "MsCPUWait")?,
                gpu_latency_ms: optional_number(gpu_latency_index, "MsGPULatency")?,
                render_present_ms: optional_number(render_present_index, "MsRenderPresentLatency")?,
                display_interval_ms: optional_number(
                    display_interval_index,
                    "MsBetweenDisplayChange",
                )?,
                gpu_time_ms: optional_number(gpu_time_index, "MsInGPU")?,
                until_render_complete_ms: optional_number(
                    render_complete_index,
                    "MsUntilRenderComplete",
                )?,
                cpu_to_display_ms: optional_number(latency, "DisplayLatency")?,
                click_ms: optional_number(click, "ClickToPhotonLatency")?,
                input_ms: optional_number(input, "AllInputToPhotonLatency")?,
                until_displayed_ms: optional_number(displayed_index, "MsUntilDisplayed")?,
            };
            metrics.validate()?;
            if trial.is_some() {
                let pid = pid_index
                    .and_then(|i| row.get(i))
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .filter(|p| *p > 0)
                    .ok_or(BenchmarkError::MissingField("ProcessID"))?;
                if *observed_pid.get_or_insert(pid) != pid {
                    return Err(BenchmarkError::InvalidFrame(
                        "process changed within capture".into(),
                    ));
                }
                if let Some(i) = chain_index {
                    let address = row.get(i).unwrap_or_default().trim();
                    if address.is_empty()
                        || chain.get_or_insert_with(|| address.to_owned()) != address
                    {
                        return Err(BenchmarkError::InvalidFrame("ambiguous swap chain".into()));
                    }
                }
                if let Some(signature) = &mut signature {
                    signature.observe(&row)?;
                }
                let ts = metrics.frame.timestamp_seconds;
                if previous.is_some_and(|t| t >= ts) {
                    return Err(BenchmarkError::InvalidFrame(
                        "timestamps must increase".into(),
                    ));
                }
                previous = Some(ts);
            }
            Ok(metrics)
        })
        .collect::<Result<Vec<_>, BenchmarkError>>()?;
    if let (Some(series), Some(signature)) = (series, signature) {
        series.bind(
            &headers,
            timestamp_index,
            frame_time_index,
            signature,
            chain,
            observed_pid,
        )?;
    }
    Ok(metrics)
}

/// Parse JSON PresentMon events while retaining optional CPU/GPU timing fields.
pub fn parse_presentmon_metrics_json(
    reader: impl Read,
) -> Result<Vec<PresentMonFrameMetrics>, BenchmarkError> {
    let value: serde_json::Value = serde_json::from_reader(reader)?;
    let rows = match &value {
        serde_json::Value::Array(rows) => rows,
        serde_json::Value::Object(object) => object
            .iter()
            .find(|(key, value)| {
                ["presentevents", "events", "frames"].contains(&key.to_ascii_lowercase().as_str())
                    && value.is_array()
            })
            .and_then(|(_, value)| value.as_array())
            .ok_or(BenchmarkError::MissingFrameRows)?,
        _ => return Err(BenchmarkError::MissingFrameRows),
    };

    rows.iter()
        .map(|row| {
            let object = row.as_object().ok_or(BenchmarkError::InvalidFrameRow)?;
            let required = |aliases: &[&str], field| {
                find_json_value(object, aliases).ok_or(BenchmarkError::MissingField(field))
            };
            let optional = |aliases: &[&str], name: &'static str| {
                find_json_value(object, aliases)
                    .filter(|value| !value.is_null() && !value.as_str().is_some_and(unavailable))
                    .map(parse_number_value)
                    .transpose()
                    .map_err(|error| match error {
                        BenchmarkError::InvalidNumber => {
                            BenchmarkError::InvalidOptionalMetric(name)
                        }
                        other => other,
                    })
            };
            let timestamp_seconds = match find_json_value(object, SECONDS_FIELDS) {
                Some(value) => parse_number_value(value)?,
                None => parse_number_value(required(MILLIS_FIELDS, "TimeInSeconds")?)? / 1000.,
            };
            let dropped = find_json_value(object, &["Dropped", "dropped"])
                .map(parse_bool_value)
                .transpose()?
                .unwrap_or_else(|| {
                    find_json_value(object, &["DisplayedTime"])
                        .and_then(|v| v.as_str())
                        .is_some_and(|v| v.eq_ignore_ascii_case("NA"))
                });
            let metrics = PresentMonFrameMetrics {
                frame: FrameRecord {
                    timestamp_seconds,
                    frame_time_ms: parse_number_value(required(
                        &[
                            "MsBetweenPresents",
                            "FrameTime",
                            "frame_time_ms",
                            "MsBetweenDisplayChange",
                        ],
                        "MsBetweenPresents",
                    )?)?,
                    dropped,
                },
                present_api_ms: optional(&["MsInPresentAPI", "present_api_ms"], "MsInPresentAPI")?,
                gpu_busy_ms: optional(&["MsGPUBusy"], "MsGPUBusy")?,
                gpu_wait_ms: optional(&["MsGPUWait"], "MsGPUWait")?,
                cpu_busy_ms: optional(&["MsCPUBusy"], "MsCPUBusy")?,
                cpu_wait_ms: optional(&["MsCPUWait"], "MsCPUWait")?,
                gpu_latency_ms: optional(&["MsGPULatency"], "MsGPULatency")?,
                render_present_ms: optional(&["MsRenderPresentLatency"], "MsRenderPresentLatency")?,
                display_interval_ms: optional(
                    &["MsBetweenDisplayChange"],
                    "MsBetweenDisplayChange",
                )?,
                gpu_time_ms: optional(
                    &["MsInGPU", "gpu_time_ms", "MsGPUTime", "GPUTime"],
                    "MsInGPU",
                )?,
                until_render_complete_ms: optional(
                    &["MsUntilRenderComplete", "until_render_complete_ms"],
                    "MsUntilRenderComplete",
                )?,
                cpu_to_display_ms: optional(&["DisplayLatency"], "DisplayLatency")?,
                click_ms: optional(
                    &["ClickToPhotonLatency", "MsClickToPhotonLatency"],
                    "ClickToPhotonLatency",
                )?,
                input_ms: optional(
                    &["AllInputToPhotonLatency", "MsAllInputToPhotonLatency"],
                    "AllInputToPhotonLatency",
                )?,
                until_displayed_ms: optional(
                    &["MsUntilDisplayed", "until_displayed_ms"],
                    "MsUntilDisplayed",
                )?,
            };
            metrics.validate()?;
            Ok(metrics)
        })
        .collect()
}

fn find_header(headers: &csv::StringRecord, aliases: &[&str]) -> Option<usize> {
    aliases.iter().find_map(|alias| {
        headers
            .iter()
            .position(|header| header.eq_ignore_ascii_case(alias))
    })
}

fn find_json_value<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    aliases: &[&str],
) -> Option<&'a serde_json::Value> {
    aliases.iter().find_map(|alias| {
        object
            .iter()
            .find_map(|(key, value)| key.eq_ignore_ascii_case(alias).then_some(value))
    })
}

fn parse_number_value(value: &serde_json::Value) -> Result<f64, BenchmarkError> {
    match value {
        serde_json::Value::Number(number) => number.as_f64().ok_or(BenchmarkError::InvalidNumber),
        serde_json::Value::String(text) => parse_number_text(text),
        _ => Err(BenchmarkError::InvalidNumber),
    }
}

fn parse_number_text(text: &str) -> Result<f64, BenchmarkError> {
    text.trim()
        .parse()
        .map_err(|_| BenchmarkError::InvalidNumber)
}

fn parse_bool_value(value: &serde_json::Value) -> Result<bool, BenchmarkError> {
    match value {
        serde_json::Value::Bool(value) => Ok(*value),
        serde_json::Value::String(value) => parse_bool_text(value),
        serde_json::Value::Number(value) if value.as_u64() == Some(0) => Ok(false),
        serde_json::Value::Number(value) if value.as_u64() == Some(1) => Ok(true),
        _ => Err(BenchmarkError::InvalidBoolean),
    }
}

fn parse_bool_text(text: &str) -> Result<bool, BenchmarkError> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" | "" => Ok(false),
        _ => Err(BenchmarkError::InvalidBoolean),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComparisonDesign {
    Aa,
    Ab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Condition {
    A,
    B,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SamplePeriod {
    First,
    Second,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawSample {
    pub period: SamplePeriod,
    pub condition: Condition,
    pub frame: FrameRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkBlock {
    pub index: u32,
    pub first_condition: Condition,
    pub second_condition: Condition,
    pub raw_samples: Vec<RawSample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockComparison {
    pub design: ComparisonDesign,
    pub blocks: Vec<BenchmarkBlock>,
}

impl BlockComparison {
    pub fn validate(&self) -> Result<(), BenchmarkError> {
        if self.blocks.is_empty() {
            return Err(BenchmarkError::NoBlocks);
        }
        for block in &self.blocks {
            if block.raw_samples.is_empty() {
                return Err(BenchmarkError::EmptyBlock(block.index));
            }
            match self.design {
                ComparisonDesign::Aa if block.first_condition != block.second_condition => {
                    return Err(BenchmarkError::InvalidBlock(block.index));
                }
                ComparisonDesign::Ab if block.first_condition == block.second_condition => {
                    return Err(BenchmarkError::InvalidBlock(block.index));
                }
                _ => {}
            }
            let mut first_period_has_samples = false;
            let mut second_period_has_samples = false;
            for sample in &block.raw_samples {
                let expected_condition = match sample.period {
                    SamplePeriod::First => {
                        first_period_has_samples = true;
                        block.first_condition
                    }
                    SamplePeriod::Second => {
                        second_period_has_samples = true;
                        block.second_condition
                    }
                };
                if sample.condition != expected_condition {
                    return Err(BenchmarkError::InvalidBlock(block.index));
                }
                sample.frame.validate()?;
            }
            if !first_period_has_samples || !second_period_has_samples {
                return Err(BenchmarkError::InvalidBlock(block.index));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresentMonFormat {
    Csv,
    Json,
}
pub fn parse_presentmon_csv(reader: impl Read) -> Result<Vec<FrameRecord>, BenchmarkError> {
    Ok(parse_presentmon_metrics_csv(reader)?
        .into_iter()
        .map(|m| m.frame)
        .collect())
}
pub fn parse_presentmon_json(reader: impl Read) -> Result<Vec<FrameRecord>, BenchmarkError> {
    Ok(parse_presentmon_metrics_json(reader)?
        .into_iter()
        .map(|m| m.frame)
        .collect())
}
#[derive(Debug, Clone, Serialize)]
pub struct TimingDistribution {
    pub count: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
}
#[derive(Debug, Clone, Serialize)]
pub struct TimingReport {
    pub pacing: pacing::Pacing,
    pub gpu_assessment: GpuBottleneckAssessment,
    pub frames: usize,
    pub dropped: usize,
    pub present_to_display: Option<TimingDistribution>,
    pub cpu_to_display: Option<TimingDistribution>,
    pub click_to_photon: Option<TimingDistribution>,
    pub input_to_photon: Option<TimingDistribution>,
    pub present_to_render_complete: Option<TimingDistribution>,
    pub gpu_busy: Option<TimingDistribution>,
    pub gpu_wait: Option<TimingDistribution>,
    pub cpu_busy: Option<TimingDistribution>,
    pub cpu_wait: Option<TimingDistribution>,
    pub gpu_latency: Option<TimingDistribution>,
    pub render_present: Option<TimingDistribution>,
    pub display_interval: Option<TimingDistribution>,
    pub gpu: Option<TimingDistribution>,
    pub present_api: Option<TimingDistribution>,
}
impl TimingReport {
    pub fn from_metrics(metrics: &[PresentMonFrameMetrics]) -> Self {
        let distribution = |get: fn(&PresentMonFrameMetrics) -> Option<f64>| {
            let mut values: Vec<_> = metrics
                .iter()
                .filter_map(get)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .collect();
            if values.is_empty() {
                return None;
            }
            values.sort_by(f64::total_cmp);
            let count = values.len();
            let at = |q: usize| values[(count * q).div_ceil(100) - 1];
            Some(TimingDistribution {
                count,
                p50_ms: at(50),
                p95_ms: at(95),
                p99_ms: at(99),
            })
        };
        Self {
            pacing: pacing::Pacing::analyze(metrics),
            gpu_assessment: assess_gpu_bottleneck(metrics),
            frames: metrics.len(),
            dropped: metrics.iter().filter(|m| m.frame.dropped).count(),
            cpu_to_display: distribution(|m| {
                m.cpu_to_display_ms.filter(|x| !m.frame.dropped && *x > 0.)
            }),
            click_to_photon: distribution(|m| m.click_ms.filter(|x| !m.frame.dropped && *x > 0.)),
            input_to_photon: distribution(|m| m.input_ms.filter(|x| !m.frame.dropped && *x > 0.)),
            present_to_display: distribution(|m| {
                m.until_displayed_ms
                    .filter(|x| !m.frame.dropped && *x > 0.0)
            }),
            present_to_render_complete: distribution(|m| m.until_render_complete_ms),
            gpu_busy: distribution(|m| m.gpu_busy_ms),
            gpu_wait: distribution(|m| m.gpu_wait_ms),
            cpu_busy: distribution(|m| m.cpu_busy_ms),
            cpu_wait: distribution(|m| m.cpu_wait_ms),
            gpu_latency: distribution(|m| m.gpu_latency_ms),
            render_present: distribution(|m| m.render_present_ms),
            display_interval: distribution(|m| m.display_interval_ms),
            gpu: distribution(|m| m.gpu_time_ms),
            present_api: distribution(|m| m.present_api_ms),
        }
    }
}
pub fn read_timings(
    path: impl AsRef<Path>,
    format: PresentMonFormat,
) -> Result<(Vec<FrameRecord>, TimingReport), BenchmarkError> {
    let reader = BufReader::new(File::open(path)?);
    let metrics = match format {
        PresentMonFormat::Csv => parse_presentmon_metrics_csv(reader)?,
        PresentMonFormat::Json => parse_presentmon_metrics_json(reader)?,
    };
    let report = TimingReport::from_metrics(&metrics);
    Ok((metrics.into_iter().map(|m| m.frame).collect(), report))
}
#[test]
fn display_percentiles_exclude_missing_and_dropped() {
    let metrics=parse_presentmon_metrics_csv(&b"TimeInSeconds,MsBetweenPresents,Dropped,MsUntilDisplayed\n1,10,0,9\n2,10,1,80\n3,10,0,NA\n4,10,0,12\n"[..]).unwrap();
    let t = TimingReport::from_metrics(&metrics);
    assert_eq!(t.dropped, 1);
    let d = t.present_to_display.unwrap();
    assert_eq!((d.count, d.p50_ms, d.p95_ms, d.p99_ms), (2, 9., 12., 12.));
    assert!(t.gpu.is_none());
}
pub fn parse_presentmon_file(
    path: impl AsRef<Path>,
    format: PresentMonFormat,
) -> Result<Vec<FrameRecord>, BenchmarkError> {
    let file = File::open(path)?;
    match format {
        PresentMonFormat::Json => parse_presentmon_json(BufReader::new(file)),
        PresentMonFormat::Csv => parse_presentmon_csv(BufReader::new(file)),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BenchmarkError {
    #[error("I/O error while reading PresentMon data: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid PresentMon CSV: {0}")]
    Csv(#[from] csv::Error),
    #[error("invalid PresentMon JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("PresentMon input does not contain a frame array")]
    MissingFrameRows,
    #[error("PresentMon row is not an object or CSV record")]
    InvalidFrameRow,
    #[error("PresentMon data is missing required field {0}")]
    MissingField(&'static str),
    #[error("PresentMon data contains an invalid numeric value")]
    InvalidNumber,
    #[error("PresentMon data contains an invalid dropped-frame flag")]
    InvalidBoolean,
    #[error("PresentMon optional timing field {0} is invalid")]
    InvalidOptionalMetric(&'static str),
    #[error("invalid frame: {0}")]
    InvalidFrame(String),
    #[error("no frame records were provided")]
    NoFrames,
    #[error("no benchmark blocks were provided")]
    NoBlocks,
    #[error("benchmark block {0} has no raw samples")]
    EmptyBlock(u32),
    #[error("benchmark block {0} does not match its A/A or A/B design")]
    InvalidBlock(u32),
    #[error("PresentMon capture is unavailable: {0}")]
    CaptureUnavailable(String),
    #[error("PresentMon capture is not running")]
    CaptureNotRunning,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn gpu_bottleneck_assessment_requires_sufficient_paired_samples() {
        let samples = vec![PresentMonFrameMetrics {
            frame: FrameRecord {
                timestamp_seconds: 1.0,
                frame_time_ms: 10.0,
                dropped: false,
            },
            present_api_ms: Some(0.1),
            gpu_busy_ms: None,
            gpu_wait_ms: None,
            cpu_busy_ms: None,
            cpu_wait_ms: None,
            gpu_latency_ms: None,
            render_present_ms: None,
            display_interval_ms: None,
            gpu_time_ms: Some(9.5),
            until_render_complete_ms: None,
            until_displayed_ms: None,
            cpu_to_display_ms: None,
            click_ms: None,
            input_ms: None,
        }];
        let assessment = assess_gpu_bottleneck(&samples);
        assert_eq!(assessment.classification, GpuBottleneck::InsufficientData);
        assert_eq!(assessment.usable_samples, 1);
        assert_eq!(assessment.median_gpu_to_frame_ratio, None);
    }

    #[test]
    fn gpu_bottleneck_assessment_distinguishes_gpu_and_submission_pressure() {
        let make_samples = |gpu_time_ms| {
            (0..120)
                .map(|index| PresentMonFrameMetrics {
                    frame: FrameRecord {
                        timestamp_seconds: index as f64 / 100.0,
                        frame_time_ms: 10.0,
                        dropped: false,
                    },
                    present_api_ms: None,
                    gpu_busy_ms: None,
                    gpu_wait_ms: None,
                    cpu_busy_ms: None,
                    cpu_wait_ms: None,
                    gpu_latency_ms: None,
                    render_present_ms: None,
                    display_interval_ms: None,
                    gpu_time_ms: Some(gpu_time_ms),
                    until_render_complete_ms: None,
                    until_displayed_ms: None,
                    cpu_to_display_ms: None,
                    click_ms: None,
                    input_ms: None,
                })
                .collect::<Vec<_>>()
        };

        let gpu_bound = assess_gpu_bottleneck(&make_samples(9.5));
        assert_eq!(gpu_bound.classification, GpuBottleneck::LikelyGpuBound);
        assert_eq!(gpu_bound.median_gpu_to_frame_ratio, Some(0.95));

        let submission_bound = assess_gpu_bottleneck(&make_samples(5.0));
        assert_eq!(
            submission_bound.classification,
            GpuBottleneck::LikelyCpuOrSubmissionBound
        );
    }

    #[test]
    fn elevation_diagnostic_never_suggests_silent_elevation() {
        let diagnostic =
            diagnose_presentmon_elevation(r"C:\Program Files\PresentMon\PresentMon.exe");
        if !diagnostic.present_elevated {
            assert!(
                diagnostic
                    .exact_blocker
                    .as_deref()
                    .unwrap_or_default()
                    .contains("administrator")
            );
        }
    }

    #[test]
    fn capture_rejects_missing_presentmon_executable() {
        let result =
            PresentMonCapture::start(r"C:\missing\PresentMon.exe", r"C:\missing\capture.csv", &[]);
        assert!(matches!(result, Err(BenchmarkError::CaptureUnavailable(_))));
    }

    #[test]
    fn parses_presentmon_csv_rows_without_generating_samples() {
        let data = "TimeInSeconds,MsBetweenPresents,Dropped\n1.0,16.7,0\n1.0167,20.0,1\n";
        let frames = parse_presentmon_csv(Cursor::new(data)).expect("CSV should parse");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].timestamp_seconds, 1.0);
        assert_eq!(frames[0].frame_time_ms, 16.7);
        assert!(frames[1].dropped);
    }

    #[test]
    fn parses_presentmon_json_event_arrays() {
        let data = r#"{"PresentEvents":[{"TimeInSeconds":2.0,"MsBetweenPresents":10.0}]}"#;
        let frames = parse_presentmon_json(Cursor::new(data)).expect("JSON should parse");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].frame_time_ms, 10.0);
    }

    #[test]
    fn parses_optional_gpu_and_cpu_timing_from_presentmon_csv() {
        let data = "TimeInSeconds,MsBetweenPresents,MsInPresentAPI,MsInGPU,MsUntilRenderComplete,MsUntilDisplayed\n1.0,16.0,0.4,8.5,9.0,12.0\n1.016,17.0,0.5,9.5,,13.0\n";
        let frames = parse_presentmon_metrics_csv(Cursor::new(data))
            .expect("optional timing columns should parse");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].present_api_ms, Some(0.4));
        assert_eq!(frames[0].gpu_time_ms, Some(8.5));
        assert_eq!(frames[0].until_render_complete_ms, Some(9.0));
        assert_eq!(frames[1].until_render_complete_ms, None);
        assert_eq!(frames[1].until_displayed_ms, Some(13.0));
    }

    #[test]
    fn parses_optional_gpu_timing_from_presentmon_json() {
        let data = r#"[{"TimeInSeconds":1.0,"MsBetweenPresents":16.0,"MsInGPU":8.5,"MsInPresentAPI":0.4,"MsUntilDisplayed":null}]"#;
        let frames = parse_presentmon_metrics_json(Cursor::new(data))
            .expect("optional JSON timing should parse");
        assert_eq!(frames[0].gpu_time_ms, Some(8.5));
        assert_eq!(frames[0].present_api_ms, Some(0.4));
        assert_eq!(frames[0].until_displayed_ms, None);
    }

    #[test]
    fn rejects_negative_optional_presentmon_timings() {
        let data = "TimeInSeconds,MsBetweenPresents,MsInGPU\n1.0,16.0,-0.5\n";
        assert!(matches!(
            parse_presentmon_metrics_csv(Cursor::new(data)),
            Err(BenchmarkError::InvalidOptionalMetric("MsInGPU"))
        ));
    }

    #[test]
    fn rejects_missing_or_invalid_measurements() {
        assert!(matches!(
            parse_presentmon_csv(Cursor::new("TimeInSeconds\n1\n")),
            Err(BenchmarkError::MissingField("MsBetweenPresents"))
        ));
        let invalid = r#"[{"TimeInSeconds":1,"MsBetweenPresents":0}]"#;
        assert!(matches!(
            parse_presentmon_json(Cursor::new(invalid)),
            Err(BenchmarkError::InvalidFrame(_))
        ));
    }

    #[test]
    fn summarizes_only_measured_frame_records() {
        let frames = [
            FrameRecord {
                timestamp_seconds: 0.0,
                frame_time_ms: 10.0,
                dropped: false,
            },
            FrameRecord {
                timestamp_seconds: 0.01,
                frame_time_ms: 20.0,
                dropped: false,
            },
        ];
        let fps = FpsRecord::from_frames(&frames).expect("measurements should summarize");
        assert_eq!(fps.frame_count, 2);
        assert!((fps.average_fps - (2000.0 / 30.0)).abs() < f64::EPSILON);
        assert_eq!(fps.one_percent_low_fps, 50.0);
    }

    #[test]
    fn low_percentile_fps_averages_the_slowest_frame_tail() {
        let mut frames = Vec::with_capacity(1_000);
        for index in 0..990 {
            frames.push(FrameRecord {
                timestamp_seconds: index as f64 / 100.0,
                frame_time_ms: 10.0,
                dropped: false,
            });
        }
        for index in 0..10 {
            frames.push(FrameRecord {
                timestamp_seconds: (990 + index) as f64 / 100.0,
                frame_time_ms: 11.0 + index as f64,
                dropped: false,
            });
        }

        let fps = FpsRecord::from_frames(&frames).expect("measurements should summarize");
        let expected_one_percent = (11..=20)
            .map(|frame_time| 1000.0 / frame_time as f64)
            .sum::<f64>()
            / 10.0;
        assert!((fps.one_percent_low_fps - expected_one_percent).abs() < 1e-10);
        assert_eq!(fps.point_one_percent_low_fps, 50.0);
        assert!(fps.one_percent_low_fps < 100.0);
    }

    #[test]
    fn validates_aa_and_ab_blocks_with_raw_samples() {
        let frame = FrameRecord {
            timestamp_seconds: 1.0,
            frame_time_ms: 16.0,
            dropped: false,
        };
        let block = |first_condition, second_condition| BenchmarkBlock {
            index: 0,
            first_condition,
            second_condition,
            raw_samples: vec![
                RawSample {
                    period: SamplePeriod::First,
                    condition: first_condition,
                    frame: frame.clone(),
                },
                RawSample {
                    period: SamplePeriod::Second,
                    condition: second_condition,
                    frame: frame.clone(),
                },
            ],
        };
        assert!(
            BlockComparison {
                design: ComparisonDesign::Aa,
                blocks: vec![block(Condition::A, Condition::A)],
            }
            .validate()
            .is_ok()
        );
        assert!(
            BlockComparison {
                design: ComparisonDesign::Ab,
                blocks: vec![block(Condition::A, Condition::B)],
            }
            .validate()
            .is_ok()
        );
        assert!(
            BlockComparison {
                design: ComparisonDesign::Ab,
                blocks: vec![block(Condition::A, Condition::A)],
            }
            .validate()
            .is_err()
        );
    }
}

pub mod pacing;

#[test]
fn rejects_mixed_trial_streams() {
    for (last, valid) in [
        ("7,x,2,10", true),
        ("7,y,2,10", false),
        ("8,x,2,10", false),
        ("7,x,0,10", false),
    ] {
        let csv = format!(
            "ProcessID,SwapChainAddress,TimeInSeconds,MsBetweenPresents\n7,x,1,10\n{last}\n"
        );
        assert_eq!(parse_trial(csv.as_bytes(), Some(7)).is_ok(), valid);
        assert!(parse_trial(csv.as_bytes(), Some(8)).is_err());
    }
}

#[test]
fn modern_times_use_ms_and_skip_missing_clicks() {
    let csv=b"ProcessID,CPUStartTime,FrameTime,DisplayLatency,GPUTime,DisplayedTime,ClickToPhotonLatency,AllInputToPhotonLatency\n7,1500,10,16,6,10,22,25\n7,1510,10,NA,5,NA,NA,NA\n";
    let metrics = parse_trial(&csv[..], Some(7)).unwrap();
    assert_eq!(metrics[0].frame.timestamp_seconds, 1.5);
    let r = TimingReport::from_metrics(&metrics);
    assert_eq!(r.dropped, 1);
    assert!(r.present_to_display.is_none());
    assert_eq!(r.cpu_to_display.unwrap().p95_ms, 16.);
    assert_eq!(r.click_to_photon.unwrap().count, 1);
    assert_eq!(r.input_to_photon.unwrap().p95_ms, 25.);
    let json=br#"[{"CPUStartTime":1500,"FrameTime":10,"DisplayLatency":16,"ClickToPhotonLatency":"NA"}]"#;
    let frames = parse_presentmon_metrics_json(&json[..]).unwrap();
    assert_eq!(frames[0].frame.timestamp_seconds, 1.5);
    assert_eq!(frames[0].cpu_to_display_ms, Some(16.));
}

#[test]
fn explicit_seconds_take_precedence_regardless_of_header_order() {
    let csv =
        b"CPUStartTime,TimeInSeconds,MsBetweenDisplayChange,MsBetweenPresents\n1000,1.1,20,10\n";
    let json=br#"[{"CPUStartTime":1000,"TimeInSeconds":1.1,"MsBetweenDisplayChange":20,"MsBetweenPresents":10}]"#;
    for frames in [
        parse_presentmon_metrics_csv(&csv[..]).unwrap(),
        parse_presentmon_metrics_json(&json[..]).unwrap(),
    ] {
        assert_eq!(frames[0].frame.timestamp_seconds, 1.1);
        assert_eq!(frames[0].frame.frame_time_ms, 10.);
    }
}

#[test]
fn presentmon_26_preserves_units_timing_sources_and_missing_data() {
    let csv=b"ProcessID,TimeInMs,CPUStartTimeInMs,MsBetweenPresents,MsGPUTime,MsGPUBusy,MsGPUWait,MsCPUWait,MsCPUBusy,MsGPULatency,MsUntilDisplayed,MsAllInputToPhotonLatency,MsClickToPhotonLatency,MsBetweenDisplayChange,MsRenderPresentLatency\n5,2010,2000,10,9,4,5,3,7,2,6,12,NA,11,8\n5,2020,2010,10,9,4,5,3,7,2,6,N/A,18,11,8\n";
    let metrics = TrialSeries::default().parse(&csv[..], 5).unwrap();
    let m = &metrics[0];
    assert_eq!(m.frame.timestamp_seconds, 2.01);
    assert_eq!(m.frame.frame_time_ms, 10.);
    assert_eq!(m.gpu_time_ms, Some(9.));
    assert_eq!(m.display_interval_ms, Some(11.));
    assert_eq!(m.cpu_busy_ms, Some(7.));
    assert_eq!(m.render_present_ms, Some(8.));
    assert_eq!(m.cpu_to_display_ms, None);
    let report = TimingReport::from_metrics(&metrics);
    assert_eq!(report.input_to_photon.unwrap().count, 1);
    assert_eq!(report.click_to_photon.unwrap().p95_ms, 18.);
    assert_eq!(
        assess_gpu_bottleneck(&vec![m.clone(); 120]).median_gpu_to_frame_ratio,
        Some(0.4)
    );
    let json=br#"[{"CPUStartTimeInMs":2010,"MsBetweenPresents":10,"MsGPUTime":9,"MsGPUBusy":4,"MsAllInputToPhotonLatency":"N/A","MsClickToPhotonLatency":7}]"#;
    let sample = parse_presentmon_metrics_json(&json[..]).unwrap().remove(0);
    assert_eq!(sample.frame.timestamp_seconds, 2.01);
    assert_eq!(sample.gpu_busy_ms, Some(4.));
    assert_eq!(sample.input_ms, None);
    assert_eq!(sample.click_ms, Some(7.));
    assert_ne!(session_name(), session_name());
}
