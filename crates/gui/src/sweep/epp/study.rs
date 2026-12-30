use super::{Request, Value};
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

pub(super) fn result(
    request: &Request,
    old: u8,
    bytes: &[u8],
    ru: bool,
    cancelled: bool,
) -> Option<String> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    let id = data["study"].as_str()?;
    let budget = f64::from(request.study_budget?);
    if !id.starts_with("epp-study-")
        || data["until_exit"] != serde_json::json!(request.process)
        || data["original_ac"] != old
        || data["proposed_ac"] != request.target
        || data["verified_final_ac"] != old
        || data["setting_retained"] != false
        || data["max_fps_loss_percent"].as_f64() != Some(budget)
    {
        return None;
    }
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
        let pos = i % 15;
        let candidate = pos.checked_sub(7).is_some_and(|offset| {
            let original_first = winopt_optimizer::epp_pair_order(second)[offset / 2];
            original_first != offset.is_multiple_of(2)
        });
        let transaction = candidate.then(|| format!("{id}-{:02}", i + 1));
        if row["index"] != i + 1
            || row["confirmation"] != second
            || row["candidate"] != candidate
            || row["ac_epp"] != if candidate { request.target } else { old }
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
    use winopt_optimizer::{
        PairedCaptureOrder, PairedRepetitionResult, RepetitionResult, evaluate_with_fps_budget,
    };
    fn request() -> Request {
        Request {
            study_budget: Some(2),
            target: 25,
            seconds: 60,
            database: "test.db".into(),
            recorder: Some("pm.exe".into()),
            process: Some((9, 123, "game.exe".into())),
        }
    }

    #[test]
    fn preview_binds_scope_and_cost() {
        let mut r = request();
        let data = json!({"preview":true,"study":true,"until_exit":r.process,"max_fps_loss_percent":2.0,"max_captures":30,"max_temporary_changes":8,"seconds_per_capture":30,"settle_seconds":5,"keep_setting":false,"balanced_active":true,"ac_power":true,"original_ac":50,"proposed_ac":25});
        let check =
            |r: &Request, v: &Value| super::super::preview(r, &serde_json::to_vec(v).unwrap());
        assert_eq!(check(&r, &data), Some(50));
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
        let read =
            |v: &Value, cancel| result(&r, 50, &serde_json::to_vec(v).unwrap(), false, cancel);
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
        let mut bad = data;
        bad["captures"][8]["transaction"] = Value::Null;
        assert!(read(&bad, false).is_none());
    }
}
