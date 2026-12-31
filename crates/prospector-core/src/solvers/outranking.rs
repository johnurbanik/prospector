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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VetoTrigger {
    pub candidate: String,
    pub rival: String,
    pub criterion: String,
    pub signed_deficit: f64,
    pub veto_threshold: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StakeholderOutrankingView {
    pub stakeholder: String,
    pub kernel: Vec<String>,
    pub strictly_dominated: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutrankingMatrixRequest {
    pub criteria: Vec<OrdinalCriterion>,
    /// `alternative_id -> { criterion_id -> score }`.
    pub alternatives: BTreeMap<String, BTreeMap<String, f64>>,
    /// Optional per-stakeholder ordinal priority overrides (`stakeholder -> { criterion_id -> ordinal_rank }`),
    /// e.g. two travelers or product leads with different priorities over the same measured options.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stakeholder_ranks: BTreeMap<String, BTreeMap<String, u32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutrankingMatrixResult {
    /// Alternatives that are strictly outranked (`b` True over `a` and NOT `a` True over `b`) by zero rivals.
    pub pareto_kernel: Vec<String>,
    /// Alternatives strictly outranked by at least one rival across all compatible weight vectors.
    pub strictly_outranked: Vec<String>,
    /// Pairs `[a, b]` inside the kernel that are genuinely incomparable (preserving pluralistic human choice).
    pub incomparable_kernel_pairs: Vec<[String; 2]>,
    /// Pairwise 3-valued truth table `a -> { b -> "true" | "false" | "undetermined" }`.
    pub pairwise: BTreeMap<String, BTreeMap<String, OutrankingTruth>>,
    /// All hard dealbreaker vetoes triggered across candidate comparisons.
    pub veto_triggers: Vec<VetoTrigger>,
    /// Optional multi-stakeholder kernel breakdown & consensus intersection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stakeholder_views: Vec<StakeholderOutrankingView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consensus_kernel: Option<Vec<String>>,
}

pub fn analyze_outranking_matrix(
    req: &OutrankingMatrixRequest,
) -> Result<OutrankingMatrixResult, String> {
    if req.criteria.is_empty() {
        return Err("Supply at least one criterion in `criteria`.".into());
    }
    if req.alternatives.len() < 2 {
        return Err("Supply at least two alternatives in `alternatives`.".into());
    }
    for crit in &req.criteria {
        if !crit.indifference_q.is_finite()
            || !crit.preference_p.is_finite()
            || crit.indifference_q < 0.0
            || crit.preference_p < crit.indifference_q
        {
            return Err(format!(
                "Criterion '{}' needs finite 0 <= indifference_q <= preference_p.",
                crit.id
            ));
        }
        if let Some(v) = crit.veto_v
            && (!v.is_finite() || v < crit.preference_p)
        {
            return Err(format!(
                "Criterion '{}' veto_v must be finite and >= preference_p.",
                crit.id
            ));
        }
        for (alt_id, perf) in &req.alternatives {
            match perf.get(&crit.id) {
                Some(val) if val.is_finite() => {}
                _ => {
                    return Err(format!(
                        "Alternative '{alt_id}' is missing finite score for criterion '{}'.",
                        crit.id
                    ));
                }
            }
        }
    }

    let eval_with_criteria = |crits: &[OrdinalCriterion]| {
        let ids: Vec<String> = req.alternatives.keys().cloned().collect();
        let mut pairwise: BTreeMap<String, BTreeMap<String, OutrankingTruth>> = BTreeMap::new();
        let mut vetoes = Vec::new();
        for a in &ids {
            let mut row = BTreeMap::new();
            for b in &ids {
                if a == b {
                    row.insert(b.clone(), OutrankingTruth::True);
                    continue;
                }
                let pa = &req.alternatives[a];
                let pb = &req.alternatives[b];
                for c in crits {
                    if c.triggers_veto(pa[&c.id], pb[&c.id])
                        && let Some(vv) = c.veto_v
                    {
                        vetoes.push(VetoTrigger {
                            candidate: a.clone(),
                            rival: b.clone(),
                            criterion: c.id.clone(),
                            signed_deficit: (c.signed_diff(pa[&c.id], pb[&c.id]) * 1e4).round()
                                / 1e4,
                            veto_threshold: vv,
                        });
                    }
                }
                row.insert(b.clone(), evaluate_outranking(crits, pa, pb));
            }
            pairwise.insert(a.clone(), row);
        }
        let mut kernel = Vec::new();
        let mut dominated = Vec::new();
        for a in &ids {
            let beaten = ids.iter().any(|b| {
                b != a
                    && pairwise[b][a] == OutrankingTruth::True
                    && pairwise[a][b] != OutrankingTruth::True
            });
            if beaten {
                dominated.push(a.clone());
            } else {
                kernel.push(a.clone());
            }
        }
        let mut incomp = Vec::new();
        for (i, a) in kernel.iter().enumerate() {
            for b in kernel.iter().skip(i + 1) {
                if pairwise[a][b] != OutrankingTruth::True && pairwise[b][a] != OutrankingTruth::True
                {
                    incomp.push([a.clone(), b.clone()]);
                }
            }
        }
        (kernel, dominated, incomp, pairwise, vetoes)
    };

    let (pareto_kernel, strictly_outranked, incomparable_kernel_pairs, pairwise, veto_triggers) =
        eval_with_criteria(&req.criteria);

    let mut stakeholder_views = Vec::new();
    let consensus_kernel = if req.stakeholder_ranks.is_empty() {
        None
    } else {
        let mut shared: Option<Vec<String>> = None;
        for (person, rank_map) in &req.stakeholder_ranks {
            let custom_crits: Vec<OrdinalCriterion> = req
                .criteria
                .iter()
                .map(|c| {
                    let mut cc = c.clone();
                    if let Some(&r) = rank_map.get(&c.id) {
                        cc.ordinal_rank = r;
                    }
                    cc
                })
                .collect();
            let (k, dom, _, _, _) = eval_with_criteria(&custom_crits);
            shared = Some(match shared {
                None => k.clone(),
                Some(prev) => prev.into_iter().filter(|x| k.contains(x)).collect(),
            });
            stakeholder_views.push(StakeholderOutrankingView {
                stakeholder: person.clone(),
                kernel: k,
                strictly_dominated: dom,
            });
        }
        shared
    };

    Ok(OutrankingMatrixResult {
        pareto_kernel,
        strictly_outranked,
        incomparable_kernel_pairs,
        pairwise,
        veto_triggers,
        stakeholder_views,
        consensus_kernel,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_incomparable_trip_archetypes_and_enforces_hard_vetoes() {
        let req = OutrankingMatrixRequest {
            criteria: vec![
                OrdinalCriterion {
                    id: "food_culture".into(),
                    ordinal_rank: 1,
                    higher_is_better: true,
                    indifference_q: 0.5,
                    preference_p: 1.5,
                    veto_v: Some(4.0),
                },
                OrdinalCriterion {
                    id: "relaxation".into(),
                    ordinal_rank: 1,
                    higher_is_better: true,
                    indifference_q: 0.5,
                    preference_p: 1.5,
                    veto_v: Some(4.0),
                },
                OrdinalCriterion {
                    id: "hotel_switches".into(),
                    ordinal_rank: 2,
                    higher_is_better: false,
                    indifference_q: 0.0,
                    preference_p: 1.0,
                    veto_v: Some(3.0),
                },
            ],
            alternatives: BTreeMap::from([
                (
                    "kyoto_slow_ryokan".into(),
                    BTreeMap::from([
                        ("food_culture".into(), 9.0),
                        ("relaxation".into(), 8.5),
                        ("hotel_switches".into(), 1.0),
                    ]),
                ),
                (
                    "oaxaca_culinary_base".into(),
                    BTreeMap::from([
                        ("food_culture".into(), 9.5),
                        ("relaxation".into(), 8.0),
                        ("hotel_switches".into(), 1.0),
                    ]),
                ),
                (
                    "whirlwind_5city_bus".into(),
                    BTreeMap::from([
                        ("food_culture".into(), 7.0),
                        ("relaxation".into(), 3.5),
                        ("hotel_switches".into(), 5.0),
                    ]),
                ),
            ]),
            stakeholder_ranks: BTreeMap::from([
                (
                    "partner_a".into(),
                    BTreeMap::from([
                        ("food_culture".into(), 1),
                        ("relaxation".into(), 2),
                        ("hotel_switches".into(), 2),
                    ]),
                ),
                (
                    "partner_b".into(),
                    BTreeMap::from([
                        ("relaxation".into(), 1),
                        ("hotel_switches".into(), 1),
                        ("food_culture".into(), 2),
                    ]),
                ),
            ]),
        };
        let out = analyze_outranking_matrix(&req).unwrap();
        assert!(out.strictly_outranked.contains(&"whirlwind_5city_bus".to_string()));
        assert_eq!(out.pareto_kernel, vec!["kyoto_slow_ryokan", "oaxaca_culinary_base"]);
        assert!(!out.veto_triggers.is_empty());
        assert_eq!(out.stakeholder_views.len(), 2);
    }
}
