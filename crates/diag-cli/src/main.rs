use anyhow::{Context, Result, bail};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, path::PathBuf};
use sysinfo::{ProcessesToUpdate, System};
use winopt_benchmark::{FpsRecord, PresentMonCapture, PresentMonFormat, parse_presentmon_file};
use winopt_gpu::probe as probe_gpu;
use winopt_hardware::HardwareReport;
use winopt_knowledge::built_in_knowledge;
use winopt_optimizer::{AdaptiveHardwareContext, AutomaticSafetyPolicy, assess_automatic};
use winopt_osinfo::OsReport;
use winopt_power::{get_state, set_active};
use winopt_profiles::{built_in_profiles, load_profile};
use winopt_recovery::detect_pending;
use winopt_registry::{RegistryData, RegistryProbeError, WindowsRegistry};
use winopt_rollback::{SettingSnapshot, TransactionIntent};
use winopt_storage::{BenchmarkSession, Storage};
use winopt_telemetry::sample;

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help" | "-h") => print_help(),
        Some("--benchmark") => benchmark_report(&args[1..]),
        Some("--capture-presentmon") => capture_presentmon(&args[1..]),
        Some("--restore-db") => restore_report(&args[1..]),
        Some("--power-status") => power_status(),
        Some("--power-set") => power_set(&args[1..]),
        Some("--power-restore") => power_restore(&args[1..]),
        Some("--registry-status") => registry_status(&args[1..]),
        Some("--registry-set") => registry_set(&args[1..]),
        Some("--registry-restore") => registry_restore(&args[1..]),
        Some("--processes") => process_list(),
        Some("--candidates") => candidate_list(),
        Some("--experiment-run") => experiment_run(&args[1..]),
        Some("--presentmon-status") => presentmon_status(&args[1..]),
        Some("--automatic-status") => automatic_status(&args[1..]),
        Some("--automatic-run") => automatic_run(&args[1..]),
        Some("--knowledge") => knowledge_report(),
        Some("--profiles") => {
            println!("{}", serde_json::to_string_pretty(&built_in_profiles())?);
            Ok(())
        }
        Some("--profile-load") => profile_load(&args[1..]),
        Some("--profile-apply") => profile_apply(&args[1..]),
        Some("--json") => diagnostics_report(),
        Some(argument) => bail!("unknown argument: {argument}\n\n{}", usage()),
        None => diagnostics_text(),
    }
}

