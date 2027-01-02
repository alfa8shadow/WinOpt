use super::{EppOriginal, Request, Value};
use winopt_optimizer::{ExperimentDecision, PairedStatisticalExperimentDecision as Analysis};

fn summary(a: &Analysis, ru: bool) -> String {
    let fps = a.average_fps_delta.median;
    let low = a.low_fps_delta.median;
    let p99 = a.p99_frametime_delta.median;
    let mut line = format!("FPS {fps:+.1}% · 1% Low {low:+.1}% · P99 {p99:+.1}%");
    if let Some(display) = a.display_p95_delta {
        let name = match (ru, a.display_from_cpu) {
            (true, true) => "CPU → показ",
            (true, false) => "Present → показ",
            (false, true) => "CPU → display",
            (false, false) => "Present → display",
        };
        line.push_str(&format!(" · {name} P95 {:+.1}%", display.median));
    }
    line
}

fn validate<'a>(request: &Request, old: EppOriginal, data: &'a Value) -> Option<(&'a str, f64)> {
    let id = data["study"].as_str()?;
    let budget = f64::from(request.study_budget?);
    if !id.starts_with("epp-study-")
        || data["until_exit"] != serde_json::json!(request.process)
        || data["original_ac"] != old.base
        || data["current_ac1"] != serde_json::json!(old.class1)
        || data["proposed_ac1"] != serde_json::json!(request.targets(old).1)
        || data["verified_final_ac1"] != serde_json::json!(old.class1)
        || data["proposed_ac"] != request.targets(old).0
        || data["verified_final_ac"] != old.base
        || data["setting_retained"] != false
        || data["max_fps_loss_percent"].as_f64() != Some(budget)
    {
        return None;
    }
    Some((id, budget))
}

fn is_candidate(i: usize) -> bool {
    let second = i >= 15;
    let pos = i % 15;
    pos.checked_sub(7).is_some_and(|offset| {
        let original_first = winopt_optimizer::epp_pair_order(second)[offset / 2];
        original_first != offset.is_multiple_of(2)
    })
}

pub(super) fn stopped(
    request: &Request,
    old: EppOriginal,
    bytes: &[u8],
    ru: bool,
) -> Option<String> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    validate(request, old, &data)?;
    let count = data["completed_trials"].as_u64()?;
    let accepted = data["accepted_captures"].as_u64()?;
    let cancelled = data["cancelled"].as_bool()?;
    if data["event"] != "study_stopped"
        || data["journal_clear"] != true
        || count > 8
        || accepted > 30
        || data.get("confirmed_gain").is_some()
    {
        return None;
    }
    // A verified rollback may precede a failed CSV import for the next capture.
    let accepted = accepted as usize;
    let expected = (0..accepted).filter(|&i| is_candidate(i)).count() as u64;
    if count != expected && !(accepted < 30 && is_candidate(accepted) && count == expected + 1) {
        return None;
    }
    let reason = data["reason"].as_str()?;
    let mut message = match (ru, cancelled) {
        (true, true) => "Исследование отменено.",
        (true, false) => "Исследование остановлено.",
        (false, true) => "Study cancelled.",
        (false, false) => "Study stopped.",
    }
    .to_owned();
    if ru {
        message.push_str(&format!(" Проверен исходный EPP {old}. Принято записей — {accepted}, проверено откатов — {count}."));
    } else {
        message.push_str(&format!(
            " Original EPP {old} verified. Accepted captures {accepted}, verified restores {count}."
        ));
    }
    if !cancelled {
        message.push(' ');
        message.push_str(reason);
    }
    Some(message)
}

