//! Bisdorff (2004) Concordant Outranking with Multiple Criteria of Ordinal Significance.
//!
//! Evaluates whether alternative `a` robustly outranks `b` across ALL valid cardinal weight
//! vectors compatible with the user's purely ORDINAL priority ranking of criteria, while
//! honoring indifference (q), strict preference (p), and hard veto (v) thresholds.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutrankingTruth {
    True,
    False,
    Undetermined,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrdinalCriterion {
    pub id: String,
    /// 1 = highest priority criterion; ties permitted.
    pub ordinal_rank: u32,
    pub higher_is_better: bool,
    pub indifference_q: f64,
    pub preference_p: f64,
    pub veto_v: Option<f64>,
}

impl OrdinalCriterion {
    pub fn signed_diff(&self, val_a: f64, val_b: f64) -> f64 {
        if self.higher_is_better {
            val_a - val_b
        } else {
            val_b - val_a
        }
    }

    pub fn local_credibility(&self, val_a: f64, val_b: f64) -> f64 {
        let delta = self.signed_diff(val_a, val_b);
        if delta >= -self.indifference_q {
            return 1.0;
        }
        if delta <= -self.preference_p {
            return 0.0;
        }
        let span = self.preference_p - self.indifference_q;
        if span <= 0.0 {
            0.0
        } else {
            (self.preference_p + delta) / span
        }
    }

    pub fn triggers_veto(&self, val_a: f64, val_b: f64) -> bool {
        self.veto_v
            .is_some_and(|v| self.signed_diff(val_a, val_b) <= -v)
    }
}

pub fn evaluate_outranking(
    criteria: &[OrdinalCriterion],
    perf_a: &BTreeMap<String, f64>,
    perf_b: &BTreeMap<String, f64>,
) -> OutrankingTruth {
    if criteria.is_empty() {
        return OutrankingTruth::Undetermined;
    }

    for crit in criteria {
        if crit.triggers_veto(perf_a[&crit.id], perf_b[&crit.id]) {
            return OutrankingTruth::False;
        }
    }

    let mut by_rank: BTreeMap<u32, Vec<f64>> = BTreeMap::new();
    for crit in criteria {
        let cred = crit.local_credibility(perf_a[&crit.id], perf_b[&crit.id]);
        by_rank.entry(crit.ordinal_rank).or_default().push(cred);
    }

    let mut min_prefix = f64::INFINITY;
    let mut max_prefix = f64::NEG_INFINITY;
    let mut running_min: Vec<f64> = Vec::new();
    let mut running_max: Vec<f64> = Vec::new();

    for mut block in by_rank.into_values() {
        block.sort_by(|a, b| a.total_cmp(b));
        for &val in &block {
            running_min.push(val);
            let mean = running_min.iter().sum::<f64>() / running_min.len() as f64;
            min_prefix = min_prefix.min(mean);
        }
        for &val in block.iter().rev() {
            running_max.push(val);
            let mean = running_max.iter().sum::<f64>() / running_max.len() as f64;
            max_prefix = max_prefix.max(mean);
        }
    }

    if min_prefix > 0.5 {
        OutrankingTruth::True
    } else if max_prefix < 0.5 {
        OutrankingTruth::False
    } else {
        OutrankingTruth::Undetermined
    }
}
