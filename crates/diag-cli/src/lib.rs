pub mod cpu_sets;
pub mod device;
mod epp;
mod experiment;
mod focus;
mod game;
mod game_load;
mod pair;
mod priority;
pub use priority::valid_eco_masks;
mod quick;
mod target;

use anyhow::{Context, Result, bail};

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::{ProcessesToUpdate, System};
use winopt_benchmark::{FpsRecord, PresentMonCapture, PresentMonFormat};
use winopt_cpu::{CpuProbe, SysinfoCpuProbe};
use winopt_gpu::probe as probe_gpu;
use winopt_hardware::HardwareReport;
use winopt_knowledge::built_in_knowledge;
use winopt_memory::{MemoryProbe, SysinfoMemoryProbe};
use winopt_network::{NetworkProbe, SysinfoNetworkProbe};
use winopt_optimizer::{
    AdaptiveHardwareContext, AutomaticSafetyPolicy, OptimizationCandidate, assess_automatic,
};
use winopt_osinfo::OsReport;
use winopt_power::{get_state, set_active};
use winopt_profiles::{
    ProcessObservation, built_in_profiles, detect_performance_profiles, load_profile,
};
use winopt_recovery::detect_pending;
use winopt_registry::{RegistryData, RegistryProbeError, WindowsRegistry};
use winopt_rollback::TransactionIntent;
use winopt_storage::{BenchmarkSession, Storage};
use winopt_telemetry::sample;

static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn cancelled() -> bool {
    CANCELLED.load(std::sync::atomic::Ordering::Acquire)
}
fn cancel() {
    CANCELLED.store(true, std::sync::atomic::Ordering::Release);
}
/// Run once in a dedicated process, before window, tray or logging setup.
pub fn run(args: Vec<String>) -> Result<()> {
    if matches!(
        args.first().map(String::as_str),
        Some(
            "--automatic-run"
                | "--experiment-run"
                | "--capture-presentmon"
                | "--quick-check"
                | "--game-load"
                | "--cpu-sets"
                | "--background-trial"
                | "--cpu-epp-trial"
        )
    ) {
        ctrlc::set_handler(cancel)?;
        if args.iter().any(|a| a == "--cancel-on-eof") {
            std::thread::spawn(|| {
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                cancel();
            });
        }
    }
    let _writer = if args.iter().any(|a| a == "--approved")
        && matches!(
            args.first().map(String::as_str),
            Some(
                "--automatic-run"
                    | "--experiment-run"
                    | "--cpu-sets"
                    | "--background-trial"
                    | "--cpu-epp-trial"
                    | "--power-set"
                    | "--power-restore"
                    | "--registry-set"
                    | "--registry-restore"
                    | "--cancel-empty-intent"
                    | "--profile-apply"
            )
        ) {
        Some(winopt_recovery::writer::acquire()?)
    } else {
        None
    };
    match args.first().map(String::as_str) {
        Some("--help" | "-h") => print_help(),
        Some("--device-check") => {
            if args.len() != 1 {
                bail!("--device-check takes no arguments");
            }
            println!("{}", serde_json::to_string_pretty(&device::check()?)?);
            Ok(())
        }
        Some("--cpu-epp-trial") => epp::run(&args[1..]),
        Some("--cpu-sets") => cpu_sets::run(&args[1..]),
        Some("--background-trial") => priority::run(&args[1..]),
        Some("--game-load") => game_load::run(&args[1..]),
        Some("--quick-check") => quick::run(&args[1..]),
        Some("--benchmark") => benchmark_report(&args[1..]),
        Some("--compare-workload") => {
            let path = args.get(1).context("expected a workload JSON file")?;
            let metrics: Vec<winopt_optimizer::workload::Metric> =
                serde_json::from_reader(std::fs::File::open(path)?)?;
            let report = winopt_optimizer::workload::compare(&metrics)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Some("--capture-presentmon") => capture_presentmon(&args[1..]),
        Some("--cancel-empty-intent") => {
            if args.len() != 4 || args[3] != "--approved" {
                bail!("usage: WinOpt.exe --diag --cancel-empty-intent <file> <id> --approved");
            }
            Storage::cancel_empty_intent(&args[1], &args[2], unix_ms()?)?;
            println!("Empty intent cancelled. Windows settings unchanged.");
            Ok(())
        }
        Some("--restore-db") => restore_report(&args[1..]),
        Some("--power-status") => power_status(),
        Some("--power-set") => power_set(&args[1..]),
        Some("--power-restore") => power_restore(&args[1..]),
        Some("--registry-status") => registry_status(&args[1..]),
        Some("--registry-set") => registry_set(&args[1..]),
        Some("--registry-restore") => registry_restore(&args[1..]),
        Some("--counters") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&winopt_telemetry::counters::snapshot()?)?
            );
            Ok(())
        }
        Some("--compare-activity") if args.len() == 3 => {
            let read = |path: &str| -> Result<winopt_telemetry::activity::Activity> {
                let data = std::fs::read(path)?;
                serde_json::from_slice(data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&data))
                    .context("expected a current UTF-8 WinOpt --activity report")
            };
            let report = winopt_telemetry::activity::compare(&read(&args[1])?, &read(&args[2])?)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Some("--activity") if args.len() == 2 => {
            let report = winopt_telemetry::activity::observe(args[1].parse()?)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Some("--link-test") if (2..=3).contains(&args.len()) => {
            let report = winopt_network::link::measure(
                args[1].parse()?,
                args.get(2).map(|s| s.parse()).transpose()?.unwrap_or(12),
            )?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Some("--game-session") => game::run(&args[1..]),
        Some("--processes") => process_list(),
        Some("--candidates") => candidate_list(),
        Some("--experiment-run") => experiment::run(&args[1..]),
        Some("--presentmon-status") => presentmon_status(&args[1..]),
        Some("--automatic-status") => automatic_status(&args[1..]),
        Some("--automatic-run") => automatic_run(&args[1..]),
        Some("--knowledge") => knowledge_report(),
        Some("--profiles") => {
            println!("{}", serde_json::to_string_pretty(&built_in_profiles())?);
            Ok(())
        }
        Some("--profile-load") => profile_load(&args[1..]),
        Some("--profile-detect") => profile_detect(&args[1..]),
        Some("--profile-apply") => profile_apply(&args[1..]),
        Some("--json") => diagnostics_report(),
        Some(argument) => bail!("unknown argument: {argument}\n\n{}", usage()),
        None => diagnostics_text(),
    }
}

