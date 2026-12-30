//! Unified `WorkspaceSolver` facade: runs all three kernels over a [`ProspectGraph`] in one
//! pass and returns a structured [`WorkspaceDiagnostics`] report.
//!
//! Compilation of the graph into the Kernel-1 store:
//!
//! | Graph element | Store constraint | Role |
//! |---|---|---|
//! | morphology dimension | finite-domain variable | — |
//! | Logical cross-consistency rule / n-ary nogood | `Nogood` | hard background |
//! | Empirical cross-consistency rule / n-ary nogood | `Nogood` | relaxable (challenge the belief) |
//! | Normative rule | *not compiled* (Ritchey: feasibility before desirability) | reported separately |
//! | argument / rebutter / undercutter | `PutForward` + `Attack` | hard background |
//! | `ArgumentNode.supports` | `Justifies` | relaxable |
//! | module resource draw / option cost | `Draw` | hard background |
//! | hard resource border | `BorderCap` (optimistic sum) | relaxable, top priority |
//! | elastic resource border | `BorderCap` | relaxable, lowest priority |
//! | contingent temporal link | `Difference` | hard background |
//! | requirement temporal link | `Difference` | relaxable |
//! | locked option / locked decision | `Assign` | relaxable |
//! | ordered check (step sequence) | `Exclude` (incompatible options) + `Assign` (singleton requires) | relaxable (empirical tier, ahead of locks) |
//!
//! Relaxable constraints are ordered most-important-first:
//! hard caps > empirical rules > temporal requirements > locks > justifications > elastic caps.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::models::{
    BoardEdgeKind, BoardNodeState, DecisionStatus, ProspectGraph, board_node_active,
};
use crate::morphology::ConsistencyLayer;
use crate::solvers::constraint_store::{
    AcceptanceMode, ArgumentLabel, AttackKind, ConstraintDomain, ConstraintId, ConstraintKind,
    ConstraintStore, CostTerm, Literal,
};
use crate::solvers::dsm::{Dsm, DsmAnalysis};
use crate::solvers::quickxplain::{
    ConflictMember, ExplainOptions, describe, explain_cross_domain, quickxplain_store,
};
use crate::solvers::stnu::{LinkKind, StnuDcResult, check_dynamic_controllability};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSolverOptions {
    pub max_relaxation_size: usize,
    pub max_alternative_relaxations: usize,
    pub max_conflicts: usize,
}

impl Default for WorkspaceSolverOptions {
    fn default() -> Self {
        Self {
            max_relaxation_size: 2,
            max_alternative_relaxations: 4,
            max_conflicts: 5,
        }
    }
}

