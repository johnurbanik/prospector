//! Simonian Bordered Block-Diagonal Specification & Belief Graph.

use std::collections::{BTreeMap, BTreeSet};
use serde::{Deserialize, Serialize};

use crate::epistemic::{CredalInterval, ProbeResponse};
use crate::morphology::{ChoiceRef, ConsistencyLayer, MorphologicalField, MorphologyCommitments, NaryIncompatibility};
use crate::solvers::stnu::TemporalLink;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePhase {
    #[serde(alias = "envelope")]
    #[default]
    PossibilitySpace,
    CommitmentSpace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DoorKind {
    #[default]
    OneWay,
    TwoWay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    #[default]
    Unprobed,
    Tentative,
    Locked,
    DeferredToSpike,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionNode {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub door_kind: DoorKind,
    #[serde(default)]
    pub status: DecisionStatus,
    #[serde(default)]
    pub candidates: Vec<String>,
    pub selected: Option<String>,
    #[serde(default)]
    pub rationale: String,
    #[serde(default = "default_rank")]
    pub volatility_rank: u8,
    #[serde(default = "default_rank")]
    pub priority_rank: u8,
    pub veto_condition: Option<String>,
}

fn default_rank() -> u8 {
    1
}

/// IBIS + Toulmin + Pollock defeasible argument unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgumentNode {
    pub id: String,
    pub claim: String,
    #[serde(default)]
    pub grounds: Vec<String>,
    #[serde(default)]
    pub warrant: String,
    #[serde(default)]
    pub rebutters: Vec<String>,
    /// Rebutters / undercutters may be free text or the id of another `ArgumentNode` in the
    /// workspace (which then participates as a full argument with its own defeaters).
    #[serde(default)]
    pub undercutters: Vec<String>,
    /// Morphological choices this argument justifies: choosing them requires the argument to be
    /// accepted (IN under grounded semantics).
    #[serde(default)]
    pub supports: Vec<ChoiceRef>,
}

/// Nearly decomposable Simonian sub-assembly encapsulating related decisions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Module {
    pub id: String,
    pub name: String,
    pub purpose: String,
    #[serde(default)]
    pub aggregate_summary: String,
    #[serde(default)]
    pub phase: WorkspacePhase,
    #[serde(default)]
    pub decisions: Vec<DecisionNode>,
    #[serde(default)]
    pub arguments: Vec<ArgumentNode>,
    #[serde(default)]
    pub resource_draws: BTreeMap<String, CredalInterval>,
    /// Lineage of a combined archetype: canonical labels of the parent
    /// ideas this module was merged from (`Idea A + Idea B -> Merged`).
    /// Empty for ordinary (unmerged) modules. Parents stay in the graph
    /// as revisitable fallbacks; combining never excludes them.
    #[serde(default)]
    pub parent_ideas: Vec<String>,
}

/// Sparse off-diagonal coupling or Goldratt tension cloud between two Modules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seam {
    pub id: String,
    pub source_module_id: String,
    pub target_module_id: String,
    pub interface_contract: String,
    #[serde(default = "default_coupling")]
    pub coupling_strength: String,
    pub unresolved_tension: Option<String>,
}

fn default_coupling() -> String {
    "weak".to_string()
}

/// Global resource conservation budget coupling across all modules (Simon 1962 p. 475).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceBorder {
    pub id: String,
    pub label: String,
    pub ceiling: f64,
    pub unit: String,
    #[serde(default = "default_true")]
    pub hard_limit: bool,
    pub stretch_ceiling: Option<f64>,
    /// True while this ceiling is an unconfirmed seed/LLM guess (Turn-0);
    /// cleared once a user turn confirms/updates the border.
    #[serde(default)]
    pub provisional: bool,
}

fn default_true() -> bool {
    true
}

/// Kruchten (+1) / ClarifyGPT concrete boundary scenario ("unit test for the plan").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioTest {
    pub id: String,
    pub module_id: Option<String>,
    #[serde(alias = "description")]
    pub stimulus: String,
    #[serde(default)]
    pub context: String,
    pub expected_outcome: String,
    #[serde(default)]
    pub is_veto_invariant: bool,
}