fn diagnostics_report() -> Result<()> {
    let cpu_inventory = match SysinfoCpuProbe.snapshot() {
        Ok(inventory) => serde_json::to_value(inventory)?,
        Err(error) => serde_json::json!({
            "status": "Unavailable",
            "reason": error.to_string(),
        }),
    };
    let memory_inventory = match SysinfoMemoryProbe.snapshot() {
        Ok(inventory) => serde_json::to_value(inventory)?,
        Err(error) => serde_json::json!({
            "status": "Unavailable",
            "reason": error.to_string(),
        }),
    };
    let network_inventory = match SysinfoNetworkProbe.snapshot() {
        Ok(inventory) => serde_json::to_value(inventory)?,
        Err(error) => serde_json::json!({
            "connections": [],
            "interfaces": [],
            "status": "Unavailable",
            "reason": error.to_string(),
        }),
    };
    let report = serde_json::json!({
        "read_only": true,
        "windows_settings_modified": false,
        "hardware": HardwareReport::detect(),
        "cpu_inventory": cpu_inventory,
        "memory_inventory": memory_inventory,
        "network_inventory": network_inventory,
        "os": OsReport::detect(),
        "telemetry": sample().context("failed to sample live CPU and memory telemetry")?,
        "gpu": probe_gpu(),
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn diagnostics_text() -> Result<()> {
    let hardware = HardwareReport::detect();
    let os = OsReport::detect();
    let telemetry = sample().context("failed to sample live CPU and memory telemetry")?;
    println!("WinOpt diagnostics (live, read-only)");
    println!(
        "CPU: {} ({} logical, {} physical; {:.1}% observed usage)",
        hardware.cpu.name,
        hardware.cpu.logical_processors,
        hardware
            .cpu
            .physical_cores
            .map_or_else(|| "unknown".to_owned(), |count| count.to_string()),
        telemetry.cpu.usage_percent
    );
    println!(
        "Memory: {} MiB installed; {} MiB available (observed)",
        telemetry.memory.total_bytes / (1024 * 1024),
        telemetry.memory.available_bytes / (1024 * 1024)
    );
    println!(
        "OS: {} {}",
        os.name,
        os.version.as_deref().unwrap_or("unknown")
    );
    println!("GPU: {:?}", probe_gpu());
    println!("No Windows settings are changed.");
    Ok(())
}

fn capture_presentmon(args: &[String]) -> Result<()> {
    let executable = option_value(args, "--executable")
        .context("usage: WinOpt.exe --diag --capture-presentmon --executable <PresentMon.exe> --output <capture.csv> [--process-name <game.exe>] [--process-id <pid>] [--timed <seconds>]")?;
    let output = option_value(args, "--output")
        .context("--capture-presentmon requires --output <capture.csv>")?;
    if option_text(args, "--process-name").is_some() && option_text(args, "--process-id").is_some()
    {
        bail!("choose either --process-name or --process-id");
    }
    let mut capture_args = vec!["--output_file".to_owned(), output.display().to_string()];
    if let Some(process_name) = option_text(args, "--process-name") {
        capture_args.push("--process_name".to_owned());
        capture_args.push(process_name);
    }
    if let Some(process_id) = option_text(args, "--process-id") {
        capture_args.push("--process_id".to_owned());
        capture_args.push(process_id);
    }
    if let Some(timed) = option_text(args, "--timed") {
        let seconds: u32 = timed
            .parse()
            .context("--timed requires a positive integer number of seconds")?;
        if seconds == 0 {
            bail!("--timed must be greater than zero");
        }
        capture_args.push("--timed".to_owned());
        capture_args.push(seconds.to_string());
        capture_args.push("--terminate_after_timed".to_owned());
    } else if args
        .iter()
        .any(|argument| argument == "--terminate-on-proc-exit")
    {
        capture_args.push("--terminate_on_proc_exit".to_owned());
    }

    let mut capture = PresentMonCapture::start(&executable, &output, &capture_args)?;
    capture.wait_until(cancelled)?;
    let pid = option_text(args, "--process-id")
        .map(|v| v.parse::<u32>())
        .transpose()?;
    let (frames, timings) =
        winopt_benchmark::read_timings_for(&output, PresentMonFormat::Csv, pid, None)
            .with_context(|| {
                format!(
                    "failed to parse real PresentMon CSV at {}",
                    output.display()
                )
            })?;
    let summary = FpsRecord::from_timed_frames(&frames, &timings)?;
    let session_database = option_value(args, "--session-db");
    let session_id = option_text(args, "--session-id");
    if let Some(database) = session_database {
        let session_id =
            session_id.unwrap_or_else(|| format!("benchmark-{}", unix_ms().unwrap_or_default()));
        let validity = serde_json::json!({
            "valid": true,
            "frame_count": frames.len(),
            "source": "PresentMon","timings":timings,
        });
        let active_power_plan = winopt_power::active_guid().ok();
        let mut storage = Storage::open(database)?;
        storage.record_benchmark_session(&BenchmarkSession {
            session_id,
            game_name: option_text(args, "--game-name"),
            executable_path: option_text(args, "--executable"),
            process_id: pid,
            capture_path: capture.output().display().to_string(),
            captured_at_unix_ms: unix_ms()?,
            duration_seconds: Some(summary.elapsed_seconds),
            resolution: None,
            active_power_plan,
            driver_version: None,
            summary: Some(serde_json::to_value(&summary)?),
            validity,
            capture_start_unix_ms: None,
            capture_end_unix_ms: None,
            median_fps: Some(summary.median_fps),
            p95_frametime_ms: Some(summary.p95_frametime_ms),
            p99_frametime_ms: Some(summary.p99_frametime_ms),
            frametime_variance_ms2: Some(summary.frametime_variance_ms2),
            cpu_timing_metrics: Some(
                serde_json::json!({"available": summary.cpu_timing_metrics_available}),
            ),
            gpu_timing_metrics: Some(
                serde_json::json!({"available": summary.gpu_timing_metrics_available}),
            ),
            configuration_snapshot: get_state()
                .ok()
                .and_then(|state| serde_json::to_value(state).ok()),
            experiment_decision: None,
        })?;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "capture_status": "completed","timings":timings,
            "etw_session": capture.session_name(),
            "presentmon_version": capture.version(),
            "presentmon_executable": capture.executable(),
            "output": capture.output(),
            "raw_frame_count": frames.len(),
            "summary": summary,
        }))?
    );
    Ok(())
}

fn benchmark_report(args: &[String]) -> Result<()> {
    let path = args.first().map(PathBuf::from).context(
        "usage: WinOpt.exe --diag --benchmark <PresentMon.csv|json> [--format csv|json]",
    )?;
    let mut format = None;
    let (mut pid, mut chain) = (None, None);
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--format" => {
                index += 1;
                let value = args.get(index).context("--format requires csv or json")?;
                format = Some(match value.as_str() {
                    "csv" => PresentMonFormat::Csv,
                    "json" => PresentMonFormat::Json,
                    other => bail!("unsupported PresentMon format: {other}"),
                });
            }
            "--process-id" if pid.is_none() => {
                index += 1;
                pid = Some(
                    args.get(index)
                        .context("missing process ID")?
                        .parse::<u32>()?,
                );
            }
            "--swap-chain" if chain.is_none() => {
                index += 1;
                chain = Some(
                    args.get(index)
                        .filter(|s| !s.starts_with("--"))
                        .context("missing swap chain address")?
                        .as_str(),
                );
            }
            "--session-db" | "--session-id" | "--game-name" | "--executable" => {
                index += 1;
                args.get(index)
                    .context("benchmark session option requires a value")?;
            }
            other => bail!("unknown benchmark option: {other}"),
        }
        index += 1;
    }

    let format = format.unwrap_or_else(|| match path.extension().and_then(|ext| ext.to_str()) {
        Some(extension) if extension.eq_ignore_ascii_case("json") => PresentMonFormat::Json,
        _ => PresentMonFormat::Csv,
    });
    let (frames, timings) = winopt_benchmark::read_timings_for(&path, format, pid, chain)
        .with_context(|| {
            format!(
                "failed to parse measured PresentMon data at {}",
                path.display()
            )
        })?;
    let summary = FpsRecord::from_timed_frames(&frames, &timings)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "source": path, "process_id":pid,
            "measurement_source": "PresentMon input","timings":timings,
            "summary": summary,
            "raw_frame_count": frames.len(),
        }))?
    );
    Ok(())
}

fn restore_report(args: &[String]) -> Result<()> {
    let path = args
        .first()
        .map(PathBuf::from)
        .context("usage: WinOpt.exe --diag --restore-db <existing-transaction-database>")?;
    if args.len() != 1 {
        bail!("--restore-db accepts exactly one database path");
    }
    let storage = Storage::open_read_only(&path)
        .with_context(|| format!("failed to open {} read-only", path.display()))?;
    let recovery = detect_pending(&storage)?;
    let history = storage.all_transactions()?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "read_only": true,
            "pending_transactions": recovery.pending_transactions,
            "closable_intents": recovery.closable_intents,
            "reviewable_restores": recovery.reviewable_restores,
            "blocked_by_newer": recovery.blocked_by_newer,
            "history": history,
        }))?
    );
    Ok(())
}

fn knowledge_report() -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&built_in_knowledge())?);
    Ok(())
}

fn presentmon_status(args: &[String]) -> Result<()> {
    let executable = option_value(args, "--executable").unwrap_or_else(|| {
        PathBuf::from(r"C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe")
    });
    let diagnostic = winopt_benchmark::diagnose_presentmon_elevation(&executable);
    let probe = winopt_benchmark::probe_presentmon(&executable);
    let incompatibility = match &probe {
        Ok(caps) => caps.check_timed_pid().err().map(|e| e.to_string()),
        Err(error) => Some(error.to_string()),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "presentmon": diagnostic.presentmon_path,
            "elevated": diagnostic.present_elevated,
            "elevation_required": !diagnostic.present_elevated,
            "timed_pid_supported": incompatibility.is_none(),
            "capabilities": probe.ok(),
            "exact_blocker": incompatibility.or(diagnostic.exact_blocker),
            "manual_launch": "Specify a trusted Intel PresentMon console executable with --executable, a new CSV with --output, and the game PID with --process-id.",
        }))?
    );
    Ok(())
}