fn diagnostics_report() -> Result<()> {
    let report = serde_json::json!({
        "read_only": true,
        "windows_settings_modified": false,
        "hardware": HardwareReport::detect(),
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
        .context("usage: winopt-diag --capture-presentmon --executable <PresentMon.exe> --output <capture.csv> [--process-name <game.exe>] [--process-id <pid>] [--timed <seconds>]")?;
    let output = option_value(args, "--output")
        .context("--capture-presentmon requires --output <capture.csv>")?;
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

    let mut capture = PresentMonCapture::start(&executable, &output, &capture_args)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let status = capture
        .wait()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if !status.success() {
        bail!(
            "PresentMon capture exited unsuccessfully ({}): {}",
            status,
            output.display()
        );
    }
    if !output.is_file() {
        bail!(
            "PresentMon reported success but did not create output file: {}",
            output.display()
        );
    }
    let frames = parse_presentmon_file(&output, PresentMonFormat::Csv).with_context(|| {
        format!(
            "failed to parse real PresentMon CSV at {}",
            output.display()
        )
    })?;
    let summary = FpsRecord::from_frames(&frames)?;
    let session_database = option_value(args, "--session-db");
    let session_id = option_text(args, "--session-id");
    if let Some(database) = session_database {
        let session_id =
            session_id.unwrap_or_else(|| format!("benchmark-{}", unix_ms().unwrap_or_default()));
        let validity = serde_json::json!({
            "valid": true,
            "frame_count": frames.len(),
            "source": "PresentMon",
        });
        let active_power_plan = get_state().ok().and_then(|state| state.active_guid);
        let mut storage = Storage::open(database)?;
        storage.record_benchmark_session(&BenchmarkSession {
            session_id,
            game_name: option_text(args, "--game-name"),
            executable_path: option_text(args, "--executable"),
            process_id: option_text(args, "--process-id").and_then(|value| value.parse().ok()),
            capture_path: args
                .first()
                .map_or_else(|| "unknown".to_owned(), |value| value.clone()),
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
            "capture_status": "completed",
            "presentmon_executable": capture.executable(),
            "output": capture.output(),
            "raw_frame_count": frames.len(),
            "summary": summary,
        }))?
    );
    Ok(())
}

fn benchmark_report(args: &[String]) -> Result<()> {
    let path = args
        .first()
        .map(PathBuf::from)
        .context("usage: winopt-diag --benchmark <PresentMon.csv|json> [--format csv|json]")?;
    let mut format = None;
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
            "--session-db" | "--session-id" | "--game-name" | "--executable" | "--process-id" => {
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
    let frames = parse_presentmon_file(&path, format).with_context(|| {
        format!(
            "failed to parse measured PresentMon data at {}",
            path.display()
        )
    })?;
    let summary = FpsRecord::from_frames(&frames)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "source": path,
            "measurement_source": "PresentMon input",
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
        .context("usage: winopt-diag --restore-db <existing-transaction-database>")?;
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
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "presentmon": diagnostic.presentmon_path,
            "elevated": diagnostic.present_elevated,
            "elevation_required": !diagnostic.present_elevated,
            "exact_blocker": diagnostic.exact_blocker,
            "manual_launch": "Run PowerShell as Administrator, then execute: cargo run -p winopt-diag -- --capture-presentmon --executable \"C:\\Program Files\\NVIDIA Corporation\\FrameViewSDK\\bin\\PresentMon_x64.exe\" --output <capture.csv> --process-id <pid> --timed <seconds>",
        }))?
    );
    Ok(())
}

