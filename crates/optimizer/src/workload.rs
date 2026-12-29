use super::{
    AnalysisError, BootstrapEstimate, ExperimentDecision, bootstrap_paired_median, percent_change,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Goal {
    Minimize,
    Maximize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metric {
    name: String,
    goal: Goal,
    aa: Vec<[f64; 2]>,
    pairs: Vec<[f64; 2]>,
}

#[derive(Serialize)]
pub struct Evidence {
    name: String,
    noise_percent: f64,
    improvement_percent: BootstrapEstimate,
}

#[derive(Serialize)]
pub struct Comparison {
    pub decision: ExperimentDecision,
    pub primary: String,
    pub metrics: Vec<Evidence>,
}

/// First metric is the preselected objective. Every other metric is a guardrail.
pub fn compare(metrics: &[Metric]) -> Result<Comparison, AnalysisError> {
    let primary = metrics.first().ok_or(AnalysisError::InvalidComparison)?;
    let blocks = primary.pairs.len();
    if blocks < 5 || primary.aa.len() < 3 {
        return Err(AnalysisError::InsufficientBlocks);
    }
    let mut evidence = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for metric in metrics {
        if metric.name.trim().is_empty()
            || !names.insert(metric.name.trim())
            || metric.pairs.len() != blocks
            || metric.aa.len() != primary.aa.len()
        {
            return Err(AnalysisError::InvalidComparison);
        }
        let changes = |pairs: &[[f64; 2]]| {
            pairs
                .iter()
                .map(|&[a, b]| {
                    if !(a > 0.0 && b > 0.0 && a.is_finite() && b.is_finite()) {
                        return Err(AnalysisError::InvalidMeasurement);
                    }
                    let change = percent_change(a, b)?;
                    if !change.is_finite() {
                        return Err(AnalysisError::InvalidMeasurement);
                    }
                    Ok(match metric.goal {
                        Goal::Minimize => -change,
                        Goal::Maximize => change,
                    })
                })
                .collect::<Result<Vec<_>, AnalysisError>>()
        };
        let noise_percent = changes(&metric.aa)?
            .into_iter()
            .map(f64::abs)
            .fold(0., f64::max);
        let improvement_percent = bootstrap_paired_median(&changes(&metric.pairs)?, 5000, 42)?;
        evidence.push(Evidence {
            name: metric.name.clone(),
            noise_percent,
            improvement_percent,
        });
    }
    let decision = if evidence
        .iter()
        .any(|e| e.improvement_percent.upper_95 < -2.0)
    {
        ExperimentDecision::Rollback
    } else if evidence[0].improvement_percent.lower_95 > 2.0 + evidence[0].noise_percent
        && evidence
            .iter()
            .all(|e| e.noise_percent <= 5.0 && e.improvement_percent.lower_95 >= -2.0)
    {
        ExperimentDecision::Keep
    } else {
        ExperimentDecision::Inconclusive
    };
    Ok(Comparison {
        decision,
        primary: primary.name.clone(),
        metrics: evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lower_latency_requires_stable_throughput() {
        let mut data = [
            Metric {
                name: "rtt_ms".into(),
                goal: Goal::Minimize,
                aa: vec![[20., 20.]; 3],
                pairs: vec![[20., 17.]; 5],
            },
            Metric {
                name: "mbps".into(),
                goal: Goal::Maximize,
                aa: vec![[80., 80.]; 3],
                pairs: vec![[80., 80.]; 5],
            },
        ];
        assert_eq!(compare(&data).unwrap().decision, ExperimentDecision::Keep);
        data[1].pairs.fill([80., 60.]);
        assert_eq!(
            compare(&data).unwrap().decision,
            ExperimentDecision::Rollback
        );
        data[1].pairs.pop();
        assert!(compare(&data).is_err());
    }
}
