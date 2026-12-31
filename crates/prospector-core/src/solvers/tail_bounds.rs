//! Non-Additive Tail Quantile & Fréchet–Hoeffding Dependence Bound Verifier.
//!
//! Catches one of the most common engineering mistranslations: summing stage
//! p99 latencies (`p99(A) + p99(B) + p99(C)`) and treating the sum as the
//! end-to-end joint p99, or multiplying correlated outage probabilities as if
//! independent.
//!
//! Given per-stage quantile anchors (`min`, optional `p50`/`p95`, `p99`, optional
//! `max`) and an end-to-end SLA target `(target_quantile, sla_limit)`, computes
//! exact distribution-free Fréchet/union bounds without assuming independence.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StageTail {
    pub id: String,
    #[serde(default)]
    pub min: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p90: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95: Option<f64>,
    pub p99: f64,
    #[serde(default, alias = "p99_5", skip_serializing_if = "Option::is_none")]
    pub p995: Option<f64>,
    #[serde(default, alias = "p99_9", skip_serializing_if = "Option::is_none")]
    pub p999: Option<f64>,
    /// Additional `(quantile_level_in_0_1, value)` anchors, e.g. `[0.998, 41.0]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_quantiles: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TailCandidate {
    pub id: String,
    #[serde(default)]
    pub stages: Vec<StageTail>,
    #[serde(default)]
    pub events: Vec<EventProbability>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventProbability {
    pub id: String,
    #[serde(alias = "prob", alias = "p")]
    pub probability: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TailBoundRequest {
    #[serde(default)]
    pub stages: Vec<StageTail>,
    /// Target joint quantile in `(0, 1)`, default `0.99`.
    #[serde(default = "default_p99")]
    pub target_quantile: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sla_limit: Option<f64>,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub events: Vec<EventProbability>,
    #[serde(default)]
    pub candidates: Vec<TailCandidate>,
}

fn default_p99() -> f64 {
    0.99
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TailSlaVerdict {
    /// Even under worst-case dependence (bounded by stage maxima), joint quantile <= SLA.
    GuaranteedMet,
    /// Even under best-case dependence, joint quantile > SLA.
    GuaranteedViolated,
    /// Dependence structure determines whether joint quantile fits SLA; requires
    /// joint end-to-end traces or `1 - (1 - q)/k` per-stage union quantiles.
    UnverifiedRequiresJointTrace,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrechetEventBounds {
    pub event_count: usize,
    pub intersection_bounds: [f64; 2],
    pub union_bounds: [f64; 2],
    pub independent_intersection: f64,
    pub independent_union: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TailBoundReport {
    pub stage_count: usize,
    pub target_quantile: f64,
    pub unit: String,
    /// Naive sum of per-stage p99s (`sum(p99_i)`). Explicitly NOT equal to joint p99!
    pub naive_p99_sum: f64,
    /// Confidence guaranteed by `sum(p99_i)` via Boole's union bound: `max(0, 1 - 0.01 * k)`.
    pub naive_sum_guaranteed_quantile: f64,
    /// Per-stage quantile needed for Boole's union bound to certify `target_quantile`:
    /// `1 - (1 - target_quantile) / k`.
    pub required_per_stage_union_quantile: f64,
    /// Exact distribution-free lower bound on `Q_{target}(sum X_i)` given `(min_i, q_i)`:
    /// when `target_quantile <= 0.99`, at least `max_i (q_i_at_target + sum_{j!=i} min_j)`.
    pub guaranteed_lower_bound: f64,
    /// Sharp distribution-free upper bound on `Q_{target}(sum X_i)`:
    /// `min_i (q_i_at_target + sum_{j!=i} max_j)` (tightened by `naive_p99_sum` when union bound holds).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guaranteed_upper_bound: Option<f64>,
    /// All-requests worst-case maximum `sum(max_i)` (`Q_{1.0}`, distinct from `Q_{target}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worst_case_max_sum: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sla_limit: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<TailSlaVerdict>,
    pub explanation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_bounds: Option<FrechetEventBounds>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub candidate_reports: BTreeMap<String, TailBoundReport>,
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

pub fn analyze_tail_bounds(req: &TailBoundRequest) -> Result<TailBoundReport, String> {
    if !req.candidates.is_empty() && req.stages.is_empty() && req.events.is_empty() {
        let mut candidate_reports = BTreeMap::new();
        for cand in &req.candidates {
            let sub = TailBoundRequest {
                stages: cand.stages.clone(),
                target_quantile: req.target_quantile,
                sla_limit: req.sla_limit,
                unit: req.unit.clone(),
                events: cand.events.clone(),
                candidates: Vec::new(),
            };
            candidate_reports.insert(cand.id.clone(), analyze_tail_bounds(&sub)?);
        }
        return Ok(TailBoundReport {
            stage_count: 0,
            target_quantile: req.target_quantile,
            unit: req.unit.clone(),
            naive_p99_sum: 0.0,
            naive_sum_guaranteed_quantile: 1.0,
            required_per_stage_union_quantile: req.target_quantile,
            guaranteed_lower_bound: 0.0,
            guaranteed_upper_bound: None,
            worst_case_max_sum: None,
            sla_limit: req.sla_limit,
            verdict: None,
            explanation: format!("Analyzed {} candidate architectures under distribution-free tail & Fréchet bounds.", candidate_reports.len()),
            event_bounds: None,
            candidate_reports,
        });
    }
    if req.stages.is_empty() && req.events.is_empty() {
        return Err("Supply at least one latency/cost stage, event probability, or candidate.".into());
    }
    if !req.target_quantile.is_finite() || req.target_quantile <= 0.0 || req.target_quantile >= 1.0 {
        return Err("target_quantile must lie strictly between 0 and 1.".into());
    }

    let event_bounds = if req.events.is_empty() {
        None
    } else {
        for ev in &req.events {
            if !ev.probability.is_finite() || !(0.0..=1.0).contains(&ev.probability) {
                return Err(format!("Probability for '{}' must lie in [0, 1].", ev.id));
            }
        }
        let k = req.events.len();
        let sum_p: f64 = req.events.iter().map(|e| e.probability).sum();
        let min_p = req
            .events
            .iter()
            .map(|e| e.probability)
            .fold(1.0_f64, f64::min);
        let max_p = req
            .events
            .iter()
            .map(|e| e.probability)
            .fold(0.0_f64, f64::max);
        let ind_inter = req.events.iter().map(|e| e.probability).product::<f64>();
        let ind_union = 1.0 - req.events.iter().map(|e| 1.0 - e.probability).product::<f64>();
        Some(FrechetEventBounds {
            event_count: k,
            intersection_bounds: [round6((sum_p - (k as f64 - 1.0)).max(0.0)), round6(min_p)],
            union_bounds: [round6(max_p), round6(sum_p.min(1.0))],
            independent_intersection: round6(ind_inter),
            independent_union: round6(ind_union),
        })
    };

    if req.stages.is_empty() {
        return Ok(TailBoundReport {
            stage_count: 0,
            target_quantile: req.target_quantile,
            unit: req.unit.clone(),
            naive_p99_sum: 0.0,
            naive_sum_guaranteed_quantile: 1.0,
            required_per_stage_union_quantile: req.target_quantile,
            guaranteed_lower_bound: 0.0,
            guaranteed_upper_bound: Some(0.0),
            worst_case_max_sum: Some(0.0),
            sla_limit: req.sla_limit,
            verdict: None,
            explanation: "Computed exact Fréchet–Hoeffding joint event probability bounds.".into(),
            event_bounds,
            candidate_reports: BTreeMap::new(),
        });
    }

    for s in &req.stages {
        if !s.min.is_finite() || !s.p99.is_finite() || s.min < 0.0 || s.min > s.p99 {
            return Err(format!("Invalid min/p99 bounds on stage '{}'.", s.id));
        }
        if let Some(p50) = s.p50
            && (!p50.is_finite() || p50 < s.min || p50 > s.p99)
        {
            return Err(format!("Stage '{}' p50 must lie in [min, p99].", s.id));
        }
        if let Some(p90) = s.p90
            && (!p90.is_finite() || p90 < s.min || p90 > s.p99)
        {
            return Err(format!("Stage '{}' p90 must lie in [min, p99].", s.id));
        }
        if let Some(p95) = s.p95
            && (!p95.is_finite() || p95 < s.min || p95 > s.p99)
        {
            return Err(format!("Stage '{}' p95 must lie in [min, p99].", s.id));
        }
        if let Some(p995) = s.p995
            && (!p995.is_finite() || p995 < s.p99)
        {
            return Err(format!("Stage '{}' p995 must be >= p99.", s.id));
        }
        if let Some(p999) = s.p999
            && (!p999.is_finite() || p999 < s.p995.unwrap_or(s.p99))
        {
            return Err(format!("Stage '{}' p999 must be >= p995/p99.", s.id));
        }
        if let Some(mx) = s.max
            && (!mx.is_finite() || mx < s.p999.or(s.p995).unwrap_or(s.p99))
        {
            return Err(format!("Stage '{}' max must be >= highest quantile.", s.id));
        }
    }

    let k = req.stages.len();
    let naive_p99_sum = round6(req.stages.iter().map(|s| s.p99).sum::<f64>());
    let naive_guaranteed_q = round6((1.0 - 0.01 * k as f64).max(0.0));
    let req_union_q = round6(1.0 - (1.0 - req.target_quantile) / k as f64);

    // Best-case lower bound on Q_{target}(sum X_i):
    // For any stage i and known quantile anchor q_i at level <= target_quantile,
    // P(sum X >= q_i + sum_{j!=i} min_j) >= P(X_i >= q_i) >= 1 - level, wait:
    // Actually Q_p(X_i) <= a implies P(X_i < a) <= p; so Q_p(sum X) >= Q_p(X_i) + sum_{j!=i} min_j!
    let sum_min: f64 = req.stages.iter().map(|s| s.min).sum();
    let mut lower = sum_min;
    for s in &req.stages {
        let anchor = if (req.target_quantile - 0.99).abs() <= 1e-9 || req.target_quantile > 0.99 {
            Some(s.p99)
        } else if req.target_quantile >= 0.95 {
            s.p95.or(s.p50)
        } else if req.target_quantile >= 0.50 {
            s.p50
        } else {
            None
        };
        if let Some(q_val) = anchor {
            lower = lower.max(q_val + (sum_min - s.min));
        }
    }
    let guaranteed_lower_bound = round6(lower);

    // Upper bound on Q_{target}(sum X_i):
    // 1. If k == 1 and target_quantile <= 0.99, p99 itself is an exact upper bound!
    // 2. If naive_guaranteed_q >= target_quantile (e.g., target_quantile = 0.95 and k <= 5),
    //    Boole's union bound guarantees Q_{target}(sum X_i) <= sum(p99_i)!
    // 3. Otherwise, disjoint 1% spikes across k stages can occur in up to k% of requests,
    //    so without stage maxima or higher quantiles (e.g. p99.7), joint p99 is only bounded by sum(max_i).
    // Generalized subset-anchor + sibling-maxima sharp upper bound on Q_{target}(sum X_i):
    // By Boole's union bound over ANY subset S of stages using quantile anchors (level alpha_i, val v_i)
    // and remaining stages j not in S using hard maxima max_j (tail error 0):
    // if sum_{i in S} (1 - alpha_i) <= 1 - target_quantile, then P(forall i in S, X_i <= v_i) >= target_quantile,
    // so Q_{target}(sum_k X_k) <= sum_{i in S} v_i + sum_{j not in S} max_j!
    // Exact Pareto-pruned DP over `(tail_eps_used, bound_sum)` across all k stages:
    let worst_case_max_sum: Option<f64> = req
        .stages
        .iter()
        .try_fold(0.0_f64, |acc, s| s.max.map(|m| acc + m))
        .map(round6);
    let eps_budget = 1.0 - req.target_quantile;
    let mut pareto: Vec<(f64, f64)> = vec![(0.0, 0.0)];
    for s in &req.stages {
        let mut choices: Vec<(f64, f64)> = Vec::new();
        if let Some(mx) = s.max {
            choices.push((0.0, mx));
        }
        if let Some(v) = s.p999 {
            choices.push((0.001, v));
        }
        if let Some(v) = s.p995 {
            choices.push((0.005, v));
        }
        choices.push((0.01, s.p99));
        if let Some(v) = s.p95 {
            choices.push((0.05, v));
        }
        if let Some(v) = s.p90 {
            choices.push((0.10, v));
        }
        if let Some(v) = s.p50 {
            choices.push((0.50, v));
        }
        for &[lvl, val] in &s.extra_quantiles {
            if lvl > 0.0 && lvl <= 1.0 && val.is_finite() && val >= s.min {
                choices.push((1.0 - lvl, val));
            }
        }
        let mut next_states: Vec<(f64, f64)> = Vec::new();
        for &(e_acc, v_acc) in &pareto {
            for &(de, dv) in &choices {
                let ne = e_acc + de;
                if ne <= eps_budget + 1e-12 {
                    next_states.push((ne, v_acc + dv));
                }
            }
        }
        next_states.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut pruned: Vec<(f64, f64)> = Vec::new();
        for (e, v) in next_states {
            if pruned
                .last()
                .is_some_and(|&(_, best_v)| best_v <= v + 1e-12)
            {
                continue;
            }
            pruned.push((e, v));
        }
        pareto = pruned;
        if pareto.is_empty() {
            break;
        }
    }
    let guaranteed_upper_bound = pareto
        .into_iter()
        .map(|(_, v)| round6(v))
        .fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |c| c.min(v))));

    let verdict = req.sla_limit.map(|sla| {
        if guaranteed_lower_bound > sla + 1e-12 {
            TailSlaVerdict::GuaranteedViolated
        } else if guaranteed_upper_bound.is_some_and(|ub| ub <= sla + 1e-12) {
            TailSlaVerdict::GuaranteedMet
        } else {
            TailSlaVerdict::UnverifiedRequiresJointTrace
        }
    });

    let u = if req.unit.is_empty() {
        ""
    } else {
        req.unit.as_str()
    };
    let sp = if u.is_empty() { "" } else { " " };
    let explanation = format!(
        "Quantiles are non-additive: summing {k} stage p99s ({naive_p99_sum}{sp}{u}) only guarantees p{:.1} via union bound (requires per-stage p{:.2} or end-to-end joint traces to certify joint p{:.1}; distribution-free lower bound is {guaranteed_lower_bound}{sp}{u}{}).",
        naive_guaranteed_q * 100.0,
        req_union_q * 100.0,
        req.target_quantile * 100.0,
        match guaranteed_upper_bound {
            Some(ub) => format!(", worst-case upper bound is {ub}{sp}{u}"),
            None => ", upper bound is unbounded without stage maxima".into(),
        }
    );

    Ok(TailBoundReport {
        stage_count: k,
        target_quantile: req.target_quantile,
        unit: req.unit.clone(),
        naive_p99_sum,
        naive_sum_guaranteed_quantile: naive_guaranteed_q,
        required_per_stage_union_quantile: req_union_q,
        guaranteed_lower_bound,
        guaranteed_upper_bound,
        worst_case_max_sum,
        sla_limit: req.sla_limit,
        verdict,
        explanation,
        event_bounds,
        candidate_reports: BTreeMap::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(id: &str, min: f64, p50: Option<f64>, p95: Option<f64>, p99: f64, max: Option<f64>) -> StageTail {
        StageTail {
            id: id.into(),
            min,
            p50,
            p95,
            p99,
            max,
            ..Default::default()
        }
    }

    #[test]
    fn sharp_single_anchor_plus_sibling_maxima_certifies_tight_p99_sla() {
        let four_stage = TailBoundRequest {
            stages: vec![
                st("auth_gw", 8.0, Some(14.0), None, 42.0, Some(95.0)),
                st("fraud_ml", 6.0, Some(12.0), None, 38.0, Some(80.0)),
                st("ledger_tx", 12.0, Some(20.0), None, 55.0, Some(110.0)),
                st("notify_q", 9.0, Some(15.0), None, 35.0, Some(75.0)),
            ],
            target_quantile: 0.99,
            sla_limit: Some(180.0),
            unit: "ms".into(),
            ..Default::default()
        };
        let r1 = analyze_tail_bounds(&four_stage).unwrap();
        assert_eq!(r1.guaranteed_lower_bound, 78.0);
        assert_eq!(r1.guaranteed_upper_bound, Some(305.0)); // 55 + 95 + 80 + 75 < 360!
        assert_eq!(r1.worst_case_max_sum, Some(360.0));
        assert_eq!(r1.verdict, Some(TailSlaVerdict::UnverifiedRequiresJointTrace));

        let three_stage = TailBoundRequest {
            stages: vec![
                st("auth_gw", 8.0, Some(14.0), None, 42.0, Some(95.0)),
                st("fraud_ml", 6.0, Some(12.0), None, 24.0, Some(30.0)),
                st("ledger_tx", 12.0, Some(20.0), None, 55.0, Some(110.0)),
            ],
            target_quantile: 0.99,
            sla_limit: Some(180.0),
            unit: "ms".into(),
            ..Default::default()
        };
        let r2 = analyze_tail_bounds(&three_stage).unwrap();
        assert_eq!(r2.worst_case_max_sum, Some(235.0));
        assert_eq!(r2.guaranteed_upper_bound, Some(180.0)); // 55 + 95 + 30 = 180!
        assert_eq!(r2.verdict, Some(TailSlaVerdict::GuaranteedMet));

        // Dual unbounded-tail stages certified via p99.5 + p99.5 (0.005 + 0.005 = 0.01) + 2 finite maxima!
        let dual_unbounded = TailBoundRequest {
            stages: vec![
                StageTail { id: "u1".into(), min: 5.0, p99: 24.0, p995: Some(31.0), max: None, ..Default::default() },
                StageTail { id: "u2".into(), min: 6.0, p99: 22.0, p995: Some(28.0), max: None, ..Default::default() },
                st("b3", 10.0, None, None, 35.0, Some(60.0)),
                st("b4", 8.0, None, None, 30.0, Some(52.0)),
            ],
            target_quantile: 0.99,
            sla_limit: Some(175.0),
            unit: "ms".into(),
            ..Default::default()
        };
        let r3 = analyze_tail_bounds(&dual_unbounded).unwrap();
        assert_eq!(r3.worst_case_max_sum, None);
        assert_eq!(r3.guaranteed_upper_bound, Some(171.0)); // 31 + 28 + 60 + 52 = 171 <= 175!
        assert_eq!(r3.verdict, Some(TailSlaVerdict::GuaranteedMet));
    }

    #[test]
    fn catches_non_additive_p99_trap_both_above_and_below_sla() {
        let over_naive = TailBoundRequest {
            stages: vec![
                st("ingest", 10.0, Some(25.0), Some(55.0), 85.0, None),
                st("consensus", 5.0, Some(15.0), Some(30.0), 45.0, None),
                st("settle", 10.0, Some(20.0), Some(40.0), 60.0, None),
            ],
            target_quantile: 0.99,
            sla_limit: Some(180.0),
            unit: "ms".into(),
            ..Default::default()
        };
        let r1 = analyze_tail_bounds(&over_naive).unwrap();
        assert_eq!(r1.naive_p99_sum, 190.0);
        assert_eq!(r1.naive_sum_guaranteed_quantile, 0.97);
        assert_eq!(r1.guaranteed_lower_bound, 100.0); // 85 + 5 + 10
        assert_eq!(r1.verdict, Some(TailSlaVerdict::UnverifiedRequiresJointTrace));

        let mut guaranteed_bad = over_naive.clone();
        guaranteed_bad.sla_limit = Some(95.0);
        let r2 = analyze_tail_bounds(&guaranteed_bad).unwrap();
        assert_eq!(r2.verdict, Some(TailSlaVerdict::GuaranteedViolated));

        let mut union_ok = over_naive;
        union_ok.target_quantile = 0.97;
        union_ok.sla_limit = Some(190.0);
        let r3 = analyze_tail_bounds(&union_ok).unwrap();
        assert_eq!(r3.verdict, Some(TailSlaVerdict::GuaranteedMet));
    }

    #[test]
    fn computes_exact_frechet_hoeffding_event_bounds() {
        let req = TailBoundRequest {
            target_quantile: 0.99,
            events: vec![
                EventProbability { id: "az_a_up".into(), probability: 0.95 },
                EventProbability { id: "az_b_up".into(), probability: 0.90 },
            ],
            ..Default::default()
        };
        let r = analyze_tail_bounds(&req).unwrap();
        let eb = r.event_bounds.unwrap();
        assert_eq!(eb.intersection_bounds, [0.85, 0.90]);
        assert_eq!(eb.union_bounds, [0.95, 1.0]);
        assert_eq!(eb.independent_intersection, 0.855);
    }
}