fn process_list() -> Result<()> {
    let mut system = System::new().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing()
            .with_exe(sysinfo::UpdateKind::OnlyIfNotSet)
            .without_tasks(),
    );
    let mut processes: Vec<_> = system
        .processes()
        .values()
        .filter_map(|process| {
            process.exe().map(|path| {
                serde_json::json!({
                    "pid": process.pid().as_u32(),
                    "started_unix_s": process.start_time(),
                    "name": process.name().to_string_lossy(),
                    "executable": path.display().to_string(),
                    "status": process.status().to_string(),
                })
            })
        })
        .collect();
    processes.sort_by(|left, right| {
        left["name"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase()
            .cmp(&right["name"].as_str().unwrap_or_default().to_lowercase())
    });
    println!("{}", serde_json::to_string_pretty(&processes)?);
    Ok(())
}

fn automatic_hardware_context() -> Result<AdaptiveHardwareContext> {
    let hardware = HardwareReport::detect();
    const GIB: u64 = 1024 * 1024 * 1024;
    let memory_gib = hardware.memory.total_bytes.div_ceil(GIB);
    let ac_power = detect_ac_power_status();
    Ok(AdaptiveHardwareContext {
        cpu_vendor: hardware.cpu.vendor,
        logical_processors: hardware.cpu.logical_processors,
        physical_cores: hardware.cpu.physical_cores,
        memory_gib,
        gpu_vendor: match probe_gpu() {
            winopt_gpu::GpuProbeResult::Available(adapters) => {
                let mut vendors: Vec<_> = adapters
                    .iter()
                    .map(|gpu| format!("{:?}", gpu.vendor))
                    .collect();
                vendors.sort();
                vendors.dedup();
                vendors.join(", ")
            }
            _ => "Unknown".to_owned(),
        },
        ac_power,
    })
}

pub fn detect_ac_power_status() -> Option<bool> {
    #[cfg(windows)]
    {
        classify_supply(windows::System::Power::PowerManager::PowerSupplyStatus().ok()?)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn classify_supply(status: windows::System::Power::PowerSupplyStatus) -> Option<bool> {
    use windows::System::Power::PowerSupplyStatus;
    match status {
        PowerSupplyStatus::Adequate => Some(true),
        PowerSupplyStatus::NotPresent | PowerSupplyStatus::Inadequate => Some(false),
        _ => None,
    }
}

fn power_plan_candidates(
    state: &winopt_power::PowerPlanState,
    context: &AdaptiveHardwareContext,
) -> Vec<OptimizationCandidate> {
    let Some(active_guid) = state.active_guid.as_deref() else {
        return Vec::new();
    };
    let mut candidates: Vec<_> = state
        .plans
        .iter()
        .filter(|plan| !plan.guid.eq_ignore_ascii_case(active_guid))
        .map(|plan| {
            let mut candidate = winopt_optimizer::power_plan_candidate(active_guid);
            candidate.id = format!(
                "adaptive-power-plan-{}",
                plan.guid.replace('-', "").to_ascii_lowercase()
            );
            candidate.description = format!(
                "Measure installed Windows power plan '{}' against the currently active plan using repeated PresentMon A/B captures.",
                plan.name
            );
            candidate.proposed_value = plan.guid.clone();
            candidate.evidence = vec![
                format!(
                    "Installed power plan discovered by powercfg: {} ({})",
                    plan.name, plan.guid
                ),
                format!("AC power state: {:?}", context.ac_power),
                format!("CPU vendor: {}", context.cpu_vendor),
                format!("Logical processors: {}", context.logical_processors),
                format!("Memory: {} GiB", context.memory_gib),
                format!("GPU vendor: {}", context.gpu_vendor),
            ];
            candidate.expected_impact =
                "Unknown until repeated, counterbalanced measurements pass the smoothness guardrails."
                    .to_owned();
            candidate.possible_regressions = vec![
                "Higher power consumption or fan noise".to_owned(),
                "Lower sustained clocks or reduced 1% lows".to_owned(),
                "Workload-specific frame-time regressions".to_owned(),
            ];
            candidate.restart_required = false;
            candidate.rollback_supported = true;
            candidate
        })
        .collect();

    // powercfg enumeration order is not a tuning priority. Test Windows'
    // standard Balanced scheme first, then performance-oriented schemes,
    // followed by power-saving and custom schemes.
    candidates.sort_by_key(|candidate| {
        let rank = match candidate.proposed_value.to_ascii_lowercase().as_str() {
            winopt_power::BALANCED_GUID => 0_u8,
            "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c" => 1,
            "e9a42b02-d5df-448d-aa00-03f14749eb61" => 2,
            "a1841308-3541-4fab-bc81-f71556f20b4a" => 3,
            _ => 4,
        };
        (rank, candidate.proposed_value.to_ascii_lowercase())
    });
    candidates
}

fn automatic_policy_limit(policy: AutomaticSafetyPolicy) -> usize {
    match policy {
        AutomaticSafetyPolicy::Conservative => 1,
        AutomaticSafetyPolicy::LowRisk => 2,
        AutomaticSafetyPolicy::Balanced => 4,
    }
}

#[derive(Debug, Clone)]
struct AutomaticCandidateScore {
    gains: winopt_optimizer::SupportedGains,
    experiment_id: String,
    display_from_cpu: bool,
    input_coverage: [bool; 2],
    benefit: f64,
    display_upper: Option<f64>,
    guid: String,
    name: String,
    average_fps_lower_95: f64,
    one_percent_low_lower_95: f64,
    p95_frametime_upper_95: f64,
    p99_frametime_upper_95: f64,
    frametime_variance_upper_95: f64,
}

impl AutomaticCandidateScore {
    fn repeats_gain(&self, other: &Self) -> bool {
        self.guid.eq_ignore_ascii_case(&other.guid)
            && self.display_upper.is_some() == other.display_upper.is_some()
            && self.display_from_cpu == other.display_from_cpu
            && self.input_coverage == other.input_coverage
            && self.gains.overlaps(other.gains)
    }
}

fn verify_trial_restore(report: &serde_json::Value, original: &str) -> Result<()> {
    let rollback = &report["rollback"];
    if rollback["restored"] != true
        || rollback["verified"] != true
        || !rollback["observed_power_plan"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case(original))
    {
        bail!("candidate restore was not verified; inspect transaction history");
    }
    Ok(())
}

fn confirmed_score(
    first: &AutomaticCandidateScore,
    repeat: Option<AutomaticCandidateScore>,
) -> Option<AutomaticCandidateScore> {
    repeat.filter(|second| {
        !first.experiment_id.is_empty()
            && !second.experiment_id.is_empty()
            && first.experiment_id != second.experiment_id
            && first.repeats_gain(second)
    })
}

fn automatic_candidate_score(
    report: &serde_json::Value,
    guid: &str,
    name: &str,
) -> Option<AutomaticCandidateScore> {
    let decision = report.get("decision")?.get("decision")?.as_str()?;
    if decision != "Keep" {
        return None;
    }
    let statistics = report.get("decision")?.get("statistics")?;
    let gains: winopt_optimizer::SupportedGains =
        serde_json::from_value(statistics.get("supported_gains")?.clone()).ok()?;
    if !gains.any() {
        return None;
    }
    let mut input_coverage = [false; 2];
    for (flag, key) in input_coverage
        .iter_mut()
        .zip(["input_guard", "click_guard"])
    {
        let Some(value) = statistics.get(key) else {
            continue;
        };
        let guard = serde_json::from_value::<winopt_optimizer::InputGuard>(value.clone()).ok()?;
        if !guard.allows_keep() {
            return None;
        }
        *flag = matches!(guard, winopt_optimizer::InputGuard::Measured { .. });
    }
    let average_fps_lower_95 = statistics
        .get("average_fps_delta")?
        .get("lower_95")?
        .as_f64()?;
    let one_percent_low_lower_95 = statistics.get("low_fps_delta")?.get("lower_95")?.as_f64()?;
    let p95_frametime_upper_95 = statistics
        .get("p95_frametime_delta")?
        .get("upper_95")?
        .as_f64()?;
    let p99_frametime_upper_95 = statistics
        .get("p99_frametime_delta")?
        .get("upper_95")?
        .as_f64()?;
    let frametime_variance_upper_95 = statistics
        .get("frametime_variance_delta")?
        .get("upper_95")?
        .as_f64()?;

    let display_upper = statistics
        .get("display_p95_delta")
        .and_then(|v| v.get("upper_95"))
        .and_then(|v| v.as_f64());
    let display = display_upper.unwrap_or_default();
    let budget = statistics
        .get("allowed_fps_loss_percent")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0);
    if !(0.0..=10.0).contains(&budget) || (budget > 1.0 && (!gains.display || display >= -2.0)) {
        return None;
    }
    let benefit = average_fps_lower_95 + one_percent_low_lower_95
        - p95_frametime_upper_95
        - p99_frametime_upper_95
        - 2.0 * display;
    let values = [
        benefit,
        display,
        average_fps_lower_95,
        one_percent_low_lower_95,
        p95_frametime_upper_95,
        p99_frametime_upper_95,
        frametime_variance_upper_95,
    ];
    if values.iter().any(|value| !value.is_finite())
        || average_fps_lower_95 < -budget
        || one_percent_low_lower_95 < -1.0
        || display > 2.0
        || !(average_fps_lower_95 > 1.0 && one_percent_low_lower_95 > 0.5
            || display < -2.0
            || p99_frametime_upper_95 < -3.0
            || p95_frametime_upper_95 < -3.0)
        || p95_frametime_upper_95 > 2.0
        || p99_frametime_upper_95 > 2.0
        || frametime_variance_upper_95 > 5.0
    {
        return None;
    }

    Some(AutomaticCandidateScore {
        gains,
        experiment_id: report["experiment_id"].as_str().unwrap_or_default().into(),
        input_coverage,
        display_from_cpu: statistics["display_from_cpu"].as_bool().unwrap_or(false),
        benefit,
        display_upper,
        guid: guid.to_owned(),
        name: name.to_owned(),
        average_fps_lower_95,
        one_percent_low_lower_95,
        p95_frametime_upper_95,
        p99_frametime_upper_95,
        frametime_variance_upper_95,
    })
}

fn automatic_status(args: &[String]) -> Result<()> {
    let policy = match option_text(args, "--policy").as_deref() {
        Some("conservative") => AutomaticSafetyPolicy::Conservative,
        Some("low-risk") => AutomaticSafetyPolicy::LowRisk,
        Some("balanced") | None => AutomaticSafetyPolicy::Balanced,
        Some(other) => bail!(
            "unsupported automatic policy '{other}'; choose conservative, low-risk, or balanced"
        ),
    };
    let enabled = args.iter().any(|argument| argument == "--enabled");
    let context = automatic_hardware_context()?;
    let state = get_state().context("failed to inspect installed power plans")?;
    let candidates = power_plan_candidates(&state, &context);
    let assessment = assess_automatic(enabled, policy, &candidates, &[]);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "ac_power": context.ac_power,
            "active_power_plan": state.active_guid,
            "installed_power_plan_candidates": candidates,
            "assessment": assessment,
            "note": "The automatic benchmark mode requires verified AC power, PresentMon, and an explicitly approved workload."
        }))?
    );
    Ok(())
}

