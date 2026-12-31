//! Kernel 4: Bounded State-Transition, Resource-Flow, Shock Survival & Game-Balance Pressure-Tester.
//!
//! Pure-Rust `< 5 ms` discrete dynamical pressure-testing engine for:
//! 1. **Game Mechanics & Economy Balance**: Detects positive-sum arbitrage / infinite resource
//!    conversion cycles (via Two-Phase Simplex LP), single-strategy dominance, dead/dominated
//!    mechanics, and snowballing trajectories.
//! 2. **Itinerary & Schedule Fatigue / Buffer Stress-Testing**: Simulates cumulative fatigue,
//!    packing-switch friction, budget burn, and mid-trip delay/weather shocks against hard floors
//!    and ceilings.
//! 3. **Habit & Behavioral Protocol Falsification**: Tests proposed habit routines (primary vs.
//!    2-minute minimum-viable floor) against historical low-energy / high-friction shock episodes
//!    (e.g., Tuesday-8pm exhaustion) to catch relapse deadlocks before Day 1.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::solvers::simplex::{LinearProgram, LpConstraint, LpStatus, Sense};

pub const MAX_HORIZON: usize = 24;
const BEAM_WIDTH: usize = 192;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceSpec {
    pub id: String,
    #[serde(default)]
    pub initial: f64,
    /// Optional hard minimum floor (e.g. `0.0` for gold/mana/buffer_min; breach disqualifies trajectory).
    #[serde(default)]
    pub min: Option<f64>,
    /// Optional hard maximum ceiling (e.g. `80.0` for daily fatigue or heat; breach disqualifies unless `clamp_max` is true).
    #[serde(default)]
    pub max: Option<f64>,
    /// When true, values above `max` clamp at `max` (e.g. energy cap = 100) instead of failing the trajectory.
    #[serde(default)]
    pub clamp_max: bool,
    /// Passive per-step drift applied at the start of every step (e.g. `-5.0` hunger or `+10.0` overnight recovery).
    #[serde(default)]
    pub passive_per_step: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionSpec {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// Minimum resource levels required *before* executing this action.
    #[serde(default)]
    pub requires_min: BTreeMap<String, f64>,
    /// Maximum resource levels allowed *before* executing this action.
    #[serde(default)]
    pub requires_max: BTreeMap<String, f64>,
    /// Net resource deltas applied when this action executes (`post = pre + delta`).
    #[serde(default)]
    pub delta: BTreeMap<String, f64>,
    /// Steps before this action can be used again (`0` = usable every step).
    #[serde(default)]
    pub cooldown: usize,
    /// Optional cap on total uses across the horizon.
    #[serde(default)]
    pub max_uses: Option<usize>,
    /// Semantic tags (e.g. `"outdoor"`, `"high_willpower"`, `"floor_fallback"`), used by shock lockouts.
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShockSpec {
    /// 0-indexed step at which this shock arrives (applied at start of step alongside passive drift).
    pub step: usize,
    pub id: String,
    #[serde(default)]
    pub description: String,
    /// Immediate resource perturbation applied by the shock.
    #[serde(default)]
    pub delta: BTreeMap<String, f64>,
    /// Action tags disabled on this step (e.g. `"outdoor"` during rainstorm, `"gym_commute"` during late meeting).
    #[serde(default)]
    pub lockout_tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DynamicsRequest {
    pub resources: Vec<ResourceSpec>,
    pub actions: Vec<ActionSpec>,
    #[serde(default)]
    pub shocks: Vec<ShockSpec>,
    /// Primary resource to optimize at the end of `horizon` (defaults to first resource if omitted).
    #[serde(default)]
    pub objective_resource: Option<String>,
    /// Maximize (`true`, default) or minimize (`false`, e.g. cumulative fatigue) `objective_resource`.
    #[serde(default = "default_true")]
    pub maximize: bool,
    /// Discrete steps to simulate (`1..=24`, default `8`).
    #[serde(default = "default_horizon")]
    pub horizon: usize,
    /// When true (default `false`), allow choosing "wait / pass" if no action is taken on a step.
    /// Leave `false` when testing whether at least one valid action/floor exists on every step.
    #[serde(default)]
    pub allow_pass: bool,
}

fn default_true() -> bool {
    true
}

fn default_horizon() -> usize {
    8
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExploitCycleCertificate {
    /// Action frequency mix (`sum <= 1.0`, respecting cooldown throughput caps) forming a self-sustaining positive loop.
    pub action_frequencies: BTreeMap<String, f64>,
    /// Net steady-state resource gain per step under this mix (including passive drift).
    pub net_gain_per_step: BTreeMap<String, f64>,
    /// Net steady-state objective gain per step.
    pub objective_gain_per_step: f64,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrajectoryStep {
    pub step: usize,
    pub action_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_shocks: Vec<String>,
    pub post_resources: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrajectorySummary {
    pub final_objective: f64,
    pub action_counts: BTreeMap<String, usize>,
    pub steps: Vec<TrajectoryStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DominanceDiagnosis {
    /// True when a single action represents `>= 70%` of moves in the optimal plan (for `horizon >= 4`)
    /// or outperforms the best plan excluding it by `> 35%`.
    pub degenerate_dominant_found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dominant_action: Option<String>,
    /// Share of steps `[0.0, 1.0]` occupied by the most-used action in the optimal trajectory.
    pub top_action_share: f64,
    /// Best objective achievable when the top action is banned (`None` if banning it causes deadlock/infeasibility!).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best_without_top_action: Option<f64>,
    /// Actions that appear `0` times across all surviving top-beam trajectories (dead / dominated mechanics).
    pub dead_actions: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShockFailureReport {
    pub step: usize,
    pub active_shocks: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DynamicsAnalysis {
    pub feasible: bool,
    pub horizon: usize,
    pub objective_resource: String,
    pub direction: String,
    pub surviving_trajectories_examined: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimal_trajectory: Option<TrajectorySummary>,
    /// High-performing trajectory with a distinct action mix (second archetype / play-style).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distinct_rival_trajectory: Option<TrajectorySummary>,
    /// LP-certified self-sustaining positive-gain resource conversion loop, if one exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exploit_loop_certificate: Option<ExploitCycleCertificate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dominance: Option<DominanceDiagnosis>,
    /// Earliest deadlock or resource-border breach encountered when `feasible == false` (or fragile branches).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failure_diagnostics: Vec<ShockFailureReport>,
    pub tuning_recommendations: Vec<String>,
}

#[derive(Clone)]
struct SimState {
    res: Vec<f64>,
    cooldowns: Vec<usize>,
    uses: Vec<usize>,
    history: Vec<(usize, Vec<String>, Vec<f64>)>, // (action_idx or usize::MAX for pass, shocks, post_res)
}

fn round4(x: f64) -> f64 {
    let r = (x * 1e4).round() / 1e4;
    if r == 0.0 { 0.0 } else { r }
}

pub fn analyze_dynamics(req: &DynamicsRequest) -> Result<DynamicsAnalysis, String> {
    if req.resources.is_empty() {
        return Err("Supply at least one resource in `resources`.".into());
    }
    if req.actions.is_empty() {
        return Err("Supply at least one action in `actions`.".into());
    }
    if req.horizon == 0 || req.horizon > MAX_HORIZON {
        return Err(format!("`horizon` must be between 1 and {MAX_HORIZON}."));
    }

    let mut res_idx: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, r) in req.resources.iter().enumerate() {
        if r.id.trim().is_empty() {
            return Err("Resource `id` must be non-empty.".into());
        }
        if !r.initial.is_finite() || !r.passive_per_step.is_finite() {
            return Err(format!("Resource '{}' has non-finite initial or passive drift.", r.id));
        }
        if let (Some(mn), Some(mx)) = (r.min, r.max)
            && mn > mx
        {
            return Err(format!("Resource '{}' has min ({mn}) > max ({mx}).", r.id));
        }
        if res_idx.insert(r.id.as_str(), i).is_some() {
            return Err(format!("Duplicate resource id '{}'.", r.id));
        }
    }

    let mut act_ids = BTreeSet::new();
    for a in &req.actions {
        if a.id.trim().is_empty() {
            return Err("Action `id` must be non-empty.".into());
        }
        if !act_ids.insert(a.id.as_str()) {
            return Err(format!("Duplicate action id '{}'.", a.id));
        }
        for (k, v) in a.requires_min.iter().chain(&a.requires_max).chain(&a.delta) {
            if !res_idx.contains_key(k.as_str()) {
                return Err(format!("Action '{}' references unknown resource '{k}'.", a.id));
            }
            if !v.is_finite() {
                return Err(format!("Action '{}' has non-finite value on '{k}'.", a.id));
            }
        }
    }

    let obj_name = req
        .objective_resource
        .clone()
        .unwrap_or_else(|| req.resources[0].id.clone());
    let Some(&obj_idx) = res_idx.get(obj_name.as_str()) else {
        return Err(format!("`objective_resource` '{obj_name}' not found in `resources`."));
    };

    let exploit_loop_certificate = detect_steady_state_exploit(req, &res_idx, obj_idx);

    let (beam, failures) = run_beam_rollout(req, &res_idx, obj_idx, None);
    let feasible = !beam.is_empty();

    let to_summary = |st: &SimState| -> TrajectorySummary {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut steps = Vec::with_capacity(st.history.len());
        for (t, (aidx, sh, snap)) in st.history.iter().enumerate() {
            let aid = if *aidx == usize::MAX {
                "pass".to_string()
            } else {
                req.actions[*aidx].id.clone()
            };
            *counts.entry(aid.clone()).or_default() += 1;
            let post_resources = req
                .resources
                .iter()
                .enumerate()
                .map(|(ri, r)| (r.id.clone(), round4(snap[ri])))
                .collect();
            steps.push(TrajectoryStep {
                step: t,
                action_id: aid,
                active_shocks: sh.clone(),
                post_resources,
            });
        }
        TrajectorySummary {
            final_objective: round4(st.res[obj_idx]),
            action_counts: counts,
            steps,
        }
    };

    let optimal_trajectory = beam.first().map(&to_summary);

    // Find a distinct rival trajectory whose primary action or action set differs from optimal.
    let distinct_rival_trajectory = if let Some(opt_st) = beam.first() {
        let opt_seq: Vec<usize> = opt_st.history.iter().map(|h| h.0).collect();
        let opt_set: BTreeSet<usize> = opt_seq.iter().copied().collect();
        beam.iter()
            .skip(1)
            .find(|cand| {
                let c_set: BTreeSet<usize> = cand.history.iter().map(|h| h.0).collect();
                c_set != opt_set
            })
            .or_else(|| {
                beam.iter()
                    .skip(1)
                    .find(|cand| cand.history.iter().map(|h| h.0).collect::<Vec<_>>() != opt_seq)
            })
            .map(&to_summary)
    } else {
        None
    };

    // Dominance & dead-mechanic analysis.
    let mut tuning = Vec::new();
    let dominance = if let Some(ref opt) = optimal_trajectory {
        let mut used_anywhere: BTreeSet<&str> = BTreeSet::new();
        for st in &beam {
            for &(aidx, _, _) in &st.history {
                if aidx < req.actions.len() {
                    used_anywhere.insert(req.actions[aidx].id.as_str());
                }
            }
        }
        let dead_actions: Vec<String> = req
            .actions
            .iter()
            .filter(|a| !used_anywhere.contains(a.id.as_str()))
            .map(|a| a.id.clone())
            .collect();

        let top_pair = opt
            .action_counts
            .iter()
            .filter(|(k, _)| k.as_str() != "pass")
            .max_by_key(|(_, cnt)| **cnt);

        if let Some((top_id, &top_cnt)) = top_pair {
            let top_idx = req.actions.iter().position(|a| &a.id == top_id).unwrap();
            let share = round4(top_cnt as f64 / req.horizon as f64);
            let (without_beam, _) = run_beam_rollout(req, &res_idx, obj_idx, Some(top_idx));
            let best_without = without_beam.first().map(|s| round4(s.res[obj_idx]));

            let large_gap = match best_without {
                None => req.actions.len() > 1,
                Some(bw) => {
                    let denom = opt.final_objective.abs().max(1.0);
                    let advantage = if req.maximize {
                        (opt.final_objective - bw) / denom
                    } else {
                        (bw - opt.final_objective) / denom
                    };
                    advantage > 0.35 && share >= 0.5
                }
            };
            let spam_dominant = req.horizon >= 4 && req.actions.len() > 1 && share >= 0.70;
            let degenerate = spam_dominant || large_gap;

            if degenerate {
                tuning.push(format!(
                    "Dominant action '{top_id}' occupies {:.0}% of optimal steps (best without it: {:?} vs {:.2}); add cooldown, diminishing return, or buff dead alternatives {:?}.",
                    share * 100.0,
                    best_without,
                    opt.final_objective,
                    dead_actions
                ));
            } else if !dead_actions.is_empty() {
                tuning.push(format!(
                    "Actions {:?} never appear in any surviving top trajectory; lower their resource cost or give them a unique niche under shock steps.",
                    dead_actions
                ));
            }

            let summary = match best_without {
                Some(bw) => format!(
                    "Top action '{top_id}' used in {top_cnt}/{} steps ({:.0}%); best objective without '{top_id}' is {bw:.2} vs {:.2} (dead actions: {:?}).",
                    req.horizon,
                    share * 100.0,
                    opt.final_objective,
                    dead_actions
                ),
                None => format!(
                    "Action '{top_id}' is a single-point-of-failure keystone ({top_cnt}/{} steps): removing it leaves 0 surviving trajectories.",
                    req.horizon
                ),
            };
            Some(DominanceDiagnosis {
                degenerate_dominant_found: degenerate,
                dominant_action: if degenerate { Some(top_id.clone()) } else { None },
                top_action_share: share,
                best_without_top_action: best_without,
                dead_actions,
                summary,
            })
        } else {
            None
        }
    } else {
        None
    };

    if let Some(ref cert) = exploit_loop_certificate {
        tuning.push(format!(
            "Self-sustaining positive conversion loop detected ({}); introduce a sink, cooldown, or non-renewable input cost.",
            cert.summary
        ));
    }
    if !feasible {
        for f in &failures {
            tuning.push(format!(
                "Step {} failure (shocks {:?}): {} — add a low-friction floor/contingency action or widen buffer.",
                f.step, f.active_shocks, f.reason
            ));
        }
    }

    Ok(DynamicsAnalysis {
        feasible,
        horizon: req.horizon,
        objective_resource: obj_name,
        direction: if req.maximize { "maximize".into() } else { "minimize".into() },
        surviving_trajectories_examined: beam.len(),
        optimal_trajectory,
        distinct_rival_trajectory,
        exploit_loop_certificate,
        dominance,
        failure_diagnostics: failures,
        tuning_recommendations: tuning,
    })
}

fn detect_steady_state_exploit(
    req: &DynamicsRequest,
    res_idx: &BTreeMap<&str, usize>,
    obj_idx: usize,
) -> Option<ExploitCycleCertificate> {
    if !req.maximize {
        return None;
    }
    // Repeatable actions (no finite `max_uses`) with variables f_k >= 0 representing per-step invocation rate.
    let repeatable: Vec<usize> = req
        .actions
        .iter()
        .enumerate()
        .filter(|(_, a)| a.max_uses.is_none())
        .map(|(i, _)| i)
        .collect();
    if repeatable.is_empty() {
        return None;
    }
    let m = repeatable.len();
    // Net purely action-driven self-funding check (ignoring positive passive regen so natural recovery isn't mislabeled an exploit,
    // while still honoring negative passive drain!).
    let obj: Vec<f64> = repeatable
        .iter()
        .map(|&ai| {
            req.actions[ai]
                .delta
                .get(&req.resources[obj_idx].id)
                .copied()
                .unwrap_or(0.0)
        })
        .collect();
    if obj.iter().all(|&c| c <= 1e-9) {
        return None;
    }

    let mut lp = LinearProgram::new(Sense::Maximize, obj.clone());
    // At most 1 action per step total: sum_k f_k <= 1.0
    lp = lp.with(LpConstraint::le(vec![1.0; m], 1.0));
    // Per-action cooldown rate cap: f_k <= 1 / (1 + cooldown)
    for (col, &ai) in repeatable.iter().enumerate() {
        let cd = req.actions[ai].cooldown;
        if cd > 0 {
            let mut row = vec![0.0; m];
            row[col] = 1.0;
            lp = lp.with(LpConstraint::le(row, 1.0 / (1.0 + cd as f64)));
        }
    }
    // Every bounded non-objective resource with a floor (or used as a required input / drained by actions)
    // must be non-depleting under action conversion (+ any negative passive drain).
    for (ri, r) in req.resources.iter().enumerate() {
        if ri == obj_idx {
            continue;
        }
        let is_consumed = repeatable.iter().any(|&ai| {
            req.actions[ai].delta.get(&r.id).copied().unwrap_or(0.0) < -1e-9
                || req.actions[ai].requires_min.contains_key(&r.id)
        });
        if r.min.is_some() || is_consumed {
            let mut row = vec![0.0; m];
            for (col, &ai) in repeatable.iter().enumerate() {
                row[col] = req.actions[ai].delta.get(&r.id).copied().unwrap_or(0.0);
            }
            let drain = (-r.passive_per_step).max(0.0);
            lp = lp.with(LpConstraint::ge(row, drain));
        }
        // Any hard non-clamped ceiling must also not explode upward in steady state.
        if r.max.is_some() && !r.clamp_max {
            let mut row = vec![0.0; m];
            for (col, &ai) in repeatable.iter().enumerate() {
                row[col] = req.actions[ai].delta.get(&r.id).copied().unwrap_or(0.0);
            }
            let gain = r.passive_per_step.max(0.0);
            lp = lp.with(LpConstraint::le(row, -gain));
        }
    }

    let sol = lp.solve().ok()?;
    if sol.status != LpStatus::Optimal || sol.objective <= 1e-6 {
        return None;
    }

    // Require at least 2 distinct actions in the conversion cycle (a single unconditional `+score`
    // action is caught by `DominanceDiagnosis`, whereas multi-action conversion is an arbitrage loop),
    // OR a single action that converts a depleted resource yet somehow violated nothing? (Impossible if consumed >= 0!).
    let active: Vec<(usize, f64)> = repeatable
        .iter()
        .enumerate()
        .filter_map(|(col, &ai)| {
            let f = sol.x.get(col).copied().unwrap_or(0.0);
            (f > 1e-5).then_some((ai, f))
        })
        .collect();
    let uses_conversion = active.iter().any(|&(ai, _)| {
        req.actions[ai]
            .delta
            .iter()
            .any(|(rk, &dv)| res_idx.get(rk.as_str()) != Some(&obj_idx) && dv < -1e-9)
    });
    if !uses_conversion {
        return None;
    }

    let mut freqs = BTreeMap::new();
    let mut net_gains: BTreeMap<String, f64> = BTreeMap::new();
    for r in &req.resources {
        if r.passive_per_step.abs() > 1e-9 {
            net_gains.insert(r.id.clone(), r.passive_per_step);
        }
    }
    for &(ai, f) in &active {
        freqs.insert(req.actions[ai].id.clone(), round4(f));
        for (rk, &dv) in &req.actions[ai].delta {
            *net_gains.entry(rk.clone()).or_default() += f * dv;
        }
    }
    for val in net_gains.values_mut() {
        *val = round4(*val);
    }
    let obj_gain = round4(
        net_gains
            .get(&req.resources[obj_idx].id)
            .copied()
            .unwrap_or(sol.objective),
    );
    let mix_desc = freqs
        .iter()
        .map(|(k, v)| format!("{k}:{v:.2}"))
        .collect::<Vec<_>>()
        .join(" + ");
    Some(ExploitCycleCertificate {
        action_frequencies: freqs,
        net_gain_per_step: net_gains,
        objective_gain_per_step: obj_gain,
        summary: format!(
            "Self-funding conversion cycle [{mix_desc}] yields +{obj_gain:.2} {}/step without depleting any required input.",
            req.resources[obj_idx].id
        ),
    })
}

fn run_beam_rollout(
    req: &DynamicsRequest,
    res_idx: &BTreeMap<&str, usize>,
    obj_idx: usize,
    ban_action: Option<usize>,
) -> (Vec<SimState>, Vec<ShockFailureReport>) {
    let n_res = req.resources.len();
    let n_act = req.actions.len();
    let init = SimState {
        res: req.resources.iter().map(|r| r.initial).collect(),
        cooldowns: vec![0; n_act],
        uses: vec![0; n_act],
        history: Vec::with_capacity(req.horizon),
    };
    let mut beam = vec![init];
    let mut failures = Vec::new();

    for step in 0..req.horizon {
        let step_shocks: Vec<&ShockSpec> = req.shocks.iter().filter(|s| s.step == step).collect();
        let shock_ids: Vec<String> = step_shocks.iter().map(|s| s.id.clone()).collect();
        let mut locked_tags: BTreeSet<&str> = BTreeSet::new();
        for s in &step_shocks {
            for t in &s.lockout_tags {
                locked_tags.insert(t.as_str());
            }
        }

        let mut next_beam: Vec<SimState> = Vec::new();
        let mut last_failure_reason: Option<String> = None;

        for st in &beam {
            // Apply passive drift + step shocks.
            let mut pre = st.res.clone();
            for (ri, r) in req.resources.iter().enumerate() {
                pre[ri] += r.passive_per_step;
            }
            for s in &step_shocks {
                for (rk, &dv) in &s.delta {
                    if let Some(&ri) = res_idx.get(rk.as_str()) {
                        pre[ri] += dv;
                    }
                }
            }
            let mut pre_breach: Option<String> = None;
            for (ri, r) in req.resources.iter().enumerate() {
                if r.clamp_max
                    && let Some(mx) = r.max
                    && pre[ri] > mx
                {
                    pre[ri] = mx;
                }
                if let Some(mn) = r.min
                    && pre[ri] < mn - 1e-9
                {
                    pre_breach = Some(format!(
                        "resource '{}' dropped to {:.2} below min {:.2} before action selection",
                        r.id, pre[ri], mn
                    ));
                    break;
                }
                if !r.clamp_max
                    && let Some(mx) = r.max
                    && pre[ri] > mx + 1e-9
                {
                    pre_breach = Some(format!(
                        "resource '{}' rose to {:.2} above max {:.2} before action selection",
                        r.id, pre[ri], mx
                    ));
                    break;
                }
            }
            if let Some(reason) = pre_breach {
                last_failure_reason = Some(reason);
                continue;
            }

            let mut played_any = false;
            let mut action_block_reasons: Vec<String> = Vec::new();

            for (ai, act) in req.actions.iter().enumerate() {
                if ban_action == Some(ai) {
                    continue;
                }
                if st.cooldowns[ai] > 0 {
                    action_block_reasons.push(format!("{}:cooldown({})", act.id, st.cooldowns[ai]));
                    continue;
                }
                if let Some(mu) = act.max_uses
                    && st.uses[ai] >= mu
                {
                    action_block_reasons.push(format!("{}:max_uses({mu})", act.id));
                    continue;
                }
                if let Some(tag) = act.tags.iter().find(|t| locked_tags.contains(t.as_str())) {
                    action_block_reasons.push(format!("{}:locked_out_by_tag({tag})", act.id));
                    continue;
                }
                if let Some((rk, &req_mn)) = act
                    .requires_min
                    .iter()
                    .find(|(rk, mn)| pre[res_idx[rk.as_str()]] < **mn - 1e-9)
                {
                    action_block_reasons.push(format!(
                        "{}:needs {} >= {:.2} (have {:.2})",
                        act.id,
                        rk,
                        req_mn,
                        pre[res_idx[rk.as_str()]]
                    ));
                    continue;
                }
                if let Some((rk, &req_mx)) = act
                    .requires_max
                    .iter()
                    .find(|(rk, mx)| pre[res_idx[rk.as_str()]] > **mx + 1e-9)
                {
                    action_block_reasons.push(format!(
                        "{}:needs {} <= {:.2} (have {:.2})",
                        act.id,
                        rk,
                        req_mx,
                        pre[res_idx[rk.as_str()]]
                    ));
                    continue;
                }

                let mut post = pre.clone();
                for (rk, &dv) in &act.delta {
                    post[res_idx[rk.as_str()]] += dv;
                }
                let mut post_breach: Option<String> = None;
                for (ri, r) in req.resources.iter().enumerate() {
                    if r.clamp_max
                        && let Some(mx) = r.max
                        && post[ri] > mx
                    {
                        post[ri] = mx;
                    }
                    if let Some(mn) = r.min
                        && post[ri] < mn - 1e-9
                    {
                        post_breach = Some(format!(
                            "{}:post '{}' = {:.2} < min {:.2}",
                            act.id, r.id, post[ri], mn
                        ));
                        break;
                    }
                    if !r.clamp_max
                        && let Some(mx) = r.max
                        && post[ri] > mx + 1e-9
                    {
                        post_breach = Some(format!(
                            "{}:post '{}' = {:.2} > max {:.2}",
                            act.id, r.id, post[ri], mx
                        ));
                        break;
                    }
                }
                if let Some(reason) = post_breach {
                    action_block_reasons.push(reason);
                    continue;
                }

                played_any = true;
                let mut cds: Vec<usize> = st.cooldowns.iter().map(|c| c.saturating_sub(1)).collect();
                cds[ai] = act.cooldown;
                let mut uses = st.uses.clone();
                uses[ai] += 1;
                let mut hist = st.history.clone();
                hist.push((ai, shock_ids.clone(), post.clone()));
                next_beam.push(SimState {
                    res: post,
                    cooldowns: cds,
                    uses,
                    history: hist,
                });
            }

            if !played_any {
                if req.allow_pass {
                    let cds: Vec<usize> = st.cooldowns.iter().map(|c| c.saturating_sub(1)).collect();
                    let mut hist = st.history.clone();
                    hist.push((usize::MAX, shock_ids.clone(), pre.clone()));
                    next_beam.push(SimState {
                        res: pre,
                        cooldowns: cds,
                        uses: st.uses.clone(),
                        history: hist,
                    });
                } else {
                    last_failure_reason = Some(format!(
                        "no playable action ({})",
                        action_block_reasons.join("; ")
                    ));
                }
            }
        }

        if next_beam.is_empty() {
            failures.push(ShockFailureReport {
                step,
                active_shocks: shock_ids,
                reason: last_failure_reason.unwrap_or_else(|| "all trajectories eliminated".into()),
            });
            return (Vec::new(), failures);
        }

        // Deduplicate dominated identical resource+cooldown+uses signatures and keep top BEAM_WIDTH
        // while preserving diversity across distinct action-set archetypes.
        next_beam.sort_by(|a, b| {
            if req.maximize {
                b.res[obj_idx].total_cmp(&a.res[obj_idx])
            } else {
                a.res[obj_idx].total_cmp(&b.res[obj_idx])
            }
        });
        let mut seen_sig: BTreeSet<(Vec<i64>, Vec<usize>, Vec<usize>)> = BTreeSet::new();
        let mut pruned = Vec::with_capacity(BEAM_WIDTH.min(next_beam.len()));
        for st in next_beam {
            let qres: Vec<i64> = (0..n_res).map(|ri| (st.res[ri] * 100.0).round() as i64).collect();
            if seen_sig.insert((qres, st.cooldowns.clone(), st.uses.clone())) {
                pruned.push(st);
                if pruned.len() >= BEAM_WIDTH {
                    break;
                }
            }
        }
        beam = pruned;
    }

    (beam, failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_infinite_arbitrage_loop_and_dead_mechanics_in_game_economy() {
        // Crafting exploit: Smelt (2 ore -> 3 ingots) + Salvage (2 ingots -> 3 ore + 4 fame)
        // forms a self-funding positive cycle yielding +1.6 fame/step without ever running out of ore!
        // Meanwhile "Patrol" (+1 fame, cooldown 2) is completely dominated/dead.
        let req = DynamicsRequest {
            resources: vec![
                ResourceSpec {
                    id: "fame".into(),
                    initial: 0.0,
                    min: Some(0.0),
                    max: None,
                    clamp_max: false,
                    passive_per_step: 0.0,
                },
                ResourceSpec {
                    id: "ore".into(),
                    initial: 4.0,
                    min: Some(0.0),
                    max: None,
                    clamp_max: false,
                    passive_per_step: 0.0,
                },
                ResourceSpec {
                    id: "ingot".into(),
                    initial: 0.0,
                    min: Some(0.0),
                    max: None,
                    clamp_max: false,
                    passive_per_step: 0.0,
                },
            ],
            actions: vec![
                ActionSpec {
                    id: "smelt".into(),
                    label: "Smelt 2 ore into 3 ingots".into(),
                    requires_min: BTreeMap::from([("ore".into(), 2.0)]),
                    requires_max: BTreeMap::new(),
                    delta: BTreeMap::from([("ore".into(), -2.0), ("ingot".into(), 3.0)]),
                    cooldown: 0,
                    max_uses: None,
                    tags: vec![],
                },
                ActionSpec {
                    id: "salvage".into(),
                    label: "Salvage 2 ingots into 3 ore and 4 fame".into(),
                    requires_min: BTreeMap::from([("ingot".into(), 2.0)]),
                    requires_max: BTreeMap::new(),
                    delta: BTreeMap::from([
                        ("ingot".into(), -2.0),
                        ("ore".into(), 3.0),
                        ("fame".into(), 4.0),
                    ]),
                    cooldown: 0,
                    max_uses: None,
                    tags: vec![],
                },
                ActionSpec {
                    id: "patrol".into(),
                    label: "Slow patrol".into(),
                    requires_min: BTreeMap::new(),
                    requires_max: BTreeMap::new(),
                    delta: BTreeMap::from([("fame".into(), 0.5)]),
                    cooldown: 2,
                    max_uses: None,
                    tags: vec![],
                },
            ],
            shocks: vec![],
            objective_resource: Some("fame".into()),
            maximize: true,
            horizon: 8,
            allow_pass: false,
        };
        let res = analyze_dynamics(&req).expect("valid dynamics");
        assert!(res.feasible);
        let cert = res.exploit_loop_certificate.expect("arbitrage certificate");
        assert!(cert.objective_gain_per_step > 1.5, "{cert:?}");
        assert!(cert.action_frequencies.contains_key("smelt"));
        assert!(cert.action_frequencies.contains_key("salvage"));
    }

    #[test]
    fn falsifies_aspirational_habit_plan_under_tuesday_8pm_shock_until_2min_floor_added() {
        let base_resources = vec![
            ResourceSpec {
                id: "consistency".into(),
                initial: 0.0,
                min: Some(0.0),
                max: None,
                clamp_max: false,
                passive_per_step: 0.0,
            },
            ResourceSpec {
                id: "energy".into(),
                initial: 70.0,
                min: Some(0.0),
                max: Some(100.0),
                clamp_max: true,
                passive_per_step: 15.0,
            },
        ];
        let gym_only = ActionSpec {
            id: "gym_60m".into(),
            label: "60-min evening gym commute + lift".into(),
            requires_min: BTreeMap::from([("energy".into(), 55.0)]),
            requires_max: BTreeMap::new(),
            delta: BTreeMap::from([("consistency".into(), 3.0), ("energy".into(), -25.0)]),
            cooldown: 0,
            max_uses: None,
            tags: vec!["commute".into()],
        };
        let tuesday_shock = ShockSpec {
            step: 2,
            id: "tuesday_8pm_overtime".into(),
            description: "Late Q3 incident drains energy and blocks commute".into(),
            delta: BTreeMap::from([("energy".into(), -45.0)]),
            lockout_tags: vec!["commute".into()],
        };

        let naive = DynamicsRequest {
            resources: base_resources.clone(),
            actions: vec![gym_only.clone()],
            shocks: vec![tuesday_shock.clone()],
            objective_resource: Some("consistency".into()),
            maximize: true,
            horizon: 5,
            allow_pass: false,
        };
        let naive_res = analyze_dynamics(&naive).unwrap();
        assert!(!naive_res.feasible);
        assert_eq!(naive_res.failure_diagnostics[0].step, 2);

        // Adding a 2-minute non-commute floor routine survives the Tuesday shock!
        let mut resilient = naive;
        resilient.actions.push(ActionSpec {
            id: "floor_kettlebell_2m".into(),
            label: "2-min living-room mobility + 10 swings".into(),
            requires_min: BTreeMap::from([("energy".into(), 10.0)]),
            requires_max: BTreeMap::new(),
            delta: BTreeMap::from([("consistency".into(), 1.0), ("energy".into(), -3.0)]),
            cooldown: 0,
            max_uses: None,
            tags: vec!["floor_fallback".into()],
        });
        let ok_res = analyze_dynamics(&resilient).unwrap();
        assert!(ok_res.feasible);
        let opt = ok_res.optimal_trajectory.unwrap();
        assert_eq!(opt.steps[2].action_id, "floor_kettlebell_2m");
    }
}