/// The Kernel-1 store compiled from a graph, with its hard/relaxable partition.
#[derive(Debug, Clone)]
pub struct CompiledWorkspace {
    pub store: ConstraintStore,
    pub hard: Vec<ConstraintId>,
    /// Relaxable assumptions, most important first.
    pub soft: Vec<ConstraintId>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderState {
    /// Best feasible configuration fits even at its upper envelope.
    Within,
    /// Fits optimistically, but the upper envelope exceeds the ceiling.
    TailRisk,
    /// Elastic border over its ceiling but within its stretch ceiling.
    Stretch,
    /// Even the cheapest feasible configuration exceeds the ceiling.
    Overrun,
    /// No configuration satisfies the other constraints, so usage is undefined.
    Undetermined,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BorderStatus {
    pub id: String,
    pub label: String,
    pub unit: String,
    pub ceiling: f64,
    pub hard_limit: bool,
    pub stretch_ceiling: Option<f64>,
    /// Sum of module draws (choice-independent).
    pub fixed_lower: f64,
    pub fixed_upper: f64,
    /// Cheapest feasible configuration (optimistic sum) and its upper envelope.
    pub min_feasible_lower: Option<f64>,
    pub upper_at_min: Option<f64>,
    /// Cheapest achievable upper envelope over all feasible configurations
    /// (robust feasibility): the border fits at its upper bound iff this
    /// minimum fits the (effective) ceiling.
    pub min_feasible_upper: Option<f64>,
    pub state: BorderState,
    // ---- PR #15 unified accounting (ONE truth everywhere) ----
    /// Booked drawing on the *robust accounting assignment* (locks kept,
    /// border caps excluded): fixed module draws at their upper envelope.
    /// `fixed_draw + option_draw == total_draw` holds by construction.
    #[serde(default)]
    pub fixed_draw: f64,
    /// Option-cost upper sum for the choices in that same assignment.
    #[serde(default)]
    pub option_draw: f64,
    /// `fixed_draw + option_draw` (upper envelope at the accounting assignment).
    #[serde(default)]
    pub total_draw: f64,
    /// Lower-envelope companions (`fixed_lower + option_lower`).
    #[serde(default)]
    pub option_lower: f64,
    #[serde(default)]
    pub total_lower: f64,
    /// Effective ceiling minus `total_draw` (negative when booked over).
    #[serde(default)]
    pub slack: f64,
    /// Exact minimum ceiling (robust, locks/rules kept, caps excluded) that
    /// makes this border fit in isolation. Use [`crate::joint::preview_joint`]
    /// to preserve the other caps. `None` when no configuration satisfies
    /// the non-cap constraints or costs are absent.
    #[serde(default)]
    pub exact_minimum_ceiling: Option<f64>,
    /// True when ZERO fixed or option draws are booked against this border:
    /// the solver has no executable evidence for the cap, so a green
    /// "within" would be misleading (Astra: green workspace, $0 booked).
    #[serde(default)]
    pub unaccounted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictReport {
    pub members: Vec<ConflictMember>,
    pub domains: Vec<ConstraintDomain>,
    pub cross_domain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MorphologySurvival {
    pub total_formal_configurations: usize,
    /// Pure Ritchey CCA count (Logical + Empirical rules only).
    pub feasibility_surviving: usize,
    /// Count when Normative preferences also prune (for contrast only).
    pub with_normative_surviving: usize,
    /// True when the feasibility count exceeded the bounded-enumeration limit
    /// (the count fields then hold the `usize::MAX` sentinel, not a census).
    #[serde(default)]
    pub feasibility_count_capped: bool,
    #[serde(default)]
    pub with_normative_count_capped: bool,
    /// Cross-domain brave/cautious sets from the unified store (after the preferred relaxation).
    pub brave: BTreeMap<String, Vec<String>>,
    pub cautious: BTreeMap<String, Vec<String>>,
    pub eliminated: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgumentAcceptance {
    pub id: String,
    pub claim: String,
    pub label: ArgumentLabel,
    pub credulously_accepted: bool,
    pub defeaters: Vec<String>,
    /// Free-text rebutters/undercutters that do not name a known argument id.
    /// These are open challenges (unverified checks), not defeaters: they do
    /// not attack in the grounded semantics and never force the argument OUT.
    #[serde(default)]
    pub open_challenges: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstraintCounts {
    pub variables: usize,
    pub arguments: usize,
    pub hard: usize,
    pub relaxable: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceDiagnostics {
    pub workspace_id: String,
    /// All hard + relaxable constraints hold simultaneously.
    pub feasible: bool,
    pub background_consistent: bool,
    pub counts: ConstraintCounts,
    pub model_warnings: Vec<String>,
    pub resource_borders: Vec<BorderStatus>,
    /// Successive preferred minimal conflicts (QuickXplain), first one most preferred.
    pub conflicts: Vec<ConflictReport>,
    /// Preferred minimal correction subset (drop these to restore feasibility).
    pub preferred_relaxation: Vec<ConflictMember>,
    pub alternative_relaxations: Vec<Vec<ConflictMember>>,
    /// A consistent configuration after applying the preferred relaxation.
    pub witness: Option<BTreeMap<String, String>>,
    pub morphology: Option<MorphologySurvival>,
    pub arguments: Vec<ArgumentAcceptance>,
    pub dsm: DsmAnalysis,
    pub temporal: Option<StnuDcResult>,
    pub issues: Vec<String>,
}

impl WorkspaceDiagnostics {
    pub fn is_healthy(&self) -> bool {
        self.issues.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceSolver {
    pub options: WorkspaceSolverOptions,
}

impl WorkspaceSolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_options(options: WorkspaceSolverOptions) -> Self {
        Self { options }
    }

    /// Run every kernel over the graph in one pass.
    pub fn analyze(&self, graph: &ProspectGraph) -> WorkspaceDiagnostics {
        let compiled = compile_workspace(graph);
        let CompiledWorkspace {
            store,
            hard,
            soft,
            warnings,
        } = &compiled;
        let mut issues = Vec::new();
        // Model-validation failures are first-class findings: they surface in
        // `issues` and force `feasible: false` below, instead of silently
        // dropping the offending constraints and reporting a clean workspace.
        let mut invalid_model = !warnings.is_empty();
        for w in warnings.iter() {
            issues.push(format!("Invalid model reference: {w}"));
        }

        let mut all = hard.clone();
        all.extend(soft.iter().cloned());
        let feasible = store.is_consistent(&all);
        let background_consistent = feasible || store.is_consistent(hard);

        let mut conflicts = Vec::new();
        let mut preferred_relaxation = Vec::new();
        let mut alternative_relaxations = Vec::new();
        let mut consistent_set: Option<Vec<ConstraintId>> = None;

        if feasible {
            consistent_set = Some(all.clone());
        } else if !background_consistent {
            if let Ok(core) = quickxplain_store(store, &[], hard) {
                conflicts.push(report(describe(store, &core)));
            }
            issues.push(
                "Hard background (logical rules, facts, contingencies) is itself inconsistent."
                    .to_string(),
            );
        } else {
            let opts = ExplainOptions {
                max_relaxation_size: self.options.max_relaxation_size,
                max_alternatives: self.options.max_alternative_relaxations,
            };
            match explain_cross_domain(store, hard, soft, opts) {
                Ok(Some(expl)) => {
                    conflicts.push(report(expl.conflict.clone()));
                    let dropped: BTreeSet<&ConstraintId> =
                        expl.preferred_relaxation.iter().map(|m| &m.id).collect();
                    let mut set = hard.clone();
                    set.extend(soft.iter().filter(|id| !dropped.contains(id)).cloned());
                    consistent_set = Some(set);
                    preferred_relaxation = expl.preferred_relaxation;
                    alternative_relaxations = expl.alternative_relaxations;
                    // Further conflicts: retract the least important member of each core.
                    let mut remaining = soft.clone();
                    let mut core: Vec<ConstraintId> =
                        expl.conflict.iter().map(|m| m.id.clone()).collect();
                    while conflicts.len() < self.options.max_conflicts {
                        let Some(victim) = remaining
                            .iter()
                            .rposition(|id| core.contains(id))
                        else {
                            break;
                        };
                        remaining.remove(victim);
                        match quickxplain_store(store, hard, &remaining) {
                            Ok(next) if !next.is_empty() => {
                                conflicts.push(report(describe(store, &next)));
                                core = next;
                            }
                            _ => break,
                        }
                    }
                }
                Ok(None) => consistent_set = Some(all.clone()),
                Err(e) => issues.push(format!("Conflict explanation failed: {e}")),
            }
            for c in &conflicts {
                let labels: Vec<String> = c.members.iter().map(|m| m.label.clone()).collect();
                issues.push(format!(
                    "{}onflict: {}",
                    if c.cross_domain { "Cross-domain c" } else { "C" },
                    labels.join(" + ")
                ));
            }
        }

        let witness = consistent_set
            .as_ref()
            .and_then(|s| store.check_sat(s).ok())
            .and_then(|o| o.model)
            .map(|m| m.assignment);

        // Resource borders.
        let mut resource_borders = Vec::new();
        for b in &graph.resource_borders {
            let mut fixed_lower = 0.0f64;
            let mut fixed_upper = 0.0f64;
            let mut border_invalid = false;
            for m in &graph.modules {
                if let Some(d) = m.resource_draws.get(&b.id) {
                    if !d.lower.is_finite() || !d.upper.is_finite() || d.lower > d.upper {
                        border_invalid = true;
                        invalid_model = true;
                        issues.push(format!(
                            "Invalid draw on border '{}' from module '{}': [{}, {}] must be finite with lower <= upper.",
                            b.label, m.id, d.lower, d.upper
                        ));
                    } else {
                        fixed_lower += d.lower;
                        fixed_upper += d.upper;
                    }
                }
            }
            // Elastic borders enforce their stretch ceiling as the hard cap;
            // the base ceiling is the preferred target (Stretch state).
            let effective_ceiling = if b.hard_limit {
                b.ceiling
            } else {
                b.stretch_ceiling.unwrap_or(b.ceiling)
            };
            let (optimum, robust_optimum) = match &consistent_set {
                Some(set) => {
                    let without_cap: Vec<ConstraintId> = set
                        .iter()
                        .filter(|id| id.as_str() != cap_id(&b.id))
                        .cloned()
                        .collect();
                    (
                        store.min_border_usage(&without_cap, &b.id).ok().flatten(),
                        store.min_border_usage_upper(&without_cap, &b.id).ok().flatten(),
                    )
                }
                None => (None, None),
            };
            let min_upper = robust_optimum.as_ref().map(|o| o.min_upper);
            // PR #15 unified accounting: the robust optimum over the
            // lock-preserving, ALL-caps-excluded assumption set. This is
            // the same assignment behind fixed/option/total/slack and the
            // exact minimum repair ceiling everywhere (bar, cards, memo),
            // unlike `optimum` above which drops the preferred relaxation
            // (often the lock itself) and could report a cheap unlocked
            // configuration while a locked $10k option books $21k total.
            let robust_accounting = {
                let cap_ids: BTreeSet<String> =
                    graph.resource_borders.iter().map(|x| cap_id(&x.id)).collect();
                let mut accounting_set: Vec<ConstraintId> = hard.clone();
                accounting_set.extend(
                    soft.iter()
                        .filter(|id| !cap_ids.contains(id.as_str()))
                        .cloned(),
                );
                store.min_border_usage_upper(&accounting_set, &b.id).ok().flatten()
            };
            let accounting_robust = robust_accounting.is_some();
            let accounting_assignment: Option<BTreeMap<String, String>> = robust_accounting
                .map(|o| o.assignment)
                .or_else(|| optimum.as_ref().map(|o| o.assignment.clone()));
            let (mut option_draw, mut option_lower) = (0.0f64, 0.0f64);
            let costs = &graph.morphology_commitments.option_costs;
            if let Some(assignment) = &accounting_assignment {
                for c in costs.iter().filter(|c| c.border_id == b.id) {
                    if assignment.get(&c.dimension).is_some_and(|o| o == &c.option) {
                        option_lower += c.lower;
                        option_draw += c.upper;
                    }
                }
            } else {
                // No model satisfies the non-cap constraints: fall back to
                // the locked choices' booked costs so the reconciliation
                // still names what the locks book.
                for c in costs.iter().filter(|c| c.border_id == b.id) {
                    if graph
                        .morphology_commitments
                        .locked
                        .get(&c.dimension)
                        .is_some_and(|o| o == &c.option)
                    {
                        option_lower += c.lower;
                        option_draw += c.upper;
                    }
                }
            }
            let fixed_draw = fixed_upper;
            let total_draw = fixed_draw + option_draw;
            let total_lower = fixed_lower + option_lower;
            let booked_upper_all: f64 = graph
                .modules
                .iter()
                .filter_map(|m| m.resource_draws.get(&b.id))
                .filter(|d| d.lower.is_finite() && d.upper.is_finite() && d.lower <= d.upper)
                .map(|d| d.upper)
                .sum::<f64>()
                + costs
                    .iter()
                    .filter(|c| c.border_id == b.id && c.lower.is_finite() && c.upper.is_finite() && c.lower <= c.upper)
                    .map(|c| c.upper)
                    .sum::<f64>();
            let unaccounted = booked_upper_all <= 0.0;
            // P2-2: an unaccounted (0,0) border has no meaningful exact
            // repair ceiling — omit it instead of advertising 0.
            let exact_minimum_ceiling =
                if unaccounted && total_draw == 0.0 && total_lower == 0.0 {
                    None
                } else if accounting_assignment.is_some() {
                    Some(total_draw)
                } else {
                    min_upper.or_else(|| optimum.as_ref().map(|o| o.upper_at_min))
                };
            let slack = effective_ceiling - total_draw;
            // P1-2: state MUST reflect the lock-respecting booked total
            // (total_lower..total_draw), not the preferred-relaxation
            // optimum that drops the lock. Fallback to the old
            // optimum-based derivation only when no lock-respecting
            // robust model exists at all.
            let state = if border_invalid {
                BorderState::Undetermined
            } else if accounting_robust && !unaccounted {
                if total_lower > effective_ceiling + 1e-9 {
                    BorderState::Overrun
                } else if !b.hard_limit && total_lower > b.ceiling + 1e-9 {
                    BorderState::Stretch
                } else if total_draw > effective_ceiling + 1e-9 {
                    BorderState::TailRisk
                } else if !b.hard_limit && total_draw > b.ceiling + 1e-9 {
                    BorderState::Stretch
                } else {
                    BorderState::Within
                }
            } else if accounting_robust {
                BorderState::Within // unaccounted (0,0) fits numerically; flag carries the signal
            } else {
                match &optimum {
                    None => BorderState::Undetermined,
                    Some(o) if o.min_lower > effective_ceiling + 1e-9 => BorderState::Overrun,
                    Some(o) if !b.hard_limit && o.min_lower > b.ceiling + 1e-9 => {
                        BorderState::Stretch
                    }
                    Some(_) if min_upper.is_some_and(|u| u > effective_ceiling + 1e-9) => {
                        BorderState::TailRisk
                    }
                    Some(_) if !b.hard_limit && min_upper.is_some_and(|u| u > b.ceiling + 1e-9) => {
                        BorderState::Stretch
                    }
                    Some(_) => BorderState::Within,
                }
            };
            let booked_issue = accounting_robust && !unaccounted;
            match state {
                BorderState::Overrun => issues.push(if booked_issue {
                    format!(
                        "Border '{}' overrun: booked fixed {:.2} + option {:.2} = total [{:.2}, {:.2}] {} exceeds effective ceiling {:.2}.",
                        b.label, fixed_draw, option_draw, total_lower, total_draw, b.unit, effective_ceiling
                    )
                } else {
                    format!(
                        "Border '{}' overrun: even the independent lower bound requires {:.2} {} > {:.2} (effective ceiling).",
                        b.label,
                        optimum.as_ref().map_or(0.0, |o| o.min_lower),
                        b.unit,
                        effective_ceiling
                    )
                }),
                BorderState::Stretch => issues.push(if booked_issue {
                    format!(
                        "Border '{}' exceeds its preferred ceiling ({:.2} {}) but fits within its stretch ceiling ({:.2} {}): booked total [{:.2}, {:.2}] {} (fixed {:.2} + option {:.2}).",
                        b.label, b.ceiling, b.unit, effective_ceiling, b.unit, total_lower, total_draw, b.unit, fixed_draw, option_draw
                    )
                } else {
                    format!(
                        "Border '{}' exceeds its preferred ceiling ({:.2} {}) but fits within its stretch ceiling ({:.2} {}).",
                        b.label, b.ceiling, b.unit, effective_ceiling, b.unit
                    )
                }),
                BorderState::TailRisk => issues.push(if booked_issue {
                    format!(
                        "Border '{}' tail risk: booked total [{:.2}, {:.2}] {} exceeds effective ceiling {:.2} at its upper envelope (fixed {:.2} + option {:.2}).",
                        b.label, total_lower, total_draw, b.unit, effective_ceiling, fixed_draw, option_draw
                    )
                } else {
                    format!(
                        "Border '{}' tail risk: no feasible configuration fits at its upper envelope (minimum upper {:.2} {} exceeds ceiling {:.2}).",
                        b.label,
                        min_upper.unwrap_or_else(|| optimum.as_ref().map_or(0.0, |o| o.upper_at_min)),
                        b.unit,
                        effective_ceiling
                    )
                }),
                _ => {}
            }
            resource_borders.push(BorderStatus {
                id: b.id.clone(),
                // P2-1: never surface a stale "<= <old number>" label.
                label: refresh_border_label(&b.label, b.ceiling, b.ceiling),
                unit: b.unit.clone(),
                ceiling: b.ceiling,
                hard_limit: b.hard_limit,
                stretch_ceiling: b.stretch_ceiling,
                fixed_lower,
                fixed_upper,
                min_feasible_lower: optimum.as_ref().map(|o| o.min_lower),
                upper_at_min: optimum.as_ref().map(|o| o.upper_at_min),
                min_feasible_upper: min_upper,
                state,
                fixed_draw,
                option_draw,
                total_draw,
                option_lower,
                total_lower,
                slack,
                exact_minimum_ceiling,
                unaccounted,
            });
        }

        // Morphology survival (cross-domain brave/cautious).
        let morphology = graph.morphology.as_ref().map(|field| {
            // Task-1: ordered-check exclusions count here too, so the
            // pure-field census agrees with the unified store brave sets.
            let mut nogoods_with_ordered = graph.morphology_commitments.nogoods.clone();
            nogoods_with_ordered.extend(graph.ordered_check_nogoods());
            let nogoods = &nogoods_with_ordered;
            // Bounded counts: component-wise counting / SAT searches inside
            // MorphologyField, never exhaustive enumeration of large fields.
            let feas = field.count_configurations(false, nogoods);
            let norm = field.count_configurations(true, nogoods);
            let cons = consistent_set
                .as_ref()
                .and_then(|s| store.consequences(s).ok());
            let brave = cons.as_ref().map(|c| c.brave.clone()).unwrap_or_default();
            let cautious = cons.map(|c| c.cautious).unwrap_or_default();
            let eliminated = field
                .dimensions
                .iter()
                .map(|d| {
                    let alive = brave.get(&d.id);
                    let gone = d
                        .options
                        .iter()
                        .filter(|o| !alive.is_some_and(|a| a.contains(o)))
                        .cloned()
                        .collect();
                    (d.id.clone(), gone)
                })
                .collect();
            MorphologySurvival {
                total_formal_configurations: feas.total_formal_configurations,
                feasibility_surviving: feas.surviving_count,
                with_normative_surviving: norm.surviving_count,
                feasibility_count_capped: feas.count_capped,
                with_normative_count_capped: norm.count_capped,
                brave,
                cautious,
                eliminated,
            }
        });

        // Argument acceptance under the hard argumentation framework.
        // Free-text challenges (not naming a known argument id) are recorded
        // as open challenges, never as unattackable synthetic defeaters.
        let known_arg_ids: BTreeSet<&str> = graph
            .modules
            .iter()
            .flat_map(|m| &m.arguments)
            .map(|n| n.id.as_str())
            .collect();
        let mut challenges_by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for n in graph.modules.iter().flat_map(|m| &m.arguments) {
            let challenges: Vec<String> = n
                .rebutters
                .iter()
                .chain(n.undercutters.iter())
                .filter(|text| !known_arg_ids.contains(text.as_str()))
                .cloned()
                .collect();
            if !challenges.is_empty() {
                let entry = challenges_by_id.entry(n.id.clone()).or_default();
                for challenge in challenges {
                    if !entry.contains(&challenge) {
                        entry.push(challenge);
                    }
                }
            }
        }
        let labelling = store.argument_labelling(hard).unwrap_or_default();
        let arguments: Vec<ArgumentAcceptance> = store
            .arguments()
            .iter()
            .filter(|decl| !decl.id.contains('~'))
            .filter_map(|decl| {
                labelling.statuses.get(&decl.id).map(|st| ArgumentAcceptance {
                    id: decl.id.clone(),
                    claim: decl.label.clone(),
                    label: st.label,
                    credulously_accepted: st.credulously_accepted,
                    defeaters: st.defeaters.clone(),
                    open_challenges: challenges_by_id.get(&decl.id).cloned().unwrap_or_default(),
                })
            })
            .collect();
        for a in &arguments {
            let supports_choice = graph
                .modules
                .iter()
                .flat_map(|m| &m.arguments)
                .any(|n| n.id == a.id && !n.supports.is_empty());
            if supports_choice && a.label != ArgumentLabel::In {
                issues.push(format!(
                    "Argument '{}' justifies a design choice but is {:?}{}.",
                    a.id,
                    a.label,
                    if a.defeaters.is_empty() {
                        String::new()
                    } else {
                        format!(" (defeated by {})", a.defeaters.join(", "))
                    }
                ));
            } else if supports_choice && !a.open_challenges.is_empty() {
                issues.push(format!(
                    "Argument '{}' justifies a design choice but has unverified free-text challenge(s): {}.",
                    a.id,
                    a.open_challenges.join("; ")
                ));
            }
        }

        // Kernel 3.
        let dsm = Dsm::from_graph(graph).analyze();
        if !dsm.dangling_edges.is_empty() {
            invalid_model = true;
            for e in &dsm.dangling_edges {
                issues.push(format!(
                    "Seam references unknown module: {} -> {}",
                    e.from, e.to
                ));
            }
        }
        for c in dsm.cyclic_clusters() {
            issues.push(format!(
                "Hidden cyclic coupling between modules: {}.",
                c.members.join(" <-> ")
            ));
        }
        let temporal = if graph.temporal_links.is_empty() {
            None
        } else {
            match check_dynamic_controllability(&effective_temporal_links(graph)) {
                Ok(mut r) => {
                    // Diagnostics carry both sides in full (reaudit #4):
                    // each squeezed window names its full source label
                    // and explicit unit, not only its (possibly
                    // slug-truncated) link id.
                    for s in &mut r.squeezed_contingencies {
                        if let Some(orig) = graph.temporal_links.iter().find(|o| o.id == s.link_id) {
                            if let Some(source) = temporal_link_source_text(graph, orig) {
                                s.source_text = crate::compilers::clean_text(source.trim());
                            }
                            if let Some(unit) = temporal_link_unit(graph, orig) {
                                s.unit = unit;
                            } else if let Some(unit) = orig.id.rsplit("__").next().filter(|suffix| DURATION_UNIT_WORDS.contains(suffix)) {
                                s.unit = unit.to_string();
                            }
                        }
                    }
                    if !r.dynamically_controllable {
                        issues.push(format!(
                            "Schedule is not dynamically controllable: {}",
                            r.violation_reason.clone().unwrap_or_default()
                        ));
                    }
                    Some(r)
                }
                Err(e) => {
                    invalid_model = true;
                    issues.push(format!("Temporal network rejected: {e}"));
                    None
                }
            }
        };

        WorkspaceDiagnostics {
            workspace_id: graph.id.clone(),
            // A model with validation errors is never reported feasible, even
            // if the compiled store (with offending constraints dropped) is.
            feasible: feasible && !invalid_model,
            background_consistent,
            counts: ConstraintCounts {
                variables: store.variables().len(),
                arguments: store.arguments().len(),
                hard: hard.len(),
                relaxable: soft.len(),
            },
            model_warnings: warnings.clone(),
            resource_borders,
            conflicts,
            preferred_relaxation,
            alternative_relaxations,
            witness,
            morphology,
            arguments,
            dsm,
            temporal,
            issues,
        }
    }
}

fn report(members: Vec<ConflictMember>) -> ConflictReport {
    let domains: Vec<ConstraintDomain> = members
        .iter()
        .map(|m| m.domain)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    ConflictReport {
        cross_domain: domains.len() > 1,
        domains,
        members,
    }
}

pub(crate) fn cap_id(border: &str) -> String {
    format!("cap:{border}")
}

/// P2-1: a border label minted from cap prose often embeds the ceiling
/// it was created with (`"deployment deadline <= 9 weeks HARD"`). When
/// the ceiling is later updated, rewrite that embedded number so no
/// surface (status, memo, bar) shows a stale ceiling. Labels without
/// an embedded `<= <num>`, or already carrying the current ceiling,
/// are returned unchanged.
pub fn refresh_border_label(label: &str, _previous_ceiling: f64, ceiling: f64) -> String {
    let Some(le) = label.find("<=") else { return label.to_string() };
    let after = &label[le + 2..];
    let trimmed = after.trim_start();
    let dollar = trimmed.starts_with('$');
    let num_src = if dollar { &trimmed[1..] } else { trimmed };
    let num_len = num_src
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || matches!(c, '.' | ','))
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    if num_len == 0 { return label.to_string(); }
    let num_text = &num_src[..num_len];
    let suffix = num_src[num_len..].chars().next();
    let scale = match suffix {
        Some('k' | 'K') => 1000.0,
        Some('M') => 1_000_000.0,
        _ => 1.0,
    };
    let Ok(parsed) = num_text.replace(',', "").parse::<f64>() else { return label.to_string() };
    let embedded = parsed * scale;
    if (embedded - ceiling).abs() <= 1e-9 * ceiling.abs().max(1.0) {
        return label.to_string();
    }
    let formatted = if ceiling.fract() == 0.0 && ceiling.abs() < 1e15 {
        format!("{ceiling:.0}")
    } else {
        format!("{ceiling:.4}").trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let start = label.len() - after.len() + (after.len() - trimmed.len()) + if dollar { 1 } else { 0 };
    let span_len = num_len + if matches!(suffix, Some('k' | 'K' | 'M')) { 1 } else { 0 };
    format!("{}{}{}", &label[..start], formatted, &label[start + span_len..])
}

// ---------------------------------------------------------------------------
// PR #15: STNU deadline binding + exact-ceiling repair verification
// ---------------------------------------------------------------------------

/// Days per one unit of a *duration* unit (`None` for non-durations such
/// as `hours/week`, a rate, or money). Months use a conventional 30 days.
fn time_unit_days_factor(unit: &str) -> Option<f64> {
    match unit.trim().to_ascii_lowercase().as_str() {
        "minutes" | "minute" | "mins" | "min" => Some(1.0 / 1440.0),
        "hours" | "hour" | "hrs" | "hr" => Some(1.0 / 24.0),
        "days" | "day" | "d" => Some(1.0),
        "weeks" | "week" | "wks" | "wk" => Some(7.0),
        "months" | "month" | "mo" => Some(30.0),
        "years" | "year" | "yrs" | "yr" => Some(365.0),
        _ => None,
    }
}

fn infer_link_days_factor(link: &crate::solvers::stnu::TemporalLink) -> Option<f64> {
    let hay = format!("{} {} {}", link.id, link.source_event, link.target_event).to_ascii_lowercase();
    for token in hay.split(|c: char| !c.is_ascii_alphabetic() && c != '_') {
        if let Some(f) = time_unit_days_factor(token.trim_matches('_')) {
            return Some(f);
        }
    }
    None
}

/// A recurring capacity allowance (volunteer hours per week, hours/day,
/// a staffing allowance) is a *rate*, never an elapsed deadline: its
/// ceiling bounds how much may be spent inside each period, not how long
/// the whole plan may take. Audit finding 4: a soft `4 hours` weekly
/// volunteer allowance was bound as a 0-4 deadline against a 5-8 month
/// grow-out window, manufacturing an impossible schedule. Rate units
/// (`hours/week`) and weekly/daily/per-period wording in the id, label
/// or unit all mark a border as recurring capacity.
fn is_recurring_capacity_border(b: &crate::models::ResourceBorder) -> bool {
    let unit = b.unit.trim().to_ascii_lowercase();
    if unit.contains('/') {
        return true;
    }
    let hay = format!("{} {} {}", b.id, b.label, b.unit).to_ascii_lowercase();
    const RATE_MARKERS: &[&str] = &[
        "weekly", "daily", "hourly", "monthly", "per_week", "per_day", "per_month", "per_year",
        "per-week", "per-day", "per-month", "per week", "per day", "per month", "per year",
        "each week", "each day", "every week", "every day", "/week", "/day", "/month", "/year",
    ];
    if RATE_MARKERS.iter().any(|m| hay.contains(m)) {
        return true;
    }
    // Allowance/capacity wording on an hours-scale border, or with
    // labor context, is a recurring labor allowance, never an
    // end-to-end deadline.
    if time_unit_days_factor(&b.unit).is_some()
        && ["allowance", "capacity"].iter().any(|m| hay.contains(m))
    {
        let labor_context = ["volunteer", "staff", "labor", "labour", "workforce"]
            .iter()
            .any(|m| hay.contains(m));
        let hours_scale = unit.contains("hour") || unit.contains("hr") || unit.contains("min");
        return labor_context || hours_scale;
    }
    false
}

pub(crate) fn can_bind_deadline(b: &crate::models::ResourceBorder) -> bool {
    time_unit_days_factor(&b.unit).is_some() && looks_like_deadline_border(b)
}

fn looks_like_deadline_border(b: &crate::models::ResourceBorder) -> bool {
    if is_recurring_capacity_border(b) {
        return false;
    }
    let hay = format!("{} {}", b.id, b.label).to_ascii_lowercase();
    ["schedule", "deadline", "timeline", "pilot", "horizon", "milestone", "checkpoint", "delivery", "bring", "ship", "go_live", "go-live", "window", "launch", "release", "completion", "due"]
        .iter().any(|k| hay.contains(k))
}

const DURATION_UNIT_WORDS: &[&str] = &[
    "minutes", "minute", "mins", "min", "hours", "hour", "hrs", "hr", "days", "day", "weeks",
    "week", "wks", "wk", "months", "month", "mo", "years", "year", "yrs", "yr",
];

fn duration_number_token(tok: &str) -> Option<f64> {
    let t = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':'));
    let v: f64 = t.parse().ok()?;
    v.is_finite().then_some(v)
}

fn duration_unit_token(tok: &str) -> Option<String> {
    let w = tok.trim_matches(|c: char| !c.is_ascii_alphabetic()).to_ascii_lowercase();
    DURATION_UNIT_WORDS.contains(&w.as_str()).then_some(w)
}

/// Every explicit `<lo>-<hi> <unit>` / `<lo>..<hi> <unit>` duration range
/// stated in `text` (the unit word is carried by the source constraint
/// text on the graph: scenario, argument claim/grounds, board rule).
pub(crate) fn parse_duration_ranges(text: &str) -> Vec<(f64, f64, String)> {
    let toks: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    for i in 0..toks.len() {
        if toks[i].eq_ignore_ascii_case("between")
            && toks.get(i + 2).is_some_and(|t| t.eq_ignore_ascii_case("and"))
        {
            if let (Some(lo), Some(hi), Some(unit)) = (
                toks.get(i + 1).and_then(|t| duration_number_token(t)),
                toks.get(i + 3).and_then(|t| duration_number_token(t)),
                toks.get(i + 4).and_then(|t| duration_unit_token(t)),
            ) {
                out.push((lo.min(hi), lo.max(hi), unit));
            }
            continue;
        }
        let t = toks[i].trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':'));
        let pair = t.split_once("..").and_then(|(a, b)| {
            Some((duration_number_token(a)?, duration_number_token(b)?))
        }).or_else(|| {
            let (a, b) = t.split_once(['-', '\u{2013}'])?;
            Some((duration_number_token(a)?, duration_number_token(b)?))
        });
        if let Some((lo, hi)) = pair
            && let Some(unit) = toks.get(i + 1).and_then(|t| duration_unit_token(t))
        {
            out.push((lo.min(hi), lo.max(hi), unit));
        }
    }
    out
}

fn graph_duration_texts(graph: &ProspectGraph) -> Vec<String> {
    let mut texts = Vec::new();
    for sc in &graph.scenarios {
        texts.push(sc.stimulus.clone());
        if sc.expected_outcome != sc.stimulus {
            texts.push(sc.expected_outcome.clone());
        }
    }
    for module in &graph.modules {
        for arg in &module.arguments {
            texts.push(arg.claim.clone());
            for ground in &arg.grounds {
                texts.push(ground.clone());
            }
            if !arg.warrant.trim().is_empty() {
                texts.push(arg.warrant.clone());
            }
        }
    }
    for node in &graph.board_nodes {
        texts.push(node.text.clone());
        if !node.detail.trim().is_empty() {
            texts.push(node.detail.clone());
        }
    }
    texts.extend(graph.non_goals.iter().cloned());
    texts
}

fn link_slug_for_unit_match(id: &str) -> String {
    let slug = slug_text_generic(id);
    match slug.rsplit_once("__") {
        Some((head, unit)) if DURATION_UNIT_WORDS.contains(&unit) => head.to_string(),
        _ => slug,
    }
}

fn link_text_matches(link_slug: &str, text_slug: &str) -> bool {
    if link_slug.is_empty() {
        return false;
    }
    if text_slug.contains(link_slug) {
        return true;
    }
    let link_tokens: Vec<&str> = link_slug
        .split('_')
        .filter(|t| t.len() >= 3 && !t.chars().all(|c| c.is_ascii_digit()))
        .collect();
    if link_tokens.len() < 2 {
        return false;
    }
    let text_tokens: BTreeSet<&str> = text_slug.split('_').collect();
    link_tokens.iter().all(|t| text_tokens.contains(t))
}

/// The full source text on the graph that states this link's window
/// (e.g. "Grow-out cycle before first returned seed lead time is 5-8
/// months"), preferring a text whose stated range matches the link's
/// bounds. Link ids are slug-truncated at parse time and can end
/// mid-word (`..._seed_le`); the graph text carries the full label.
pub(crate) fn temporal_link_source_text(
    graph: &ProspectGraph,
    link: &crate::solvers::stnu::TemporalLink,
) -> Option<String> {
    let link_slug = link_slug_for_unit_match(&link.id);
    let texts = graph_duration_texts(graph);
    let mut slug_only: Option<String> = None;
    for text in &texts {
        if !link_text_matches(&link_slug, &slug_text_generic(text)) {
            continue;
        }
        if parse_duration_ranges(text).iter().any(|(lo, hi, _)| {
            (lo - link.lower).abs() < 1e-9 && (hi - link.upper).abs() < 1e-9
        }) {
            return Some(text.trim().to_string());
        }
        if slug_only.is_none() {
            slug_only = Some(text.trim().to_string());
        }
    }
    slug_only
}

/// The explicit duration unit stated for this link on the graph
/// (`months` for a 5-8 grow-out), when one is stated. Units are carried
/// through parsing in the source constraint text (and, for newly parsed
/// links, a `__<unit>` suffix on the link id); token inference from the
/// id/events remains as a fallback in [`effective_temporal_links`].
pub(crate) fn temporal_link_unit(
    graph: &ProspectGraph,
    link: &crate::solvers::stnu::TemporalLink,
) -> Option<String> {
    if let Some(text) = temporal_link_source_text(graph, link) {
        let ranges = parse_duration_ranges(&text);
        if let Some((_, _, unit)) = ranges.iter().find(|(lo, hi, _)| {
            (lo - link.lower).abs() < 1e-9 && (hi - link.upper).abs() < 1e-9
        }) {
            return Some(unit.clone());
        }
        if let Some((_, _, unit)) = ranges.first() {
            return Some(unit.clone());
        }
    }
    None
}

/// The temporal links the solver actually reasons over: the graph's links
/// plus PR #15 synthesized deadline bindings. Whenever a contingent
/// (lead-time) link exists AND a schedule/deadline duration border exists,
/// an end-to-end `start -> deadline` Requirement `[0, ceiling]` is
/// synthesized (unless already present), together with a
/// `activation -> contingent-target` Requirement `[0, ceiling]` per
/// contingent lead (skipped when an existing requirement already bounds
/// that window at or below the ceiling) — so a lead window that cannot
/// finish inside the deadline shows up as an STNU squeeze instead of a
/// green "dynamically controllable". Only borders that actually state
/// an elapsed deadline are bound this way: recurring capacity (rates
/// per week/day, weekly allowances) is never a deadline, and with no
/// schedule-like border no deadline is synthesized at all. Units are
/// normalized: links whose unit is explicit on the graph (source
/// constraint text, see `temporal_link_unit`) or inferable (id/event
/// tokens) and whose factor differs from the border's force a
/// conversion of the whole network (and the ceiling) into days;
/// otherwise everything stays in the border's native unit. Links
/// without any unit assume the border's unit.
fn slug_text_generic(text: &str) -> String {
    let mut out = String::new();
    let mut last_us = true;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    out.trim_matches('_').to_string()
}

/// Options eliminated by a sibling lock (morphology commitments +
/// locked decisions naming a dimension) or a singleton nogood (P1-3).
fn eliminated_options(graph: &ProspectGraph) -> BTreeSet<(String, String)> {
    let mut out: BTreeSet<(String, String)> = BTreeSet::new();
    if let Some(field) = &graph.morphology {
        // Ordered-check multi-option dimensions supersede single locks
        // (P1-1); Normative singleton nogoods are soft disfavor, never
        // eliminations (P1-3).
        let ordered_multi_dims = graph.ordered_multi_option_dimensions();
        let mut locks: BTreeMap<String, String> = graph.morphology_commitments.locked.clone();
        locks.retain(|dim, _| !ordered_multi_dims.contains(dim));
        for module in &graph.modules {
            for dec in &module.decisions {
                if dec.status == crate::models::DecisionStatus::Locked
                    && field.dimensions.iter().any(|d| d.id == dec.id)
                    && let Some(sel) = &dec.selected
                {
                    locks.entry(dec.id.clone()).or_insert_with(|| sel.clone());
                }
            }
        }
        locks.retain(|dim, _| !ordered_multi_dims.contains(dim));
        for dim in &field.dimensions {
            if let Some(locked_opt) = locks.get(&dim.id) {
                for opt in &dim.options {
                    if opt != locked_opt {
                        out.insert((dim.id.clone(), opt.clone()));
                    }
                }
            }
        }
    }
    for ng in &graph.morphology_commitments.nogoods {
        if ng.options.len() == 1 && ng.layer != ConsistencyLayer::Normative {
            out.insert((ng.options[0].dimension.clone(), ng.options[0].option.clone()));
        }
    }
    out
}

fn link_mentions_option(link: &crate::solvers::stnu::TemporalLink, option: &str) -> bool {
    let hay = format!("{} {} {}", link.id, link.source_event, link.target_event);
    let hay_slug = slug_text_generic(&hay);
    let opt_slug = slug_text_generic(option);
    if !opt_slug.is_empty() && hay_slug.contains(&opt_slug) { return true; }
    let hay_tokens: BTreeSet<String> = hay_slug.split('_').filter(|t| t.len() >= 3).map(str::to_string).collect();
    let opt_tokens: Vec<String> = opt_slug.split('_').filter(|t| t.len() >= 3).map(str::to_string).collect();
    if opt_tokens.is_empty() { return false; }
    let covered = opt_tokens.iter().filter(|t| hay_tokens.contains(*t)).count();
    covered == opt_tokens.len() || (covered >= 2 && covered as f64 / opt_tokens.len() as f64 >= 0.6)
}

/// P1-3: a temporal link associated with a specific morphological
/// option (its id/event text names that option) is INACTIVE once every
/// option it names is eliminated — e.g. the Full-rollout 11-week lead
/// must not squeeze the deadline after the user locks Staged pilot.
fn temporal_link_active(graph: &ProspectGraph, link: &crate::solvers::stnu::TemporalLink, eliminated: &BTreeSet<(String, String)>) -> bool {
    let Some(field) = &graph.morphology else { return true };
    let mut associated: Vec<(String, String)> = Vec::new();
    for dim in &field.dimensions {
        for opt in &dim.options {
            if link_mentions_option(link, opt) {
                associated.push((dim.id.clone(), opt.clone()));
            }
        }
    }
    if associated.is_empty() { return true; }
    associated.iter().any(|pair| !eliminated.contains(pair))
}

pub fn effective_temporal_links(graph: &ProspectGraph) -> Vec<crate::solvers::stnu::TemporalLink> {
    use crate::solvers::stnu::{LinkKind as LK, TemporalLink};
    let eliminated = eliminated_options(graph);
    let active_links: Vec<TemporalLink> = graph
        .temporal_links
        .iter()
        .filter(|l| temporal_link_active(graph, l, &eliminated))
        .cloned()
        .collect();
    if !active_links.iter().any(|l| l.kind == LK::Contingent) {
        return active_links;
    }
    // Only a border that actually states an elapsed deadline may be
    // bound as one. Recurring capacity (per-week/per-day rates, weekly
    // allowances) is excluded, and when no schedule-like deadline
    // border exists NO deadline is synthesized: the old fallback picked
    // the largest duration ceiling (a 4-hours/week allowance) as a 0-4
    // deadline and manufactured a false conflict (audit finding 4).
    let schedule_like: Vec<&crate::models::ResourceBorder> = graph
        .resource_borders
        .iter()
        .filter(|b| {
            b.ceiling.is_finite()
                && b.ceiling > 0.0
                && can_bind_deadline(b)
        })
        .collect();
    if schedule_like.is_empty() { return active_links; }
    // Primary end-to-end deadline: the latest schedule-like ceiling, so
    // an early checkpoint never masquerades as the project deadline.
    let border: &crate::models::ResourceBorder = schedule_like.iter().max_by(|a, b| {
        let da = a.ceiling * time_unit_days_factor(&a.unit).unwrap_or(1.0);
        let db = b.ceiling * time_unit_days_factor(&b.unit).unwrap_or(1.0);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    }).expect("non-empty schedule-like borders");
    let border_factor = time_unit_days_factor(&border.unit).unwrap_or(1.0);
    // Explicit units stated on the graph for each link win; id/event
    // token inference is the fallback; only then assume the border unit.
    let factors: Vec<f64> = active_links.iter().map(|l| {
        temporal_link_unit(graph, l)
            .and_then(|u| time_unit_days_factor(&u))
            .or_else(|| infer_link_days_factor(l))
            .unwrap_or(border_factor)
    }).collect();
    let native = factors.iter().all(|f| (f - border_factor).abs() < 1e-12);
    let mut links: Vec<TemporalLink> = if native {
        active_links.clone()
    } else {
        active_links.iter().zip(&factors).map(|(l, f)| TemporalLink {
            lower: l.lower * f,
            upper: l.upper * f,
            ..l.clone()
        }).collect()
    };
    let ceiling = if native { border.ceiling } else { border.ceiling * border_factor };
    let already_bound = |links: &[TemporalLink], from: &str, to: &str| links.iter().any(|l| {
        l.kind == LK::Requirement && l.source_event == from && l.target_event == to && l.upper <= ceiling + 1e-9
    });
    let deadline_id = format!("deadline:{}", border.id);
    if !already_bound(&links, "start", "deadline") && !links.iter().any(|l| l.id == deadline_id) {
        links.push(TemporalLink {
            id: deadline_id.clone(),
            source_event: "start".to_string(),
            target_event: "deadline".to_string(),
            lower: 0.0,
            upper: ceiling,
            kind: LK::Requirement,
        });
    }
    let contingents: Vec<TemporalLink> =
        links.iter().filter(|l| l.kind == LK::Contingent).cloned().collect();
    for c in &contingents {
        let bind_id = format!("deadline_bind:{}:{}", border.id, c.id);
        if links.iter().any(|l| l.id == bind_id) { continue; }
        if already_bound(&links, &c.source_event, &c.target_event) { continue; }
        links.push(TemporalLink {
            id: bind_id,
            source_event: c.source_event.clone(),
            target_event: c.target_event.clone(),
            lower: 0.0,
            upper: ceiling,
            kind: LK::Requirement,
        });
    }
    links
}

/// Only the PR #15 synthesized deadline links (see [`effective_temporal_links`]).
pub fn synthesized_deadline_links(graph: &ProspectGraph) -> Vec<crate::solvers::stnu::TemporalLink> {
    effective_temporal_links(graph)
        .into_iter()
        .filter(|l| l.id.starts_with("deadline:") || l.id.starts_with("deadline_bind:"))
        .collect()
}

/// Exact minimum feasible ceiling for one border: the robust (upper-
/// envelope) optimum holding locks, rules, justifications and temporal
/// requirements fixed while excluding every border cap — i.e. the
/// smallest ceiling at which this border's cap stops conflicting.
/// (`None` when the non-cap constraints admit no model at all.)
pub fn exact_minimum_ceiling(graph: &ProspectGraph, border_id: &str) -> Option<f64> {
    let compiled = compile_workspace(graph);
    let cap_ids: BTreeSet<String> =
        graph.resource_borders.iter().map(|x| cap_id(&x.id)).collect();
    let mut set: Vec<ConstraintId> = compiled.hard.clone();
    set.extend(compiled.soft.iter().filter(|id| !cap_ids.contains(id.as_str())).cloned());
    compiled.store.min_border_usage_upper(&set, border_id).ok().flatten().map(|o| o.min_upper)
}

/// Verify an offered ceiling repair by exact simulation: clone the graph,
/// raise this border's ceiling (and stretch ceiling) to `candidate`,
/// re-analyze, and confirm the booked total now fits inside it on that
/// border. Other conflicts (e.g. a separate schedule squeeze) may remain;
/// this verifies only that THIS repair resolves THIS border.
pub fn verify_exact_ceiling_repair(graph: &ProspectGraph, border_id: &str, candidate: f64) -> bool {
    if !candidate.is_finite() { return false; }
    let mut copy = graph.clone();
    for b in &mut copy.resource_borders {
        if b.id == border_id {
            b.ceiling = candidate;
            if let Some(s) = b.stretch_ceiling { b.stretch_ceiling = Some(s.max(candidate)); }
        }
    }
    let d = WorkspaceSolver::new().analyze(&copy);
    d.resource_borders.iter()
        .find(|s| s.id == border_id)
        .is_some_and(|s| s.total_draw <= candidate + 1e-9 && !s.unaccounted)
}

/// Compile a graph into the unified Kernel-1 store. Malformed references become warnings.
pub fn compile_workspace(graph: &ProspectGraph) -> CompiledWorkspace {
    compile_with_envelope(graph, false)
}

/// Use one envelope for all resource caps. Diagnostic callers retain the
/// original optimistic check, while a joint preview may require upper bounds.
pub(crate) fn compile_with_envelope(graph: &ProspectGraph, robust: bool) -> CompiledWorkspace {
    let mut store = ConstraintStore::new();
    let mut warnings = Vec::new();
    let mut hard = Vec::new();
    // Priority tiers, most important first.
    let mut tiers: [Vec<ConstraintId>; 6] = Default::default();
    let (t_caps, t_empirical, t_time, t_locks, t_justify, t_elastic) = (0, 1, 2, 3, 4, 5);

    let add = |store: &mut ConstraintStore,
                   warnings: &mut Vec<String>,
                   id: String,
                   label: String,
                   kind: ConstraintKind|
     -> Option<ConstraintId> {
        match store.add_constraint(id, label, kind) {
            Ok(id) => Some(id),
            Err(e) => {
                warnings.push(e);
                None
            }
        }
    };

    let mut seen_module_ids: BTreeSet<&str> = BTreeSet::new();
    for m in &graph.modules {
        if !seen_module_ids.insert(m.id.as_str()) {
            warnings.push(format!("Duplicate module id '{}'.", m.id));
        }
    }

    // Morphology variables.
    if let Some(field) = &graph.morphology {
        for d in &field.dimensions {
            if let Err(e) = store.add_variable(d.id.clone(), d.options.clone()) {
                warnings.push(e);
            }
        }
        for (i, r) in field.incompatibilities.iter().enumerate() {
            if r.layer == ConsistencyLayer::Normative {
                continue;
            }
            let kind = ConstraintKind::Nogood {
                choices: vec![
                    Literal::new(&r.dim_a, &r.opt_a),
                    Literal::new(&r.dim_b, &r.opt_b),
                ],
            };
            let label = if r.reason.is_empty() {
                format!("{}={} x {}={} ({:?})", r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.layer)
            } else {
                format!("{:?} rule: {}", r.layer, r.reason)
            };
            if let Some(id) = add(&mut store, &mut warnings, format!("rule:{i}"), label, kind) {
                if r.layer == ConsistencyLayer::Logical {
                    hard.push(id);
                } else {
                    tiers[t_empirical].push(id);
                }
            }
        }
    }
    let commitments = &graph.morphology_commitments;
    for (i, ng) in commitments.nogoods.iter().enumerate() {
        if ng.layer == ConsistencyLayer::Normative {
            continue;
        }
        let kind = ConstraintKind::Nogood {
            choices: ng
                .options
                .iter()
                .map(|c| Literal::new(&c.dimension, &c.option))
                .collect(),
        };
        let label = format!("{:?} n-ary rule: {}", ng.layer, ng.reason);
        if let Some(id) = add(&mut store, &mut warnings, format!("nogood:{i}"), label, kind) {
            if ng.layer == ConsistencyLayer::Logical {
                hard.push(id);
            } else {
                tiers[t_empirical].push(id);
            }
        }
    }

    // Task-1 ordered checks: an explicitly ordered step sequence is a
    // plan commitment, enforced ahead of locks (empirical tier) so a
    // previewed incompatible option conflicts cleanly and the preferred
    // relaxation drops the preview lock — restoring the compatible
    // option — rather than dropping the check step. Explicit
    // `incompatible_options` become `Exclude`s; `requires_options`
    // become `Assign`s only on dimensions where all steps agree on one
    // option (a dimension two steps disagree on is the single-choice
    // modelling bug ordered checks fix — forcing either value would
    // cross out the other step). A time/history-shuffle step also
    // automatically excludes every static-snapshot option.
    {
        let requires_singletons = graph.ordered_requires_singletons();
        let var_exists = |store: &ConstraintStore, dim: &str, opt: &str| {
            store.variables().iter().any(|v| v.id == dim && v.domain.iter().any(|o| o == opt))
        };
        let mut seen_excludes: BTreeSet<(String, String)> = BTreeSet::new();
        for (idx, check) in graph.ordered_checks.iter().enumerate() {
            let step = idx + 1;
            for req in &check.requires_options {
                if requires_singletons.get(&req.dimension) == Some(&req.option)
                    && var_exists(&store, &req.dimension, &req.option)
                    && let Some(id) = add(
                        &mut store,
                        &mut warnings,
                        format!("ordered_check:{}:requires:{}={}", check.id, req.dimension, req.option),
                        format!("Ordered check {} '{}' requires {}={}", step, check.label, req.dimension, req.option),
                        ConstraintKind::Assign { choice: Literal::new(&req.dimension, &req.option) },
                    )
                {
                    tiers[t_empirical].push(id);
                }
            }
            let mut targets: Vec<(String, String, String)> = Vec::new();
            for inc in &check.incompatible_options {
                targets.push((
                    inc.dimension.clone(),
                    inc.option.clone(),
                    format!("is incompatible with {}={}", inc.dimension, inc.option),
                ));
            }
            if check.involves_time_shuffle()
                && let Some(field) = &graph.morphology
            {
                for dim in &field.dimensions {
                    for opt in &dim.options {
                        if crate::models::option_is_static_snapshot(opt)
                            && !targets.iter().any(|(d, o, _)| *d == dim.id && *o == *opt)
                        {
                            targets.push((
                                dim.id.clone(),
                                opt.clone(),
                                format!("(time/history shuffle) is incompatible with static snapshot option {}={}", dim.id, opt),
                            ));
                        }
                    }
                }
            }
            for (dim, opt, why) in targets {
                if !var_exists(&store, &dim, &opt) || !seen_excludes.insert((dim.clone(), opt.clone())) {
                    continue;
                }
                if let Some(id) = add(
                    &mut store,
                    &mut warnings,
                    format!("ordered_check:{}:incompatible:{}={}", check.id, dim, opt),
                    format!("Ordered check {} '{}' {}", step, check.label, why),
                    ConstraintKind::Exclude { choice: Literal::new(&dim, &opt) },
                ) {
                    tiers[t_empirical].push(id);
                }
            }
        }
    }

    // Locks: explicit commitments + locked decisions whose id names a dimension.
    // Task-1 P1-1: a lock on a dimension the ordered checks span with
    // 2+ options is superseded by the sequence (compiling it would
    // cross out every other step in the brave set).
    let ordered_multi_dims = graph.ordered_multi_option_dimensions();
    let mut locks: BTreeMap<String, String> = commitments.locked.clone();
    locks.retain(|dim, _| !ordered_multi_dims.contains(dim));
    for module in &graph.modules {
        for dec in &module.decisions {
            if dec.status == DecisionStatus::Locked
                && let Some(sel) = &dec.selected
                && store.variables().iter().any(|v| v.id == dec.id)
            {
                locks.entry(dec.id.clone()).or_insert_with(|| sel.clone());
            }
        }
    }
    locks.retain(|dim, _| !ordered_multi_dims.contains(dim));
    for (dim, opt) in &locks {
        let kind = ConstraintKind::Assign {
            choice: Literal::new(dim, opt),
        };
        if let Some(id) = add(
            &mut store,
            &mut warnings,
            format!("lock:{dim}"),
            format!("Locked {dim} = {opt}"),
            kind,
        ) {
            tiers[t_locks].push(id);
        }
    }

    // Arguments.
    let nodes: Vec<_> = graph.modules.iter().flat_map(|m| &m.arguments).collect();
    let known: BTreeSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    for n in &nodes {
        if let Err(e) = store.add_argument(n.id.clone(), n.claim.clone()) {
            warnings.push(e);
        }
    }
    let put = |store: &mut ConstraintStore, warnings: &mut Vec<String>, hard: &mut Vec<ConstraintId>, arg: &str| {
        if let Some(id) = add(
            store,
            warnings,
            format!("arg:{arg}"),
            format!("Argument '{arg}' put forward"),
            ConstraintKind::PutForward {
                argument: arg.to_string(),
            },
        ) {
            hard.push(id);
        }
    };
    for n in &nodes {
        put(&mut store, &mut warnings, &mut hard, &n.id);
    }
    // Deduplicate attack edges: mutual rebutters (x lists y and y lists x,
    // with rebuttal compiled symmetrically) and duplicate list entries must
    // not declare the same attack constraint twice.
    let mut seen_attacks: BTreeSet<(String, String, &'static str)> = BTreeSet::new();
    for n in &nodes {
        let defeaters = n
            .rebutters
            .iter()
            .map(|t| (t, AttackKind::Rebut))
            .chain(n.undercutters.iter().map(|t| (t, AttackKind::Undercut)));
        for (i, (text, kind)) in defeaters.enumerate() {
            let known_attacker = known.contains(text.as_str());
            let attacker = if known_attacker {
                text.clone()
            } else {
                // Free-text challenge: declare the synthetic argument for
                // provenance but do NOT put it forward. It stays Absent, its
                // attack is inert in grounded semantics, and the challenge is
                // surfaced as an open challenge on the target argument rather
                // than a permanent, unattackable defeat.
                let anon = format!("{}~{}{i}", n.id, if kind == AttackKind::Rebut { "reb" } else { "und" });
                if let Err(e) = store.add_argument(anon.clone(), text.clone()) {
                    warnings.push(e);
                    continue;
                }
                anon
            };
            let mut pairs = vec![(attacker.clone(), n.id.clone())];
            if kind == AttackKind::Rebut && known_attacker {
                pairs.push((n.id.clone(), attacker.clone()));
            }
            for (a, t) in pairs {
                let kind_tag = match kind {
                    AttackKind::Rebut => "rebut",
                    AttackKind::Undercut => "undercut",
                };
                if !seen_attacks.insert((a.clone(), t.clone(), kind_tag)) {
                    continue;
                }
                if let Some(id) = add(
                    &mut store,
                    &mut warnings,
                    format!("attack:{a}->{t}"),
                    format!("'{a}' {kind:?}s '{t}'"),
                    ConstraintKind::Attack {
                        attacker: a.clone(),
                        target: t.clone(),
                        kind,
                    },
                ) {
                    hard.push(id);
                }
            }
        }
        for c in &n.supports {
            if let Some(id) = add(
                &mut store,
                &mut warnings,
                format!("justify:{}->{}={}", n.id, c.dimension, c.option),
                format!("{}={} requires accepted argument '{}'", c.dimension, c.option, n.id),
                ConstraintKind::Justifies {
                    argument: n.id.clone(),
                    choice: Literal::new(&c.dimension, &c.option),
                    mode: AcceptanceMode::Skeptical,
                },
            ) {
                tiers[t_justify].push(id);
            }
        }
    }

    // Resource borders: module draws + option costs (facts), caps (relaxable).
    for m in &graph.modules {
        for (border, draw) in &m.resource_draws {
            if !draw.lower.is_finite() || !draw.upper.is_finite() || draw.lower > draw.upper {
                warnings.push(format!(
                    "Invalid draw for module '{}' on border '{}': [{}, {}] must be finite with lower <= upper.",
                    m.id, border, draw.lower, draw.upper
                ));
                continue;
            }
            if let Some(id) = add(
                &mut store,
                &mut warnings,
                format!("draw:{}:{border}", m.id),
                format!("Module '{}' draws [{}, {}] {}", m.id, draw.lower, draw.upper, draw.unit),
                ConstraintKind::Draw {
                    border: border.clone(),
                    terms: vec![CostTerm::fixed(draw.lower, draw.upper)],
                },
            ) {
                hard.push(id);
            }
        }
    }
    for c in &commitments.option_costs {
        if !c.lower.is_finite() || !c.upper.is_finite() || c.lower > c.upper {
            warnings.push(format!(
                "Invalid option cost for {}={} on '{}': [{}, {}] must be finite with lower <= upper.",
                c.dimension, c.option, c.border_id, c.lower, c.upper
            ));
            continue;
        }
        if let Some(id) = add(
            &mut store,
            &mut warnings,
            format!("cost:{}={}:{}", c.dimension, c.option, c.border_id),
            format!("{}={} costs [{}, {}] on '{}'", c.dimension, c.option, c.lower, c.upper, c.border_id),
            ConstraintKind::Draw {
                border: c.border_id.clone(),
                terms: vec![CostTerm::on_choice(
                    Literal::new(&c.dimension, &c.option),
                    c.lower,
                    c.upper,
                )],
            },
        ) {
            hard.push(id);
        }
    }
    for b in &graph.resource_borders {
        // Elastic borders enforce the stretch ceiling as the hard cap in the
        // store; the base ceiling remains the preferred target (Stretch state).
        let cap_ceiling = if b.hard_limit {
            b.ceiling
        } else {
            b.stretch_ceiling.unwrap_or(b.ceiling)
        };
        let cap_label = if b.hard_limit {
            format!("{} <= {} {}", b.label, b.ceiling, b.unit)
        } else {
            format!(
                "{} <= {} {} (elastic stretch ceiling; preferred {} {})",
                b.label, cap_ceiling, b.unit, b.ceiling, b.unit
            )
        };
        if let Some(id) = add(
            &mut store,
            &mut warnings,
            cap_id(&b.id),
            cap_label,
            ConstraintKind::BorderCap {
                border: b.id.clone(),
                ceiling: cap_ceiling,
                robust,
            },
        ) {
            tiers[if b.hard_limit { t_caps } else { t_elastic }].push(id);
        }
    }

    // Temporal difference constraints (plain STN consistency; DC is checked by Kernel 3).
    // PR #15: reasoning runs over the effective network including the
    // synthesized start->deadline bindings, so lead-time squeezes surface
    // as ordinary store conflicts too.
    let effective_links = effective_temporal_links(graph);
    for l in &effective_links {
        if !l.lower.is_finite() || !l.upper.is_finite() {
            warnings.push(format!(
                "Temporal link '{}' has non-finite bounds [{}, {}]; rejected.",
                l.id, l.lower, l.upper
            ));
            continue;
        }
        // Synthesized deadline bindings name the deadline border in
        // full (label + amount + unit) so a conflict member never shows
        // a bare number or a truncated slug on one side only.
        let mut time_label = format!(
            "{} -> {} in [{}, {}] ({:?})",
            l.source_event, l.target_event, l.lower, l.upper, l.kind
        );
        if l.id.starts_with("deadline:") || l.id.starts_with("deadline_bind:") {
            let rest = l.id.strip_prefix("deadline_bind:").unwrap_or_else(|| l.id.strip_prefix("deadline:").unwrap_or(&l.id));
            let border_id = rest.split(':').next().unwrap_or(rest);
            if let Some(b) = graph.resource_borders.iter().find(|b| b.id == border_id) {
                let blabel = crate::compilers::clean_text(b.label.trim());
                let binfo = if blabel.contains("<=") || blabel.chars().any(|c| c.is_ascii_digit()) {
                    let unit = b.unit.trim();
                    if !unit.is_empty() && !blabel.to_ascii_lowercase().ends_with(&unit.to_ascii_lowercase()) {
                        format!("{blabel} {}", crate::compilers::clean_text(unit))
                    } else {
                        blabel
                    }
                } else {
                    let unit_word = if (l.upper - b.ceiling).abs() < 1e-9 { b.unit.trim() } else { "days" };
                    format!("{} <= {} {}", blabel, crate::compilers::fmt_num(l.upper), unit_word).trim().to_string()
                };
                if !binfo.is_empty() {
                    // A deadline_bind member is usually the ONLY member
                    // of its conflict (the contingent window sits in
                    // the hard background), so its label must carry
                    // BOTH sides: the window's full source label with
                    // its stated range+unit, and the deadline border.
                    let bind_link_id = rest.split_once(':').map(|(_, tail)| tail);
                    let window = bind_link_id.and_then(|lid| graph.temporal_links.iter().find(|o| o.id == lid)).and_then(|orig| {
                        temporal_link_source_text(graph, orig).map(|source| (orig, source))
                    });
                    time_label = match window {
                        Some((orig, source)) => {
                            let unit_part = temporal_link_unit(graph, orig).map(|u| format!(" {}", crate::compilers::clean_text(&u))).unwrap_or_default();
                            format!(
                                "\"{}\" ({} -> {} in [{}, {}]{}; deadline {})",
                                crate::compilers::clean_text(source.trim()),
                                crate::compilers::pretty_phrase(&orig.source_event),
                                crate::compilers::pretty_phrase(&orig.target_event),
                                crate::compilers::fmt_num(orig.lower),
                                crate::compilers::fmt_num(orig.upper),
                                unit_part,
                                binfo
                            )
                        }
                        None => format!(
                            "{} -> {} in [{}, {}] ({:?}; deadline {})",
                            l.source_event, l.target_event, l.lower, l.upper, l.kind, binfo
                        ),
                    };
                }
            }
        } else if let Some(orig) = graph.temporal_links.iter().find(|o| o.id == l.id) {
            // Ordinary windows too: the conflict member carries the
            // full stated label with its range and unit (reaudit #4),
            // in the window's own stated bounds/unit — never a
            // slug-truncated id or a bare converted number.
            if let Some(source) = temporal_link_source_text(graph, orig) {
                let unit_part = temporal_link_unit(graph, orig).map(|u| format!(" {}", crate::compilers::clean_text(&u))).unwrap_or_default();
                time_label = format!(
                    "\"{}\" ({} -> {} in [{}, {}]{}; {:?})",
                    crate::compilers::clean_text(source.trim()),
                    crate::compilers::pretty_phrase(&orig.source_event),
                    crate::compilers::pretty_phrase(&orig.target_event),
                    crate::compilers::fmt_num(orig.lower),
                    crate::compilers::fmt_num(orig.upper),
                    unit_part,
                    orig.kind
                );
            } else if let Some(unit) = orig.id.rsplit("__").next().filter(|suffix| DURATION_UNIT_WORDS.contains(suffix)) {
                time_label = format!(
                    "{} -> {} in [{}, {} {}] ({:?})",
                    orig.source_event, orig.target_event, crate::compilers::fmt_num(orig.lower), crate::compilers::fmt_num(orig.upper), crate::compilers::clean_text(unit), orig.kind
                );
            }
        }
        if let Some(id) = add(
            &mut store,
            &mut warnings,
            format!("time:{}", l.id),
            time_label,
            ConstraintKind::Difference {
                from: l.source_event.clone(),
                to: l.target_event.clone(),
                lower: l.lower,
                upper: l.upper,
                when: None,
            },
        ) {
            if l.kind == LinkKind::Contingent {
                hard.push(id);
            } else {
                tiers[t_time].push(id);
            }
        }
    }

    // Task 3 spatial board enforcement: a `Clash` between two active
    // nodes, or a `Need` from an active node to a set-aside/ruled-out
    // node, is an irreducible conflict. Each violating edge compiles to
    // a tiny synthetic border subsystem (cap 1 + two unit draws, all
    // relaxable at the empirical tier) whose human-readable labels are
    // the conflict itself (`\u{201c}A\u{201d} conflicts with \u{201c}B\u{201d}`) and its
    // QuickXplain relaxations (`Set aside \u{201c}A\u{201d}`, `Set aside \u{201c}B\u{201d}`,
    // or dropping the cap = removing the connection). A `Park` node with
    // no unmet `Need` compiles nothing here: preferences stay distinct
    // from impossibilities and remain feasible.
    {
        let mut seen_board_edges: BTreeSet<(BoardEdgeKind, String, String)> = BTreeSet::new();
        let mut board_idx = 0usize;
        for edge in &graph.board_edges {
            let key = match edge.kind {
                BoardEdgeKind::Clash => (
                    edge.kind,
                    edge.a.clone().min(edge.b.clone()),
                    edge.a.clone().max(edge.b.clone()),
                ),
                _ => (edge.kind, edge.a.clone(), edge.b.clone()),
            };
            if !seen_board_edges.insert(key) {
                continue;
            }
            let (Some(a), Some(b)) = (graph.board_node(&edge.a), graph.board_node(&edge.b)) else {
                warnings.push(format!(
                    "Board edge references unknown node: {} -> {}",
                    edge.a, edge.b
                ));
                continue;
            };
            let label = |n: &crate::models::BoardNode| {
                if n.text.trim().is_empty() { n.id.clone() } else { n.text.clone() }
            };
            let (cap_label, a_draw_label, b_draw_label) = match edge.kind {
                BoardEdgeKind::Clash if board_node_active(a) && board_node_active(b) => (
                    format!("\u{201c}{}\u{201d} conflicts with \u{201c}{}\u{201d}", label(a), label(b)),
                    format!("Set aside \u{201c}{}\u{201d}", label(a)),
                    format!("Set aside \u{201c}{}\u{201d}", label(b)),
                ),
                BoardEdgeKind::Need
                    if board_node_active(a)
                        && matches!(b.state, BoardNodeState::Park | BoardNodeState::Drop)
                        && edge.a != edge.b =>
                (
                    format!(
                        "\u{201c}{}\u{201d} requires set-aside/ruled-out item \u{201c}{}\u{201d}",
                        label(a),
                        label(b)
                    ),
                    format!("Set aside \u{201c}{}\u{201d}", label(a)),
                    format!("Restore \u{201c}{}\u{201d}", label(b)),
                ),
                _ => continue,
            };
            let border = format!("board_conflict_{board_idx}");
            board_idx += 1;
            let tag = format!("board:{board_idx}");
            if let Some(id) = add(
                &mut store,
                &mut warnings,
                format!("{tag}:cap"),
                cap_label,
                ConstraintKind::BorderCap { border: border.clone(), ceiling: 1.0, robust: false },
            ) {
                tiers[t_empirical].push(id);
            }
            for (suffix, draw_label) in [("a", a_draw_label), ("b", b_draw_label)] {
                if let Some(id) = add(
                    &mut store,
                    &mut warnings,
                    format!("{tag}:{suffix}"),
                    draw_label,
                    ConstraintKind::Draw {
                        border: border.clone(),
                        terms: vec![CostTerm::fixed(1.0, 1.0)],
                    },
                ) {
                    tiers[t_empirical].push(id);
                }
            }
        }
    }

    CompiledWorkspace {
        store,
        hard,
        soft: tiers.into_iter().flatten().collect(),
        warnings,
    }
}

/// Human-readable descriptions of every currently-violated board
/// conflict (`Clash` between active nodes, `Need` from an active node
/// to a set-aside/ruled-out node), in board-edge order. Shared by the
/// solver diagnostics and the clean Markdown exporters.
pub fn board_conflict_descriptions(graph: &ProspectGraph) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: BTreeSet<(BoardEdgeKind, String, String)> = BTreeSet::new();
    let label = |n: &crate::models::BoardNode| {
        if n.text.trim().is_empty() { n.id.clone() } else { n.text.clone() }
    };
    for edge in &graph.board_edges {
        let key = match edge.kind {
            BoardEdgeKind::Clash => (
                edge.kind,
                edge.a.clone().min(edge.b.clone()),
                edge.a.clone().max(edge.b.clone()),
            ),
            _ => (edge.kind, edge.a.clone(), edge.b.clone()),
        };
        if !seen.insert(key) {
            continue;
        }
        let (Some(a), Some(b)) = (graph.board_node(&edge.a), graph.board_node(&edge.b)) else {
            continue;
        };
        match edge.kind {
            BoardEdgeKind::Clash if board_node_active(a) && board_node_active(b) => {
                out.push(format!("\u{201c}{}\u{201d} conflicts with \u{201c}{}\u{201d}", label(a), label(b)));
            }
            BoardEdgeKind::Need
                if board_node_active(a)
                    && matches!(b.state, BoardNodeState::Park | BoardNodeState::Drop)
                    && edge.a != edge.b =>
            {
                out.push(format!(
                    "\u{201c}{}\u{201d} requires set-aside/ruled-out item \u{201c}{}\u{201d}",
                    label(a),
                    label(b)
                ));
            }
            _ => {}
        }
    }
    out
}

/// Plain-text rendering for the CLI.
pub fn render_diagnostics(d: &WorkspaceDiagnostics) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Workspace check: {}", d.workspace_id);
    let _ = writeln!(
        out,
        "Feasible: {} | background consistent: {} | {} vars, {} args, {} hard + {} relaxable constraints",
        d.feasible,
        d.background_consistent,
        d.counts.variables,
        d.counts.arguments,
        d.counts.hard,
        d.counts.relaxable
    );
    for w in &d.model_warnings {
        let _ = writeln!(out, "  model warning: {w}");
    }

    if !d.resource_borders.is_empty() {
        let _ = writeln!(out, "\n## Resource borders");
        for b in &d.resource_borders {
            let min = b.min_feasible_lower.map_or("n/a".into(), |v| format!("{v:.2}"));
            let up = b.upper_at_min.map_or("n/a".into(), |v| format!("{v:.2}"));
            let robust = b.min_feasible_upper.map_or("n/a".into(), |v| format!("{v:.2}"));
            let effective = if b.hard_limit {
                b.ceiling
            } else {
                b.stretch_ceiling.unwrap_or(b.ceiling)
            };
            // PR #15: ONE reconciliation everywhere — fixed + option =
            // total vs ceiling, slack, exact repair, unaccounted flag.
            let exact_txt = b.exact_minimum_ceiling.map_or_else(String::new, |v| format!("; independent exact minimum feasible ceiling {v:.2} {} (other caps excluded)", b.unit));
            let unacct_txt = if b.unaccounted { "; UNACCOUNTED (0 booked fixed+option draws — cap unverifiable)" } else { "" };
            let _ = writeln!(
                out,
                "- {} [{:?}]: fixed {:.2} + option {:.2} = total {:.2} {} (lower total {:.2}) vs effective ceiling {:.2} {} — slack {:.2}{exact_txt}{unacct_txt}; independent lower bound {min} (upper {up}, robust min upper {robust}); fixed module draws {:.2}..{:.2}",
                b.label, b.state, b.fixed_draw, b.option_draw, b.total_draw, b.unit, b.total_lower, effective, b.unit, b.slack, b.fixed_lower, b.fixed_upper
            );
        }
    }

    if !d.conflicts.is_empty() {
        let _ = writeln!(out, "\n## Conflicts (QuickXplain)");
        for (i, c) in d.conflicts.iter().enumerate() {
            let _ = writeln!(
                out,
                "{}. {}[{}]",
                i + 1,
                if c.cross_domain { "CROSS-DOMAIN " } else { "" },
                c.domains.iter().map(|x| format!("{x:?}")).collect::<Vec<_>>().join(", ")
            );
            for m in &c.members {
                let _ = writeln!(out, "   - {} ({})", m.label, m.id);
            }
        }
        if !d.preferred_relaxation.is_empty() {
            let _ = writeln!(out, "Preferred relaxation (MCS):");
            for m in &d.preferred_relaxation {
                let _ = writeln!(out, "   - drop {} ({})", m.label, m.id);
            }
        }
        for (i, alt) in d.alternative_relaxations.iter().enumerate() {
            let labels: Vec<&str> = alt.iter().map(|m| m.label.as_str()).collect();
            let _ = writeln!(out, "Alternative relaxation {}: drop {}", i + 1, labels.join(" + "));
        }
    }
    if let Some(w) = &d.witness {
        let cfg: Vec<String> = w.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let _ = writeln!(out, "Witness configuration: {}", cfg.join(", "));
    }

    if let Some(m) = &d.morphology {
        let _ = writeln!(out, "\n## Morphological survival (SBCE brave/cautious)");
        let feas_txt = if m.feasibility_count_capped {
            "not enumerated (bounded)".to_string()
        } else {
            m.feasibility_surviving.to_string()
        };
        let norm_txt = if m.with_normative_count_capped {
            "not enumerated (bounded)".to_string()
        } else {
            m.with_normative_surviving.to_string()
        };
        let _ = writeln!(
            out,
            "Formal configurations {} -> {} feasible (Ritchey) -> {} incl. normative",
            m.total_formal_configurations, feas_txt, norm_txt
        );
        for (dim, opts) in &m.brave {
            let forced = m.cautious.get(dim).filter(|c| !c.is_empty());
            let gone = m.eliminated.get(dim).filter(|e| !e.is_empty());
            let _ = writeln!(
                out,
                "- {dim}: viable {{{}}}{}{}",
                opts.join(", "),
                forced.map_or(String::new(), |f| format!(" FORCED {}", f.join(","))),
                gone.map_or(String::new(), |g| format!(" eliminated {{{}}}", g.join(", ")))
            );
        }
    }

    if !d.arguments.is_empty() {
        let _ = writeln!(out, "\n## Argument acceptance (grounded)");
        for a in &d.arguments {
            let _ = writeln!(
                out,
                "- [{:?}{}] {}: {}{}{}",
                a.label,
                if a.label == ArgumentLabel::Undec && a.credulously_accepted { ", credulous" } else { "" },
                a.id,
                a.claim,
                if a.defeaters.is_empty() {
                    String::new()
                } else {
                    format!(" <- defeated by {}", a.defeaters.join(", "))
                },
                if a.open_challenges.is_empty() {
                    String::new()
                } else {
                    format!(" (open challenges: {})", a.open_challenges.join("; "))
                }
            );
        }
    }

    let _ = writeln!(out, "\n## Design structure matrix");
    let _ = writeln!(out, "Sequence: {}", d.dsm.sequence.join(" -> "));
    for t in &d.dsm.tear_sets {
        let torn: Vec<String> = t.torn_edges.iter().map(|e| format!("{}->{}", e.from, e.to)).collect();
        let _ = writeln!(
            out,
            "- Cyclic cluster {{{}}}: tear {} (weight {:.1}{})",
            t.cluster_members.join(", "),
            torn.join(", "),
            t.torn_weight,
            if t.exact { ", optimal" } else { ", greedy" }
        );
    }
    let _ = writeln!(
        out,
        "Coupling: total {:.1}, cyclic {:.1} ({:.0}%)",
        d.dsm.coupling.total_weight,
        d.dsm.coupling.cyclic_weight,
        100.0 * d.dsm.coupling.cyclic_fraction
    );

    if let Some(t) = &d.temporal {
        let _ = writeln!(out, "\n## Schedule (STNU dynamic controllability)");
        let _ = writeln!(out, "Dynamically controllable: {}", t.dynamically_controllable);
        if let Some(r) = &t.violation_reason {
            let _ = writeln!(out, "  reason: {r}");
        }
        if let Some(c) = &t.negative_cycle {
            let _ = writeln!(out, "  negative cycle: {}", c.join(" -> "));
        }
        for s in &t.squeezed_contingencies {
            let squeezed_label = if s.source_text.trim().is_empty() {
                s.link_id.clone()
            } else if s.unit.trim().is_empty() {
                format!("{} ({})", s.source_text.trim(), s.link_id)
            } else {
                format!("{} ({}; {})", s.source_text.trim(), s.link_id, s.unit.trim())
            };
            let _ = writeln!(
                out,
                "  squeezed '{}': declared [{}, {}] but only [{}, {}] tolerated",
                squeezed_label, s.declared.0, s.declared.1, s.allowed.0, s.allowed.1
            );
        }
        for w in &t.wait_rules {
            let _ = writeln!(out, "  WAIT: {}", w.description);
        }
    }

    let _ = writeln!(out, "\n## Issues ({})", d.issues.len());
    for i in &d.issues {
        let _ = writeln!(out, "- {i}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epistemic::CredalInterval;
    use crate::models::{
    ArgumentNode, BoardEdge, BoardEdgeKind, BoardNode, BoardNodeKind, BoardNodeState, Module,
    ResourceBorder, Seam, WorkspacePhase,
};
    use crate::morphology::{
        ChoiceRef, CrossConsistencyRule, MorphologicalDimension, MorphologicalField,
        MorphologyCommitments, OptionCost,
    };
    use crate::solvers::stnu::TemporalLink;

    fn graph() -> ProspectGraph {
        let dim = |id: &str, opts: &[&str]| MorphologicalDimension {
            id: id.into(),
            label: id.into(),
            options: opts.iter().map(|s| s.to_string()).collect(),
        };
        let cost = |d: &str, o: &str, c: f64| OptionCost {
            dimension: d.into(),
            option: o.into(),
            border_id: "bom".into(),
            lower: c,
            upper: c + 0.5,
        };
        let module = |id: &str, draw: f64, args: Vec<ArgumentNode>| Module {
            id: id.into(),
            name: id.into(),
            purpose: String::new(),
            aggregate_summary: String::new(),
            phase: WorkspacePhase::PossibilitySpace,
            decisions: vec![],
            arguments: args,
            resource_draws: BTreeMap::from([(
                "bom".to_string(),
                CredalInterval::new(draw, draw + 1.0, "USD").unwrap(),
            )]), parent_ideas: vec![], 
        };
        let arg = |id: &str, und: &[&str], supports: Vec<ChoiceRef>| ArgumentNode {
            id: id.into(),
            claim: format!("claim {id}"),
            grounds: vec![],
            warrant: String::new(),
            rebutters: vec![],
            undercutters: und.iter().map(|s| s.to_string()).collect(),
            supports,
        };
        ProspectGraph {
            id: "t".into(),
            title: "t".into(),
            domain_id: "general".into(),
            vision_statement: String::new(),
            non_goals: vec![],
            phase: WorkspacePhase::PossibilitySpace,
            modules: vec![
                module(
                    "power",
                    10.0,
                    vec![
                        arg(
                            "a_lipo",
                            &["a_lipo_challenge"],
                            vec![ChoiceRef {
                                dimension: "cell".into(),
                                option: "lipo".into(),
                            }],
                        ),
                        arg("a_lipo_challenge", &[], vec![]),
                    ],
                ),
                module("rf", 14.0, vec![]),
            ],
            seams: vec![
                Seam {
                    id: "s1".into(),
                    source_module_id: "power".into(),
                    target_module_id: "rf".into(),
                    interface_contract: String::new(),
                    coupling_strength: "strong".into(),
                    unresolved_tension: None,
                },
                Seam {
                    id: "s2".into(),
                    source_module_id: "rf".into(),
                    target_module_id: "power".into(),
                    interface_contract: String::new(),
                    coupling_strength: "weak".into(),
                    unresolved_tension: None,
                },
            ],
            resource_borders: vec![ResourceBorder { provisional: false,
                id: "bom".into(),
                label: "BOM".into(),
                ceiling: 30.0,
                unit: "USD".into(),
                hard_limit: true,
                stretch_ceiling: None,
            }],
            morphology: Some(MorphologicalField {
                dimensions: vec![dim("cell", &["lisocl2", "lipo", "coin"]), dim("radio", &["lora", "ble"])],
                incompatibilities: vec![CrossConsistencyRule {
                    dim_a: "cell".into(),
                    opt_a: "coin".into(),
                    dim_b: "radio".into(),
                    opt_b: "lora".into(),
                    layer: ConsistencyLayer::Empirical,
                    reason: "coin cell cannot source LoRa TX".into(),
                }],
            }),
            morphology_commitments: MorphologyCommitments {
                locked: BTreeMap::from([("radio".to_string(), "lora".to_string())]),
                nogoods: vec![],
                option_costs: vec![
                    cost("cell", "lisocl2", 2.5),
                    cost("cell", "lipo", 1.0),
                    cost("cell", "coin", 0.2),
                    cost("radio", "lora", 4.0),
                    cost("radio", "ble", 1.5),
                ],
            },
            temporal_links: vec![
                TemporalLink {
                    id: "fab".into(),
                    source_event: "order".into(),
                    target_event: "arrive".into(),
                    lower: 10.0,
                    upper: 24.0,
                    kind: LinkKind::Contingent,
                },
                TemporalLink {
                    id: "jig".into(),
                    source_event: "order".into(),
                    target_event: "jig".into(),
                    lower: 5.0,
                    upper: 30.0,
                    kind: LinkKind::Requirement,
                },
                TemporalLink {
                    id: "sync".into(),
                    source_event: "jig".into(),
                    target_event: "arrive".into(),
                    lower: -6.0,
                    upper: 8.0,
                    kind: LinkKind::Requirement,
                },
            ],
            scenarios: vec![],
            probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), 
         board_messages: vec![], }
    }

    #[test]
    fn explains_morphology_border_argument_conflict_in_one_pass() {
        let d = WorkspaceSolver::new().analyze(&graph());
        assert!(!d.feasible);
        assert!(d.background_consistent);
        // Fixed 24 + lora 4 = 28 -> 2 USD left: lisocl2 (2.5) over budget, coin x lora empirical,
        // lipo (1.0) fits but its justification is undercut.
        let first = &d.conflicts[0];
        assert!(first.cross_domain);
        for dom in [
            ConstraintDomain::Morphology,
            ConstraintDomain::ResourceBorder,
            ConstraintDomain::Argumentation,
        ] {
            assert!(first.domains.contains(&dom), "{first:?}");
        }
        let ids: Vec<&str> = first.members.iter().map(|m| m.id.as_str()).collect();
        assert!(ids.contains(&"cap:bom") && ids.contains(&"lock:radio"));
        assert!(ids.contains(&"rule:0") && ids.contains(&"justify:a_lipo->cell=lipo"));
        assert_eq!(d.preferred_relaxation.len(), 1);
        assert_eq!(d.preferred_relaxation[0].id.as_str(), "justify:a_lipo->cell=lipo");
        assert!(!d.alternative_relaxations.is_empty());
        let w = d.witness.as_ref().unwrap();
        assert_eq!(w["cell"], "lipo");

        let m = d.morphology.as_ref().unwrap();
        assert_eq!(m.total_formal_configurations, 6);
        assert_eq!(m.feasibility_surviving, 5);
        assert_eq!(m.cautious["cell"], vec!["lipo".to_string()]);
        assert_eq!(m.eliminated["cell"], vec!["lisocl2".to_string(), "coin".to_string()]);

        let bom = &d.resource_borders[0];
        // P1-2: state now reflects the lock-respecting booked total
        // (fixed 26 + lisocl2/lora option lower 6.5 = 30.5 > 30), even
        // though the preferred-relaxation optimum (29.0, dropping the
        // lipo justification) would tail-risk. min_feasible_* semantics
        // are unchanged.
        assert_eq!(bom.state, BorderState::Overrun);
        assert!((bom.min_feasible_lower.unwrap() - 29.0).abs() < 1e-9);

        let a = d.arguments.iter().find(|a| a.id == "a_lipo").unwrap();
        assert_eq!(a.label, ArgumentLabel::Out);
        assert_eq!(d.dsm.cyclic_clusters().count(), 1);
        let t = d.temporal.as_ref().unwrap();
        assert!(t.dynamically_controllable);
        assert_eq!(t.wait_rules.len(), 1);
        assert!(d.issues.iter().any(|i| i.starts_with("Cross-domain conflict")));

        let text = render_diagnostics(&d);
        assert!(text.contains("CROSS-DOMAIN"));
        assert!(text.contains("WAIT"));
    }

    #[test]
    fn healthy_workspace_after_raising_the_cap() {
        let mut g = graph();
        g.resource_borders[0].ceiling = 40.0;
        g.modules[0].arguments.clear();
        g.seams.pop();
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(d.feasible, "{:?}", d.conflicts);
        assert!(d.conflicts.is_empty() && d.preferred_relaxation.is_empty());
        assert_eq!(d.resource_borders[0].state, BorderState::Within);
        assert!(d.is_healthy(), "{:?}", d.issues);
    }

    /// PR #15 Astra regression: $11,000 fixed draw + Rollout scope
    /// (Staged pilot $6,000/8w vs Full rollout $10,000/11w) against an
    /// $18,000 cap and a 9-week deadline, Full rollout locked.
    fn astra_graph() -> ProspectGraph {
        let mut g = empty_astra_graph();
        g.morphology_commitments.locked.insert("rollout_scope".to_string(), "Full rollout".to_string());
        g
    }

    fn empty_astra_graph() -> ProspectGraph {
        let dim = MorphologicalDimension {
            id: "rollout_scope".to_string(),
            label: "Rollout scope".to_string(),
            options: vec!["Staged pilot".to_string(), "Full rollout".to_string()],
        };
        let cost = |option: &str, border: &str, v: f64| OptionCost {
            dimension: "rollout_scope".to_string(),
            option: option.to_string(),
            border_id: border.to_string(),
            lower: v,
            upper: v,
        };
        ProspectGraph {
            id: "astra-regression".to_string(),
            title: "Astra regression".to_string(),
            domain_id: "general".to_string(),
            vision_statement: String::new(),
            non_goals: vec![],
            phase: WorkspacePhase::PossibilitySpace,
            modules: vec![Module {
                id: "common_kit".to_string(),
                name: "Common kit".to_string(),
                purpose: "Shared fixed draw".to_string(),
                aggregate_summary: String::new(),
                phase: WorkspacePhase::PossibilitySpace,
                decisions: vec![],
                arguments: vec![],
                resource_draws: BTreeMap::from([(
                    "budget_usd".to_string(),
                    CredalInterval::new(11_000.0, 11_000.0, "USD").unwrap(),
                )]), parent_ideas: vec![], 
            }],
            seams: vec![],
            resource_borders: vec![
                ResourceBorder { provisional: false, id: "budget_usd".to_string(), label: "Grant cap".to_string(), ceiling: 18_000.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None },
                ResourceBorder { provisional: false, id: "schedule_weeks".to_string(), label: "Deployment deadline".to_string(), ceiling: 9.0, unit: "weeks".to_string(), hard_limit: true, stretch_ceiling: None },
            ],
            morphology: Some(MorphologicalField { dimensions: vec![dim], incompatibilities: vec![] }),
            morphology_commitments: MorphologyCommitments {
                locked: BTreeMap::new(),
                nogoods: vec![],
                option_costs: vec![
                    cost("Staged pilot", "budget_usd", 6_000.0),
                    cost("Staged pilot", "schedule_weeks", 8.0),
                    cost("Full rollout", "budget_usd", 10_000.0),
                    cost("Full rollout", "schedule_weeks", 11.0),
                ],
            },
            temporal_links: vec![TemporalLink {
                id: "full_rollout_lead".to_string(),
                source_event: "start".to_string(),
                target_event: "rollout_complete".to_string(),
                lower: 8.0,
                upper: 11.0,
                kind: LinkKind::Contingent,
            }],
            scenarios: vec![],
            probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), 
         board_messages: vec![], }
    }

    #[test]
    fn astra_regression_unified_accounting_and_exact_repair() {
        let g = astra_graph();
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(!d.feasible, "{:?}", d.issues);
        let budget = d.resource_borders.iter().find(|b| b.id == "budget_usd").unwrap();
        assert!((budget.fixed_draw - 11_000.0).abs() < 1e-9, "{budget:?}");
        assert!((budget.option_draw - 10_000.0).abs() < 1e-9, "{budget:?}");
        assert!((budget.total_draw - 21_000.0).abs() < 1e-9, "{budget:?}");
        assert!((budget.slack - (-3_000.0)).abs() < 1e-9, "{budget:?}");
        assert!(!budget.unaccounted);
        assert_eq!(budget.exact_minimum_ceiling, Some(21_000.0));
        // P1-2: state reflects the lock-respecting booked total.
        assert_eq!(budget.state, BorderState::Overrun, "{budget:?}");
        let sched = d.resource_borders.iter().find(|b| b.id == "schedule_weeks").unwrap();
        assert!((sched.total_draw - 11.0).abs() < 1e-9 && (sched.slack + 2.0).abs() < 1e-9, "{sched:?}");
        assert_eq!(sched.exact_minimum_ceiling, Some(11.0));
        assert_eq!(sched.state, BorderState::Overrun, "{sched:?}");
        // Exact SAT-ceiling repair: $21,000 verified, blind $18,700 rejected.
        assert_eq!(exact_minimum_ceiling(&g, "budget_usd"), Some(21_000.0));
        assert!(verify_exact_ceiling_repair(&g, "budget_usd", 21_000.0));
        assert!(!verify_exact_ceiling_repair(&g, "budget_usd", 18_700.0));
        // One reconciliation in the rendered diagnostics too.
        let text = render_diagnostics(&d);
        assert!(text.contains("fixed 11000.00 + option 10000.00 = total 21000.00"), "{text}");
        assert!(text.contains("exact minimum feasible ceiling 21000.00 USD"), "{text}");
        // STNU deadline binding: synthesized start->deadline [0,9] and a
        // squeeze on the 8..11 lead.
        let synth = synthesized_deadline_links(&g);
        assert!(synth.iter().any(|l| l.source_event == "start" && l.target_event == "deadline" && l.upper == 9.0), "{synth:?}");
        let t = d.temporal.as_ref().expect("temporal diagnostics");
        assert!(t.squeezed_contingencies.iter().any(|s| s.link_id == "full_rollout_lead"), "{:?}", t.squeezed_contingencies);
        // Unlocking to the staged pilot books $17,000 (the other side of
        // the Astra $21K-vs-$17K regression).
        let mut staged = empty_astra_graph();
        staged.morphology_commitments.locked.insert("rollout_scope".to_string(), "Staged pilot".to_string());
        let d2 = WorkspaceSolver::new().analyze(&staged);
        let b2 = d2.resource_borders.iter().find(|b| b.id == "budget_usd").unwrap();
        assert!((b2.fixed_draw - 11_000.0).abs() < 1e-9 && (b2.option_draw - 6_000.0).abs() < 1e-9, "{b2:?}");
        assert!((b2.total_draw - 17_000.0).abs() < 1e-9, "{b2:?}");
        assert_eq!(b2.exact_minimum_ceiling, Some(17_000.0));
    }

    #[test]
    fn unaccounted_border_flagged_when_zero_booked() {
        let mut g = empty_astra_graph();
        g.modules.clear();
        g.morphology_commitments.option_costs.clear();
        let d = WorkspaceSolver::new().analyze(&g);
        for b in &d.resource_borders {
            assert!(b.unaccounted, "{b:?}");
            assert!((b.total_draw).abs() < 1e-9, "{b:?}");
            // P2-2: no exact repair ceiling for a (0,0) unaccounted border.
            assert_eq!(b.exact_minimum_ceiling, None, "{b:?}");
        }
        let text = render_diagnostics(&d);
        assert!(text.contains("UNACCOUNTED (0 booked"), "{text}");
    }

    #[test]
    fn refresh_border_label_rewrites_stale_embedded_ceiling_p2_1() {
        assert_eq!(refresh_border_label("deployment deadline <= 9 weeks HARD", 9.0, 12.0), "deployment deadline <= 12 weeks HARD");
        assert_eq!(refresh_border_label("deployment deadline <= 12 weeks HARD", 9.0, 12.0), "deployment deadline <= 12 weeks HARD");
        assert_eq!(refresh_border_label("Grant cap", 18_000.0, 21_000.0), "Grant cap");
        assert_eq!(refresh_border_label("net cap <= $15,000 USD HARD", 15_000.0, 18_000.0), "net cap <= $18000 USD HARD");
        assert_eq!(refresh_border_label("budget <= 15k USD HARD", 15_000.0, 18_000.0), "budget <= 18000 USD HARD");
    }

    #[test]
    fn option_scoped_stnu_deadline_binding_p1_3() {
        let staged_link = TemporalLink {
            id: "staged_pilot_lead".to_string(),
            source_event: "start".to_string(),
            target_event: "staged_complete".to_string(),
            lower: 8.0,
            upper: 8.0,
            kind: LinkKind::Contingent,
        };
        // Full rollout locked: its 8..11 lead binds to the 9-week deadline
        // and squeezes (infeasible overall: money + schedule + STNU).
        let mut full = astra_graph();
        full.temporal_links.push(staged_link.clone());
        let d = WorkspaceSolver::new().analyze(&full);
        assert!(!d.feasible, "{:?}", d.issues);
        let t = d.temporal.as_ref().expect("temporal");
        assert!(t.squeezed_contingencies.iter().any(|s| s.link_id == "full_rollout_lead"), "{:?}", t.squeezed_contingencies);
        assert!(effective_temporal_links(&full).iter().any(|l| l.id == "full_rollout_lead"));
        assert!(!effective_temporal_links(&full).iter().any(|l| l.id == "staged_pilot_lead"), "eliminated staged lead must be inactive");
        // Staged pilot locked (preferred unlock): the Full-rollout lead is
        // eliminated by the sibling lock and must NOT squeeze anything.
        let mut staged = empty_astra_graph();
        staged.morphology_commitments.locked.insert("rollout_scope".to_string(), "Staged pilot".to_string());
        staged.temporal_links.push(staged_link.clone());
        let eff = effective_temporal_links(&staged);
        assert!(!eff.iter().any(|l| l.id == "full_rollout_lead"), "eliminated full lead must be skipped: {eff:?}");
        assert!(!eff.iter().any(|l| l.id.contains("full_rollout")), "no deadline_bind for eliminated lead: {eff:?}");
        let d2 = WorkspaceSolver::new().analyze(&staged);
        assert!(d2.feasible, "staged lock must be feasible: {:?} conflicts={:?}", d2.issues, d2.conflicts);
        let t2 = d2.temporal.as_ref().expect("temporal");
        assert!(t2.dynamically_controllable, "{:?}", t2.violation_reason);
        assert!(t2.squeezed_contingencies.is_empty(), "{:?}", t2.squeezed_contingencies);
        assert_eq!(d2.resource_borders.iter().find(|b| b.id == "budget_usd").map(|b| b.state), Some(BorderState::Within));
        // Singleton nogood eliminating Full rollout also deactivates it.
        let mut nogood = empty_astra_graph();
        nogood.morphology_commitments.nogoods.push(crate::morphology::NaryIncompatibility {
            options: vec![ChoiceRef { dimension: "rollout_scope".to_string(), option: "Full rollout".to_string() }],
            layer: ConsistencyLayer::Empirical,
            reason: "full rollout eliminated".to_string(),
        });
        nogood.temporal_links.push(staged_link);
        let eff3 = effective_temporal_links(&nogood);
        assert!(!eff3.iter().any(|l| l.id == "full_rollout_lead"), "nogood-eliminated lead must be skipped: {eff3:?}");
        let d3 = WorkspaceSolver::new().analyze(&nogood);
        assert!(d3.temporal.as_ref().is_some_and(|t| t.dynamically_controllable));
    }

    #[test]
    fn seed390_captured_graph_weekly_allowance_is_not_a_deadline_t6() {
        // Audit finding 4 regression: the captured seed-library graph has
        // a provisional soft border "core_volunteers_weekly_hours <= 4
        // hours" and a contingent grow-out window of 5-8 (months, per
        // the source constraint text). The weekly allowance is recurring
        // labor capacity, never an elapsed deadline, so no 0-4 binding
        // is synthesized and the captured schedule is feasible.
        let g: ProspectGraph = toml::from_str(include_str!("../tests/fixtures/seed390-graph.toml"))
            .expect("seed390 fixture loads");
        let weekly = g
            .resource_borders
            .iter()
            .find(|b| b.id == "time_hours")
            .expect("weekly volunteer border");
        assert!(weekly.label.contains("weekly"), "{weekly:?}");
        assert!(is_recurring_capacity_border(weekly), "{weekly:?}");
        assert!(!looks_like_deadline_border(weekly), "{weekly:?}");
        let grow = g
            .temporal_links
            .iter()
            .find(|l| l.lower == 5.0 && l.upper == 8.0)
            .expect("grow-out link");
        assert_eq!(temporal_link_unit(&g, grow).as_deref(), Some("months"));
        let source = temporal_link_source_text(&g, grow).expect("full grow-out label");
        assert!(source.contains("first returned seed lead time is 5-8 months"), "{source}");
        assert!(synthesized_deadline_links(&g).is_empty(), "{:?}", synthesized_deadline_links(&g));
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(d.feasible, "{:?} conflicts={:?}", d.issues, d.conflicts);
        let t = d.temporal.as_ref().expect("temporal diagnostics");
        assert!(t.dynamically_controllable, "{t:?}");
        assert!(t.squeezed_contingencies.is_empty(), "{t:?}");
    }

    #[test]
    fn genuine_missed_deadline_still_squeezes_t6() {
        // Companion to the seed390 regression: a border that really
        // states an elapsed deadline (4 weeks) still binds, and a
        // 5-8 month grow-out (explicit unit from the constraint text)
        // genuinely misses it.
        let mut g: ProspectGraph = toml::from_str("id = \"g6t\"\ntitle = \"Grow out\"\n").expect("minimal graph");
        g.resource_borders.push(ResourceBorder {
            provisional: false,
            id: "schedule_weeks".to_string(),
            label: "Deployment deadline <= 4 weeks".to_string(),
            ceiling: 4.0,
            unit: "weeks".to_string(),
            hard_limit: true,
            stretch_ceiling: None,
        });
        g.temporal_links.push(TemporalLink {
            id: "grow_out_cycle_before_first_returned_seed_le".to_string(),
            source_event: "start".to_string(),
            target_event: "grow_out_cycle".to_string(),
            lower: 5.0,
            upper: 8.0,
            kind: LinkKind::Contingent,
        });
        g.scenarios.push(crate::models::ScenarioTest {
            id: "grow_out_cycle_before_first_returned_seed_lead_t".to_string(),
            module_id: None,
            stimulus: "Grow-out cycle before first returned seed lead time is 5-8 months".to_string(),
            context: "AtomicFacts constraint/veto".to_string(),
            expected_outcome: "Grow-out cycle before first returned seed lead time is 5-8 months".to_string(),
            is_veto_invariant: false,
        });
        let synth = synthesized_deadline_links(&g);
        assert!(synth.iter().any(|l| l.id == "deadline:schedule_weeks"), "{synth:?}");
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(!d.feasible, "{:?}", d.issues);
        let t = d.temporal.as_ref().expect("temporal diagnostics");
        assert!(!t.dynamically_controllable, "{t:?}");
        // The impossible window surfaces as a negative cycle (the
        // converted 150-240 day grow-out cannot fit the 28-day
        // deadline) and/or a squeezed contingency.
        assert!(
            t.negative_cycle.is_some()
                || t.squeezed_contingencies.iter().any(|s| s.link_id == "grow_out_cycle_before_first_returned_seed_le"),
            "temporal={t:?}"
        );
    }

    #[test]
    fn malformed_references_become_warnings_and_empty_graph_is_fine() {
        let mut g = graph();
        g.morphology_commitments
            .locked
            .insert("ghost".into(), "x".into());
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(d.model_warnings.iter().any(|w| w.contains("ghost")));

        let empty = ProspectGraph {
            modules: vec![],
            seams: vec![],
            resource_borders: vec![],
            morphology: None,
            morphology_commitments: MorphologyCommitments::default(),
            temporal_links: vec![],
            ..g
        };
        let d = WorkspaceSolver::new().analyze(&empty);
        assert!(d.feasible && d.is_healthy());
    }

    fn board_graph() -> ProspectGraph {
        let mut g = empty_astra_graph();
        g.temporal_links.clear();
        g.board_nodes = vec![
            BoardNode { id: "a".into(), kind: BoardNodeKind::Idea, state: BoardNodeState::Lead, text: "Alpha idea".into(), detail: String::new(), x: 0.0, y: 0.0, source_ref: None },
            BoardNode { id: "b".into(), kind: BoardNodeKind::Idea, state: BoardNodeState::Lead, text: "Beta idea".into(), detail: String::new(), x: 320.0, y: 0.0, source_ref: None },
            BoardNode { id: "c".into(), kind: BoardNodeKind::Check, state: BoardNodeState::Park, text: "Verify archives".into(), detail: String::new(), x: 640.0, y: 0.0, source_ref: None },
        ];
        g
    }

    fn relaxation_labels(d: &WorkspaceDiagnostics) -> Vec<String> {
        let mut labels: Vec<String> = d.preferred_relaxation.iter().map(|m| m.label.clone()).collect();
        for alt in &d.alternative_relaxations {
            labels.extend(alt.iter().map(|m| m.label.clone()));
        }
        labels
    }

    #[test]
    fn board_clash_between_active_ideas_is_infeasible_with_relaxations() {
        let mut g = board_graph();
        g.board_edges = vec![BoardEdge { a: "a".into(), b: "b".into(), kind: BoardEdgeKind::Clash }];
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(!d.feasible, "{:?}", d.issues);
        assert!(d.background_consistent);
        let descriptions = board_conflict_descriptions(&g);
        assert_eq!(descriptions, vec!["\u{201c}Alpha idea\u{201d} conflicts with \u{201c}Beta idea\u{201d}".to_string()]);
        let labels = relaxation_labels(&d);
        assert!(labels.iter().any(|l| l.contains("Alpha idea")), "{labels:?}");
        assert!(labels.iter().any(|l| l.contains("Beta idea")), "{labels:?}");
        assert!(d.issues.iter().any(|i| i.contains("conflicts with")), "{:?}", d.issues);
        // Parking one side dissolves the clash (preferences != impossibilities).
        g.board_nodes[1].state = BoardNodeState::Park;
        let d2 = WorkspaceSolver::new().analyze(&g);
        assert!(d2.feasible, "{:?}", d2.issues);
    }

    #[test]
    fn board_need_from_active_to_parked_is_infeasible_with_restore_relaxation() {
        let mut g = board_graph();
        g.board_edges = vec![BoardEdge { a: "a".into(), b: "c".into(), kind: BoardEdgeKind::Need }];
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(!d.feasible, "{:?}", d.issues);
        assert_eq!(
            board_conflict_descriptions(&g),
            vec!["\u{201c}Alpha idea\u{201d} requires set-aside/ruled-out item \u{201c}Verify archives\u{201d}".to_string()]
        );
        let labels = relaxation_labels(&d);
        assert!(labels.iter().any(|l| l == "Restore \u{201c}Verify archives\u{201d}"), "{labels:?}");
        assert!(labels.iter().any(|l| l == "Set aside \u{201c}Alpha idea\u{201d}"), "{labels:?}");
        // Restoring the required check resolves it.
        g.board_nodes[2].state = BoardNodeState::Open;
        assert!(WorkspaceSolver::new().analyze(&g).feasible);
    }

    #[test]
    fn board_park_without_unmet_need_stays_feasible() {
        let mut g = board_graph();
        g.board_nodes[0].state = BoardNodeState::Park;
        g.board_edges = vec![BoardEdge { a: "a".into(), b: "c".into(), kind: BoardEdgeKind::Link }];
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(d.feasible, "{:?}", d.issues);
        assert!(board_conflict_descriptions(&g).is_empty());
    }

    #[test]
    fn board_open_rule_is_active_for_clash() {
        let mut g = board_graph();
        g.board_nodes.push(BoardNode { id: "r".into(), kind: BoardNodeKind::Rule, state: BoardNodeState::Open, text: "No peanuts".into(), detail: String::new(), x: 0.0, y: 214.0, source_ref: None });
        g.board_edges = vec![BoardEdge { a: "a".into(), b: "r".into(), kind: BoardEdgeKind::Clash }];
        let d = WorkspaceSolver::new().analyze(&g);
        assert!(!d.feasible, "{:?}", d.issues);
    }
}