fn process_list() -> Result<()> {
    let mut system = System::new().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    system.refresh_processes(ProcessesToUpdate::All, true);
    let mut processes: Vec<_> = system
        .processes()
        .values()
        .filter_map(|process| {
            process.exe().map(|path| {
                serde_json::json!({
                    "pid": process.pid().as_u32(),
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
    let ac_power = None;
    Ok(AdaptiveHardwareContext {
        cpu_vendor: hardware.cpu.vendor,
        logical_processors: hardware.cpu.logical_processors,
        physical_cores: hardware.cpu.physical_cores,
        memory_gib,
        gpu_vendor: match probe_gpu() {
            winopt_gpu::GpuProbeResult::Available(gpu) => format!("{:?}", gpu.vendor),
            _ => "Unknown".to_owned(),
        },
        ac_power,
    })
}

fn automatic_status(args: &[String]) -> Result<()> {
    let policy = option_text(args, "--policy")
        .map(|value| match value.as_str() {
            "conservative" => AutomaticSafetyPolicy::Conservative,
            "low-risk" => AutomaticSafetyPolicy::LowRisk,
            "balanced" => AutomaticSafetyPolicy::Balanced,
            _ => AutomaticSafetyPolicy::Conservative,
        })
        .unwrap_or(AutomaticSafetyPolicy::Conservative);
    let enabled = args.iter().any(|argument| argument == "--enabled");
    let context = automatic_hardware_context()?;
    let state = get_state().ok();
    let active = state
        .and_then(|state| state.active_guid)
        .unwrap_or_else(|| "unknown".to_owned());
    let candidates = winopt_optimizer::adaptive_candidates(&context, &active, &[]);
    let assessment = assess_automatic(enabled, policy, &candidates, &[]);
    println!("{}", serde_json::to_string_pretty(&assessment)?);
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
    let state = get_state().ok();
    let active = state
        .and_then(|state| state.active_guid)
        .unwrap_or_else(|| "unknown".to_owned());
    let candidates = winopt_optimizer::adaptive_candidates(&context, &active, &[]);
    let policy = option_text(args, "--policy")
        .map(|value| match value.as_str() {
            "low-risk" => AutomaticSafetyPolicy::LowRisk,
            "balanced" => AutomaticSafetyPolicy::Balanced,
            _ => AutomaticSafetyPolicy::Conservative,
        })
        .unwrap_or(AutomaticSafetyPolicy::Conservative);
    let assessment = assess_automatic(true, policy, &candidates, &[]);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "status": "inconclusive-no-measured-change",
            "assessment": assessment,
            "applied_settings": [],
            "reason": "No real baseline/changed benchmark data was supplied; no automatic setting was changed.",
        }))?
    );
    Ok(())
}

fn candidate_list() -> Result<()> {
    let state = get_state().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let active = state.active_guid.unwrap_or_else(|| "unknown".to_owned());
    let candidates = vec![winopt_optimizer::power_plan_candidate(&active)];
    println!("{}", serde_json::to_string_pretty(&candidates)?);
    Ok(())
}

fn registry_status(args: &[String]) -> Result<()> {
    let hive = args
        .first()
        .context("usage: winopt-diag --registry-status <HKCU|HKLM|HKCR|HKU> <key> <value>")?;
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
        .context("usage: winopt-diag --registry-set <hive> <key> <value> <kind> <value> --approved --database <file>")?;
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
    storage.create_intent(&TransactionIntent {
        transaction_id: transaction_id.clone(),
        description: format!(
            "Set {}\\{}\\{} from {:?} to {:?}",
            hive, key, value_name, original.value, proposed
        ),
        created_at_unix_ms: now,
    })?;
    let original_json = serde_json::to_value(&original)?;
    let proposed_json = serde_json::to_value(&proposed)?;
    storage.record_snapshots(
        &transaction_id,
        &[SettingSnapshot {
            setting_id: format!("registry:{hive}:{key}:{value_name}"),
            original_value: original_json.clone(),
        }],
        now,
    )?;

    if let Err(error) = registry.set(hive, key, value_name, &proposed) {
        storage.require_rollback(&transaction_id, unix_ms()?)?;
        storage.record_setting_operation(
            &transaction_id,
            winopt_storage::SettingOperationInput {
                setting_id: &format!("registry:{hive}:{key}:{value_name}"),
                original_value: &original_json,
                proposed_value: &proposed_json,
                applied_value: None,
                status: "apply_failed",
                recorded_at_unix_ms: unix_ms()?,
            },
        )?;
        storage.mark_failed(&transaction_id, unix_ms()?)?;
        bail!("registry apply failed: {error}");
    }
    let verified = registry
        .inspect(hive, key, value_name)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let verified_json = serde_json::to_value(&verified)?;
    let exact = verified.existed
        && verified.kind == registry_kind(&proposed)
        && verified.value.as_ref() == Some(&proposed);
    if !exact {
        storage.require_rollback(&transaction_id, unix_ms()?)?;
        storage.record_setting_operation(
            &transaction_id,
            winopt_storage::SettingOperationInput {
                setting_id: &format!("registry:{hive}:{key}:{value_name}"),
                original_value: &original_json,
                proposed_value: &proposed_json,
                applied_value: Some(&verified_json),
                status: "verification_failed",
                recorded_at_unix_ms: unix_ms()?,
            },
        )?;
        registry
            .restore(&original)
            .map_err(|error| anyhow::anyhow!("failed to restore registry value: {error}"))?;
        let restored = registry.inspect(hive, key, value_name)?;
        let restored_json = serde_json::to_value(&restored)?;
        storage.record_setting_operation(
            &transaction_id,
            winopt_storage::SettingOperationInput {
                setting_id: &format!("registry:{hive}:{key}:{value_name}"),
                original_value: &original_json,
                proposed_value: &proposed_json,
                applied_value: Some(&restored_json),
                status: "restored_verified",
                recorded_at_unix_ms: unix_ms()?,
            },
        )?;
        storage.mark_rolled_back(&transaction_id, unix_ms()?)?;
        bail!("registry verification failed; exact original state was restored");
    }

    storage.record_setting_operation(
        &transaction_id,
        winopt_storage::SettingOperationInput {
            setting_id: &format!("registry:{hive}:{key}:{value_name}"),
            original_value: &original_json,
            proposed_value: &proposed_json,
            applied_value: Some(&verified_json),
            status: "applied_verified",
            recorded_at_unix_ms: unix_ms()?,
        },
    )?;
    storage.mark_verified(&transaction_id, unix_ms()?)?;
    storage.commit(&transaction_id, unix_ms()?)?;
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
        "usage: winopt-diag --registry-restore <transaction-id> --approved --database <file>",
    )?;
    if !args.iter().any(|argument| argument == "--approved") {
        bail!("registry restoration requires --approved");
    }
    let database = option_value(args, "--database")
        .context("--registry-restore requires --database <database>")?;
    let mut storage = Storage::open(&database)?;
    let record = storage
        .get_transaction(transaction_id)?
        .with_context(|| format!("transaction {transaction_id} was not found"))?;
    let operation = record
        .operations
        .iter()
        .find(|operation| operation.setting_id.starts_with("registry:"))
        .context("transaction does not contain a registry operation")?;
    let original: winopt_registry::RegistryState =
        serde_json::from_value(operation.original_value.clone())?;
    let proposed: RegistryData = serde_json::from_value(operation.proposed_value.clone())?;
    WindowsRegistry
        .restore_if_unchanged(&original, &proposed)
        .map_err(|error| anyhow::anyhow!("failed to restore registry value: {error}"))?;
    let restored = WindowsRegistry.inspect(&original.hive, &original.key, &original.value_name)?;
    let exact = restored.existed == original.existed
        && restored.kind == original.kind
        && restored.value == original.value;
    if !exact {
        storage.require_rollback(transaction_id, unix_ms()?)?;
        storage.mark_failed(transaction_id, unix_ms()?)?;
        bail!("restored registry state did not match the exact original snapshot");
    }
    let now = unix_ms()?;
    let restored_json = serde_json::to_value(&restored)?;
    storage.record_setting_operation(
        transaction_id,
        winopt_storage::SettingOperationInput {
            setting_id: &operation.setting_id,
            original_value: &operation.original_value,
            proposed_value: &operation.proposed_value,
            applied_value: Some(&restored_json),
            status: "restored_verified",
            recorded_at_unix_ms: now,
        },
    )?;
    storage.require_rollback(transaction_id, now)?;
    storage.mark_rolled_back(transaction_id, unix_ms()?)?;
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

fn registry_kind(value: &RegistryData) -> Option<winopt_registry::RegistryKind> {
    use winopt_registry::RegistryKind;
    match value {
        RegistryData::U32(_) => Some(RegistryKind::DWord),
        RegistryData::U64(_) => Some(RegistryKind::QWord),
        RegistryData::String(_) => Some(RegistryKind::String),
        RegistryData::ExpandString(_) => Some(RegistryKind::ExpandString),
        RegistryData::Binary(_) => Some(RegistryKind::Binary),
        RegistryData::MultiString(_) => Some(RegistryKind::MultiString),
        RegistryData::Other { type_code, .. } => Some(RegistryKind::Other(*type_code)),
    }
}

fn profile_load(args: &[String]) -> Result<()> {
    let path = args
        .first()
        .context("usage: winopt-diag --profile-load <profile.json>")?;
    let profile = load_profile(path)?;
    println!("{}", serde_json::to_string_pretty(&profile)?);
    Ok(())
}

fn profile_apply(args: &[String]) -> Result<()> {
    let path = args.first().context(
        "usage: winopt-diag --profile-apply <profile.json> --approved --database <file>",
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

fn experiment_run(args: &[String]) -> Result<()> {
    if !args.iter().any(|argument| argument == "--approved") {
        bail!("experiment execution requires --approved");
    }
    let executable = option_value(args, "--presentmon")
        .context("--experiment-run requires --presentmon <PresentMon.exe>")?;
    let process_name = option_text(args, "--process-name")
        .context("--experiment-run requires --process-name <game.exe>")?;
    let timed = option_text(args, "--timed")
        .unwrap_or_else(|| "60".to_owned())
        .parse::<u32>()
        .context("--timed must be an integer")?;
    if timed == 0 {
        bail!("--timed must be greater than zero");
    }
    let baseline_output = option_value(args, "--baseline")
        .unwrap_or_else(|| PathBuf::from("baseline-presentmon.csv"));
    let changed_output =
        option_value(args, "--changed").unwrap_or_else(|| PathBuf::from("changed-presentmon.csv"));
    let database =
        option_value(args, "--database").unwrap_or_else(|| PathBuf::from("winopt-transactions.db"));

    let capture = |output: &PathBuf| -> Result<FpsRecord> {
        let arguments = vec![
            "--output_file".to_owned(),
            output.display().to_string(),
            "--process_name".to_owned(),
            process_name.clone(),
            "--timed".to_owned(),
            timed.to_string(),
            "--terminate_after_timed".to_owned(),
        ];
        let mut capture = PresentMonCapture::start(&executable, output, &arguments)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let status = capture
            .wait()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if !status.success() || !output.is_file() {
            bail!("baseline/changed PresentMon capture failed or did not create CSV");
        }
        let frames = parse_presentmon_file(output, PresentMonFormat::Csv)
            .context("failed to parse real PresentMon capture")?;
        Ok(FpsRecord::from_frames(&frames)?)
    };

    let baseline = capture(&baseline_output).context("baseline capture failed")?;
    let state = get_state().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let original = state
        .active_guid
        .context("powercfg did not report an active plan")?;
    let proposed = "381b4222-f694-41f0-9685-ff5bb260df2e";
    if original.eq_ignore_ascii_case(proposed) {
        bail!(
            "Balanced Gaming candidate is already active; no configuration change is being tested"
        );
    }

    let now = unix_ms()?;
    let transaction_id = format!("experiment-{now}");
    let mut storage = Storage::open(&database)?;
    storage.create_intent(&TransactionIntent {
        transaction_id: transaction_id.clone(),
        description: format!(
            "Power experiment: {original} -> {proposed}; baseline and changed PresentMon captures"
        ),
        created_at_unix_ms: now,
    })?;
    let original_json = serde_json::json!(original);
    let proposed_json = serde_json::json!(proposed);
    storage.record_snapshots(
        &transaction_id,
        &[SettingSnapshot {
            setting_id: "power.active_scheme".to_owned(),
            original_value: original_json.clone(),
        }],
        now,
    )?;

    if let Err(error) = set_active(proposed) {
        return match rollback_power_plan(
            &mut storage,
            &transaction_id,
            &original_json,
            &proposed_json,
        ) {
            Ok(()) => Err(anyhow::Error::from(error)
                .context("candidate apply failed; original plan was restored")),
            Err(rollback_error) => Err(anyhow::anyhow!(
                "candidate apply failed: {error}; power-plan rollback also failed: {rollback_error}"
            )),
        };
    }
    let verified = get_state()?.active_guid;
    if verified
        .as_deref()
        .map(|guid| guid.eq_ignore_ascii_case(proposed))
        != Some(true)
    {
        rollback_power_plan(
            &mut storage,
            &transaction_id,
            &original_json,
            &proposed_json,
        )?;
        bail!("candidate verification failed; original power plan was restored");
    }

    let changed_result = capture(&changed_output);
    let changed = match changed_result {
        Ok(summary) => summary,
        Err(error) => {
            return match rollback_power_plan(
                &mut storage,
                &transaction_id,
                &original_json,
                &proposed_json,
            ) {
                Ok(()) => {
                    Err(error.context("changed capture failed; original power plan was restored"))
                }
                Err(rollback_error) => Err(anyhow::anyhow!(
                    "changed capture failed: {error}; power-plan rollback also failed: {rollback_error}"
                )),
            };
        }
    };

    let average_delta = (changed.average_fps - baseline.average_fps) / baseline.average_fps * 100.0;
    let one_percent_delta = (changed.one_percent_low_fps - baseline.one_percent_low_fps)
        / baseline.one_percent_low_fps
        * 100.0;
    let point_one_delta = (changed.point_one_percent_low_fps - baseline.point_one_percent_low_fps)
        / baseline.point_one_percent_low_fps
        * 100.0;
    let keep = average_delta >= 1.0 && one_percent_delta >= 1.0 && point_one_delta >= -2.0;

    if keep {
        storage.record_setting_operation(
            &transaction_id,
            winopt_storage::SettingOperationInput {
                setting_id: "power.active_scheme",
                original_value: &original_json,
                proposed_value: &proposed_json,
                applied_value: Some(&serde_json::json!(proposed)),
                status: "applied_verified_benchmark_keep",
                recorded_at_unix_ms: unix_ms()?,
            },
        )?;
        storage.mark_verified(&transaction_id, unix_ms()?)?;
        storage.commit(&transaction_id, unix_ms()?)?;
    } else {
        rollback_power_plan(
            &mut storage,
            &transaction_id,
            &original_json,
            &proposed_json,
        )?;
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "transaction_id": transaction_id,
            "decision": if keep {"keep"} else {"rollback"},
            "baseline": baseline,
            "changed": changed,
            "average_fps_delta_percent": average_delta,
            "one_percent_low_delta_percent": one_percent_delta,
            "point_one_percent_low_delta_percent": point_one_delta,
            "baseline_capture": baseline_output,
            "changed_capture": changed_output,
        }))?
    );
    Ok(())
}

fn power_status() -> Result<()> {
    let state = get_state().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    println!("{}", serde_json::to_string_pretty(&state)?);
    Ok(())
}

fn power_set(args: &[String]) -> Result<()> {
    let target = args
        .first()
        .context("usage: winopt-diag --power-set <GUID> --approved --database <file>")?;
    let approved = args.iter().any(|argument| argument == "--approved");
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
    if original.eq_ignore_ascii_case(target) {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "changed": false,
                "active_guid": original,
                "reason": "target plan is already active",
            }))?
        );
        return Ok(());
    }

    let now = unix_ms()?;
    let transaction_id = format!("power-{now}");
    let mut storage = Storage::open(&database)
        .with_context(|| format!("failed to open transaction database {}", database.display()))?;
    storage.create_intent(&TransactionIntent {
        transaction_id: transaction_id.clone(),
        description: format!("Set active power plan to {target}; original was {original}"),
        created_at_unix_ms: now,
    })?;
    let original_value = serde_json::json!(original);
    let proposed_value = serde_json::json!(target);
    storage.record_snapshots(
        &transaction_id,
        &[SettingSnapshot {
            setting_id: "power.active_scheme".to_owned(),
            original_value: original_value.clone(),
        }],
        now,
    )?;

    match set_active(target) {
        Ok(()) => {
            let verified = get_state()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
                .active_guid;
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
            storage.mark_verified(&transaction_id, unix_ms()?)?;
            storage.commit(&transaction_id, unix_ms()?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "changed": true,
                    "transaction_id": transaction_id,
                    "database": database,
                    "original_guid": original,
                    "active_guid": target,
                    "verified": true,
                }))?
            );
            Ok(())
        }
        Err(error) => {
            storage.require_rollback(&transaction_id, unix_ms()?)?;
            storage.record_setting_operation(
                &transaction_id,
                winopt_storage::SettingOperationInput {
                    setting_id: "power.active_scheme",
                    original_value: &original_value,
                    proposed_value: &proposed_value,
                    applied_value: None,
                    status: "apply_failed",
                    recorded_at_unix_ms: unix_ms()?,
                },
            )?;
            let restore_result = set_active(&original);
            if restore_result.is_ok() {
                storage.mark_rolled_back(&transaction_id, unix_ms()?)?;
            } else {
                storage.mark_failed(&transaction_id, unix_ms()?)?;
            }
            Err(anyhow::anyhow!(
                "failed to set power plan: {error}; restore result: {restore_result:?}"
            ))
        }
    }
}

