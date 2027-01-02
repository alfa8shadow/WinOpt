//! An explicitly requested comparison of one AC EPP value on Balanced.
//! Each candidate capture is its own journalled, verified temporary trial.
use super::{GameProcess, Storage, Trial, allowed, capture, epp, pair, unix_ms};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{fs, io::Write, path::Path, time::Duration};
use winopt_benchmark::TrialSeries;
use winopt_optimizer::{
    ControlNoise, ExperimentDecision, PairedCaptureOrder, PairedRepetitionResult,
    PairedStatisticalExperimentDecision as Analysis, RepetitionResult, evaluate_with_fps_budget,
};

pub(super) const SETTLE_SECONDS: u64 = 5;
pub(super) const MAX_CAPTURES: usize = 30;
const RESAMPLES: usize = 5_000;

fn pass(
    measure: &mut impl FnMut(bool) -> Result<RepetitionResult>,
    repeat: bool,
    budget: f64,
    seed: u64,
) -> Result<Analysis> {
    let baseline = (0..3).map(|_| measure(false)).collect::<Result<Vec<_>>>()?;
    let aa = (0..4).map(|_| measure(false)).collect::<Result<Vec<_>>>()?;
    let controls = ControlNoise::assess(&baseline, &aa)?;
    ensure!(
        controls.acceptable(),
        "Unstable A/A controls. No candidate attempted in this pass. Noise in percent: {}",
        serde_json::to_string(&controls)?
    );
    let mut pairs = Vec::new();
    // Equal A/B and B/A counts. Reverse the order in the confirmation pass.
    for original_first in winopt_optimizer::epp_pair_order(repeat) {
        let (original, candidate, capture_order) = if original_first {
            (
                measure(false)?,
                measure(true)?,
                PairedCaptureOrder::OriginalThenCandidate,
            )
        } else {
            let b = measure(true)?;
            (
                measure(false)?,
                b,
                PairedCaptureOrder::CandidateThenOriginal,
            )
        };
        pairs.push(PairedRepetitionResult {
            original,
            candidate,
            capture_order,
        });
    }
    Ok(evaluate_with_fps_budget(
        &baseline, &aa, &pairs, RESAMPLES, seed, budget,
    )?)
}

fn evaluate(
    mut measure: impl FnMut(bool) -> Result<RepetitionResult>,
    budget: f64,
    seed: u64,
) -> Result<(Analysis, Option<Analysis>)> {
    let first = pass(&mut measure, false, budget, seed)?;
    let confirmation = (first.decision == ExperimentDecision::Keep)
        .then(|| pass(&mut measure, true, budget, seed.wrapping_add(100)))
        .transpose()?;
    Ok((first, confirmation))
}

/// A failed trial must never be treated as restored just because the setting
/// happens to match again. Only Trial::run success proves journal completion.
#[derive(Default)]
struct Progress {
    completed: usize,
    unresolved: bool,
}

impl Progress {
    fn trial(&mut self, run: impl FnOnce() -> Result<()>) -> Result<()> {
        self.unresolved = true;
        run()?;
        self.unresolved = false;
        self.completed += 1;
        Ok(())
    }

    fn verified(&self, original: u8, journal_clean: bool, observed: Option<u8>) -> bool {
        !self.unresolved && journal_clean && observed == Some(original)
    }
}

