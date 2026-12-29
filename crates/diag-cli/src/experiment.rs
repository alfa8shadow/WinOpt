use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use winopt_benchmark::{
    FpsRecord, PresentMonCapture, diagnose_presentmon_elevation, parse_presentmon_metrics_csv,
};
use winopt_optimizer::{
    ExperimentDecision, PairedCaptureOrder, PairedRepetitionResult, RepetitionResult,
    evaluate_with_fps_budget,
};
use winopt_power::{get_state, set_active};
use winopt_rollback::{SettingSnapshot, TransactionIntent};
use winopt_storage::{BenchmarkSession, ExperimentRecord, SettingOperationInput, Storage};

const DEFAULT_CAPTURE_SECONDS: u32 = 30;
const DEFAULT_REPETITIONS: usize = 3;
const DEFAULT_SETTLE_SECONDS: u64 = 10;
const MAX_SETTLE_SECONDS: u64 = 120;
const MAX_REPETITIONS: usize = 10;
const BOOTSTRAP_RESAMPLES: usize = 5_000;
const POWER_SETTING_ID: &str = "power.active_scheme";

struct CaptureContext<'a> {
    presentmon: &'a Path,
    capture_dir: &'a Path,
    process_name: Option<&'a str>,
    process_id: Option<u32>,
    capture_seconds: u32,
    require_ac: bool,
}

struct PairedExperimentContext<'a> {
    transaction_id: &'a str,
    original_guid: &'a str,
    candidate_guid: &'a str,
    repetitions: usize,
    settle: Duration,
    seed: u64,
}

struct PairedSampleContext<'a> {
    expected_power_plan: &'a str,
    phase: &'static str,
    index: usize,
    is_candidate: bool,
}