fn power_restore(args: &[String]) -> Result<()> {
    let transaction_id = args.first().context(
        "usage: winopt-diag --power-restore <transaction-id> --approved --database <file>",
    )?;
    let approved = args.iter().any(|argument| argument == "--approved");
    let database = option_value(args, "--database")
        .context("--power-restore requires --database <database>")?;
    if !approved {
        bail!("power plan restoration requires --approved");
    }
    let mut storage = Storage::open(&database)
        .with_context(|| format!("failed to open transaction database {}", database.display()))?;
    let record = storage
        .get_transaction(transaction_id)?
        .with_context(|| format!("transaction {transaction_id} was not found"))?;
    let operation = record
        .operations
        .iter()
        .find(|operation| operation.setting_id == "power.active_scheme")
        .context("transaction does not contain a power.active_scheme operation")?;
    let original = operation
        .original_value
        .as_str()
        .context("stored power plan GUID is not a JSON string")?;
    let proposed = operation
        .proposed_value
        .as_str()
        .context("stored proposed power plan GUID is not a JSON string")?;
    let current = get_state()
        .map_err(|error| anyhow::anyhow!("failed to inspect active power plan: {error}"))?
        .active_guid
        .context("powercfg did not report an active power plan")?;
    if !current.eq_ignore_ascii_case(proposed) {
        bail!("active power plan changed since this transaction; refusing to overwrite it");
    }
    let timestamp = unix_ms()?;
    storage.require_rollback(transaction_id, timestamp)?;
    let original_value = serde_json::json!(original);
    let proposed_value = operation.proposed_value.clone();
    if let Err(error) = set_active(original) {
        let observed = get_state()
            .ok()
            .and_then(|state| state.active_guid)
            .map(serde_json::Value::String);
        let mut persistence_errors = Vec::new();
        if let Err(record_error) = storage.record_setting_operation(
            &record.intent.transaction_id,
            winopt_storage::SettingOperationInput {
                setting_id: "power.active_scheme",
                original_value: &original_value,
                proposed_value: &proposed_value,
                applied_value: observed.as_ref(),
                status: "rollback_failed",
                recorded_at_unix_ms: timestamp,
            },
        ) {
            persistence_errors.push(format!("could not record rollback failure: {record_error}"));
        }
        if let Err(state_error) = storage.mark_failed(transaction_id, timestamp) {
            persistence_errors.push(format!("could not mark transaction failed: {state_error}"));
        }
        bail!(
            "failed to restore power plan: {error}{}",
            if persistence_errors.is_empty() {
                String::new()
            } else {
                format!("; persistence errors: {}", persistence_errors.join("; "))
            }
        );
    }
    storage.record_setting_operation(
        &record.intent.transaction_id,
        winopt_storage::SettingOperationInput {
            setting_id: "power.active_scheme",
            original_value: &original_value,
            proposed_value: &proposed_value,
            applied_value: Some(&original_value),
            status: "restored_verified",
            recorded_at_unix_ms: timestamp,
        },
    )?;
    storage.mark_rolled_back(transaction_id, timestamp)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "restored": true,
            "transaction_id": transaction_id,
            "active_guid": original,
        }))?
    );
    Ok(())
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
    let mut persistence_errors = Vec::new();
    let timestamp = unix_ms()?;
    if let Err(error) = storage.require_rollback(transaction_id, timestamp) {
        persistence_errors.push(format!("could not record rollback requirement: {error}"));
    }

    let original = original_value
        .as_str()
        .context("stored original power plan GUID is invalid")?;
    let restore_result = set_active(original);
    let restore_error = restore_result.as_ref().err().map(|error| error.to_string());
    let observed = get_state()
        .ok()
        .and_then(|state| state.active_guid)
        .map(serde_json::Value::String);
    let status = if restore_error.is_some() {
        "rollback_failed"
    } else {
        "rollback_applied"
    };
    if let Err(error) = storage.record_setting_operation(
        transaction_id,
        winopt_storage::SettingOperationInput {
            setting_id: "power.active_scheme",
            original_value,
            proposed_value,
            applied_value: observed.as_ref(),
            status,
            recorded_at_unix_ms: timestamp,
        },
    ) {
        persistence_errors.push(format!("could not record rollback result: {error}"));
    }

    let state_result = if restore_error.is_some() {
        storage.mark_failed(transaction_id, timestamp)
    } else {
        storage.mark_rolled_back(transaction_id, timestamp)
    };
    if let Err(error) = state_result {
        persistence_errors.push(format!("could not record final transaction state: {error}"));
    }

    if let Some(error) = restore_error {
        bail!(
            "power-plan restoration failed: {error}{}",
            if persistence_errors.is_empty() {
                String::new()
            } else {
                format!(
                    "; transaction persistence errors: {}",
                    persistence_errors.join("; ")
                )
            }
        );
    }
    if !persistence_errors.is_empty() {
        bail!(
            "power plan was restored, but transaction persistence failed: {}",
            persistence_errors.join("; ")
        );
    }
    Ok(())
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
  winopt-diag                       Print live CPU, memory, hardware and OS information
  winopt-diag --json                Print live diagnostics as JSON
  winopt-diag --benchmark <file>    Summarize measured PresentMon CSV/JSON input
  winopt-diag --capture-presentmon --executable <PresentMon.exe> --output <capture.csv>
                                    [--process-name <game.exe>|--process-id <pid>] [--timed <seconds>]
  winopt-diag --restore-db <file>   Inspect pending records in an existing database
  winopt-diag --power-status        List Windows power plans and the active plan
  winopt-diag --power-set <GUID> --approved --database <file>
                                    Apply an existing power plan and persist a reversible transaction
  winopt-diag --power-restore <transaction-id> --approved --database <file>
                                    Restore the original power plan from a transaction
  winopt-diag --profiles             List built-in optimization profile definitions
  winopt-diag --profile-load <file>  Import and inspect a JSON profile
  winopt-diag --profile-apply <file> --approved --database <file>
  winopt-diag --processes            List running executable processes
  winopt-diag --candidates           List discovered reversible optimization candidates
  winopt-diag --presentmon-status [--executable <PresentMon.exe>]
  winopt-diag --knowledge           List public optimization knowledge entries
  winopt-diag --automatic-status [--enabled] [--policy conservative|low-risk|balanced]
  winopt-diag --automatic-run --enabled --approved [--policy conservative|low-risk|balanced]
  winopt-diag --experiment-run --presentmon <PresentMon.exe> --process-name <game.exe>
                                    [--timed <seconds>] [--baseline <file>] [--changed <file>]
                                    --approved [--database <file>]
  winopt-diag --registry-status <HKCU|HKLM|HKCR|HKU> <key> <value>
  winopt-diag --registry-set <hive> <key> <value> <dword|qword|sz|expand_sz|binary> <value>
                                      --approved --database <file>
  winopt-diag --registry-restore <transaction-id> --approved --database <file>
  winopt-diag --help                Show this help

Power-plan commands change Windows state only with --approved; diagnostics remain read-only."
}