fn automatic_run(args: &[String]) -> Result<()> {
    if !args.iter().any(|argument| argument == "--enabled") {
        bail!("automatic optimization requires --enabled");
    }
    if !args.iter().any(|argument| argument == "--approved") {
        bail!("automatic optimization requires --approved");
    }

    let context = automatic_hardware_context()?;
    if context.ac_power != Some(true) {
        bail!(
            "automatic power-plan benchmarking requires verified AC power; connect the computer to AC and retry"
        );
    }

    let state = get_state().context("failed to inspect installed power plans")?;
    let original_guid = state
        .active_guid
        .clone()
        .context("powercfg did not report an active power plan")?;
    let original_name = state
        .plans
        .iter()
        .find(|plan| plan.guid.eq_ignore_ascii_case(&original_guid))
        .map(|plan| plan.name.clone())
        .unwrap_or_else(|| "Unknown".to_owned());
    let candidates = power_plan_candidates(&state, &context);
    if candidates.is_empty() {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "status": "no_candidate_power_plans",
                "original_power_plan": {"guid": original_guid, "name": original_name},
                "applied_settings": [],
                "reason": "No other installed Windows power plans are available to measure."
            }))?
        );
        return Ok(());
    }

    let policy = match option_text(args, "--policy").as_deref() {
        Some("conservative") => AutomaticSafetyPolicy::Conservative,
        Some("low-risk") => AutomaticSafetyPolicy::LowRisk,
        Some("balanced") | None => AutomaticSafetyPolicy::Balanced,
        Some(other) => bail!(
            "unsupported automatic policy '{other}'; choose conservative, low-risk, or balanced"
        ),
    };
    let policy_limit = automatic_policy_limit(policy);
    let requested_limit = option_text(args, "--max-candidates")
        .map(|value| {
            value
                .parse::<usize>()
                .context("--max-candidates must be an integer")
        })
        .transpose()?;
    if requested_limit.is_some_and(|limit| !(1..=8).contains(&limit)) {
        bail!("--max-candidates must be between 1 and 8");
    }
    let candidate_limit = requested_limit.unwrap_or(policy_limit).min(policy_limit);

    let presentmon = option_value(args, "--presentmon")
        .context("--automatic-run requires --presentmon <PresentMon.exe>")?;
    if !presentmon.is_file() {
        bail!(
            "PresentMon executable was not found: {}",
            presentmon.display()
        );
    }
    let process_name = option_text(args, "--process-name")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let process_id = option_text(args, "--process-id");
    if process_name.is_some() == process_id.is_some() {
        bail!("specify exactly one of --process-name or --process-id for automatic benchmarking");
    }
    if let Some(pid) = process_id.as_deref() {
        let parsed = pid
            .parse::<u32>()
            .context("--process-id must be a positive integer")?;
        if parsed == 0 {
            bail!("--process-id must be a positive integer");
        }
    }

    let mut pinned = if args.iter().any(|arg| arg == "--expect-game") {
        let pid = process_id
            .as_deref()
            .context("--expect-game requires --process-id")?
            .parse()?;
        let game = target::GameProcess::resolve(None, Some(pid))?;
        game.check_selection(args)?;
        Some(game)
    } else {
        None
    };

    let database =
        option_value(args, "--database").context("--automatic-run requires --database <file>")?;
    let capture_dir =
        option_value(args, "--capture-dir").unwrap_or_else(|| PathBuf::from("winopt-captures"));
    let lock = std::fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(format!("{}.session.lock", database.display()))?;
    lock.try_lock()
        .context("another session owns this database")?;
    if !Storage::open(&database)?.pending_transactions()?.is_empty() {
        bail!("inspect pending changes with --restore-db first");
    }
    let assessment = assess_automatic(true, policy, &candidates, &[]);
    let selected_candidates: Vec<_> = candidates
        .into_iter()
        .filter(|c| assessment.eligible_candidate_ids.contains(&c.id))
        .take(candidate_limit)
        .collect();
    let mut results = Vec::with_capacity(selected_candidates.len());
    let mut scores = Vec::new();

    let series = winopt_benchmark::TrialSeries::default();
    let measure = |guid: &str,
                   pinned: &mut Option<target::GameProcess>|
     -> Result<(Option<AutomaticCandidateScore>, serde_json::Value)> {
        if cancelled() {
            bail!("selection cancelled");
        }
        if !Storage::open_read_only(&database)?
            .pending_transactions()?
            .is_empty()
        {
            bail!("unresolved transaction before experiment; inspect --restore-db");
        }
        if !current_active_plan()?.eq_ignore_ascii_case(&original_guid) {
            bail!("active plan changed before candidate test");
        }
        let plan = state
            .plans
            .iter()
            .find(|plan| plan.guid.eq_ignore_ascii_case(guid))
            .context("candidate power plan disappeared from the captured power-plan inventory")?;
        let candidate_capture_dir = capture_dir
            .join("automatic")
            .join(plan.guid.replace('-', "").to_ascii_lowercase());

        let mut experiment_args = vec![
            "--require-ac".to_owned(),
            "--presentmon".to_owned(),
            presentmon.display().to_string(),
            "--candidate-power-plan".to_owned(),
            plan.guid.clone(),
            "--approved".to_owned(),
            "--database".to_owned(),
            database.display().to_string(),
            "--capture-dir".to_owned(),
            candidate_capture_dir.display().to_string(),
        ];
        if let Some(name) = &process_name {
            experiment_args.extend(["--process-name".to_owned(), name.clone()]);
        } else if let Some(pid) = &process_id {
            experiment_args.extend(["--process-id".to_owned(), pid.clone()]);
        }
        for option_name in [
            "--timed",
            "--repetitions",
            "--settle-seconds",
            "--max-fps-loss",
        ] {
            if let Some(value) = option_text(args, option_name) {
                experiment_args.extend([option_name.to_owned(), value]);
            }
        }

        match experiment::run_report(
            &experiment_args,
            pinned,
            experiment::TrialMode::Temporary,
            &series,
        ) {
            Ok(report) => {
                let decision = report
                    .get("decision")
                    .and_then(|value| value.get("decision"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("Unknown");
                let score = automatic_candidate_score(&report, &plan.guid, &plan.name);

                verify_trial_restore(&report, &original_guid)?;

                let active = winopt_power::active_guid().context(
                    "could not verify the power plan after an automatic candidate experiment",
                )?;
                if !active.eq_ignore_ascii_case(&original_guid) {
                    bail!(
                        "candidate '{}' did not return to the original power plan; observed {}. No further automatic changes will be made.",
                        plan.name,
                        active
                    );
                }
                if detect_ac_power_status() != Some(true) {
                    bail!(
                        "AC power was lost or could not be verified after testing '{}'; the original power plan is active, so the automatic sweep has stopped.",
                        plan.name
                    );
                }

                let result = serde_json::json!({
                    "candidate": {"name": plan.name, "guid": plan.guid},
                    "decision": decision,
                    "metrics": score.as_ref().map(|score| serde_json::json!({
                        "average_fps_lower_95_percent": score.average_fps_lower_95,
                        "one_percent_low_lower_95_percent": score.one_percent_low_lower_95,
                        "p95_frametime_upper_95_percent": score.p95_frametime_upper_95,
                        "p99_frametime_upper_95_percent": score.p99_frametime_upper_95,
                        "frametime_variance_upper_95_percent": score.frametime_variance_upper_95,
                    })),
                    "restored_to_original": true,
                    "experiment": report,
                });
                Ok((score, result))
            }
            Err(error) => {
                let active = winopt_power::active_guid()
                    .context("could not inspect the active power plan after an experiment error")?;
                if !active.eq_ignore_ascii_case(&original_guid) {
                    bail!(
                        "candidate experiment for '{}' failed ({error}) and the active plan is now {}; refusing to overwrite an independent or incompletely restored change",
                        plan.name,
                        active
                    );
                }
                bail!(
                    "candidate experiment for '{}' failed ({error}); the original plan is active, but the automatic sweep has stopped rather than moving to another candidate",
                    plan.name
                );
            }
        }
    };
    for candidate in &selected_candidates {
        let (score, result) = measure(&candidate.proposed_value, &mut pinned)?;
        if let Some(score) = score {
            scores.push(score);
        }
        results.push(result);
    }

    if detect_ac_power_status() != Some(true) {
        bail!(
            "AC power was lost or could not be verified after candidate testing; the original power plan remains active and no candidate will be applied"
        );
    }

    scores.sort_by(|left, right| {
        right
            .benefit
            .total_cmp(&left.benefit)
            .then_with(|| {
                right
                    .one_percent_low_lower_95
                    .total_cmp(&left.one_percent_low_lower_95)
            })
            .then_with(|| {
                left.p99_frametime_upper_95
                    .total_cmp(&right.p99_frametime_upper_95)
            })
    });
    // A fresh run includes its own baseline, A/A noise calibration and paired captures.
    // Always restore before deciding whether to persist a confirmed plan.
    let (selected, confirmation) = if let Some(first) = scores.first() {
        let (repeat, report) = measure(&first.guid, &mut pinned)?;
        (confirmed_score(first, repeat), Some(report))
    } else {
        (None, None)
    };

    let final_apply = if let Some(best) = &selected {
        if detect_ac_power_status() != Some(true) {
            bail!(
                "AC power was lost or could not be verified immediately before applying the measured winner"
            );
        }
        let active_before_apply = current_active_plan()?;
        if !active_before_apply.eq_ignore_ascii_case(&original_guid) {
            bail!(
                "active power plan changed independently to {}; the automatic winner will not be applied",
                active_before_apply
            );
        }
        let apply_args = vec![
            best.guid.clone(),
            "--approved".to_owned(),
            "--expected-current".to_owned(),
            original_guid.clone(),
            "--database".to_owned(),
            database.display().to_string(),
        ];
        if cancelled() {
            bail!("selection cancelled before final apply");
        }
        pinned
            .as_ref()
            .context("no verified game process")?
            .verify()?;
        Some(power_set_report(&apply_args)?)
    } else {
        None
    };

    let final_active = winopt_power::active_guid()
        .context("could not verify final active power plan after automatic selection")?;
    if let Some(best) = &selected {
        if !final_active.eq_ignore_ascii_case(&best.guid) {
            bail!(
                "best measured candidate was not left active; expected {}, observed {}",
                best.guid,
                final_active
            );
        }
    } else if !final_active.eq_ignore_ascii_case(&original_guid) {
        bail!(
            "no candidate passed the smoothness guardrails, but the original plan was not active: {}",
            final_active
        );
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "status": if selected.is_some() { "best_candidate_applied" } else if confirmation.is_some() { "winner_not_confirmed" } else { "no_candidate_passed_guardrails" },
            "confirmation":confirmation,
            "policy": format!("{policy:?}"),
            "ac_power_verified": context.ac_power,
            "original_power_plan": {"guid": original_guid, "name": original_name},
            "candidate_limit": candidate_limit,
            "tested_candidates": results,
            "selected_candidate": selected.as_ref().map(|best| serde_json::json!({
                "name": best.name,"benefit":best.benefit,"display_p95_upper_95_percent":best.display_upper,
                "input_p95_checked":best.input_coverage[0],"click_p95_checked":best.input_coverage[1],
                "guid": best.guid,
                "average_fps_lower_95_percent": best.average_fps_lower_95,
                "one_percent_low_lower_95_percent": best.one_percent_low_lower_95,
                "p95_frametime_upper_95_percent": best.p95_frametime_upper_95,
                "p99_frametime_upper_95_percent": best.p99_frametime_upper_95,
                "frametime_variance_upper_95_percent": best.frametime_variance_upper_95,
            })),
            "final_power_plan": {"guid": final_active},
            "apply_transaction": final_apply,
            "assessment": assessment,
            "selection_rule": "Rank guarded improvements by FPS + low - P95 - P99 - 2 * display P95 using conservative percentage bounds. Missing display timing is unscored. Apply only if a fresh experiment reproduces a gain on the same metric. Selected metrics come from confirmation."
        }))?
    );
    Ok(())
}

