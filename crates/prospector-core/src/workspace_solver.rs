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
//!
//! Relaxable constraints are ordered most-important-first:
//! hard caps > empirical rules > temporal requirements > locks > justifications > elastic caps.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::models::{DecisionStatus, ProspectGraph};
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
            let state = if border_invalid {
                BorderState::Undetermined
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
            match state {
                BorderState::Overrun => issues.push(format!(
                    "Border '{}' overrun: cheapest feasible configuration needs {:.2} {} > {:.2} (effective ceiling).",
                    b.label,
                    optimum.as_ref().map_or(0.0, |o| o.min_lower),
                    b.unit,
                    effective_ceiling
                )),
                BorderState::Stretch => issues.push(format!(
                    "Border '{}' exceeds its preferred ceiling ({:.2} {}) but fits within its stretch ceiling ({:.2} {}).",
                    b.label, b.ceiling, b.unit, effective_ceiling, b.unit
                )),
                BorderState::TailRisk => issues.push(format!(
                    "Border '{}' tail risk: no feasible configuration fits at its upper envelope (minimum upper {:.2} {} exceeds ceiling {:.2}).",
                    b.label,
                    min_upper.unwrap_or_else(|| optimum.as_ref().map_or(0.0, |o| o.upper_at_min)),
                    b.unit,
                    effective_ceiling
                )),
                _ => {}
            }
            resource_borders.push(BorderStatus {
                id: b.id.clone(),
                label: b.label.clone(),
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
            });
        }

        // Morphology survival (cross-domain brave/cautious).
        let morphology = graph.morphology.as_ref().map(|field| {
            let nogoods = &graph.morphology_commitments.nogoods;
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
            match check_dynamic_controllability(&graph.temporal_links) {
                Ok(r) => {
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

fn cap_id(border: &str) -> String {
    format!("cap:{border}")
}

/// Compile a graph into the unified Kernel-1 store. Malformed references become warnings.
pub fn compile_workspace(graph: &ProspectGraph) -> CompiledWorkspace {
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

    // Locks: explicit commitments + locked decisions whose id names a dimension.
    let mut locks: BTreeMap<String, String> = commitments.locked.clone();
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
                robust: false,
            },
        ) {
            tiers[if b.hard_limit { t_caps } else { t_elastic }].push(id);
        }
    }

    // Temporal difference constraints (plain STN consistency; DC is checked by Kernel 3).
    for l in &graph.temporal_links {
        if !l.lower.is_finite() || !l.upper.is_finite() {
            warnings.push(format!(
                "Temporal link '{}' has non-finite bounds [{}, {}]; rejected.",
                l.id, l.lower, l.upper
            ));
            continue;
        }
        if let Some(id) = add(
            &mut store,
            &mut warnings,
            format!("time:{}", l.id),
            format!(
                "{} -> {} in [{}, {}] ({:?})",
                l.source_event, l.target_event, l.lower, l.upper, l.kind
            ),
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

    CompiledWorkspace {
        store,
        hard,
        soft: tiers.into_iter().flatten().collect(),
        warnings,
    }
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
            let _ = writeln!(
                out,
                "- {} [{:?}]: cheapest feasible {min} (upper {up}, robust min upper {robust}) vs effective ceiling {:.2} {} (fixed module draws {:.2}..{:.2})",
                b.label, b.state, effective, b.unit, b.fixed_lower, b.fixed_upper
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
            let _ = writeln!(
                out,
                "  squeezed '{}': declared [{}, {}] but only [{}, {}] tolerated",
                s.link_id, s.declared.0, s.declared.1, s.allowed.0, s.allowed.1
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
    use crate::models::{ArgumentNode, Module, ResourceBorder, Seam, WorkspacePhase};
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
            )]),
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
            probe_history: vec![],
        }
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
        assert_eq!(bom.state, BorderState::TailRisk);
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
}
