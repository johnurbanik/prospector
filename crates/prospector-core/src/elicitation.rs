//! Phase 2.1 elicitation session state & protocol.
//!
//! Deterministic (zero-network) spine between the subscription LLM bridge and
//! the unified Rust solver core:
//!
//! - [`build_turn0_prompt`] — compact Turn-0 *possibility enumeration* prompt
//!   grounded in a domain pack (seed dimensions, default borders).
//! - [`build_turn_prompt`] — Turn-t *solver-grounded probe synthesis* prompt
//!   injecting QuickXplain conflicts, border tail risks, STNU wait/squeeze
//!   alerts, open argument challenges and surviving morphological sets.
//! - [`apply_diff`] / [`apply_graph_diff`] — clean, deduplicating application
//!   of structured LLM graph-diff updates to a [`ProspectGraph`].
//! - [`synthesize_probes`] + [`score_probes`] + [`select_next_probe`] —
//!   deterministic candidate probes in the five typed epistemic moves,
//!   ranked with the `solvers::eig` BED-LLM kernel (Plan-Decision EIG) and
//!   stopped by ClarifyGPT/MINT behavioral-divergence checks.
//!
//! This module uses only `serde` — JSON parsing lives in the CLI bridge
//! (`serde_json` there), keeping `prospector-core` minimal pure Rust.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::brain::{MemoryChip, MemoryEntry, chips_from_entries, format_chips_for_turn0, format_priors_for_turn0};
use crate::domains::DomainPack;
use crate::epistemic::{ExpandedChoice, ProbeResponse, RelativeOddsBand};
use crate::models::{
    ArgumentNode, DecisionStatus, Module, ProspectGraph, ResourceBorder, ScenarioTest, Seam,
    WorkspacePhase,
};
use crate::morphology::{
    ChoiceRef, ConsistencyLayer, CrossConsistencyRule, MorphologicalDimension, MorphologicalField,
    NaryIncompatibility, OptionCost,
};
use crate::solvers::eig::{
    CandidateQuestion, ElicitationConfig, Hypothesis, Observation, StoppingDecision,
    behavioral_divergence, plan_next_probe, posterior_weights,
};
use crate::solvers::quickxplain::ConflictMember;
use crate::solvers::stnu::TemporalLink;
use crate::workspace_solver::{BorderState, BorderStatus, WorkspaceDiagnostics, WorkspaceSolver};

/// Minimum Plan-Decision EIG (bits) for a probe to be worth asking.
pub const MIN_PLAN_EIG_BITS: f64 = 1e-6;

/// Default number of orthogonal probes bundled into one turn (Phase 2.1b:
/// matches `/grill-me`'s per-turn question bandwidth while staying
/// structured and non-redundant). Overridable via `--bundle <n>`.
pub const DEFAULT_PROBE_BUNDLE_SIZE: usize = 3;

fn default_bundle_size() -> usize { DEFAULT_PROBE_BUNDLE_SIZE }

// ---------------------------------------------------------------------------
// Typed epistemic moves & probe cards
// ---------------------------------------------------------------------------

/// The five typed epistemic moves from `docs/ELICITATION_DESIGN.md` §2.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElicitationMoveKind {
    /// Bisects surviving morphological space / resolves a 1-way door.
    #[serde(alias = "SpaceSplitter")]
    SpaceSplitter,
    /// Surfaces an unspoken Toulmin warrant / Pollock undercutter.
    #[serde(alias = "HiddenWarrant")]
    HiddenWarrant,
    /// Contrasts two options with all five expanded-choice exits.
    #[serde(alias = "ExpandedTradeoff")]
    ExpandedTradeoff,
    /// Presents a QuickXplain minimal conflict: which assumption bends?
    #[serde(alias = "TensionCloud")]
    TensionCloud,
    /// Concrete Kruchten +1 boundary case where surviving plans diverge.
    #[serde(alias = "BoundaryScenario")]
    BoundaryScenario,
}

impl ElicitationMoveKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::SpaceSplitter => "space_splitter",
            Self::HiddenWarrant => "hidden_warrant",
            Self::ExpandedTradeoff => "expanded_tradeoff",
            Self::TensionCloud => "tension_cloud",
            Self::BoundaryScenario => "boundary_scenario",
        }
    }
}

/// One first-class expanded-choice exit on a [`ProbeCard`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeOption {
    pub choice: ExpandedChoice,
    pub label: String,
}

/// The five first-class expanded choices (`Mind the Gap`) for options A/B.
pub fn expanded_choice_options(option_a: &str, option_b: &str) -> Vec<ProbeOption> {
    vec![
        ProbeOption { choice: ExpandedChoice::PreferA, label: option_a.to_string() },
        ProbeOption { choice: ExpandedChoice::PreferB, label: option_b.to_string() },
        ProbeOption { choice: ExpandedChoice::RoughlyEqual, label: "Roughly equal — both acceptable".to_string() },
        ProbeOption { choice: ExpandedChoice::DependsOn, label: "Depends on context (name the missing context)".to_string() },
        ProbeOption { choice: ExpandedChoice::DeferToSpike, label: "Defer to spike — I genuinely don't know yet".to_string() },
    ]
}

/// A single high-value question card: typed move, VoI provenance rationale,
/// concrete A/B options plus the five expanded-choice exits, and solver
/// evidence. `predicted_answers` (hypothesis id -> answer token) is the
/// deterministic answer model used to score this card with `solvers::eig`;
/// it is filled by probe synthesis and may also be supplied by an LLM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeCard {
    pub id: String,
    #[serde(alias = "type", alias = "move_kind")]
    pub kind: ElicitationMoveKind,
    #[serde(alias = "prompt", alias = "text")]
    pub question: String,
    /// One-line VoI provenance pill, e.g. "Splits 12 surviving designs in half".
    #[serde(default)]
    pub rationale: String,
    #[serde(default = "default_option_a")]
    pub option_a_label: String,
    #[serde(default = "default_option_b")]
    pub option_b_label: String,
    #[serde(default)]
    pub expanded_options: Vec<ProbeOption>,
    #[serde(default)]
    pub target_ids: Vec<String>,
    #[serde(default)]
    pub target_dimension: Option<String>,
    #[serde(default = "default_cost")]
    pub cognitive_cost: f64,
    #[serde(default)]
    pub solver_evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eig_bits: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_eig_bits: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eig_per_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub predicted_answers: BTreeMap<String, String>,
}

fn default_option_a() -> String { "Option A".to_string() }
fn default_option_b() -> String { "Option B".to_string() }
fn default_cost() -> f64 { 1.0 }

impl ProbeCard {
    /// Fill expanded-choice options if absent and normalise cost.
    pub fn sanitize(&mut self) {
        if self.expanded_options.is_empty() {
            let a = if self.option_a_label.trim().is_empty() { default_option_a() } else { self.option_a_label.clone() };
            let b = if self.option_b_label.trim().is_empty() { default_option_b() } else { self.option_b_label.clone() };
            self.option_a_label = a.clone();
            self.option_b_label = b.clone();
            self.expanded_options = expanded_choice_options(&a, &b);
        }
        if !self.cognitive_cost.is_finite() || self.cognitive_cost <= 0.0 {
            self.cognitive_cost = 1.0;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn base_probe(id: String, kind: ElicitationMoveKind, question: String, rationale: String, a: &str, b: &str, targets: Vec<String>, dim: Option<String>, cost: f64, evidence: Vec<String>, predicted: BTreeMap<String, String>) -> ProbeCard {
    ProbeCard {
        id, kind, question, rationale,
        option_a_label: a.to_string(), option_b_label: b.to_string(),
        expanded_options: expanded_choice_options(a, b),
        target_ids: targets, target_dimension: dim, cognitive_cost: cost,
        solver_evidence: evidence, eig_bits: None, plan_eig_bits: None, eig_per_cost: None,
        predicted_answers: predicted,
    }
}

/// Lowercase snake-case slug for ids; non-alphanumerics become `_`.
pub fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut last_underscore = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() { "item".to_string() } else { trimmed.to_string() }
}

fn one_line(s: &str) -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") }

fn truncate(s: &str, max: usize) -> String {
    let flat = one_line(s);
    if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

// ---------------------------------------------------------------------------
// Structured LLM graph-diff
// ---------------------------------------------------------------------------

/// An argument to add (or replace, by id) inside a named module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgumentAddition {
    pub module_id: String,
    pub argument: ArgumentNode,
}

/// Structured diff an LLM returns to update a [`ProspectGraph`].
/// Every field defaults, so partial JSON (and the 1-step repair fallback
/// `{}`) is a valid no-op diff. Application is via [`apply_diff`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct GraphDiff {
    #[serde(default)] pub title: Option<String>,
    #[serde(default)] pub vision_statement: Option<String>,
    #[serde(default)] pub non_goals_add: Vec<String>,
    #[serde(default)] pub dimensions_add: Vec<MorphologicalDimension>,
    #[serde(default)] pub incompatibilities_add: Vec<CrossConsistencyRule>,
    #[serde(default)] pub nogoods_add: Vec<NaryIncompatibility>,
    #[serde(default)] pub option_costs_add: Vec<OptionCost>,
    #[serde(default)] pub locked_add: BTreeMap<String, String>,
    /// Upserted by border id (adds new borders, updates ceilings of known ones).
    #[serde(default)] pub borders_add: Vec<ResourceBorder>,
    #[serde(default)] pub borders_update: Vec<ResourceBorder>,
    #[serde(default)] pub modules_add: Vec<Module>,
    #[serde(default)] pub arguments_add: Vec<ArgumentAddition>,
    #[serde(default)] pub seams_add: Vec<Seam>,
    #[serde(default)] pub scenarios_add: Vec<ScenarioTest>,
    #[serde(default)] pub temporal_links_add: Vec<TemporalLink>,
    #[serde(default)] pub hypotheses_add: Vec<Hypothesis>,
    #[serde(default)] pub hypotheses_replace: Option<Vec<Hypothesis>>,
    /// Candidate probes proposed by the LLM (scored alongside deterministic ones).
    #[serde(default)] pub probes: Vec<ProbeCard>,
    #[serde(default)] pub notes: Vec<String>,
}

/// Deterministic cleanup of a raw LLM diff before application: trim/dedupe
/// options, swap reversed cost bounds, drop non-finite costs, fill probe
/// expanded-choice options, and give unnamed probes stable ids.
pub fn sanitize_diff(diff: &mut GraphDiff) {
    for d in &mut diff.dimensions_add {
        let mut seen = BTreeSet::new();
        d.options.retain(|o| { let t = o.trim(); !t.is_empty() && seen.insert(t.to_string()) });
        for o in &mut d.options { *o = o.trim().to_string(); }
        d.id = d.id.trim().to_string();
        if d.label.trim().is_empty() { d.label = d.id.clone(); }
    }
    diff.dimensions_add.retain(|d| !d.id.is_empty() && !d.options.is_empty());
    diff.option_costs_add.retain_mut(|c| {
        if !c.lower.is_finite() || !c.upper.is_finite() { return false; }
        if c.lower > c.upper { std::mem::swap(&mut c.lower, &mut c.upper); }
        true
    });
    diff.borders_add.retain(|b| b.ceiling.is_finite() && b.ceiling > 0.0 && !b.id.trim().is_empty());
    diff.borders_update.retain(|b| b.ceiling.is_finite() && b.ceiling > 0.0 && !b.id.trim().is_empty());
    for probe in &mut diff.probes {
        probe.sanitize();
        if probe.id.trim().is_empty() { probe.id = format!("llm-{}-{}", probe.kind.slug(), slugify(&probe.question)); }
    }
    let fix_hyp = |h: &mut Hypothesis| { if !h.prior.is_finite() || h.prior <= 0.0 { h.prior = 1.0; } };
    for h in &mut diff.hypotheses_add { fix_hyp(h); }
    if let Some(list) = &mut diff.hypotheses_replace { for h in list { fix_hyp(h); } }
}

// ---------------------------------------------------------------------------
// Session state
// ---------------------------------------------------------------------------

/// One recorded elicitation turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionTurn {
    pub turn: usize,
    /// Free-text user answer this turn (empty for the Turn-0 enumeration).
    #[serde(default)] pub user_answer: String,
    #[serde(default)] pub probe_id: Option<String>,
    /// All probe ids asked this turn, including bundled orthogonal probes
    /// beyond the primary `probe_id` (Phase 2.1b bundling).
    #[serde(default)] pub probe_ids: Vec<String>,
    #[serde(default)] pub probe_kind: Option<ElicitationMoveKind>,
    /// Normalised answer token fed to the `eig` posterior filter, if derivable.
    #[serde(default)] pub observation_answer: Option<String>,
    #[serde(default)] pub diff_summary: Vec<String>,
    #[serde(default)] pub diagnostics_summary: Vec<String>,
    #[serde(default)] pub recommended_probe_id: Option<String>,
}

/// Full headless elicitation session: graph + hypothesis particle set +
/// turn history + latest solver diagnostics. Serialises to a single
/// `state.json` the CLI (`session init|step|finalize`) round-trips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElicitationSessionState {
    pub graph: ProspectGraph,
    #[serde(default)] pub hypotheses: Vec<Hypothesis>,
    #[serde(default)] pub turn_history: Vec<SessionTurn>,
    #[serde(default)] pub diagnostics: Option<WorkspaceDiagnostics>,
    #[serde(default)] pub domain_pack: Option<DomainPack>,
    #[serde(default)] pub goal: String,
    #[serde(default)] pub provider: String,
    #[serde(default)] pub model: Option<String>,
    /// OpenAI-compatible base URL when provider=openai-compat (persisted so
    /// `session step` inherits it; api keys are never persisted).
    #[serde(default)] pub base_url: Option<String>,
    #[serde(default)] pub pending_probe: Option<ProbeCard>,
    /// Orthogonal probes bundled with `pending_probe` for this turn
    /// (pending probe first). Empty when nothing is pending.
    #[serde(default)] pub pending_probe_bundle: Vec<ProbeCard>,
    /// How many orthogonal probes to bundle per turn (default 3).
    #[serde(default = "default_bundle_size")]
    pub probe_bundle_size: usize,
    /// LLM-proposed candidate probes awaiting scoring (merged with deterministic synthesis).
    #[serde(default)] pub candidate_probes: Vec<ProbeCard>,
    #[serde(default)] pub stopped: bool,
    /// Scenario ids the user themselves stated/confirmed in a Turn-t
    /// answer. Confirmed veto scenarios are never re-queued as Tier-0
    /// probes asking the user to re-confirm their own words.
    #[serde(default)] pub confirmed_scenario_ids: Vec<String>,
    #[serde(default)] pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub divergence: Option<f64>,
    /// Personal Brain priors active for THIS session as visible chips.
    /// Seeded from the ancestor-resolved Brain scope at Turn 0; ignoring
    /// a chip removes it here only (session-only, Brain untouched).
    #[serde(default)] pub active_memory_chips: Vec<MemoryChip>,
    /// Memory ids the user ignored for this session (never persisted
    /// back to the Brain; the entries stay active on disk).
    #[serde(default)] pub ignored_memory_ids: Vec<String>,
    /// Brain scope these chips were resolved from, when seeded.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub brain_scope: Option<String>,
}

impl ElicitationSessionState {
    pub fn new(graph: ProspectGraph, goal: impl Into<String>) -> Self {
        Self {
            graph, hypotheses: Vec::new(), turn_history: Vec::new(), diagnostics: None,
            domain_pack: None, goal: goal.into(), provider: String::new(), model: None, base_url: None,
            pending_probe: None, pending_probe_bundle: Vec::new(), probe_bundle_size: DEFAULT_PROBE_BUNDLE_SIZE, candidate_probes: Vec::new(), stopped: false, confirmed_scenario_ids: Vec::new(), stop_reason: None, divergence: None, active_memory_chips: Vec::new(), ignored_memory_ids: Vec::new(), brain_scope: None,
        }
    }

    /// Seed visible Memory Chips from ancestor-resolved Brain entries
    /// (active only; previously ignored ids stay excluded).
    pub fn seed_memory_priors(&mut self, entries: &[MemoryEntry]) {
        let ignored: BTreeSet<&str> = self.ignored_memory_ids.iter().map(|s| s.as_str()).collect();
        self.active_memory_chips = chips_from_entries(entries).into_iter().filter(|c| !ignored.contains(c.memory_id.as_str())).collect();
    }

    /// Seed visible Memory Chips directly (already-built chips).
    pub fn seed_memory_chips(&mut self, chips: Vec<MemoryChip>) {
        let ignored: BTreeSet<&str> = self.ignored_memory_ids.iter().map(|s| s.as_str()).collect();
        self.active_memory_chips = chips.into_iter().filter(|c| !ignored.contains(c.memory_id.as_str())).collect();
    }

    /// Ignore one chip for THIS session only. Returns true when a chip
    /// was active. Never touches the on-disk Brain.
    pub fn ignore_memory_chip(&mut self, memory_id: &str) -> bool {
        let was_active = self.active_memory_chips.iter().any(|c| c.memory_id == memory_id);
        if was_active {
            self.active_memory_chips.retain(|c| c.memory_id != memory_id);
            if !self.ignored_memory_ids.iter().any(|id| id == memory_id) {
                self.ignored_memory_ids.push(memory_id.to_string());
            }
        }
        was_active
    }

    /// Alias for [`Self::ignore_memory_chip`].
    pub fn ignore_memory(&mut self, memory_id: &str) -> bool { self.ignore_memory_chip(memory_id) }

    /// Chips currently in effect (active and not ignored this session).
    pub fn visible_memory_chips(&self) -> Vec<MemoryChip> {
        self.active_memory_chips.iter().filter(|c| !self.ignored_memory_ids.contains(&c.memory_id)).cloned().collect()
    }

    /// Observations for the `eig` filter derived from recorded turns.
    pub fn observations(&self) -> Vec<Observation> {
        self.turn_history.iter().filter_map(|t| {
            Some(Observation { question_id: t.probe_id.clone()?, answer: t.observation_answer.clone()? })
        }).collect()
    }
}

/// Outcome of one `select_next_probe` / `refresh_session` pass.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeSelection {
    pub probe: Option<ProbeCard>,
    /// Orthogonal probes bundled with `probe` for this turn (up to the
    /// session bundle size, default 3); `probe` is first when present.
    pub probe_bundle: Vec<ProbeCard>,
    pub ranked: Vec<ProbeCard>,
    pub stopped: bool,
    pub stop_reason: String,
    pub divergence: f64,
    pub plan_mass: BTreeMap<String, f64>,
}

// ---------------------------------------------------------------------------
// Diff application
// ---------------------------------------------------------------------------

fn dim_exists(graph: &ProspectGraph, dim: &str, opt: &str) -> bool {
    graph.morphology.as_ref().is_some_and(|f| f.dimensions.iter().any(|d| d.id == dim && d.options.iter().any(|o| o == opt)))
}

fn scenario_tokens(text: &str) -> BTreeSet<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(str::to_string)
        .collect()
}

fn scenario_norm_text(text: &str) -> String {
    text.to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Duplicate-scenario detection (P1-4): same normalized stimulus/outcome
/// text (substring match) or token-set Jaccard >= 0.6 over
/// stimulus+expected_outcome. Catches an LLM re-emitting the same veto
/// under a fresh id on a later turn.
fn scenarios_duplicate(a: &ScenarioTest, b: &ScenarioTest) -> bool {
    let stim = |s: &ScenarioTest| scenario_norm_text(&s.stimulus);
    let outc = |s: &ScenarioTest| scenario_norm_text(&s.expected_outcome);
    let (sa, sb) = (stim(a), stim(b));
    if sa.len() >= 8 && sb.len() >= 8 && (sb.contains(&sa) || sa.contains(&sb)) { return true; }
    let (oa, ob) = (outc(a), outc(b));
    if oa.len() >= 8 && ob.len() >= 8 && (ob.contains(&oa) || oa.contains(&ob)) { return true; }
    let ta: BTreeSet<String> = scenario_tokens(&a.stimulus).union(&scenario_tokens(&a.expected_outcome)).cloned().collect();
    let tb: BTreeSet<String> = scenario_tokens(&b.stimulus).union(&scenario_tokens(&b.expected_outcome)).cloned().collect();
    if ta.is_empty() || tb.is_empty() { return false; }
    let inter = ta.intersection(&tb).count() as f64;
    let union = ta.union(&tb).count() as f64;
    union > 0.0 && inter / union >= 0.6
}

fn find_duplicate_scenario<'a>(existing: &'a [ScenarioTest], cand: &ScenarioTest) -> Option<&'a ScenarioTest> {
    existing.iter().find(|s| s.id != cand.id && scenarios_duplicate(s, cand))
}