fn candidate_list() -> Result<()> {
    let context = automatic_hardware_context()?;
    let state = get_state().context("failed to inspect installed power plans")?;
    let candidates = power_plan_candidates(&state, &context);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "ac_power": context.ac_power,
            "active_power_plan": state.active_guid,
            "candidates": candidates,
        }))?
    );
    Ok(())
}

fn registry_status(args: &[String]) -> Result<()> {
    let hive = args
        .first()
        .context("usage: WinOpt.exe --diag --registry-status <HKCU|HKLM|HKCR|HKU> <key> <value>")?;
    let key = args
        .get(1)
        .context("registry-status requires a registry key")?;
    let value_name = args
        .get(2)
        .context("registry-status requires a value name")?;
    let state = WindowsRegistry
        .inspect(hive, key, value_name)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    println!("{}", serde_json::to_string_pretty(&state)?);
    Ok(())
}

fn registry_set(args: &[String]) -> Result<()> {
    let hive = args
        .first()
        .context("usage: WinOpt.exe --diag --registry-set <hive> <key> <value> <kind> <value> --approved --database <file>")?;
    let key = args.get(1).context("registry-set requires a key")?;
    let value_name = args.get(2).context("registry-set requires a value name")?;
    let kind = args.get(3).context("registry-set requires a kind")?;
    let value_text = args
        .get(4)
        .context("registry-set requires a proposed value")?;
    if !args.iter().any(|argument| argument == "--approved") {
        bail!("registry changes require --approved");
    }
    let database = option_value(args, "--database")
        .context("--registry-set requires --database <database>")?;
    let proposed = parse_registry_data(kind, value_text)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let registry = WindowsRegistry;
    let original = registry
        .inspect(hive, key, value_name)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;

    let now = unix_ms()?;
    let transaction_id = format!("registry-{now}");
    let mut storage = Storage::open(&database)
        .with_context(|| format!("failed to open transaction database {}", database.display()))?;
    let intent = TransactionIntent {
        transaction_id: transaction_id.clone(),
        description: format!(
            "Set {}\\{}\\{} from {:?} to {:?}",
            hive, key, value_name, original.value, proposed
        ),
        created_at_unix_ms: now,
    };
    let verified =
        winopt_recovery::restore::apply_registry(&mut storage, &intent, &original, &proposed)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "changed": true,
            "transaction_id": transaction_id,
            "database": database,
            "original": original,
            "proposed": proposed,
            "verified": verified,
        }))?
    );
    Ok(())
}

