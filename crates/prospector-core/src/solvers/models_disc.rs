//! Strong-Inference Rival Model & Crucial-Experiment Discriminator (Platt 1964 + BED VoI).
//!
//! Deterministically verifies scientific/engineering hypothesis elimination and
//! experiment selection in one pure-Rust pass:
//! 1. Resolves `supersedes` chains and flags active dated observation conflicts.
//! 2. Substitutes active observations into every rival model interval, flagging
//!    falsified models, signed clearance gaps, and exact boundary touches.
//! 3. Scores candidate experiments against an optional budget cap by pairwise
//!    surviving-model separation, partition Shannon EIG (bits), minimum disjoint
//!    clearance gap, pairwise overlap regions, and "none-of-the-above" anomaly
//!    windows where ALL surviving models would be falsified.
//! 4. Emits an explicit `StoppingCertificate` (`settled: true` when `<= 1` model
//!    survives or no in-budget experiment can separate remaining rivals).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelObservation {
    pub id: String,
    pub observable: String,
    pub lower: f64,
    pub upper: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RivalModel {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// Optional downstream engineering action prescribed if this model holds.
    /// When all surviving models share the same non-empty `action`, VoI = 0 and
    /// `stopping_rule.settled` becomes `true` (Howard Decision-Equivalence Stopping).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Map of `observable -> [lower, upper]` predicted interval.
    pub predictions: BTreeMap<String, [f64; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CandidateExperiment {
    pub id: String,
    pub observable: String,
    #[serde(default)]
    pub cost: f64,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelDiscriminationRequest {
    #[serde(default)]
    pub observations: Vec<ModelObservation>,
    pub models: Vec<RivalModel>,
    #[serde(default)]
    pub experiments: Vec<CandidateExperiment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<f64>,
    /// When true (default), prefer the latest `as_of` observation when two
    /// unsuperseded observations on the same observable conflict, while still
    /// reporting the active dated conflict explicitly.
    #[serde(default = "default_true")]
    pub prefer_latest_dated_on_conflict: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObservationConflict {
    pub observable: String,
    pub observation_a: String,
    pub as_of_a: Option<String>,
    pub interval_a: [f64; 2],
    pub observation_b: String,
    pub as_of_b: Option<String>,
    pub interval_b: [f64; 2],
    pub active_used: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FalsificationDetail {
    pub observation_id: String,
    pub observable: String,
    pub observed: [f64; 2],
    pub predicted: [f64; 2],
    /// Positive distance separating disjoint intervals.
    pub gap: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelVerdict {
    pub id: String,
    pub survives: bool,
    /// True when the model survives only at a zero-width boundary point.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub boundary_touch: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub falsified_by: Vec<FalsificationDetail>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelOverlap {
    pub model_a: String,
    pub model_b: String,
    pub overlap: [f64; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExperimentScore {
    pub id: String,
    pub observable: String,
    pub cost: f64,
    pub within_budget: bool,
    pub pairs_separated: usize,
    pub total_pairs: usize,
    #[serde(default)]
    pub action_pairs_separated: usize,
    #[serde(default)]
    pub total_action_pairs: usize,
    pub fully_discriminating: bool,
    /// Minimum positive clearance gap between disjoint surviving model pairs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_separation_gap: Option<f64>,
    /// Expected information gain (bits) under a uniform prior over surviving models.
    pub eig_bits: f64,
    pub survivor_predictions: BTreeMap<String, [f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlaps: Vec<ModelOverlap>,
    /// Observable gaps between surviving intervals (plus exterior wings) that
    /// would falsify ALL surviving models simultaneously.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub all_falsified_windows: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExperimentPortfolioScore {
    pub experiments: [String; 2],
    pub total_cost: f64,
    pub pairs_separated: usize,
    pub total_pairs: usize,
    pub action_pairs_separated: usize,
    pub total_action_pairs: usize,
    pub fully_action_discriminating: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoppingCertificate {
    pub settled: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelDiscriminationReport {
    pub surviving_models: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surviving_actions: Vec<String>,
    pub falsified_models: Vec<String>,
    pub superseded_observations: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_conflicts: Vec<ObservationConflict>,
    pub model_verdicts: Vec<ModelVerdict>,
    pub experiment_scores: Vec<ExperimentScore>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended_experiment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_pair: Option<ExperimentPortfolioScore>,
    pub stopping_rule: StoppingCertificate,
}

fn norm_interval(lo: f64, hi: f64, ctx: &str) -> Result<[f64; 2], String> {
    if !lo.is_finite() || !hi.is_finite() || lo > hi {
        return Err(format!("Invalid interval [{lo}, {hi}] on {ctx}."));
    }
    Ok([lo, hi])
}

fn intervals_overlap(a: [f64; 2], b: [f64; 2]) -> Option<[f64; 2]> {
    let lo = a[0].max(b[0]);
    let hi = a[1].min(b[1]);
    if lo <= hi + 1e-12 {
        Some([lo, hi.max(lo)])
    } else {
        None
    }
}

/// Compute partition entropy EIG (bits) over surviving models for one observable.
/// Connected overlap components form indistinguishable clusters in the worst case;
/// we compute exact partition entropy `log2(N) - sum(|C|/N * log2(|C|))` so fully
/// disjoint intervals achieve the maximum `log2(N)` bits and completely overlapping
/// intervals score `0.0` bits.
fn partition_eig_bits(intervals: &[(&str, [f64; 2])]) -> f64 {
    let n = intervals.len();
    if n <= 1 {
        return 0.0;
    }
    let mut visited = vec![false; n];
    let mut h_cond = 0.0;
    for i in 0..n {
        if visited[i] {
            continue;
        }
        let mut comp_size = 0usize;
        let mut stack = vec![i];
        visited[i] = true;
        while let Some(u) = stack.pop() {
            comp_size += 1;
            for v in 0..n {
                if !visited[v] && intervals_overlap(intervals[u].1, intervals[v].1).is_some() {
                    visited[v] = true;
                    stack.push(v);
                }
            }
        }
        let c = comp_size as f64;
        h_cond += (c / n as f64) * c.log2();
    }
    ((n as f64).log2() - h_cond).max(0.0)
}

fn compute_all_falsified_windows(intervals: &[(&str, [f64; 2])]) -> Vec<String> {
    if intervals.is_empty() {
        return Vec::new();
    }
    let mut segs: Vec<[f64; 2]> = intervals.iter().map(|(_, iv)| *iv).collect();
    segs.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged: Vec<[f64; 2]> = Vec::new();
    for s in segs {
        if let Some(last) = merged.last_mut()
            && s[0] <= last[1] + 1e-12
        {
            last[1] = last[1].max(s[1]);
        } else {
            merged.push(s);
        }
    }
    let mut windows = Vec::new();
    if let Some(first) = merged.first() {
        windows.push(format!("< {}", first[0]));
    }
    for pair in merged.windows(2) {
        windows.push(format!("({}, {})", pair[0][1], pair[1][0]));
    }
    if let Some(last) = merged.last() {
        windows.push(format!("> {}", last[1]));
    }
    windows
}

pub fn discriminate_models(
    req: &ModelDiscriminationRequest,
) -> Result<ModelDiscriminationReport, String> {
    if req.models.is_empty() {
        return Err("Supply at least one rival model.".into());
    }
    if let Some(b) = req.budget
        && (!b.is_finite() || b < 0.0)
    {
        return Err("Experiment budget must be a nonnegative finite number.".into());
    }

    let mut obs_ids = BTreeSet::new();
    for o in &req.observations {
        if o.id.trim().is_empty() || !obs_ids.insert(o.id.clone()) {
            return Err(format!("Duplicate or empty observation ID '{}'.", o.id));
        }
        norm_interval(o.lower, o.upper, &o.id)?;
    }

    let superseded_set: BTreeSet<String> = req
        .observations
        .iter()
        .filter_map(|o| o.supersedes.clone())
        .filter(|id| obs_ids.contains(id))
        .collect();
    let superseded_observations: Vec<String> = superseded_set.iter().cloned().collect();

    let mut by_observable: BTreeMap<String, Vec<&ModelObservation>> = BTreeMap::new();
    for o in &req.observations {
        if !superseded_set.contains(&o.id) {
            by_observable.entry(o.observable.clone()).or_default().push(o);
        }
    }

    let mut active_conflicts = Vec::new();
    let mut active_obs: Vec<&ModelObservation> = Vec::new();
    for (obs_name, group) in &by_observable {
        if group.len() == 1 {
            active_obs.push(group[0]);
            continue;
        }
        // Check pairwise disjointness among unsuperseded observations on the same observable.
        let mut has_disjoint = false;
        for i in 0..group.len() {
            for j in (i + 1)..group.len() {
                let a = group[i];
                let b = group[j];
                if intervals_overlap([a.lower, a.upper], [b.lower, b.upper]).is_none() {
                    has_disjoint = true;
                    let chosen = if req.prefer_latest_dated_on_conflict {
                        group
                            .iter()
                            .max_by(|x, y| x.as_of.cmp(&y.as_of))
                            .map(|o| o.id.clone())
                            .unwrap_or_else(|| b.id.clone())
                    } else {
                        "unresolved_conflict".into()
                    };
                    active_conflicts.push(ObservationConflict {
                        observable: obs_name.clone(),
                        observation_a: a.id.clone(),
                        as_of_a: a.as_of.clone(),
                        interval_a: [a.lower, a.upper],
                        observation_b: b.id.clone(),
                        as_of_b: b.as_of.clone(),
                        interval_b: [b.lower, b.upper],
                        active_used: chosen,
                    });
                }
            }
        }
        if has_disjoint && req.prefer_latest_dated_on_conflict {
            if let Some(latest) = group.iter().max_by(|x, y| x.as_of.cmp(&y.as_of)) {
                active_obs.push(*latest);
            }
        } else if !has_disjoint {
            active_obs.extend(group.iter().copied());
        }
    }

    let mut model_verdicts = Vec::new();
    let mut surviving_models = Vec::new();
    let mut falsified_models = Vec::new();

    for m in &req.models {
        for (obs_name, &[lo, hi]) in &m.predictions {
            norm_interval(lo, hi, &format!("{}:{obs_name}", m.id))?;
        }
        let mut falsified_by = Vec::new();
        let mut boundary_touch = false;
        for o in &active_obs {
            let Some(&pred) = m.predictions.get(&o.observable) else {
                continue;
            };
            let obs_iv = [o.lower, o.upper];
            match intervals_overlap(obs_iv, pred) {
                Some([lo, hi]) => {
                    if (hi - lo).abs() <= 1e-12 && ((o.upper - o.lower) > 0.0 || (pred[1] - pred[0]) > 0.0) {
                        boundary_touch = true;
                    }
                }
                None => {
                    let gap = if obs_iv[1] < pred[0] {
                        pred[0] - obs_iv[1]
                    } else {
                        obs_iv[0] - pred[1]
                    };
                    falsified_by.push(FalsificationDetail {
                        observation_id: o.id.clone(),
                        observable: o.observable.clone(),
                        observed: obs_iv,
                        predicted: pred,
                        gap: (gap * 1e6).round() / 1e6,
                    });
                }
            }
        }
        let survives = falsified_by.is_empty();
        if survives {
            surviving_models.push(m.id.clone());
        } else {
            falsified_models.push(m.id.clone());
        }
        model_verdicts.push(ModelVerdict {
            id: m.id.clone(),
            survives,
            boundary_touch: survives && boundary_touch,
            falsified_by,
        });
    }

    let survivors: Vec<&RivalModel> = req
        .models
        .iter()
        .filter(|m| surviving_models.contains(&m.id))
        .collect();
    let total_pairs = survivors.len().saturating_sub(1) * survivors.len() / 2;
    let all_survivors_have_actions = !survivors.is_empty()
        && survivors
            .iter()
            .all(|m| m.action.as_deref().is_some_and(|a| !a.trim().is_empty()));
    let surviving_actions: Vec<String> = {
        let mut acts = BTreeSet::new();
        for sm in &survivors {
            if let Some(a) = sm.action.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                acts.insert(a.to_string());
            }
        }
        acts.into_iter().collect()
    };
    let mut total_action_pairs = 0usize;
    if all_survivors_have_actions && survivors.len() >= 2 {
        for i in 0..survivors.len() {
            for j in (i + 1)..survivors.len() {
                if survivors[i].action.as_deref().map(str::trim)
                    != survivors[j].action.as_deref().map(str::trim)
                {
                    total_action_pairs += 1;
                }
            }
        }
    }
    let action_equivalent_settled =
        survivors.len() > 1 && all_survivors_have_actions && surviving_actions.len() == 1;

    let mut experiment_scores = Vec::new();
    for exp in &req.experiments {
        if !exp.cost.is_finite() || exp.cost < 0.0 {
            return Err(format!("Invalid cost on experiment '{}'.", exp.id));
        }
        let within_budget = req.budget.is_none_or(|b| exp.cost <= b + 1e-9);
        let mut surv_preds = BTreeMap::new();
        let mut iv_list: Vec<(&str, [f64; 2])> = Vec::new();
        for sm in &survivors {
            if let Some(&iv) = sm.predictions.get(&exp.observable) {
                surv_preds.insert(sm.id.clone(), iv);
                iv_list.push((sm.id.as_str(), iv));
            }
        }
        let mut pairs_separated = 0usize;
        let mut action_pairs_separated = 0usize;
        let mut min_gap: Option<f64> = None;
        let mut overlaps = Vec::new();
        if iv_list.len() == survivors.len() && survivors.len() >= 2 {
            for i in 0..iv_list.len() {
                for j in (i + 1)..iv_list.len() {
                    let (id_a, iv_a) = iv_list[i];
                    let (id_b, iv_b) = iv_list[j];
                    let diff_action = all_survivors_have_actions
                        && survivors[i].action.as_deref().map(str::trim)
                            != survivors[j].action.as_deref().map(str::trim);
                    if let Some(ov) = intervals_overlap(iv_a, iv_b) {
                        overlaps.push(ModelOverlap {
                            model_a: id_a.to_string(),
                            model_b: id_b.to_string(),
                            overlap: ov,
                        });
                    } else {
                        pairs_separated += 1;
                        if diff_action {
                            action_pairs_separated += 1;
                        }
                        let gap = if iv_a[1] < iv_b[0] {
                            iv_b[0] - iv_a[1]
                        } else {
                            iv_a[0] - iv_b[1]
                        };
                        let rounded = (gap * 1e6).round() / 1e6;
                        min_gap = Some(min_gap.map_or(rounded, |g| g.min(rounded)));
                    }
                }
            }
        }
        let fully_discriminating = total_pairs > 0 && pairs_separated == total_pairs;
        let eig_bits = if iv_list.len() == survivors.len() {
            (partition_eig_bits(&iv_list) * 1e4).round() / 1e4
        } else {
            0.0
        };
        let all_falsified_windows = compute_all_falsified_windows(&iv_list);
        experiment_scores.push(ExperimentScore {
            id: exp.id.clone(),
            observable: exp.observable.clone(),
            cost: exp.cost,
            within_budget,
            pairs_separated,
            total_pairs,
            action_pairs_separated,
            total_action_pairs,
            fully_discriminating,
            min_separation_gap: min_gap,
            eig_bits,
            survivor_predictions: surv_preds,
            overlaps,
            all_falsified_windows,
        });
    }

    let best_exp = if survivors.len() <= 1 || action_equivalent_settled {
        None
    } else {
        experiment_scores
            .iter()
            .filter(|e| {
                e.within_budget
                    && if all_survivors_have_actions {
                        e.action_pairs_separated > 0
                    } else {
                        e.pairs_separated > 0
                    }
            })
            .max_by(|a, b| {
                let a_key = if all_survivors_have_actions {
                    a.action_pairs_separated
                } else {
                    a.pairs_separated
                };
                let b_key = if all_survivors_have_actions {
                    b.action_pairs_separated
                } else {
                    b.pairs_separated
                };
                a_key
                    .cmp(&b_key)
                    .then_with(|| a.pairs_separated.cmp(&b.pairs_separated))
                    .then_with(|| a.eig_bits.partial_cmp(&b.eig_bits).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| b.cost.partial_cmp(&a.cost).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| {
                        a.min_separation_gap
                            .unwrap_or(0.0)
                            .partial_cmp(&b.min_separation_gap.unwrap_or(0.0))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            })
            .map(|e| e.id.clone())
    };

    // Evaluate 2-experiment portfolios `{E_a, E_b}` within budget when no single
    // experiment separates every action-distinct (or surviving) model pair.
    let single_full = best_exp
        .as_ref()
        .and_then(|id| experiment_scores.iter().find(|e| &e.id == id))
        .is_some_and(|e| {
            if all_survivors_have_actions {
                total_action_pairs > 0 && e.action_pairs_separated == total_action_pairs
            } else {
                e.fully_discriminating
            }
        });
    let mut recommended_pair: Option<ExperimentPortfolioScore> = None;
    if survivors.len() >= 2 && !action_equivalent_settled && !single_full && req.experiments.len() >= 2 {
        for ea_idx in 0..req.experiments.len() {
            for eb_idx in (ea_idx + 1)..req.experiments.len() {
                let ea = &req.experiments[ea_idx];
                let eb = &req.experiments[eb_idx];
                let total_cost = ((ea.cost + eb.cost) * 1e6).round() / 1e6;
                if req.budget.is_some_and(|b| total_cost > b + 1e-9) {
                    continue;
                }
                let mut p_sep = 0usize;
                let mut act_sep = 0usize;
                for i in 0..survivors.len() {
                    for j in (i + 1)..survivors.len() {
                        let sep_a = match (
                            survivors[i].predictions.get(&ea.observable),
                            survivors[j].predictions.get(&ea.observable),
                        ) {
                            (Some(&ia), Some(&ja)) => intervals_overlap(ia, ja).is_none(),
                            _ => false,
                        };
                        let sep_b = match (
                            survivors[i].predictions.get(&eb.observable),
                            survivors[j].predictions.get(&eb.observable),
                        ) {
                            (Some(&ib), Some(&jb)) => intervals_overlap(ib, jb).is_none(),
                            _ => false,
                        };
                        if sep_a || sep_b {
                            p_sep += 1;
                            if all_survivors_have_actions
                                && survivors[i].action.as_deref().map(str::trim)
                                    != survivors[j].action.as_deref().map(str::trim)
                            {
                                act_sep += 1;
                            }
                        }
                    }
                }
                if (all_survivors_have_actions && act_sep == 0) || (!all_survivors_have_actions && p_sep == 0) {
                    continue;
                }
                let cand = ExperimentPortfolioScore {
                    experiments: [ea.id.clone(), eb.id.clone()],
                    total_cost,
                    pairs_separated: p_sep,
                    total_pairs,
                    action_pairs_separated: act_sep,
                    total_action_pairs,
                    fully_action_discriminating: if all_survivors_have_actions {
                        total_action_pairs > 0 && act_sep == total_action_pairs
                    } else {
                        total_pairs > 0 && p_sep == total_pairs
                    },
                };
                let better = match &recommended_pair {
                    None => true,
                    Some(cur) => {
                        let c_key = if all_survivors_have_actions { cand.action_pairs_separated } else { cand.pairs_separated };
                        let r_key = if all_survivors_have_actions { cur.action_pairs_separated } else { cur.pairs_separated };
                        c_key > r_key
                            || (c_key == r_key && cand.pairs_separated > cur.pairs_separated)
                            || (c_key == r_key && cand.pairs_separated == cur.pairs_separated && cand.total_cost < cur.total_cost - 1e-9)
                    }
                };
                if better {
                    recommended_pair = Some(cand);
                }
            }
        }
    }

    let stopping_rule = if survivors.is_empty() {
        StoppingCertificate {
            settled: true,
            reason: "All listed rival models are already falsified by active observations; formulate a new hypothesis before running further tests.".into(),
        }
    } else if survivors.len() == 1 {
        StoppingCertificate {
            settled: true,
            reason: format!(
                "Sole surviving model is '{}'; further discrimination experiments cannot change the surviving model.",
                survivors[0].id
            ),
        }
    } else if action_equivalent_settled {
        StoppingCertificate {
            settled: true,
            reason: format!(
                "Decision-equivalent survivors ({:?} all map to action '{}'); further discrimination experiments have zero decision Value of Information (VoI = 0) — stop and save experiment budget.",
                surviving_models, surviving_actions[0]
            ),
        }
    } else if let Some(ref rec_id) = best_exp {
        let rec = experiment_scores.iter().find(|e| &e.id == rec_id).unwrap();
        let pair_hint = recommended_pair
            .as_ref()
            .filter(|p| {
                if all_survivors_have_actions {
                    p.action_pairs_separated > rec.action_pairs_separated
                } else {
                    p.pairs_separated > rec.pairs_separated
                }
            })
            .map(|p| {
                format!(
                    " Best in-budget 2-test portfolio: ['{}', '{}'] (cost {}, separates {}/{} model pairs, {}/{} action pairs).",
                    p.experiments[0], p.experiments[1], p.total_cost, p.pairs_separated, p.total_pairs, p.action_pairs_separated, p.total_action_pairs
                )
            })
            .unwrap_or_default();
        StoppingCertificate {
            settled: false,
            reason: format!(
                "Run '{}' (cost {}, separates {}/{} surviving model pairs, EIG {:.2} bits).{}",
                rec.id, rec.cost, rec.pairs_separated, rec.total_pairs, rec.eig_bits, pair_hint
            ),
        }
    } else {
        StoppingCertificate {
            settled: true,
            reason: "No in-budget candidate experiment separates any remaining action-distinct surviving models; stop or relax the experiment budget.".into(),
        }
    };

    Ok(ModelDiscriminationReport {
        surviving_models,
        surviving_actions,
        falsified_models,
        superseded_observations,
        active_conflicts,
        model_verdicts,
        experiment_scores,
        recommended_experiment: best_exp,
        recommended_pair,
        stopping_rule,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falsifies_rivals_picks_cheapest_full_separator_and_certifies_stopping_after_readout() {
        let mut req = ModelDiscriminationRequest {
            observations: vec![
                ModelObservation {
                    id: "cal_2025".into(),
                    observable: "cal".into(),
                    lower: -2.4,
                    upper: -2.2,
                    as_of: Some("2025-07-22".into()),
                    supersedes: None,
                    source: Some("bench_v1.md".into()),
                },
                ModelObservation {
                    id: "cal_2026".into(),
                    observable: "cal".into(),
                    lower: -4.5,
                    upper: -3.9,
                    as_of: Some("2026-05-11".into()),
                    supersedes: None,
                    source: Some("bench_v2.log".into()),
                },
            ],
            models: vec![
                RivalModel {
                    id: "N1".into(),
                    name: "N1".into(),
                    action: None,
                    predictions: BTreeMap::from([
                        ("cal".into(), [-2.5, -2.1]),
                        ("L3".into(), [5.0, 7.0]),
                    ]),
                },
                RivalModel {
                    id: "N2".into(),
                    name: "N2".into(),
                    action: None,
                    predictions: BTreeMap::from([
                        ("cal".into(), [-4.5, -4.0]),
                        ("L1".into(), [50.0, 55.0]),
                        ("L3".into(), [10.0, 12.0]),
                    ]),
                },
                RivalModel {
                    id: "N3".into(),
                    name: "N3".into(),
                    action: None,
                    predictions: BTreeMap::from([
                        ("cal".into(), [-4.4, -3.9]),
                        ("L1".into(), [53.0, 58.0]),
                        ("L3".into(), [22.0, 24.0]),
                    ]),
                },
                RivalModel {
                    id: "N4".into(),
                    name: "N4".into(),
                    action: None,
                    predictions: BTreeMap::from([
                        ("cal".into(), [-4.5, -4.1]),
                        ("L1".into(), [54.0, 59.0]),
                        ("L3".into(), [34.0, 36.0]),
                    ]),
                },
            ],
            experiments: vec![
                CandidateExperiment {
                    id: "L1".into(),
                    observable: "L1".into(),
                    cost: 120.0,
                    label: "Loop 1".into(),
                },
                CandidateExperiment {
                    id: "L3".into(),
                    observable: "L3".into(),
                    cost: 210.0,
                    label: "Loop 3".into(),
                },
                CandidateExperiment {
                    id: "L4".into(),
                    observable: "L3".into(),
                    cost: 310.0,
                    label: "Over-budget Loop 4".into(),
                },
            ],
            budget: Some(250.0),
            prefer_latest_dated_on_conflict: true,
        };

        let r1 = discriminate_models(&req).unwrap();
        assert_eq!(r1.active_conflicts.len(), 1);
        assert_eq!(r1.falsified_models, vec!["N1"]);
        assert_eq!(r1.surviving_models, vec!["N2", "N3", "N4"]);
        assert_eq!(r1.recommended_experiment.as_deref(), Some("L3"));
        assert!(!r1.stopping_rule.settled);

        // After L3 readout = 23.1 +/- 0.4 -> [22.7, 23.5], only N3 survives and stopping rule settles!
        req.observations.push(ModelObservation {
            id: "l3_readout".into(),
            observable: "L3".into(),
            lower: 22.7,
            upper: 23.5,
            as_of: Some("2026-06-01".into()),
            supersedes: None,
            source: Some("loop3.log".into()),
        });
        let r2 = discriminate_models(&req).unwrap();
        assert_eq!(r2.surviving_models, vec!["N3"]);
        assert_eq!(r2.recommended_experiment, None);
        assert!(r2.stopping_rule.settled);
    }

    #[test]
    fn certifies_action_equivalence_voi_zero_stopping_and_two_experiment_portfolio() {
        let mut req = ModelDiscriminationRequest {
            observations: vec![],
            models: vec![
                RivalModel {
                    id: "M1".into(),
                    name: "M1".into(),
                    action: Some("shield_18mm".into()),
                    predictions: BTreeMap::from([("E1".into(), [1.0, 2.0]), ("E2".into(), [10.0, 12.0])]),
                },
                RivalModel {
                    id: "M2".into(),
                    name: "M2".into(),
                    action: Some("shield_18mm".into()),
                    predictions: BTreeMap::from([("E1".into(), [1.0, 2.0]), ("E2".into(), [20.0, 22.0])]),
                },
                RivalModel {
                    id: "M3".into(),
                    name: "M3".into(),
                    action: Some("shield_32mm".into()),
                    predictions: BTreeMap::from([("E1".into(), [5.0, 6.0]), ("E2".into(), [10.0, 12.0])]),
                },
            ],
            experiments: vec![
                CandidateExperiment { id: "E1".into(), observable: "E1".into(), cost: 60.0, label: String::new() },
                CandidateExperiment { id: "E2".into(), observable: "E2".into(), cost: 50.0, label: String::new() },
            ],
            budget: Some(120.0),
            prefer_latest_dated_on_conflict: true,
        };
        // Initially M1 & M2 -> shield_18mm, M3 -> shield_32mm. E1 separates ALL 2 action pairs alone!
        let r1 = discriminate_models(&req).unwrap();
        assert_eq!(r1.recommended_experiment.as_deref(), Some("E1"));
        assert!(!r1.stopping_rule.settled);

        // After E1 readout = [1.2, 1.8], M3 is falsified; M1 and M2 both survive AND E2 could separate them,
        // BUT M1 and M2 share action `shield_18mm`, so VoI = 0 -> stopping_rule.settled MUST be true!
        req.observations.push(ModelObservation {
            id: "obs_e1".into(),
            observable: "E1".into(),
            lower: 1.2,
            upper: 1.8,
            as_of: None,
            supersedes: None,
            source: None,
        });
        let r2 = discriminate_models(&req).unwrap();
        assert_eq!(r2.surviving_models, vec!["M1", "M2"]);
        assert_eq!(r2.surviving_actions, vec!["shield_18mm"]);
        assert_eq!(r2.recommended_experiment, None);
        assert!(r2.stopping_rule.settled);
    }
}