fn scenario_confirmed(state: &ElicitationSessionState, scenario_id: &str) -> bool {
    state.confirmed_scenario_ids.iter().any(|id| id == scenario_id)
}

/// STNU-flavoured probe detection (id or prose mentions STNU / WAIT gate /
/// contingent lead). Such probes are gated on graphs that actually have
/// temporal links.
fn is_stnu_probe(probe: &ProbeCard) -> bool {
    let hay = format!("{} {} {} {} {}", probe.id, probe.question, probe.rationale, probe.option_a_label, probe.option_b_label).to_ascii_lowercase();
    probe.id.to_ascii_lowercase().contains("stnu")
        || hay.contains("stnu")
        || hay.contains("wait gate")
}

/// Apply a (sanitised) graph diff cleanly: upsert/merge by id everywhere,
/// skip references to unknown dimensions/options/modules with a recorded
/// note instead of corrupting the graph. Returns human-readable op summary.
pub fn apply_graph_diff(graph: &mut ProspectGraph, raw: &GraphDiff) -> Vec<String> {
    apply_graph_diff_inner(graph, raw, true)
}

fn apply_graph_diff_inner(graph: &mut ProspectGraph, raw: &GraphDiff, turn0: bool) -> Vec<String> {
    let mut diff = raw.clone();
    sanitize_diff(&mut diff);
    let mut summary: Vec<String> = Vec::new();
    // Turn-t diffs must never overwrite an established (Turn-0) title.
    if turn0 && let Some(t) = &diff.title && !t.trim().is_empty() { graph.title = t.trim().to_string(); summary.push(format!("title := {}", graph.title)); }
    if let Some(v) = &diff.vision_statement && !v.trim().is_empty() { graph.vision_statement = v.trim().to_string(); summary.push("vision_statement updated".to_string()); }
    for ng in &diff.non_goals_add {
        let ng = ng.trim().to_string();
        if !ng.is_empty() && !graph.non_goals.contains(&ng) { graph.non_goals.push(ng.clone()); summary.push(format!("non_goal+ {ng}")); }
    }
    // Morphology dimensions: merge options into existing dimensions.
    if !diff.dimensions_add.is_empty() && graph.morphology.is_none() {
        graph.morphology = Some(MorphologicalField::default());
    }
    for d in &diff.dimensions_add {
        let field = graph.morphology.as_mut().expect("morphology just ensured");
        if let Some(existing) = field.dimensions.iter_mut().find(|x| x.id == d.id) {
            for o in &d.options { if !existing.options.contains(o) { existing.options.push(o.clone()); } }
            if !d.label.trim().is_empty() && d.label != d.id { existing.label = d.label.clone(); }
            summary.push(format!("dimension~ {} (options merged)", d.id));
        } else {
            field.dimensions.push(d.clone());
            summary.push(format!("dimension+ {} [{}]", d.id, d.options.join(", ")));
        }
    }
    for r in &diff.incompatibilities_add {
        if !dim_exists(graph, &r.dim_a, &r.opt_a) || !dim_exists(graph, &r.dim_b, &r.opt_b) {
            summary.push(format!("skip incompatibility {}={} x {}={} (unknown dimension/option)", r.dim_a, r.opt_a, r.dim_b, r.opt_b));
            continue;
        }
        let field = graph.morphology.as_mut().expect("morphology exists");
        let dup = field.incompatibilities.iter().any(|x| (x.dim_a == r.dim_a && x.opt_a == r.opt_a && x.dim_b == r.dim_b && x.opt_b == r.opt_b && x.layer == r.layer) || (x.dim_a == r.dim_b && x.opt_a == r.opt_b && x.dim_b == r.dim_a && x.opt_b == r.opt_a && x.layer == r.layer));
        if !dup { field.incompatibilities.push(r.clone()); summary.push(format!("incompatibility+ {}={} x {}={} ({:?})", r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.layer)); }
    }
    for ng in &diff.nogoods_add {
        if ng.options.iter().any(|c| !dim_exists(graph, &c.dimension, &c.option)) { summary.push("skip n-ary nogood (unknown dimension/option)".to_string()); continue; }
        if !graph.morphology_commitments.nogoods.contains(ng) { graph.morphology_commitments.nogoods.push(ng.clone()); summary.push(format!("nogood+ {:?} {}", ng.layer, ng.reason)); }
    }
    for c in &diff.option_costs_add {
        if !dim_exists(graph, &c.dimension, &c.option) { summary.push(format!("skip option_cost {}={} (unknown)", c.dimension, c.option)); continue; }
        let costs = &mut graph.morphology_commitments.option_costs;
        if let Some(existing) = costs.iter_mut().find(|x| x.dimension == c.dimension && x.option == c.option && x.border_id == c.border_id) {
            existing.lower = c.lower; existing.upper = c.upper;
            summary.push(format!("option_cost~ {}={} on {} [{:.2},{:.2}]", c.dimension, c.option, c.border_id, c.lower, c.upper));
        } else { costs.push(c.clone()); summary.push(format!("option_cost+ {}={} on {} [{:.2},{:.2}]", c.dimension, c.option, c.border_id, c.lower, c.upper)); }
    }
    for (dim, opt) in &diff.locked_add {
        if dim_exists(graph, dim, opt) { graph.morphology_commitments.locked.insert(dim.clone(), opt.clone()); summary.push(format!("lock+ {dim}={opt}")); }
        else { summary.push(format!("skip lock {dim}={opt} (unknown dimension/option)")); }
    }
    // Borders upsert (add list then update list). Turn-0 (LLM-guessed)
    // borders are provisional; a user Turn-t diff confirming/updating a
    // border clears the flag.
    for b in diff.borders_add.iter().chain(diff.borders_update.iter()) {
        let mut b = b.clone();
        b.provisional = turn0;
        if let Some(existing) = graph.resource_borders.iter_mut().find(|x| x.id == b.id) {
            existing.label = b.label.clone(); existing.ceiling = b.ceiling; existing.unit = b.unit.clone(); existing.hard_limit = b.hard_limit; existing.stretch_ceiling = b.stretch_ceiling; existing.provisional = b.provisional;
            summary.push(format!("border~ {} ceiling {:.2} {}", b.id, b.ceiling, b.unit));
        } else { graph.resource_borders.push(b.clone()); summary.push(format!("border+ {} {} <= {:.2} {}", b.id, b.label, b.ceiling, b.unit)); }
    }
    // Modules merge by id.
    for m in &diff.modules_add {
        if m.id.trim().is_empty() { continue; }
        if let Some(existing) = graph.modules.iter_mut().find(|x| x.id == m.id) {
            if !m.name.trim().is_empty() { existing.name = m.name.clone(); }
            if !m.purpose.trim().is_empty() { existing.purpose = m.purpose.clone(); }
            if !m.aggregate_summary.trim().is_empty() { existing.aggregate_summary = m.aggregate_summary.clone(); }
            for d in &m.decisions {
                if let Some(ed) = existing.decisions.iter_mut().find(|x| x.id == d.id) { *ed = d.clone(); } else { existing.decisions.push(d.clone()); }
            }
            for a in &m.arguments {
                if let Some(ea) = existing.arguments.iter_mut().find(|x| x.id == a.id) { *ea = a.clone(); } else { existing.arguments.push(a.clone()); }
            }
            for (k, v) in &m.resource_draws { existing.resource_draws.insert(k.clone(), v.clone()); }
            summary.push(format!("module~ {}", m.id));
        } else { graph.modules.push(m.clone()); summary.push(format!("module+ {}", m.id)); }
    }
    for add in &diff.arguments_add {
        if !graph.modules.iter().any(|m| m.id == add.module_id) {
            graph.modules.push(Module { id: add.module_id.clone(), name: add.module_id.clone(), purpose: "Added during elicitation".to_string(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new() });
            summary.push(format!("module+ {} (stub for argument)", add.module_id));
        }
        let module = graph.modules.iter_mut().find(|m| m.id == add.module_id).expect("module exists");
        if let Some(ea) = module.arguments.iter_mut().find(|x| x.id == add.argument.id) { *ea = add.argument.clone(); } else { module.arguments.push(add.argument.clone()); }
        summary.push(format!("argument+ {} in {}", add.argument.id, add.module_id));
    }
    for s in &diff.seams_add {
        let known = |id: &str| graph.modules.iter().any(|m| m.id == id);
        if !known(&s.source_module_id) || !known(&s.target_module_id) { summary.push(format!("skip seam {} (unknown module)", s.id)); continue; }
        if let Some(existing) = graph.seams.iter_mut().find(|x| x.id == s.id) { *existing = s.clone(); } else { graph.seams.push(s.clone()); }
        summary.push(format!("seam+ {}", s.id));
    }
    for sc in &diff.scenarios_add {
        if sc.id.trim().is_empty() { continue; }
        if let Some(existing) = graph.scenarios.iter_mut().find(|x| x.id == sc.id) {
            *existing = sc.clone();
            summary.push(format!("scenario~ {}", sc.id));
        } else if let Some(dup) = find_duplicate_scenario(&graph.scenarios, sc) {
            let dup_id = dup.id.clone();
            summary.push(format!("skip duplicate scenario {} (same stimulus/outcome as {dup_id})", sc.id));
        } else {
            graph.scenarios.push(sc.clone());
            summary.push(format!("scenario+ {}", sc.id));
        }
    }
    for l in &diff.temporal_links_add {
        if !l.lower.is_finite() || !l.upper.is_finite() || l.lower > l.upper { summary.push(format!("skip temporal_link {} (invalid bounds)", l.id)); continue; }
        if let Some(existing) = graph.temporal_links.iter_mut().find(|x| x.id == l.id) { *existing = l.clone(); } else { graph.temporal_links.push(l.clone()); }
        summary.push(format!("temporal_link+ {} [{:.1},{:.1}]", l.id, l.lower, l.upper));
    }
    for note in &diff.notes { if !note.trim().is_empty() { summary.push(format!("note: {}", truncate(note, 200))); } }
    summary
}

/// Apply a diff to a whole session: graph parts plus hypothesis set.
/// Returns the op summary (also recorded by [`apply_turn`]).
pub fn apply_diff(state: &mut ElicitationSessionState, diff: &GraphDiff) -> Vec<String> {
    // Title may be set by the Turn-0 enumeration (no recorded turns yet),
    // never overwritten by subsequent Turn-t diffs. The same turn-0 flag
    // drives border provisional marking in apply_graph_diff_inner.
    let turn0 = state.turn_history.is_empty();
    let mut summary = apply_graph_diff_inner(&mut state.graph, diff, turn0);
    // P1-4: scenarios stated by the user in a Turn-t answer are already
    // confirmed - never re-queue them as Tier-0 "must this hold?" probes.
    // (Turn-0 LLM-guessed scenarios stay unconfirmed until probed.)
    if !turn0 {
        for sc in &diff.scenarios_add {
            let canonical: Option<String> = if state.graph.scenarios.iter().any(|s| s.id == sc.id) {
                Some(sc.id.clone())
            } else {
                find_duplicate_scenario(&state.graph.scenarios, sc).map(|s| s.id.clone())
            };
            if let Some(cid) = canonical && !state.confirmed_scenario_ids.contains(&cid) {
                state.confirmed_scenario_ids.push(cid.clone());
                summary.push(format!("scenario_confirmed {cid} (user-stated Turn-t)"));
            }
        }
    }
    let mut d = diff.clone();
    sanitize_diff(&mut d);
    if let Some(replacement) = &d.hypotheses_replace && !replacement.is_empty() {
        let mut seen = BTreeSet::new();
        state.hypotheses = replacement.iter().filter(|h| !h.id.trim().is_empty() && seen.insert(h.id.clone())).cloned().collect();
        summary.push(format!("hypotheses_replace ({})", state.hypotheses.len()));
    }
    for h in &d.hypotheses_add {
        if h.id.trim().is_empty() { continue; }
        if let Some(existing) = state.hypotheses.iter_mut().find(|x| x.id == h.id) { *existing = h.clone(); } else { state.hypotheses.push(h.clone()); }
        summary.push(format!("hypothesis+ {}", h.id));
    }
    // LLM candidate probes join the pool scored by select_next_probe.
    for probe in &d.probes {
        if probe.id.trim().is_empty() || probe.question.trim().is_empty() { continue; }
        let mut probe = probe.clone();
        probe.sanitize();
        if probe.predicted_answers.is_empty() && !state.hypotheses.is_empty() {
            // Semantic best-effort answer models only — no fabricated
            // round-robin assignments. Unparseable probes keep an empty
            // model (eig treats them as uninformative, urgency tiers in
            // selection still surface diagnostic probes).
            probe.predicted_answers = match probe.kind {
                ElicitationMoveKind::SpaceSplitter => match &probe.target_dimension {
                    Some(dim) => {
                        let dim = dim.clone();
                        let side_a: Vec<String> = probe.option_a_label.split(" / ").map(str::trim).filter(|o| dim_exists(&state.graph, &dim, o)).map(str::to_string).collect();
                        assign_splitter_answers(&state.hypotheses, &dim, &side_a)
                    }
                    None => BTreeMap::new(),
                },
                ElicitationMoveKind::TensionCloud => {
                    let d = WorkspaceSolver::new().analyze(&state.graph);
                    assign_tension_answers(&state.hypotheses, &d.preferred_relaxation, &d.alternative_relaxations)
                }
                ElicitationMoveKind::HiddenWarrant => match probe.target_ids.first() {
                    Some(arg_id) => assign_warrant_answers(&state.graph, &state.hypotheses, arg_id),
                    None => BTreeMap::new(),
                },
                ElicitationMoveKind::ExpandedTradeoff => match probe.target_ids.first().and_then(|bid| state.graph.resource_borders.iter().find(|b| &b.id == bid)) {
                    Some(border) => assign_border_answers(&state.graph, &state.hypotheses, &border.id.clone(), border.ceiling),
                    None => BTreeMap::new(),
                },
                ElicitationMoveKind::BoundaryScenario => assign_schedule_answers(&state.hypotheses),
            };
        }
        if let Some(existing) = state.candidate_probes.iter_mut().find(|x| x.id == probe.id) { *existing = probe.clone(); } else { state.candidate_probes.push(probe.clone()); }
        summary.push(format!("probe_candidate+ {} ({})", probe.id, probe.kind.slug()));
    }
    summary
}

fn provisional_ceiling(unit: &str) -> f64 {
    match unit.to_ascii_lowercase().as_str() {
        "usd" => 100.0, "mw" => 1_000.0, "g" => 1_000.0, "days" | "day" => 90.0,
        "minutes" | "minute" | "min" => 60.0, "hours/week" => 40.0, "months" | "month" => 12.0,
        "concepts" => 20.0, _ => 100.0,
    }
}

/// Skeleton graph for a fresh session: pack default borders with provisional
/// ceilings (Turn-0 diffs upsert real ceilings by id), no morphology yet.
pub fn seed_session_graph(pack: Option<&DomainPack>, domain_id: &str, goal: &str) -> ProspectGraph {
    let domain = pack.map_or_else(|| domain_id.to_string(), |p| p.id.clone());
    let borders = pack.map(|p| p.default_borders.iter().map(|b| ResourceBorder { provisional: true,
        id: b.id.clone(), label: b.label.clone(), ceiling: provisional_ceiling(&b.unit),
        unit: b.unit.clone(), hard_limit: b.hard_limit, stretch_ceiling: None,
    }).collect()).unwrap_or_default();
    ProspectGraph {
        id: format!("session-{}", slugify(&domain)),
        title: pack.map_or_else(|| "Prospector Session".to_string(), |p| p.name.clone()),
        domain_id: domain, vision_statement: goal.trim().to_string(), non_goals: vec![],
        phase: WorkspacePhase::PossibilitySpace, modules: vec![], seams: vec![],
        resource_borders: borders, morphology: None,
        morphology_commitments: Default::default(), temporal_links: vec![], scenarios: vec![], probe_history: vec![],
    }
}

/// If the Turn-0 diff produced no morphology, seed generic dimensions from
/// the pack's seed dimensions (or a generic 4-dimension set). Returns true
/// when the fallback was used.
pub fn ensure_possibility_space(state: &mut ElicitationSessionState) -> bool {
    let has_dims = state.graph.morphology.as_ref().is_some_and(|f| !f.dimensions.is_empty());
    if has_dims { return false; }
    let generic = [
        ("context_and_constraints", "Context & Constraints"),
        ("approach_alternatives", "Approach Alternatives"),
        ("resources_and_schedule", "Resources & Schedule"),
        ("risks_and_acceptance", "Risks & Acceptance"),
    ];
    let dims: Vec<MorphologicalDimension> = match &state.domain_pack {
        Some(pack) if !pack.morphological_seed_dimensions.is_empty() => pack.morphological_seed_dimensions.iter().map(|s| MorphologicalDimension {
            id: s.id.clone(), label: if s.label.is_empty() { s.id.clone() } else { s.label.clone() },
            options: vec!["standard_approach".to_string(), "lean_minimal_approach".to_string(), "wildcard_contrarian_approach".to_string()],
        }).collect(),
        _ => generic.iter().map(|(id, label)| MorphologicalDimension {
            id: id.to_string(), label: label.to_string(),
            options: vec!["standard_approach".to_string(), "lean_minimal_approach".to_string(), "wildcard_contrarian_approach".to_string()],
        }).collect(),
    };
    state.graph.morphology = Some(MorphologicalField { dimensions: dims, incompatibilities: vec![] });
    true
}

/// If no hypotheses survived Turn-0, synthesise archetype hypotheses from
/// morphology combinations so EIG scoring has a particle set to work with.
/// Returns true when synthesis happened.
pub fn ensure_hypotheses(state: &mut ElicitationSessionState) -> bool {
    if !state.hypotheses.is_empty() { return false; }
    let Some(field) = state.graph.morphology.clone() else { return false };
    if field.dimensions.is_empty() { return false; }
    let mut hyps = Vec::new();
    for combo in 0..3usize {
        let parts: Vec<String> = field.dimensions.iter().enumerate().map(|(i, d)| {
            let opt = &d.options[(combo + i * (combo + 1)) % d.options.len().max(1)];
            format!("{}={}", d.id, opt)
        }).collect();
        hyps.push(Hypothesis { id: format!("hypothesis_{}", combo + 1), prior: 1.0, answer_model: BTreeMap::new(), winning_plan: parts.join("|") });
    }
    state.hypotheses = hyps;
    true
}

/// Build a ready-to-step session from a Turn-0 enumeration diff: seed graph,
/// apply diff, fall back to seeded dimensions/hypotheses if the LLM omitted
/// them, run the solver, and select the first probe.
pub fn init_session(goal: impl Into<String>, pack: Option<DomainPack>, turn0: GraphDiff) -> Result<ElicitationSessionState, String> {
    let goal = goal.into();
    let domain_id = pack.as_ref().map(|p| p.id.clone()).unwrap_or_else(|| "general".to_string());
    let graph = seed_session_graph(pack.as_ref(), &domain_id, &goal);
    let mut state = ElicitationSessionState::new(graph, goal.clone());
    state.domain_pack = pack;
    let mut summary = apply_diff(&mut state, &turn0);
    if ensure_possibility_space(&mut state) { summary.push("fallback: seeded morphological dimensions (Turn-0 diff had none)".to_string()); }
    if ensure_hypotheses(&mut state) { summary.push(format!("fallback: synthesised {} archetype hypotheses", state.hypotheses.len())); }
    state.turn_history.push(SessionTurn {
        turn: 0, user_answer: String::new(), probe_id: None, probe_ids: vec![], probe_kind: None,
        observation_answer: None, diff_summary: summary, diagnostics_summary: vec![], recommended_probe_id: None,
    });
    let selection = refresh_session(&mut state);
    if let Some(last) = state.turn_history.last_mut() {
        last.recommended_probe_id = selection.probe.as_ref().map(|p| p.id.clone());
        last.diagnostics_summary = state.diagnostics.as_ref().map(|d| d.issues.clone()).unwrap_or_default();
    }
    Ok(state)
}

/// Like [`init_session`], plus ancestor-resolved Personal Brain priors:
/// they become this session's visible `active_memory_chips` (ignorable
/// for this session without touching the Brain on disk).
pub fn init_session_with_priors(goal: impl Into<String>, pack: Option<DomainPack>, turn0: GraphDiff, priors: &[MemoryEntry]) -> Result<ElicitationSessionState, String> {
    let mut state = init_session(goal, pack, turn0)?;
    state.seed_memory_priors(priors);
    if let Some(scope) = priors.first().map(|e| e.scope.clone()) { state.brain_scope = Some(scope); }
    Ok(state)
}

/// Like [`init_session`], seeding chips directly.
pub fn init_session_with_memory_chips(goal: impl Into<String>, pack: Option<DomainPack>, turn0: GraphDiff, chips: Vec<MemoryChip>) -> Result<ElicitationSessionState, String> {
    let mut state = init_session(goal, pack, turn0)?;
    state.brain_scope = chips.first().map(|c| c.scope.clone());
    state.seed_memory_chips(chips);
    Ok(state)
}

// ---------------------------------------------------------------------------
// Prompt builders (deterministic, zero-network)
// ---------------------------------------------------------------------------

fn diff_schema_hint() -> &'static str {
    "GraphDiff JSON keys: title, vision_statement, non_goals_add[str], dimensions_add[{id,label,options[str]}], incompatibilities_add[{dim_a,opt_a,dim_b,opt_b,layer:\"logical|empirical|normative\",reason}], nogoods_add[{options:[{dimension,option}],layer,reason}], option_costs_add[{dimension,option,border_id,lower,upper}], locked_add{dim:option}, borders_add/borders_update[{id,label,ceiling,unit,hard_limit,stretch_ceiling|null}], modules_add[{id,name,purpose,aggregate_summary,phase:\"possibility_space|commitment_space\",decisions[],arguments[],resource_draws{}}], arguments_add[{module_id,argument{id,claim,grounds[],warrant,rebutters[],undercutters[],supports[]}}], seams_add[{id,source_module_id,target_module_id,interface_contract,coupling_strength,unresolved_tension}], scenarios_add[{id,module_id|null,stimulus,context,expected_outcome,is_veto_invariant}], temporal_links_add[{id,source_event,target_event,lower,upper,kind:\"requirement|contingent\"}], hypotheses_add/hypotheses_replace[{id,prior,winning_plan,answer_model{}}], probes[{id,kind:\"space_splitter|hidden_warrant|expanded_tradeoff|tension_cloud|boundary_scenario\",question,rationale,option_a_label,option_b_label,target_ids[],cognitive_cost}], notes[str]}. Omit unused keys. Use EXACTLY these key spellings (no dimension_id/option_id/amount/description variants). EXAMPLE fragment: {\"dimensions_add\":[{\"id\":\"power\",\"label\":\"Power\",\"options\":[\"aa_cell\",\"solar\"]}],\"option_costs_add\":[{\"dimension\":\"power\",\"option\":\"aa_cell\",\"border_id\":\"unit_bom_usd\",\"lower\":2,\"upper\":3}],\"borders_add\":[{\"id\":\"unit_bom_usd\",\"label\":\"Unit BOM\",\"ceiling\":30,\"unit\":\"USD\",\"hard_limit\":true,\"stretch_ceiling\":null}],\"modules_add\":[{\"id\":\"power_mod\",\"name\":\"Power\",\"purpose\":\"Energy\",\"aggregate_summary\":\"rail\",\"phase\":\"possibility_space\",\"decisions\":[],\"arguments\":[],\"resource_draws\":{}}],\"scenarios_add\":[{\"id\":\"sc1\",\"module_id\":null,\"stimulus\":\"cold start\",\"context\":\"winter\",\"expected_outcome\":\"no brownout\",\"is_veto_invariant\":false}],\"hypotheses_replace\":[{\"id\":\"h1\",\"prior\":1,\"winning_plan\":\"power=aa_cell\",\"answer_model\":{}},{\"id\":\"h2\",\"prior\":1,\"winning_plan\":\"power=solar\",\"answer_model\":{}}],\"temporal_links_add\":[{\"id\":\"fab_lead\",\"source_event\":\"order\",\"target_event\":\"arrive\",\"lower\":14,\"upper\":28,\"kind\":\"contingent\"}]}"
}