fn registry_restore(args: &[String]) -> Result<()> {
    let transaction_id = args.first().context(
        "usage: WinOpt.exe --diag --registry-restore <transaction-id> --approved --database <file>",
    )?;
    if !args.iter().any(|argument| argument == "--approved") {
        bail!("registry restoration requires --approved");
    }
    let database = option_value(args, "--database")
        .context("--registry-restore requires --database <database>")?;
    let mut storage = Storage::open_for_restore(&database)?;
    let restored =
        winopt_recovery::restore::restore_saved(&mut storage, transaction_id, false, unix_ms()?)?;
    let original = &restored;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "restored": true,
            "transaction_id": transaction_id,
            "original": original,
            "verified": restored,
        }))?
    );
    Ok(())
}

fn parse_registry_data(kind: &str, value: &str) -> Result<RegistryData, RegistryProbeError> {
    match kind.to_ascii_lowercase().as_str() {
        "dword" => value
            .parse::<u32>()
            .map(RegistryData::U32)
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string())),
        "qword" => value
            .parse::<u64>()
            .map(RegistryData::U64)
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string())),
        "sz" | "string" => Ok(RegistryData::String(value.to_owned())),
        "expand_sz" | "expandstring" => Ok(RegistryData::ExpandString(value.to_owned())),
        "binary" => {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(value)
                .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
            Ok(RegistryData::Binary(bytes))
        }
        _ => Err(RegistryProbeError::Unsupported(format!(
            "unsupported registry kind: {kind}"
        ))),
    }
}

fn profile_load(args: &[String]) -> Result<()> {
    let path = args
        .first()
        .context("usage: WinOpt.exe --diag --profile-load <profile.json>")?;
    let profile = load_profile(path)?;
    println!("{}", serde_json::to_string_pretty(&profile)?);
    Ok(())
}

fn profile_detect(args: &[String]) -> Result<()> {
    let directory = args
        .first()
        .context("usage: WinOpt.exe --diag --profile-detect <profile-directory>")?;
    let directory = PathBuf::from(directory);
    if !directory.is_dir() {
        bail!("profile directory does not exist: {}", directory.display());
    }

    let mut profile_paths = std::fs::read_dir(&directory)
        .with_context(|| format!("could not read profile directory {}", directory.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    profile_paths.retain(|path| {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    });
    profile_paths.sort();

    let mut loaded_profiles = Vec::new();
    let mut rejected_profiles = Vec::new();
    for path in profile_paths {
        match load_profile(&path) {
            Ok(profile) => loaded_profiles.push(profile),
            Err(error) => rejected_profiles.push(serde_json::json!({
                "path": path.display().to_string(),
                "error": error.to_string(),
            })),
        }
    }

    let mut system = System::new().context("failed to initialize process inventory")?;
    system.refresh_processes(ProcessesToUpdate::All, true);
    let observed_at = unix_ms()?;
    let observations: Vec<_> = system
        .processes()
        .values()
        .filter_map(|process| {
            process.exe().map(|path| ProcessObservation {
                process_id: process.pid().as_u32(),
                executable_path: path.display().to_string(),
                observed_at_unix_ms: observed_at,
            })
        })
        .collect();
    let detected = detect_performance_profiles(&observations, &loaded_profiles);

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "read_only": true,
            "settings_modified": false,
            "profile_directory": directory.display().to_string(),
            "loaded_profile_count": loaded_profiles.len(),
            "rejected_profiles": rejected_profiles,
            "detected": detected,
            "apply_requires_explicit_approval": true,
        }))?
    );
    Ok(())
}

fn profile_apply(args: &[String]) -> Result<()> {
    let path = args.first().context(
        "usage: WinOpt.exe --diag --profile-apply <profile.json> --approved --database <file>",
    )?;
    let profile = load_profile(path)?;
    if !args.iter().any(|argument| argument == "--approved") {
        bail!("profile application requires --approved");
    }
    let database = option_value(args, "--database")
        .context("--profile-apply requires --database <database>")?;
    if let Some(power_guid) = profile.power_plan_guid {
        return power_set(&[
            power_guid,
            "--approved".to_owned(),
            "--database".to_owned(),
            database.display().to_string(),
        ]);
    }
    bail!(
        "profile '{}' has no implemented reversible operations",
        profile.name
    )
}

fn power_status() -> Result<()> {
    let state = get_state().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    println!("{}", serde_json::to_string_pretty(&state)?);
    Ok(())
}

