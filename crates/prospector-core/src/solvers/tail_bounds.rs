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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageTail {
    pub id: String,
    #[serde(default)]
    pub min: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95: Option<f64>,
    pub p99: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventProbability {
    pub id: String,
    #[serde(alias = "prob", alias = "p")]
    pub probability: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

pub fn analyze_tail_bounds(req: &TailBoundRequest) -> Result<TailBoundReport, String> {
    if req.stages.is_empty() && req.events.is_empty() {
        return Err("Supply at least one latency/cost stage or event probability.".into());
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
        if let Some(p95) = s.p95
            && (!p95.is_finite() || p95 < s.min || p95 > s.p99)
        {
            return Err(format!("Stage '{}' p95 must lie in [min, p99].", s.id));
        }
        if let Some(mx) = s.max
            && (!mx.is_finite() || mx < s.p99)
        {
            return Err(format!("Stage '{}' max must be >= p99.", s.id));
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
    // Sharp distribution-free upper bound on Q_{target}(sum X_i):
    // 1. All-requests maximum `worst_case_max_sum = sum(max_i)` when all stages have hard maxima.
    // 2. Single-anchor + sibling-maxima theorem: for any stage i with anchor q_i at quantile
    //    level >= target_quantile, P(X_i <= q_i) >= target_quantile; if all other stages j != i
    //    have finite maxima max_j, then sum_k X_k <= q_i + sum_{j != i} max_j on that >= target_quantile
    //    event regardless of dependence! (Even holds when stage i itself has no finite max!)
    // 3. When Boole's union bound holds (naive_guaranteed_q >= target_quantile), sum(p99_i) also bounds Q_{target}.
    let worst_case_max_sum: Option<f64> = req
        .stages
        .iter()
        .try_fold(0.0_f64, |acc, s| s.max.map(|m| acc + m))
        .map(round6);
    let mut best_ub: Option<f64> = worst_case_max_sum;
    let mut consider_ub = |cand: f64| {
        let c = round6(cand);
        best_ub = Some(match best_ub {
            Some(cur) => cur.min(c),
            None => c,
        });
    };
    for (idx, s) in req.stages.iter().enumerate() {
        let upper_anchor = if req.target_quantile <= 0.50 + 1e-12 {
            s.p50.or(s.p95).or(Some(s.p99))
        } else if req.target_quantile <= 0.95 + 1e-12 {
            s.p95.or(Some(s.p99))
        } else if req.target_quantile <= 0.99 + 1e-12 {
            Some(s.p99)
        } else {
            None
        };
        if let Some(q_i) = upper_anchor {
            let other_max: Option<f64> = req
                .stages
                .iter()
                .enumerate()
                .filter(|&(j, _)| j != idx)
                .try_fold(0.0_f64, |acc, (_, sj)| sj.max.map(|m| acc + m));
            if let Some(om) = other_max {
                consider_ub(q_i + om);
            }
        }
    }
    let union_p99_valid = k == 1 && req.target_quantile <= 0.99 + 1e-12
        || naive_guaranteed_q >= req.target_quantile - 1e-12;
    if union_p99_valid {
        consider_ub(naive_p99_sum);
    }
    let guaranteed_upper_bound = best_ub;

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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharp_single_anchor_plus_sibling_maxima_certifies_tight_p99_sla() {
        let four_stage = TailBoundRequest {
            stages: vec![
                StageTail { id: "auth_gw".into(), min: 8.0, p50: Some(14.0), p95: None, p99: 42.0, max: Some(95.0) },
                StageTail { id: "fraud_ml".into(), min: 6.0, p50: Some(12.0), p95: None, p99: 38.0, max: Some(80.0) },
                StageTail { id: "ledger_tx".into(), min: 12.0, p50: Some(20.0), p95: None, p99: 55.0, max: Some(110.0) },
                StageTail { id: "notify_q".into(), min: 9.0, p50: Some(15.0), p95: None, p99: 35.0, max: Some(75.0) },
            ],
            target_quantile: 0.99,
            sla_limit: Some(180.0),
            unit: "ms".into(),
            events: vec![],
        };
        let r1 = analyze_tail_bounds(&four_stage).unwrap();
        assert_eq!(r1.guaranteed_lower_bound, 78.0);
        assert_eq!(r1.guaranteed_upper_bound, Some(305.0)); // 55 + 95 + 80 + 75 < 360!
        assert_eq!(r1.worst_case_max_sum, Some(360.0));
        assert_eq!(r1.verdict, Some(TailSlaVerdict::UnverifiedRequiresJointTrace));

        let three_stage = TailBoundRequest {
            stages: vec![
                StageTail { id: "auth_gw".into(), min: 8.0, p50: Some(14.0), p95: None, p99: 42.0, max: Some(95.0) },
                StageTail { id: "fraud_ml".into(), min: 6.0, p50: Some(12.0), p95: None, p99: 24.0, max: Some(30.0) },
                StageTail { id: "ledger_tx".into(), min: 12.0, p50: Some(20.0), p95: None, p99: 55.0, max: Some(110.0) },
            ],
            target_quantile: 0.99,
            sla_limit: Some(180.0),
            unit: "ms".into(),
            events: vec![],
        };
        let r2 = analyze_tail_bounds(&three_stage).unwrap();
        assert_eq!(r2.worst_case_max_sum, Some(235.0));
        assert_eq!(r2.guaranteed_upper_bound, Some(180.0)); // 55 + 95 + 30 = 180!
        assert_eq!(r2.verdict, Some(TailSlaVerdict::GuaranteedMet));
    }

    #[test]
    fn catches_non_additive_p99_trap_both_above_and_below_sla() {
        // 3 stages with p99s 85 + 45 + 60 = 190 ms vs 180 ms SLA (min = 10, 5, 10):
        // Naive sum (190) > 180 does NOT prove violation, AND naive sum (114) < 120 does NOT prove compliance!
        let over_naive = TailBoundRequest {
            stages: vec![
                StageTail { id: "ingest".into(), min: 10.0, p50: Some(25.0), p95: Some(55.0), p99: 85.0, max: None },
                StageTail { id: "consensus".into(), min: 5.0, p50: Some(15.0), p95: Some(30.0), p99: 45.0, max: None },
                StageTail { id: "settle".into(), min: 10.0, p50: Some(20.0), p95: Some(40.0), p99: 60.0, max: None },
            ],
            target_quantile: 0.99,
            sla_limit: Some(180.0),
            unit: "ms".into(),
            events: vec![],
        };
        let r1 = analyze_tail_bounds(&over_naive).unwrap();
        assert_eq!(r1.naive_p99_sum, 190.0);
        assert_eq!(r1.naive_sum_guaranteed_quantile, 0.97);
        assert_eq!(r1.guaranteed_lower_bound, 100.0); // 85 + 5 + 10
        assert_eq!(r1.verdict, Some(TailSlaVerdict::UnverifiedRequiresJointTrace));

        // If a single stage p99 + other mins already exceeds SLA (e.g., SLA = 95 ms < 100 ms),
        // violation IS mathematically guaranteed regardless of dependence!
        let mut guaranteed_bad = over_naive.clone();
        guaranteed_bad.sla_limit = Some(95.0);
        let r2 = analyze_tail_bounds(&guaranteed_bad).unwrap();
        assert_eq!(r2.verdict, Some(TailSlaVerdict::GuaranteedViolated));

        // If target quantile is p97 (<= 1 - 0.03), Boole's union bound certifies <= 190 ms!
        let mut union_ok = over_naive;
        union_ok.target_quantile = 0.97;
        union_ok.sla_limit = Some(190.0);
        let r3 = analyze_tail_bounds(&union_ok).unwrap();
        assert_eq!(r3.verdict, Some(TailSlaVerdict::GuaranteedMet));
    }

    #[test]
    fn computes_exact_frechet_hoeffding_event_bounds() {
        let req = TailBoundRequest {
            stages: vec![],
            target_quantile: 0.99,
            sla_limit: None,
            unit: String::new(),
            events: vec![
                EventProbability { id: "az_a_up".into(), probability: 0.95 },
                EventProbability { id: "az_b_up".into(), probability: 0.90 },
            ],
        };
        let r = analyze_tail_bounds(&req).unwrap();
        let eb = r.event_bounds.unwrap();
        assert_eq!(eb.intersection_bounds, [0.85, 0.90]);
        assert_eq!(eb.union_bounds, [0.95, 1.0]);
        assert_eq!(eb.independent_intersection, 0.855);
    }
}
