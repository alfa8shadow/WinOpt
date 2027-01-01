mod calibration;
pub use calibration::{ControlNoise, SupportedGains};
mod input;
pub use input::{InputGuard, InputTiming};
use serde::{Deserialize, Serialize};
use winopt_benchmark::{BlockComparison, ComparisonDesign, Condition};

pub const MAX_FOCUS_JOBS: usize = 4;

/// These jobs can tolerate lower CPU scheduling priority when not time-critical.
pub const BACKGROUND_JOBS: &[&str] = &[
    "7z.exe",
    "7za.exe",
    "7zg.exe",
    "winrar.exe",
    "rar.exe",
    "handbrakecli.exe",
    "ffmpeg.exe",
];
pub fn supports_background_trial(name: &str) -> bool {
    BACKGROUND_JOBS
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(name))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bottleneck {
    Cpu,
    Gpu,
    Memory,
    Storage,
    Network,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptimizationCandidate {
    pub id: String,
    pub setting_id: String,
    pub description: String,
    pub supported_windows: Vec<String>,
    pub current_value: String,
    pub proposed_value: String,
    pub evidence: Vec<String>,
    pub documented_purpose: String,
    pub expected_impact: String,
    pub possible_regressions: Vec<String>,
    pub restart_required: bool,
    pub rollback_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveHardwareContext {
    pub cpu_vendor: String,
    pub logical_processors: usize,
    pub physical_cores: Option<usize>,
    pub memory_gib: u64,
    pub gpu_vendor: String,
    pub ac_power: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutomaticSafetyPolicy {
    Conservative,
    LowRisk,
    Balanced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LearningDecision {
    Successful,
    Failed,
    Regressed,
    Inconclusive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigurationOutcome {
    pub candidate_id: String,
    pub hardware_fingerprint: String,
    pub windows_build: String,
    pub workload: Option<String>,
    pub decision: LearningDecision,
    pub average_fps_delta_percent: Option<f64>,
    pub measured_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomaticAssessment {
    pub enabled: bool,
    pub policy: AutomaticSafetyPolicy,
    pub eligible_candidate_ids: Vec<String>,
    pub excluded_candidate_ids: Vec<String>,
    pub message: String,
}

pub fn assess_automatic(
    enabled: bool,
    policy: AutomaticSafetyPolicy,
    candidates: &[OptimizationCandidate],
    outcomes: &[ConfigurationOutcome],
) -> AutomaticAssessment {
    let eligible = candidates
        .iter()
        .filter(|candidate| {
            !candidate.restart_required
                && candidate.rollback_supported
                && !outcomes.iter().any(|outcome| {
                    outcome.candidate_id == candidate.id
                        && matches!(
                            outcome.decision,
                            LearningDecision::Failed | LearningDecision::Regressed
                        )
                })
        })
        .filter(|candidate| match policy {
            AutomaticSafetyPolicy::Conservative => candidate.id.starts_with("adaptive-"),
            AutomaticSafetyPolicy::LowRisk => {
                candidate.setting_id == "power.active_scheme"
                    || candidate.id.starts_with("adaptive-")
            }
            AutomaticSafetyPolicy::Balanced => !candidate.restart_required,
        })
        .map(|candidate| candidate.id.clone())
        .collect::<Vec<_>>();
    let excluded = candidates
        .iter()
        .filter(|candidate| !eligible.contains(&candidate.id))
        .map(|candidate| candidate.id.clone())
        .collect();
    AutomaticAssessment {
        enabled,
        policy,
        eligible_candidate_ids: eligible,
        excluded_candidate_ids: excluded,
        message: if enabled {
            "Automatic mode is enabled. No setting is changed until baseline and verification requirements are met."
                .to_owned()
        } else {
            "Automatic mode is disabled. The current configuration will be retained.".to_owned()
        },
    }
}

pub fn adaptive_candidates(
    context: &AdaptiveHardwareContext,
    active_power_guid: &str,
    evidence: &[ObservationEvidence],
) -> Vec<OptimizationCandidate> {
    let mut candidates = Vec::new();
    if context.ac_power == Some(true) && !active_power_guid.trim().is_empty() {
        let mut power = power_plan_candidate(active_power_guid);
        power.id = "adaptive-power-plan-ac".to_owned();
        power.description = "Consider an existing Windows power plan while connected to AC and only after baseline measurement.".to_owned();
        power.evidence = vec![
            format!(
                "Detected CPU vendor: {}",
                if context.cpu_vendor.trim().is_empty() {
                    "unknown"
                } else {
                    context.cpu_vendor.as_str()
                }
            ),
            format!("Logical processors: {}", context.logical_processors),
            format!("Memory: {} GiB", context.memory_gib),
            format!(
                "GPU vendor: {}",
                if context.gpu_vendor.trim().is_empty() {
                    "unknown"
                } else {
                    context.gpu_vendor.as_str()
                }
            ),
            "System currently reports AC power".to_owned(),
        ];
        candidates.push(power);
    }
    if context.memory_gib <= 16
        && evidence
            .iter()
            .any(|item| item.bottleneck == Bottleneck::Memory)
    {
        candidates.push(OptimizationCandidate {
            id: "adaptive-memory-pressure-investigation".to_owned(),
            setting_id: "memory.pressure-investigation".to_owned(),
            description: "Investigate memory pressure and hard faults before changing pagefile or memory compression.".to_owned(),
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            current_value: "unmeasured".to_owned(),
            proposed_value: "no automatic change".to_owned(),
            evidence: evidence
                .iter()
                .filter(|item| item.bottleneck == Bottleneck::Memory)
                .map(|item| item.description.clone())
                .collect(),
            documented_purpose: "Reduce paging or memory stalls only when real pressure and repeated measurements confirm benefit.".to_owned(),
            expected_impact: "Unknown until commit pressure and hard faults are measured.".to_owned(),
            possible_regressions: vec!["CPU overhead".to_owned(), "Paging latency".to_owned()],
            restart_required: false,
            rollback_supported: true,
        });
    }
    if context
        .cpu_vendor
        .to_ascii_lowercase()
        .contains("genuineintel")
        && evidence
            .iter()
            .any(|item| item.bottleneck == Bottleneck::Cpu)
    {
        candidates.push(OptimizationCandidate {
            id: "adaptive-intel-scheduling-investigation".to_owned(),
            setting_id: "cpu.p-core-e-core-investigation".to_owned(),
            description: "Investigate P-core/E-core scheduling and migrations without force-affinity or E-core disabling.".to_owned(),
            supported_windows: vec!["Windows 11".to_owned()],
            current_value: "Windows-managed scheduling".to_owned(),
            proposed_value: "no automatic change".to_owned(),
            evidence: evidence
                .iter()
                .filter(|item| item.bottleneck == Bottleneck::Cpu)
                .map(|item| item.description.clone())
                .collect(),
            documented_purpose: "Determine whether scheduling inefficiency exists without assuming P-core affinity is better.".to_owned(),
            expected_impact: "Unknown until thread migrations and frametime runs are measured.".to_owned(),
            possible_regressions: vec!["Reduced efficiency".to_owned(), "Thread migration increase".to_owned()],
            restart_required: false,
            rollback_supported: true,
        });
    }
    candidates
}

pub fn power_plan_candidate(active_guid: &str) -> OptimizationCandidate {
    OptimizationCandidate {
        id: "power-balanced-gaming".to_owned(),
        setting_id: "power.active_scheme".to_owned(),
        description: "Select the existing Balanced Windows power plan instead of the active scheme".to_owned(),
        supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
        current_value: active_guid.to_owned(),
        proposed_value: "381b4222-f694-41f0-9685-ff5bb260df2e".to_owned(),
        evidence: vec![
            "Windows powercfg reports both schemes and records the active plan".to_owned(),
            "The change has exact apply and active-plan verification".to_owned(),
        ],
        documented_purpose: "Allow Windows scheduling and firmware power management to balance gaming and efficiency".to_owned(),
        expected_impact: "Unknown until A/B benchmark repetitions show a measured result".to_owned(),
        possible_regressions: vec![
            "Lower sustained clocks or reduced FPS in some workloads".to_owned(),
            "Changed fan or temperature behavior".to_owned(),
        ],
        restart_required: false,
        rollback_supported: true,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservationEvidence {
    pub id: String,
    pub bottleneck: Bottleneck,
    pub source: String,
    pub observed_at_unix_ms: u64,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandidateKind {
    InvestigateCpuContention,
    InvestigateGpuSaturation,
    InvestigateMemoryPressure,
    InvestigateStoragePressure,
    InvestigateNetworkLatency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub kind: CandidateKind,
    pub evidence_ids: Vec<String>,
    pub rationale: String,
    pub requires_ab_measurement: bool,
}

/// Produces investigation hypotheses only from explicitly supplied observations.
/// Candidates never contain a setting value or an instruction to apply one.
pub fn generate_candidates(evidence: &[ObservationEvidence]) -> Vec<Candidate> {
    let candidates = [
        (
            Bottleneck::Cpu,
            CandidateKind::InvestigateCpuContention,
            "Investigate CPU contention using measured A/B runs.",
        ),
        (
            Bottleneck::Gpu,
            CandidateKind::InvestigateGpuSaturation,
            "Investigate GPU saturation using measured A/B runs.",
        ),
        (
            Bottleneck::Memory,
            CandidateKind::InvestigateMemoryPressure,
            "Investigate memory pressure using measured A/B runs.",
        ),
        (
            Bottleneck::Storage,
            CandidateKind::InvestigateStoragePressure,
            "Investigate storage pressure using measured A/B runs.",
        ),
        (
            Bottleneck::Network,
            CandidateKind::InvestigateNetworkLatency,
            "Investigate network latency using measured A/B runs.",
        ),
    ];

    candidates
        .into_iter()
        .filter_map(|(bottleneck, kind, rationale)| {
            let evidence_ids: Vec<_> = evidence
                .iter()
                .filter(|item| {
                    item.bottleneck == bottleneck
                        && !item.id.trim().is_empty()
                        && !item.source.trim().is_empty()
                        && !item.description.trim().is_empty()
                })
                .map(|item| item.id.clone())
                .collect();
            (!evidence_ids.is_empty()).then_some(Candidate {
                kind,
                evidence_ids,
                rationale: rationale.to_owned(),
                requires_ab_measurement: true,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricObservation {
    pub frame_times_ms: Vec<f64>,
    pub latency_ms: Option<Vec<f64>>,
}

impl MetricObservation {
    fn validate(&self) -> Result<(), AnalysisError> {
        validate_values(&self.frame_times_ms)?;
        if self.frame_times_ms.is_empty() || self.frame_times_ms.iter().any(|value| *value <= 0.0) {
            return Err(AnalysisError::InvalidMeasurement);
        }
        if let Some(latency) = &self.latency_ms {
            validate_values(latency)?;
            if latency.iter().any(|value| *value < 0.0) {
                return Err(AnalysisError::InvalidMeasurement);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AbBlock {
    pub a: MetricObservation,
    pub b: MetricObservation,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    pub median: f64,
    pub lower_95: f64,
    pub upper_95: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AbAnalysis {
    /// Percent change in frame time; negative is an improvement.
    pub frame_time_delta_percent: Estimate,
    /// Percent change in latency; absent if latency was not measured for every period.
    pub latency_delta_percent: Option<Estimate>,
    pub paired_blocks: usize,
    pub bootstrap_resamples: usize,
}

/// Bootstraps paired block-level changes from supplied measurements.
/// The deterministic seed makes reports reproducible; resampling does not invent observations.
pub fn analyze_ab(
    blocks: &[AbBlock],
    resamples: usize,
    seed: u64,
) -> Result<AbAnalysis, AnalysisError> {
    if blocks.len() < 2 {
        return Err(AnalysisError::InsufficientBlocks);
    }
    if resamples == 0 {
        return Err(AnalysisError::NoBootstrapResamples);
    }
    let mut frame_deltas = Vec::with_capacity(blocks.len());
    let mut latency_deltas = Vec::with_capacity(blocks.len());
    let mut all_have_latency = true;
    for block in blocks {
        block.a.validate()?;
        block.b.validate()?;
        frame_deltas.push(percent_change(
            median(&block.a.frame_times_ms),
            median(&block.b.frame_times_ms),
        )?);
        match (&block.a.latency_ms, &block.b.latency_ms) {
            (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => {
                latency_deltas.push(percent_change(median(a), median(b))?);
            }
            _ => all_have_latency = false,
        }
    }
    let frame_time_delta_percent = bootstrap_median(&frame_deltas, resamples, seed);
    let latency_delta_percent = all_have_latency
        .then(|| bootstrap_median(&latency_deltas, resamples, seed.wrapping_add(1)));
    Ok(AbAnalysis {
        frame_time_delta_percent,
        latency_delta_percent,
        paired_blocks: blocks.len(),
        bootstrap_resamples: resamples,
    })
}

/// Analyzes validated PresentMon-derived A/B blocks, preserving the condition
/// labels even when block order is reversed. Latency is not inferred from frames.
pub fn analyze_comparison(
    comparison: &BlockComparison,
    resamples: usize,
    seed: u64,
) -> Result<AbAnalysis, AnalysisError> {
    comparison
        .validate()
        .map_err(|_| AnalysisError::InvalidComparison)?;
    if comparison.design != ComparisonDesign::Ab {
        return Err(AnalysisError::InvalidComparison);
    }

    let blocks: Vec<_> = comparison
        .blocks
        .iter()
        .map(|block| {
            let frames_for = |condition| {
                block
                    .raw_samples
                    .iter()
                    .filter(|sample| sample.condition == condition)
                    .map(|sample| sample.frame.frame_time_ms)
                    .collect()
            };
            AbBlock {
                a: MetricObservation {
                    frame_times_ms: frames_for(Condition::A),
                    latency_ms: None,
                },
                b: MetricObservation {
                    frame_times_ms: frames_for(Condition::B),
                    latency_ms: None,
                },
            }
        })
        .collect();
    analyze_ab(&blocks, resamples, seed)
}

fn validate_values(values: &[f64]) -> Result<(), AnalysisError> {
    if values.iter().any(|value| !value.is_finite()) {
        return Err(AnalysisError::InvalidMeasurement);
    }
    Ok(())
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        sorted[middle - 1] * 0.5 + sorted[middle] * 0.5
    } else {
        sorted[middle]
    }
}

fn percent_change(a: f64, b: f64) -> Result<f64, AnalysisError> {
    if a <= 0.0 || !a.is_finite() || !b.is_finite() {
        return Err(AnalysisError::InvalidMeasurement);
    }
    let change = (b - a) / a * 100.0;
    if change.is_finite() {
        Ok(change)
    } else {
        Err(AnalysisError::InvalidMeasurement)
    }
}

fn bootstrap_median(values: &[f64], resamples: usize, seed: u64) -> Estimate {
    let mut state = if seed == 0 { 0x9e3779b97f4a7c15 } else { seed };
    let mut estimates = Vec::with_capacity(resamples);
    for _ in 0..resamples {
        let sample: Vec<_> = (0..values.len())
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                values[(state as usize) % values.len()]
            })
            .collect();
        estimates.push(median(&sample));
    }
    estimates.sort_by(f64::total_cmp);
    let percentile = |p: f64| {
        let index = ((estimates.len() as f64 * p).ceil() as usize)
            .saturating_sub(1)
            .min(estimates.len() - 1);
        estimates[index]
    };
    Estimate {
        median: median(values),
        lower_95: percentile(0.025),
        upper_95: percentile(0.975),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScoringMode {
    Competitive,
    Balanced,
    GpuBound,
    CpuBound,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PerformanceDelta {
    pub average_fps_percent: f64,
    pub one_percent_low_fps_percent: f64,
    pub frame_time_p95_percent: Estimate,
    pub frame_time_p99_percent: Estimate,
    pub frame_time_variance_percent: Estimate,
    pub latency_p95_percent: Option<Estimate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Guardrails {
    pub max_one_percent_low_fps_regression_percent: f64,
    pub max_frame_time_regression_percent: f64,
    pub max_p99_frame_time_regression_percent: f64,
    pub max_frame_time_variance_regression_percent: f64,
    pub max_latency_regression_percent: f64,
}

impl Default for Guardrails {
    fn default() -> Self {
        Self {
            max_one_percent_low_fps_regression_percent: 0.5,
            max_frame_time_regression_percent: 2.0,
            max_p99_frame_time_regression_percent: 2.0,
            max_frame_time_variance_regression_percent: 5.0,
            max_latency_regression_percent: 2.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub value: f64,
    pub vetoes: Vec<Veto>,
    pub eligible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Veto {
    OnePercentLowRegression,
    FrameTimeRegression,
    P99FrameTimeRegression,
    FrameTimeVarianceRegression,
    LatencyRegression,
}

pub fn score(
    mode: ScoringMode,
    delta: PerformanceDelta,
    guardrails: Guardrails,
) -> Result<Score, AnalysisError> {
    let estimates = [
        delta.frame_time_p95_percent,
        delta.frame_time_p99_percent,
        delta.frame_time_variance_percent,
    ];
    let mut metrics = vec![
        delta.average_fps_percent,
        delta.one_percent_low_fps_percent,
        guardrails.max_one_percent_low_fps_regression_percent,
        guardrails.max_frame_time_regression_percent,
        guardrails.max_p99_frame_time_regression_percent,
        guardrails.max_frame_time_variance_regression_percent,
        guardrails.max_latency_regression_percent,
    ];
    for estimate in estimates {
        metrics.extend([estimate.lower_95, estimate.median, estimate.upper_95]);
    }
    validate_values(&metrics)?;
    if let Some(latency) = delta.latency_p95_percent {
        validate_values(&[latency.lower_95, latency.median, latency.upper_95])?;
        if latency.lower_95 > latency.median || latency.median > latency.upper_95 {
            return Err(AnalysisError::InvalidMeasurement);
        }
    }
    if estimates
        .iter()
        .any(|estimate| estimate.lower_95 > estimate.median || estimate.median > estimate.upper_95)
        || guardrails.max_one_percent_low_fps_regression_percent < 0.0
        || guardrails.max_frame_time_regression_percent < 0.0
        || guardrails.max_p99_frame_time_regression_percent < 0.0
        || guardrails.max_frame_time_variance_regression_percent < 0.0
        || guardrails.max_latency_regression_percent < 0.0
    {
        return Err(AnalysisError::InvalidMeasurement);
    }

    // Smoothness guardrails are hard vetoes: extra average FPS cannot buy back
    // a measurable loss in 1% lows, p95/p99 frame times, or frame-time stability.
    let (average_weight, low_weight, p95_weight, p99_weight, variance_weight, latency_weight) =
        match mode {
            ScoringMode::Competitive => (0.15, 0.45, 0.15, 0.15, 0.05, 0.05),
            ScoringMode::Balanced => (0.25, 0.30, 0.15, 0.15, 0.10, 0.05),
            ScoringMode::GpuBound => (0.35, 0.30, 0.15, 0.10, 0.05, 0.05),
            ScoringMode::CpuBound => (0.15, 0.45, 0.15, 0.15, 0.05, 0.05),
        };
    let mut vetoes = Vec::new();
    if delta.one_percent_low_fps_percent < -guardrails.max_one_percent_low_fps_regression_percent {
        vetoes.push(Veto::OnePercentLowRegression);
    }
    if delta.frame_time_p95_percent.upper_95 > guardrails.max_frame_time_regression_percent {
        vetoes.push(Veto::FrameTimeRegression);
    }
    if delta.frame_time_p99_percent.upper_95 > guardrails.max_p99_frame_time_regression_percent {
        vetoes.push(Veto::P99FrameTimeRegression);
    }
    if delta.frame_time_variance_percent.upper_95
        > guardrails.max_frame_time_variance_regression_percent
    {
        vetoes.push(Veto::FrameTimeVarianceRegression);
    }
    if delta
        .latency_p95_percent
        .map(|estimate| estimate.upper_95 > guardrails.max_latency_regression_percent)
        .unwrap_or(false)
    {
        vetoes.push(Veto::LatencyRegression);
    }

    let latency_penalty = delta
        .latency_p95_percent
        .map(|estimate| estimate.median)
        .unwrap_or(0.0);
    let value = average_weight * delta.average_fps_percent
        + low_weight * delta.one_percent_low_fps_percent
        - p95_weight * delta.frame_time_p95_percent.median
        - p99_weight * delta.frame_time_p99_percent.median
        - variance_weight * delta.frame_time_variance_percent.median
        - latency_weight * latency_penalty;
    Ok(Score {
        value,
        eligible: vetoes.is_empty(),
        vetoes,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RepetitionResult {
    #[serde(default)]
    pub input_timing: Option<InputTiming>,
    #[serde(default)]
    pub click_timing: Option<InputTiming>,
    #[serde(default)]
    pub display_p95_ms: Option<f64>,
    #[serde(default)]
    pub display_from_cpu: bool,
    pub average_fps: f64,
    pub one_percent_low_fps: f64,
    pub point_one_percent_low_fps: f64,
    pub p95_frametime_ms: f64,
    pub p99_frametime_ms: f64,
    pub frametime_variance_ms2: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairedCaptureOrder {
    OriginalThenCandidate,
    CandidateThenOriginal,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PairedRepetitionResult {
    pub original: RepetitionResult,
    pub candidate: RepetitionResult,
    pub capture_order: PairedCaptureOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExperimentDecision {
    Keep,
    Rollback,
    Inconclusive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepeatedExperimentResult {
    pub decision: ExperimentDecision,
    pub baseline_median_average_fps: f64,
    pub changed_median_average_fps: f64,
    pub average_fps_delta_percent: f64,
    pub low_fps_delta_percent: f64,
    pub p99_frametime_delta_percent: f64,
    pub baseline_repetitions: usize,
    pub changed_repetitions: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BootstrapEstimate {
    pub median: f64,
    pub lower_95: f64,
    pub upper_95: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatisticalExperimentDecision {
    pub decision: ExperimentDecision,
    pub average_fps_delta: BootstrapEstimate,
    pub low_fps_delta: BootstrapEstimate,
    pub p99_frametime_delta: BootstrapEstimate,
    pub aa_noise_average_fps_percent: f64,
    pub aa_noise_low_fps_percent: f64,
    pub aa_noise_p99_frametime_percent: f64,
    pub sample_count_baseline: usize,
    pub sample_count_changed: usize,
}

const MAX_ACCEPTABLE_AA_FPS_NOISE_PERCENT: f64 = 5.0;
const MAX_ACCEPTABLE_AA_P99_NOISE_PERCENT: f64 = 3.0;

pub fn evaluate_statistical_experiment(
    baseline: &[RepetitionResult],
    aa: &[RepetitionResult],
    changed: &[RepetitionResult],
    resamples: usize,
    seed: u64,
) -> Result<StatisticalExperimentDecision, AnalysisError> {
    if baseline.len() < 3 || aa.len() < 4 || !aa.len().is_multiple_of(2) || changed.len() < 3 {
        return Err(AnalysisError::InsufficientBlocks);
    }
    if resamples < 1000 {
        return Err(AnalysisError::NoBootstrapResamples);
    }

    let baseline_average: Vec<_> = baseline.iter().map(|item| item.average_fps).collect();
    let changed_average: Vec<_> = changed.iter().map(|item| item.average_fps).collect();
    let baseline_low: Vec<_> = baseline
        .iter()
        .map(|item| item.one_percent_low_fps)
        .collect();
    let changed_low: Vec<_> = changed
        .iter()
        .map(|item| item.one_percent_low_fps)
        .collect();
    let baseline_p99: Vec<_> = baseline.iter().map(|item| item.p99_frametime_ms).collect();
    let changed_p99: Vec<_> = changed.iter().map(|item| item.p99_frametime_ms).collect();
    let aa_average: Vec<_> = aa.iter().map(|item| item.average_fps).collect();
    let aa_low: Vec<_> = aa.iter().map(|item| item.one_percent_low_fps).collect();
    let aa_p99: Vec<_> = aa.iter().map(|item| item.p99_frametime_ms).collect();

    for values in [
        &baseline_average,
        &changed_average,
        &baseline_low,
        &changed_low,
        &baseline_p99,
        &changed_p99,
        &aa_average,
        &aa_low,
        &aa_p99,
    ] {
        validate_values(values)?;
    }

    let aa_noise_average = paired_aa_noise(&aa_average)?;
    let aa_noise_low = paired_aa_noise(&aa_low)?;
    let aa_noise_p99 = paired_aa_noise(&aa_p99)?;
    let average_ci = bootstrap_delta_median(&baseline_average, &changed_average, resamples, seed)?;
    let low_ci =
        bootstrap_delta_median(&baseline_low, &changed_low, resamples, seed.wrapping_add(1))?;
    let p99_ci =
        bootstrap_delta_median(&baseline_p99, &changed_p99, resamples, seed.wrapping_add(2))?;

    // A very noisy A/A run cannot justify wider regression margins. Treat the
    // environment as unstable and leave the configuration unchanged instead.
    let aa_noise_is_acceptable = aa_noise_average <= MAX_ACCEPTABLE_AA_FPS_NOISE_PERCENT
        && aa_noise_low <= MAX_ACCEPTABLE_AA_FPS_NOISE_PERCENT
        && aa_noise_p99 <= MAX_ACCEPTABLE_AA_P99_NOISE_PERCENT;
    let stable_average = aa_noise_is_acceptable && average_ci.lower_95 > 1.0 + aa_noise_average;
    let stable_low = aa_noise_is_acceptable && low_ci.lower_95 > 0.5 + aa_noise_low;
    let stable_frametime = aa_noise_is_acceptable && p99_ci.upper_95 <= 2.0 + aa_noise_p99;
    let harmful_average = average_ci.upper_95 < -2.0;
    let harmful_low = low_ci.upper_95 < -2.0;
    let harmful_frametime = p99_ci.lower_95 > 5.0;

    let decision = if stable_average && stable_low && stable_frametime {
        ExperimentDecision::Keep
    } else if harmful_average || harmful_low || harmful_frametime {
        ExperimentDecision::Rollback
    } else {
        ExperimentDecision::Inconclusive
    };

    Ok(StatisticalExperimentDecision {
        decision,
        average_fps_delta: average_ci,
        low_fps_delta: low_ci,
        p99_frametime_delta: p99_ci,
        aa_noise_average_fps_percent: aa_noise_average,
        aa_noise_low_fps_percent: aa_noise_low,
        aa_noise_p99_frametime_percent: aa_noise_p99,
        sample_count_baseline: baseline.len(),
        sample_count_changed: changed.len(),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedStatisticalExperimentDecision {
    #[serde(default)]
    pub supported_gains: SupportedGains,
    #[serde(default)]
    pub input_guard: InputGuard,
    #[serde(default)]
    pub click_guard: InputGuard,
    #[serde(default)]
    pub allowed_fps_loss_percent: f64,
    #[serde(default)]
    pub display_from_cpu: bool,
    #[serde(default)]
    pub display_p95_delta: Option<BootstrapEstimate>,
    #[serde(default)]
    pub display_aa_noise_percent: Option<f64>,
    #[serde(default)]
    pub extreme_low_delta: Option<BootstrapEstimate>,

    pub decision: ExperimentDecision,
    pub average_fps_delta: BootstrapEstimate,
    pub low_fps_delta: BootstrapEstimate,
    pub p95_frametime_delta: BootstrapEstimate,
    pub p99_frametime_delta: BootstrapEstimate,
    pub frametime_variance_delta: BootstrapEstimate,
    pub aa_noise_average_fps_percent: f64,
    pub aa_noise_low_fps_percent: f64,
    pub aa_noise_p95_frametime_percent: f64,
    pub aa_noise_p99_frametime_percent: f64,
    pub aa_noise_frametime_variance_percent: f64,
    pub sample_count_baseline: usize,
    pub paired_blocks: usize,
}

/// Original-first flags for the four balanced pairs following the seven
/// baseline and A/A captures. Invert all four for independent confirmation.
pub fn epp_pair_order(confirmation: bool) -> [bool; 4] {
    [true, false, false, true].map(|original_first| original_first != confirmation)
}

impl PairedStatisticalExperimentDecision {
    pub fn confirms(&self, b: &Self) -> bool {
        let measured = |guard| matches!(guard, InputGuard::Measured { .. });
        self.decision == ExperimentDecision::Keep
            && b.decision == ExperimentDecision::Keep
            && self.supported_gains.overlaps(b.supported_gains)
            && self.display_from_cpu == b.display_from_cpu
            && self.display_p95_delta.is_some() == b.display_p95_delta.is_some()
            && measured(self.input_guard) == measured(b.input_guard)
            && measured(self.click_guard) == measured(b.click_guard)
    }
}

const MAX_ACCEPTABLE_AA_P95_NOISE_PERCENT: f64 = 3.0;
const MAX_ACCEPTABLE_AA_VARIANCE_NOISE_PERCENT: f64 = 10.0;

pub fn evaluate_paired_statistical_experiment(
    baseline: &[RepetitionResult],
    aa: &[RepetitionResult],
    pairs: &[PairedRepetitionResult],
    resamples: usize,
    seed: u64,
) -> Result<PairedStatisticalExperimentDecision, AnalysisError> {
    evaluate_with_fps_budget(baseline, aa, pairs, resamples, seed, 1.0)
}

pub fn evaluate_with_fps_budget(
    baseline: &[RepetitionResult],
    aa: &[RepetitionResult],
    pairs: &[PairedRepetitionResult],
    resamples: usize,
    seed: u64,
    max_fps_loss: f64,
) -> Result<PairedStatisticalExperimentDecision, AnalysisError> {
    if !(0.0..=10.0).contains(&max_fps_loss) {
        return Err(AnalysisError::InvalidMeasurement);
    }
    if pairs.len() < 3 {
        return Err(AnalysisError::InsufficientBlocks);
    }
    let noise = ControlNoise::assess(baseline, aa)?;
    if resamples < 1000 {
        return Err(AnalysisError::NoBootstrapResamples);
    }

    for pair in pairs {
        validate_repetition(&pair.original)?;
        validate_repetition(&pair.candidate)?;
    }

    let original_first = pairs
        .iter()
        .filter(|pair| pair.capture_order == PairedCaptureOrder::OriginalThenCandidate)
        .count();
    let candidate_first = pairs.len() - original_first;
    if original_first == 0 || candidate_first == 0 || original_first.abs_diff(candidate_first) > 1 {
        return Err(AnalysisError::InvalidComparison);
    }

    let deltas = pairs
        .iter()
        .map(|pair| {
            Ok([
                percent_change(pair.original.average_fps, pair.candidate.average_fps)?,
                percent_change(
                    pair.original.one_percent_low_fps,
                    pair.candidate.one_percent_low_fps,
                )?,
                percent_change(
                    pair.original.p95_frametime_ms,
                    pair.candidate.p95_frametime_ms,
                )?,
                percent_change(
                    pair.original.p99_frametime_ms,
                    pair.candidate.p99_frametime_ms,
                )?,
                nonnegative_percent_change(
                    pair.original.frametime_variance_ms2,
                    pair.candidate.frametime_variance_ms2,
                )?,
            ])
        })
        .collect::<Result<Vec<_>, AnalysisError>>()?;

    let metric_deltas = |index: usize| deltas.iter().map(|block| block[index]).collect::<Vec<_>>();
    let average_ci = bootstrap_paired_median(&metric_deltas(0), resamples, seed)?;
    let low_ci = bootstrap_paired_median(&metric_deltas(1), resamples, seed.wrapping_add(1))?;
    let p95_ci = bootstrap_paired_median(&metric_deltas(2), resamples, seed.wrapping_add(2))?;
    let p99_ci = bootstrap_paired_median(&metric_deltas(3), resamples, seed.wrapping_add(3))?;
    let variance_ci = bootstrap_paired_median(&metric_deltas(4), resamples, seed.wrapping_add(4))?;

    // Positive FPS deltas are improvements. Positive frame-time and variance
    // deltas are regressions, so they are hard constraints on keeping a change.
    let extreme = pairs
        .iter()
        .map(|p| {
            percent_change(
                p.original.point_one_percent_low_fps,
                p.candidate.point_one_percent_low_fps,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let extreme_ci = bootstrap_paired_median(&extreme, resamples, seed.wrapping_add(5))?;
    let display_from_cpu = baseline[0].display_from_cpu;
    let display_aa_noise_percent = noise.display_percent;
    let mut changes = Vec::new();
    for pair in pairs {
        let read = |r: &RepetitionResult| {
            if r.display_from_cpu != display_from_cpu
                || r.display_p95_ms.is_some() != display_aa_noise_percent.is_some()
                || r.display_p95_ms.is_some_and(|x| !x.is_finite() || x <= 0.)
            {
                return Err(AnalysisError::InvalidComparison);
            }
            Ok(r.display_p95_ms)
        };
        if let (Some(a), Some(b)) = (read(&pair.original)?, read(&pair.candidate)?) {
            changes.push(percent_change(a, b)?);
        }
    }
    let display_p95_delta = display_aa_noise_percent
        .map(|_| bootstrap_paired_median(&changes, resamples, seed.wrapping_add(6)))
        .transpose()?;
    let input_guard = InputGuard::assess(
        aa,
        pairs,
        |r| r.input_timing,
        resamples,
        seed.wrapping_add(7),
    )?;
    let click_guard = InputGuard::assess(
        aa,
        pairs,
        |r| r.click_timing,
        resamples,
        seed.wrapping_add(8),
    )?;
    let display_gain = display_p95_delta
        .as_ref()
        .zip(display_aa_noise_percent)
        .is_some_and(|(ci, n)| ci.upper_95 < -2.0 - n);
    let fps_gain = average_ci.lower_95 > 1.0 + noise.average_fps_percent
        && low_ci.lower_95 > 0.5 + noise.low_fps_percent;
    let supported_gains = SupportedGains {
        fps: fps_gain,
        display: display_gain,
        p95: p95_ci.upper_95 < -3.0 - noise.p95_frametime_percent,
        p99: p99_ci.upper_95 < -3.0 - noise.p99_frametime_percent,
    };
    let allowed_fps_loss_percent = if display_gain {
        max_fps_loss
    } else {
        max_fps_loss.min(1.)
    };
    let stable = noise.acceptable()
        && input_guard.allows_keep()
        && click_guard.allows_keep()
        && supported_gains.any()
        && average_ci.lower_95 >= -allowed_fps_loss_percent
        && low_ci.lower_95 >= -1.0
        && extreme_ci.lower_95 >= -5.0
        && display_p95_delta
            .as_ref()
            .is_none_or(|ci| ci.upper_95 <= 2.0)
        && p95_ci.upper_95 <= 2.0
        && p99_ci.upper_95 <= 2.0
        && variance_ci.upper_95 <= 5.0;
    let harmful = input_guard.regression()
        || click_guard.regression()
        || extreme_ci.upper_95 < -5.0
        || display_p95_delta
            .as_ref()
            .is_some_and(|ci| ci.lower_95 > 2.0)
        || average_ci.upper_95 < -2.0
        || low_ci.upper_95 < -2.0
        || p95_ci.lower_95 > 5.0
        || p99_ci.lower_95 > 5.0
        || variance_ci.lower_95 > 10.0;

    let decision = if stable {
        ExperimentDecision::Keep
    } else if harmful {
        ExperimentDecision::Rollback
    } else {
        ExperimentDecision::Inconclusive
    };

    Ok(PairedStatisticalExperimentDecision {
        supported_gains,
        input_guard,
        click_guard,
        allowed_fps_loss_percent,
        display_from_cpu,
        display_p95_delta,
        display_aa_noise_percent,
        extreme_low_delta: Some(extreme_ci),
        decision,
        average_fps_delta: average_ci,
        low_fps_delta: low_ci,
        p95_frametime_delta: p95_ci,
        p99_frametime_delta: p99_ci,
        frametime_variance_delta: variance_ci,
        aa_noise_average_fps_percent: noise.average_fps_percent,
        aa_noise_low_fps_percent: noise.low_fps_percent,
        aa_noise_p95_frametime_percent: noise.p95_frametime_percent,
        aa_noise_p99_frametime_percent: noise.p99_frametime_percent,
        aa_noise_frametime_variance_percent: noise.variance_percent,
        sample_count_baseline: baseline.len(),
        paired_blocks: pairs.len(),
    })
}

fn validate_repetition(sample: &RepetitionResult) -> Result<(), AnalysisError> {
    for timing in [sample.input_timing, sample.click_timing]
        .into_iter()
        .flatten()
    {
        if timing.observations == 0 || !timing.p95_ms.is_finite() || timing.p95_ms <= 0. {
            return Err(AnalysisError::InvalidMeasurement);
        }
    }
    let values = [
        sample.average_fps,
        sample.one_percent_low_fps,
        sample.point_one_percent_low_fps,
        sample.p95_frametime_ms,
        sample.p99_frametime_ms,
        sample.frametime_variance_ms2,
    ];
    validate_values(&values)?;
    if sample.average_fps <= 0.0
        || sample.one_percent_low_fps <= 0.0
        || sample.point_one_percent_low_fps <= 0.0
        || sample.p95_frametime_ms <= 0.0
        || sample.p99_frametime_ms <= 0.0
        || sample.frametime_variance_ms2 < 0.0
    {
        return Err(AnalysisError::InvalidMeasurement);
    }
    Ok(())
}

fn nonnegative_percent_change(before: f64, after: f64) -> Result<f64, AnalysisError> {
    if before < 0.0 || after < 0.0 || !before.is_finite() || !after.is_finite() {
        return Err(AnalysisError::InvalidMeasurement);
    }
    if before == 0.0 {
        return if after == 0.0 {
            Ok(0.0)
        } else {
            Err(AnalysisError::InvalidMeasurement)
        };
    }
    percent_change(before, after)
}

fn paired_aa_noise_nonnegative(values: &[f64]) -> Result<f64, AnalysisError> {
    validate_values(values)?;
    let (pairs, remainder) = values.as_chunks::<2>();
    if !remainder.is_empty() || pairs.is_empty() {
        return Err(AnalysisError::InsufficientBlocks);
    }
    let deltas = pairs
        .iter()
        .map(|[before, after]| nonnegative_percent_change(*before, *after).map(f64::abs))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(median(&deltas))
}

fn bootstrap_paired_median(
    deltas: &[f64],
    resamples: usize,
    seed: u64,
) -> Result<BootstrapEstimate, AnalysisError> {
    if deltas.is_empty() || resamples < 1000 {
        return Err(AnalysisError::InsufficientBlocks);
    }
    validate_values(deltas)?;
    let mut state = if seed == 0 { 0x9e3779b97f4a7c15 } else { seed };
    let mut estimates = Vec::with_capacity(resamples);
    for _ in 0..resamples {
        let sample: Vec<_> = (0..deltas.len())
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                deltas[(state as usize) % deltas.len()]
            })
            .collect();
        estimates.push(median(&sample));
    }
    estimates.sort_by(f64::total_cmp);
    let percentile = |p: f64| {
        let index = ((estimates.len() as f64 * p).ceil() as usize)
            .saturating_sub(1)
            .min(estimates.len() - 1);
        estimates[index]
    };
    Ok(BootstrapEstimate {
        median: median(deltas),
        lower_95: percentile(0.025),
        upper_95: percentile(0.975),
    })
}

fn paired_aa_noise(values: &[f64]) -> Result<f64, AnalysisError> {
    validate_values(values)?;
    let (pairs, remainder) = values.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(AnalysisError::InsufficientBlocks);
    }
    let deltas = pairs
        .iter()
        .map(|[before, after]| percent_change(*before, *after).map(f64::abs))
        .collect::<Result<Vec<_>, _>>()?;
    if deltas.is_empty() {
        return Err(AnalysisError::InsufficientBlocks);
    }
    Ok(median(&deltas))
}

fn bootstrap_delta_median(
    baseline: &[f64],
    changed: &[f64],
    resamples: usize,
    seed: u64,
) -> Result<BootstrapEstimate, AnalysisError> {
    if baseline.is_empty() || changed.is_empty() || resamples == 0 {
        return Err(AnalysisError::InsufficientBlocks);
    }
    let mut state = if seed == 0 { 0x9e3779b97f4a7c15 } else { seed };
    let mut deltas = Vec::with_capacity(resamples);
    for _ in 0..resamples {
        let baseline_sample: Vec<_> = (0..baseline.len())
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                baseline[(state as usize) % baseline.len()]
            })
            .collect();
        let changed_sample: Vec<_> = (0..changed.len())
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                changed[(state as usize) % changed.len()]
            })
            .collect();
        let base = median(&baseline_sample);
        let next = median(&changed_sample);
        deltas.push(percent_change(base, next)?);
    }
    deltas.sort_by(f64::total_cmp);
    let percentile = |p: f64| {
        let index = ((deltas.len() as f64 * p).ceil() as usize)
            .saturating_sub(1)
            .min(deltas.len() - 1);
        deltas[index]
    };
    Ok(BootstrapEstimate {
        median: median(&deltas),
        lower_95: percentile(0.025),
        upper_95: percentile(0.975),
    })
}

pub fn evaluate_repeated_experiment(
    baseline: &[RepetitionResult],
    changed: &[RepetitionResult],
) -> Result<RepeatedExperimentResult, AnalysisError> {
    if baseline.len() < 3 || changed.len() < 3 {
        return Err(AnalysisError::InsufficientBlocks);
    }
    let baseline_average: Vec<_> = baseline.iter().map(|item| item.average_fps).collect();
    let changed_average: Vec<_> = changed.iter().map(|item| item.average_fps).collect();
    let baseline_low: Vec<_> = baseline
        .iter()
        .map(|item| item.one_percent_low_fps)
        .collect();
    let changed_low: Vec<_> = changed
        .iter()
        .map(|item| item.one_percent_low_fps)
        .collect();
    let baseline_p99: Vec<_> = baseline.iter().map(|item| item.p99_frametime_ms).collect();
    let changed_p99: Vec<_> = changed.iter().map(|item| item.p99_frametime_ms).collect();
    for values in [
        &baseline_average,
        &changed_average,
        &baseline_low,
        &changed_low,
        &baseline_p99,
        &changed_p99,
    ] {
        validate_values(values)?;
        if values.iter().any(|value| *value < 0.0) {
            return Err(AnalysisError::InvalidMeasurement);
        }
    }
    let baseline_median_average = median(&baseline_average);
    let changed_median_average = median(&changed_average);
    let baseline_median_low = median(&baseline_low);
    let changed_median_low = median(&changed_low);
    let baseline_median_p99 = median(&baseline_p99);
    let changed_median_p99 = median(&changed_p99);
    let average_delta = percent_change(baseline_median_average, changed_median_average)?;
    let low_delta = percent_change(baseline_median_low, changed_median_low)?;
    let p99_delta = percent_change(baseline_median_p99, changed_median_p99)?;

    let decision = if average_delta >= 1.0 && low_delta >= 0.5 && p99_delta <= 2.0 {
        ExperimentDecision::Keep
    } else if average_delta <= -2.0 || low_delta <= -2.0 || p99_delta >= 5.0 {
        ExperimentDecision::Rollback
    } else {
        ExperimentDecision::Inconclusive
    };
    Ok(RepeatedExperimentResult {
        decision,
        baseline_median_average_fps: baseline_median_average,
        changed_median_average_fps: changed_median_average,
        average_fps_delta_percent: average_delta,
        low_fps_delta_percent: low_delta,
        p99_frametime_delta_percent: p99_delta,
        baseline_repetitions: baseline.len(),
        changed_repetitions: changed.len(),
    })
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AnalysisError {
    #[error("at least two paired A/B blocks are required")]
    InsufficientBlocks,
    #[error("at least one bootstrap resample is required")]
    NoBootstrapResamples,
    #[error("measurement is empty, non-finite, or outside its valid range")]
    InvalidMeasurement,
    #[error("comparison must contain validated A/B benchmark blocks")]
    InvalidComparison,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_candidates_require_hardware_and_matching_evidence() {
        let context = AdaptiveHardwareContext {
            cpu_vendor: "GenuineIntel".to_owned(),
            logical_processors: 20,
            physical_cores: Some(14),
            memory_gib: 16,
            gpu_vendor: "NVIDIA".to_owned(),
            ac_power: Some(true),
        };
        let evidence = [ObservationEvidence {
            id: "cpu-1".to_owned(),
            bottleneck: Bottleneck::Cpu,
            source: "telemetry".to_owned(),
            observed_at_unix_ms: 100,
            description: "P/E scheduling contention observed".to_owned(),
        }];
        let candidates =
            adaptive_candidates(&context, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", &evidence);
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.id == "adaptive-power-plan-ac")
        );
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.id == "adaptive-intel-scheduling-investigation")
        );
        assert!(
            adaptive_candidates(
                &AdaptiveHardwareContext {
                    ac_power: Some(false),
                    ..context
                },
                "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c",
                &[],
            )
            .iter()
            .all(|candidate| candidate.id != "adaptive-power-plan-ac")
        );
    }

    fn paired_samples() -> (
        Vec<RepetitionResult>,
        Vec<RepetitionResult>,
        Vec<PairedRepetitionResult>,
    ) {
        let sample = |average_fps, low_fps, p95, p99, variance| RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: None,
            display_from_cpu: false,
            average_fps,
            one_percent_low_fps: low_fps,
            point_one_percent_low_fps: low_fps * 0.85,
            p95_frametime_ms: p95,
            p99_frametime_ms: p99,
            frametime_variance_ms2: variance,
        };
        let baseline = vec![
            sample(100.0, 70.0, 16.0, 20.0, 1.0),
            sample(100.0, 70.0, 16.0, 20.0, 1.0),
            sample(100.0, 70.0, 16.0, 20.0, 1.0),
        ];
        let aa = vec![
            sample(100.0, 70.0, 16.0, 20.0, 1.0),
            sample(100.1, 70.1, 16.01, 20.01, 1.01),
            sample(100.0, 70.0, 16.0, 20.0, 1.0),
            sample(99.9, 69.9, 15.99, 19.99, 0.99),
        ];
        let candidate = sample(105.0, 71.4, 16.0, 20.0, 1.0);
        let pairs = vec![
            PairedRepetitionResult {
                original: baseline[0],
                candidate,
                capture_order: PairedCaptureOrder::OriginalThenCandidate,
            },
            PairedRepetitionResult {
                original: baseline[1],
                candidate,
                capture_order: PairedCaptureOrder::CandidateThenOriginal,
            },
            PairedRepetitionResult {
                original: baseline[2],
                candidate,
                capture_order: PairedCaptureOrder::OriginalThenCandidate,
            },
        ];
        (baseline, aa, pairs)
    }

    #[test]
    fn input_regressions_and_lost_coverage_veto_a_faster_candidate() {
        let (baseline, mut aa, mut pairs) = paired_samples();
        let timing = |observations, p95_ms| {
            Some(InputTiming {
                observations,
                p95_ms,
            })
        };
        let evaluate = |aa: &[RepetitionResult], pairs: &[PairedRepetitionResult]| {
            evaluate_paired_statistical_experiment(&baseline, aa, pairs, 1000, 7).unwrap()
        };
        for r in &mut aa {
            r.input_timing = timing(80, 20.);
        }
        for p in &mut pairs {
            p.original.input_timing = timing(80, 20.);
            p.candidate.input_timing = timing(80, 24.);
            p.original.click_timing = timing(5, 15.);
        }
        let result = evaluate(&aa, &pairs);
        assert_eq!(result.decision, ExperimentDecision::Rollback);
        assert_eq!(result.click_guard, InputGuard::Insufficient);
        for p in &mut pairs {
            p.candidate.input_timing = timing(80, 20.);
        }
        assert_eq!(evaluate(&aa, &pairs).decision, ExperimentDecision::Keep);
        pairs[0].candidate.input_timing = timing(39, 20.);
        let result = evaluate(&aa, &pairs);
        assert_eq!(result.input_guard, InputGuard::Incomplete);
        assert_eq!(result.decision, ExperimentDecision::Inconclusive);
        pairs[0].candidate.input_timing = timing(80, 20.);
        for p in &mut pairs {
            p.original.click_timing = timing(60, 12.);
            p.candidate.click_timing = timing(60, 16.);
        }
        assert_eq!(
            evaluate(&aa, &pairs).decision,
            ExperimentDecision::Inconclusive
        );
        for p in &mut pairs {
            p.candidate = p.original;
            p.candidate.click_timing = timing(60, 9.);
        }
        assert_ne!(evaluate(&aa, &pairs).decision, ExperimentDecision::Keep);
    }

    #[test]
    fn latency_can_win_or_veto_fps() {
        let (mut baseline, mut aa, mut pairs) = paired_samples();
        for r in baseline.iter_mut().chain(&mut aa) {
            r.display_p95_ms = Some(20.0);
        }
        for p in &mut pairs {
            p.original.display_p95_ms = Some(20.0);
            p.candidate.display_p95_ms = Some(25.0);
        }
        let decide = |pairs: &[PairedRepetitionResult]| {
            evaluate_paired_statistical_experiment(&baseline, &aa, pairs, 2000, 7)
        };
        assert_ne!(decide(&pairs).unwrap().decision, ExperimentDecision::Keep);
        for p in &mut pairs {
            p.candidate = p.original;
            p.candidate.display_p95_ms = Some(17.0);
        }
        assert_eq!(decide(&pairs).unwrap().decision, ExperimentDecision::Keep);
        for p in &mut pairs {
            p.candidate.average_fps = 94.;
        }
        assert_ne!(decide(&pairs).unwrap().decision, ExperimentDecision::Keep);
        assert_eq!(
            evaluate_with_fps_budget(&baseline, &aa, &pairs, 2000, 7, 7.)
                .unwrap()
                .decision,
            ExperimentDecision::Keep
        );
        assert!(evaluate_with_fps_budget(&baseline, &aa, &pairs, 2000, 7, 11.).is_err());
        pairs[0].candidate.display_from_cpu = true;
        assert!(decide(&pairs).is_err());
        pairs[0].candidate.display_from_cpu = false;
        pairs[0].candidate.display_p95_ms = None;
        assert!(decide(&pairs).is_err());
    }

    #[test]
    fn paired_bootstrap_keeps_smoothness_metrics_as_hard_constraints() {
        let (baseline, aa, pairs) = paired_samples();
        let result = evaluate_paired_statistical_experiment(&baseline, &aa, &pairs, 2000, 7)
            .expect("balanced, valid A/B blocks should be evaluated");

        assert_eq!(result.decision, ExperimentDecision::Keep);
        assert!(result.average_fps_delta.lower_95 > 1.0);
        assert!(result.low_fps_delta.lower_95 > 0.5);
        assert!(result.p95_frametime_delta.upper_95 <= 2.0);
        assert!(result.p99_frametime_delta.upper_95 <= 2.0);
        assert!(result.frametime_variance_delta.upper_95 <= 5.0);
    }

    #[test]
    fn paired_bootstrap_rejects_a_large_p99_regression_even_with_more_average_fps() {
        let (baseline, aa, mut pairs) = paired_samples();
        for pair in &mut pairs {
            pair.candidate.average_fps = 112.0;
            pair.candidate.p99_frametime_ms = 22.0;
        }
        let result = evaluate_paired_statistical_experiment(&baseline, &aa, &pairs, 2000, 11)
            .expect("valid paired data should be evaluated");

        assert_eq!(result.decision, ExperimentDecision::Rollback);
        assert!(result.p99_frametime_delta.lower_95 > 5.0);
    }

    #[test]
    fn paired_bootstrap_refuses_unbalanced_capture_order() {
        let (baseline, aa, mut pairs) = paired_samples();
        pairs[1].capture_order = PairedCaptureOrder::OriginalThenCandidate;
        assert_eq!(
            evaluate_paired_statistical_experiment(&baseline, &aa, &pairs, 2000, 19),
            Err(AnalysisError::InvalidComparison)
        );
    }

    #[test]
    fn preflight_and_final_analysis_share_control_noise_limits() {
        let (baseline, mut aa, pairs) = paired_samples();
        let noise = ControlNoise::assess(&baseline, &aa).unwrap();
        assert!(noise.acceptable());
        assert_eq!(noise.input_percent, None);
        let report =
            evaluate_paired_statistical_experiment(&baseline, &aa, &pairs, 1000, 9).unwrap();
        assert_eq!(
            report.aa_noise_p99_frametime_percent,
            noise.p99_frametime_percent
        );
        for r in aa.iter_mut().skip(1).step_by(2) {
            r.p99_frametime_ms *= 1.1;
        }
        assert!(!ControlNoise::assess(&baseline, &aa).unwrap().acceptable());
        assert_ne!(
            evaluate_paired_statistical_experiment(&baseline, &aa, &pairs, 1000, 9)
                .unwrap()
                .decision,
            ExperimentDecision::Keep
        );
    }

    #[test]
    fn preflight_checks_display_origin_and_only_complete_input_controls() {
        let (mut baseline, mut aa, _) = paired_samples();
        assert!(ControlNoise::assess(&baseline, &aa[..3]).is_err());
        baseline[0].display_p95_ms = Some(6.);
        assert!(ControlNoise::assess(&baseline, &aa).is_err());
        for r in baseline.iter_mut().chain(&mut aa) {
            r.display_p95_ms = Some(6.);
        }
        aa[0].display_from_cpu = true;
        assert!(ControlNoise::assess(&baseline, &aa).is_err());
        aa[0].display_from_cpu = false;
        for (i, r) in aa.iter_mut().enumerate() {
            r.click_timing = Some(InputTiming {
                observations: 40,
                p95_ms: if i % 2 == 0 { 10. } else { 12. },
            });
        }
        let noise = ControlNoise::assess(&baseline, &aa).unwrap();
        assert!(!noise.acceptable());
        assert_eq!(noise.click_percent, Some(20.));
        aa[0].click_timing = None;
        assert!(ControlNoise::assess(&baseline, &aa).unwrap().acceptable());
    }

    #[test]
    fn paired_bootstrap_refuses_excessive_aa_noise() {
        let (baseline, mut aa, pairs) = paired_samples();
        aa[1].p99_frametime_ms = 23.0;
        let result = evaluate_paired_statistical_experiment(&baseline, &aa, &pairs, 2000, 23)
            .expect("finite calibration values should still produce an inconclusive decision");

        assert_eq!(result.decision, ExperimentDecision::Inconclusive);
        assert!(result.aa_noise_p99_frametime_percent > MAX_ACCEPTABLE_AA_P99_NOISE_PERCENT);
    }

    #[test]
    fn statistical_experiment_requires_aa_and_three_repetitions() {
        let sample = |average| RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: None,
            display_from_cpu: false,
            average_fps: average,
            one_percent_low_fps: 70.0,
            point_one_percent_low_fps: 60.0,
            p95_frametime_ms: 16.0,
            p99_frametime_ms: 20.0,
            frametime_variance_ms2: 1.0,
        };
        let baseline = [sample(100.0), sample(100.0), sample(100.0)];
        let aa = [sample(100.0), sample(99.5), sample(100.5), sample(100.0)];
        let changed = [sample(99.0), sample(99.5), sample(99.5)];
        let result = evaluate_statistical_experiment(&baseline, &aa, &changed, 1000, 42)
            .expect("three repetitions and A/A data should evaluate");
        assert!(matches!(
            result.decision,
            ExperimentDecision::Rollback | ExperimentDecision::Inconclusive
        ));
    }

    #[test]
    fn aa_noise_uses_absolute_pair_deltas_for_each_metric() {
        let sample = |average_fps, one_percent_low_fps, p99_frametime_ms| RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: None,
            display_from_cpu: false,
            average_fps,
            one_percent_low_fps,
            point_one_percent_low_fps: 60.0,
            p95_frametime_ms: 16.0,
            p99_frametime_ms,
            frametime_variance_ms2: 1.0,
        };
        let baseline = [
            sample(100.0, 70.0, 20.0),
            sample(100.0, 70.0, 20.0),
            sample(100.0, 70.0, 20.0),
        ];
        let aa = [
            sample(100.0, 70.0, 20.0),
            sample(110.0, 77.0, 22.0),
            sample(100.0, 70.0, 20.0),
            sample(90.0, 63.0, 18.0),
        ];
        let changed = [
            sample(101.0, 71.0, 19.9),
            sample(101.0, 71.0, 19.9),
            sample(101.0, 71.0, 19.9),
        ];
        let result = evaluate_statistical_experiment(&baseline, &aa, &changed, 1000, 42)
            .expect("valid repeated samples should be evaluated");
        assert!((result.aa_noise_average_fps_percent - 10.0).abs() < 0.001);
        assert!((result.aa_noise_low_fps_percent - 10.0).abs() < 0.001);
        assert!((result.aa_noise_p99_frametime_percent - 10.0).abs() < 0.001);
    }

    #[test]
    fn excessive_aa_frametime_noise_never_authorizes_a_candidate() {
        let sample = |average_fps, one_percent_low_fps, p99_frametime_ms| RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: None,
            display_from_cpu: false,
            average_fps,
            one_percent_low_fps,
            point_one_percent_low_fps: 60.0,
            p95_frametime_ms: 16.0,
            p99_frametime_ms,
            frametime_variance_ms2: 1.0,
        };
        let baseline = [
            sample(100.0, 70.0, 20.0),
            sample(100.0, 70.0, 20.0),
            sample(100.0, 70.0, 20.0),
        ];
        let aa = [
            sample(100.0, 70.0, 20.0),
            sample(100.0, 70.0, 22.0),
            sample(100.0, 70.0, 20.0),
            sample(100.0, 70.0, 18.0),
        ];
        let changed = [
            sample(105.0, 72.0, 20.8),
            sample(105.0, 72.0, 20.8),
            sample(105.0, 72.0, 20.8),
        ];

        let result = evaluate_statistical_experiment(&baseline, &aa, &changed, 2000, 19)
            .expect("valid measurements should produce a decision");

        assert_eq!(result.aa_noise_p99_frametime_percent, 10.0);
        assert_eq!(result.decision, ExperimentDecision::Inconclusive);
    }

    #[test]
    fn statistical_experiment_rejects_invalid_aa_measurements() {
        let sample = |average_fps| RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: None,
            display_from_cpu: false,
            average_fps,
            one_percent_low_fps: 70.0,
            point_one_percent_low_fps: 60.0,
            p95_frametime_ms: 16.0,
            p99_frametime_ms: 20.0,
            frametime_variance_ms2: 1.0,
        };
        let baseline = [sample(100.0), sample(100.0), sample(100.0)];
        let aa = [
            sample(100.0),
            sample(f64::NAN),
            sample(100.0),
            sample(100.0),
        ];
        let changed = [sample(101.0), sample(101.0), sample(101.0)];
        assert_eq!(
            evaluate_statistical_experiment(&baseline, &aa, &changed, 1000, 7),
            Err(AnalysisError::InvalidMeasurement)
        );
    }

    #[test]
    fn repeated_experiment_requires_three_samples_and_handles_inconclusive_results() {
        let sample = |average_fps| RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: None,
            display_from_cpu: false,
            average_fps,
            one_percent_low_fps: 70.0,
            point_one_percent_low_fps: 60.0,
            p95_frametime_ms: 16.0,
            p99_frametime_ms: 20.0,
            frametime_variance_ms2: 1.0,
        };
        let baseline = [sample(100.0), sample(101.0), sample(99.0)];
        let changed = [sample(100.2), sample(100.4), sample(99.8)];
        let result = evaluate_repeated_experiment(&baseline, &changed)
            .expect("three repetitions should be enough for a conservative result");
        assert_eq!(result.decision, ExperimentDecision::Inconclusive);
        assert_eq!(result.baseline_repetitions, 3);
        assert_eq!(result.changed_repetitions, 3);
        assert_eq!(
            evaluate_repeated_experiment(&baseline[..2], &changed),
            Err(AnalysisError::InsufficientBlocks)
        );
    }

    fn block(a: f64, b: f64) -> AbBlock {
        AbBlock {
            a: MetricObservation {
                frame_times_ms: vec![a, a],
                latency_ms: Some(vec![10.0, 10.0]),
            },
            b: MetricObservation {
                frame_times_ms: vec![b, b],
                latency_ms: Some(vec![10.0, 10.0]),
            },
        }
    }

    #[test]
    fn candidates_require_matching_observation_evidence() {
        assert!(generate_candidates(&[]).is_empty());
        assert!(
            generate_candidates(&[ObservationEvidence {
                id: String::new(),
                bottleneck: Bottleneck::Gpu,
                source: "telemetry".to_owned(),
                observed_at_unix_ms: 10,
                description: "GPU utilization observed".to_owned(),
            }])
            .is_empty()
        );
        let generated = generate_candidates(&[ObservationEvidence {
            id: "sample-1".to_owned(),
            bottleneck: Bottleneck::Gpu,
            source: "telemetry".to_owned(),
            observed_at_unix_ms: 10,
            description: "GPU utilization observed".to_owned(),
        }]);
        assert_eq!(generated.len(), 1);
        assert_eq!(generated[0].evidence_ids, ["sample-1"]);
        assert!(generated[0].requires_ab_measurement);
    }

    #[test]
    fn bootstrap_estimates_are_paired_reproducible_and_measurement_based() {
        let blocks = [block(10.0, 9.0), block(20.0, 18.0), block(40.0, 36.0)];
        let first = analyze_ab(&blocks, 500, 7).expect("measured blocks should analyze");
        let again = analyze_ab(&blocks, 500, 7).expect("same seed should reproduce");
        assert_eq!(first, again);
        assert!((first.frame_time_delta_percent.median + 10.0).abs() < 1e-10);
        assert!(first.frame_time_delta_percent.lower_95 <= -10.0);
        assert!(first.frame_time_delta_percent.upper_95 >= -10.0);
        assert_eq!(first.latency_delta_percent.unwrap().median, 0.0);
    }

    #[test]
    fn benchmark_comparison_analysis_uses_labeled_measured_conditions() {
        use winopt_benchmark::{BenchmarkBlock, FrameRecord, RawSample, SamplePeriod};

        let frame = |frame_time_ms| FrameRecord {
            timestamp_seconds: 1.0,
            frame_time_ms,
            dropped: false,
        };
        let block = |index, first, second, first_frame, second_frame| BenchmarkBlock {
            index,
            first_condition: first,
            second_condition: second,
            raw_samples: vec![
                RawSample {
                    period: SamplePeriod::First,
                    condition: first,
                    frame: frame(first_frame),
                },
                RawSample {
                    period: SamplePeriod::Second,
                    condition: second,
                    frame: frame(second_frame),
                },
            ],
        };
        let comparison = BlockComparison {
            design: ComparisonDesign::Ab,
            blocks: vec![
                block(0, Condition::A, Condition::B, 10.0, 9.0),
                block(1, Condition::B, Condition::A, 18.0, 20.0),
            ],
        };
        let result =
            analyze_comparison(&comparison, 200, 3).expect("validated A/B frames should analyze");
        assert_eq!(result.paired_blocks, 2);
        assert!((result.frame_time_delta_percent.median + 10.0).abs() < 1e-10);
        assert!(result.latency_delta_percent.is_none());

        let aa = BlockComparison {
            design: ComparisonDesign::Aa,
            blocks: vec![block(0, Condition::A, Condition::A, 10.0, 10.0)],
        };
        assert_eq!(
            analyze_comparison(&aa, 200, 3),
            Err(AnalysisError::InvalidComparison)
        );
    }

    #[test]
    fn insufficient_or_invalid_measurements_are_rejected() {
        assert_eq!(
            analyze_ab(&[block(10.0, 9.0)], 100, 1),
            Err(AnalysisError::InsufficientBlocks)
        );
        assert_eq!(
            analyze_ab(&[block(10.0, f64::NAN), block(10.0, 9.0)], 100, 1),
            Err(AnalysisError::InvalidMeasurement)
        );
    }

    #[test]
    fn smoothness_regressions_cannot_be_outweighed_by_average_fps_gain() {
        let delta = PerformanceDelta {
            average_fps_percent: 12.0,
            one_percent_low_fps_percent: -1.0,
            frame_time_p95_percent: Estimate {
                median: 0.5,
                lower_95: 0.0,
                upper_95: 1.0,
            },
            frame_time_p99_percent: Estimate {
                median: 2.2,
                lower_95: 1.8,
                upper_95: 2.5,
            },
            frame_time_variance_percent: Estimate {
                median: 4.0,
                lower_95: 3.0,
                upper_95: 6.0,
            },
            latency_p95_percent: None,
        };
        let result = score(ScoringMode::Competitive, delta, Guardrails::default())
            .expect("valid measurements should produce a guarded score");

        assert!(!result.eligible);
        assert!(result.vetoes.contains(&Veto::OnePercentLowRegression));
        assert!(result.vetoes.contains(&Veto::P99FrameTimeRegression));
        assert!(result.vetoes.contains(&Veto::FrameTimeVarianceRegression));
    }

    #[test]
    fn scoring_modes_and_regression_vetoes_are_applied() {
        let delta = PerformanceDelta {
            average_fps_percent: 5.0,
            one_percent_low_fps_percent: 8.0,
            frame_time_p95_percent: Estimate {
                median: 1.0,
                lower_95: 0.0,
                upper_95: 3.0,
            },
            frame_time_p99_percent: Estimate {
                median: 1.0,
                lower_95: 0.0,
                upper_95: 1.5,
            },
            frame_time_variance_percent: Estimate {
                median: 1.0,
                lower_95: 0.0,
                upper_95: 2.0,
            },
            latency_p95_percent: Some(Estimate {
                median: 0.5,
                lower_95: 0.0,
                upper_95: 2.5,
            }),
        };
        let competitive = score(ScoringMode::Competitive, delta, Guardrails::default())
            .expect("valid metrics should score");
        let balanced =
            score(ScoringMode::Balanced, delta, Guardrails::default()).expect("valid metrics");
        assert!(competitive.value > balanced.value);
        assert!(!competitive.eligible);
        assert!(competitive.vetoes.contains(&Veto::FrameTimeRegression));
        assert!(competitive.vetoes.contains(&Veto::LatencyRegression));
        let gpu_bound =
            score(ScoringMode::GpuBound, delta, Guardrails::default()).expect("valid metrics");
        let cpu_bound =
            score(ScoringMode::CpuBound, delta, Guardrails::default()).expect("valid metrics");
        assert_ne!(gpu_bound.value, cpu_bound.value);
    }
}
pub mod workload;