pub fn run(args: &[String]) -> Result<()> {
    let report = run_report(args)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

pub fn run_report(args: &[String]) -> Result<Value> {
    require_approval(args)?;
    let budget = if args.iter().any(|a| a == "--max-fps-loss") {
        option(args, "--max-fps-loss")
            .context("missing --max-fps-loss")?
            .parse::<f64>()?
    } else {
        1.0
    };
    if !(0.0..=10.0).contains(&budget) {
        bail!("--max-fps-loss must be 0..10");
    }
    let presentmon = required_path(args, "--presentmon")?;
    if !presentmon.is_file() {
        bail!(
            "PresentMon executable was not found: {}",
            presentmon.display()
        );
    }

    let process_name = option(args, "--process-name")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let process_id = option(args, "--process-id")
        .map(|value| {
            value
                .parse::<u32>()
                .context("--process-id must be an integer")
        })
        .transpose()?;
    if process_id == Some(0) || process_name.is_some() == process_id.is_some() {
        bail!("specify exactly one of --process-name or --process-id; PID must be positive");
    }

    let candidate_guid = option(args, "--candidate-power-plan")
        .context("--experiment-run requires --candidate-power-plan <GUID>")?
        .trim()
        .to_owned();
    if candidate_guid.is_empty() {
        bail!("--candidate-power-plan must not be empty");
    }

    let repetitions = option(args, "--repetitions")
        .map(|value| {
            value
                .parse::<usize>()
                .context("--repetitions must be an integer")
        })
        .transpose()?
        .unwrap_or(DEFAULT_REPETITIONS);
    if !(3..=MAX_REPETITIONS).contains(&repetitions) {
        bail!("--repetitions must be between 3 and {MAX_REPETITIONS}");
    }
    let aa_repetitions = calibration_repetitions(repetitions);

    let capture_seconds = option(args, "--timed")
        .map(|value| {
            value
                .parse::<u32>()
                .context("--timed must be a positive integer")
        })
        .transpose()?
        .unwrap_or(DEFAULT_CAPTURE_SECONDS);
    if !(1..=600).contains(&capture_seconds) {
        bail!("--timed must be between 1 and 600 seconds");
    }
    let settle_seconds = option(args, "--settle-seconds")
        .map(|value| {
            value
                .parse::<u64>()
                .context("--settle-seconds must be a positive integer")
        })
        .transpose()?
        .unwrap_or(DEFAULT_SETTLE_SECONDS);
    if !(1..=MAX_SETTLE_SECONDS).contains(&settle_seconds) {
        bail!("--settle-seconds must be between 1 and {MAX_SETTLE_SECONDS}");
    }
    let settle_period = Duration::from_secs(settle_seconds);

    let database = option(args, "--database")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("winopt-transactions.db"));
    let capture_dir = option(args, "--capture-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("winopt-captures"));

    let elevation = diagnose_presentmon_elevation(&presentmon);
    if !elevation.present_elevated {
        bail!(
            "{}",
            elevation
                .exact_blocker
                .as_deref()
                .unwrap_or("PresentMon capture requires an administrator/elevated process")
        );
    }

    let state = get_state().context("failed to inspect installed Windows power plans")?;
    let original_guid = state
        .active_guid
        .context("powercfg did not report an active power plan")?;
    let original_name = state
        .plans
        .iter()
        .find(|plan| plan.guid.eq_ignore_ascii_case(&original_guid))
        .map(|plan| plan.name.clone())
        .unwrap_or_else(|| "Unknown".to_owned());
    let candidate = state
        .plans
        .iter()
        .find(|plan| plan.guid.eq_ignore_ascii_case(&candidate_guid))
        .with_context(|| format!("candidate power plan {candidate_guid} is not installed"))?;
    let candidate_guid = candidate.guid.clone();
    let candidate_name = candidate.name.clone();
    if original_guid.eq_ignore_ascii_case(&candidate_guid) {
        bail!("candidate power plan is already active; no experiment was started");
    }

    fs::create_dir_all(&capture_dir)
        .with_context(|| format!("failed to create {}", capture_dir.display()))?;

    let created_at = unix_ms()?;
    let unique_id = format!("{}-{}", unix_nanos()?, std::process::id());
    let experiment_id = format!("experiment-{unique_id}");
    let transaction_id = format!("power-{unique_id}");
    let game_name = process_name
        .clone()
        .or_else(|| process_id.map(|pid| format!("PID {pid}")));

    let mut storage = Storage::open(&database)
        .with_context(|| format!("failed to open transaction database {}", database.display()))?;
    let mut experiment = ExperimentRecord {
        experiment_id: experiment_id.clone(),
        state: "created".to_owned(),
        game_name,
        executable_path: None,
        process_id,
        candidate: json!({
            "setting_id": POWER_SETTING_ID,
            "power_plan_guid": candidate_guid.clone(),
            "power_plan_name": candidate_name.clone(),
        }),
        original_configuration: json!({
            "power_plan_guid": original_guid.clone(),
            "power_plan_name": original_name.clone(),
        }),
        proposed_configuration: json!({
            "power_plan_guid": candidate_guid.clone(),
            "power_plan_name": candidate_name.clone(),
        }),
        baseline_session_ids: Vec::new(),
        aa_session_ids: Vec::new(),
        changed_session_ids: Vec::new(),
        statistical_analysis: None,
        verification: None,
        final_decision: None,
        rollback: None,
        created_at_unix_ms: created_at,
        updated_at_unix_ms: created_at,
    };
    storage.create_experiment(&experiment)?;

    let mut sessions = Vec::with_capacity(repetitions * 3 + aa_repetitions);
    let capture_context = CaptureContext {
        require_ac: args.iter().any(|s| s == "--require-ac"),
        presentmon: &presentmon,
        capture_dir: &capture_dir,
        process_name: process_name.as_deref(),
        process_id,
        capture_seconds,
    };
    let baseline = capture_phase(
        &mut storage,
        &mut experiment,
        &mut sessions,
        &capture_context,
        &original_guid,
        "baseline",
        repetitions,
    );
    let baseline = match baseline {
        Ok(samples) => samples,
        Err(error) => {
            mark_experiment_failed(
                &mut storage,
                &mut experiment,
                "baseline_failed",
                &error.to_string(),
            );
            return Err(error)
                .context("baseline capture failed; Windows settings were not changed");
        }
    };

    let aa = capture_phase(
        &mut storage,
        &mut experiment,
        &mut sessions,
        &capture_context,
        &original_guid,
        "aa",
        aa_repetitions,
    );
    let aa = match aa {
        Ok(samples) => samples,
        Err(error) => {
            mark_experiment_failed(
                &mut storage,
                &mut experiment,
                "aa_calibration_failed",
                &error.to_string(),
            );
            return Err(error).context("A/A calibration failed; Windows settings were not changed");
        }
    };

    experiment.state = "baseline_and_aa_complete".to_owned();
    experiment.updated_at_unix_ms = unix_ms()?;
    storage.update_experiment(&experiment)?;

    storage.create_intent(&TransactionIntent {
        transaction_id: transaction_id.clone(),
        description: format!(
            "Measured power-plan experiment: {} ({}) -> {} ({})",
            original_name, original_guid, candidate_name, candidate_guid
        ),
        created_at_unix_ms: unix_ms()?,
    })?;
    let original_value = json!(original_guid);
    storage.record_snapshots(
        &transaction_id,
        &[SettingSnapshot {
            setting_id: POWER_SETTING_ID.to_owned(),
            original_value: original_value.clone(),
        }],
        unix_ms()?,
    )?;

    if let Err(error) = record_power_operation(
        &mut storage,
        &transaction_id,
        &original_guid,
        &candidate_guid,
        None,
        "planned",
        unix_ms()?,
    ) {
        let _ = storage.mark_failed(&transaction_id, unix_ms().unwrap_or(created_at));
        mark_experiment_failed(
            &mut storage,
            &mut experiment,
            "transaction_plan_persistence_failed",
            &error.to_string(),
        );
        return Err(error).context(
            "could not persist the original and proposed power plan before applying the candidate",
        );
    }

    experiment.state = "candidate_applying".to_owned();
    experiment.updated_at_unix_ms = unix_ms()?;
    storage.update_experiment(&experiment)?;

    if !current_active_plan()?.eq_ignore_ascii_case(&original_guid)
        || (capture_context.require_ac && super::detect_ac_power_status() != Some(true))
    {
        storage.mark_failed(&transaction_id, unix_ms()?)?;
        bail!("power source or plan changed during preparation");
    }
    if let Err(error) = set_active(&candidate_guid) {
        let rollback = rollback_power_plan(
            &mut storage,
            &transaction_id,
            &original_guid,
            &candidate_guid,
        )?;
        let final_decision = json!({
            "decision": "Inconclusive",
            "reason": format!("candidate apply failed: {error}"),
        });
        complete_experiment(
            &mut storage,
            &mut experiment,
            &mut sessions,
            final_decision,
            json!({"candidate_apply_succeeded": false}),
            Some(rollback),
            "apply_failed",
        )?;
        bail!("candidate power-plan apply failed: {error}");
    }

    let active = match current_active_plan() {
        Ok(active) => active,
        Err(error) => {
            let rollback = rollback_power_plan(
                &mut storage,
                &transaction_id,
                &original_guid,
                &candidate_guid,
            )?;
            complete_experiment(
                &mut storage,
                &mut experiment,
                &mut sessions,
                json!({"decision":"Inconclusive","reason":format!("candidate verification failed: {error}")}),
                json!({"candidate_apply_succeeded":true,"final_active_power_plan":null}),
                Some(rollback),
                "candidate_verification_failed",
            )?;
            return Err(error).context("could not inspect the active candidate power plan");
        }
    };
    if !active.eq_ignore_ascii_case(&candidate_guid) {
        let rollback = rollback_power_plan(
            &mut storage,
            &transaction_id,
            &original_guid,
            &candidate_guid,
        )?;
        complete_experiment(
            &mut storage,
            &mut experiment,
            &mut sessions,
            json!({"decision":"Inconclusive","reason":"candidate did not remain active"}),
            json!({"observed_power_plan":active}),
            Some(rollback),
            "candidate_verification_failed",
        )?;
        bail!("candidate power plan verification failed");
    }

    if let Err(error) = record_power_operation(
        &mut storage,
        &transaction_id,
        &original_guid,
        &candidate_guid,
        Some(json!(active)),
        "applied_verified",
        unix_ms()?,
    ) {
        let rollback = rollback_power_plan(
            &mut storage,
            &transaction_id,
            &original_guid,
            &candidate_guid,
        )?;
        complete_experiment(
            &mut storage,
            &mut experiment,
            &mut sessions,
            json!({"decision":"Inconclusive","reason":format!("could not persist applied candidate state: {error}")}),
            json!({"candidate_plan_verified":true}),
            Some(rollback),
            "operation_persistence_failed",
        )?;
        return Err(error)
            .context("candidate was applied but the verified state could not be persisted");
    }

    experiment.state = "candidate_applied".to_owned();
    experiment.updated_at_unix_ms = unix_ms()?;
    if let Err(error) = storage.update_experiment(&experiment) {
        let rollback = rollback_power_plan(
            &mut storage,
            &transaction_id,
            &original_guid,
            &candidate_guid,
        )?;
        complete_experiment(
            &mut storage,
            &mut experiment,
            &mut sessions,
            json!({"decision":"Inconclusive","reason":format!("could not persist candidate experiment state: {error}")}),
            json!({"candidate_plan_verified":true}),
            Some(rollback),
            "experiment_persistence_failed",
        )?;
        return Err(error)
            .context("candidate was applied but experiment state could not be persisted");
    }

    let paired_context = PairedExperimentContext {
        transaction_id: &transaction_id,
        original_guid: &original_guid,
        candidate_guid: &candidate_guid,
        repetitions,
        settle: settle_period,
        seed: created_at,
    };
    let paired = capture_paired_phase(
        &mut storage,
        &mut experiment,
        &mut sessions,
        &capture_context,
        &paired_context,
    );
    let paired = match paired {
        Ok(blocks) => blocks,
        Err(error) => {
            let rollback = rollback_power_plan(
                &mut storage,
                &transaction_id,
                &original_guid,
                &candidate_guid,
            )?;
            complete_experiment(
                &mut storage,
                &mut experiment,
                &mut sessions,
                json!({"decision":"Inconclusive","reason":format!("paired capture failed: {error}")}),
                json!({"final_active_power_plan":current_active_plan().ok()}),
                Some(rollback),
                "paired_capture_failed",
            )?;
            return Err(error).context("paired capture failed; guarded rollback was attempted");
        }
    };

    let analysis = match evaluate_with_fps_budget(
        &baseline,
        &aa,
        &paired,
        BOOTSTRAP_RESAMPLES,
        created_at,
        budget,
    ) {
        Ok(result) => result,
        Err(error) => {
            let rollback = rollback_power_plan(
                &mut storage,
                &transaction_id,
                &original_guid,
                &candidate_guid,
            )?;
            complete_experiment(
                &mut storage,
                &mut experiment,
                &mut sessions,
                json!({"decision":"Inconclusive","reason":error.to_string()}),
                json!({"final_active_power_plan":current_active_plan().ok()}),
                Some(rollback),
                "analysis_failed",
            )?;
            return Err(anyhow::anyhow!(error)).context("paired statistical analysis failed");
        }
    };
    experiment.statistical_analysis = Some(serde_json::to_value(&analysis)?);

    let (decision, verification, rollback, final_state) = match analysis.decision {
        ExperimentDecision::Keep => match current_active_plan() {
            Err(error) => {
                let rollback = rollback_power_plan(
                    &mut storage,
                    &transaction_id,
                    &original_guid,
                    &candidate_guid,
                )?;
                (
                    json!({
                        "decision":"Inconclusive",
                        "reason":format!("final plan verification failed: {error}"),
                        "statistics":analysis,
                    }),
                    json!({"final_active_power_plan":null}),
                    Some(rollback),
                    "commit_verification_failed",
                )
            }
            Ok(current) if !current.eq_ignore_ascii_case(&candidate_guid) => {
                let rollback = rollback_power_plan(
                    &mut storage,
                    &transaction_id,
                    &original_guid,
                    &candidate_guid,
                )?;
                (
                    json!({
                        "decision":"Inconclusive",
                        "reason":"power plan changed before commit",
                        "statistics":analysis,
                    }),
                    json!({"final_active_power_plan":current}),
                    Some(rollback),
                    "restore_conflict",
                )
            }
            Ok(current) => {
                let result = (|| -> Result<()> {
                    record_power_operation(
                        &mut storage,
                        &transaction_id,
                        &original_guid,
                        &candidate_guid,
                        Some(json!(current)),
                        "benchmark_keep",
                        unix_ms()?,
                    )?;
                    storage.mark_verified(&transaction_id, unix_ms()?)?;
                    storage.commit(&transaction_id, unix_ms()?)?;
                    Ok(())
                })();
                match result {
                    Ok(()) => (
                        json!({
                            "decision":"Keep",
                            "statistics":analysis,
                            "bootstrap_resamples":BOOTSTRAP_RESAMPLES,
                        }),
                        json!({
                            "candidate_plan_verified":true,
                            "final_active_power_plan":candidate_guid,
                        }),
                        None,
                        "completed",
                    ),
                    Err(error) => {
                        let rollback = rollback_power_plan(
                            &mut storage,
                            &transaction_id,
                            &original_guid,
                            &candidate_guid,
                        )?;
                        (
                            json!({
                                "decision":"Inconclusive",
                                "reason":format!("keep commit failed: {error}"),
                                "statistics":analysis,
                            }),
                            json!({"final_active_power_plan":current_active_plan().ok()}),
                            Some(rollback),
                            "commit_failed",
                        )
                    }
                }
            }
        },
        ExperimentDecision::Rollback | ExperimentDecision::Inconclusive => {
            let rollback = rollback_power_plan(
                &mut storage,
                &transaction_id,
                &original_guid,
                &candidate_guid,
            )?;
            let restored = rollback
                .get("restored")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            (
                json!({
                    "decision": format!("{:?}", analysis.decision),
                    "statistics": analysis,
                    "bootstrap_resamples": BOOTSTRAP_RESAMPLES,
                    "policy": "keep only a statistically supported improvement",
                }),
                json!({
                    "candidate_plan_verified":true,
                    "final_active_power_plan":current_active_plan().ok(),
                    "original_plan_restored":restored,
                }),
                Some(rollback),
                if restored {
                    "rolled_back"
                } else {
                    "restore_conflict"
                },
            )
        }
    };

    let report = json!({
        "experiment_id": experiment_id,
        "transaction_id": transaction_id,
        "decision": decision.clone(),
        "baseline_session_ids": experiment.baseline_session_ids,
        "aa_session_ids": experiment.aa_session_ids,
        "changed_session_ids": experiment.changed_session_ids,
        "capture_seconds": capture_seconds,
        "settle_seconds": settle_seconds,
        "paired_blocks": paired.len(),
        "paired_capture_order": paired.iter().map(|block| block.capture_order).collect::<Vec<_>>(),
        "initial_baseline_repetitions": repetitions,
        "aa_repetitions": aa_repetitions,
        "paired_original_repetitions": paired.len(),
        "paired_candidate_repetitions": paired.len(),
        "database": database.display().to_string(),
        "capture_directory": capture_dir.display().to_string(),
        "rollback": rollback.clone(),
    });

    complete_experiment(
        &mut storage,
        &mut experiment,
        &mut sessions,
        decision,
        verification,
        rollback,
        final_state,
    )?;
    Ok(report)
}

fn capture_phase(
    storage: &mut Storage,
    experiment: &mut ExperimentRecord,
    sessions: &mut Vec<BenchmarkSession>,
    context: &CaptureContext<'_>,
    expected_power_plan: &str,
    phase: &str,
    count: usize,
) -> Result<Vec<RepetitionResult>> {
    let mut results = Vec::with_capacity(count);
    for index in 1..=count {
        let before = current_active_plan()?;
        if !before.eq_ignore_ascii_case(expected_power_plan) {
            bail!("active power plan changed before {phase} capture {index}; refusing to continue");
        }

        let (mut session, repetition) = capture_sample(
            context,
            &experiment.experiment_id,
            expected_power_plan,
            phase,
            index,
        )?;
        let after = current_active_plan()?;
        if !after.eq_ignore_ascii_case(expected_power_plan) {
            session.validity = json!({
                "valid":false,
                "reason":"active power plan changed during capture",
                "expected":expected_power_plan,
                "observed":after,
            });
        }

        storage.record_benchmark_session(&session)?;
        let session_id = session.session_id.clone();
        match phase {
            "baseline" => experiment.baseline_session_ids.push(session_id),
            "aa" => experiment.aa_session_ids.push(session_id),
            "changed" => experiment.changed_session_ids.push(session_id),
            _ => bail!("unsupported capture phase: {phase}"),
        }
        sessions.push(session);
        experiment.state = format!("{phase}_{index}_of_{count}");
        experiment.updated_at_unix_ms = unix_ms()?;
        storage.update_experiment(experiment)?;

        if !after.eq_ignore_ascii_case(expected_power_plan) {
            bail!("power plan changed during capture; sample saved as invalid");
        }
        results.push(repetition);
    }
    Ok(results)
}

fn counterbalanced_orders(repetitions: usize, seed: u64) -> Result<Vec<PairedCaptureOrder>> {
    if repetitions < 3 {
        bail!("at least three paired blocks are required");
    }

    // Keep the final block original->candidate so the existing final
    // verification/commit path sees the candidate as the active plan.
    let mut orders = Vec::with_capacity(repetitions);
    for _ in 0..(repetitions.div_ceil(2) - 1) {
        orders.push(PairedCaptureOrder::OriginalThenCandidate);
    }
    for _ in 0..(repetitions / 2) {
        orders.push(PairedCaptureOrder::CandidateThenOriginal);
    }

    let mut state = if seed == 0 { 0x9e3779b97f4a7c15 } else { seed };
    for index in (1..orders.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let selected = (state as usize) % (index + 1);
        orders.swap(index, selected);
    }
    orders.push(PairedCaptureOrder::OriginalThenCandidate);
    Ok(orders)
}

fn capture_paired_phase(
    storage: &mut Storage,
    experiment: &mut ExperimentRecord,
    sessions: &mut Vec<BenchmarkSession>,
    capture: &CaptureContext<'_>,
    paired: &PairedExperimentContext<'_>,
) -> Result<Vec<PairedRepetitionResult>> {
    let orders = counterbalanced_orders(paired.repetitions, paired.seed)?;
    let mut blocks = Vec::with_capacity(paired.repetitions);

    for (index, order) in orders.into_iter().enumerate() {
        let repetition = index + 1;
        let (first_guid, first_is_candidate, second_guid, second_is_candidate) = match order {
            PairedCaptureOrder::OriginalThenCandidate => {
                (paired.original_guid, false, paired.candidate_guid, true)
            }
            PairedCaptureOrder::CandidateThenOriginal => {
                (paired.candidate_guid, true, paired.original_guid, false)
            }
        };

        activate_and_settle_plan(storage, experiment, paired, first_guid)?;
        let first = capture_paired_sample(
            storage,
            experiment,
            sessions,
            capture,
            paired,
            PairedSampleContext {
                expected_power_plan: first_guid,
                phase: if first_is_candidate {
                    "paired-candidate"
                } else {
                    "paired-original"
                },
                index: repetition,
                is_candidate: first_is_candidate,
            },
        )?;

        activate_and_settle_plan(storage, experiment, paired, second_guid)?;
        let second = capture_paired_sample(
            storage,
            experiment,
            sessions,
            capture,
            paired,
            PairedSampleContext {
                expected_power_plan: second_guid,
                phase: if second_is_candidate {
                    "paired-candidate"
                } else {
                    "paired-original"
                },
                index: repetition,
                is_candidate: second_is_candidate,
            },
        )?;

        let (original, candidate) = if first_is_candidate {
            (second, first)
        } else {
            (first, second)
        };
        blocks.push(PairedRepetitionResult {
            original,
            candidate,
            capture_order: order,
        });
    }

    let final_active = current_active_plan()?;
    if !final_active.eq_ignore_ascii_case(paired.candidate_guid) {
        bail!("paired capture sequence did not finish with the candidate power plan active");
    }
    Ok(blocks)
}

fn activate_and_settle_plan(
    storage: &mut Storage,
    experiment: &mut ExperimentRecord,
    paired: &PairedExperimentContext<'_>,
    expected_guid: &str,
) -> Result<()> {
    let current = current_active_plan()?;
    if !current.eq_ignore_ascii_case(expected_guid) {
        if !current.eq_ignore_ascii_case(paired.original_guid)
            && !current.eq_ignore_ascii_case(paired.candidate_guid)
        {
            bail!("active power plan changed independently to {current}; refusing to overwrite it");
        }

        set_active(expected_guid).context("failed to switch power plan between paired captures")?;
        let verified = current_active_plan()?;
        if !verified.eq_ignore_ascii_case(expected_guid) {
            bail!(
                "power plan switch was not verified; expected {expected_guid}, observed {verified}"
            );
        }
        let status = if expected_guid.eq_ignore_ascii_case(paired.candidate_guid) {
            "paired_candidate_verified"
        } else {
            "paired_original_verified"
        };
        record_power_operation(
            storage,
            paired.transaction_id,
            paired.original_guid,
            paired.candidate_guid,
            Some(json!(verified)),
            status,
            unix_ms()?,
        )?;
        experiment.state = format!("{status}_settling");
        experiment.updated_at_unix_ms = unix_ms()?;
        storage.update_experiment(experiment)?;
    }

    let active = current_active_plan()?;
    if !active.eq_ignore_ascii_case(expected_guid) {
        bail!(
            "active power plan changed before paired capture; expected {expected_guid}, observed {active}"
        );
    }
    thread::sleep(paired.settle);
    let settled = current_active_plan()?;
    if !settled.eq_ignore_ascii_case(expected_guid) {
        bail!(
            "active power plan changed during the settle interval; refusing to capture under an unknown condition"
        );
    }
    Ok(())
}

fn capture_paired_sample(
    storage: &mut Storage,
    experiment: &mut ExperimentRecord,
    sessions: &mut Vec<BenchmarkSession>,
    capture: &CaptureContext<'_>,
    paired: &PairedExperimentContext<'_>,
    sample: PairedSampleContext<'_>,
) -> Result<RepetitionResult> {
    let before = current_active_plan()?;
    if !before.eq_ignore_ascii_case(sample.expected_power_plan) {
        bail!(
            "active power plan changed before {} capture {}; refusing to continue",
            sample.phase,
            sample.index
        );
    }

    let (mut session, repetition) = capture_sample(
        capture,
        &experiment.experiment_id,
        sample.expected_power_plan,
        sample.phase,
        sample.index,
    )?;
    let after = current_active_plan()?;
    if !after.eq_ignore_ascii_case(sample.expected_power_plan) {
        session.validity = json!({
            "valid":false,
            "reason":"active power plan changed during paired capture",
            "expected":sample.expected_power_plan,
            "observed":after,
        });
    }

    storage.record_benchmark_session(&session)?;
    let session_id = session.session_id.clone();
    if sample.is_candidate {
        experiment.changed_session_ids.push(session_id);
    } else {
        experiment.baseline_session_ids.push(session_id);
    }
    sessions.push(session);
    experiment.state = format!(
        "{}_{}_of_{}",
        sample.phase, sample.index, paired.repetitions
    );
    experiment.updated_at_unix_ms = unix_ms()?;
    storage.update_experiment(experiment)?;

    if !after.eq_ignore_ascii_case(sample.expected_power_plan) {
        bail!("power plan changed during paired capture; sample saved as invalid");
    }
    Ok(repetition)
}

fn capture_sample(
    context: &CaptureContext<'_>,
    experiment_id: &str,
    power_plan: &str,
    phase: &str,
    index: usize,
) -> Result<(BenchmarkSession, RepetitionResult)> {
    let output = context
        .capture_dir
        .join(format!("{experiment_id}-{phase}-{index:02}.csv"));
    if output.exists() {
        bail!(
            "refusing to overwrite existing capture {}",
            output.display()
        );
    }
    if context.require_ac && super::detect_ac_power_status() != Some(true) {
        bail!("AC power unavailable before capture");
    }
    let start = unix_ms()?;
    let mut arguments = vec!["--output_file".to_owned(), output.display().to_string()];
    if let Some(name) = context.process_name {
        arguments.extend(["--process_name".to_owned(), name.to_owned()]);
    }
    if let Some(pid) = context.process_id {
        arguments.extend(["--process_id".to_owned(), pid.to_string()]);
    }
    arguments.extend([
        "--timed".to_owned(),
        context.capture_seconds.to_string(),
        "--terminate_after_timed".to_owned(),
    ]);

    let mut capture =
        PresentMonCapture::start(context.presentmon.to_path_buf(), output.clone(), &arguments)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let status = capture
        .wait_timed(context.capture_seconds)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let end = unix_ms()?;
    if !status.success() || !output.is_file() {
        bail!("PresentMon failed or did not create {}", output.display());
    }

    if context.require_ac && super::detect_ac_power_status() != Some(true) {
        bail!("AC power unavailable after capture");
    }
    let metrics = parse_presentmon_metrics_csv(fs::File::open(&output)?)
        .context("failed to parse measured PresentMon CSV")?;
    let frames: Vec<_> = metrics.iter().map(|m| m.frame.clone()).collect();
    if frames.len() < 1000
        || frames
            .last()
            .zip(frames.first())
            .is_none_or(|(last, first)| {
                last.timestamp_seconds - first.timestamp_seconds
                    < f64::from(context.capture_seconds) * 0.9
            })
    {
        bail!(
            "insufficient capture: need 1000 frames and 90% of requested duration; increase --timed"
        );
    }
    let timings = winopt_benchmark::TimingReport::from_metrics(&metrics);
    let display_p95_ms = timings.present_to_display.as_ref().map(|d| d.p95_ms);
    if metrics.iter().any(|m| m.until_displayed_ms.is_some())
        && timings
            .present_to_display
            .as_ref()
            .is_none_or(|d| d.count * 10 < metrics.len() * 9)
    {
        bail!("insufficient MsUntilDisplayed coverage");
    }
    let summary = FpsRecord::from_frames(&frames)
        .context("PresentMon capture contains no valid frame measurements")?;
    let repetition = RepetitionResult {
        display_p95_ms,
        average_fps: summary.average_fps,
        one_percent_low_fps: summary.one_percent_low_fps,
        point_one_percent_low_fps: summary.point_one_percent_low_fps,
        p95_frametime_ms: summary.p95_frametime_ms,
        p99_frametime_ms: summary.p99_frametime_ms,
        frametime_variance_ms2: summary.frametime_variance_ms2,
    };
    let session = BenchmarkSession {
        session_id: format!("{experiment_id}-{phase}-{index:02}"),
        game_name: context
            .process_name
            .map(str::to_owned)
            .or_else(|| context.process_id.map(|pid| format!("PID {pid}"))),
        executable_path: None,
        process_id: context.process_id,
        capture_path: output.display().to_string(),
        captured_at_unix_ms: end,
        duration_seconds: Some(summary.elapsed_seconds),
        resolution: None,
        active_power_plan: Some(power_plan.to_owned()),
        driver_version: None,
        summary: Some(serde_json::to_value(&summary)?),
        validity: json!({
            "valid":true,
            "source":"PresentMon CSV","timings":timings,
            "phase":phase,
            "repetition":index,
            "frame_count":summary.frame_count,
        }),
        capture_start_unix_ms: Some(start),
        capture_end_unix_ms: Some(end),
        median_fps: Some(summary.median_fps),
        p95_frametime_ms: Some(summary.p95_frametime_ms),
        p99_frametime_ms: Some(summary.p99_frametime_ms),
        frametime_variance_ms2: Some(summary.frametime_variance_ms2),
        cpu_timing_metrics: None,
        gpu_timing_metrics: None,
        configuration_snapshot: Some(json!({"active_power_plan":power_plan})),
        experiment_decision: None,
    };
    Ok((session, repetition))
}

fn rollback_power_plan(
    storage: &mut Storage,
    transaction_id: &str,
    original_guid: &str,
    candidate_guid: &str,
) -> Result<Value> {
    let timestamp = unix_ms().unwrap_or(0);
    if let Err(error) = storage.require_rollback(transaction_id, timestamp) {
        storage.mark_failed(transaction_id, timestamp)?;
        return Err(error).context("could not persist the rollback requirement");
    }

    let current = match current_active_plan() {
        Ok(value) => value,
        Err(error) => {
            let _ = storage.mark_failed(transaction_id, timestamp);
            return Err(error).context("cannot inspect active plan before rollback");
        }
    };

    if current.eq_ignore_ascii_case(original_guid) {
        record_power_operation(
            storage,
            transaction_id,
            original_guid,
            candidate_guid,
            Some(json!(original_guid)),
            "restored_verified",
            timestamp,
        )?;
        storage.mark_rolled_back(transaction_id, timestamp)?;
        return Ok(
            json!({"attempted":false,"restored":true,"reason":"original plan is already active"}),
        );
    }

    if !current.eq_ignore_ascii_case(candidate_guid) {
        record_power_operation(
            storage,
            transaction_id,
            original_guid,
            candidate_guid,
            Some(json!(current)),
            "restore_conflict",
            timestamp,
        )?;
        storage.mark_failed(transaction_id, timestamp)?;
        return Ok(json!({
            "attempted":false,"restored":false,
            "reason":"active plan changed independently; refusing to overwrite it",
            "observed_power_plan":current,
        }));
    }

    // Re-check immediately before issuing powercfg /setactive.
    let immediately_before_restore = match current_active_plan() {
        Ok(value) => value,
        Err(error) => {
            storage.mark_failed(transaction_id, timestamp)?;
            return Err(error).context("cannot re-check active plan immediately before rollback");
        }
    };
    if immediately_before_restore.eq_ignore_ascii_case(original_guid) {
        record_power_operation(
            storage,
            transaction_id,
            original_guid,
            candidate_guid,
            Some(json!(original_guid)),
            "restored_verified",
            timestamp,
        )?;
        storage.mark_rolled_back(transaction_id, timestamp)?;
        return Ok(json!({
            "attempted": false,
            "restored": true,
            "reason": "original plan was restored independently before WinOpt rollback",
        }));
    }
    if !immediately_before_restore.eq_ignore_ascii_case(candidate_guid) {
        record_power_operation(
            storage,
            transaction_id,
            original_guid,
            candidate_guid,
            Some(json!(immediately_before_restore)),
            "restore_conflict",
            timestamp,
        )?;
        storage.mark_failed(transaction_id, timestamp)?;
        return Ok(json!({
            "attempted": false,
            "restored": false,
            "reason": "active plan changed independently immediately before rollback; refusing to overwrite it",
            "observed_power_plan": immediately_before_restore,
        }));
    }

    let command_error = set_active(original_guid)
        .err()
        .map(|error| error.to_string());
    let final_active = current_active_plan().ok();
    let restored = final_active
        .as_deref()
        .map(|value| value.eq_ignore_ascii_case(original_guid))
        .unwrap_or(false);
    record_power_operation(
        storage,
        transaction_id,
        original_guid,
        candidate_guid,
        final_active.as_ref().map(|value| json!(value)),
        if restored {
            "restored_verified"
        } else {
            "rollback_failed"
        },
        timestamp,
    )?;
    if restored {
        storage.mark_rolled_back(transaction_id, timestamp)?;
    } else {
        storage.mark_failed(transaction_id, timestamp)?;
    }
    Ok(json!({
        "attempted":true,
        "restored":restored,
        "verified":restored,
        "observed_power_plan":final_active,
        "restore_command_error":command_error,
    }))
}

fn record_power_operation(
    storage: &mut Storage,
    transaction_id: &str,
    original_guid: &str,
    candidate_guid: &str,
    applied: Option<Value>,
    status: &str,
    timestamp: u64,
) -> Result<()> {
    let original = json!(original_guid);
    let proposed = json!(candidate_guid);
    storage.record_setting_operation(
        transaction_id,
        SettingOperationInput {
            setting_id: POWER_SETTING_ID,
            original_value: &original,
            proposed_value: &proposed,
            applied_value: applied.as_ref(),
            status,
            recorded_at_unix_ms: timestamp,
        },
    )?;
    Ok(())
}

fn complete_experiment(
    storage: &mut Storage,
    experiment: &mut ExperimentRecord,
    sessions: &mut [BenchmarkSession],
    decision: Value,
    verification: Value,
    rollback: Option<Value>,
    state: &str,
) -> Result<()> {
    for session in sessions {
        session.experiment_decision = Some(decision.clone());
        storage.record_benchmark_session(session)?;
    }
    experiment.final_decision = Some(decision);
    experiment.verification = Some(verification);
    experiment.rollback = rollback;
    experiment.state = state.to_owned();
    experiment.updated_at_unix_ms = unix_ms()?;
    storage.update_experiment(experiment)?;
    Ok(())
}

fn mark_experiment_failed(
    storage: &mut Storage,
    experiment: &mut ExperimentRecord,
    state: &str,
    reason: &str,
) {
    experiment.state = state.to_owned();
    experiment.final_decision = Some(json!({"decision":"Inconclusive","reason":reason}));
    if let Ok(timestamp) = unix_ms() {
        experiment.updated_at_unix_ms = timestamp;
    }
    let _ = storage.update_experiment(experiment);
}

fn current_active_plan() -> Result<String> {
    get_state()
        .context("failed to inspect Windows power-plan state")?
        .active_guid
        .context("powercfg did not report an active power plan")
}

fn require_approval(args: &[String]) -> Result<()> {
    if !args.iter().any(|argument| argument == "--approved") {
        bail!("experiment execution requires --approved");
    }
    Ok(())
}

fn calibration_repetitions(repetitions: usize) -> usize {
    let count = repetitions.max(4);
    if count & 1 == 0 { count } else { count + 1 }
}

fn required_path(args: &[String], name: &str) -> Result<PathBuf> {
    option(args, name)
        .map(PathBuf::from)
        .with_context(|| format!("{name} requires a file path"))
}

fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str())
        .filter(|value| !value.starts_with("--"))
}

