//! Lossless bidirectional bridge between `decisions::History` and `ProspectGraph`.
//!
//! Unites Prospector's two internal representations so any linked decision
//! workspace can run `WorkspaceSolver` (`QuickXplain` cross-domain minimal
//! conflict relaxations, Tarjan `DSM` cycle tearing, Morris `STNU` dynamic
//! controllability, Toulmin/Pollock defeasible `ArgumentNode` defeat, and
//! `BED-LLM` EIG next-probe ranking), render in all 10 `OutputFormat` domain
//! compilers + `AgentExecutionBundle`, and open in the Spatial Canvas or
//! `"Grill Us"` / `canvas` / `soka` ephemeral tunnels.

use std::collections::{BTreeMap, BTreeSet};

use crate::calculation::{Expr, Op, Rule};
use crate::decisions::{Decision, Fact, History, Kind, Patch, Status};
use crate::epistemic::CredalInterval;
use crate::models::{
    ArgumentNode, DecisionNode, DecisionStatus, DoorKind, Module, ProspectGraph, ResourceBorder,
    ScenarioTest, Seam, WorkspacePhase,
};
use crate::morphology::{
    ConsistencyLayer, CrossConsistencyRule, MorphologicalDimension, MorphologicalField, OptionCost,
};

fn sum_expr_draws(expr: &Expr, history: &History) -> Option<(f64, f64, String)> {
    match expr {
        Expr::Fact(fid) => {
            let f = history.fact(fid)?;
            if f.withdrawn || !matches!(f.kind, Kind::Observed | Kind::Supplied) {
                return None;
            }
            let lo = f.value?;
            let hi = f.upper.unwrap_or(lo);
            if !lo.is_finite() || !hi.is_finite() || lo < 0.0 || hi < lo {
                return None;
            }
            Some((lo, hi, f.unit.clone()))
        }
        Expr::Add(items) => {
            let mut total_lo = 0.0;
            let mut total_hi = 0.0;
            let mut unit: Option<String> = None;
            for item in items {
                let (lo, hi, u) = sum_expr_draws(item, history)?;
                if let Some(ref prev_u) = unit {
                    if prev_u != &u {
                        return None;
                    }
                } else {
                    unit = Some(u);
                }
                total_lo += lo;
                total_hi += hi;
            }
            Some((total_lo, total_hi, unit.unwrap_or_else(|| "1".into())))
        }
        Expr::Mul(items) if items.len() == 2 => match (&items[0], &items[1]) {
            (Expr::Factor(k), other) | (other, Expr::Factor(k)) => {
                let (lo, hi, u) = sum_expr_draws(other, history)?;
                let factor = f64::from(*k);
                Some((lo * factor, hi * factor, u))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Project a `decisions::History` onto a Simonian `ProspectGraph` while
/// preserving any existing STNU `temporal_links`, `morphology`, or board
/// geometry on `base`.
pub fn project_history_to_graph(history: &History, base: &ProspectGraph) -> ProspectGraph {
    let mut graph = base.clone();
    if !history.workspace_id.is_empty() {
        graph.id = history.workspace_id.clone();
    }
    let live_decisions: Vec<&Decision> = history.current().collect();
    if live_decisions.is_empty() {
        return graph;
    }

    if let Some(focus) = history
        .decision(&history.focus)
        .or_else(|| live_decisions.first().copied())
    {
        if graph.title.trim().is_empty() || graph.title == "Workspace" {
            graph.title = focus.objective.clone();
        }
        if graph.vision_statement.trim().is_empty() {
            graph.vision_statement = focus.objective.clone();
        }
    }

    let all_committed = live_decisions
        .iter()
        .all(|d| d.status == Status::Committed);
    graph.phase = if all_committed {
        WorkspacePhase::CommitmentSpace
    } else {
        WorkspacePhase::PossibilitySpace
    };

    let active_contradictions = history.all_active_contradictions();
    let mut conflict_peers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (a, b) in &active_contradictions {
        conflict_peers.entry(a.clone()).or_default().push(b.clone());
        conflict_peers.entry(b.clone()).or_default().push(a.clone());
    }

    let mut existing_borders: BTreeSet<String> =
        graph.resource_borders.iter().map(|b| b.id.clone()).collect();
    let mut existing_seams: BTreeSet<(String, String)> = graph
        .seams
        .iter()
        .map(|s| (s.source_module_id.clone(), s.target_module_id.clone()))
        .collect();

    for dec in &live_decisions {
        let mut resource_draws: BTreeMap<String, CredalInterval> = BTreeMap::new();

        // Project upper-bound `Compare` checks (`draw <= cap_fact`) into ResourceBorders + draws.
        for chk in &dec.checks {
            if let Rule::Compare {
                left,
                op: Op::Le | Op::Lt,
                right: Expr::Fact(cap_id),
            } = &chk.rule
                && let Some(cap_fact) = history.fact(cap_id)
                && !cap_fact.withdrawn
                && let Some(cap_val) = cap_fact.value
                && cap_val.is_finite()
                && cap_val > 0.0
                && let Some((lo, hi, draw_unit)) = sum_expr_draws(left, history)
                && (cap_fact.unit == draw_unit || cap_fact.unit.is_empty())
            {
                let unit = if cap_fact.unit.is_empty() {
                    draw_unit
                } else {
                    cap_fact.unit.clone()
                };
                if existing_borders.insert(cap_id.clone()) {
                    graph.resource_borders.push(ResourceBorder {
                        id: cap_id.clone(),
                        label: if cap_fact.text.trim().is_empty() {
                            chk.label.clone()
                        } else {
                            cap_fact.text.clone()
                        },
                        ceiling: cap_val,
                        unit: unit.clone(),
                        hard_limit: cap_fact.quality != "estimate",
                        stretch_ceiling: cap_fact.upper.filter(|&u| u > cap_val),
                        provisional: matches!(cap_fact.kind, Kind::Assumption),
                    });
                }
                if let Ok(iv) = CredalInterval::new(lo, hi, &unit) {
                    resource_draws.insert(cap_id.clone(), iv);
                }
            }
        }

        // Project facts & dated contradictions into Toulmin ArgumentNodes.
        let mut arguments = Vec::new();
        for fid in &dec.sources {
            let Some(f) = history.fact(fid) else {
                continue;
            };
            if f.withdrawn || f.auxiliary {
                continue;
            }
            let peers = conflict_peers.get(fid).cloned().unwrap_or_default();
            if !peers.is_empty() || !dec.claims.is_empty() {
                let cite = match &f.as_of {
                    Some(d) => format!("{} (as_of {d}): {}", f.source, f.quote),
                    None => format!("{}: {}", f.source, f.quote),
                };
                arguments.push(ArgumentNode {
                    id: format!("arg_{fid}"),
                    claim: f.text.clone(),
                    grounds: vec![cite],
                    warrant: if dec.rationale.trim().is_empty() {
                        format!("Supports decision '{}'", dec.id)
                    } else {
                        dec.rationale.clone()
                    },
                    rebutters: peers.into_iter().map(|p| format!("arg_{p}")).collect(),
                    undercutters: Vec::new(),
                    supports: Vec::new(),
                });
            }
        }
        for cl in &dec.claims {
            arguments.push(ArgumentNode {
                id: format!("claim_{}_{}", dec.id, cl.id),
                claim: cl.text.clone(),
                grounds: cl.facts.clone(),
                warrant: if cl.reverse_if.trim().is_empty() {
                    dec.rationale.clone()
                } else {
                    format!("Holds unless: {}", cl.reverse_if)
                },
                rebutters: Vec::new(),
                undercutters: if cl.reverse_if.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![cl.reverse_if.clone()]
                },
                supports: Vec::new(),
            });
        }

        let check_badge = if dec.results.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = dec
                .results
                .iter()
                .map(|r| format!("{}: {}", r.id, r.evaluation.status.as_str()))
                .collect();
            format!(" [{}]", parts.join(", "))
        };
        let status_tag = match dec.status {
            Status::Committed => "committed",
            Status::NeedsReview => "needs_review",
            Status::Open if dec.stale => "open(stale)",
            Status::Open => "open",
        };
        let chosen = dec
            .commitment
            .clone()
            .or_else(|| (!dec.recommendation.trim().is_empty()).then(|| dec.recommendation.clone()));
        let agg = format!(
            "{status_tag}: {}{check_badge}",
            chosen.as_deref().unwrap_or(dec.objective.as_str())
        );

        let dec_node = DecisionNode {
            id: dec.id.clone(),
            title: dec.objective.clone(),
            door_kind: if dec.commitment.is_some() {
                DoorKind::OneWay
            } else {
                DoorKind::TwoWay
            },
            status: match dec.status {
                Status::Committed => DecisionStatus::Locked,
                Status::NeedsReview => DecisionStatus::Tentative,
                Status::Open if !dec.next_test.trim().is_empty() && chosen.is_none() => {
                    DecisionStatus::DeferredToSpike
                }
                Status::Open if chosen.is_some() => DecisionStatus::Tentative,
                Status::Open => DecisionStatus::Unprobed,
            },
            candidates: {
                let mut cands = Vec::new();
                if let Some(ref sel) = chosen {
                    cands.push(sel.clone());
                }
                for alt in &dec.reasoning.alternatives {
                    if !cands.contains(alt) {
                        cands.push(alt.clone());
                    }
                }
                cands
            },
            selected: chosen,
            rationale: dec.rationale.clone(),
            volatility_rank: if dec.status == Status::NeedsReview || dec.stale {
                3
            } else {
                1
            },
            priority_rank: 1,
            veto_condition: (!dec.priority.trim().is_empty()).then(|| dec.priority.clone()),
        };

        let module = Module {
            id: dec.id.clone(),
            name: if dec.objective.len() <= 48 && !dec.objective.trim().is_empty() {
                dec.objective.clone()
            } else {
                dec.id.clone()
            },
            purpose: dec.objective.clone(),
            aggregate_summary: agg,
            phase: if dec.status == Status::Committed {
                WorkspacePhase::CommitmentSpace
            } else {
                WorkspacePhase::PossibilitySpace
            },
            decisions: vec![dec_node],
            arguments,
            resource_draws,
            parent_ideas: Vec::new(),
        };

        if let Some(existing) = graph.modules.iter_mut().find(|m| m.id == dec.id) {
            *existing = module;
        } else {
            graph.modules.push(module);
        }

        // Project `depends_on` edges into Simonian Seams.
        for parent in &dec.depends_on {
            if existing_seams.insert((parent.clone(), dec.id.clone())) {
                let parent_dec = history.decision(parent);
                let tension = parent_dec.and_then(|p| {
                    (p.status == Status::NeedsReview).then(|| {
                        format!(
                            "Parent commitment '{}' needs review; verify downstream '{}'.",
                            p.id, dec.id
                        )
                    })
                });
                graph.seams.push(Seam {
                    id: format!("seam_{parent}_{}", dec.id),
                    source_module_id: parent.clone(),
                    target_module_id: dec.id.clone(),
                    interface_contract: format!("{} -> {}", parent, dec.id),
                    coupling_strength: if tension.is_some() {
                        "strong".into()
                    } else {
                        "moderate".into()
                    },
                    unresolved_tension: tension,
                });
            }
        }

        // Project contingencies & next_test into executable Kruchten (+1) ScenarioTests.
        for (cidx, branch) in dec.contingencies.iter().enumerate() {
            let sc_id = format!("sc_{}_{}", dec.id, cidx + 1);
            if !graph.scenarios.iter().any(|s| s.id == sc_id) {
                let cond = branch
                    .when
                    .iter()
                    .map(|(k, v)| format!("{k}={}", v.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
                graph.scenarios.push(ScenarioTest {
                    id: sc_id,
                    module_id: Some(dec.id.clone()),
                    stimulus: format!("When check outcomes are [{cond}]"),
                    context: dec.objective.clone(),
                    expected_outcome: branch.recommendation.clone(),
                    is_veto_invariant: true,
                });
            }
        }
        if !dec.next_test.trim().is_empty() {
            let sc_id = format!("sc_next_{}", dec.id);
            if !graph.scenarios.iter().any(|s| s.id == sc_id) {
                graph.scenarios.push(ScenarioTest {
                    id: sc_id,
                    module_id: Some(dec.id.clone()),
                    stimulus: format!("Reversal / verification trigger on '{}'", dec.id),
                    context: dec.objective.clone(),
                    expected_outcome: dec.next_test.clone(),
                    is_veto_invariant: dec.status == Status::Committed,
                });
            }
        }

        // Project MenuSpec into MorphologicalField when graph lacks morphology.
        if graph.morphology.is_none()
            && let Some(ref menu) = dec.menu
        {
            let mut dims = Vec::new();
            let mut opt_to_dim = BTreeMap::new();
            for (gi, grp) in menu.groups.iter().enumerate() {
                let dim_id = format!("{}_g{}", dec.id, gi + 1);
                let opts: Vec<String> = grp.0.keys().cloned().collect();
                for o in &opts {
                    opt_to_dim.insert(o.clone(), dim_id.clone());
                }
                dims.push(MorphologicalDimension {
                    id: dim_id,
                    label: format!("Stage {}", gi + 1),
                    options: opts,
                });
            }
            let mut rules = Vec::new();
            for [a, b] in &menu.banned {
                if let (Some(da), Some(db)) = (opt_to_dim.get(a), opt_to_dim.get(b)) {
                    rules.push(CrossConsistencyRule {
                        dim_a: da.clone(),
                        opt_a: a.clone(),
                        dim_b: db.clone(),
                        opt_b: b.clone(),
                        layer: ConsistencyLayer::Empirical,
                        reason: format!("Menu exclusion: {a} incompatible with {b}"),
                    });
                }
            }
            for l in &menu.locked {
                if let Some(dl) = opt_to_dim.get(l) {
                    graph
                        .morphology_commitments
                        .locked
                        .insert(dl.clone(), l.clone());
                }
            }
            for (ui, u_name) in menu.units.iter().enumerate() {
                let b_id = format!("menu_{}_{}", dec.id, u_name);
                let cap_v = menu.caps[ui];
                if cap_v < (1_u64 << 52) && existing_borders.insert(b_id.clone()) {
                    graph.resource_borders.push(ResourceBorder {
                        id: b_id.clone(),
                        label: format!("{} ({})", u_name, dec.id),
                        ceiling: cap_v as f64,
                        unit: u_name.clone(),
                        hard_limit: u_name != &menu.target,
                        stretch_ceiling: None,
                        provisional: false,
                    });
                    for grp in &menu.groups {
                        for (opt_id, costs) in &grp.0 {
                            if let Some(dim_id) = opt_to_dim.get(opt_id) {
                                let c = costs[ui] as f64;
                                graph.morphology_commitments.option_costs.push(OptionCost {
                                    dimension: dim_id.clone(),
                                    option: opt_id.clone(),
                                    border_id: b_id.clone(),
                                    lower: c,
                                    upper: c,
                                });
                            }
                        }
                    }
                }
            }
            graph.morphology = Some(MorphologicalField {
                dimensions: dims,
                incompatibilities: rules,
            });
        }
    }

    graph
}

/// Extract changed border ceilings from an updated `ProspectGraph` back into
/// `(decision_id, Patch)` updates so Spatial Canvas ceiling edits flow through
/// revisioned `History` operations cleanly.
pub fn patches_from_graph_borders(
    history: &History,
    updated_graph: &ProspectGraph,
) -> Vec<(String, Patch)> {
    let mut out = Vec::new();
    for border in &updated_graph.resource_borders {
        let Some(existing_fact) = history.fact(&border.id) else {
            continue;
        };
        if existing_fact.withdrawn {
            continue;
        }
        if existing_fact
            .value
            .is_some_and(|v| (v - border.ceiling).abs() > 1e-9)
            && let Some(owner_dec) = history
                .current()
                .find(|d| d.sources.contains(&border.id))
        {
            let mut updated_fact: Fact = existing_fact.clone();
            updated_fact.value = Some(border.ceiling);
            updated_fact.kind = Kind::Supplied;
            updated_fact.source = "Studio border pin".into();
            updated_fact.quote = format!("{} {}", border.ceiling, border.unit);
            out.push((
                owner_dec.id.clone(),
                Patch {
                    facts: vec![updated_fact],
                    ..Default::default()
                },
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calculation::Expr;
    use crate::decisions::Check;
    use crate::workspace_solver::WorkspaceSolver;

    #[test]
    fn projects_linked_decisions_checks_and_contradictions_for_workspace_solver() {
        use crate::elicitation::ElicitationSessionState;
        let g = ProspectGraph {
            id: "ws-bridge-1".into(),
            title: "Workspace".into(),
            domain_id: "hardware-design".into(),
            vision_statement: String::new(),
            non_goals: vec![],
            phase: WorkspacePhase::PossibilitySpace,
            resource_borders: vec![],
            modules: vec![],
            seams: vec![],
            morphology: None,
            morphology_commitments: Default::default(),
            temporal_links: vec![],
            scenarios: vec![],
            probe_history: vec![],
            ordered_checks: vec![],
            declined_border_ids: Default::default(),
            board_nodes: vec![],
            board_edges: vec![],
            board_initialized: false,
            board_synced_sources: Default::default(),
            board_synced_states: Default::default(),
            board_messages: vec![],
        };
        let root_patch = Patch {
            objective: Some("Power bus".into()),
            recommendation: Some("Use 64 W cold-derated bus".into()),
            facts: vec![
                Fact {
                    id: "power_cap".into(),
                    text: "Cold power cap 64 W".into(),
                    kind: Kind::Observed,
                    quality: "hard_bound".into(),
                    value: Some(64.0),
                    unit: "W".into(),
                    source: "errata.log".into(),
                    quote: "64 W".into(),
                    as_of: Some("2026-05-03".into()),
                    conflicts_with: vec!["power_old".into()],
                    ..Default::default()
                },
                Fact {
                    id: "power_old".into(),
                    text: "Datasheet 80 W".into(),
                    kind: Kind::Observed,
                    quality: "hard_bound".into(),
                    value: Some(80.0),
                    unit: "W".into(),
                    source: "spec.md".into(),
                    quote: "80 W".into(),
                    as_of: Some("2025-10-12".into()),
                    ..Default::default()
                },
                Fact {
                    id: "power_draw".into(),
                    text: "Peak draw 72 W".into(),
                    kind: Kind::Supplied,
                    quality: "exact".into(),
                    value: Some(72.0),
                    unit: "W".into(),
                    source: "Owner".into(),
                    quote: "72 W".into(),
                    ..Default::default()
                },
            ],
            checks: Some(vec![Check {
                id: "bus_ok".into(),
                label: "Bus fits".into(),
                rule: Rule::Compare {
                    left: Expr::Fact("power_draw".into()),
                    op: Op::Le,
                    right: Expr::Fact("power_cap".into()),
                },
            }]),
            ..Default::default()
        };
        let s1 = ElicitationSessionState::new(g, "")
            .project("power_bus", "decide", &root_patch, Default::default())
            .unwrap();
        let child_patch = Patch {
            objective: Some("Flight controller".into()),
            recommendation: Some("Dual MCU".into()),
            depends_on: Some(vec!["power_bus".into()]),
            ..Default::default()
        };
        let s2 = s1
            .project("flight_ctrl", "decide", &child_patch, Default::default())
            .unwrap();

        let projected = project_history_to_graph(&s2.decisions, &s2.graph);
        assert_eq!(projected.modules.len(), 2);
        assert_eq!(projected.seams.len(), 1);
        assert_eq!(projected.resource_borders.len(), 1);
        let diag = WorkspaceSolver::new().analyze(&projected);
        assert!(!diag.feasible);
        assert!(!diag.preferred_relaxation.is_empty());
    }
}