/// Compact Turn-0 Possibility Enumeration prompt, grounded in a domain pack:
/// 4-6 orthogonal dimensions (seeded from the pack), contrarian wildcards,
/// default borders with provisional ceilings, and initial archetype hypotheses.
pub fn build_turn0_prompt(goal: &str, domain_id: &str, pack: Option<&DomainPack>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "TURN_0_POSSIBILITY_ENUMERATION");
    let _ = writeln!(out, "You are the Prospector possibility-enumeration engine. Enumerate a possibility space BEFORE converging: surface genuinely distinct viable archetypes, orthogonal dimensions, and contrarian wildcards that break fixation. Do not lock decisions yet.");
    let _ = writeln!(out, "DOMAIN_ID: {}", domain_id);
    if let Some(p) = pack {
        let _ = writeln!(out, "DOMAIN: {} — {}", p.name, one_line(&p.summary));
        for (k, v) in &p.framing { let _ = writeln!(out, "FRAMING {}={}", k, one_line(v)); }
    }
    let _ = writeln!(out, "GOAL: {}", one_line(goal));
    let _ = writeln!(out, "\nSEED_DIMENSIONS:");
    match pack {
        Some(p) if !p.morphological_seed_dimensions.is_empty() => {
            for s in &p.morphological_seed_dimensions {
                let _ = writeln!(out, "- id={} label={} description={}", s.id, one_line(&s.label), one_line(&s.description));
            }
        }
        _ => { let _ = writeln!(out, "- id=general label=General dimensions (invent 4-6 orthogonal dimensions for this goal)"); }
    }
    let _ = writeln!(out, "\nDEFAULT_BORDERS:");
    match pack {
        Some(p) if !p.default_borders.is_empty() => {
            for b in &p.default_borders {
                let _ = writeln!(out, "- id={} label={} unit={} hard_limit={}", b.id, one_line(&b.label), b.unit, b.hard_limit);
            }
        }
        _ => { let _ = writeln!(out, "- id=budget_usd label=Budget unit=USD hard_limit=true"); }
    }
    let _ = writeln!(out, "\nREQUIREMENTS:");
    let _ = writeln!(out, "- Propose 4-6 orthogonal dimensions total: use EVERY seed dimension above, plus invented orthogonal dimensions (schedule/logistics/fabrication path, operating context/environment extremes, failure modes, reversibility) until you reach at least 4. At least one dimension must cover schedule/logistics and at least one must cover the operating environment (adapt both to this domain).");
    let _ = writeln!(out, "- Each dimension: 2-4 concrete options (short snake_case ids). Include at least 2 contrarian wildcards overall: non-obvious options that break the obvious framing (e.g. a hybrid, a deferred/parallel path, or a deliberately opposite archetype).");
    let _ = writeln!(out, "- Add cross-consistency incompatibilities wherever options genuinely clash: layer=\"logical\" for impossible combinations, layer=\"empirical\" for physically/economically/schedule-implausible combinations (e.g. an option whose draw busts a border, that cannot operate in the environment, or whose lead time squeezes the deadline), layer=\"normative\" only for merely disliked combinations. Aim for at least 2-3 incompatibilities across dimensions where such clashes exist, plus a nogoods_add entry for any genuine 3-way clash (three options that are pairwise fine but impossible together). Reasons under 12 words.");
    let _ = writeln!(out, "- OPTION_COSTS ARE REQUIRED (not optional): for EVERY dimension option that draws on an active/default border, emit option_costs_add entries {{dimension,option,border_id,lower,upper}} against that border — cover at least one costed option per dimension and every option you expect to be a serious contender, using plausible numeric ranges inferred from the goal. The solver can only catch budget/schedule/environment clashes on options that carry costs, so an option with no cost entry is invisible to border checking. Omit a cost entry only for options that genuinely draw nothing on any border.");
    let _ = writeln!(out, "- TEMPORAL_LINKS ARE REQUIRED whenever the goal implies any lead time, prep time, build/fabrication window, cooking/resting time, waiting period or deadline: emit temporal_links_add {{id,source_event,target_event,lower,upper,kind}} for each such window (kind=\"contingent\" for nature/vendor-controlled lead times, kind=\"requirement\" for prep/hold/deadline windows you control). Link prep steps to the events they must precede so squeezed schedules surface as solver conflicts, not surprises.");
    let _ = writeln!(out, "- CONSTRAINTS MUST BECOME GRAPHDIFF, never prose-only: transcribe every constraint stated in or clearly implied by the goal directly into structured diff fields — hard numeric limits to borders_add with hard_limit=true; vetoes/non-negotiables to scenarios_add with is_veto_invariant=true AND (where they forbid specific option combinations) incompatibilities_add/nogoods_add eliminating those combinations; explicit exclusions to non_goals_add; timing windows to temporal_links_add; resource draws to option_costs_add. Do NOT leave a stated constraint or veto only inside vision_statement prose: if it is not in a structured field, the solver cannot enforce it.");
    let _ = writeln!(out, "- Include EVERY default border above in borders_add with a provisional numeric ceiling inferred from the goal (hard_limit as given; elastic borders may set stretch_ceiling above ceiling).");
    let _ = writeln!(out, "- Optionally add at most 2 Simonian modules (sub-assemblies with purposes) and at most 2 boundary scenarios (concrete edge cases with expected outcomes). Omit either rather than inventing malformed entries.");
    let _ = writeln!(out, "- Be concise: short snake_case option ids, brief strings everywhere, compact JSON. Quality of dimensions/borders/hypotheses matters more than volume.");
    let _ = writeln!(out, "- Provide hypotheses_replace with 3-6 archetype hypotheses: {{id, prior>0, winning_plan}} where winning_plan is the archetype signature \"dim=opt|dim=opt|...\" over your dimensions (answer_model may be {{}}).");
    let _ = writeln!(out, "- Set vision_statement to a one-sentence restatement of the goal; non_goals_add for explicit exclusions you can infer.");
    let _ = writeln!(out, "\nOUTPUT FORMAT:\n{}\nReturn ONLY a single JSON object (a GraphDiff). No prose, no markdown fences.", diff_schema_hint());
    out
}

/// Turn-0 prompt seeded with ancestor-resolved Personal Brain priors.
/// With no active priors this is identical to [`build_turn0_prompt`].
pub fn build_turn0_prompt_with_priors(goal: &str, domain_id: &str, pack: Option<&DomainPack>, priors: &[MemoryEntry]) -> String {
    let block = format_priors_for_turn0(priors);
    let base = build_turn0_prompt(goal, domain_id, pack);
    if block.is_empty() { return base; }
    base.replacen("\nSEED_DIMENSIONS:", &format!("\n{block}\nSEED_DIMENSIONS:"), 1)
}

/// Turn-0 prompt seeded from already-built Memory Chips.
pub fn build_turn0_prompt_with_chips(goal: &str, domain_id: &str, pack: Option<&DomainPack>, chips: &[MemoryChip]) -> String {
    let block = format_chips_for_turn0(chips);
    let base = build_turn0_prompt(goal, domain_id, pack);
    if block.is_empty() { return base; }
    base.replacen("\nSEED_DIMENSIONS:", &format!("\n{block}\nSEED_DIMENSIONS:"), 1)
}

/// Turn-t solver-grounded probe-synthesis prompt. Injects the latest
/// [`WorkspaceDiagnostics`]: QuickXplain conflicts, border tail risks,
/// STNU wait/squeeze alerts, open argument challenges, and surviving
/// morphological sets — plus the graph summary and full turn history.
/// Uses `state.diagnostics` when present, otherwise analyses on the spot.
pub fn build_turn_prompt(state: &ElicitationSessionState, last_answer: &str) -> String {
    let computed;
    let diag: &WorkspaceDiagnostics = match &state.diagnostics {
        Some(d) => d,
        None => { computed = WorkspaceSolver::new().analyze(&state.graph); &computed }
    };
    let graph = &state.graph;
    let mut out = String::new();
    let _ = writeln!(out, "TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS");
    let _ = writeln!(out, "You are the Prospector semantic bridge. Convert the user's latest answer into a minimal structured GraphDiff, then propose candidate probes grounded in the solver evidence below. Never invent constraints the user did not state; record deferrals as spikes (scenarios/arguments), not locks.");
    let _ = writeln!(out, "DOMAIN_ID: {}", graph.domain_id);
    let _ = writeln!(out, "GOAL: {}", one_line(&state.goal));
    let _ = writeln!(out, "WORKSPACE: {} — {}", graph.id, one_line(&graph.title));
    {
        let chips = state.visible_memory_chips();
        if !chips.is_empty() {
            let _ = writeln!(out, "ACTIVE_MEMORY_CHIPS (Personal Brain priors in effect for this session; soft priors never silently lock decisions):");
            for chip in &chips {
                let _ = writeln!(out, "- [{}] ({}) {} [id={}]", chip.scope, chip.kind.slug(), truncate(&chip.text, 240), chip.memory_id);
            }
        }
    }
    if !graph.vision_statement.is_empty() { let _ = writeln!(out, "VISION: {}", one_line(&graph.vision_statement)); }
    match &state.pending_probe {
        Some(p) => { let _ = writeln!(out, "PENDING_PROBE: id={} kind={} question={} rationale={}", p.id, p.kind.slug(), one_line(&p.question), one_line(&p.rationale)); }
        None => { let _ = writeln!(out, "PENDING_PROBE: none"); }
    }
    let _ = writeln!(out, "USER_ANSWER: {}", one_line(last_answer));
    let _ = writeln!(out, "\nHISTORY:");
    if state.turn_history.is_empty() { let _ = writeln!(out, "- (none)"); }
    for t in &state.turn_history {
        let _ = writeln!(out, "- turn {} probe={} answer={}", t.turn, t.probe_id.as_deref().unwrap_or("(turn0)"), truncate(&t.user_answer, 240));
    }
    let _ = writeln!(out, "\nGRAPH_DIMENSIONS:");
    match &graph.morphology {
        Some(field) => {
            for d in &field.dimensions {
                let locked = graph.morphology_commitments.locked.get(&d.id).map_or("-".to_string(), Clone::clone);
                let _ = writeln!(out, "- {} ({}): options=[{}] locked={}", d.id, one_line(&d.label), d.options.join(", "), locked);
            }
        }
        None => { let _ = writeln!(out, "- (no morphological field yet)"); }
    }
    let _ = writeln!(out, "GRAPH_BORDERS:");
    for b in &graph.resource_borders { let _ = writeln!(out, "- {} {} <= {:.2} {} hard={} provisional={} stretch_ceiling={}", b.id, one_line(&b.label), b.ceiling, b.unit, b.hard_limit, b.provisional, fmt_opt_f64(b.stretch_ceiling)); }
    let _ = writeln!(out, "GRAPH_MODULES:");
    for m in &graph.modules {
        let decisions: Vec<String> = m.decisions.iter().map(|d| format!("{}={:?}({})", d.id, d.status, d.selected.as_deref().unwrap_or("unresolved"))).collect();
        let _ = writeln!(out, "- {} {} decisions=[{}]", m.id, one_line(&m.name), decisions.join(", "));
    }
    let _ = writeln!(out, "\n## SOLVER DIAGNOSTICS (feasible={}, background_consistent={})", diag.feasible, diag.background_consistent);
    let _ = writeln!(out, "## QUICKXPLAIN CONFLICTS");
    if diag.conflicts.is_empty() { let _ = writeln!(out, "- none"); }
    for (i, c) in diag.conflicts.iter().enumerate() {
        let members: Vec<String> = c.members.iter().map(|m| format!("{} ({})", m.label, m.id)).collect();
        let _ = writeln!(out, "- conflict {} cross_domain={} domains={:?}: {}", i + 1, c.cross_domain, c.domains, members.join(" + "));
    }
    if !diag.preferred_relaxation.is_empty() {
        let labels: Vec<String> = diag.preferred_relaxation.iter().map(|m| m.label.clone()).collect();
        let _ = writeln!(out, "- preferred_relaxation (MCS): drop {}", labels.join(" + "));
    }
    let _ = writeln!(out, "## RESOURCE BORDER TAIL RISKS");
    if diag.resource_borders.is_empty() { let _ = writeln!(out, "- none"); }
    for b in &diag.resource_borders {
        let _ = writeln!(out, "- {} ({}) state={:?} ceiling={:.2} {} min_feasible={} upper_at_min={} min_feasible_upper={}", b.id, one_line(&b.label), b.state, b.ceiling, b.unit, fmt_opt_f64(b.min_feasible_lower), fmt_opt_f64(b.upper_at_min), fmt_opt_f64(b.min_feasible_upper));
    }
    let _ = writeln!(out, "## STNU WAIT / SQUEEZE ALERTS");
    match &diag.temporal {
        None => { let _ = writeln!(out, "- no temporal network"); }
        Some(t) => {
            let _ = writeln!(out, "- dynamically_controllable={}", t.dynamically_controllable);
            if let Some(r) = &t.violation_reason { let _ = writeln!(out, "- violation: {}", one_line(r)); }
            for s in &t.squeezed_contingencies { let _ = writeln!(out, "- squeezed {} declared=[{:.1},{:.1}] allowed=[{:.1},{:.1}]", s.link_id, s.declared.0, s.declared.1, s.allowed.0, s.allowed.1); }
            for w in &t.wait_rules { let _ = writeln!(out, "- WAIT {}: {}", w.event, one_line(&w.description)); }
            if t.squeezed_contingencies.is_empty() && t.wait_rules.is_empty() && t.dynamically_controllable { let _ = writeln!(out, "- no squeezed contingencies or wait rules"); }
        }
    }
    let _ = writeln!(out, "## OPEN ARGUMENT CHALLENGES");
    if diag.arguments.is_empty() { let _ = writeln!(out, "- no arguments"); }
    for a in &diag.arguments {
        if !a.open_challenges.is_empty() || !a.defeaters.is_empty() || a.label != crate::solvers::constraint_store::ArgumentLabel::In {
            let _ = writeln!(out, "- {} [{:?}] claim={} defeaters=[{}] open_challenges=[{}]", a.id, a.label, truncate(&a.claim, 160), a.defeaters.join(", "), a.open_challenges.join("; "));
        }
    }
    let _ = writeln!(out, "## SURVIVING MORPHOLOGICAL SETS");
    match &diag.morphology {
        None => { let _ = writeln!(out, "- no morphological field"); }
        Some(m) => {
            let surv = if m.feasibility_count_capped { "capped/not enumerated".to_string() } else { m.feasibility_surviving.to_string() };
            let _ = writeln!(out, "- feasible configurations: {} of {}", surv, m.total_formal_configurations);
            for (dim, brave) in &m.brave { let _ = writeln!(out, "- {} brave=[{}] cautious=[{}] eliminated=[{}]", dim, brave.join(", "), m.cautious.get(dim).map(|v| v.join(", ")).unwrap_or_default(), m.eliminated.get(dim).map(|v| v.join(", ")).unwrap_or_default()); }
        }
    }
    let _ = writeln!(out, "## ISSUES");
    if diag.issues.is_empty() { let _ = writeln!(out, "- none"); }
    for issue in &diag.issues { let _ = writeln!(out, "- {}", truncate(issue, 300)); }
    let _ = writeln!(out, "\nINSTRUCTIONS:");
    let _ = writeln!(out, "- Incorporate USER_ANSWER by converting stated constraints DIRECTLY into structured GraphDiff constraints — never leave them as prose scenarios alone: (a) a stated veto / non-negotiable / allergy-style prohibition => scenarios_add with is_veto_invariant=true AND incompatibilities_add (layer logical/empirical) or nogoods_add eliminating every option combination that would violate it; (b) a stated non-goal/exclusion => non_goals_add; (c) a stated budget/schedule/environment/time cap or ceiling => borders_add/borders_update upsert by id with hard_limit=true for hard caps; (d) a stated lead time, prep time, bake/build window, hold or wait => temporal_links_add (kind contingent for externally-controlled lead times, requirement for controlled prep/deadline windows); (e) a stated or clearly-implied resource draw of a named option => option_costs_add for that option against the active border it draws on; (f) a clear selection => locked_add. If the answer names option ids from GRAPH_DIMENSIONS (e.g. 'PreferA — integrated_single_point'), locked_add MUST map the probed dimension to the first option id named for that dimension. If the answer reveals two named options cannot co-occur (resource, environment, schedule or method clash), emit incompatibilities_add for that pair. If answer says roughly-equal/depends/defer, do NOT force a lock; record a scenario or spike question instead. Also: if the user says they are 'not sure' / 'roughly equal' about an abstract label (genre, style, category), do NOT re-ask the abstract label — propose concrete contrasting archetypes or boundary scenarios (expanded_tradeoff / boundary_scenario probes with vivid, specific options) so latent preferences can surface through concrete choices.");
    let _ = writeln!(out, "- Propose up to 3 orthogonal candidate probes in `probes` (they may be bundled into one turn): PRIORITISE unasked veto scenarios (boundary_scenario with is_veto_invariant targets), active QuickXplain conflicts (tension_cloud) and provisional-border calibration (expanded_tradeoff on a provisional/unconfirmed border) AHEAD of secondary dimension re-splits (space_splitter on an already-probed dimension), so budget/schedule/environment/veto cruxes always surface within a 5-turn budget. Within that priority, prefer tension_cloud for QuickXplain conflicts, boundary_scenario for STNU squeezes and veto invariants, hidden_warrant for open challenges, expanded_tradeoff for border tail risks, space_splitter for wide-open dimensions. The Rust solver re-scores, re-prioritises and may replace them.");
    let _ = writeln!(out, "OUTPUT FORMAT:\n{}\nReturn ONLY a single JSON object (a GraphDiff). No prose, no markdown fences.", diff_schema_hint());
    out
}