fn unix_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before the Unix epoch")?
        .as_millis()
        .try_into()
        .context("Unix timestamp is out of range")
}

fn unix_nanos() -> Result<u128> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before the Unix epoch")?
        .as_nanos())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counterbalanced_orders_are_balanced_and_finish_on_candidate() {
        for repetitions in 3..=MAX_REPETITIONS {
            let orders = counterbalanced_orders(repetitions, 0x5eed)
                .expect("valid repetition counts should produce an order");
            let original_first = orders
                .iter()
                .filter(|order| **order == PairedCaptureOrder::OriginalThenCandidate)
                .count();
            let candidate_first = repetitions - original_first;

            assert_eq!(orders.len(), repetitions);
            assert!(original_first.abs_diff(candidate_first) <= 1);
            assert_eq!(
                orders.last(),
                Some(&PairedCaptureOrder::OriginalThenCandidate)
            );
        }
    }

    #[test]
    fn counterbalanced_orders_are_reproducible_for_the_same_seed() {
        assert_eq!(
            counterbalanced_orders(7, 42).expect("order should be created"),
            counterbalanced_orders(7, 42).expect("same seed should reproduce order")
        );
        assert_ne!(
            counterbalanced_orders(7, 42).expect("order should be created"),
            counterbalanced_orders(7, 43).expect("different seed should change order")
        );
    }

    #[test]
    fn aa_calibration_uses_at_least_two_complete_pairs() {
        assert_eq!(calibration_repetitions(3), 4);
        assert_eq!(calibration_repetitions(4), 4);
        assert_eq!(calibration_repetitions(5), 6);
        assert_eq!(calibration_repetitions(10), 10);
    }

    #[test]
    fn argument_parser_does_not_consume_a_following_flag_as_a_value() {
        let args = vec![
            "--presentmon".to_owned(),
            "--process-name".to_owned(),
            "game.exe".to_owned(),
        ];
        assert_eq!(option(&args, "--presentmon"), None);
        assert_eq!(option(&args, "--process-name"), Some("game.exe"));
    }
}