pub(super) fn run(
    db: &mut Storage,
    exe: &Path,
    game: &GameProcess,
    original: u8,
    proposed: u8,
    class1: Option<(u8, u8)>,
    budget: f64,
) -> Result<()> {
    let (original1, proposed1) = class1.unzip();
    let seed = unix_ms()?;
    let id = format!("epp-study-{seed}-{}", std::process::id());
    let dir = Path::new("winopt-captures").join(&id);
    fs::create_dir_all("winopt-captures")?;
    fs::create_dir(&dir)?;
    let mut progress = Progress::default();
    let series = TrialSeries::default();
    let mut records = Vec::new();
    let ready =
        || allowed() && game.verify().is_ok() && crate::focus::foreground(game.pid) == Some(true);
    let measure = |candidate| -> Result<RepetitionResult> {
        ensure!(
            ready() && super::matches_epp(original, original1)?,
            "Game, focus, AC power, plan or EPP changed"
        );
        let index = records.len() + 1;
        let value = if candidate { proposed } else { original };
        let second = if candidate { proposed1 } else { original1 };
        let path = dir.join(format!("{index:02}-ac-{value}.csv"));
        let transaction = candidate.then(|| format!("{id}-{index:02}"));
        writeln!(
            std::io::stderr(),
            "{id} · capture {index}/{MAX_CAPTURES} · AC EPP {value}"
        )?;
        let record = || -> Result<()> {
            for _ in 0..SETTLE_SECONDS * 2 {
                ensure!(ready(), "Game, focus or power changed during settling");
                std::thread::sleep(Duration::from_millis(500));
            }
            capture(exe, &path, game, value, second)
        };
        if let Some(trial_id) = &transaction {
            let started_ms = unix_ms()?;
            let mut outcome = None;
            progress.trial(|| {
                Trial {
                    id: trial_id,
                    original,
                    proposed,
                    started_ms,
                }
                .run_with_classes(
                    db,
                    ready,
                    || outcome = Some(record()),
                    || unix_ms().unwrap_or(started_ms),
                    None,
                    original1.zip(proposed1),
                )
                .with_context(|| format!("Inspect the recovery journal for {trial_id}"))
            })?;
            // Only propagate recorder errors or read CSV after verified restoration.
            outcome.context("trial ended before recording")??;
        } else {
            record()?;
        }
        ensure!(
            ready() && super::matches_epp(original, original1)?,
            "Original AC EPP, game or power no longer verified"
        );
        let sample = pair::read(&path, game.pid, &series)?.repetition()?;
        let phase = match (index - 1) % (MAX_CAPTURES / 2) {
            0..=2 => "baseline",
            3..=6 => "aa",
            _ => "paired",
        };
        records.push(json!({
            "index":index, "confirmation":index > MAX_CAPTURES / 2, "phase":phase,
            "candidate":candidate, "ac_epp":value,"ac_epp1":second, "csv":path, "transaction":transaction,
            "metrics":sample
        }));
        Ok(sample)
    };
    let result = (|| -> Result<_> {
        crate::focus::await_game(game.pid)?;
        let analyses = evaluate(measure, budget, seed)?;
        ensure!(
            ready() && super::matches_epp(original, original1)?,
            "Final AC EPP or game state changed"
        );
        Ok(analyses)
    })();
    let (first, confirmation) = match result {
        Ok(pair) => pair,
        Err(error) => {
            // Cancellation makes ready() false. Verify the setting itself and
            // the journal independently, without a second restore attempt.
            if progress.verified(
                original,
                db.pending_transactions().is_ok_and(|v| v.is_empty()),
                epp::read().ok(),
            ) && original1.is_none_or(|v| epp::read_class1().ok() == Some(v))
            {
                let event = json!({
                    "event":"study_stopped","study":id,"until_exit":[game.pid,game.started,game.name],
                    "original_ac":original,"proposed_ac":proposed,"max_fps_loss_percent":budget,
                    "verified_final_ac":original,"current_ac1":original1,"proposed_ac1":proposed1,"verified_final_ac1":original1,"setting_retained":false,"journal_clear":true,
                    "completed_trials":progress.completed,"accepted_captures":records.len(),
                    "cancelled":crate::cancelled(),"reason":format!("{error:#}")
                });
                writeln!(std::io::stdout(), "{event}")?;
                return Err(error).context(format!(
                    "Study {id} stopped. Original AC EPP {original} verified."
                ));
            }
            return Err(error).context(format!(
                "Study {id} stopped. Check the journal and CSV files in {}",
                dir.display()
            ));
        }
    };
    let confirmed = confirmation.as_ref().is_some_and(|b| first.confirms(b));
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "study":id,"until_exit":[game.pid,game.started,game.name],"original_ac":original,"proposed_ac":proposed,"verified_final_ac":original,"current_ac1":original1,"proposed_ac1":proposed1,"verified_final_ac1":original1,
            "max_fps_loss_percent":budget,"bootstrap_resamples":RESAMPLES,"seed":seed,
            "first":first,"confirmation":confirmation,"confirmed_gain":confirmed,
            "setting_retained":false,"captures":records
        }))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_study_requires_verified_trials_clean_history_and_fresh_readback() {
        let mut state = Progress::default();
        assert!(state.verified(40, true, Some(40)));
        state.trial(|| Ok(())).unwrap();
        assert_eq!(state.completed, 1);
        assert!(state.verified(40, true, Some(40)));
        assert!(!state.verified(40, false, Some(40)));
        assert!(!state.verified(40, true, None));
        assert!(!state.verified(40, true, Some(20)));
        assert!(state.trial(|| anyhow::bail!("rollback failed")).is_err());
        assert_eq!(state.completed, 1);
        assert!(!state.verified(40, true, Some(40)));
    }

    fn sample(gain: bool) -> RepetitionResult {
        RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: Some(8.),
            display_from_cpu: false,
            average_fps: if gain { 108. } else { 100. },
            one_percent_low_fps: if gain { 80. } else { 75. },
            point_one_percent_low_fps: 60.,
            p95_frametime_ms: 12.,
            p99_frametime_ms: 15.,
            frametime_variance_ms2: 2.,
        }
    }

    #[test]
    fn study_has_separate_preview_and_explicit_budget() {
        let options = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let base = "24 --until-exit 10 5 game.exe --measure-presentmon recorder.exe --study";
        let args = options(base);
        let parsed = super::super::parse(&args).unwrap();
        assert_eq!(parsed.study_budget, Some(1.));
        assert!(parsed.approval.is_none());
        let approved = options(&format!(
            "{base} --approved --expected-ac 45 --database local.db --max-fps-loss 10"
        ));
        let parsed = super::super::parse(&approved).unwrap();
        assert_eq!(parsed.approval, Some((45, "local.db")));
        assert_eq!(parsed.study_budget, Some(10.));
        for suffix in [
            "--approved",
            "--study",
            "--seconds 600",
            "--max-fps-loss NaN",
            "--max-fps-loss 11",
            "--max-fps-loss 1 --max-fps-loss 2",
        ] {
            assert!(super::super::parse(&options(&format!("{base} {suffix}"))).is_err());
        }
        for args in ["24 --study", "24 --max-fps-loss 5"] {
            assert!(super::super::parse(&options(args)).is_err());
        }
    }

    #[test]
    fn fresh_controls_and_reversed_order_confirm_a_shared_gain() {
        let mut order = Vec::new();
        let (first, second) = evaluate(
            |b| {
                order.push(b);
                Ok(sample(b))
            },
            1.,
            1,
        )
        .unwrap();
        assert!(first.confirms(&second.unwrap()));
        assert_eq!(order.len(), MAX_CAPTURES);
        for pass in order.as_chunks::<15>().0 {
            assert!(pass[..7].iter().all(|b| !*b));
            assert_eq!(pass.iter().filter(|b| **b).count(), 4);
            for pair in pass[7..].as_chunks::<2>().0 {
                assert_ne!(pair[0], pair[1]);
            }
        }
        assert!(order[7..15].iter().zip(&order[22..]).all(|(a, b)| a != b));
    }

    #[test]
    fn stop_before_candidate_on_noise_and_never_continue_after_an_error() {
        let mut calls: usize = 0;
        let result = evaluate(
            |b| {
                assert!(!b);
                calls += 1;
                Ok(sample(calls.is_multiple_of(2)))
            },
            1.,
            1,
        );
        assert!(result.is_err());
        assert_eq!(calls, 7);
        let mut attempts = 0;
        assert!(
            evaluate(
                |b| {
                    if b {
                        attempts += 1;
                        anyhow::bail!("restore unverified")
                    }
                    Ok(sample(false))
                },
                1.,
                1
            )
            .is_err()
        );
        assert_eq!(attempts, 1);
        let (neutral, confirmation) = evaluate(|_| Ok(sample(false)), 1., 1).unwrap();
        assert_eq!(neutral.decision, ExperimentDecision::Inconclusive);
        assert!(confirmation.is_none());
    }

    #[test]
    fn different_gains_or_a_changed_display_origin_do_not_confirm() {
        let mut index = 0;
        let (a, b) = evaluate(
            |candidate| {
                index += 1;
                let mut r = sample(candidate && index <= 15);
                if candidate && index > 15 {
                    r.display_p95_ms = Some(6.);
                }
                Ok(r)
            },
            1.,
            1,
        )
        .unwrap();
        let b = b.unwrap();
        assert_eq!(b.decision, ExperimentDecision::Keep);
        assert!(!a.confirms(&b));
        let mut changed = a.clone();
        changed.display_from_cpu = true;
        assert!(!a.confirms(&changed));
    }
}