fn fmt_opt_f64(v: Option<f64>) -> String { v.map_or_else(|| "n/a".to_string(), |x| format!("{x:.2}")) }

// ---------------------------------------------------------------------------
// Deterministic probe synthesis
// ---------------------------------------------------------------------------

/// Parse a hypothesis winning-plan signature (`dim=opt|dim=opt|...`) into literals.
fn plan_literals(plan: &str) -> BTreeMap<String, String> {
    plan.split(['|', ';', ','])
        .filter_map(|token| token.trim().split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

/// Extract a `dim=opt` literal encoded in a constraint id, e.g.
/// `justify:a_lipo->cell=lipo`. Locks/caps/rules without an encoded choice
/// yield `None` (no semantic basis for predicting an answer).
fn member_choice_literal(member_id: &str) -> Option<(String, String)> {
    let after = member_id.split("->").nth(1)?;
    let (k, v) = after.split_once('=')?;
    Some((k.trim().to_string(), v.trim().to_string()))
}

/// TensionCloud answers from QuickXplain relaxations: a hypothesis whose
/// plan contains a literal from the preferred relaxation predicts
/// `relax_preferred`; one containing an alternative-relaxation literal
/// predicts `relax_alternative`. No encoded literals -> no prediction
/// (honest empty model rather than a fabricated round-robin).
fn assign_tension_answers(hyps: &[Hypothesis], preferred: &[ConflictMember], alternatives: &[Vec<ConflictMember>]) -> BTreeMap<String, String> {
    let pref: Vec<(String, String)> = preferred.iter().filter_map(|m| member_choice_literal(&m.id.to_string())).collect();
    let alt: Vec<(String, String)> = alternatives.first().map(|alt| alt.iter().filter_map(|m| member_choice_literal(&m.id.to_string())).collect()).unwrap_or_default();
    if pref.is_empty() && alt.is_empty() { return BTreeMap::new(); }
    let matches_any = |lits: &BTreeMap<String, String>, targets: &[(String, String)]| targets.iter().any(|(d, o)| lits.get(d) == Some(o));
    let mut out = BTreeMap::new();
    for h in hyps {
        let lits = plan_literals(&h.winning_plan);
        // Plans containing a preferred-relaxation literal are rescued by the
        // preferred relaxation; plans that do not contain it need the
        // alternative relaxation to resolve the same conflict. Symmetrically
        // when only alternative literals are encoded.
        if !pref.is_empty() {
            out.insert(h.id.clone(), if matches_any(&lits, &pref) { "relax_preferred".to_string() } else { "relax_alternative".to_string() });
        } else if matches_any(&lits, &alt) {
            out.insert(h.id.clone(), "relax_alternative".to_string());
        } else {
            out.insert(h.id.clone(), "relax_preferred".to_string());
        }
    }
    out
}

/// ExpandedTradeoff answers from border arithmetic: a hypothesis whose
/// option-cost draw (plus fixed module draws) on the border exceeds the
/// ceiling predicts `raise_ceiling`, otherwise `keep_ceiling`. Without
/// option costs there is no semantic basis -> empty model.
fn assign_border_answers(graph: &ProspectGraph, hyps: &[Hypothesis], border_id: &str, ceiling: f64) -> BTreeMap<String, String> {
    let costs: Vec<&OptionCost> = graph.morphology_commitments.option_costs.iter().filter(|c| c.border_id == border_id).collect();
    if costs.is_empty() { return BTreeMap::new(); }
    let fixed_lower: f64 = graph.modules.iter().filter_map(|m| m.resource_draws.get(border_id)).map(|d| d.lower).sum();
    let mut out = BTreeMap::new();
    for h in hyps {
        let lits = plan_literals(&h.winning_plan);
        let mut matched = false;
        let mut total = fixed_lower;
        for c in &costs {
            if lits.get(&c.dimension) == Some(&c.option) { matched = true; total += c.lower; }
        }
        if matched {
            out.insert(h.id.clone(), if total > ceiling { "raise_ceiling".to_string() } else { "keep_ceiling".to_string() });
        }
    }
    out
}

/// HiddenWarrant answers from argument support: plans built on a choice the
/// argument justifies presuppose the warrant (`warrant_holds`); plans that
/// avoid every supported choice predict `warrant_fails`. Arguments with no
/// supported choices carry no semantic basis -> empty model.
fn assign_warrant_answers(graph: &ProspectGraph, hyps: &[Hypothesis], arg_id: &str) -> BTreeMap<String, String> {
    let Some(arg) = graph.modules.iter().flat_map(|m| &m.arguments).find(|a| a.id == arg_id) else { return BTreeMap::new() };
    if arg.supports.is_empty() { return BTreeMap::new(); }
    let mut out = BTreeMap::new();
    for h in hyps {
        let lits = plan_literals(&h.winning_plan);
        let relies = arg.supports.iter().any(|s| lits.get(&s.dimension) == Some(&s.option));
        out.insert(h.id.clone(), if relies { "warrant_holds".to_string() } else { "warrant_fails".to_string() });
    }
    out
}

/// STNU boundary answers from schedule flavour encoded in plan signatures:
/// off-the-shelf/devkit/parallel/carrier plans predict a
/// `parallel_fallback`; custom-board plans predict `nominal_proceed`.
fn assign_schedule_answers(hyps: &[Hypothesis]) -> BTreeMap<String, String> {
    const FALLBACK: &[&str] = &["off_shelf", "off-shelf", "devkit", "dev_kit", "dev_board", "devboard", "parallel", "carrier", "fallback"];
    const NOMINAL: &[&str] = &["custom", "single_spin", "single-spin", "nominal"];
    let mut out = BTreeMap::new();
    for h in hyps {
        let plan = h.winning_plan.to_ascii_lowercase();
        if FALLBACK.iter().any(|k| plan.contains(k)) { out.insert(h.id.clone(), "parallel_fallback".to_string()); }
        else if NOMINAL.iter().any(|k| plan.contains(k)) { out.insert(h.id.clone(), "nominal_proceed".to_string()); }
    }
    out
}

fn parsed_choice<'a>(plan: &'a str, dim: &str) -> Option<&'a str> {
    for token in plan.split(['|', ';', ',']) {
        let token = token.trim();
        if let Some((k, v)) = token.split_once('=') && k.trim() == dim { return Some(v.trim()); }
    }
    None
}

fn assign_splitter_answers(hyps: &[Hypothesis], dim: &str, side_a: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for h in hyps {
        // Hypotheses whose signature lacks this dimension get no prediction
        // (the eig kernel treats missing entries as uninformative) rather
        // than a fabricated round-robin assignment.
        match parsed_choice(&h.winning_plan, dim) {
            Some(opt) if side_a.iter().any(|o| o == opt) => { out.insert(h.id.clone(), "side_a".to_string()); }
            Some(_) => { out.insert(h.id.clone(), "side_b".to_string()); }
            None => {}
        }
    }
    out
}

/// Every probe id already asked, including bundled orthogonal probes
/// recorded in `SessionTurn::probe_ids` beyond the primary `probe_id`.
fn asked_probe_ids(state: &ElicitationSessionState) -> BTreeSet<String> {
    let mut asked = BTreeSet::new();
    for t in &state.turn_history {
        if let Some(id) = &t.probe_id { asked.insert(id.clone()); }
        for id in &t.probe_ids { asked.insert(id.clone()); }
    }
    asked
}

fn already_asked(state: &ElicitationSessionState, base: &str) -> bool {
    asked_probe_ids(state).iter().any(|id| id == base || id.starts_with(&format!("{base}-")))
}

/// Stable key for a set of surviving options (set semantics: order-free).
fn options_key(opts: &[String]) -> String {
    let mut sorted: Vec<&String> = opts.iter().collect();
    sorted.sort();
    let mut hash: u64 = 5381;
    for opt in sorted {
        for byte in opt.bytes() { hash = hash.wrapping_mul(33).wrapping_add(byte as u64); }
        hash = hash.wrapping_mul(33).wrapping_add(b'|' as u64);
    }
    format!("{hash:x}")
}

/// Splitter probe identity keyed on (dimension, surviving brave options):
/// re-splitting is allowed when the surviving set narrows (still >1), while
/// the identical set is never re-asked.
fn splitter_probe_id(dim: &str, surviving: &[String]) -> String {
    format!("space_splitter-{}-{}", slugify(dim), options_key(surviving))
}

fn splitter_asked(state: &ElicitationSessionState, dim: &str, surviving: &[String]) -> bool {
    let key = splitter_probe_id(dim, surviving);
    asked_probe_ids(state).contains(&key)
}

/// True when this splitter targets a dimension already split once (a
/// secondary re-split of a narrowed surviving set, not a first split).
fn is_resplit(state: &ElicitationSessionState, probe: &ProbeCard) -> bool {
    if probe.kind != ElicitationMoveKind::SpaceSplitter { return false; }
    let Some(dim) = &probe.target_dimension else { return false };
    let prefix = format!("space_splitter-{}-", slugify(dim));
    asked_probe_ids(state).iter().any(|id| id.starts_with(&prefix) && id != &probe.id)
}

/// Probe priority tiers (Phase 2.1b): unasked veto scenarios, active
/// QuickXplain/TensionCloud conflicts and STNU schedule cruxes are tier 0;
/// first-time space splitters tier 1; provisional-border calibration and
/// other border/warrant diagnostics tier 2; secondary dimension re-splits
/// last (tier 4). Cruxes therefore always surface within a 5-turn budget
/// (and, bundled, usually within the first turn or two).
fn probe_priority_tier(state: &ElicitationSessionState, diag: &WorkspaceDiagnostics, probe: &ProbeCard) -> u8 {
    match probe.kind {
        ElicitationMoveKind::TensionCloud => 0,
        ElicitationMoveKind::BoundaryScenario => {
            // Confirmed (user-stated) vetoes are never Tier-0 again, and
            // STNU probes only rank as cruxes on graphs with temporal links.
            let is_veto = probe.target_ids.iter().any(|t| state.graph.scenarios.iter().any(|s| &s.id == t && s.is_veto_invariant && !scenario_confirmed(state, &s.id)));
            let is_stnu = is_stnu_probe(probe) && !state.graph.temporal_links.is_empty();
            if is_veto || is_stnu { 0 } else { 3 }
        }
        ElicitationMoveKind::SpaceSplitter => if is_resplit(state, probe) { 4 } else { 1 },
        ElicitationMoveKind::ExpandedTradeoff => {
            let is_provisional = probe.target_ids.iter().any(|t| state.graph.resource_borders.iter().any(|b| &b.id == t && b.provisional));
            let is_at_risk = probe.target_ids.iter().any(|t| diag.resource_borders.iter().any(|b| &b.id == t && matches!(b.state, BorderState::Overrun | BorderState::TailRisk | BorderState::Stretch)));
            if is_provisional || is_at_risk { 2 } else { 3 }
        }
        ElicitationMoveKind::HiddenWarrant => {
            let has_open = probe.target_ids.iter().any(|t| diag.arguments.iter().any(|a| &a.id == t && !a.open_challenges.is_empty()));
            if has_open { 2 } else { 3 }
        }
    }
}

/// Order probes by priority tier (stable within a tier, preserving the
/// incoming EIG ranking).
fn order_by_priority(state: &ElicitationSessionState, diag: &WorkspaceDiagnostics, probes: &[ProbeCard]) -> Vec<ProbeCard> {
    let mut indexed: Vec<(u8, usize, ProbeCard)> = probes.iter().enumerate()
        .map(|(i, p)| (probe_priority_tier(state, diag, p), i, p.clone())).collect();
    indexed.sort_by_key(|(tier, i, _)| (*tier, *i));
    indexed.into_iter().map(|(_, _, p)| p).collect()
}

/// Build a bundle of up to `size` orthogonal probes: no two share the same
/// target dimension or the same (kind, target-set) identity. The first
/// probe in `ordered` is always bundle head.
pub fn build_probe_bundle(ordered: &[ProbeCard], size: usize) -> Vec<ProbeCard> {
    let limit = if size == 0 { DEFAULT_PROBE_BUNDLE_SIZE } else { size };
    let mut bundle: Vec<ProbeCard> = Vec::new();
    let mut seen_dims: BTreeSet<String> = BTreeSet::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();
    for probe in ordered {
        if bundle.len() >= limit { break; }
        if bundle.iter().any(|p| p.id == probe.id) { continue; }
        let dim_key = probe.target_dimension.clone()
            .unwrap_or_else(|| probe.target_ids.join(","));
        let mut targets = probe.target_ids.clone();
        targets.sort();
        let key = format!("{}|{}|{}", probe.kind.slug(), dim_key, targets.join(","));
        if !seen_keys.insert(key) { continue; }
        if let Some(dim) = &probe.target_dimension
            && !seen_dims.insert(dim.clone()) { continue; }
        bundle.push(probe.clone());
    }
    bundle
}

/// Deterministically synthesise candidate probes from solver diagnostics
/// (plus LLM candidates are merged by callers via [`score_probes`]). Order
/// here is urgency order; [`score_probes`] re-ranks by Plan-Decision EIG.
pub fn synthesize_probes(state: &ElicitationSessionState, diag: &WorkspaceDiagnostics) -> Vec<ProbeCard> {
    let graph = &state.graph;
    let hyps = &state.hypotheses;
    let mut probes: Vec<ProbeCard> = Vec::new();
    // 1. TensionCloud from the top QuickXplain conflict (once per distinct conflict).
    if let Some(conflict) = diag.conflicts.first() {
        let tension_base = format!("tension_cloud-{}", conflict.members.iter().map(|m| slugify(&m.id.to_string())).collect::<Vec<_>>().join("-"));
        if !already_asked(state, &tension_base) {
        let preferred = diag.preferred_relaxation.first().map(|m| m.label.clone()).unwrap_or_else(|| conflict.members.first().map(|m| m.label.clone()).unwrap_or_default());
        let alternative = diag.alternative_relaxations.first().and_then(|r| r.first()).map(|m| m.label.clone()).unwrap_or_else(|| conflict.members.get(1).map(|m| m.label.clone()).unwrap_or_else(|| "another assumption".to_string()));
        let member_labels: Vec<String> = conflict.members.iter().map(|m| m.label.clone()).collect();
        let domains: Vec<String> = conflict.domains.iter().map(|d| format!("{d:?}")).collect();
        probes.push(base_probe(
            tension_base,
            ElicitationMoveKind::TensionCloud,
            format!("Which assumption bends? QuickXplain found a minimal conflict: {}", member_labels.join(" + ")),
            format!("Resolves a {} QuickXplain conflict across {:?} — the preferred relaxation drops '{}'.", if conflict.cross_domain { "cross-domain" } else { "single-domain" }, domains, preferred),
            &format!("Relax preferred: {preferred}"), &format!("Relax alternative: {alternative}"),
            conflict.members.iter().map(|m| m.id.to_string()).collect(), None,
            if conflict.cross_domain { 0.7 } else { 0.9 },
            member_labels.clone(), assign_tension_answers(hyps, &diag.preferred_relaxation, &diag.alternative_relaxations),
        ));
        }
    }
    // 2. BoundaryScenario from STNU squeeze / wait rules.
    if !graph.temporal_links.is_empty() && let Some(t) = &diag.temporal && (!t.squeezed_contingencies.is_empty() || !t.wait_rules.is_empty() || !t.dynamically_controllable) && !already_asked(state, "boundary_scenario-stnu-squeeze") {
            let mut evidence: Vec<String> = t.squeezed_contingencies.iter().map(|s| format!("squeezed {} declared [{:.1},{:.1}] allowed [{:.1},{:.1}]", s.link_id, s.declared.0, s.declared.1, s.allowed.0, s.allowed.1)).collect();
            evidence.extend(t.wait_rules.iter().map(|w| w.description.clone()));
            if let Some(r) = &t.violation_reason { evidence.push(r.clone()); }
            let targets: Vec<String> = t.squeezed_contingencies.iter().map(|s| s.link_id.clone()).collect();
            probes.push(base_probe(
                "boundary_scenario-stnu-squeeze".to_string(),
                ElicitationMoveKind::BoundaryScenario,
                "If the contingent lead time stretches to its upper bound, do we hold with a conditional WAIT gate / parallel fallback, or proceed on the nominal schedule?".to_string(),
                format!("STNU alert: {} squeezed contingencies, {} WAIT rules — a boundary case where surviving schedules behave differently.", t.squeezed_contingencies.len(), t.wait_rules.len()),
                "Parallel fallback / conditional WAIT gate", "Proceed on nominal schedule",
                targets, None, 1.1, evidence, assign_schedule_answers(hyps),
            ));
    }
    // 3. HiddenWarrant from open challenges / defeated justification / unexamined warrant.
    let mut warrant_candidates: Vec<String> = Vec::new();
    for a in diag.arguments.iter().filter(|a| !a.open_challenges.is_empty()) { if !warrant_candidates.contains(&a.id) { warrant_candidates.push(a.id.clone()); } }
    for a in diag.arguments.iter().filter(|a| a.label != crate::solvers::constraint_store::ArgumentLabel::In) { if !warrant_candidates.contains(&a.id) { warrant_candidates.push(a.id.clone()); } }
    for a in graph.modules.iter().flat_map(|m| &m.arguments).filter(|a| !a.warrant.trim().is_empty()) { if !warrant_candidates.contains(&a.id) { warrant_candidates.push(a.id.clone()); } }
    let warrant_pick = warrant_candidates.iter().find(|id| !already_asked(state, &format!("hidden_warrant-{}", slugify(id)))).cloned();
    if let Some(arg_id) = warrant_pick {
        let arg = graph.modules.iter().flat_map(|m| &m.arguments).find(|a| a.id == arg_id);
        let acceptance = diag.arguments.iter().find(|a| a.id == arg_id);
        let mut evidence: Vec<String> = Vec::new();
        if let Some(acc) = acceptance {
            evidence.extend(acc.open_challenges.iter().map(|c| format!("open challenge: {c}")));
            if !acc.defeaters.is_empty() { evidence.push(format!("defeated by {}", acc.defeaters.join(", "))); }
        }
        if let Some(a) = arg { if !a.warrant.trim().is_empty() { evidence.push(format!("warrant: {}", a.warrant)); } evidence.extend(a.undercutters.iter().map(|u| format!("undercutter: {u}"))); }
        let claim = arg.map(|a| truncate(&a.claim, 160)).unwrap_or_else(|| arg_id.clone());
        let warrant_text = arg.filter(|a| !a.warrant.trim().is_empty()).map(|a| truncate(&a.warrant, 160)).unwrap_or_else(|| "the unspoken assumption linking its grounds to its claim".to_string());
        probes.push(base_probe(
            format!("hidden_warrant-{}", slugify(&arg_id)),
            ElicitationMoveKind::HiddenWarrant,
            format!("What must be true for '{claim}' to hold — what breaks if this warrant fails: {warrant_text}?"),
            "Surfaces an unspoken Toulmin warrant / open Pollock undercutter before it silently invalidates the plan.".to_string(),
            "Warrant holds; proceed on this claim", "Warrant fails; add a spike or fallback",
            vec![arg_id.clone()], None, 1.05, evidence, assign_warrant_answers(graph, hyps, &arg_id),
        ));
    }
    // 4. ExpandedTradeoff from the worst border state, or calibration of any
    // provisional (unconfirmed) border ceiling. Up to two distinct borders
    // are synthesised so calibration of a second provisional border can
    // ride along in the same turn bundle.
    let is_provisional = |b: &BorderStatus| graph.resource_borders.iter().find(|x| x.id == b.id).is_some_and(|x| x.provisional);
    let mut border_picks: Vec<&BorderStatus> = Vec::new();
    for want in [BorderState::Overrun, BorderState::TailRisk, BorderState::Stretch] {
        for b in diag.resource_borders.iter().filter(|b| b.state == want) {
            if border_picks.len() < 2 && !border_picks.iter().any(|p| p.id == b.id) && !already_asked(state, &format!("expanded_tradeoff-{}", slugify(&b.id))) {
                border_picks.push(b);
            }
        }
    }
    for b in diag.resource_borders.iter().filter(|b| is_provisional(b)) {
        if border_picks.len() < 2 && !border_picks.iter().any(|p| p.id == b.id) && !already_asked(state, &format!("expanded_tradeoff-{}", slugify(&b.id))) {
            border_picks.push(b);
        }
    }
    for b in border_picks {
        let provisional = is_provisional(b);
        let calibration = provisional && !matches!(b.state, BorderState::Overrun | BorderState::TailRisk | BorderState::Stretch);
        let a_label = format!("Keep {} ceiling ({:.2} {}); swap a cheaper/simpler option", b.label, b.ceiling, b.unit);
        let b_label = match (b.hard_limit, b.stretch_ceiling) {
            (_, Some(stretch)) if !b.hard_limit => format!("Use stretch ceiling ({:.2} {})", stretch, b.unit),
            (true, Some(stretch)) => format!("Raise {} ceiling toward stretch ({:.2} {})", b.label, stretch, b.unit),
            _ => format!("Raise {} ceiling (accept the budget change)", b.label),
        };
        let question = if calibration {
            format!("Confirm the {} ceiling ({:.2} {}): it is currently a provisional, unconfirmed value — keep it, or move it?", b.label, b.ceiling, b.unit)
        } else {
            format!("{} is in state {:?} (ceiling {:.2} {}): keep the ceiling and rebalance, or move the ceiling?", b.label, b.state, b.ceiling, b.unit)
        };
        let rationale = if calibration {
            format!("Border '{}' carries a provisional ceiling ({:.2} {}) that no user turn has confirmed yet — calibrate it before relying on it (state {:?}).", b.label, b.ceiling, b.unit, b.state)
        } else {
            format!("Border {:?}: cheapest feasible {} / robust upper {} vs ceiling {:.2} {} — a tail-risk tradeoff.", b.state, fmt_opt_f64(b.min_feasible_lower), fmt_opt_f64(b.min_feasible_upper), b.ceiling, b.unit)
        };
        let mut evidence = vec![format!("{:?} on {}: min_feasible={} upper_at_min={} min_feasible_upper={} ceiling={:.2}", b.state, b.label, fmt_opt_f64(b.min_feasible_lower), fmt_opt_f64(b.upper_at_min), fmt_opt_f64(b.min_feasible_upper), b.ceiling)];
        if provisional { evidence.push("provisional=true (unconfirmed ceiling)".to_string()); }
        probes.push(base_probe(
            format!("expanded_tradeoff-{}", slugify(&b.id)),
            ElicitationMoveKind::ExpandedTradeoff,
            question,
            rationale,
            &a_label, &b_label, vec![b.id.clone()], None, 1.0,
            evidence,
            assign_border_answers(graph, hyps, &b.id, b.ceiling),
        ));
    }
    // 5. BoundaryScenarios from unprobed graph scenarios: veto-invariant
    // scenarios first (they are tier-0 cruxes), then the first ordinary
    // scenario — up to two, so a veto and a second boundary case can bundle.
    // Confirmed (user-stated) scenarios and near-duplicates of an already
    // emitted scenario are never re-queued (P1-4 duplicate veto spam).
    let mut scenario_order: Vec<&ScenarioTest> = graph.scenarios.iter().filter(|s| s.is_veto_invariant).collect();
    scenario_order.extend(graph.scenarios.iter().filter(|s| !s.is_veto_invariant));
    let mut scenarios_emitted = 0usize;
    let mut emitted_scenarios: Vec<&ScenarioTest> = Vec::new();
    for sc in scenario_order {
        if scenarios_emitted >= 2 { break; }
        if scenario_confirmed(state, &sc.id) { continue; }
        if emitted_scenarios.iter().any(|e| scenarios_duplicate(e, sc)) { continue; }
        let base = format!("boundary_scenario-{}", slugify(&sc.id));
        if already_asked(state, &base) { continue; }
        probes.push(base_probe(
            base, ElicitationMoveKind::BoundaryScenario,
            format!("Boundary case: when {} — must the outcome '{}' hold as a veto invariant?", truncate(&sc.stimulus, 200), truncate(&sc.expected_outcome, 160)),
            format!("Kruchten +1 scenario '{}' where surviving plans may rule differently.", sc.id),
            "Must hold (veto invariant)", "Depends on context",
            vec![sc.id.clone()], None, 1.15,
            vec![format!("scenario {} context: {}", sc.id, truncate(&sc.context, 160))],
            BTreeMap::new(),
        ));
        emitted_scenarios.push(sc);
        scenarios_emitted += 1;
    }
    // 6. SpaceSplitters over wide-open morphological dimensions.
    if let Some(field) = &graph.morphology {
        for d in &field.dimensions {
            if graph.morphology_commitments.locked.contains_key(&d.id) { continue; }
            let brave: Vec<String> = diag.morphology.as_ref().and_then(|m| m.brave.get(&d.id)).cloned().unwrap_or_else(|| d.options.clone());
            if brave.len() <= 1 { continue; }
            let split_at = brave.len().div_ceil(2);
            let side_a: Vec<String> = brave[..split_at].to_vec();
            let side_b: Vec<String> = brave[split_at..].to_vec();
            let surviving = diag.morphology.as_ref().map(|m| m.feasibility_surviving).unwrap_or(0);
            let base = splitter_probe_id(&d.id, &brave);
            if splitter_asked(state, &d.id, &brave) { continue; }
            probes.push(base_probe(
                base,
                ElicitationMoveKind::SpaceSplitter,
                format!("Which side of '{}' ({}) should we explore: {} — or {}?", d.label, d.id, side_a.join(" / "), side_b.join(" / ")),
                format!("Splits {} surviving morphological configurations; '{}' still has {} viable options.", surviving, d.id, brave.len()),
                &side_a.join(" / "), &side_b.join(" / "),
                vec![d.id.clone()], Some(d.id.clone()), 1.0,
                vec![format!("{d_id} brave=[{opts}]", d_id = d.id, opts = brave.join(", "))],
                assign_splitter_answers(hyps, &d.id, &side_a),
            ));
        }
    }
    // 7. SpaceSplitters over unresolved module decisions (non-morphology graphs).
    let morph_dims: BTreeSet<&str> = graph.morphology.as_ref().map(|f| f.dimensions.iter().map(|d| d.id.as_str()).collect()).unwrap_or_default();
    for module in &graph.modules {
        for dec in &module.decisions {
            if dec.status == DecisionStatus::Locked || dec.candidates.len() <= 1 || morph_dims.contains(dec.id.as_str()) { continue; }
            let split_at = dec.candidates.len().div_ceil(2);
            let side_a: Vec<String> = dec.candidates[..split_at].to_vec();
            let side_b: Vec<String> = dec.candidates[split_at..].to_vec();
            let base = splitter_probe_id(&dec.id, &dec.candidates);
            if splitter_asked(state, &dec.id, &dec.candidates) { continue; }
            probes.push(base_probe(
                base,
                ElicitationMoveKind::SpaceSplitter,
                format!("Which way on decision '{}': {} — or {}?", dec.title, side_a.join(" / "), side_b.join(" / ")),
                format!("Unresolved decision in module {} with {} candidates.", module.id, dec.candidates.len()),
                &side_a.join(" / "), &side_b.join(" / "), vec![dec.id.clone()], Some(dec.id.clone()), 1.0,
                vec![format!("decision {} candidates=[{}]", dec.id, dec.candidates.join(", "))],
                assign_splitter_answers(hyps, &dec.id, &side_a),
            ));
        }
    }
    // Dedup by id, first (most urgent) wins.
    let mut seen = BTreeSet::new();
    probes.retain(|p| seen.insert(p.id.clone()));
    probes
}