/// One step of an explicitly ordered multi-step check sequence
/// ("Permute matched junctions first, then shuffle the history within
/// each colony. I mean both, in order.").
///
/// Ordered checks are a *list*, never a single-choice morphological
/// dimension: storing step 1 must never cross out step 2. `requires_options`
/// are the morphology choices a step needs in order to be performable
/// (typically data/assay choices, e.g. history-bearing archived records);
/// `incompatible_options` are choices a step cannot run on (e.g. a static
/// snapshot has no time axis to shuffle). The unified solver enforces both
/// (see `workspace_solver::compile_workspace`), including the automatic
/// time-shuffle vs static-snapshot rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedCheck {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub rationale: String,
    #[serde(default)]
    pub requires_options: Vec<ChoiceRef>,
    #[serde(default)]
    pub incompatible_options: Vec<ChoiceRef>,
}

impl OrderedCheck {
    /// All text naming this step: its label, rationale and required options.
    pub fn haystack(&self) -> String {
        let mut parts = vec![self.label.clone(), self.rationale.clone()];
        parts.extend(self.requires_options.iter().map(|r| r.option.clone()));
        parts.join(" ")
    }

    /// True when this step shuffles/permutates a *temporal* axis
    /// (time / history), so it cannot run on a static snapshot.
    pub fn involves_time_shuffle(&self) -> bool {
        text_involves_time_shuffle(&self.haystack())
    }
}

/// True when `text` describes shuffling/permating a temporal axis
/// ("shuffle time within each colony", "permute the history", ...).
/// A plain "permute matched junctions" (spatial joins, no time axis)
/// is deliberately *not* a time shuffle.
pub(crate) fn text_involves_time_shuffle(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let shuffles = ["shuffle", "permute", "permutate", "randomise", "randomize"]
        .iter()
        .any(|k| lower.contains(k));
    let temporal = ["time", "temporal", "history", "historical"]
        .iter()
        .any(|k| lower.contains(k));
    shuffles && temporal
}