pub(super) fn result(
    request: &Request,
    old: EppOriginal,
    bytes: &[u8],
    ru: bool,
    cancelled: bool,
) -> Option<String> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    let (id, budget) = validate(request, old, &data)?;
    let first: Analysis = serde_json::from_value(data["first"].clone()).ok()?;
    let repeat: Option<Analysis> =
        serde_json::from_value(data.get("confirmation")?.clone()).ok()?;
    let records = data["captures"].as_array()?;
    if repeat.is_some() != (first.decision == ExperimentDecision::Keep)
        || records.len() != if repeat.is_some() { 30 } else { 15 }
    {
        return None;
    }
    for (i, row) in records.iter().enumerate() {
        let second = i >= 15;
        let candidate = is_candidate(i);
        let transaction = candidate.then(|| format!("{id}-{:02}", i + 1));
        if row["index"] != i + 1
            || row["confirmation"] != second
            || row["candidate"] != candidate
            || row["ac_epp"]
                != if candidate {
                    request.targets(old).0
                } else {
                    old.base
                }
            || row["ac_epp1"]
                != if candidate {
                    serde_json::json!(request.targets(old).1)
                } else {
                    serde_json::json!(old.class1)
                }
            || row.get("transaction")? != &serde_json::json!(transaction)
        {
            return None;
        }
    }
    if std::iter::once(&first).chain(&repeat).any(|a| {
        a.paired_blocks != 4
            || a.sample_count_baseline != 3
            || !(0.0..=budget).contains(&a.allowed_fps_loss_percent)
    }) {
        return None;
    }
    let confirmed = repeat.as_ref().is_some_and(|b| first.confirms(b));
    if data["confirmed_gain"] != confirmed {
        return None;
    }
    if cancelled {
        return Some(if ru {
            format!("Проверен исходный EPP {old}.")
        } else {
            format!("Original EPP {old} verified.")
        });
    }
    let verdict = match (ru, confirmed) {
        (true, true) => "Улучшение повторилось в обеих сериях.",
        (true, false) => "Повторяемое улучшение не подтверждено.",
        (false, true) => "The gain repeated in both passes.",
        (false, false) => "No repeatable gain confirmed.",
    };
    let mut text = if ru {
        format!("{verdict} Восстановлен EPP {old}.\nМедианные изменения относительно исходного EPP")
    } else {
        format!("{verdict} Restored EPP {old}.\nMedian changes from the original EPP")
    };
    for (i, a) in std::iter::once(&first).chain(&repeat).enumerate() {
        text.push_str(&format!("\n{} · {}", i + 1, summary(a, ru)));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ORIGINAL: EppOriginal = EppOriginal {
        base: 50,
        class1: None,
    };
    use winopt_optimizer::{
        PairedCaptureOrder, PairedRepetitionResult, RepetitionResult, evaluate_with_fps_budget,
    };
    fn request() -> Request {
        Request {
            p_cap: None,
            study_budget: Some(2),
            target: 25,
            seconds: 60,
            database: "test.db".into(),
            recorder: Some("pm.exe".into()),
            process: Some((9, 123, "game.exe".into())),
        }
    }

    #[test]
    fn cancelled_study_never_implies_a_gain_or_accepts_unverified_recovery() {
        let r = request();
        let data = json!({"event":"study_stopped","study":"epp-study-test","until_exit":r.process,
        "max_fps_loss_percent":2.0,"original_ac":50,"proposed_ac":25,"verified_final_ac":50,
        "setting_retained":false,"journal_clear":true,"completed_trials":1,"accepted_captures":8,
        "cancelled":true,"reason":"interrupted"});
        let read = |data: &Value| stopped(&r, ORIGINAL, &serde_json::to_vec(data).unwrap(), true);
        let text = read(&data).unwrap();
        assert!(
            text.contains("отменено") && text.contains("EPP 50") && !text.contains("interrupted")
        );
        for key in [
            "verified_final_ac",
            "journal_clear",
            "cancelled",
            "until_exit",
            "event",
            "completed_trials",
        ] {
            let mut bad = data.clone();
            bad[key] = Value::Null;
            assert!(read(&bad).is_none());
        }
        let mut inconsistent = data.clone();
        inconsistent["accepted_captures"] = 7.into();
        assert!(read(&inconsistent).is_none());
        inconsistent["accepted_captures"] = 30.into();
        assert!(read(&inconsistent).is_none());
        inconsistent["completed_trials"] = 8.into();
        assert!(read(&inconsistent).is_some());
        let mut failed = data.clone();
        failed["cancelled"] = false.into();
        assert!(read(&failed).unwrap().contains("interrupted"));
        failed["confirmed_gain"] = true.into();
        assert!(read(&failed).is_none());
    }

    #[test]
    fn preview_binds_scope_and_cost() {
        let mut r = request();
        let data = json!({"preview":true,"study":true,"until_exit":r.process,"max_fps_loss_percent":2.0,"max_captures":30,"max_temporary_changes":8,"seconds_per_capture":30,"settle_seconds":5,"keep_setting":false,"balanced_active":true,"ac_power":true,"original_ac":50,"proposed_ac":25,"class1_required":false});
        let check =
            |r: &Request, v: &Value| super::super::preview(r, &serde_json::to_vec(v).unwrap());
        assert_eq!(check(&r, &data), Some(ORIGINAL));
        for key in [
            "max_fps_loss_percent",
            "max_captures",
            "max_temporary_changes",
            "keep_setting",
            "until_exit",
            "study",
            "ac_power",
            "settle_seconds",
        ] {
            let mut bad = data.clone();
            bad[key] = Value::Null;
            assert_eq!(check(&r, &bad), None);
        }
        r.study_budget = None;
        assert_eq!(check(&r, &data), None);
    }

    #[test]
    fn require_complete_matching_restored_passes_before_showing_a_gain() {
        let r = request();
        let original = RepetitionResult {
            input_timing: None,
            click_timing: None,
            display_p95_ms: Some(8.),
            display_from_cpu: false,
            average_fps: 100.,
            one_percent_low_fps: 75.,
            point_one_percent_low_fps: 60.,
            p95_frametime_ms: 12.,
            p99_frametime_ms: 15.,
            frametime_variance_ms2: 2.,
        };
        let candidate = RepetitionResult {
            average_fps: 108.,
            one_percent_low_fps: 80.,
            ..original
        };
        let pairs = winopt_optimizer::epp_pair_order(false).map(|a| PairedRepetitionResult {
            original,
            candidate,
            capture_order: if a {
                PairedCaptureOrder::OriginalThenCandidate
            } else {
                PairedCaptureOrder::CandidateThenOriginal
            },
        });
        let analysis =
            evaluate_with_fps_budget(&[original; 3], &[original; 4], &pairs, 1000, 1, 2.).unwrap();
        let records:Vec<_>=(1..=30).map(|i|{
            let b=matches!(i,9|10|12|15|23|26|28|29);
            json!({"index":i,"confirmation":i>15,"candidate":b,"ac_epp":if b{25}else{50},"transaction":b.then(||format!("epp-study-test-{i:02}"))})
        }).collect();
        let data = json!({"study":"epp-study-test","until_exit":r.process,"original_ac":50,"proposed_ac":25,"max_fps_loss_percent":2.0,"verified_final_ac":50,"setting_retained":false,"confirmed_gain":true,"first":analysis,"confirmation":analysis,"captures":records});
        let read = |v: &Value, cancel| {
            result(&r, ORIGINAL, &serde_json::to_vec(v).unwrap(), false, cancel)
        };
        assert!(read(&data, false).unwrap().contains("repeated"));
        assert!(!read(&data, true).unwrap().contains("repeated"));
        for key in [
            "verified_final_ac",
            "original_ac",
            "until_exit",
            "confirmation",
            "confirmed_gain",
            "setting_retained",
            "max_fps_loss_percent",
        ] {
            let mut bad = data.clone();
            bad[key] = Value::Null;
            assert!(read(&bad, false).is_none());
        }
        let mut hybrid = data.clone();
        let both = EppOriginal {
            base: 50,
            class1: Some(33),
        };
        let check = |v: &Value| result(&r, both, &serde_json::to_vec(v).unwrap(), false, false);
        hybrid["current_ac1"] = 33.into();
        hybrid["proposed_ac1"] = r.target.into();
        hybrid["verified_final_ac1"] = 33.into();
        assert!(check(&hybrid).is_none());
        for capture in hybrid["captures"].as_array_mut().unwrap() {
            capture["ac_epp1"] = if capture["candidate"] == true {
                r.target
            } else {
                33
            }
            .into();
        }
        assert!(check(&hybrid).is_some());
        let split = Request {
            p_cap: Some(15),
            ..r.clone()
        };
        let mut trial = hybrid.clone();
        trial["proposed_ac"] = 100.into();
        trial["proposed_ac1"] = 15.into();
        for row in trial["captures"].as_array_mut().unwrap() {
            if row["candidate"] == true {
                row["ac_epp"] = 100.into();
                row["ac_epp1"] = 15.into();
            }
        }
        let bytes = serde_json::to_vec(&trial).unwrap();
        assert!(result(&split, both, &bytes, false, false).is_some());
        assert!(check(&trial).is_none());
        hybrid["verified_final_ac1"] = 50.into();
        assert!(check(&hybrid).is_none());
        hybrid["verified_final_ac1"] = 33.into();
        hybrid["captures"][8]["ac_epp1"] = 33.into();
        assert!(check(&hybrid).is_none());
        let mut bad = data;
        bad["captures"][8]["transaction"] = Value::Null;
        assert!(read(&bad, false).is_none());
    }
}