// ---------------------------------------------------------------------------
// EIG scoring, behavioral-divergence stopping, turn application
// ---------------------------------------------------------------------------

fn sanitized_observations(hyps: &[Hypothesis], obs: &[Observation]) -> Vec<Observation> {
    obs.iter().filter(|o| hyps.iter().any(|h| h.answer_model.get(&o.question_id).is_some_and(|m| m.contains_key(&o.answer)))).cloned().collect()
}

/// Score candidate probes with the `solvers::eig` kernel: each card's
/// `predicted_answers` becomes a deterministic answer model over a cloned
/// hypothesis set, questions are ranked by Plan-Decision EIG per unit
/// cognitive cost (`plan_next_probe`), and cards are annotated in place
/// with `eig_bits` / `plan_eig_bits` / `eig_per_cost`. Already-asked probes
/// are dropped. With no hypotheses, synthesis urgency order is preserved.
pub fn score_probes(state: &ElicitationSessionState, candidates: Vec<ProbeCard>) -> Vec<ProbeCard> {
    let asked = asked_probe_ids(state);
    let mut cards: Vec<ProbeCard> = candidates.into_iter().filter(|c| !asked.contains(&c.id)).collect();
    for c in &mut cards { c.sanitize(); }
    if state.hypotheses.is_empty() || cards.is_empty() { return cards; }
    let mut hyps = state.hypotheses.clone();
    for card in &cards {
        if card.predicted_answers.is_empty() { continue; }
        for h in &mut hyps {
            if let Some(ans) = card.predicted_answers.get(&h.id) {
                h.answer_model.insert(card.id.clone(), BTreeMap::from([(ans.clone(), 1.0)]));
            }
        }
    }
    let questions: Vec<CandidateQuestion> = cards.iter().map(|c| CandidateQuestion { id: c.id.clone(), cost: c.cognitive_cost }).collect();
    let obs = sanitized_observations(&hyps, &state.observations());
    let Ok(step) = plan_next_probe(&hyps, &questions, &obs, ElicitationConfig::default()) else {
        return cards;
    };
    let scores: BTreeMap<String, (f64, f64, f64)> = step.ranked.iter().map(|s| (s.question_id.clone(), (s.eig_bits, s.plan_eig_bits, s.eig_per_cost))).collect();
    for c in &mut cards {
        if let Some((eig, plan_eig, per_cost)) = scores.get(&c.id) { c.eig_bits = Some(*eig); c.plan_eig_bits = Some(*plan_eig); c.eig_per_cost = Some(*per_cost); }
    }
    let mut by_id: BTreeMap<String, ProbeCard> = cards.into_iter().map(|c| (c.id.clone(), c)).collect();
    let mut ranked: Vec<ProbeCard> = Vec::new();
    for s in &step.ranked { if let Some(c) = by_id.remove(&s.question_id) { ranked.push(c); } }
    ranked.extend(by_id.into_values());
    ranked
}

fn merge_predicted(state: &mut ElicitationSessionState, probe: &ProbeCard) {
    for h in &mut state.hypotheses {
        if let Some(ans) = probe.predicted_answers.get(&h.id) {
            h.answer_model.insert(probe.id.clone(), BTreeMap::from([(ans.clone(), 1.0)]));
        }
    }
}

/// True while core elicitation cruxes remain unprobed: a morphological
/// dimension whose current surviving brave set (>1 options) has not been
/// split yet, a provisional border no tradeoff probe has targeted yet, or
/// an unasked veto-invariant scenario. While any holds, STOP is suppressed
/// (behavioral convergence on archetype identity alone is not enough).
fn has_unprobed_cruxes(state: &ElicitationSessionState, diag: &WorkspaceDiagnostics) -> bool {
    if let Some(m) = &diag.morphology {
        for (dim, brave) in &m.brave {
            if brave.len() > 1
                && !state.graph.morphology_commitments.locked.contains_key(dim)
                && !splitter_asked(state, dim, brave)
            {
                return true;
            }
        }
    } else if let Some(field) = &state.graph.morphology {
        for d in &field.dimensions {
            if d.options.len() > 1
                && !state.graph.morphology_commitments.locked.contains_key(&d.id)
                && !splitter_asked(state, &d.id, &d.options)
            {
                return true;
            }
        }
    }
    for b in &state.graph.resource_borders {
        if b.provisional && !already_asked(state, &format!("expanded_tradeoff-{}", slugify(&b.id))) {
            return true;
        }
    }
    for sc in &state.graph.scenarios {
        if sc.is_veto_invariant && !scenario_confirmed(state, &sc.id) && !already_asked(state, &format!("boundary_scenario-{}", slugify(&sc.id))) {
            return true;
        }
    }
    if let Some(conflict) = diag.conflicts.first() {
        let tension_base = format!("tension_cloud-{}", conflict.members.iter().map(|m| slugify(&m.id.to_string())).collect::<Vec<_>>().join("-"));
        if !already_asked(state, &tension_base) { return true; }
    }
    if !state.graph.temporal_links.is_empty()
        && let Some(t) = &diag.temporal
        && (!t.squeezed_contingencies.is_empty() || !t.wait_rules.is_empty() || !t.dynamically_controllable)
        && !already_asked(state, "boundary_scenario-stnu-squeeze")
    {
        return true;
    }
    false
}

/// Is this synthesized card a crux probe (tension / STNU / unprobed
/// splitter / provisional- or at-risk-border calibration / unasked veto
/// scenario)? Used to guarantee a candidate exists whenever STOP is
/// suppressed by unprobed cruxes.
fn is_crux_probe(state: &ElicitationSessionState, probe: &ProbeCard) -> bool {
    match probe.kind {
        ElicitationMoveKind::SpaceSplitter => true,
        ElicitationMoveKind::TensionCloud => true,
        ElicitationMoveKind::ExpandedTradeoff => probe.target_ids.iter().any(|t| state.graph.resource_borders.iter().any(|b| &b.id == t && b.provisional)),
        ElicitationMoveKind::BoundaryScenario => (is_stnu_probe(probe) && !state.graph.temporal_links.is_empty())
            || probe.target_ids.iter().any(|t| state.graph.scenarios.iter().any(|s| &s.id == t && s.is_veto_invariant && !scenario_confirmed(state, &s.id))),
        ElicitationMoveKind::HiddenWarrant => false,
    }
}

fn finish_probe_selection(state: &mut ElicitationSessionState, chosen: ProbeCard, ranked: Vec<ProbeCard>, divergence: f64, plan_mass: BTreeMap<String, f64>) -> ProbeSelection {
    let bundle = build_probe_bundle(&ranked, state.probe_bundle_size);
    for probe in &bundle { merge_predicted(state, probe); }
    state.pending_probe = Some(chosen.clone());
    state.pending_probe_bundle = bundle.clone();
    state.stopped = false;
    state.stop_reason = None;
    state.divergence = Some(divergence);
    ProbeSelection { probe: Some(chosen), probe_bundle: bundle, ranked, stopped: false, stop_reason: String::new(), divergence, plan_mass }
}

fn finish_stop_selection(state: &mut ElicitationSessionState, reason: String, ranked: Vec<ProbeCard>, divergence: f64, plan_mass: BTreeMap<String, f64>) -> ProbeSelection {
    state.pending_probe = None;
    state.pending_probe_bundle = Vec::new();
    state.stopped = true;
    state.stop_reason = Some(reason.clone());
    state.divergence = Some(divergence);
    ProbeSelection { probe: None, probe_bundle: Vec::new(), ranked, stopped: true, stop_reason: reason, divergence, plan_mass }
}

/// Select the next probe (or STOP). Runs behavioral-divergence stopping
/// first: when all surviving hypotheses induce the same winning plan (or
/// residual divergence is within tolerance), further questions cannot
/// change behavior, so we stop instead of asking. On success the chosen
/// card becomes `state.pending_probe` and its predicted answers are merged
/// into the hypothesis answer models for later posterior filtering.
pub fn select_next_probe(state: &mut ElicitationSessionState) -> ProbeSelection {
    if state.diagnostics.is_none() { state.diagnostics = Some(WorkspaceSolver::new().analyze(&state.graph)); }
    let diag = state.diagnostics.clone().expect("diagnostics just ensured");
    let unprobed_cruxes = has_unprobed_cruxes(state, &diag);
    let mut divergence = 0.0f64;
    let mut plan_mass: BTreeMap<String, f64> = BTreeMap::new();
    if !state.hypotheses.is_empty() {
        let obs = sanitized_observations(&state.hypotheses, &state.observations());
        if let Ok(weights) = posterior_weights(&state.hypotheses, &obs, ElicitationConfig::default().min_likelihood) {
            let stopping: StoppingDecision = behavioral_divergence(&state.hypotheses, &weights, ElicitationConfig::default().divergence_tolerance);
            divergence = stopping.divergence;
            plan_mass = stopping.plan_mass.clone();
            state.divergence = Some(divergence);
            if stopping.halt && unprobed_cruxes {
                // STOP suppressed: core dimensions or provisional borders
                // remain unprobed; fall through to normal selection below.
            } else if stopping.halt {
                // Behavioral convergence stops *plan-selection* probing (space
                // splitters), but solver-diagnostic probes (tensions, open
                // warrants, border tail risks, boundary scenarios) can still
                // change the compiled spec (vetoes, spikes, relaxations) even
                // when the archetype is settled. Surface those first; stop
                // only when none remain unasked.
                let mut diagnostic: Vec<ProbeCard> = synthesize_probes(state, &diag)
                    .into_iter()
                    .filter(|p| p.kind != ElicitationMoveKind::SpaceSplitter)
                    .collect();
                let mut seen_ids: BTreeSet<String> = diagnostic.iter().map(|p| p.id.clone()).collect();
                for cand in state.candidate_probes.iter().cloned() {
                    if cand.kind != ElicitationMoveKind::SpaceSplitter && seen_ids.insert(cand.id.clone()) {
                        diagnostic.push(cand);
                    }
                }
                let asked = asked_probe_ids(state);
                diagnostic.retain(|p| !asked.contains(&p.id));
                // P1-4: STNU/WAIT probes only on graphs with temporal links.
                if state.graph.temporal_links.is_empty() {
                    diagnostic.retain(|p| !is_stnu_probe(p));
                }
                if !diagnostic.is_empty() {
                    let scored = score_probes(state, diagnostic);
                    let ordered = order_by_priority(state, &diag, &scored);
                    let chosen = ordered[0].clone();
                    return finish_probe_selection(state, chosen, ordered, divergence, plan_mass);
                }
                return finish_stop_selection(state, stopping.reason.clone(), vec![], divergence, plan_mass);
            }
        }
    } else if let Some(m) = &diag.morphology && !m.feasibility_count_capped && m.feasibility_surviving == 1 && !unprobed_cruxes {
            let reason = "Exactly one feasible morphological configuration survives: further probing cannot split the space.".to_string();
            state.divergence = Some(0.0);
            return finish_stop_selection(state, reason, vec![], 0.0, plan_mass);
    }
    let mut candidates = synthesize_probes(state, &diag);
    candidates.extend(state.candidate_probes.iter().cloned());
    // P1-4: LLM-proposed STNU/WAIT-gate probes are dropped entirely when
    // the graph has no temporal links (e.g. a game design doc).
    if state.graph.temporal_links.is_empty() {
        candidates.retain(|p| !is_stnu_probe(p));
    }
    let mut seen_ids = BTreeSet::new();
    candidates.retain(|c| seen_ids.insert(c.id.clone()));
    // Phase 2.1b priority ordering: tier-0 cruxes (unasked veto scenarios,
    // active QuickXplain conflicts, STNU squeezes) and provisional-border
    // calibration are ordered AHEAD of secondary dimension re-splits
    // (tier 4), preserving EIG ranking within each tier. The head probe is
    // then bundled with up to `probe_bundle_size - 1` further orthogonal
    // probes so a single turn can surface several cruxes at once.
    let crux_candidates: Vec<ProbeCard> = candidates.iter().filter(|p| is_crux_probe(state, p)).cloned().collect();
    let ranked = score_probes(state, candidates);
    if ranked.is_empty() {
        // STOP gated behind unprobed cruxes: crux probes are synthesized
        // above, so if scoring/filtering emptied the ranked list while
        // cruxes remain, emit the first crux candidate directly.
        if !crux_candidates.is_empty() {
            let ordered = order_by_priority(state, &diag, &crux_candidates);
            let chosen = ordered[0].clone();
            return finish_probe_selection(state, chosen, ordered, divergence, plan_mass);
        }
        let reason = "No remaining candidate probes: surviving space is fully probed or forced.".to_string();
        return finish_stop_selection(state, reason, ranked, divergence, plan_mass);
    }
    if !unprobed_cruxes && !state.hypotheses.is_empty() && ranked[0].plan_eig_bits.is_some_and(|e| e < MIN_PLAN_EIG_BITS) {
        let reason = "No remaining probe discriminates between winning plans (Plan-Decision EIG below threshold): behavioral convergence — route open items to a scout or spike.".to_string();
        return finish_stop_selection(state, reason, ranked, divergence, plan_mass);
    }
    let ordered = order_by_priority(state, &diag, &ranked);
    let chosen = ordered[0].clone();
    finish_probe_selection(state, chosen, ordered, divergence, plan_mass)
}

/// Re-analyse with the unified solver, store diagnostics, and select the
/// next probe (updating `pending_probe` / `stopped`).
pub fn refresh_session(state: &mut ElicitationSessionState) -> ProbeSelection {
    let diag = WorkspaceSolver::new().analyze(&state.graph);
    state.diagnostics = Some(diag);
    select_next_probe(state)
}