/// True when `text` names a static, single-moment data option
/// ("snapshot graph search", "static snapshot", ...): a time-shuffle
/// check has nothing to shuffle in such data.
pub(crate) fn option_is_static_snapshot(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("snapshot") {
        return true;
    }
    lower.contains("static")
        && ["graph", "observation", "network", "image", "record", "data"]
            .iter()
            .any(|k| lower.contains(k))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProspectGraph {
    pub id: String,
    pub title: String,
    #[serde(default = "default_domain")]
    pub domain_id: String,
    #[serde(default)]
    pub vision_statement: String,
    #[serde(default)]
    pub non_goals: Vec<String>,
    #[serde(default)]
    pub phase: WorkspacePhase,
    #[serde(default)]
    pub modules: Vec<Module>,
    #[serde(default)]
    pub seams: Vec<Seam>,
    #[serde(default)]
    pub resource_borders: Vec<ResourceBorder>,
    pub morphology: Option<MorphologicalField>,
    /// Locks, n-ary nogoods and per-option border costs layered on `morphology`.
    #[serde(default)]
    pub morphology_commitments: MorphologyCommitments,
    #[serde(default)]
    pub temporal_links: Vec<TemporalLink>,
    #[serde(default)]
    pub scenarios: Vec<ScenarioTest>,
    #[serde(default)]
    pub probe_history: Vec<ProbeResponse>,
    /// Explicitly ordered multi-step checks ("both, in order"). Sequence
    /// order is significant and preserved end-to-end (diff application,
    /// solver enforcement, compiler rendering as `1. ... / 2. ...`).
    #[serde(default)]
    pub ordered_checks: Vec<OrderedCheck>,
    /// Ids of provisional borders the user explicitly declined
    /// ("who set $500 and 30 days? Those are not my limits"). Declined
    /// borders are removed from `resource_borders` and never re-added
    /// or re-probed as provisional guesses again, unless the user later
    /// explicitly states a positive new cap for that border.
    #[serde(default)]
    pub declined_border_ids: BTreeSet<String>,
}

fn default_domain() -> String {
    "general".to_string()
}

impl ProspectGraph {
    /// The single option required on each dimension across all ordered
    /// checks, when every check that constrains that dimension agrees on
    /// one option. Dimensions where two ordered steps require *different*
    /// options (the classic single-choice "control" dimension modelling
    /// "both, in order") are deliberately absent: forcing either value
    /// would cross out the other step, which is exactly the bug ordered
    /// checks exist to fix. The sequence itself carries those steps.
    /// Dimensions on which the ordered checks collectively require two
    /// or more *different* options. A single-choice lock on such a
    /// dimension would cross out every step but one, so locks there are
    /// superseded by the ordered sequence itself (Task-1 P1-1).
    pub fn ordered_multi_option_dimensions(&self) -> BTreeSet<String> {
        let mut by_dim: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for check in &self.ordered_checks {
            for req in &check.requires_options {
                by_dim
                    .entry(req.dimension.clone())
                    .or_default()
                    .insert(req.option.clone());
            }
        }
        by_dim
            .into_iter()
            .filter_map(|(dim, opts)| (opts.len() >= 2).then_some(dim))
            .collect()
    }

    pub fn ordered_requires_singletons(&self) -> BTreeMap<String, String> {
        let mut by_dim: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for check in &self.ordered_checks {
            for req in &check.requires_options {
                by_dim
                    .entry(req.dimension.clone())
                    .or_default()
                    .insert(req.option.clone());
            }
        }
        by_dim
            .into_iter()
            .filter_map(|(dim, opts)| {
                if opts.len() == 1 {
                    opts.into_iter().next().map(|o| (dim, o))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Singleton n-ary nogoods expressing every ordered-check exclusion
    /// over the live morphology field: explicit `incompatible_options`,
    /// the automatic time-shuffle vs static-snapshot rule, and every
    /// non-required option on a singleton-required dimension. Used so
    /// pure-morphology counts/rankings (compilers, solver survival counts)
    /// agree with the unified store, which enforces the same rules as
    /// named `Exclude`/`Assign` constraints.
    pub fn ordered_check_nogoods(&self) -> Vec<NaryIncompatibility> {
        let mut out: Vec<NaryIncompatibility> = Vec::new();
        let push = |out: &mut Vec<NaryIncompatibility>, dimension: String, option: String, reason: String| {
            let ng = NaryIncompatibility {
                options: vec![ChoiceRef { dimension, option }],
                layer: ConsistencyLayer::Empirical,
                reason,
            };
            if !out.contains(&ng) {
                out.push(ng);
            }
        };
        for (idx, check) in self.ordered_checks.iter().enumerate() {
            let step = idx + 1;
            for inc in &check.incompatible_options {
                push(
                    &mut out,
                    inc.dimension.clone(),
                    inc.option.clone(),
                    format!(
                        "Ordered check {step} '{}' is incompatible with {}={}",
                        check.label, inc.dimension, inc.option
                    ),
                );
            }
            if check.involves_time_shuffle()
                && let Some(field) = &self.morphology
            {
                for dim in &field.dimensions {
                    for opt in &dim.options {
                        if option_is_static_snapshot(opt) {
                            push(
                                &mut out,
                                dim.id.clone(),
                                opt.clone(),
                                format!(
                                    "Ordered check {step} '{}' shuffles time/history and cannot run on static snapshot option {}={}",
                                    check.label, dim.id, opt
                                ),
                            );
                        }
                    }
                }
            }
        }
        if let Some(field) = &self.morphology {
            for (dim_id, required) in self.ordered_requires_singletons() {
                let Some(dim) = field.dimensions.iter().find(|d| d.id == dim_id) else { continue };
                for opt in &dim.options {
                    if opt != &required {
                        push(
                            &mut out,
                            dim_id.clone(),
                            opt.clone(),
                            format!("Ordered checks require {dim_id}={required}"),
                        );
                    }
                }
            }
        }
        out
    }

    /// Deterministic interval envelope check across global resource borders.
    pub fn check_resource_borders(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for border in &self.resource_borders {
            let mut low_sum = 0.0;
            let mut high_sum = 0.0;
            for module in &self.modules {
                if let Some(draw) = module.resource_draws.get(&border.id) {
                    low_sum += draw.lower;
                    high_sum += draw.upper;
                }
            }
            if low_sum > border.ceiling {
                warnings.push(format!(
                    "HARD OVERRUN on '{}': minimum sum {:.2} {} exceeds ceiling {:.2} {}.",
                    border.label, low_sum, border.unit, border.ceiling, border.unit
                ));
            } else if high_sum > border.ceiling {
                warnings.push(format!(
                    "TAIL RISK on '{}': upper envelope {:.2} {} exceeds ceiling {:.2} {} (min={:.2}).",
                    border.label, high_sum, border.unit, border.ceiling, border.unit, low_sum
                ));
            }
        }
        warnings
    }
}