fn power_set(args: &[String]) -> Result<()> {
    let report = power_set_report(args)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn power_set_report(args: &[String]) -> Result<serde_json::Value> {
    change_plan(args, false)
}
fn change_plan(args: &[String], temporary: bool) -> Result<serde_json::Value> {
    let target = args.first().context(
        "usage: WinOpt.exe --diag --power-set <balanced|GUID> --approved --database <file>",
    )?;
    let target = winopt_power::resolve_target(target);
    let approved = args.iter().any(|argument| argument == "--approved");
    let expected_current = option_text(args, "--expected-current");
    let database = option_value(args, "--database")
        .context("--power-set requires --database <existing-or-new-database>")?;
    if !approved {
        bail!("power plan changes require --approved");
    }

    let state = get_state().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if state
        .plans
        .iter()
        .all(|plan| !plan.guid.eq_ignore_ascii_case(target))
    {
        bail!("target power plan GUID is not available");
    }
    let original = state
        .active_guid
        .context("powercfg did not report an active power plan")?;
    if let Some(expected) = expected_current.as_deref()
        && !original.eq_ignore_ascii_case(expected)
    {
        bail!(
            "active power plan changed before the approved operation; expected {}, observed {}. No setting was changed.",
            expected,
            original
        );
    }
    if original.eq_ignore_ascii_case(target) {
        return Ok(serde_json::json!({
            "changed": false,
            "active_guid": original,
            "reason": "target plan is already active",
        }));
    }

    let now = unix_ms()?;
    let transaction_id = format!("power-{now}");
    let mut storage = Storage::open(&database)
        .with_context(|| format!("failed to open transaction database {}", database.display()))?;
    let intent = TransactionIntent {
        transaction_id: transaction_id.clone(),
        description: format!("Set active power plan to {target}; original was {original}"),
        created_at_unix_ms: now,
    };
    let original_value = serde_json::json!(original);
    let proposed_value = serde_json::json!(target);
    storage.create_change(
        &intent,
        "power.active_scheme",
        &original_value,
        &proposed_value,
    )?;

    // Re-check immediately before the OS write, after the transaction snapshot.
    let before_apply = match current_active_plan() {
        Ok(plan) => plan,
        Err(error) => {
            storage.cancel_before_write(&transaction_id, unix_ms()?)?;
            return Err(error);
        }
    };
    if !before_apply.eq_ignore_ascii_case(&original) {
        storage.cancel_before_write(&transaction_id, unix_ms()?)?;
        bail!(
            "active power plan changed while preparing the transaction; expected {}, observed {}. WinOpt did not overwrite the new choice.",
            original,
            before_apply
        );
    }

    match set_active(target) {
        Ok(()) => {
            let verified = winopt_power::active_guid().ok();
            if verified
                .as_deref()
                .map(|guid| guid.eq_ignore_ascii_case(target))
                != Some(true)
            {
                rollback_power_plan(
                    &mut storage,
                    &transaction_id,
                    &original_value,
                    &proposed_value,
                )?;
                bail!("power plan verification failed; original plan was restored");
            }
            let applied_value = serde_json::json!(target);
            let persistence_result = (|| -> Result<()> {
                storage.record_setting_operation(
                    &transaction_id,
                    winopt_storage::SettingOperationInput {
                        setting_id: "power.active_scheme",
                        original_value: &original_value,
                        proposed_value: &proposed_value,
                        applied_value: Some(&applied_value),
                        status: "applied_verified",
                        recorded_at_unix_ms: unix_ms()?,
                    },
                )?;

                let immediately_before_commit = current_active_plan()?;
                if !immediately_before_commit.eq_ignore_ascii_case(target) {
                    bail!(
                        "active power plan changed before commit to {}; the concurrent change was not overwritten",
                        immediately_before_commit
                    );
                }
                storage.mark_verified(&transaction_id, unix_ms()?)?;
                if !temporary {
                    storage.commit(&transaction_id, unix_ms()?)?;
                }
                Ok(())
            })();

            if let Err(error) = persistence_result {
                let rollback = rollback_power_plan(
                    &mut storage,
                    &transaction_id,
                    &original_value,
                    &proposed_value,
                );
                return match rollback {
                    Ok(()) => Err(error).context(
                        "power plan was applied but its verified commit could not be persisted; original state was restored",
                    ),
                    Err(rollback_error) => Err(anyhow::anyhow!(
                        "power-plan commit failed: {error}; guarded rollback also failed: {rollback_error}"
                    )),
                };
            }
            Ok(serde_json::json!({
                "changed": true,
                "transaction_id": transaction_id,
                "database": database,
                "original_guid": original,
                "active_guid": target,
                "verified": true,
            }))
        }
        Err(error) => {
            // A failed command may still have switched plans. Never let a
            // logging error prevent compensation using the saved original.
            rollback_power_plan(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
            )?;
            Err(anyhow::anyhow!("failed to set power plan: {error}"))
        }
    }
}

fn power_restore(args: &[String]) -> Result<()> {
    let report = power_restore_report(args)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn power_restore_report(args: &[String]) -> Result<serde_json::Value> {
    let transaction_id = args.first().context(
        "usage: WinOpt.exe --diag --power-restore <transaction-id> --approved --database <file>",
    )?;
    let approved = args.iter().any(|argument| argument == "--approved");
    let database = option_value(args, "--database")
        .context("--power-restore requires --database <database>")?;
    if !approved {
        bail!("power plan restoration requires --approved");
    }
    let mut storage = Storage::open_for_restore(&database)
        .with_context(|| format!("failed to open transaction database {}", database.display()))?;
    let final_active =
        winopt_recovery::restore::restore_saved(&mut storage, transaction_id, true, unix_ms()?)?;
    Ok(serde_json::json!({
        "restored": true,
        "transaction_id": transaction_id,
        "active_guid": final_active.as_str(),
        "restored_ac_epp":final_active.as_u64(),
    }))
}

fn option_text(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find_map(|window| {
        if window[0] == name {
            Some(window[1].clone())
        } else {
            None
        }
    })
}

fn option_value(args: &[String], name: &str) -> Option<PathBuf> {
    args.windows(2).find_map(|window| {
        if window[0] == name {
            Some(PathBuf::from(&window[1]))
        } else {
            None
        }
    })
}

fn rollback_power_plan(
    storage: &mut Storage,
    transaction_id: &str,
    original_value: &serde_json::Value,
    proposed_value: &serde_json::Value,
) -> Result<()> {
    winopt_recovery::restore::compensate_power(
        storage,
        transaction_id,
        original_value,
        proposed_value,
        unix_ms().unwrap_or_default(),
    )?;
    Ok(())
}

fn current_active_plan() -> Result<String> {
    winopt_power::active_guid().context("failed to inspect active Windows power plan")
}

fn unix_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before the Unix epoch")?
        .as_millis()
        .try_into()
        .context("Unix timestamp is out of range")
}

fn print_help() -> Result<()> {
    println!("{}", usage());
    Ok(())
}

fn usage() -> &'static str {
    "WinOpt commands:
  WinOpt.exe --diag                       Print live CPU, memory, hardware and OS information
  WinOpt.exe --diag --json                Print live diagnostics as JSON
  WinOpt.exe --diag --game-load --process-id <pid> [--gpu] [--expect-game <start-unix-s> <name>] [--timed <2..120>]
  WinOpt.exe --diag --quick-check --presentmon <PresentMon.exe> --process-id <pid> [--expect-game <start-unix-s> <name>] [--capture-dir <dir>] [--timed <10..120>]
  WinOpt.exe --diag --benchmark <file> [--process-id <pid>] [--swap-chain <address>]
  WinOpt.exe --diag --capture-presentmon --executable <PresentMon.exe> --output <capture.csv>
                                    [--process-name <game.exe>|--process-id <pid>] [--timed <seconds>]
  WinOpt.exe --diag --compare-workload <file.json>  Compare paired metrics (read-only)
  WinOpt.exe --diag --cancel-empty-intent <file> <id> --approved   Close an empty intent only
  WinOpt.exe --diag --restore-db <file>   Inspect pending records in an existing database
  WinOpt.exe --diag --power-status        List Windows power plans and the active plan
  WinOpt.exe --diag --cpu-epp-trial <0..100> [--hybrid-p-cap <0..100>] [--seconds 60 | --until-stopped --cancel-on-eof] [--until-exit <pid> <start-unix-s> <name> [--measure-presentmon <exe>]] [--expected-ac <0..100> [--expected-ac1 <0..100>] --approved --database <file>]
  WinOpt.exe --diag --cpu-epp-trial <0..100> [--hybrid-p-cap <0..100>] --study --until-exit <pid> <start-unix-s> <name> --measure-presentmon <exe>
                                    [--max-fps-loss <0..10>] [--expected-ac <0..100> [--expected-ac1 <0..100>] --approved --database <file>]
  WinOpt.exe --diag --power-set <balanced|GUID> --approved --database <file>
                                    Apply an existing power plan and persist a reversible transaction
  WinOpt.exe --diag --power-restore <transaction-id> --approved --database <file>
                                    Restore the original power plan from a transaction
  WinOpt.exe --diag --profiles             List built-in optimization profile definitions
  WinOpt.exe --diag --profile-load <file>  Import and inspect a JSON profile
  WinOpt.exe --diag --counters             Windows DPC, paging, disk queues and per-process GPU memory
  WinOpt.exe --diag --compare-activity <idle.json> <game.json>  Compare activity windows on one PC
  WinOpt.exe --diag --activity <seconds>   CPU, memory and process I/O over 2..600 seconds
  WinOpt.exe --diag --link-test <IPv4> [count]  ICMP RTT, variation and unanswered probes
  WinOpt.exe --diag --background-trial <game-pid> <background-pid> <background.exe> --while-focused [--adaptive-cpu [--cpu-pressure] [--eco-qos]] [--also-job <pid> <start> <exe>] --expect-starts <game-start> <job-start> --cancel-on-eof [--approved --expect-created <times> [--expect-eco <masks>]]
  WinOpt.exe --diag --background-trial <game-pid> <background-pid> <background.exe> [--seconds 60] [--measure-presentmon <exe>] [--approved]
                                    Preview or temporarily lower a supported background job to BelowNormal
  WinOpt.exe --diag --game-session <profile.json> [--watch] [--interval 15] [--approved --database <file>]
  WinOpt.exe --diag --profile-detect <dir> Detect exact executable-path matches (read-only)
  WinOpt.exe --diag --profile-apply <file> --approved --database <file>
  WinOpt.exe --diag --device-check         Read-only power, battery, CPU and RAM check
  WinOpt.exe --diag --processes            List running executable processes
  WinOpt.exe --diag --candidates           List discovered reversible optimization candidates
  WinOpt.exe --diag --presentmon-status [--executable <PresentMon.exe>]
  WinOpt.exe --diag --knowledge           List public optimization knowledge entries
  WinOpt.exe --diag --automatic-status [--enabled] [--policy conservative|low-risk|balanced]
  WinOpt.exe --diag --automatic-run --enabled --approved --presentmon <PresentMon.exe>
                                    (--process-name <game.exe>|--process-id <pid>)
                                    --database <file> [--policy conservative|low-risk|balanced]
                                    [--max-fps-loss <0..10>] [--max-candidates <1..8>] [--timed <seconds>]
                                    [--repetitions <3..10>] [--settle-seconds <1..120>]
                                    [--capture-dir <directory>]
  WinOpt.exe --diag --experiment-run --presentmon <PresentMon.exe> (--process-name <game.exe>|--process-id <pid>)
                                    --candidate-power-plan <balanced|GUID> [--timed <seconds>] [--repetitions <3..10>]
                                    [--settle-seconds <1..120>] [--capture-dir <directory>]
                                    --approved [--database <file>]
  WinOpt.exe --diag --registry-status <HKCU|HKLM|HKCR|HKU> <key> <value>
  WinOpt.exe --diag --registry-set <hive> <key> <value> <dword|qword|sz|expand_sz|binary> <value>
                                      --approved --database <file>
  WinOpt.exe --diag --registry-restore <transaction-id> --approved --database <file>
  WinOpt.exe --diag --help                Show this help

Power-plan commands change Windows state only with --approved; diagnostics remain read-only."
}