fn derive_choice(answer: &str) -> (ExpandedChoice, Option<String>, Option<String>) {
    let lower = answer.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let prefers = |letter: &str| -> bool {
        tokens.windows(2).any(|w| w[0] == "prefer" && w[1] == letter)
            || tokens.iter().any(|t| **t == format!("prefer{letter}"))
    };
    if lower.contains("roughly equal") || lower.contains("both acceptable") { (ExpandedChoice::RoughlyEqual, None, None) }
    else if lower.contains("depends") { (ExpandedChoice::DependsOn, Some(answer.to_string()), None) }
    else if lower.contains("defer") || lower.contains("don't know") || lower.contains("do not know") || lower.contains("spike") { (ExpandedChoice::DeferToSpike, None, Some(answer.to_string())) }
    else if prefers("b") { (ExpandedChoice::PreferB, None, None) }
    else if prefers("a") { (ExpandedChoice::PreferA, None, None) }
    // Explicit fallback: unparseable free text must NOT be fabricated into
    // a preference. RoughlyEqual records "no usable signal" honestly.
    else { (ExpandedChoice::RoughlyEqual, None, None) }
}

fn derive_observation(pending: &Option<ProbeCard>, answer: &str, diff: &GraphDiff) -> Option<String> {
    let probe = pending.as_ref()?;
    let normalized: String = answer.trim().to_ascii_lowercase().chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else if c.is_whitespace() || c == '-' { '_' } else { ' ' }).collect::<String>().split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_");
    if probe.predicted_answers.values().any(|v| v == &normalized) { return Some(normalized); }
    // Canonical answer-token pair per probe kind, so free-text and
    // expanded-choice answers update the posterior for every probe type
    // (not just splitters):
    //   PreferA -> pair[0], PreferB -> pair[1],
    //   DependsOn -> boundary pair[1] ("depends"),
    //   DeferToSpike -> hidden-warrant pair[1] ("warrant_fails": spike/fallback).
    let pair: (&str, &str) = match probe.kind {
        ElicitationMoveKind::SpaceSplitter => ("side_a", "side_b"),
        ElicitationMoveKind::TensionCloud => ("relax_preferred", "relax_alternative"),
        ElicitationMoveKind::HiddenWarrant => ("warrant_holds", "warrant_fails"),
        ElicitationMoveKind::ExpandedTradeoff => ("keep_ceiling", "raise_ceiling"),
        ElicitationMoveKind::BoundaryScenario => ("must_hold", "depends"),
    };
    let (choice, _, _) = derive_choice(answer);
    match choice {
        ExpandedChoice::PreferA => return Some(pair.0.to_string()),
        ExpandedChoice::PreferB => return Some(pair.1.to_string()),
        ExpandedChoice::DependsOn if probe.kind == ElicitationMoveKind::BoundaryScenario => return Some(pair.1.to_string()),
        ExpandedChoice::DeferToSpike if probe.kind == ElicitationMoveKind::HiddenWarrant => return Some(pair.1.to_string()),
        _ => {}
    }
    // Descriptive free text: score significant tokens of each option label
    // against the answer; the strictly-better-matching side wins.
    let answer_lower = answer.to_ascii_lowercase();
    let label_score = |label: &str| -> usize {
        label.to_ascii_lowercase()
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|w| w.len() >= 3)
            .filter(|w| answer_lower.contains(w))
            .count()
    };
    let (score_a, score_b) = (label_score(&probe.option_a_label), label_score(&probe.option_b_label));
    if score_a > score_b && score_a > 0 { return Some(pair.0.to_string()); }
    if score_b > score_a && score_b > 0 { return Some(pair.1.to_string()); }
    // Free-text answers often name an option id from one side verbatim
    // ("PreferA — integrated_single_point") even when the LLM diff forgot
    // to lock it; derive the observation directly from the answer text.
    if probe.kind == ElicitationMoveKind::SpaceSplitter {
        let mentions_side = |label: &str| label.split(" / ").map(|o| o.trim().to_ascii_lowercase()).any(|o| !o.is_empty() && answer_lower.contains(&o));
        if mentions_side(&probe.option_a_label) { return Some("side_a".to_string()); }
        if mentions_side(&probe.option_b_label) { return Some("side_b".to_string()); }
    }
    if probe.kind == ElicitationMoveKind::SpaceSplitter
        && let Some(dim) = &probe.target_dimension
        && let Some(opt) = diff.locked_add.get(dim)
    {
        let in_side = |label: &str| label.split(" / ").map(str::trim).any(|o| o == opt.as_str());
        if in_side(&probe.option_a_label) { return Some("side_a".to_string()); }
        if in_side(&probe.option_b_label) { return Some("side_b".to_string()); }
        return Some(opt.clone());
    }
    None
}

/// Set-based narrowing plan for a SpaceSplitter answered PreferA/PreferB:
/// (dimension, chosen-side options, other-side options). Only options that
/// actually exist on the target dimension (or decision candidate list)
/// count; free-text LLM labels do not.
fn splitter_narrowing_plan(state: &ElicitationSessionState, pending: Option<&ProbeCard>, choice: ExpandedChoice) -> Option<(String, Vec<String>, Vec<String>)> {
    let probe = pending?;
    if probe.kind != ElicitationMoveKind::SpaceSplitter { return None; }
    let (chosen_label, other_label) = match choice {
        ExpandedChoice::PreferA => (&probe.option_a_label, &probe.option_b_label),
        ExpandedChoice::PreferB => (&probe.option_b_label, &probe.option_a_label),
        _ => return None,
    };
    let dim = probe.target_dimension.clone()?;
    let parse = |label: &str| label.split(" / ").map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect::<Vec<String>>();
    let valid: Vec<String> = if let Some(field) = &state.graph.morphology && field.dimensions.iter().any(|d| d.id == dim) {
        field.dimensions.iter().find(|d| d.id == dim).map(|d| d.options.clone()).unwrap_or_default()
    } else {
        state.graph.modules.iter().flat_map(|m| &m.decisions).find(|d| d.id == dim).map(|d| d.candidates.clone()).unwrap_or_default()
    };
    if valid.is_empty() { return None; }
    let chosen: Vec<String> = parse(chosen_label).into_iter().filter(|t| valid.contains(t)).collect();
    let other: Vec<String> = parse(other_label).into_iter().filter(|t| valid.contains(t)).collect();
    if chosen.is_empty() { return None; }
    Some((dim, chosen, other))
}

/// Apply set-based narrowing: a multi-option chosen side eliminates the
/// other side's options (single-option Empirical nogoods) WITHOUT locking;
/// only a single remaining option becomes a lock.
fn apply_splitter_narrowing(state: &mut ElicitationSessionState, dim: &str, chosen: &[String], other: &[String], probe_id: &str) -> Vec<String> {
    let is_morph_dim = state.graph.morphology.as_ref().is_some_and(|f| f.dimensions.iter().any(|d| d.id == dim));
    if is_morph_dim {
        if chosen.len() == 1 {
            state.graph.morphology_commitments.locked.insert(dim.to_string(), chosen[0].clone());
            return vec![format!("lock+ {dim}={} (splitter narrowed to one option)", chosen[0])];
        }
        state.graph.morphology_commitments.locked.remove(dim);
        let mut notes = Vec::new();
        for opt in other {
            let nogood = NaryIncompatibility {
                options: vec![ChoiceRef { dimension: dim.to_string(), option: opt.clone() }],
                layer: ConsistencyLayer::Empirical,
                reason: format!("Eliminated by {probe_id}: user chose the other side of the splitter"),
            };
            if !state.graph.morphology_commitments.nogoods.contains(&nogood) {
                state.graph.morphology_commitments.nogoods.push(nogood);
            }
            notes.push(format!("eliminate {dim}={opt} (set-based narrowing; {chosen:?} still viable, none locked)"));
        }
        return notes;
    }
    // Decision-target splitter: prune candidates to the chosen side.
    for module in &mut state.graph.modules {
        for dec in &mut module.decisions {
            if dec.id == dim {
                dec.candidates.retain(|c| chosen.contains(c));
                if chosen.len() == 1 {
                    dec.selected = Some(chosen[0].clone());
                    dec.status = DecisionStatus::Locked;
                }
                return vec![format!("decision~ {dim} candidates narrowed to [{}]", chosen.join(", "))];
            }
        }
    }
    vec![]
}

/// Was a bundled (non-primary) probe actually addressed by this answer /
/// diff? Bundled probes count as asked only when addressed, so a
/// splitter bundled alongside a veto probe is not silently swallowed
/// when the user only answered the veto.
fn bundle_probe_addressed(probe: &ProbeCard, answer: &str, diff: &GraphDiff) -> bool {
    let lower = answer.to_ascii_lowercase();
    let mentions = |token: &str| -> bool {
        let t = token.trim().to_ascii_lowercase();
        t.len() >= 3 && lower.contains(&t)
    };
    match probe.kind {
        ElicitationMoveKind::SpaceSplitter => {
            if probe.target_dimension.as_ref().is_some_and(|d| diff.locked_add.contains_key(d)) { return true; }
            if probe.target_dimension.as_ref().is_some_and(|d| diff.nogoods_add.iter().any(|n| n.options.iter().any(|o| &o.dimension == d))) { return true; }
            if probe.target_dimension.as_ref().is_some_and(|d| mentions(d) || mentions(&format!("{d}={}", probe.option_a_label))) { return true; }
            probe.option_a_label.split(" / ").chain(probe.option_b_label.split(" / ")).any(mentions)
        }
        ElicitationMoveKind::ExpandedTradeoff => {
            diff.borders_add.iter().chain(diff.borders_update.iter()).any(|b| probe.target_ids.contains(&b.id))
                || probe.target_ids.iter().any(|t| mentions(t))
                || mentions(&probe.option_a_label) || mentions(&probe.option_b_label)
        }
        ElicitationMoveKind::BoundaryScenario => {
            diff.scenarios_add.iter().any(|s| probe.target_ids.contains(&s.id))
                || probe.target_ids.iter().any(|t| mentions(t))
                || probe.solver_evidence.iter().any(|e| e.split_whitespace().filter(|w| w.len() >= 5).filter(|w| mentions(w)).count() >= 2)
        }
        ElicitationMoveKind::TensionCloud => lower.contains("relax") || probe.target_ids.iter().any(|t| mentions(t)),
        ElicitationMoveKind::HiddenWarrant => lower.contains("warrant") || probe.target_ids.iter().any(|t| mentions(t)),
    }
}

/// Apply one user answer + LLM diff, record the turn (including a
/// `ProbeResponse` in the graph's probe history for the compilers), refresh
/// solver diagnostics, and select the next probe.
pub fn apply_turn(state: &mut ElicitationSessionState, answer: &str, mut diff: GraphDiff) -> ProbeSelection {
    let pending = state.pending_probe.clone();
    // Bundled orthogonal probes shown this turn count as asked once the
    // (bundle-aware) answer/diff actually addressed them, even though
    // only the primary probe drives deterministic narrowing /
    // probe_history. This lets a 5-turn budget surface splitter + veto +
    // calibration cruxes in the first turn or two without swallowing a
    // bundled probe the user never answered.
    let bundle_probes = state.pending_probe_bundle.clone();
    let mut bundle_ids: Vec<String> = Vec::new();
    if let Some(p) = &pending { bundle_ids.push(p.id.clone()); }
    for probe in &bundle_probes {
        if pending.as_ref().is_some_and(|p| p.id == probe.id) { continue; }
        if bundle_probe_addressed(probe, answer, &diff) { bundle_ids.push(probe.id.clone()); }
    }
    let (choice, depends, spike) = derive_choice(answer);
    // Set-based narrowing (SBCE): a PreferA/PreferB answer to a splitter
    // with a multi-option side must not be collapsed to a premature single
    // lock by the LLM diff. Strip any such lock and narrow deterministically.
    let narrowing = splitter_narrowing_plan(state, pending.as_ref(), choice);
    if let Some((dim, _, _)) = &narrowing { diff.locked_add.remove(dim); }
    let mut summary = apply_diff(state, &diff);
    if let Some((dim, chosen, other)) = &narrowing {
        let probe_id = pending.as_ref().map(|p| p.id.as_str()).unwrap_or("splitter");
        summary.extend(apply_splitter_narrowing(state, dim, chosen, other, probe_id));
    }
    // A PreferA/PreferB answer to a border tradeoff confirms that ceiling:
    // clear its provisional flag even if the LLM diff forgot to upsert it.
    if pending.as_ref().is_some_and(|p| p.kind == ElicitationMoveKind::ExpandedTradeoff)
        && matches!(choice, ExpandedChoice::PreferA | ExpandedChoice::PreferB)
    {
        let targets = pending.as_ref().map(|p| p.target_ids.clone()).unwrap_or_default();
        for border in &mut state.graph.resource_borders {
            if targets.contains(&border.id) && border.provisional {
                border.provisional = false;
                summary.push(format!("border~ {} provisional cleared (tradeoff confirmed)", border.id));
            }
        }
    }
    if let Some(p) = &pending {
        state.graph.probe_history.push(ProbeResponse {
            probe_id: p.id.clone(), target_node_ids: p.target_ids.clone(), choice,
            strength: RelativeOddsBand::Noticeable3x, depends_condition: depends,
            spike_question: spike, bucket_allocation: None, notes: answer.to_string(),
        });
    }
    let observation = derive_observation(&pending, answer, &diff);
    let turn_no = state.turn_history.len();
    state.turn_history.push(SessionTurn {
        turn: turn_no, user_answer: answer.to_string(),
        probe_id: pending.as_ref().map(|p| p.id.clone()), probe_ids: bundle_ids, probe_kind: pending.as_ref().map(|p| p.kind),
        observation_answer: observation, diff_summary: summary, diagnostics_summary: vec![], recommended_probe_id: None,
    });
    let selection = refresh_session(state);
    if let Some(last) = state.turn_history.last_mut() {
        last.recommended_probe_id = selection.probe.as_ref().map(|p| p.id.clone());
        last.diagnostics_summary = state.diagnostics.as_ref().map(|d| d.issues.clone()).unwrap_or_default();
    }
    selection
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epistemic::CredalInterval;
    use crate::morphology::{ChoiceRef, ConsistencyLayer, MorphologyCommitments};
    use crate::solvers::eig::Hypothesis as EigHypothesis;
    use crate::solvers::stnu::LinkKind;

    fn pack() -> DomainPack {
        DomainPack {
            id: "hardware-design".to_string(), name: "Hardware Systems".to_string(),
            summary: "SBCE hardware".to_string(), local_only_default: false,
            framing: BTreeMap::from([("exploration_noun".to_string(), "Envelope".to_string())]),
            default_borders: vec![
                crate::domains::DomainBorderSeed { id: "unit_bom_usd".to_string(), label: "Target Unit BOM Cost".to_string(), unit: "USD".to_string(), hard_limit: true },
                crate::domains::DomainBorderSeed { id: "schedule_days".to_string(), label: "Bring-Up Horizon".to_string(), unit: "days".to_string(), hard_limit: true },
            ],
            morphological_seed_dimensions: vec![
                crate::domains::DomainDimensionSeed { id: "power_architecture".to_string(), label: "Power Source".to_string(), description: "Primary cell chemistry".to_string() },
                crate::domains::DomainDimensionSeed { id: "compute_and_rf".to_string(), label: "Compute & RF".to_string(), description: "Radio choice".to_string() },
            ],
            scouts: BTreeMap::new(), compilers: BTreeMap::new(),
        }
    }

    fn arg(id: &str, undercutters: &[&str], supports: Vec<ChoiceRef>) -> ArgumentNode {
        ArgumentNode { id: id.to_string(), claim: format!("claim {id}"), grounds: vec![], warrant: String::new(), rebutters: vec![], undercutters: undercutters.iter().map(|s| s.to_string()).collect(), supports }
    }

    fn module(id: &str, draw: f64, args: Vec<ArgumentNode>) -> Module {
        let mut draws = BTreeMap::new();
        if draw > 0.0 { draws.insert("bom_usd".to_string(), CredalInterval::new(draw, draw + 1.0, "USD").unwrap()); }
        Module { id: id.to_string(), name: id.to_string(), purpose: String::new(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: args, resource_draws: draws }
    }

    /// Cross-domain conflict graph (morphology + border + argument) with an
    /// STNU wait rule and a free-text open challenge.
    fn conflict_graph() -> ProspectGraph {
        let dim = |id: &str, opts: &[&str]| MorphologicalDimension { id: id.to_string(), label: id.to_string(), options: opts.iter().map(|s| s.to_string()).collect() };
        let cost = |d: &str, o: &str, c: f64| OptionCost { dimension: d.to_string(), option: o.to_string(), border_id: "bom_usd".to_string(), lower: c, upper: c + 0.5 };
        let mut a_cold = arg("a_cold", &["verify summer +60C leakage (unverified)"], vec![]);
        a_cold.claim = "LoRa module operates at -20C".to_string();
        ProspectGraph {
            id: "elicit-test".to_string(), title: "Elicit Test".to_string(), domain_id: "hardware-design".to_string(),
            vision_statement: "2-year outdoor sensor".to_string(), non_goals: vec![], phase: WorkspacePhase::PossibilitySpace,
            modules: vec![
                module("power_mod", 10.0, vec![
                    arg("a_lipo", &["a_lipo_challenge"], vec![ChoiceRef { dimension: "cell".to_string(), option: "lipo".to_string() }]),
                    arg("a_lipo_challenge", &[], vec![]),
                ]),
                module("rf_mod", 14.0, vec![a_cold]),
            ],
            seams: vec![Seam { id: "s1".to_string(), source_module_id: "power_mod".to_string(), target_module_id: "rf_mod".to_string(), interface_contract: String::new(), coupling_strength: "strong".to_string(), unresolved_tension: None }],
            resource_borders: vec![ResourceBorder { provisional: false, id: "bom_usd".to_string(), label: "Unit BOM".to_string(), ceiling: 30.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }],
            morphology: Some(MorphologicalField { dimensions: vec![dim("cell", &["lisocl2", "lipo", "coin"]), dim("radio", &["lora", "ble"])], incompatibilities: vec![CrossConsistencyRule { dim_a: "cell".to_string(), opt_a: "coin".to_string(), dim_b: "radio".to_string(), opt_b: "lora".to_string(), layer: ConsistencyLayer::Empirical, reason: "coin cell cannot source LoRa TX".to_string() }] }),
            morphology_commitments: MorphologyCommitments { locked: BTreeMap::from([("radio".to_string(), "lora".to_string())]), nogoods: vec![], option_costs: vec![cost("cell", "lisocl2", 2.5), cost("cell", "lipo", 1.0), cost("cell", "coin", 0.2), cost("radio", "lora", 4.0), cost("radio", "ble", 1.5)] },
            temporal_links: vec![
                TemporalLink { id: "fab".to_string(), source_event: "order".to_string(), target_event: "arrive".to_string(), lower: 10.0, upper: 24.0, kind: LinkKind::Contingent },
                TemporalLink { id: "jig".to_string(), source_event: "order".to_string(), target_event: "lock_jig".to_string(), lower: 5.0, upper: 30.0, kind: LinkKind::Requirement },
                TemporalLink { id: "sync".to_string(), source_event: "lock_jig".to_string(), target_event: "arrive".to_string(), lower: -6.0, upper: 8.0, kind: LinkKind::Requirement },
            ],
            scenarios: vec![], probe_history: vec![],
        }
    }

    fn empty_graph() -> ProspectGraph {
        ProspectGraph { id: "empty".to_string(), title: "Empty".to_string(), domain_id: "general".to_string(), vision_statement: String::new(), non_goals: vec![], phase: WorkspacePhase::PossibilitySpace, modules: vec![], seams: vec![], resource_borders: vec![], morphology: None, morphology_commitments: MorphologyCommitments::default(), temporal_links: vec![], scenarios: vec![], probe_history: vec![] }
    }

    fn hyp_of(id: &str, plan: &str) -> EigHypothesis {
        EigHypothesis { id: id.to_string(), prior: 1.0, answer_model: BTreeMap::new(), winning_plan: plan.to_string() }
    }

    #[test]
    fn turn0_prompt_grounds_dimensions_borders_and_wildcards() {
        let p = pack();
        let prompt = build_turn0_prompt("Design a 2-year outdoor sensor node", "hardware-design", Some(&p));
        assert!(prompt.contains("TURN_0_POSSIBILITY_ENUMERATION"), "{prompt}");
        assert!(prompt.contains("GOAL: Design a 2-year outdoor sensor node"));
        assert!(prompt.contains("id=power_architecture") && prompt.contains("id=compute_and_rf"), "seed dims: {prompt}");
        assert!(prompt.contains("id=unit_bom_usd") && prompt.contains("id=schedule_days"), "default borders: {prompt}");
        assert!(prompt.contains("4-6 orthogonal"), "{prompt}");
        assert!(prompt.contains("contrarian wildcard"), "{prompt}");
        assert!(prompt.contains("hypotheses_replace"), "{prompt}");
        assert!(prompt.contains("Return ONLY a single JSON object"));
        // Deterministic: same inputs, same prompt.
        assert_eq!(prompt, build_turn0_prompt("Design a 2-year outdoor sensor node", "hardware-design", Some(&p)));
    }

    #[test]
    fn brain_priors_seed_turn0_chips_and_session_ignore_is_non_destructive() {
        use crate::brain::MemoryKind;
        let p = pack();
        let priors = vec![
            crate::brain::MemoryEntry::new("root", "prefers concise probes", MemoryKind::InteractionStyle).with_id("root-style"),
            crate::brain::MemoryEntry::new("side-projects/hardware", "BOM <= $50", MemoryKind::DefaultBorder).with_id("hw-bom"),
            crate::brain::MemoryEntry::inactive(crate::brain::MemoryEntry::new("root", "stale inactive", MemoryKind::SoftPrior).with_id("stale")),
        ];
        let plain = build_turn0_prompt("sensor", "hardware-design", Some(&p));
        let seeded = build_turn0_prompt_with_priors("sensor", "hardware-design", Some(&p), &priors);
        assert!(seeded.contains("PERSONAL BRAIN PRIORS"), "{seeded}");
        assert!(seeded.contains("BOM <= $50") && seeded.contains("id=hw-bom"), "{seeded}");
        assert!(seeded.contains("never silently lock"), "{seeded}");
        assert!(!seeded.contains("stale inactive"), "{seeded}");
        assert_eq!(plain, build_turn0_prompt_with_priors("sensor", "hardware-design", Some(&p), &[]), "no priors -> unchanged prompt");
        // Chips seeded on the session; Turn-t prompt shows active chips.
        let mut state = ElicitationSessionState::new(empty_graph(), "sensor");
        state.brain_scope = Some("side-projects/hardware".to_string());
        state.seed_memory_priors(&priors);
        assert_eq!(state.active_memory_chips.len(), 2);
        assert_eq!(state.visible_memory_chips().len(), 2);
        let tp = build_turn_prompt(&state, "answer");
        assert!(tp.contains("ACTIVE_MEMORY_CHIPS"), "{tp}");
        assert!(tp.contains("BOM <= $50"), "{tp}");
        // Ignore-for-this-session: chip leaves the session, Brain entry
        // (the source slice passed in) is untouched, and re-seeding in a
        // fresh session would show it again.
        assert!(state.ignore_memory_chip("hw-bom"));
        assert!(!state.ignore_memory_chip("hw-bom"));
        assert_eq!(state.visible_memory_chips().len(), 1);
        assert_eq!(state.ignored_memory_ids, vec!["hw-bom".to_string()]);
        assert_eq!(priors[1].id, "hw-bom");
        assert!(priors[1].active);
        // init_session_with_priors carries chips + brain_scope.
        let diff = GraphDiff { dimensions_add: vec![MorphologicalDimension { id: "cell".to_string(), label: "Cell".to_string(), options: vec!["lipo".to_string(), "lisocl2".to_string()] }], ..GraphDiff::default() };
        let state2 = init_session_with_priors("sensor", Some(p.clone()), diff, &priors).unwrap();
        assert_eq!(state2.active_memory_chips.len(), 2);
        assert_eq!(state2.brain_scope.as_deref(), Some("root"));
    }

    #[test]
    fn turn_prompt_injects_quickxplain_tailrisk_stnu_and_open_challenges() {
        let mut state = ElicitationSessionState::new(conflict_graph(), "2-year outdoor sensor");
        state.hypotheses = vec![hyp_of("h1", "radio=lora"), hyp_of("h2", "radio=ble")];
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        assert!(!diag.conflicts.is_empty() && diag.conflicts[0].cross_domain, "expected cross-domain conflict: {:?}", diag.issues);
        state.diagnostics = Some(diag.clone());
        let prompt = build_turn_prompt(&state, "LiPo cannot charge below freezing");
        assert!(prompt.contains("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS"));
        assert!(prompt.contains("USER_ANSWER: LiPo cannot charge below freezing"));
        assert!(prompt.contains("QUICKXPLAIN CONFLICTS"), "{prompt}");
        for m in &diag.conflicts[0].members { assert!(prompt.contains(&m.label), "missing member {} in:\n{prompt}", m.label); }
        assert!(prompt.contains("RESOURCE BORDER TAIL RISKS"), "{prompt}");
        assert!(prompt.contains("TailRisk"), "{prompt}");
        assert!(prompt.contains("STNU WAIT / SQUEEZE ALERTS"), "{prompt}");
        let wait = &diag.temporal.as_ref().unwrap().wait_rules[0];
        assert!(prompt.contains("WAIT"), "{prompt}");
        assert!(prompt.contains(&wait.event), "{prompt}");
        assert!(prompt.contains("OPEN ARGUMENT CHALLENGES"), "{prompt}");
        assert!(prompt.contains("verify summer +60C leakage (unverified)"), "{prompt}");
        assert!(prompt.contains("SURVIVING MORPHOLOGICAL SETS"), "{prompt}");
        assert!(prompt.contains("cell brave=[lipo]"), "{prompt}");
    }

    #[test]
    fn apply_diff_merges_upserts_and_skips_unknown_refs() {
        let mut state = ElicitationSessionState::new(empty_graph(), "goal");
        let dim = |id: &str, opts: &[&str]| MorphologicalDimension { id: id.to_string(), label: id.to_string(), options: opts.iter().map(|s| s.to_string()).collect() };
        let diff = GraphDiff {
            dimensions_add: vec![dim("cell", &["lipo", "lisocl2"])],
            borders_add: vec![ResourceBorder { provisional: false, id: "bom".to_string(), label: "BOM".to_string(), ceiling: 30.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }],
            option_costs_add: vec![OptionCost { dimension: "cell".to_string(), option: "lipo".to_string(), border_id: "bom".to_string(), lower: 5.0, upper: 1.0 }],
            locked_add: BTreeMap::from([("cell".to_string(), "lipo".to_string()), ("ghost".to_string(), "x".to_string())]),
            incompatibilities_add: vec![CrossConsistencyRule { dim_a: "cell".to_string(), opt_a: "lipo".to_string(), dim_b: "ghost".to_string(), opt_b: "x".to_string(), layer: ConsistencyLayer::Empirical, reason: "bad ref".to_string() }],
            hypotheses_replace: Some(vec![hyp_of("h1", "cell=lipo")]),
            ..GraphDiff::default()
        };
        let summary = apply_diff(&mut state, &diff);
        assert!(summary.iter().any(|s| s.contains("skip lock ghost")));
        assert!(summary.iter().any(|s| s.contains("skip incompatibility")));
        assert_eq!(state.graph.morphology_commitments.locked.get("cell").map(|s| s.as_str()), Some("lipo"));
        // Reversed cost bounds are sanitised (swapped), not stored invalid.
        let cost = &state.graph.morphology_commitments.option_costs[0];
        assert_eq!((cost.lower, cost.upper), (1.0, 5.0));
        assert_eq!(state.hypotheses.len(), 1);
        // Second diff: merge a new dimension option + upsert border ceiling.
        let diff2 = GraphDiff {
            dimensions_add: vec![dim("cell", &["coin"])],
            borders_add: vec![ResourceBorder { provisional: false, id: "bom".to_string(), label: "BOM".to_string(), ceiling: 25.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }],
            ..GraphDiff::default()
        };
        let _ = apply_diff(&mut state, &diff2);
        let field = state.graph.morphology.as_ref().unwrap();
        assert_eq!(field.dimensions.len(), 1);
        assert_eq!(field.dimensions[0].options, vec!["lipo".to_string(), "lisocl2".to_string(), "coin".to_string()]);
        assert_eq!(state.graph.resource_borders.len(), 1);
        assert_eq!(state.graph.resource_borders[0].ceiling, 25.0);
    }

    #[test]
    fn quickxplain_tension_cloud_outranks_other_probes() {
        let mut state = ElicitationSessionState::new(conflict_graph(), "sensor");
        state.hypotheses = vec![
            hyp_of("h1", "cell=lisocl2|radio=lora"), hyp_of("h2", "cell=lisocl2|radio=lora"),
            hyp_of("h3", "cell=lipo|radio=ble"), hyp_of("h4", "cell=lipo|radio=ble"),
        ];
        // Same two winning plans, relabelled distinctly per hypothesis id group:
        state.hypotheses[2].winning_plan = "cell=lipo|radio=ble".to_string();
        state.hypotheses[3].winning_plan = "cell=lipo|radio=ble".to_string();
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        assert!(diag.conflicts[0].cross_domain);
        state.diagnostics = Some(diag.clone());
        let synthesized = synthesize_probes(&state, &diag);
        assert!(synthesized.iter().any(|p| p.kind == ElicitationMoveKind::TensionCloud), "{synthesized:?}");
        let ranked = score_probes(&state, synthesized);
        assert_eq!(ranked[0].kind, ElicitationMoveKind::TensionCloud, "ranked: {:?}", ranked.iter().map(|p| (p.id.clone(), p.plan_eig_bits)).collect::<Vec<_>>());
        assert!(ranked[0].rationale.contains("QuickXplain"), "{}", ranked[0].rationale);
        assert!(ranked[0].plan_eig_bits.unwrap() > 0.5);
        assert_eq!(ranked[0].expanded_options.len(), 5);
    }

    #[test]
    fn behavioral_divergence_stops_when_plans_converge() {
        // All surviving hypotheses induce the same winning plan.
        let mut state = ElicitationSessionState::new(empty_graph(), "goal");
        state.hypotheses = vec![hyp_of("h1", "plan_a"), hyp_of("h2", "plan_a")];
        let selection = select_next_probe(&mut state);
        assert!(selection.stopped, "{selection:?}");
        assert!(selection.probe.is_none() && state.pending_probe.is_none());
        assert!(selection.stop_reason.contains("same winning plan"), "{}", selection.stop_reason);
        // Observation filtering to a single plan also stops.
        let det = |id: &str, plan: &str, ans: &str| EigHypothesis { id: id.to_string(), prior: 1.0, answer_model: BTreeMap::from([("q_split".to_string(), BTreeMap::from([(ans.to_string(), 1.0)]))]), winning_plan: plan.to_string() };
        let mut state2 = ElicitationSessionState::new(empty_graph(), "goal");
        state2.hypotheses = vec![det("h1", "plan_a", "yes"), det("h2", "plan_a", "yes"), det("h3", "plan_b", "no"), det("h4", "plan_b", "no")];
        state2.turn_history.push(SessionTurn { turn: 1, user_answer: "yes".to_string(), probe_id: Some("q_split".to_string()), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::SpaceSplitter), observation_answer: Some("yes".to_string()), diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let sel2 = select_next_probe(&mut state2);
        assert!(sel2.stopped && sel2.probe.is_none(), "{sel2:?}");
    }

    #[test]
    fn init_session_from_turn0_seeds_hypotheses_and_emits_probe() {
        let dim = |id: &str, opts: &[&str]| MorphologicalDimension { id: id.to_string(), label: id.to_string(), options: opts.iter().map(|s| s.to_string()).collect() };
        let diff = GraphDiff {
            dimensions_add: vec![dim("cell", &["lipo", "lisocl2"]), dim("radio", &["lora", "ble"])],
            borders_add: vec![ResourceBorder { provisional: false, id: "bom".to_string(), label: "BOM".to_string(), ceiling: 30.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }],
            ..GraphDiff::default()
        };
        let mut state = init_session("outdoor sensor", Some(pack()), diff).unwrap();
        assert_eq!(state.turn_history.len(), 1);
        assert_eq!(state.hypotheses.len(), 3, "fallback archetypes synthesised");
        let pending = state.pending_probe.clone().expect("first probe emitted");
        assert_eq!(pending.kind, ElicitationMoveKind::SpaceSplitter);
        assert!(!pending.rationale.is_empty());
        assert!(state.diagnostics.is_some());
        // apply_turn: lock the pending splitter's A-side first option.
        let dim_id = pending.target_dimension.clone().unwrap();
        let first_a = pending.option_a_label.split(" / ").next().unwrap().trim().to_string();
        let diff2 = GraphDiff { locked_add: BTreeMap::from([(dim_id.clone(), first_a.clone())]), ..GraphDiff::default() };
        let selection = apply_turn(&mut state, "side A looks right", diff2);
        assert_eq!(state.graph.morphology_commitments.locked.get(&dim_id).map(|s| s.as_str()), Some(first_a.as_str()));
        assert_eq!(state.turn_history.len(), 2);
        assert_eq!(state.turn_history[1].observation_answer.as_deref(), Some("side_a"));
        assert_eq!(state.graph.probe_history.len(), 1);
        assert_eq!(state.graph.probe_history[0].probe_id, pending.id);
        let _ = selection;
    }

    #[test]
    fn asked_splitter_is_not_reasked_and_answer_text_yields_observation() {
        let dim = |id: &str, opts: &[&str]| MorphologicalDimension { id: id.to_string(), label: id.to_string(), options: opts.iter().map(|s| s.to_string()).collect() };
        let diff = GraphDiff {
            dimensions_add: vec![dim("cell", &["lipo", "lisocl2"]), dim("radio", &["lora", "ble"])],
            borders_add: vec![ResourceBorder { provisional: false, id: "bom".to_string(), label: "BOM".to_string(), ceiling: 30.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }],
            ..GraphDiff::default()
        };
        let mut state = init_session("outdoor sensor", Some(pack()), diff).unwrap();
        let pending = state.pending_probe.clone().unwrap();
        assert_eq!(pending.kind, ElicitationMoveKind::SpaceSplitter);
        let asked_dim = pending.target_dimension.clone().unwrap();
        let first_b = pending.option_b_label.split(" / ").next().unwrap().trim().to_string();
        // Answer names a B-side option verbatim; the LLM diff forgets to lock.
        let selection = apply_turn(&mut state, &format!("PreferB — {first_b} fits our constraints"), GraphDiff::default());
        assert_eq!(state.turn_history.last().unwrap().observation_answer.as_deref(), Some("side_b"));
        // The same splitter must not be re-asked; synthesis moves on.
        let diag = state.diagnostics.clone().unwrap();
        let probes = synthesize_probes(&state, &diag);
        assert!(probes.iter().all(|p| !(p.kind == ElicitationMoveKind::SpaceSplitter && p.target_dimension.as_deref() == Some(asked_dim.as_str()))), "re-asked splitter for {asked_dim}: {probes:?}");
        if let Some(next) = &selection.probe {
            assert_ne!(next.id, pending.id);
            assert!(next.target_dimension.as_deref() != Some(asked_dim.as_str()) || next.kind != ElicitationMoveKind::SpaceSplitter);
        }
    }

    #[test]
    fn asked_tension_cloud_is_not_reasked_for_same_conflict() {
        let mut state = ElicitationSessionState::new(conflict_graph(), "sensor");
        state.hypotheses = vec![hyp_of("h1", "radio=lora"), hyp_of("h2", "radio=ble")];
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        state.diagnostics = Some(diag.clone());
        let first = synthesize_probes(&state, &diag);
        let tension = first.iter().find(|p| p.kind == ElicitationMoveKind::TensionCloud).expect("tension synthesized");
        state.turn_history.push(SessionTurn { turn: 1, user_answer: "relax the cap".to_string(), probe_id: Some(tension.id.clone()), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::TensionCloud), observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let second = synthesize_probes(&state, &diag);
        assert!(second.iter().all(|p| p.kind != ElicitationMoveKind::TensionCloud), "same conflict re-asked: {second:?}");
    }

    #[test]
    fn convergence_still_surfaces_diagnostic_probes_before_stopping() {
        // All hypotheses share one plan (converged), but an unprobed boundary
        // scenario remains: that diagnostic probe should be asked, not STOP.
        let mut graph = empty_graph();
        graph.scenarios.push(ScenarioTest { id: "sc_cold".to_string(), module_id: None, stimulus: "TX burst at -20C after 90 days idle".to_string(), context: "winter".to_string(), expected_outcome: "no brownout".to_string(), is_veto_invariant: true });
        let mut state = ElicitationSessionState::new(graph, "sensor");
        state.hypotheses = vec![hyp_of("h1", "plan_a"), hyp_of("h2", "plan_a")];
        let selection = select_next_probe(&mut state);
        assert!(!selection.stopped, "{selection:?}");
        assert_eq!(selection.probe.as_ref().unwrap().kind, ElicitationMoveKind::BoundaryScenario);
        // Once that scenario has been asked, convergence really does stop.
        let asked_id = selection.probe.unwrap().id;
        state.turn_history.push(SessionTurn { turn: 1, user_answer: "must hold".to_string(), probe_id: Some(asked_id), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::BoundaryScenario), observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let after = select_next_probe(&mut state);
        assert!(after.stopped && after.probe.is_none(), "{after:?}");
    }

    #[test]
    fn splitter_prefer_side_narrows_set_based_without_premature_lock() {
        // Single 4-option dimension: PreferA side has 2 options. The LLM diff
        // tries to single-lock the first option; apply_turn must strip that
        // lock and instead eliminate the other side (SBCE set narrowing).
        let dim = |id: &str, opts: &[&str]| MorphologicalDimension { id: id.to_string(), label: id.to_string(), options: opts.iter().map(|s| s.to_string()).collect() };
        let diff = GraphDiff {
            title: Some("Turn0 Title".to_string()),
            dimensions_add: vec![dim("cell", &["a1", "a2", "b1", "b2"])],
            borders_add: vec![ResourceBorder { provisional: false, id: "bom".to_string(), label: "BOM".to_string(), ceiling: 30.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }],
            ..GraphDiff::default()
        };
        let mut state = init_session("sensor", Some(pack()), diff).unwrap();
        assert_eq!(state.graph.title, "Turn0 Title");
        let pending = state.pending_probe.clone().unwrap();
        assert_eq!(pending.kind, ElicitationMoveKind::SpaceSplitter);
        assert_eq!(pending.target_dimension.as_deref(), Some("cell"));
        let premature = GraphDiff {
            title: Some("Hijacked Title".to_string()),
            locked_add: BTreeMap::from([("cell".to_string(), "a1".to_string())]),
            ..GraphDiff::default()
        };
        let _selection = apply_turn(&mut state, "PreferA", premature);
        // Title protection (P2): Turn-t diffs never overwrite the Turn-0 title.
        assert_eq!(state.graph.title, "Turn0 Title");
        // No premature lock; other side eliminated via single-option nogoods.
        assert!(!state.graph.morphology_commitments.locked.contains_key("cell"), "locked: {:?}", state.graph.morphology_commitments.locked);
        let eliminated: Vec<String> = state.graph.morphology_commitments.nogoods.iter().flat_map(|n| n.options.iter().map(|c| c.option.clone())).collect();
        assert!(eliminated.contains(&"b1".to_string()) && eliminated.contains(&"b2".to_string()), "nogoods: {:?}", state.graph.morphology_commitments.nogoods);
        // Diagnostics: only the chosen side remains viable.
        let brave = &state.diagnostics.as_ref().unwrap().morphology.as_ref().unwrap().brave["cell"];
        assert_eq!(brave, &vec!["a1".to_string(), "a2".to_string()]);
        assert_eq!(state.turn_history.last().unwrap().observation_answer.as_deref(), Some("side_a"));
    }

    #[test]
    fn observation_mapping_covers_all_probe_kinds() {
        let mk = |kind: ElicitationMoveKind, a: &str, b: &str, predicted: BTreeMap<String, String>| {
            Some(base_probe("p1".to_string(), kind, "Q".to_string(), "R".to_string(), a, b, vec![], None, 1.0, vec![], predicted))
        };
        // TensionCloud: descriptive answer naming the alternative side.
        let tension = mk(ElicitationMoveKind::TensionCloud, "Relax preferred assumption", "Raise the ceiling (alternative)", BTreeMap::from([("h1".to_string(), "relax_preferred".to_string()), ("h2".to_string(), "relax_alternative".to_string())]));
        assert_eq!(derive_observation(&tension, "Let's raise the ceiling instead", &GraphDiff::default()).as_deref(), Some("relax_alternative"));
        assert_eq!(derive_observation(&tension, "PreferA please", &GraphDiff::default()).as_deref(), Some("relax_preferred"));
        // HiddenWarrant: defer-to-spike maps to warrant_fails.
        let warrant = mk(ElicitationMoveKind::HiddenWarrant, "Warrant holds; proceed on this claim", "Warrant fails; add a spike or fallback", BTreeMap::new());
        assert_eq!(derive_observation(&warrant, "DeferToSpike on this one", &GraphDiff::default()).as_deref(), Some("warrant_fails"));
        // ExpandedTradeoff: PreferB maps to raise_ceiling.
        let tradeoff = mk(ElicitationMoveKind::ExpandedTradeoff, "Keep the ceiling; swap a cheaper option", "Raise the ceiling (accept the budget change)", BTreeMap::new());
        assert_eq!(derive_observation(&tradeoff, "PreferB, raise the ceiling", &GraphDiff::default()).as_deref(), Some("raise_ceiling"));
        // BoundaryScenario: DependsOn maps to "depends".
        let boundary = mk(ElicitationMoveKind::BoundaryScenario, "Must hold (veto invariant)", "Depends on context", BTreeMap::new());
        assert_eq!(derive_observation(&boundary, "Depends on gateway placement", &GraphDiff::default()).as_deref(), Some("depends"));
        assert_eq!(derive_observation(&boundary, "must hold as a veto invariant", &GraphDiff::default()).as_deref(), Some("must_hold"));
        // SpaceSplitter: bare PreferA (no option names) still maps to side_a.
        let splitter = mk(ElicitationMoveKind::SpaceSplitter, "opt_a", "opt_b", BTreeMap::new());
        assert_eq!(derive_observation(&splitter, "PreferA", &GraphDiff::default()).as_deref(), Some("side_a"));
        // P2: unparseable free text is never fabricated into PreferA.
        assert_eq!(derive_choice("the flux capacitor looks shiny").0, ExpandedChoice::RoughlyEqual);
        assert_eq!(derive_choice("PreferA").0, ExpandedChoice::PreferA);
        assert_eq!(derive_choice("PreferB").0, ExpandedChoice::PreferB);
    }

    #[test]
    fn unprobed_dimension_suppresses_stop() {
        // Converged hypotheses (same plan) but a wide-open, never-probed
        // dimension remains: STOP must be suppressed in favour of its splitter.
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "cell".to_string(), label: "Cell".to_string(), options: vec!["a".to_string(), "b".to_string(), "c".to_string()] }], incompatibilities: vec![] });
        graph.scenarios.push(ScenarioTest { id: "sc1".to_string(), module_id: None, stimulus: "cold".to_string(), context: "winter".to_string(), expected_outcome: "no brownout".to_string(), is_veto_invariant: false });
        let mut state = ElicitationSessionState::new(graph, "sensor");
        state.hypotheses = vec![hyp_of("h1", "plan_a"), hyp_of("h2", "plan_a")];
        let selection = select_next_probe(&mut state);
        assert!(!selection.stopped, "STOP fired with unprobed dimension: {selection:?}");
        let probe = selection.probe.expect("splitter probe emitted");
        assert_eq!(probe.kind, ElicitationMoveKind::SpaceSplitter);
        assert_eq!(probe.target_dimension.as_deref(), Some("cell"));
    }

    #[test]
    fn repro_a_provisional_border_calibrated_before_stop() {
        // Converged hypotheses + a provisional (unconfirmed) BOM border in a
        // healthy Within state: STOP must be suppressed and a calibration
        // tradeoff synthesized; only after the user confirms the ceiling
        // (provisional cleared) may the session stop.
        let mut graph = empty_graph();
        graph.resource_borders.push(ResourceBorder { provisional: true, id: "bom_usd".to_string(), label: "Unit BOM".to_string(), ceiling: 45.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None });
        let mut state = ElicitationSessionState::new(graph, "sensor");
        state.hypotheses = vec![hyp_of("h1", "plan_a"), hyp_of("h2", "plan_a")];
        let selection = select_next_probe(&mut state);
        assert!(!selection.stopped, "STOP fired with provisional border unprobed: {selection:?}");
        let probe = selection.probe.expect("calibration probe emitted");
        assert_eq!(probe.kind, ElicitationMoveKind::ExpandedTradeoff);
        assert!(probe.question.contains("provisional"), "{}", probe.question);
        assert!(probe.rationale.contains("provisional"), "{}", probe.rationale);
        // Confirm via explicit PreferA answer (empty diff): provisional clears.
        let after = apply_turn(&mut state, "PreferA — keep the ceiling", GraphDiff::default());
        assert!(!state.graph.resource_borders[0].provisional, "provisional flag not cleared");
        // Now converged, no cruxes, no diagnostic candidates left: STOP.
        assert!(after.stopped && after.probe.is_none(), "{after:?}");
        assert!(state.stopped);
    }

    #[test]
    fn repro_b_narrowed_dimension_resplit_and_veto_before_stop() {
        // 4-option dimension + unasked veto scenario. After PreferA narrowing
        // to [li_socl2, lipo], the narrowed 2-option set must be re-split
        // (asked-key includes surviving options), and the veto scenario must
        // be probed before STOP.
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField {
            dimensions: vec![MorphologicalDimension { id: "cell".to_string(), label: "Cell".to_string(), options: vec!["li_socl2".to_string(), "lipo".to_string(), "coin".to_string(), "wifi_cell".to_string()] }],
            incompatibilities: vec![],
        });
        graph.scenarios.push(ScenarioTest { id: "sc_cold".to_string(), module_id: None, stimulus: "TX burst at -20C".to_string(), context: "winter".to_string(), expected_outcome: "no brownout".to_string(), is_veto_invariant: true });
        let mut state = ElicitationSessionState::new(graph, "sensor");
        state.hypotheses = vec![hyp_of("h1", "cell=li_socl2"), hyp_of("h2", "cell=lipo"), hyp_of("h3", "cell=coin")];
        let first = refresh_session(&mut state);
        // Phase 2.1b priority: the unasked veto scenario is tier-0 and
        // leads the turn, ahead of the (first) dimension splitter, which
        // rides along in the same bundle.
        let first_probe = first.probe.clone().expect("first probe");
        assert_eq!(first_probe.kind, ElicitationMoveKind::BoundaryScenario, "expected veto probe first, got {first_probe:?}");
        assert!(first.probe_bundle.iter().any(|p| p.kind == ElicitationMoveKind::SpaceSplitter && p.target_dimension.as_deref() == Some("cell")), "bundle: {:?}", first.probe_bundle);
        // Answer ONLY the veto probe: the bundled splitter was not
        // addressed, so it is not swallowed — it leads the next turn.
        let second = apply_turn(&mut state, "PreferA — must hold", GraphDiff::default());
        let splitter_probe = second.probe.clone().expect("splitter probe");
        assert_eq!(splitter_probe.kind, ElicitationMoveKind::SpaceSplitter, "got {splitter_probe:?}");
        assert_eq!(splitter_probe.target_dimension.as_deref(), Some("cell"));
        // PreferA side = [li_socl2, lipo]; coin/wifi eliminated, none locked.
        let third = apply_turn(&mut state, "PreferA", GraphDiff::default());
        assert!(!state.graph.morphology_commitments.locked.contains_key("cell"));
        let brave = &state.diagnostics.as_ref().unwrap().morphology.as_ref().unwrap().brave["cell"];
        assert_eq!(brave, &vec!["li_socl2".to_string(), "lipo".to_string()]);
        // Narrowed 2-option set gets RE-SPLIT (new asked-key), not skipped.
        let resplit_probe = third.probe.clone().expect("re-split probe");
        assert_eq!(resplit_probe.kind, ElicitationMoveKind::SpaceSplitter, "expected re-split, got {resplit_probe:?}");
        assert_eq!(resplit_probe.target_dimension.as_deref(), Some("cell"));
        assert_ne!(resplit_probe.id, splitter_probe.id);
        assert!(resplit_probe.option_a_label.contains("li_socl2") && resplit_probe.option_b_label.contains("lipo"), "{resplit_probe:?}");
        // Locking li_socl2 converges hypotheses; the veto scenario was
        // already probed first (tier-0), so STOP is now allowed.
        let fourth = apply_turn(&mut state, "PreferA", GraphDiff::default());
        assert_eq!(state.graph.morphology_commitments.locked.get("cell").map(|s| s.as_str()), Some("li_socl2"));
        assert!(fourth.stopped && fourth.probe.is_none(), "{fourth:?}");
    }

    #[test]
    fn prompt_contracts_require_costs_temporal_links_and_graphdiff_constraints() {
        let p = pack();
        let t0 = build_turn0_prompt("Design a sensor with a 14-28 day fab lead", "hardware-design", Some(&p));
        assert!(t0.contains("OPTION_COSTS ARE REQUIRED"), "{t0}");
        assert!(t0.contains("TEMPORAL_LINKS ARE REQUIRED"), "{t0}");
        assert!(t0.contains("CONSTRAINTS MUST BECOME GRAPHDIFF"), "{t0}");
        assert!(t0.contains("temporal_links_add"), "{t0}");
        assert!(t0.contains("option_costs_add"), "{t0}");
        assert!(t0.contains("is_veto_invariant=true"), "{t0}");
        let mut state = ElicitationSessionState::new(conflict_graph(), "sensor");
        state.hypotheses = vec![hyp_of("h1", "radio=lora")];
        let tp = build_turn_prompt(&state, "Guest Maya has a severe peanut allergy, budget is $60 max");
        assert!(tp.contains("converting stated constraints DIRECTLY into structured GraphDiff"), "{tp}");
        assert!(tp.contains("non_goals_add"), "{tp}");
        assert!(tp.contains("temporal_links_add"), "{tp}");
        assert!(tp.contains("option_costs_add"), "{tp}");
        assert!(tp.contains("orthogonal candidate probes"), "{tp}");
        assert!(tp.contains("AHEAD of secondary dimension re-splits"), "{tp}");
        assert!(tp.contains("concrete contrasting archetypes"), "{tp}");
    }

    #[test]
    fn bundle_surfaces_veto_splitter_and_calibration_together() {
        // Veto scenario (tier 0) + provisional border calibration + a
        // first splitter (tier 1) must bundle into ONE turn, orthogonal:
        // distinct dimensions/targets, head is the veto probe.
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "cell".to_string(), label: "Cell".to_string(), options: vec!["a".to_string(), "b".to_string(), "c".to_string()] }], incompatibilities: vec![] });
        graph.resource_borders.push(ResourceBorder { provisional: true, id: "bom_usd".to_string(), label: "Unit BOM".to_string(), ceiling: 45.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None });
        graph.scenarios.push(ScenarioTest { id: "sc_cold".to_string(), module_id: None, stimulus: "TX burst at -20C".to_string(), context: "winter".to_string(), expected_outcome: "no brownout".to_string(), is_veto_invariant: true });
        let mut state = ElicitationSessionState::new(graph, "sensor");
        state.hypotheses = vec![hyp_of("h1", "cell=a"), hyp_of("h2", "cell=b"), hyp_of("h3", "cell=c")];
        let selection = refresh_session(&mut state);
        let bundle = &selection.probe_bundle;
        assert_eq!(bundle.len(), 3, "bundle: {bundle:?}");
        assert_eq!(selection.probe.as_ref().unwrap().id, bundle[0].id);
        assert_eq!(bundle[0].kind, ElicitationMoveKind::BoundaryScenario);
        assert!(bundle.iter().any(|p| p.kind == ElicitationMoveKind::SpaceSplitter), "{bundle:?}");
        assert!(bundle.iter().any(|p| p.kind == ElicitationMoveKind::ExpandedTradeoff), "{bundle:?}");
        // Orthogonal: no duplicate ids, no duplicate splitter dimensions.
        let mut ids: Vec<&String> = bundle.iter().map(|p| &p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), bundle.len());
        assert_eq!(state.pending_probe_bundle.len(), 3);
        // Answering the whole bundle (veto + splitter option + border id)
        // marks the bundled probes asked via probe_ids.
        let _next = apply_turn(&mut state, "must hold; PreferA a for cell; keep bom_usd ceiling", GraphDiff::default());
        let asked = asked_probe_ids(&state);
        for probe in bundle {
            assert!(asked.contains(&probe.id), "bundled probe {} not marked asked: {asked:?}", probe.id);
        }
    }

    #[test]
    fn stretch_ceiling_none_says_raise_ceiling() {
        let mut graph = empty_graph();
        graph.resource_borders.push(ResourceBorder { provisional: true, id: "mass".to_string(), label: "Mass".to_string(), ceiling: 40.0, unit: "g".to_string(), hard_limit: false, stretch_ceiling: None });
        let state = ElicitationSessionState::new(graph, "sensor");
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let probes = synthesize_probes(&state, &diag);
        let tradeoff = probes.iter().find(|p| p.kind == ElicitationMoveKind::ExpandedTradeoff).expect("tradeoff probe");
        assert!(tradeoff.option_b_label.contains("Raise"), "{}", tradeoff.option_b_label);
        assert!(!tradeoff.option_b_label.contains("Use stretch ceiling"), "{}", tradeoff.option_b_label);
    }

    #[test]
    fn duplicate_veto_scenarios_are_deduplicated_and_user_stated_ones_confirmed() {
        let sc = |id: &str, stim: &str, out: &str| ScenarioTest {
            id: id.to_string(), module_id: None, stimulus: stim.to_string(), context: String::new(),
            expected_outcome: out.to_string(), is_veto_invariant: true,
        };
        // Turn-0: same veto emitted twice under different ids (Jaccard and
        // substring duplicates) collapses to ONE graph scenario.
        let mut state = ElicitationSessionState::new(empty_graph(), "dinner");
        let turn0 = GraphDiff {
            scenarios_add: vec![
                sc("veto_peanut_1", "Guest Maya has severe peanut allergy anaphylaxis", "no peanuts anywhere"),
                sc("veto_peanut_2", "Guest Maya has severe peanut allergy (anaphylaxis)", "no peanuts anywhere"),
                sc("veto_peanut_3", "peanut allergy", "must not serve dishes containing peanuts"),
                sc("veto_gluten", "Dev is coeliac and cannot eat gluten", "no flour or breaded coatings"),
            ],
            ..GraphDiff::default()
        };
        let summary = apply_diff(&mut state, &turn0);
        assert_eq!(state.graph.scenarios.len(), 2, "scenarios: {:?}", state.graph.scenarios.iter().map(|s| &s.id).collect::<Vec<_>>());
        assert!(summary.iter().any(|s| s.contains("skip duplicate scenario veto_peanut_2")), "{summary:?}");
        assert!(summary.iter().any(|s| s.contains("skip duplicate scenario veto_peanut_3")), "{summary:?}");
        assert!(state.confirmed_scenario_ids.is_empty(), "Turn-0 scenarios start unconfirmed");
        // Turn-t: user RESTATES the peanut veto under a fresh id. It must
        // not create a new scenario, must mark the canonical one confirmed,
        // and must never be re-queued as a Tier-0 probe.
        // (Recorded turn history is what marks this as Turn-t in apply_diff,
        // exactly as apply_turn would have left it.)
        state.turn_history.push(SessionTurn {
            turn: 0, user_answer: String::new(), probe_id: None, probe_ids: vec![], probe_kind: None,
            observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None,
        });
        let turnt = GraphDiff {
            scenarios_add: vec![sc("veto_peanut_again", "Guest Maya has severe peanut allergy anaphylaxis!", "no peanuts anywhere")],
            ..GraphDiff::default()
        };
        let summary2 = apply_diff(&mut state, &turnt);
        assert_eq!(state.graph.scenarios.len(), 2);
        assert!(summary2.iter().any(|s| s.contains("skip duplicate scenario veto_peanut_again")), "{summary2:?}");
        assert!(state.confirmed_scenario_ids.contains(&"veto_peanut_1".to_string()), "{:?}", state.confirmed_scenario_ids);
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let probes = synthesize_probes(&state, &diag);
        assert!(probes.iter().all(|p| !p.id.contains("veto_peanut")), "confirmed veto re-queued: {probes:?}");
        assert!(probes.iter().any(|p| p.id.contains("veto_gluten")), "unconfirmed gluten veto should still probe: {probes:?}");
    }

    #[test]
    fn confirmed_veto_does_not_suppress_stop_and_stnu_gated_without_temporal_links() {
        // Converged + user-confirmed veto: STOP must fire (no re-ask loop).
        let mut graph = empty_graph();
        graph.scenarios.push(ScenarioTest { id: "sc_peanut".to_string(), module_id: None, stimulus: "Maya peanut allergy anaphylaxis veto".to_string(), context: String::new(), expected_outcome: "no peanuts".to_string(), is_veto_invariant: true });
        let mut state = ElicitationSessionState::new(graph, "dinner");
        state.hypotheses = vec![hyp_of("h1", "plan_a"), hyp_of("h2", "plan_a")];
        state.confirmed_scenario_ids.push("sc_peanut".to_string());
        let selection = select_next_probe(&mut state);
        assert!(selection.stopped && selection.probe.is_none(), "confirmed veto suppressed STOP: {selection:?}");
        // STNU gating: a diag claiming squeezed contingencies on a graph
        // with ZERO temporal links (e.g. a game design doc) must never
        // produce an STNU WAIT-gate probe.
        let mut state2 = ElicitationSessionState::new(empty_graph(), "indie game");
        state2.graph.scenarios.push(ScenarioTest { id: "sc_lead".to_string(), module_id: None, stimulus: "If the contingent lead time stretches to its upper bound the schedule slips".to_string(), context: String::new(), expected_outcome: "ship on time".to_string(), is_veto_invariant: false });
        let mut diag = WorkspaceSolver::new().analyze(&state2.graph);
        assert!(diag.temporal.is_none());
        diag.temporal = Some(crate::solvers::stnu::StnuDcResult {
            dynamically_controllable: false,
            negative_cycle: None,
            squeezed_contingencies: vec![crate::solvers::stnu::SqueezedContingency { link_id: "fab".to_string(), declared: (10.0, 24.0), allowed: (10.0, 17.0) }],
            wait_rules: vec![],
            tightened_bounds: vec![],
            propagation_rounds: 0,
            violation_reason: Some("squeezed".to_string()),
        });
        let probes = synthesize_probes(&state2, &diag);
        assert!(probes.iter().all(|p| !p.id.contains("stnu") && !is_stnu_probe(p)), "STNU leaked without temporal links: {probes:?}");
        // LLM-proposed STNU candidates are filtered at selection time too.
        let mut stnu_candidate = base_probe(
            "llm-stnu-wait".to_string(), ElicitationMoveKind::BoundaryScenario,
            "STNU question: hold with a conditional WAIT gate if the contingent lead time stretches?".to_string(),
            "STNU WAIT gate probe".to_string(), "WAIT gate", "Proceed", vec![], None, 1.0, vec![], BTreeMap::new(),
        );
        stnu_candidate.sanitize();
        state2.candidate_probes.push(stnu_candidate);
        let sel2 = refresh_session(&mut state2);
        assert!(sel2.probe_bundle.iter().all(|p| !is_stnu_probe(p)), "bundle leaked STNU: {:?}", sel2.probe_bundle);
        assert!(sel2.ranked.iter().all(|p| !is_stnu_probe(p)), "ranked leaked STNU: {:?}", sel2.ranked.iter().map(|p| &p.id).collect::<Vec<_>>());
        // Legit case preserved: a graph WITH temporal links and a squeezed
        // STNU still synthesizes the boundary_scenario-stnu-squeeze probe.
        let mut state3 = ElicitationSessionState::new(conflict_graph(), "sensor");
        state3.hypotheses = vec![hyp_of("h1", "cell=lisocl2|radio=lora")];
        let diag3 = WorkspaceSolver::new().analyze(&state3.graph);
        assert!(!state3.graph.temporal_links.is_empty());
        let probes3 = synthesize_probes(&state3, &diag3);
        assert!(probes3.iter().any(|p| p.id == "boundary_scenario-stnu-squeeze"), "legit STNU probe lost: {probes3:?}");
    }

    #[test]
    fn compiled_outputs_surface_morphology_locks() {
        let graph = conflict_graph();
        let report = crate::compilers::compile_human_report(&graph);
        assert!(report.contains("locked=radio=lora"), "{report}");
        // P1-1: with radio locked to lora, viable sets must exclude eliminated
        // options (coin x lora is empirically incompatible) and the surviving
        // count must reflect the lock (2 of 6), not the unlocked census (5 of 6).
        assert!(report.contains("viable [lora]"), "{report}");
        assert!(report.contains("viable [lisocl2, lipo]"), "{report}");
        assert!(report.contains("2 / 6"), "{report}");
        assert!(report.contains("cell"), "{report}");
        let bundle = crate::compilers::compile_agent_bundle(&graph);
        assert_eq!(bundle.morphology_commitments.get("radio").map(|s| s.as_str()), Some("lora"));
    }
}