#[cfg(test)]
mod automatic_tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn unknown_supply_never_authorizes_changes() {
        use windows::System::Power::PowerSupplyStatus;
        assert_eq!(classify_supply(PowerSupplyStatus(99)), None);
        assert_eq!(classify_supply(PowerSupplyStatus::Adequate), Some(true));
        assert_eq!(classify_supply(PowerSupplyStatus::Inadequate), Some(false));
        assert_eq!(classify_supply(PowerSupplyStatus::NotPresent), Some(false));
    }

    #[test]
    fn candidate_limit_is_capped_by_the_selected_safety_policy() {
        assert_eq!(
            automatic_policy_limit(AutomaticSafetyPolicy::Conservative),
            1
        );
        assert_eq!(automatic_policy_limit(AutomaticSafetyPolicy::LowRisk), 2);
        assert_eq!(automatic_policy_limit(AutomaticSafetyPolicy::Balanced), 4);
    }

    #[test]
    fn automatic_selection_requires_every_smoothness_metric_to_pass() {
        let report = serde_json::json!({
            "decision": {
                "decision": "Keep",
                "statistics": {
                    "supported_gains": {"fps":true,"display":false,"p95":false,"p99":false},
                    "average_fps_delta": {"lower_95": 1.4},
                    "low_fps_delta": {"lower_95": 0.8},
                    "p95_frametime_delta": {"upper_95": 1.2},
                    "p99_frametime_delta": {"upper_95": 1.8},
                    "frametime_variance_delta": {"upper_95": 4.0}
                }
            }
        });
        assert!(automatic_candidate_score(&report, "guid", "Balanced").is_some());

        let mut incomplete = report.clone();
        incomplete["decision"]["statistics"]["click_guard"] =
            serde_json::json!({"status":"incomplete"});
        assert!(automatic_candidate_score(&incomplete, "guid", "Balanced").is_none());
        let mut regression = report.clone();
        regression["decision"]["statistics"]["p99_frametime_delta"]["upper_95"] =
            serde_json::json!(2.1);
        assert!(automatic_candidate_score(&regression, "guid", "Balanced").is_none());
    }

    #[test]
    fn temporary_trial_requires_verified_restore_to_original() {
        let mut report = serde_json::json!({"rollback":{"restored":true,"verified":true,"observed_power_plan":"PLAN"}});
        assert!(verify_trial_restore(&report, "plan").is_ok());
        assert!(verify_trial_restore(&report, "other").is_err());
        report["rollback"]["verified"] = false.into();
        assert!(verify_trial_restore(&report, "plan").is_err());
        assert!(verify_trial_restore(&serde_json::Value::Null, "plan").is_err());
    }

    fn latency_result(id: &str) -> AutomaticCandidateScore {
        AutomaticCandidateScore {
            gains: winopt_optimizer::SupportedGains {
                display: true,
                ..Default::default()
            },
            experiment_id: id.into(),
            display_from_cpu: false,
            input_coverage: [false; 2],
            display_upper: Some(-4.0),
            guid: "plan".into(),
            name: "Candidate".into(),
            benefit: 8.,
            average_fps_lower_95: 0.,
            one_percent_low_lower_95: 0.,
            p95_frametime_upper_95: 0.,
            p99_frametime_upper_95: 0.,
            frametime_variance_upper_95: 0.,
        }
    }
    #[test]
    fn only_a_new_trial_on_the_same_plan_can_confirm() {
        let first = latency_result("a");
        assert!(confirmed_score(&first, None).is_none());
        assert!(confirmed_score(&first, Some(first.clone())).is_none());
        assert!(confirmed_score(&first, Some(latency_result(""))).is_none());
        let mut repeat = latency_result("b");
        repeat.guid = "other".into();
        assert!(confirmed_score(&first, Some(repeat)).is_none());
        let repeat = confirmed_score(&first, Some(latency_result("b"))).unwrap();
        assert_eq!(repeat.experiment_id, "b");
    }
    #[test]
    fn reject_changed_timing_origin_and_unrelated_gain() {
        let first = latency_result("a");
        let mut repeat = latency_result("b");
        repeat.input_coverage[0] = true;
        assert!(!first.repeats_gain(&repeat));
        repeat.input_coverage[0] = false;
        repeat.display_from_cpu = true;
        assert!(!first.repeats_gain(&repeat));
        repeat.display_from_cpu = false;
        // The small apparent display gain in the repeat is within A/A noise.
        repeat.display_upper = Some(-2.2);
        repeat.gains = winopt_optimizer::SupportedGains {
            p99: true,
            ..Default::default()
        };
        repeat.p99_frametime_upper_95 = -5.;
        assert!(!first.repeats_gain(&repeat));
        let mut matching = repeat.clone();
        matching.experiment_id = "c".into();
        assert!(matching.repeats_gain(&repeat));
        matching.display_upper = None;
        assert!(!matching.repeats_gain(&repeat));
        repeat.display_upper = None;
        assert!(matching.repeats_gain(&repeat));
    }

    #[test]
    fn standard_balanced_power_plan_is_tested_first_when_available() {
        const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
        const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
        let state = winopt_power::PowerPlanState {
            active_guid: Some(HIGH_PERFORMANCE.to_owned()),
            plans: vec![
                winopt_power::PowerPlan {
                    guid: HIGH_PERFORMANCE.to_owned(),
                    name: "High performance".to_owned(),
                    active: true,
                },
                winopt_power::PowerPlan {
                    guid: "a1841308-3541-4fab-bc81-f71556f20b4a".to_owned(),
                    name: "Power saver".to_owned(),
                    active: false,
                },
                winopt_power::PowerPlan {
                    guid: BALANCED.to_owned(),
                    name: "Balanced".to_owned(),
                    active: false,
                },
            ],
        };
        let context = AdaptiveHardwareContext {
            cpu_vendor: "GenuineIntel".to_owned(),
            logical_processors: 8,
            physical_cores: Some(4),
            memory_gib: 16,
            gpu_vendor: "NVIDIA".to_owned(),
            ac_power: Some(true),
        };

        let candidates = power_plan_candidates(&state, &context);
        assert_eq!(
            candidates
                .first()
                .map(|candidate| candidate.proposed_value.as_str()),
            Some(BALANCED)
        );
    }

    #[test]
    fn inconclusive_candidates_are_never_selected() {
        let report = serde_json::json!({
            "decision": {"decision": "Inconclusive", "statistics": {}}
        });
        assert!(automatic_candidate_score(&report, "guid", "Candidate").is_none());
    }
}
