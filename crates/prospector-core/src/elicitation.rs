//! Phase 2.1 elicitation session state & protocol.
//!
//! Deterministic (zero-network) spine between the subscription LLM bridge and
//! the unified Rust solver core:
//!
//! - [`AtomicFacts`] — the lightweight flat bridge schema (six string-list
//!   fields) the LLM emits instead of a nested GraphDiff; [`facts_to_diff`]
//!   deterministically translates it into ProspectGraph updates
//!   (dimensions, incompatibilities, option costs, borders, temporal
//!   links, arguments, scenarios, hypotheses, probes).
//! - [`build_turn0_prompt`] — compact Turn-0 *possibility enumeration* prompt
//!   grounded in a domain pack (seed dimensions, default borders): concrete
//!   archetypes upfront plus sharp natural opening questions.
//! - [`build_turn_prompt`] — Turn-t *solver-grounded probe synthesis* prompt
//!   feeding the full conversation transcript and a crisp five-line
//!   [`build_solver_brief`] (QuickXplain conflicts, border tail risks, STNU
//!   wait/squeeze alerts, defeated arguments, unprobed provisional caps)
//!   into the AtomicFacts probe generator.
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
use crate::domains::{DomainPack, effective_crux_checklist};
use crate::epistemic::{CredalInterval, ExpandedChoice, ProbeResponse, RelativeOddsBand};
use crate::models::{
    ArgumentNode, BoardEdge, BoardEdgeKind, BoardNode, BoardNodeKind, BoardNodeState,
    DecisionStatus, Module, OrderedCheck, ProspectGraph, ResourceBorder, ScenarioTest, Seam,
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
use crate::solvers::stnu::{LinkKind, TemporalLink};
use crate::workspace_solver::{BorderState, BorderStatus, WorkspaceDiagnostics, WorkspaceSolver, refresh_border_label};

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
    /// Iteration 5 (OPEN division of labour): a clean, conversational
    /// rendering of `question` for human / simulated-user turns. The
    /// structured `question` + options stay under the hood for
    /// Studio/JSON; no robotic boilerplate (`Prospector probe [...]`,
    /// VoI pills, expanded-choice instructions, mismatched A/B labels)
    /// is ever shown to the human when this is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natural_question: Option<String>,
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
        natural_question: None,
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
    if flat.chars().count() <= max {
        // Legacy stored text already cut mid-word (marker included):
        // end it at a word boundary instead of passing the fragment
        // through verbatim (reaudit #7).
        return crate::compilers::trim_legacy_fragment(&flat);
    }
    // Never cut mid-word: cut at the last whitespace inside the budget.
    let prefix: String = flat.chars().take(max.saturating_sub(1)).collect();
    let cut = prefix.rfind(|c: char| c.is_whitespace()).unwrap_or(prefix.len());
    format!("{}…", prefix[..cut].trim_end())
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
    /// Provisional border ids the user explicitly declined ("not my
    /// limits"): removed from the graph, recorded in
    /// `declined_border_ids`, and never re-added/re-probed provisionally.
    #[serde(default)] pub borders_decline: Vec<String>,
    /// Ordered multi-step checks to append/upsert (by id), in sequence.
    #[serde(default)] pub ordered_checks_add: Vec<OrderedCheck>,
    /// Wholesale replacement sequence for `graph.ordered_checks`
    /// ("both, in order" corrections replace the prior sequence).
    #[serde(default)] pub ordered_checks_set: Option<Vec<OrderedCheck>>,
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

/// Lightweight flat facts an LLM returns per turn (Elicitation v2).
///
/// This replaces the nested GraphDiff as the *bridge* schema: frontier and
/// especially 0.9B-1.7B models reliably emit six flat lists of short
/// strings, whereas a giant nested GraphDiff JSON on every turn starved
/// their reasoning and warrant discovery (see
/// `benchmarks/grill_me_eval/RESULTS.md`). Every field defaults, so `{}`,
/// a single string (normalised to a one-element list by the CLI bridge),
/// or a partial object are all valid. Deterministic translation into a
/// [`GraphDiff`] lives in [`facts_to_diff`]; the GraphDiff itself remains
/// the internal application format (`apply_diff`) and a legacy fallback
/// when a provider ignores the AtomicFacts prompt.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AtomicFacts {
    /// 3-4 concrete contrasting end-to-end archetypes, each
    /// `"<short name> :: <how it works> :: <main tradeoff>"`.
    #[serde(default, alias = "archetype")]
    pub archetypes: Vec<String>,
    /// Hard limits / vetoes / non-negotiables, one plain sentence each.
    #[serde(default, alias = "constraints")]
    pub constraints_or_vetoes: Vec<String>,
    /// Numeric caps with units, e.g. `"<metric> <= <num> <unit> HARD"`.
    #[serde(default, alias = "caps")]
    pub caps_or_borders: Vec<String>,
    /// Candidates ruled out, `"<candidate> :: <reason it fails>"`.
    #[serde(default, alias = "rejected")]
    pub rejected_with_reason: Vec<String>,
    /// Hidden bridge assumptions, `"<assumption> ; spike: <verification>"`.
    #[serde(default, alias = "warrants")]
    pub unspoken_warrants: Vec<String>,
    /// Orthogonal design dimensions (Iteration 5 SBCE), each
    /// `"<dimension name> :: <option 1> | <option 2> | <option 3>"`.
    #[serde(default, alias = "dimension")]
    pub dimensions: Vec<String>,
    /// Tempting candidates that fail coupled constraints (Iteration 5),
    /// each `"<candidate> :: <exact coupled constraints that kill it>"`.
    #[serde(default, alias = "foil")]
    pub foils: Vec<String>,
    /// Razor-sharp natural questions for the user (2-3 per turn).
    #[serde(default, alias = "next_question")]
    pub next_questions: Vec<String>,
    /// PR #15 executable accounting: per-option border draws,
    /// `"<dim>=<option> :: <lower>..<upper> <unit> [on <border>]"`
    /// (a single `<num> <unit>` means lower == upper).
    #[serde(default, alias = "cost", alias = "option_costs")]
    pub costs: Vec<String>,
    /// PR #15 executable accounting: fixed component/module draws,
    /// `"<component> :: <lower>..<upper> <unit> [on <border>]"`.
    #[serde(default, alias = "draw", alias = "fixed_draws")]
    pub draws: Vec<String>,
    /// PR #15 executable incompatibilities,
    /// `"<dim_a>=<opt_a> :: <dim_b>=<opt_b> :: <reason>"`.
    #[serde(default, alias = "incompat", alias = "incompatibility")]
    pub incompatibilities: Vec<String>,
    /// PR Task-1 ordered multi-step checks, each
    /// `"<step 1> -> <step 2> [:: <rationale>]"` (Micro-DSL `CHECK_ORDER:`).
    #[serde(default, alias = "check_order", alias = "ordered_check", alias = "ordered_checks")]
    pub ordered_checks: Vec<String>,
}

impl AtomicFacts {
    /// True when every field is empty (a no-op reply).
    pub fn is_empty(&self) -> bool {
        self.archetypes.is_empty()
            && self.constraints_or_vetoes.is_empty()
            && self.caps_or_borders.is_empty()
            && self.rejected_with_reason.is_empty()
            && self.unspoken_warrants.is_empty()
            && self.dimensions.is_empty()
            && self.foils.is_empty()
            && self.next_questions.is_empty()
            && self.costs.is_empty()
            && self.draws.is_empty()
            && self.incompatibilities.is_empty()
            && self.ordered_checks.is_empty()
    }
    /// Total number of fact strings across all six fields.
    pub fn fact_count(&self) -> usize {
        self.archetypes.len()
            + self.constraints_or_vetoes.len()
            + self.caps_or_borders.len()
            + self.rejected_with_reason.len()
            + self.unspoken_warrants.len()
            + self.dimensions.len()
            + self.foils.len()
            + self.next_questions.len()
            + self.costs.len()
            + self.draws.len()
            + self.incompatibilities.len()
            + self.ordered_checks.len()
    }
}

// ---------------------------------------------------------------------------
// Ultra-compact line-oriented Micro-DSL (Elicitation v3)
// ---------------------------------------------------------------------------

fn is_micro_decor(c: char) -> bool {
    matches!(c, '#' | '*' | '_' | '`' | '>')
}

fn strip_micro_leading_decor(s: &str) -> &str {
    s.trim_start_matches(|c: char| is_micro_decor(c) || c == '-' || c.is_whitespace())
}

/// Strip `<think>...</think>` reasoning blocks (closed, orphan-closed, or
/// unclosed-to-EOF) so directives quoted inside reasoning can never inject
/// hallucinated facts into the graph.
fn strip_think_blocks(raw: &str) -> String {
    // PR #15 (Opus P2-2): a closing tag BEFORE any opening tag means a
    // prefilled-think template (Qwen3/R1-style) — everything up to and
    // including that leading `</think>` is reasoning, never facts.
    {
        let lower0 = raw.to_ascii_lowercase();
        let first_open = lower0.find("<think");
        if let Some(close_rel) = lower0.find("</think")
            && first_open.is_none_or(|o| close_rel < o)
        {
            let end = close_rel + lower0[close_rel..].find('>').map(|p| p + 1).unwrap_or(8);
            return strip_think_blocks(&raw[end..]);
        }
    }
    let lower = raw.to_ascii_lowercase();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        let open = lower[i..].find("<think");
        let close = lower[i..].find("</think");
        match (open, close) {
            (Some(o), Some(c)) if o < c => {
                out.push_str(&raw[i..i + o]);
                i += c + lower[i + c..].find('>').map(|p| p + 1).unwrap_or(8);
            }
            (Some(_), Some(c)) => {
                // Stray closing tag before any opening: drop through it.
                out.push_str(&raw[i..i + c]);
                i += c + lower[i + c..].find('>').map(|p| p + 1).unwrap_or(8);
            }
            (Some(o), None) => {
                out.push_str(&raw[i..i + o]);
                break;
            }
            (None, Some(c)) => {
                out.push_str(&raw[i..i + c]);
                i += c + lower[i + c..].find('>').map(|p| p + 1).unwrap_or(8);
            }
            (None, None) => {
                out.push_str(&raw[i..]);
                break;
            }
        }
    }
    out
}

/// Parse one Micro-DSL directive line into its canonical directive name
/// and the cleaned value after the colon. Leading markdown decoration
/// (`#`, `*`, `_`, backticks, bullets, numbering) and decoration around
/// the head/colon are stripped, so `**ARCHETYPE:** x`, `**CAP**: ...`,
/// `### VETO:` and backtick-wrapped lines all parse. The seven canonical
/// tags are accepted in exact UPPERCASE or exact lowercase (`archetype:`,
/// `veto:`, `cap:`, `reject:`, `warrant:`, `lead:`, `ask:` — tiny-model
/// drift tolerance without false positives); title/mixed case is rejected.
/// Aliases `CONSTRAINT:` / `QUESTION:` stay UPPERCASE-only, so ordinary
/// prose (`Constraint: I need to think`, `constraint: ...`) can never
/// inject facts.
fn micro_directive(line: &str) -> Option<(&'static str, String)> {
    let mut t = strip_micro_leading_decor(line.trim());
    // Numbered lists (`1. ARCHETYPE: ...`) emitted by small models.
    {
        let digits: usize = t.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0
            && matches!(t[digits..].chars().next(), Some('.') | Some(')'))
        {
            t = strip_micro_leading_decor(t[digits + 1..].trim_start());
        }
    }
    let (head, rest) = t.split_once(':')?;
    let head = head.trim().trim_matches(|c: char| is_micro_decor(c) || c.is_whitespace());
    if head.is_empty() || head.split_whitespace().count() != 1 {
        return None;
    }
    // Exact match only, no case folding: the seven canonical tags accept
    // UPPERCASE or lowercase; aliases CONSTRAINT/QUESTION are UPPERCASE-only.
    let canonical = match head {
        "ARCHETYPE" | "archetype" => "ARCHETYPE",
        "VETO" | "veto" | "CONSTRAINT" => "VETO",
        "CAP" | "cap" => "CAP",
        "REJECT" | "reject" => "REJECT",
        "WARRANT" | "warrant" => "WARRANT",
        "LEAD" | "lead" => "LEAD",
        "DIM" | "dim" => "DIM",
        "FOIL" | "foil" => "FOIL",
        "COST" | "cost" => "COST",
        "DRAW" | "draw" => "DRAW",
        "INCOMPAT" | "incompat" | "INCOMPATIBILITY" => "INCOMPAT",
        "CHECK_ORDER" | "check_order" => "CHECK_ORDER",
        "ASK" | "ask" | "QUESTION" => "ASK",
        _ => return None,
    };
    let rest = rest
        .trim()
        .trim_start_matches(|c: char| is_micro_decor(c) || c.is_whitespace())
        .trim_end_matches(|c: char| is_micro_decor(c) || c.is_whitespace());
    Some((canonical, rest.to_string()))
}

fn fmt_micro_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

fn normalize_time_unit_token(token: &str) -> Option<String> {
    let t = token
        .trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '.'))
        .to_ascii_lowercase();
    match t.as_str() {
        "d" | "day" | "days" => Some("days".to_string()),
        "wk" | "wks" | "week" | "weeks" => Some("weeks".to_string()),
        "mo" | "month" | "months" => Some("months".to_string()),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some("hours".to_string()),
        "min" | "mins" | "minute" | "minutes" => Some("minutes".to_string()),
        _ => None,
    }
}

/// Truncation sentinel for CAP lines: the last whitespace-delimited token
/// must be exactly `HARD` or `SOFT` (whole word, punctuation-decorated
/// forms tolerated). A reply cut mid-CAP (`unit_bom_usd <= 1`) has no
/// sentinel and is dropped instead of becoming a bogus 1-unit HARD border.
/// Whole-word matching keeps `hardware` from matching `hard`.
fn cap_has_hard_soft_sentinel(text: &str) -> bool {
    let last = text.split_whitespace().last().unwrap_or_default();
    let word = last.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '*' | '_' | '`' | ')' | ']'));
    word.eq_ignore_ascii_case("hard") || word.eq_ignore_ascii_case("soft")
}

/// A CAP line counts only when a number carries an explicit recognised
/// unit (next token or attached suffix). This is the truncation guard:
/// `CAP: budget <= 3` cut mid-line is dropped instead of becoming a
/// bogus 3-unit border, while every preceding valid line still parses.
fn cap_has_explicit_unit(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let tokens: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    // A metric id that itself names the unit (`schedule_days <= 30 HARD`,
    // observed from K2-Horizon-0.9B) is explicit enough; a bare truncated
    // `budget <= 3` still has no unit anywhere and stays dropped.
    let metric_names_unit = tokens.iter().any(|t| {
        t.to_ascii_lowercase()
            .split(['_', '-'])
            .any(|part| normalize_unit_token(part, "", &[], &lower, false).is_some() || normalize_time_unit_token(part).is_some())
    });
    if metric_names_unit
        && tokens.iter().any(|t| parse_leading_number(t).is_some_and(|(v, _, _)| v.is_finite()))
    {
        return true;
    }
    for (i, token) in tokens.iter().enumerate() {
        let Some((value, suffix, _)) = parse_leading_number(token) else { continue };
        if !value.is_finite() {
            continue;
        }
        let following: Vec<String> = tokens.iter().skip(i + 1).take(3).cloned().collect();
        if !suffix.is_empty()
            && normalize_unit_token(token, &suffix, &following, &lower, false).is_some()
        {
            return true;
        }
        if let Some(next) = tokens.get(i + 1)
            && normalize_unit_token(next, "", &following, &lower, token.contains('$')).is_some()
        {
            return true;
        }
    }
    false
}

/// `LEAD: <task> <min>..<max> <unit>` -> a constraint sentence the
/// existing temporal-window parser turns into a `TemporalLink`. Lines
/// without a complete `<min>..<max> <unit>` range (e.g. truncated
/// mid-line) are dropped, never half-parsed.
fn format_lead_constraint(task: &str, min: f64, max: f64, unit: &str) -> String {
    let (lo, hi) = (min.min(max), min.max(max));
    let range = format!("{}-{} {}", fmt_micro_number(lo), fmt_micro_number(hi), unit);
    if task.to_ascii_lowercase().contains("lead") {
        format!("{task} is {range}")
    } else {
        format!("{task} lead time is {range}")
    }
}

fn micro_lead_to_constraint(value: &str) -> Option<String> {
    if !value.contains("..") {
        // Dash-range drift from tiny models (`LEAD: 3D-printing lead 5-7
        // days`, K2-Horizon-0.9B): same complete-range requirement.
        let tokens: Vec<&str> = value.split_whitespace().collect();
        for i in 1..tokens.len() {
            if tokens[i] == "-" && i + 2 < tokens.len() {
                let lo: f64 = tokens[i - 1].trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']')).parse().ok()?;
                let hi: f64 = tokens[i + 1].trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']')).parse().ok()?;
                let unit = normalize_time_unit_token(tokens[i + 2])?;
                let task = tokens[..i - 1].join(" ");
                if task.is_empty() || lo < 0.0 || hi < 0.0 { return None; }
                return Some(format_lead_constraint(&task, lo, hi, &unit));
            }
            if let Some((lo, suffix, Some(hi))) = parse_leading_number(tokens[i]) {
                let unit_raw = if suffix.is_empty() {
                    tokens.get(i + 1).copied().unwrap_or_default().to_string()
                } else {
                    suffix.clone()
                };
                let unit = normalize_time_unit_token(&unit_raw)?;
                let task = tokens[..i].join(" ");
                if task.is_empty() || lo < 0.0 || hi < 0.0 { return None; }
                return Some(format_lead_constraint(&task, lo, hi, &unit));
            }
        }
        return None;
    }
    let (left, right) = value.split_once("..")?;
    let left_tokens: Vec<&str> = left.split_whitespace().collect();
    if left_tokens.len() < 2 {
        return None;
    }
    let (min, _, _) = parse_leading_number(left_tokens[left_tokens.len() - 1])?;
    let task = left_tokens[..left_tokens.len() - 1].join(" ");
    if task.trim().is_empty() {
        return None;
    }
    let right = right.trim();
    let (max_str, suffix) = split_leading_numeric(right);
    if max_str.is_empty() {
        return None;
    }
    let max: f64 = max_str.replace(',', "").parse().ok()?;
    // `suffix` is everything after the max number: attached (`28days`)
    // or the following words (`28 days`) -- either way the unit is its
    // first whitespace-delimited token, trimmed.
    let unit_raw = suffix.split_whitespace().next().map(str::to_string).unwrap_or_default();
    let unit = normalize_time_unit_token(&unit_raw)?;
    if !min.is_finite() || !max.is_finite() || min < 0.0 || max < 0.0 {
        return None;
    }
    Some(format_lead_constraint(&task, min, max, &unit))
}

/// Parse the ultra-compact line-oriented Micro-DSL an LLM emits per turn
/// (Elicitation v3) into [`AtomicFacts`]:
///
/// ```text
/// ARCHETYPE: <concrete name> :: <how it works and core tradeoff>
/// DIM: <dimension name> :: <option 1> | <option 2> | <option 3>
/// FOIL: <tempting candidate> :: <coupled constraints that kill it>
/// VETO: <non-negotiable requirement or hard constraint>
/// CAP: <metric> <= <num> <unit> [HARD|SOFT]
/// REJECT: <option> :: <why it fails>
/// WARRANT: <claim> :: assumes <unspoken assumption / what could break it>
/// LEAD: <task> <min>..<max> <unit>
/// CHECK_ORDER: <step 1> -> <step 2> [:: <rationale>]
/// ASK: <crisp natural high-leverage question>
/// ```
///
/// Zero JSON braces/quoting/escaping: each directive is one line, so a
/// reply truncated mid-line by a 0.9B/1.7B model still yields every
/// preceding valid directive with no retry. `<think>...</think>` blocks
/// are stripped first and the seven canonical tags accept only exact
/// UPPERCASE or exact lowercase (aliases stay UPPERCASE-only), so prose
/// and reasoning can never inject facts. Incomplete CAP/LEAD lines (missing
/// unit, HARD/SOFT sentinel, or range) are dropped; other directives keep their value
/// verbatim (cleaned) for the deterministic [`facts_to_diff`] stage.
/// Returns `None` when no valid directive line is present, so callers
/// fall back to AtomicFacts JSON / legacy GraphDiff JSON.
pub fn parse_micro_dsl(raw: &str) -> Option<AtomicFacts> {
    let cleaned = strip_think_blocks(raw);
    let mut facts = AtomicFacts::default();
    for line in cleaned.lines() {
        let Some((kind, value)) = micro_directive(line) else { continue };
        let value = clean_fact(&value);
        if value.is_empty() {
            continue;
        }
        match kind {
            "ARCHETYPE" => facts.archetypes.push(value),
            "VETO" => facts.constraints_or_vetoes.push(value),
            "CAP" => {
                if cap_has_explicit_unit(&value) && cap_has_hard_soft_sentinel(&value) {
                    facts.caps_or_borders.push(value);
                }
            }
            "REJECT" => facts.rejected_with_reason.push(value),
            "WARRANT" => facts.unspoken_warrants.push(value),
            "LEAD" => {
                if let Some(constraint) = micro_lead_to_constraint(&value) {
                    facts.constraints_or_vetoes.push(constraint);
                }
            }
            "DIM" => facts.dimensions.push(value),
            "FOIL" => facts.foils.push(value),
            "COST" => facts.costs.push(value),
            "DRAW" => facts.draws.push(value),
            "INCOMPAT" => facts.incompatibilities.push(value),
            "CHECK_ORDER" => facts.ordered_checks.push(value),
            "ASK" => facts.next_questions.push(value),
            _ => {}
        }
    }
    if facts.is_empty() { None } else { Some(facts) }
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
    {
        let mut seen_declined = BTreeSet::new();
        diff.borders_decline.retain(|id| {
            let id = id.trim();
            !id.is_empty() && seen_declined.insert(id.to_string())
        });
        for id in &mut diff.borders_decline {
            *id = id.trim().to_string();
        }
    }
    let sanitize_checks = |checks: &mut Vec<OrderedCheck>| {
        let mut seen_ids = BTreeSet::new();
        checks.retain_mut(|c| {
            c.label = clean_fact(&c.label);
            c.rationale = c.rationale.trim().to_string();
            c.id = c.id.trim().to_string();
            if c.id.is_empty() && !c.label.is_empty() {
                c.id = slug_truncate(&c.label, 48);
            }
            let dedupe_refs = |refs: &mut Vec<ChoiceRef>| {
                let mut seen = BTreeSet::new();
                refs.retain(|r| {
                    !r.dimension.trim().is_empty()
                        && !r.option.trim().is_empty()
                        && seen.insert((slugify(&r.dimension), slugify(&r.option)))
                });
            };
            dedupe_refs(&mut c.requires_options);
            dedupe_refs(&mut c.incompatible_options);
            !c.label.is_empty() && !c.id.is_empty() && seen_ids.insert(c.id.clone())
        });
    };
    sanitize_checks(&mut diff.ordered_checks_add);
    if let Some(set) = &mut diff.ordered_checks_set {
        sanitize_checks(set);
    }
    for probe in &mut diff.probes {
        probe.sanitize();
        if probe.id.trim().is_empty() { probe.id = format!("llm-{}-{}", probe.kind.slug(), slugify(&probe.question)); }
    }
    let fix_hyp = |h: &mut Hypothesis| { if !h.prior.is_finite() || h.prior <= 0.0 { h.prior = 1.0; } };
    for h in &mut diff.hypotheses_add { fix_hyp(h); }
    if let Some(list) = &mut diff.hypotheses_replace { for h in list { fix_hyp(h); } }
}

// ---------------------------------------------------------------------------
// AtomicFacts -> GraphDiff deterministic translation (Elicitation v2)
// ---------------------------------------------------------------------------

fn clean_fact(s: &str) -> String { s.split_whitespace().collect::<Vec<_>>().join(" ").trim().trim_matches(['.', ' ']).to_string() }

fn clean_fact_list(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    for item in items {
        let c = clean_fact(item);
        if !c.is_empty() && seen.insert(c.to_ascii_lowercase()) { out.push(c); }
    }
    out
}

/// Split `"<name> :: <rest>"` (or em-dash / first short colon) into name/rest.
fn split_name_desc(s: &str) -> (String, String) {
    let text = clean_fact(s);
    if let Some((a, b)) = text.split_once("::") { return (a.trim().to_string(), b.trim().to_string()); }
    for sep in [" \u{2014} ", " \u{2013} "] {
        if let Some((a, b)) = text.split_once(sep) && a.chars().count() <= 80 { return (a.trim().to_string(), b.trim().to_string()); }
    }
    if let Some((a, b)) = text.split_once(": ")
        && a.chars().count() <= 70
        && a.split_whitespace().count() <= 8
    {
        return (a.trim().to_string(), b.trim().to_string());
    }
    (text.clone(), String::new())
}

/// Archetype name as a morphology option label: human-readable (judge-
/// visible keywords survive) but free of signature separators.
fn archetype_option_label(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if matches!(c, '|' | '=' | ',' | ';') { ' ' } else { c }).collect();
    let flat = clean_fact(&cleaned);
    if flat.is_empty() { "unnamed_archetype".to_string() } else { truncate(&flat, 90) }
}

const FACT_STOPWORDS: &[&str] = &["the", "and", "for", "with", "that", "this", "must", "should", "would", "from", "into", "over", "under", "only", "than", "then", "them", "they", "were", "been", "have", "has", "are", "was", "will", "your", "you", "our", "its", "it", "is", "a", "an", "per", "all"];

fn significant_fact_tokens(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3 && !FACT_STOPWORDS.contains(t))
        .map(str::to_string)
        .collect()
}

fn fact_token_set(text: &str) -> BTreeSet<String> { significant_fact_tokens(text).into_iter().collect() }

fn slug_truncate(s: &str, max: usize) -> String {
    let slug = slugify(s);
    let out: String = slug.chars().take(max).collect();
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() { "item".to_string() } else { trimmed }
}

fn option_mentioned_in(text: &str, option: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let opt_lower = option.to_ascii_lowercase();
    if !opt_lower.is_empty() && lower.contains(&opt_lower) { return true; }
    let text_slug = slugify(&lower);
    let opt_slug = slugify(option);
    if opt_slug.len() >= 3 && text_slug.contains(&opt_slug) { return true; }
    let text_tokens = fact_token_set(text);
    let opt_tokens: Vec<String> = significant_fact_tokens(option);
    if opt_tokens.is_empty() { return false; }
    let covered = opt_tokens.iter().filter(|t| {
        text_tokens.contains(*t)
            || (t.len() >= 4 && text_tokens.iter().any(|tt| tt.len() >= 4 && (tt.contains(t.as_str()) || t.contains(tt.as_str()))))
    }).count();
    if covered == 0 { return false; }
    let total = opt_tokens.len();
    covered as f64 / total as f64 >= 0.6 && (total < 2 || covered >= 2 || covered == total)
}

fn mentioned_options(text: &str, candidates: &[(String, String)]) -> Vec<(String, String)> {
    candidates.iter().filter(|(_, opt)| option_mentioned_in(text, opt)).cloned().collect()
}

/// Parse `dim=opt` literals a model may embed in an archetype string.
fn parse_dim_literals(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"'));
        let Some((left, right)) = token.split_once('=') else { continue };
        let left_clean = left.trim();
        let right_clean = right.trim();
        if left_clean.len() < 2
            || !left_clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            || right_clean.is_empty()
            || !right_clean.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            || ["cost", "price", "budget", "time", "total", "under", "below", "above"]
                .iter()
                .any(|w| left_clean.eq_ignore_ascii_case(w))
        {
            continue;
        }
        let pair = (slug_truncate(left_clean, 40), right_clean.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_').to_string());
        if !pair.1.is_empty() && !out.contains(&pair) { out.push(pair); }
    }
    out
}

#[derive(Debug, Clone)]
struct ParsedNumber { value: f64, unit: String }

fn normalize_unit_token(token: &str, suffix: &str, following: &[String], whole_lower: &str, had_dollar: bool) -> Option<String> {
    let tok = token.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '.')).to_ascii_lowercase();
    let cand = if !suffix.is_empty() { suffix.to_ascii_lowercase() } else { tok };
    let unit = match cand.as_str() {
        "usd" | "dollars" | "dollar" | "eur" | "euros" | "$" => "USD",
        "days" | "day" => "days",
        "weeks" | "week" | "wks" | "wk" => "weeks",
        "months" | "month" | "mo" => "months",
        "hours/week" | "hours-per-week" | "hrs/week" => "hours/week",
        "hours" | "hour" | "hrs" | "hr" => {
            let week_nearby = following.iter().take(2).any(|t| t.contains("week"));
            if week_nearby || whole_lower.contains("hours/week") || whole_lower.contains("per week") { "hours/week" } else { "hours" }
        }
        "minutes" | "minute" | "mins" | "min" => "minutes",
        "%" | "percent" => "%",
        "grams" | "gram" => "g",
        "kg" => "kg",
        "mw" => "mW",
        "acres" | "acre" => "acres",
        other => {
            let plural = format!("{other}s");
            return match plural.as_str() {
                "dayss" => Some("days".to_string()),
                "weekss" => Some("weeks".to_string()),
                "monthss" => Some("months".to_string()),
                "hourss" => Some("hours".to_string()),
                "minutes" => Some("minutes".to_string()),
                "acress" => Some("acres".to_string()),
                _ if had_dollar => Some("USD".to_string()),
                _ => None,
            };
        }
    };
    Some(unit.to_string())
}

/// True for ISO date-shaped tokens (`YYYY-MM-DD`, optional trailing
/// punctuation/suffix): these must never parse as numeric cap ranges
/// (`2027-03-01` -> schedule_days=2027 was a PR #9 red-team repro).
fn is_iso_date_token(token: &str) -> bool {
    let t = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '"' | ',' | ';' | '.'));
    let parts: Vec<&str> = t.split('-').collect();
    if parts.len() != 3 { return false; }
    let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    digits(parts[0], 4)
        && digits(parts[1], 2)
        && parts[2].len() >= 2
        && parts[2].chars().take(2).all(|c| c.is_ascii_digit())
}

fn parse_leading_number(token: &str) -> Option<(f64, String, Option<f64>)> {
    let t = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '"'));
    if t.starts_with('-') || is_iso_date_token(t) { return None; }
    let had_range_dash = t.contains('-') && t.chars().next().is_some_and(|c| c.is_ascii_digit());
    if had_range_dash {
        let mut parts = t.splitn(2, '-');
        let a: f64 = parts.next()?.trim().trim_end_matches(',').parse().ok()?;
        let rest = parts.next()?;
        let (b_str, suffix) = split_leading_numeric(rest);
        let b: f64 = b_str.replace(',', "").parse().ok()?;
        if !a.is_finite() || !b.is_finite() { return None; }
        return Some((a, suffix.to_string(), Some(b)));
    }
    let after_dollar = t.trim_start_matches('$');
    let (num_str, suffix) = split_leading_numeric(after_dollar);
    if num_str.is_empty() { return None; }
    // Scientific notation (`1e3`, `1e400`): parse the full mantissa+exponent
    // instead of misreading `1` + suffix `e400`; overflow to non-finite is
    // rejected outright so it can never become a bogus cap value.
    if suffix.starts_with('e') || suffix.starts_with('E') {
        let exp_and_rest = &suffix[1..];
        let sign_len = usize::from(exp_and_rest.starts_with(['+', '-']));
        let digits: usize = exp_and_rest[sign_len..].chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            let exp = &exp_and_rest[..sign_len + digits];
            let value: f64 = format!("{}e{exp}", num_str.replace(',', "")).parse().ok()?;
            if !value.is_finite() { return None; }
            return Some((value, exp_and_rest[sign_len + digits..].to_string(), None));
        }
    }
    let mut value: f64 = num_str.replace(',', "").parse().ok()?;
    if !value.is_finite() { return None; }
    // k/M suffix scaling on the exact suffix only (`1.5k` -> 1500,
    // `2M` -> 2_000_000; `kg`/`mw`/`mW` unit suffixes are unaffected).
    value = match suffix {
        "k" | "K" => value * 1_000.0,
        "M" => value * 1_000_000.0,
        _ => value,
    };
    if !value.is_finite() { return None; }
    Some((value, suffix.to_string(), None))
}

fn split_leading_numeric(token: &str) -> (&str, &str) {
    let mut end = 0usize;
    for (i, c) in token.char_indices() {
        if c.is_ascii_digit() || c == '.' || c == ',' { end = i + c.len_utf8(); } else { break; }
    }
    (&token[..end], &token[end..])
}

/// First number in a cap string with its unit (scanning past counts like
/// "for 8 people" until a recognised unit or a `$` amount appears).
fn parse_number_unit(text: &str) -> Option<ParsedNumber> {
    let normalized = text.replace(['\u{2013}', '\u{2014}'], "-");
    let lower = normalized.to_ascii_lowercase();
    let tokens: Vec<String> = normalized.split_whitespace().map(str::to_string).collect();
    let mut fallback: Option<ParsedNumber> = None;
    for (i, token) in tokens.iter().enumerate() {
        let had_dollar = token.contains('$');
        let Some((value, suffix, _range_upper)) = parse_leading_number(token) else { continue };
        let following: Vec<String> = tokens.iter().skip(i + 1).take(3).cloned().collect();
        let next_token = tokens.get(i + 1).cloned().unwrap_or_default();
        let unit = normalize_unit_token(&next_token, &suffix, &following, &lower, had_dollar)
            .or_else(|| if suffix.is_empty() { None } else { normalize_unit_token(&suffix, "", &following, &lower, had_dollar) });
        let inferred = if lower.contains('$') || ["budget", "cost", "bom", "price", "usd", "dollar"].iter().any(|w| lower.contains(w)) {
            "USD"
        } else if lower.contains("per week") || lower.contains("weekly") {
            "hours/week"
        } else if ["deadline", "schedule", "pilot"].iter().any(|w| lower.contains(w)) {
            "days"
        } else {
            "units"
        };
        let parsed = ParsedNumber { value, unit: unit.unwrap_or_else(|| inferred.to_string()) };
        if parsed.unit != "units" { return Some(parsed); }
        if fallback.is_none() { fallback = Some(parsed); }
    }
    fallback
}

fn parse_dollar_amount(text: &str) -> Option<f64> {
    text.split_whitespace()
        .filter(|t| t.contains('$'))
        .find_map(|t| parse_leading_number(t.trim_start_matches(|c: char| !c.is_ascii_digit() && c != '$')).map(|(v, _, _)| v))
}

fn has_temporal_keyword(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["lead time", "lead-time", "prep", "cook", "bake", "simmer", "fab", "fabrication", "pcba", "delivery", "deliver", "wait", "bring-up", "bringup", "turnaround", "takes ", "window", "reheat", "ship in", "finish in", "complete in", "deadline in"]
        .iter()
        .any(|k| lower.contains(k))
}

/// Deterministic `(lower, upper, unit)` time window from a constraint
/// string (hyphen ranges, "between A and B days", or a single duration).
fn parse_temporal_window(text: &str) -> Option<(f64, f64, String)> {
    let normalized = text.replace('\u{2013}', "-");
    let tokens: Vec<String> = normalized.split_whitespace().map(str::to_string).collect();
    if !has_temporal_keyword(text) { return None; }
    for (i, token) in tokens.iter().enumerate() {
        let clean_tok = token.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']'));
        let time_unit = |t: &str| -> Option<String> {
            let owned = t.to_ascii_lowercase();
            match owned.trim_end_matches(|c: char| !c.is_ascii_alphabetic() && c != '/') {
                "days" | "day" => Some("days".to_string()),
                "weeks" | "week" => Some("weeks".to_string()),
                "months" | "month" => Some("months".to_string()),
                "hours" | "hour" | "hrs" => Some("hours".to_string()),
                "minutes" | "minute" | "mins" | "min" => Some("minutes".to_string()),
                _ => None,
            }
        };
        if let Some(unit) = time_unit(clean_tok) {
            if i == 0 { continue; }
            let prev = tokens[i - 1].trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']'));
            if let Some((a, _suffix, Some(b))) = parse_leading_number(prev) {
                if a >= 0.0 && b >= 0.0 { return Some((a.min(b), a.max(b), unit)); }
                continue;
            }
            if i >= 3 {
                let sep = tokens[i - 2].trim_matches(|c: char| matches!(c, ',' | ';'));
                let earlier = tokens[i - 3].trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']'));
                if ["and", "to", "-", "or"].contains(&sep.to_ascii_lowercase().as_str())
                    && let (Some((a, _, None)), Some((b, _, None))) = (parse_leading_number(earlier), parse_leading_number(prev))
                    && a >= 0.0 && b >= 0.0
                {
                    return Some((a.min(b), a.max(b), unit));
                }
            }
            if let Some((v, _, None)) = parse_leading_number(prev)
                && v > 0.0
            {
                // Round the halved lower bound to 1 decimal place
                // (v=3 -> 1.5, not the old (1.5).round()*10/10 = 2.0).
                return Some((((v * 0.5) * 10.0).round() / 10.0, v, unit));
            }
        }
        // "14-28-day" style single token.
        if let Some((a, suffix, Some(b))) = parse_leading_number(clean_tok)
            && let Some(unit) = time_unit(&suffix)
            && a >= 0.0 && b >= 0.0
        {
            return Some((a.min(b), a.max(b), unit));
        }
    }
    None
}

fn border_unit_keywords(unit: &str) -> &'static [&'static str] {
    match unit.to_ascii_lowercase().as_str() {
        "usd" => &["budget", "cost", "bom", "price", "spend", "total"],
        "days" | "weeks" => &["schedule", "deadline", "pilot", "ship", "bring", "timeline", "days", "weeks"],
        "hours/week" => &["weekly", "hours", "week"],
        "minutes" => &["minute", "minutes", "time", "cook", "prep"],
        "months" => &["month", "months", "timeline", "horizon"],
        "hours" => &["hour", "hours", "time"],
        _ => &[],
    }
}

/// Metric slug of a cap string: the text before `<=` (or the whole string
/// for prose caps), slugified. `wine_budget <= 8 USD` -> `wine_budget`,
/// distinct from a `budget <= 50 USD` cap even though both are USD
/// (PR #12 P1-1 border-overwrite protection).
fn cap_metric_slug(cap_text: &str) -> String {
    let before = cap_text.split("<=").next().unwrap_or(cap_text);
    let cleaned: String = before.chars().filter(|c| !matches!(c, '$' | '<' | '>')).collect();
    let slug = slug_truncate(&cleaned, 32);
    if slug.is_empty() || slug == "item" { "cap".to_string() } else { slug }
}

/// Distinctive milestone qualifiers of a cap metric (PR #15): the
/// content tokens before `<=` minus units/generic cap words/numbers.
/// "quote checkpoint <= 2 weeks" -> {quote, checkpoint}; "deployment
/// deadline <= 9 weeks" -> {deployment, deadline}. Disjoint qualifier
/// sets are DIFFERENT milestones and must never share one border id
/// (the old unit-based `schedule_weeks` fallback let a week-2 purchase
/// checkpoint silently overwrite the 9-week deployment deadline).
fn cap_milestone_qualifiers(text: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "cap", "max", "maximum", "hard", "soft", "limit", "ceiling", "target",
        "weeks", "week", "days", "day", "months", "month", "hours", "hour",
        "minutes", "minute", "usd", "dollars", "dollar", "total", "net",
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    let before = text.split("<=").next().unwrap_or(text);
    before.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty() && !t.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(t))
        .map(str::to_string)
        .collect()
}

fn milestone_qualifiers_disjoint(a_text: &str, b_text: &str) -> bool {
    // Only two explicit `<=` caps can be distinct milestones — a seeded
    // pack border label ("Bring-Up Horizon", no `<=`) is a provisional
    // placeholder the user's cap is meant to calibrate by unit.
    if !a_text.contains("<=") || !b_text.contains("<=") { return false; }
    let a = cap_milestone_qualifiers(a_text);
    let b = cap_milestone_qualifiers(b_text);
    !a.is_empty() && !b.is_empty() && a.intersection(&b).next().is_none()
}

fn deterministic_border_id(unit: &str, text_lower: &str) -> String {
    match unit.to_ascii_lowercase().as_str() {
        "usd" => if text_lower.contains("bom") || text_lower.contains("unit") { "unit_bom_usd".to_string() } else { "budget_usd".to_string() },
        "days" => if text_lower.contains("schedule") || text_lower.contains("pilot") || text_lower.contains("ship") { "schedule_days".to_string() } else { "deadline_days".to_string() },
        "weeks" => "schedule_weeks".to_string(),
        "hours/week" => "weekly_hours".to_string(),
        "minutes" => "time_minutes".to_string(),
        "months" => "time_months".to_string(),
        "hours" => "time_hours".to_string(),
        other => format!("{}_cap", slug_truncate(other, 24)),
    }
}

/// Semantic scope qualifiers that distinguish two caps sharing a unit:
/// a per-unit BOM cap and a total project budget are different borders
/// even though both are USD (PR #9 red-team: merging them silently
/// overwrote one ceiling with the other).
const CAP_UNIT_SCOPE: &[&str] = &["unit", "unit_bom", "bom", "per_unit"];
const CAP_TOTAL_SCOPE: &[&str] = &["total", "project", "overall", "aggregate"];

fn cap_qualifier_tokens(text_lower: &str) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = text_lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    if text_lower.contains("per unit") || text_lower.contains("per_unit") { out.insert("per_unit".to_string()); out.insert("unit".to_string()); }
    if text_lower.contains("unit_bom") { out.insert("unit".to_string()); out.insert("bom".to_string()); }
    out
}

/// True when both texts carry scope qualifiers from opposite scopes
/// (unit-scope vs total-scope) \u{2014} such caps must never share a border.
fn cap_qualifiers_conflict(a_text: &str, b_text: &str) -> bool {
    let a = cap_qualifier_tokens(&a_text.to_ascii_lowercase());
    let b = cap_qualifier_tokens(&b_text.to_ascii_lowercase());
    let has = |set: &BTreeSet<String>, group: &[&str]| group.iter().any(|g| set.contains(*g));
    (has(&a, CAP_UNIT_SCOPE) && has(&b, CAP_TOTAL_SCOPE)) || (has(&a, CAP_TOTAL_SCOPE) && has(&b, CAP_UNIT_SCOPE))
}

fn choose_border_id(graph: &ProspectGraph, new_borders: &[ResourceBorder], unit: &str, text: &str) -> String {
    let text_lower = text.to_ascii_lowercase();
    let existing: Vec<&ResourceBorder> = graph.resource_borders.iter().chain(new_borders.iter()).filter(|b| b.unit.eq_ignore_ascii_case(unit)).collect();
    // Never merge into a border whose semantic qualifiers conflict with
    // this cap (e.g. a total-project cap must not reuse the unit-BOM
    // border, even when it is the only same-unit border).
    let compatible: Vec<&&ResourceBorder> = existing.iter()
        .filter(|b| !cap_qualifiers_conflict(text, &format!("{} {}", b.id, b.label)))
        .collect();
    if compatible.len() == 1 { return compatible[0].id.clone(); }
    if !compatible.is_empty() {
        let det = deterministic_border_id(unit, &text_lower);
        if compatible.iter().any(|b| b.id == det) { return det; }
        let group = border_unit_keywords(unit);
        let mut best: Option<(&ResourceBorder, usize)> = None;
        for b in &compatible {
            let hay = format!("{} {}", b.id, b.label).to_ascii_lowercase();
            let score = group.iter().filter(|k| text_lower.contains(**k) && hay.contains(**k)).count();
            if score > 0 && best.as_ref().is_none_or(|(_, s)| score > *s) { best = Some((b, score)); }
        }
        if let Some((b, _)) = best { return b.id.clone(); }
        return compatible[0].id.clone();
    }
    // No compatible border: mint a distinct deterministic id, disambiguated
    // by scope if the base id is already taken by a conflicting border.
    let det = deterministic_border_id(unit, &text_lower);
    if !existing.iter().any(|b| b.id == det) { return det; }
    let tokens = cap_qualifier_tokens(&text_lower);
    let suffix = if CAP_TOTAL_SCOPE.iter().any(|g| tokens.contains(*g)) { "total" } else { "unit" };
    let mut candidate = format!("{det}_{suffix}");
    let mut n = 2usize;
    while existing.iter().any(|b| b.id == candidate) {
        candidate = format!("{det}_{suffix}-{n}");
        n += 1;
    }
    candidate
}

fn is_hard_cap_text(text_lower: &str) -> bool {
    // Iteration 3 Micro-DSL emits an explicit SOFT marker for soft caps;
    // a soft word must read as soft (the legacy plain-cap default is hard).
    // Whole-word matching only: `hardware` must never match `hard`.
    let words: Vec<&str> = text_lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let hard_word = words.contains(&"hard");
    let soft_word = words.contains(&"soft");
    if soft_word && !hard_word {
        return false;
    }
    !(["roughly", "about", "around", "target", "prefer", "stretch", "flexible", "approximately", "~"].iter().any(|w| text_lower.contains(w))
        && !hard_word)
}

fn veto_like_text(text_lower: &str) -> bool {
    let tokens = fact_token_set(text_lower);
    let raw_words: Vec<&str> = text_lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    raw_words.iter().any(|t| ["must", "never", "veto", "forbidden", "prohibited", "banned", "allergy", "allergic", "anaphylaxis"].contains(t))
        || tokens.iter().any(|t| ["never", "veto", "forbidden", "prohibited", "banned", "allergy", "allergic", "anaphylaxis"].contains(&t.as_str()))
        || ["must not", "cannot", "can not", "non-negotiable", "non negotiable", "hard cap", "hard veto", "not allowed", "must hold"].iter().any(|p| text_lower.contains(p))
        || text_lower.starts_with("no ")
}

fn stub_module(id: &str, name: &str, purpose: &str) -> Module {
    Module { id: id.to_string(), name: name.to_string(), purpose: purpose.to_string(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new(), parent_ideas: vec![]  }
}

fn unique_fact_id(base: &str, used: &mut BTreeSet<String>) -> String {
    let mut candidate = base.to_string();
    let mut n = 2usize;
    while !used.insert(candidate.clone()) {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    candidate
}

struct ParsedArchetype { name: String, option_label: String, full: String, desc: String, literals: Vec<(String, String)> }

/// A usable archetype name carries at least one alphanumeric character
/// and is not a bare literal placeholder (`null`/`true`/`false`/`none`/`{}`).
fn is_valid_archetype_name(name: &str) -> bool {
    let trimmed = name.trim();
    if !trimmed.chars().any(|c| c.is_ascii_alphanumeric()) { return false; }
    !matches!(trimmed.to_ascii_lowercase().as_str(), "null" | "true" | "false" | "none" | "{}" | "[]" | "n/a" | "na")
}

/// Parsed `<lower>..<upper> <unit> [on <border>]` accounting amount
/// (PR #15). A single `<num> <unit>` yields lower == upper.
#[derive(Debug, Clone)]
struct ParsedAccounting {
    lower: f64,
    upper: f64,
    unit: String,
    on: Option<String>,
}

fn parse_accounting_amount(text: &str) -> Option<ParsedAccounting> {
    let trimmed = text.trim();
    if trimmed.is_empty() { return None; }
    // Split a trailing " on <border_or_metric>" (short tail only, so
    // prose containing "on" elsewhere cannot swallow the amount).
    let lower_text = trimmed.to_ascii_lowercase();
    let mut amount_part = trimmed.to_string();
    let mut on_part: Option<String> = None;
    let mut search_from = 0usize;
    while let Some(rel) = lower_text[search_from..].find(" on ") {
        let idx = search_from + rel;
        let tail = trimmed[idx + 4..].trim();
        if !tail.is_empty() && tail.split_whitespace().count() <= 5 {
            amount_part = trimmed[..idx].trim().to_string();
            on_part = Some(tail.trim_matches(|c: char| matches!(c, '.' | ',' | ';')).to_string());
            break;
        }
        search_from = idx + 4;
    }
    let had_dollar = amount_part.contains('$');
    let norm = amount_part.replace("..", " .. ");
    let tokens: Vec<&str> = norm.split_whitespace().collect();
    let num_at = |i: usize| -> Option<(f64, String)> {
        let (v, suffix, range_hi) = parse_leading_number(tokens[i])?;
        if range_hi.is_some() || !v.is_finite() || v < 0.0 { return None; }
        Some((v, suffix))
    };
    let mut first: Option<usize> = None;
    for i in 0..tokens.len() {
        if num_at(i).is_some() { first = Some(i); break; }
    }
    let i = first?;
    let (v1, suffix1) = num_at(i)?;
    let (lower_v, upper_v, unit_idx) =
        if tokens.get(i + 1).is_some_and(|t| *t == "..") && tokens.get(i + 2).is_some_and(|_| true) && num_at(i + 2).is_some() {
            let (v2, _) = num_at(i + 2)?;
            (v1.min(v2), v1.max(v2), i + 3)
        } else {
            (v1, v1, i + 1)
        };
    // Unit: attached suffix on the (last) number token, else the next
    // token, else `$`/`on`-text inference. A missing unit means the line
    // was truncated — drop it rather than guess a currency.
    let last_num_token = unit_idx - 1;
    let last_suffix = num_at(last_num_token).map(|(_, s)| s).unwrap_or_default();
    let following: Vec<String> = tokens.iter().skip(unit_idx).take(3).map(|s| s.to_string()).collect();
    let lower_now = amount_part.to_ascii_lowercase();
    let mut unit = if !last_suffix.is_empty() {
        normalize_unit_token(&last_suffix, &last_suffix, &following, &lower_now, tokens[last_num_token].contains('$') || had_dollar)
    } else { None };
    if unit.is_none() && !suffix1.is_empty() && !last_suffix.is_empty() {
        unit = normalize_unit_token(&suffix1, &suffix1, &following, &lower_now, had_dollar);
    }
    if unit.is_none()
        && let Some(next) = tokens.get(unit_idx)
    {
        unit = normalize_unit_token(next, "", &following, &lower_now, tokens[last_num_token].contains('$') || had_dollar);
    }
    if unit.is_none() && had_dollar { unit = Some("USD".to_string()); }
    if unit.is_none()
        && let Some(on) = &on_part
    {
        for part in on.split(['_', '-', ' ']) {
            if let Some(u) = normalize_unit_token(part, "", &[], &lower_now, false) { unit = Some(u); break; }
            if let Some(u) = normalize_time_unit_token(part) { unit = Some(u); break; }
        }
    }
    let unit = unit?;
    Some(ParsedAccounting { lower: lower_v, upper: upper_v, unit, on: on_part })
}

fn parse_choice_literal_text(text: &str) -> Option<(String, String)> {
    let (dim, opt) = text.trim().split_once('=')?;
    let dim = dim.trim();
    let opt = opt.trim().trim_matches(|c: char| matches!(c, '.' | ',' | ';'));
    if dim.is_empty() || opt.is_empty() { return None; }
    Some((dim.to_string(), opt.to_string()))
}

/// Resolve a `(dim, option)` spelling from a COST/INCOMPAT line onto a
/// known candidate dimension/option (by slug, label, or option alone),
/// falling back to a slugified dimension id for genuinely new pairs.
fn resolve_choice_literal(dim_text: &str, opt_text: &str, candidates: &[(String, String)]) -> (String, String) {
    let dim_slug = slugify(dim_text);
    let opt_slug = slugify(opt_text);
    let opt_matches = |opt: &str| slugify(opt) == opt_slug || opt.eq_ignore_ascii_case(opt_text);
    for (dim, opt) in candidates {
        if (slugify(dim) == dim_slug || dim.eq_ignore_ascii_case(dim_text)) && opt_matches(opt) {
            return (dim.clone(), opt.clone());
        }
    }
    for (dim, opt) in candidates {
        if opt_matches(opt) { return (dim.clone(), opt.clone()); }
    }
    (slug_truncate(dim_text, 40), opt_text.trim().to_string())
}

/// Resolve the border a COST/DRAW amount books against: an explicit
/// `on <border_or_metric>` first, then same-unit borders, then the
/// deterministic unit id.
fn resolve_accounting_border(graph: &ProspectGraph, new_borders: &[ResourceBorder], unit: &str, on: Option<&str>) -> String {
    let all: Vec<&ResourceBorder> = graph.resource_borders.iter().chain(new_borders.iter()).collect();
    if let Some(on_text) = on.map(str::trim).filter(|s| !s.is_empty()) {
        let on_slug = slugify(on_text);
        for b in &all {
            if b.id.eq_ignore_ascii_case(on_text) || slugify(&b.id) == on_slug { return b.id.clone(); }
        }
        for b in &all {
            let id_slug = slugify(&b.id);
            let label_slug = slugify(&b.label);
            if (!on_slug.is_empty() && (id_slug.contains(&on_slug) || on_slug.contains(&id_slug) || label_slug.contains(&on_slug)))
                || b.label.eq_ignore_ascii_case(on_text)
            {
                return b.id.clone();
            }
        }
        // Token-overlap match (prefer same-unit borders).
        let on_tokens = fact_token_set(on_text);
        let mut best: Option<(&ResourceBorder, usize, bool)> = None;
        for b in &all {
            let hay = format!("{} {}", b.id, b.label);
            let overlap = on_tokens.intersection(&fact_token_set(&hay)).count();
            let same_unit = b.unit.eq_ignore_ascii_case(unit);
            if overlap > 0 && best.is_none_or(|(_, s, su)| overlap > s || (overlap == s && same_unit && !su)) {
                best = Some((b, overlap, same_unit));
            }
        }
        if let Some((b, _, _)) = best { return b.id.clone(); }
    }
    let same_unit: Vec<&&ResourceBorder> = all.iter().filter(|b| b.unit.eq_ignore_ascii_case(unit)).collect();
    if same_unit.len() == 1 { return same_unit[0].id.clone(); }
    if !same_unit.is_empty() {
        let det = deterministic_border_id(unit, &on.unwrap_or_default().to_ascii_lowercase());
        if let Some(b) = same_unit.iter().find(|b| b.id == det) { return b.id.clone(); }
        return same_unit[0].id.clone();
    }
    deterministic_border_id(unit, &on.unwrap_or_default().to_ascii_lowercase())
}

fn parse_cost_directive(value: &str) -> Option<(String, String, ParsedAccounting)> {
    let (left, right) = value.split_once("::")?;
    let (dim, opt) = parse_choice_literal_text(left)?;
    let amt = parse_accounting_amount(right)?;
    Some((dim, opt, amt))
}

fn parse_draw_directive(value: &str) -> Option<(String, ParsedAccounting)> {
    let (left, right) = value.split_once("::")?;
    let component = left.trim();
    if component.is_empty() { return None; }
    Some((component.to_string(), parse_accounting_amount(right)?))
}

type ChoicePair = (String, String);

fn parse_incompat_directive(value: &str) -> Option<(ChoicePair, ChoicePair, String)> {
    let parts: Vec<&str> = value.split("::").collect();
    if parts.len() < 3 { return None; }
    let a = parse_choice_literal_text(parts[0])?;
    let b = parse_choice_literal_text(parts[1])?;
    let reason = parts[2..].join("::").trim().to_string();
    Some((a, b, reason))
}

/// Automatic incompatible options for one ordered-check step: every
/// static-snapshot candidate option, when the step shuffles a temporal
/// axis (the static snapshot vs time-shuffle rule). Mirrored in the
/// solver (`workspace_solver`) so manually built graphs are enforced too.
fn ordered_static_incompatibles(haystack: &str, candidates: &[(String, String)]) -> Vec<ChoiceRef> {
    if !crate::models::text_involves_time_shuffle(haystack) {
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|(_, opt)| crate::models::option_is_static_snapshot(opt))
        .map(|(dim, opt)| ChoiceRef { dimension: dim.clone(), option: opt.clone() })
        .collect()
}

fn make_ordered_check(label: String, rationale: String, requires_options: Vec<ChoiceRef>, candidates: &[(String, String)]) -> OrderedCheck {
    let mut hay = format!("{label} {rationale}");
    for r in &requires_options {
        hay.push(' ');
        hay.push_str(&r.option);
    }
    let mut incompatible_options = ordered_static_incompatibles(&hay, candidates);
    incompatible_options.retain(|inc| !requires_options.contains(inc));
    OrderedCheck {
        id: slug_truncate(&label, 48),
        label: truncate(&label, 90),
        rationale: truncate(&rationale, 240),
        requires_options,
        incompatible_options,
    }
}

/// Parse one `CHECK_ORDER: <step 1> -> <step 2> [:: <rationale>]` value
/// into ordered steps (arrow-separated, `then`-separated as a fallback).
/// A `dim=opt` step resolves onto a known candidate; a plain-phrase step
/// takes its mentioned candidates as `requires_options` (canonicalising
/// its label when exactly one option is mentioned).
fn parse_ordered_check_steps(value: &str, candidates: &[(String, String)]) -> Vec<OrderedCheck> {
    let (steps_part, rationale) = match value.rsplit_once("::") {
        Some((before, after)) if !after.contains("->") && !after.to_ascii_lowercase().contains(" then ") => {
            (before.trim().to_string(), after.trim().to_string())
        }
        _ => (value.trim().to_string(), String::new()),
    };
    // Split on *every* `->` / ` then ` separator (Task-1 P2-1: a
    // three-step "first A, then B, then C" must yield three steps, not
    // collapse B+C into one).
    let parts: Vec<String> = if steps_part.contains("->") {
        steps_part.split("->").map(|p| p.trim().to_string()).collect()
    } else {
        let lower_steps = steps_part.to_ascii_lowercase();
        let mut then_parts: Vec<String> = Vec::new();
        let mut start = 0usize;
        let mut search = 0usize;
        while let Some(rel) = lower_steps[search..].find(" then ") {
            let pos = search + rel;
            then_parts.push(steps_part[start..pos].trim().to_string());
            start = pos + 6;
            search = start;
        }
        then_parts.push(steps_part[start..].trim().to_string());
        then_parts
    };
    let mut out: Vec<OrderedCheck> = Vec::new();
    for part in parts {
        let part = clean_fact(&part);
        if part.is_empty() {
            continue;
        }
        // Strip a leading "first," / "then" sequencing word from a step.
        let part = part
            .strip_prefix("first ")
            .or_else(|| part.strip_prefix("first,"))
            .or_else(|| part.strip_prefix("then "))
            .unwrap_or(&part)
            .trim()
            .to_string();
        if part.is_empty() {
            continue;
        }
        let (label, requires) = if let Some((dim_t, opt_t)) = parse_choice_literal_text(&part) {
            let resolved = resolve_choice_literal(&dim_t, &opt_t, candidates);
            (resolved.1.clone(), vec![ChoiceRef { dimension: resolved.0, option: resolved.1 }])
        } else {
            let mentioned = mentioned_options(&part, candidates);
            let label = if mentioned.len() == 1 {
                mentioned[0].1.clone()
            } else {
                truncate(&part, 90)
            };
            let requires = mentioned
                .into_iter()
                .map(|(dimension, option)| ChoiceRef { dimension, option })
                .collect();
            (label, requires)
        };
        let check = make_ordered_check(label, rationale.clone(), requires, candidates);
        if !out.iter().any(|c| c.id == check.id && c.label.eq_ignore_ascii_case(&check.label)) {
            out.push(check);
        }
    }
    out
}

/// `(both_in_order, first_then)` sequencing signals in free text.
fn ordered_sequence_kinds(text: &str) -> (bool, bool) {
    let lower = text.to_ascii_lowercase();
    let both_in_order = (lower.contains("both") && lower.contains("in order")) || lower.contains("i mean both");
    let first_then = match (lower.find("first"), lower.find("then")) {
        (Some(f), Some(t)) => f < t,
        _ => false,
    };
    (both_in_order, first_then)
}

fn option_mention_pos(text_lower: &str, option: &str) -> Option<usize> {
    let opt_lower = option.to_ascii_lowercase();
    if let Some(pos) = text_lower.find(&opt_lower) {
        return Some(pos);
    }
    significant_fact_tokens(option)
        .iter()
        .filter_map(|tok| text_lower.find(tok))
        .min()
}

/// Detect an ordered multi-step sequence ("both, in order" / "first ...
/// then ...") across existing check/control options mentioned in `text`.
/// Bare "both, in order" / "run both in order" (no option names repeated)
/// resolves its steps from the active `probe`'s A/B labels on its target
/// dimension, falling back to the previously locked option plus its sole
/// sibling on that dimension (Task-1 P1-1). Returns the steps in mention
/// (or probe-label) order.
fn detect_ordered_checks_from_text(text: &str, candidates: &[(String, String)], probe: Option<&ProbeCard>, locked: &BTreeMap<String, String>) -> Vec<OrderedCheck> {
    let (both_in_order, first_then) = ordered_sequence_kinds(text);
    if !both_in_order && !first_then {
        return Vec::new();
    }
    let lower = text.to_ascii_lowercase();
    let mut mentioned: Vec<(usize, usize, String, String)> = Vec::new();
    for (idx, (dim, opt)) in candidates.iter().enumerate() {
        if option_mentioned_in(text, opt) {
            mentioned.push((option_mention_pos(&lower, opt).unwrap_or(usize::MAX), idx, dim.clone(), opt.clone()));
        }
    }
    mentioned.sort_by_key(|(pos, idx, _, _)| (*pos, *idx));
    let mut distinct: Vec<(usize, String, String)> = Vec::new();
    for (pos, _, dim, opt) in mentioned {
        if !distinct.iter().any(|(_, d, o)| *d == dim && *o == opt) {
            distinct.push((pos, dim, opt));
        }
    }
    if distinct.len() < 2 && both_in_order {
        // Bare both: resolve the two steps without repeated option names.
        let mut resolved: Vec<(usize, String, String)> = Vec::new();
        if let Some(probe) = probe {
            let labels: Vec<String> = probe_side_labels(&probe.option_a_label)
                .into_iter()
                .chain(probe_side_labels(&probe.option_b_label))
                .collect();
            for label in labels {
                let in_target_dim = |dim: &str| probe.target_dimension.as_ref().is_none_or(|td| dim == td);
                let found = candidates
                    .iter()
                    .find(|(dim, opt)| in_target_dim(dim) && (opt.eq_ignore_ascii_case(&label) || slugify(opt) == slugify(&label)))
                    .cloned()
                    .or_else(|| candidates.iter().find(|(dim, opt)| in_target_dim(dim) && option_mentioned_in(&label, opt)).cloned());
                if let Some((dim, opt)) = found
                    && !resolved.iter().any(|(_, d, o)| *d == dim && *o == opt)
                {
                    resolved.push((resolved.len(), dim, opt));
                }
            }
        }
        if resolved.len() >= 2 {
            distinct = resolved;
        } else {
            // Previously locked option + its sole sibling on the dimension.
            let mut try_dims: Vec<String> = Vec::new();
            if let Some(probe) = probe
                && let Some(td) = &probe.target_dimension
                && !try_dims.contains(td)
            {
                try_dims.push(td.clone());
            }
            for dim in locked.keys() {
                if !try_dims.contains(dim) {
                    try_dims.push(dim.clone());
                }
            }
            for dim in try_dims {
                let Some(locked_opt) = locked.get(&dim) else { continue };
                let dim_opts: Vec<String> = candidates.iter().filter(|(d, _)| d == &dim).map(|(_, o)| o.clone()).collect();
                if dim_opts.len() != 2 || !dim_opts.contains(locked_opt) {
                    continue;
                }
                let Some(sibling) = dim_opts.iter().find(|o| *o != locked_opt).cloned() else { continue };
                distinct = vec![
                    (0, dim.clone(), locked_opt.clone()),
                    (1, dim, sibling),
                ];
                break;
            }
        }
    }
    if distinct.len() < 2 {
        return Vec::new();
    }
    // Restrict sequences to check/control-like dimensions when any are
    // mentioned, so a casual "first Alpha, then Beta" exploration remark
    // cannot manufacture an ordered-check plan (or unlock a dimension)
    // out of ordinary idea options. A bare first/then with no
    // check-like dimension mentioned is not a check sequence at all;
    // the explicit "both, in order" phrasing stays dimension-agnostic.
    const CHECK_LIKE_DIM_KEYWORDS: &[&str] = &["check", "control", "assay", "test", "analysis", "step", "valid", "verif", "experiment", "trial", "procedure", "protocol"];
    let check_like: Vec<(usize, String, String)> = distinct
        .iter()
        .filter(|(_, dim, _)| {
            let d = dim.to_ascii_lowercase();
            CHECK_LIKE_DIM_KEYWORDS.iter().any(|k| d.contains(k))
        })
        .cloned()
        .collect();
    let distinct = if check_like.len() >= 2 {
        check_like
    } else if both_in_order {
        distinct
    } else {
        return Vec::new();
    };
    if first_then && !both_in_order {
        let Some(then_pos) = lower.find("then") else { return Vec::new() };
        let before = distinct.iter().any(|(pos, _, _)| *pos < then_pos);
        let after = distinct.iter().any(|(pos, _, _)| *pos > then_pos);
        if !before || !after {
            return Vec::new();
        }
    }
    distinct
        .into_iter()
        .map(|(_, dim, opt)| {
            make_ordered_check(
                opt.clone(),
                String::new(),
                vec![ChoiceRef { dimension: dim, option: opt }],
                candidates,
            )
        })
        .collect()
}

fn ordered_selected_refs(checks: &[OrderedCheck]) -> BTreeSet<(String, String)> {
    checks
        .iter()
        .flat_map(|c| c.requires_options.iter().map(|r| (r.dimension.clone(), r.option.clone())))
        .collect()
}

/// Strip diff entries that would cross out an ordered step: single-choice
/// locks on a dimension the sequence spans, singleton/pair nogoods over
/// selected steps, and incompatibilities between two selected steps.
fn filter_diff_for_ordered_checks(diff: &mut GraphDiff, checks: &[OrderedCheck]) {
    let selected = ordered_selected_refs(checks);
    if selected.is_empty() {
        return;
    }
    let mut opts_per_dim: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (dim, opt) in &selected {
        opts_per_dim.entry(dim.clone()).or_default().insert(opt.clone());
    }
    diff.locked_add.retain(|dim, _| opts_per_dim.get(dim).is_none_or(|o| o.len() < 2));
    diff.nogoods_add.retain(|ng| {
        !(ng.options.len() == 1 && selected.contains(&(ng.options[0].dimension.clone(), ng.options[0].option.clone())))
            && !ng.options.iter().all(|o| selected.contains(&(o.dimension.clone(), o.option.clone())))
    });
    diff.incompatibilities_add.retain(|r| {
        !(selected.contains(&(r.dim_a.clone(), r.opt_a.clone())) && selected.contains(&(r.dim_b.clone(), r.opt_b.clone())))
    });
}

/// Remove already-recorded cross-outs of ordered steps from the graph
/// (locks on sequence-spanned dimensions, singleton/pair nogoods over
/// selected steps, incompatibilities between two selected steps) so
/// "both, in order" survives even if an earlier turn crossed one out.
fn remove_crossouts_for_ordered_checks(graph: &mut ProspectGraph, checks: &[OrderedCheck]) -> Vec<String> {
    let selected = ordered_selected_refs(checks);
    let mut notes = Vec::new();
    if selected.is_empty() {
        return notes;
    }
    let mut opts_per_dim: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (dim, opt) in &selected {
        opts_per_dim.entry(dim.clone()).or_default().insert(opt.clone());
    }
    for dim in opts_per_dim.keys() {
        if opts_per_dim[dim].len() >= 2 && graph.morphology_commitments.locked.remove(dim).is_some() {
            notes.push(format!("unlock {dim} (ordered checks span multiple options on this dimension; no step crossed out)"));
        }
    }
    let before = graph.morphology_commitments.nogoods.len();
    graph.morphology_commitments.nogoods.retain(|ng| {
        !(ng.options.len() == 1 && selected.contains(&(ng.options[0].dimension.clone(), ng.options[0].option.clone())))
            && !ng.options.iter().all(|o| selected.contains(&(o.dimension.clone(), o.option.clone())))
    });
    if graph.morphology_commitments.nogoods.len() < before {
        notes.push("removed nogood(s) crossing out an ordered-check step".to_string());
    }
    if let Some(field) = &mut graph.morphology {
        let before = field.incompatibilities.len();
        field.incompatibilities.retain(|r| {
            !(selected.contains(&(r.dim_a.clone(), r.opt_a.clone())) && selected.contains(&(r.dim_b.clone(), r.opt_b.clone())))
        });
        if field.incompatibilities.len() < before {
            notes.push("removed incompatibility between ordered-check steps".to_string());
        }
    }
    notes
}

const DECLINE_MARKERS: &[&str] = &[
    "not my", "who set", "who gave", "who decided", "did not set", "didn't set", "never set",
    "no fixed", "not mine", "made up", "guessed", "reject", "not a limit", "no such limit",
];

/// Markers strong enough to decline a border by unit *concept* alone
/// ("no fixed budget") without a value/id/label mention. Weaker
/// markers ("reject", "guessed") need the border's exact value+unit,
/// id, or label in the same sentence — otherwise rejecting some other
/// candidate that merely mentions "budget" would delete a cap.
const STRONG_DECLINE_MARKERS: &[&str] = &[
    "not my", "who set", "who gave", "who decided", "did not set", "didn't set", "never set",
    "no fixed", "not mine", "not a limit", "no such limit",
];

fn text_sentences(text: &str) -> Vec<String> {
    text.split(['.', '?', ';', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn border_unit_is_time(unit: &str) -> bool {
    matches!(unit.to_ascii_lowercase().as_str(), "days" | "weeks" | "months" | "hours" | "hours/week" | "minutes")
}

/// Provisional borders explicitly declined in free text: a rejection
/// marker ("not my limits", "who set $500 ...", "no fixed budget", ...)
/// in the same sentence as the border's value+unit, id/label, or unit
/// concept (budget/cost for USD, deadline/schedule for time). Scoped
/// uncertainty ("I cannot tell you the cost or timing") carries no
/// rejection marker and therefore never declines a border.
fn declined_border_ids_in_text(graph: &ProspectGraph, text: &str) -> Vec<String> {
    let provisional: Vec<&ResourceBorder> = graph.resource_borders.iter().filter(|b| b.provisional).collect();
    if provisional.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let push = |out: &mut Vec<String>, id: &str| {
        if !out.iter().any(|x| x == id) {
            out.push(id.to_string());
        }
    };
    for sentence in text_sentences(text) {
        let lower = sentence.to_ascii_lowercase();
        if !DECLINE_MARKERS.iter().any(|m| lower.contains(m)) {
            continue;
        }
        let generic = lower.contains("not my limit");
        let pairs = user_value_unit_pairs(&sentence);
        for b in &provisional {
            let value = if b.ceiling.fract() == 0.0 && b.ceiling.abs() < 1e15 {
                format!("{:.0}", b.ceiling)
            } else {
                format!("{}", b.ceiling)
            };
            let pair_match = pairs.contains(&(value, b.unit.to_ascii_lowercase()));
            let strong_marker = STRONG_DECLINE_MARKERS.iter().any(|m| lower.contains(m));
            let concept_match = strong_marker && if b.unit.eq_ignore_ascii_case("USD") {
                ["budget", "cost", "spend", "price", "$"].iter().any(|k| lower.contains(k))
            } else if border_unit_is_time(&b.unit) {
                ["deadline", "schedule", "timeline", "days", "day", "weeks", "week", "months", "month", "time"].iter().any(|k| lower.contains(k))
            } else {
                false
            };
            let id_match = lower.contains(&b.id.to_ascii_lowercase());
            let label_match = option_mentioned_in(&sentence, &b.label);
            if generic || pair_match || id_match || label_match || concept_match {
                push(&mut out, &b.id);
            }
        }
    }
    if out.is_empty() {
        let lower = text.to_ascii_lowercase();
        if lower.contains("not my limit") {
            for b in &provisional {
                push(&mut out, &b.id);
            }
        } else {
            if lower.contains("no fixed budget") || (lower.contains("no fixed") && lower.contains("budget")) {
                for b in provisional.iter().filter(|b| b.unit.eq_ignore_ascii_case("USD")) {
                    push(&mut out, &b.id);
                }
            }
            if lower.contains("no deadline") || (lower.contains("no fixed") && lower.contains("deadline")) {
                for b in provisional.iter().filter(|b| border_unit_is_time(&b.unit)) {
                    push(&mut out, &b.id);
                }
            }
        }
    }
    out
}

/// Anti-intent phrases: a mere cost *estimate* or hypothetical is
/// never a user-stated cap, however it is phrased (Task-1 P1-2).
const CAP_INTENT_ANTI_MARKERS: &[&str] = &[
    "estimate", "what if", "might cost", "cost is", "could cost", "may cost",
    "approx", "roughly", "around", "about",
];

/// Explicit ceiling/limit intent in a sentence: budget / limit / cap /
/// ceiling / max / maximum / at most / no more than / under / `<=`.
fn sentence_has_cap_intent(lower: &str) -> bool {
    if ["at most", "no more than", "<="].iter().any(|p| lower.contains(p)) {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| matches!(w, "budget" | "limit" | "cap" | "ceiling" | "max" | "maximum" | "under"))
}

/// Split a sentence into local clauses on `,` `;` `.` em/en dashes and
/// contrast conjunctions (`but`, `while`, `whereas`, `although`,
/// `however`, `and`). A comma between two digits is a thousands
/// separator, not a clause boundary. Cap intent must be bound inside
/// the clause that governs a number, never borrowed across clauses
/// (Task-1 P1-2 round-2: "costs $500, but my budget is $800").
fn split_cap_clauses(text: &str) -> Vec<String> {
    let mut bounds: Vec<(usize, usize)> = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (idx, (pos, c)) in chars.iter().enumerate() {
        let is_digit_sep = |i: usize, chars: &[(usize, char)]| -> bool {
            i > 0 && chars[i - 1].1.is_ascii_digit() && chars.get(i + 1).is_some_and(|(_, next)| next.is_ascii_digit())
        };
        match c {
            ',' if !is_digit_sep(idx, &chars) => bounds.push((*pos, pos + c.len_utf8())),
            ';' | '.' | '\u{2014}' | '\u{2013}' => bounds.push((*pos, pos + c.len_utf8())),
            _ => {}
        }
    }
    let lower = text.to_ascii_lowercase();
    for phrase in [" but ", " while ", " whereas ", " although ", " however ", " and "] {
        let mut search = 0usize;
        while let Some(rel) = lower[search..].find(phrase) {
            let pos = search + rel;
            bounds.push((pos, pos + phrase.len()));
            search = pos + phrase.len();
        }
    }
    bounds.sort_unstable();
    let mut clauses: Vec<String> = Vec::new();
    let mut start = 0usize;
    for (s, e) in bounds {
        if s < start || s > text.len() || e > text.len() {
            continue;
        }
        let clause = text[start..s].trim().to_string();
        if !clause.is_empty() {
            clauses.push(clause);
        }
        start = e;
    }
    let tail = text[start..].trim().to_string();
    if !tail.is_empty() {
        clauses.push(tail);
    }
    clauses
}

/// True when the specific numeric occurrence `value` in `clause` is
/// governed by a cost-draw verb/phrase in the few tokens immediately
/// before it (`costs $500`, `cost is $500`, `priced at $500`,
/// `fee is $500`, `estimate $500`). Such numbers are prices/estimates,
/// never ceiling statements, even if the wider sentence also carries
/// cap intent elsewhere.
fn number_governed_by_cost_draw(clause: &str, value: f64) -> bool {
    let tokens: Vec<String> = clause
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '$' && c != '<')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    for (i, token) in tokens.iter().enumerate() {
        let Some((token_value, _, _)) = parse_leading_number(token) else { continue };
        if (token_value - value).abs() > 1e-9 * value.abs().max(1.0) {
            continue;
        }
        let window_start = i.saturating_sub(3);
        let window: Vec<&str> = tokens[window_start..i].iter().map(|t| t.trim_start_matches('$')).collect();
        let governed = window.iter().any(|w| matches!(*w, "costs" | "cost" | "priced" | "fee" | "estimate" | "estimated" | "charge" | "charged" | "price"));
        if governed {
            return true;
        }
    }
    false
}

/// Positive `(value, unit)` cap statements in text, clause-bound: a
/// number counts only when its OWN local clause carries explicit
/// ceiling/limit intent, carries no estimate/hypothetical marker, is
/// not in a rejection/uncertainty clause, and is not governed by a
/// cost-draw verb (`costs $500` in one clause can never borrow
/// "my budget" intent from the next clause).
fn positive_cap_pairs_in_text(text: &str) -> Vec<(f64, String)> {
    let mut pairs: Vec<(f64, String)> = Vec::new();
    for sentence in text_sentences(text) {
        for clause in split_cap_clauses(&sentence) {
            let lower = clause.to_ascii_lowercase();
            if DECLINE_MARKERS.iter().any(|m| lower.contains(m))
                || lower.contains("cannot tell")
                || lower.contains("can't tell")
                || lower.contains("not sure")
                || CAP_INTENT_ANTI_MARKERS.iter().any(|m| lower.contains(m))
                || !sentence_has_cap_intent(&lower)
            {
                continue;
            }
            for (value_str, unit) in user_value_unit_pairs(&clause) {
                if let Ok(value) = value_str.parse::<f64>()
                    && value.is_finite()
                    && !number_governed_by_cost_draw(&clause, value)
                    && !pairs.contains(&(value, unit.clone()))
                {
                    pairs.push((value, unit));
                }
            }
        }
    }
    pairs
}

fn declined_id_unit_hint(id: &str) -> Option<&'static str> {
    let lower_id = id.to_ascii_lowercase();
    let tokens: Vec<&str> = lower_id.split(['_', '-']).collect();
    // Priority order: currency first, then the coarse time units.
    for (group, hint) in [
        (&["usd", "dollar", "dollars", "eur"] as &[&str], "usd"),
        (&["days", "day"] as &[&str], "days"),
        (&["weeks", "week"] as &[&str], "weeks"),
        (&["months", "month"] as &[&str], "months"),
        (&["minutes", "minute"] as &[&str], "minutes"),
        (&["hours", "hour"] as &[&str], "hours"),
    ] {
        if tokens.iter().any(|t| group.contains(t)) {
            return Some(hint);
        }
    }
    None
}

/// Task-1 P1-2 un-decline rules. A declined border is cleared ONLY
/// when (a) the answer carries an explicit ceiling/limit-intent
/// statement for that unit and (b) an incoming border for the declined
/// id actually matches the user-stated `<number> <unit>` value - a
/// "$50 estimate" can therefore never un-decline (or confirm) a stale
/// $500 provisional border. Any incoming border for a still-declined
/// id that matches no stated pair is forced provisional, which the
/// diff-application border loop then blocks outright.
fn apply_positive_cap_decline_rules(graph: &mut ProspectGraph, answer: &str, diff: &mut GraphDiff) -> Vec<String> {
    let mut notes = Vec::new();
    if graph.declined_border_ids.is_empty() {
        return notes;
    }
    let pairs = positive_cap_pairs_in_text(answer);
    let value_matches = |ceiling: f64, unit_hint: &str| {
        pairs.iter().any(|(value, unit)| unit == unit_hint && (value - ceiling).abs() <= 1e-9 * ceiling.abs().max(1.0))
    };
    let declined: Vec<String> = graph.declined_border_ids.iter().cloned().collect();
    for id in &declined {
        let Some(hint) = declined_id_unit_hint(id) else { continue };
        let incoming_matches = diff
            .borders_add
            .iter()
            .chain(diff.borders_update.iter())
            .any(|b| &b.id == id && value_matches(b.ceiling, hint));
        if incoming_matches {
            graph.declined_border_ids.remove(id);
            notes.push(format!("declined border {id} cleared by explicit positive cap matching user-stated value in answer"));
        }
    }
    for border in diff.borders_add.iter_mut().chain(diff.borders_update.iter_mut()) {
        if graph.declined_border_ids.contains(&border.id)
            && !declined_id_unit_hint(&border.id).is_some_and(|hint| value_matches(border.ceiling, hint))
        {
            border.provisional = true;
        }
    }
    notes
}

/// Record a soft preference for one morphology option: a (relaxable)
/// lock only — never permanent Empirical exclusions against the
/// unchosen alternatives, which stay available to revisit or combine
/// (Ritchey separation: feasibility rules are not preference shadows).
/// Returns false when the dimension/option does not exist.
pub fn record_soft_preference(graph: &mut ProspectGraph, dimension: &str, option: &str) -> bool {
    if !dim_exists(graph, dimension, option) {
        return false;
    }
    graph
        .morphology_commitments
        .locked
        .insert(dimension.to_string(), option.to_string());
    true
}

/// Combine two (or more) existing ideas into a new merged archetype.
/// The merged idea is added as a new `archetype` option + `arch-*`
/// module whose `parent_ideas` carry the visible lineage
/// (`Idea A + Idea B -> Merged idea`, also in the module summary).
/// Parent ideas are NOT removed, locked out, or given nogoods: they
/// stay on the board as revisitable fallbacks. Returns the merged
/// module id (`arch-<slug>`).
pub fn combine_ideas(graph: &mut ProspectGraph, parents: &[&str], merged_label: &str, merged_desc: &str) -> String {
    let merged_label = truncate(&clean_fact(merged_label), 90);
    let merged_label = if merged_label.is_empty() { "Merged idea".to_string() } else { merged_label };
    if graph.morphology.is_none() {
        graph.morphology = Some(MorphologicalField::default());
    }
    let field = graph.morphology.as_mut().expect("morphology just ensured");
    if !field.dimensions.iter().any(|d| d.id == "archetype") {
        field.dimensions.push(MorphologicalDimension {
            id: "archetype".to_string(),
            label: "Archetype".to_string(),
            options: Vec::new(),
        });
    }
    // Canonical parent labels (Task-1 P2-2): an `arch-<slug>` module id
    // (or arch-* module name) resolves back to its archetype option
    // label first, so passing module ids never mints duplicate options;
    // then an existing archetype option; else the parent text as given
    // (added as an option so the lineage is always resolvable).
    let mut canonical_parents: Vec<String> = Vec::new();
    let parent_texts: Vec<String> = parents.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    for parent in &parent_texts {
        let module_match = graph.modules.iter().find(|m| {
            m.id.starts_with("arch-")
                && (m.id.eq_ignore_ascii_case(parent)
                    || slugify(&m.id) == slugify(parent)
                    || m.name.eq_ignore_ascii_case(parent)
                    || slugify(&m.name) == slugify(parent))
        });
        let canonical = if let Some(module) = module_match {
            module.name.clone()
        } else {
            let dim = field.dimensions.iter().find(|d| d.id == "archetype").expect("archetype dim");
            dim.options
                .iter()
                .find(|o| o.eq_ignore_ascii_case(parent) || slugify(o) == slugify(parent))
                .cloned()
                .unwrap_or_else(|| parent.clone())
        };
        if !canonical_parents.contains(&canonical) {
            canonical_parents.push(canonical);
        }
    }
    let field = graph.morphology.as_mut().expect("morphology exists");
    let dim = field.dimensions.iter_mut().find(|d| d.id == "archetype").expect("archetype dim");
    for parent in &canonical_parents {
        if !dim.options.iter().any(|o| slugify(o) == slugify(parent)) {
            dim.options.push(parent.clone());
        }
    }
    let merged_canonical = dim.options.iter().find(|o| slugify(o) == slugify(&merged_label)).cloned().unwrap_or_else(|| {
        dim.options.push(merged_label.clone());
        merged_label.clone()
    });
    let lineage: Vec<String> = canonical_parents
        .iter()
        .filter(|p| !p.eq_ignore_ascii_case(&merged_canonical))
        .cloned()
        .collect();
    let module_id = format!("arch-{}", slug_truncate(&merged_canonical, 44));
    let purpose = if !merged_desc.trim().is_empty() {
        truncate(&clean_fact(merged_desc), 1600)
    } else {
        format!("{} -> {}", lineage.join(" + "), merged_canonical)
    };
    let summary = if lineage.is_empty() {
        String::new()
    } else {
        format!("Merged from: {}", lineage.join(" + "))
    };
    if let Some(existing) = graph.modules.iter_mut().find(|m| m.id == module_id) {
        existing.name = merged_canonical.clone();
        if !purpose.is_empty() {
            existing.purpose = purpose;
        }
        if !summary.is_empty() {
            existing.aggregate_summary = summary;
        }
        for parent in &lineage {
            if !existing.parent_ideas.contains(parent) {
                existing.parent_ideas.push(parent.clone());
            }
        }
    } else {
        graph.modules.push(Module {
            id: module_id.clone(),
            name: merged_canonical.clone(),
            purpose,
            aggregate_summary: summary,
            phase: WorkspacePhase::PossibilitySpace,
            decisions: vec![],
            arguments: vec![],
            resource_draws: BTreeMap::new(),
            parent_ideas: lineage,
        });
    }
    // Task 3: the merged idea lands on the board immediately, with
    // `Join` edges from its parents (parent coordinates preserved).
    sync_board_from_graph(graph);
    module_id
}

// ---------------------------------------------------------------------------
// Task 3: unified ProspectGraph <-> spatial sticky-board sync
// ---------------------------------------------------------------------------

const BOARD_DROP_REASON_PREFIX: &str = "Ruled out on the board";
const BOARD_PARK_REASON_PREFIX: &str = "Set aside on the board";

fn board_next_position(nodes: &[BoardNode]) -> (f64, f64) {
    let idx = nodes.len();
    let x = (idx % 3) as f64 * 320.0;
    let mut y = (idx / 3) as f64 * 214.0;
    while nodes.iter().any(|n| (n.x - x).abs() < 264.0 && (n.y - y).abs() < 180.0) {
        y += 214.0;
    }
    (x, y)
}

/// Merge a graph-derived state into an existing board node's state:
/// only an `Open` node adopts the computed state, so manual board
/// gestures (`Lead`/`Park`/`Drop`) are never clobbered by a re-sync.
fn board_merged_state(existing: BoardNodeState, computed: BoardNodeState) -> BoardNodeState {
    if existing == BoardNodeState::Open { computed } else { existing }
}

fn board_upsert_node(
    graph: &mut ProspectGraph,
    expected_sources: &mut BTreeSet<String>,
    source_ref: &str,
    kind: BoardNodeKind,
    computed_state: BoardNodeState,
    text: &str,
    detail: &str,
) -> String {
    expected_sources.insert(source_ref.to_string());
    let text = text.trim();
    // Match by source_ref, else adopt an identical manual note.
    let existing_idx = graph
        .board_nodes
        .iter()
        .position(|n| n.source_ref.as_deref() == Some(source_ref))
        .or_else(|| {
            if text.is_empty() {
                return None;
            }
            graph.board_nodes.iter().position(|n| {
                n.source_ref.is_none() && n.kind == kind && slugify(&n.text) == slugify(text)
            })
        });
    if let Some(idx) = existing_idx {
        let node = &mut graph.board_nodes[idx];
        if node.source_ref.is_none() {
            node.source_ref = Some(source_ref.to_string());
        }
        node.state = board_merged_state(node.state, computed_state);
        if node.text.trim().is_empty() {
            node.text = text.to_string();
        }
        if node.detail.trim().is_empty() {
            node.detail = detail.trim().to_string();
        }
        return node.id.clone();
    }
    let mut id = slugify(source_ref);
    if graph.board_nodes.iter().any(|n| n.id == id) {
        let mut suffix = 2usize;
        while graph.board_nodes.iter().any(|n| n.id == format!("{id}-{suffix}")) {
            suffix += 1;
        }
        id = format!("{id}-{suffix}");
    }
    let (x, y) = board_next_position(&graph.board_nodes);
    graph.board_nodes.push(BoardNode {
        id: id.clone(),
        kind,
        state: computed_state,
        text: text.to_string(),
        detail: detail.trim().to_string(),
        x,
        y,
        source_ref: Some(source_ref.to_string()),
    });
    id
}

fn board_upsert_edge(graph: &mut ProspectGraph, a: &str, b: &str, kind: BoardEdgeKind) {
    if a.is_empty() || b.is_empty() {
        return;
    }
    let exists = graph.board_edges.iter().any(|e| {
        (e.a == a && e.b == b && e.kind == kind)
            || (kind == BoardEdgeKind::Clash && e.a == b && e.b == a && e.kind == kind)
    });
    if !exists {
        graph.board_edges.push(BoardEdge { a: a.to_string(), b: b.to_string(), kind });
    }
}

fn board_is_draw_only_stub(module: &Module) -> bool {
    if module.id.starts_with("arch-")
        || !module.decisions.is_empty()
        || !module.arguments.is_empty()
        || !module.parent_ideas.is_empty()
        || !module.aggregate_summary.trim().is_empty()
        || module.resource_draws.is_empty()
    {
        return false;
    }
    let purpose = module.purpose.trim();
    if purpose.starts_with("DRAW:") {
        return true;
    }
    // A DRAW directive minted a module whose purpose is the raw
    // "<component> :: <amount> <unit>" expense line and nothing else.
    purpose.starts_with(&format!("{} ::", module.name.trim()))
        && purpose.chars().any(|c| c.is_ascii_digit())
}

fn board_text_has_uncertainty(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "i don't know",
        "i do not know",
        "don't know",
        "do not know",
        "not sure",
        "unsure",
        "depends",
        "need to check",
        "need to verify",
        "verify",
        "no idea",
        "unknown",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Internal micro-DSL segment markers (`spike:`/`verify:`/`mitigation:`)
/// must never reach board notes or exports: stripping the marker keeps
/// the action text itself, which is the part worth showing.
fn strip_segment_marker(seg: &str) -> String {
    let mut t = seg.trim();
    loop {
        let lower = t.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("empirical ") {
            t = t[t.len() - rest.len()..].trim_start();
            continue;
        }
        match ["spike:", "verify:", "mitigation:"].iter().find(|m| lower.starts_with(**m)) {
            Some(marker) => t = t[marker.len()..].trim_start(),
            None => break,
        }
    }
    t.trim().to_string()
}

/// Split a note source into assumption/action segments on `;`, starting
/// a new segment at each internal marker segment and re-joining plain
/// continuations to the previous segment. Markers are stripped.
fn split_marker_segments(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in s.split(';') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let lower = p.to_ascii_lowercase();
        let is_marker = ["spike:", "verify:", "mitigation:"].iter().any(|m| lower.starts_with(m));
        let cleaned = strip_segment_marker(p);
        if cleaned.is_empty() {
            continue;
        }
        if is_marker || out.is_empty() {
            out.push(cleaned);
        } else if let Some(last) = out.last_mut() {
            last.push_str("; ");
            last.push_str(&cleaned);
        }
    }
    out
}

fn strip_marker_segments(s: &str) -> String {
    split_marker_segments(s).join("; ")
}

/// Deduped note detail segments: drops segments repeating the note text
/// and keeps only the fullest version when one segment is the explicitly
/// truncated (`…`-marked) form of another (audit finding 7: the same
/// spike action used to render twice, once truncated inside the
/// warrant, once full). A plain prefix relationship without a
/// truncation marker is never duplication (reaudit N6).
fn dedupe_note_segments(text: &str, parts: Vec<String>) -> Vec<String> {
    fn norm(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
    }
    fn core(s: &str) -> &str {
        crate::compilers::truncation_core(s)
    }
    let text_norm = norm(text);
    let mut kept: Vec<String> = Vec::new();
    let mut kept_norms: Vec<String> = Vec::new();
    for part in parts {
        let p = part.trim().to_string();
        if p.is_empty() {
            continue;
        }
        let n = norm(&p);
        if n.is_empty() || n == text_norm {
            continue;
        }
        if crate::compilers::has_truncation_marker(&n) && text_norm.starts_with(core(&n)) && core(&n).chars().count() >= 12 {
            continue;
        }
        let c = core(&n);
        let this_marked = crate::compilers::has_truncation_marker(&n);
        if !c.is_empty() && kept_norms.iter().any(|k| { let kc = core(k); kc == c || (this_marked && kc.starts_with(c)) }) {
            continue;
        }
        if !c.is_empty()
            && let Some(pos) = kept_norms.iter().position(|k| {
                let kc = core(k);
                crate::compilers::has_truncation_marker(k) && !kc.is_empty() && kc.len() < n.len() && n.starts_with(kc)
            })
        {
            kept[pos] = p;
            kept_norms[pos] = n;
            continue;
        }
        kept.push(p);
        kept_norms.push(n);
    }
    kept
}

fn probe_response_candidate(resp: &ProbeResponse) -> Option<&str> {
    resp.depends_condition
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let notes = resp.notes.trim();
            (!notes.is_empty()).then_some(notes)
        })
}

/// Whether a recorded probe response is a genuinely open check. An
/// answered question is NOT an open task (audit finding 7): substantive
/// free-form replies (and plain choices) were being copied verbatim
/// into unchecked checklist boxes. Only an explicit deferral/spike, or
/// a short statement of uncertainty with no substantive answer, stays
/// open.
pub(crate) fn probe_response_is_open_check(resp: &ProbeResponse) -> bool {
    if resp.choice == ExpandedChoice::DeferToSpike
        || resp.spike_question.as_deref().is_some_and(|s| !s.trim().is_empty())
    {
        return true;
    }
    matches!(resp.choice, ExpandedChoice::FreeformResponse | ExpandedChoice::DependsOn)
        && probe_response_candidate(resp).is_some_and(|c| {
            c.chars().count() <= 180 && board_text_has_uncertainty(c)
        })
}

/// (text, detail) for an open probe check: the spike/uncertainty text
/// as the note, the source reply as detail only when it adds something
/// (never the raw enum name a deferred click records as its notes).
pub(crate) fn probe_response_check_parts(resp: &ProbeResponse) -> (String, String) {
    let spike = resp
        .spike_question
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let text_raw = spike.or_else(|| probe_response_candidate(resp)).unwrap_or("");
    let text = strip_marker_segments(text_raw);
    let mut detail = String::new();
    let notes = resp.notes.trim();
    let notes_norm: String = notes.chars().filter(|c| c.is_ascii_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
    let choice_norm: String = format!("{:?}", resp.choice).chars().filter(|c| c.is_ascii_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
    let is_junk = notes.is_empty() || notes_norm == choice_norm || strip_marker_segments(notes) == text;
    let is_deferred = resp.choice == ExpandedChoice::DeferToSpike || spike.is_some();
    if !is_junk && (is_deferred || resp.depends_condition.as_deref().is_some_and(|d| d.trim() != text_raw)) {
        detail = strip_marker_segments(notes);
    }
    (text, detail)
}

fn board_norm_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

/// One `ProspectGraph` for both chat gestures and the spatial board:
/// derive `board_nodes`/`board_edges` from the semantic graph.
///
/// - Physical/candidate modules and archetypes (excluding the meta
///   buckets `warrants_and_spikes` / `rejected_options` /
///   `design_constraints` and pure `DRAW:` expense-only stubs) become
///   `Idea` notes; a locked archetype is `Lead`, a hard-eliminated
///   foil/nogood is `Drop`, a normatively disfavored idea is `Park`,
///   and `parent_ideas` lineage becomes `Join` edges.
/// - Confirmed vetoes/scenarios, design-constraint arguments,
///   decision veto conditions, `non_goals`, and non-declined confirmed
///   resource borders become `Rule` notes (declined borders never
///   reappear).
/// - Factual unknowns (`DeferToSpike`/uncertain answers, open
///   warrants/spikes, deferred decisions) and `ordered_checks` become
///   `Check` notes, with ordered steps chained by `Need` edges.
/// - Grounded evidence arguments become `Fact` notes, and
///   Logical/Empirical incompatibilities between mapped notes become
///   `Clash` edges.
///
/// Existing board notes are preserved (user text/detail/coordinates
/// and non-`Open` states win); only brand-new notes are auto-laid-out
/// on the 320x214 grid. Derived notes whose graph source vanished
/// (e.g. a declined border) are pruned with their edges.
pub fn sync_board_from_graph(graph: &mut ProspectGraph) {
    let modules = graph.modules.clone();
    let scenarios = graph.scenarios.clone();
    let borders = graph.resource_borders.clone();
    let ordered_checks = graph.ordered_checks.clone();
    let probe_history = graph.probe_history.clone();
    let morphology = graph.morphology.clone();
    let commitments = graph.morphology_commitments.clone();
    let declined = graph.declined_border_ids.clone();
    let mut expected_sources: BTreeSet<String> = BTreeSet::new();

    // --- idea state signals -------------------------------------------------
    let locked_slugs: BTreeSet<String> = commitments.locked.values().map(|v| slugify(v)).collect();
    let mut hard_singleton_slugs: BTreeSet<String> = BTreeSet::new();
    let mut soft_singleton_slugs: BTreeSet<String> = BTreeSet::new();
    for ng in &commitments.nogoods {
        if ng.options.len() == 1 {
            let slug = slugify(&ng.options[0].option);
            match ng.layer {
                ConsistencyLayer::Normative => { soft_singleton_slugs.insert(slug); }
                _ => { hard_singleton_slugs.insert(slug); }
            }
        }
    }
    let border_ids: BTreeSet<String> = borders.iter().map(|b| b.id.clone()).chain(declined.iter().cloned()).collect();
    let mut rejected_slugs: BTreeSet<String> = BTreeSet::new();
    for module in &modules {
        if module.id == "rejected_options" {
            for arg in &module.arguments {
                let rest = arg
                    .claim
                    .strip_prefix("Rejected:")
                    .or_else(|| arg.claim.strip_prefix("Foil:"))
                    .unwrap_or(&arg.claim)
                    .trim()
                    .to_string();
                let name = rest.split(" \u{2014} ").next().unwrap_or(&rest).trim();
                // Round-2 P1-4: a rejected *provisional border* ("provisional
                // compute_or_assay_cost_usd ceiling — I did not set this
                // budget") is the user declining a guessed limit, never a
                // ruled-out idea.
                if !name.is_empty() && !board_is_provisional_border_reject(name, &border_ids) {
                    rejected_slugs.insert(slugify(name));
                }
            }
        }
    }
    for sc in &scenarios {
        if sc.context == "Explicitly rejected candidate" && !board_is_provisional_border_reject(&sc.stimulus, &border_ids) {
            rejected_slugs.insert(slugify(&sc.stimulus));
        }
    }
    let idea_state = |name: &str| -> BoardNodeState {
        let slug = slugify(name);
        if hard_singleton_slugs.contains(&slug) || rejected_slugs.contains(&slug) {
            BoardNodeState::Drop
        } else if locked_slugs.contains(&slug) {
            BoardNodeState::Lead
        } else if soft_singleton_slugs.contains(&slug) {
            BoardNodeState::Park
        } else {
            BoardNodeState::Open
        }
    };

    let mut idea_id_by_name: BTreeMap<String, String> = BTreeMap::new();

    // --- ideas from modules ---------------------------------------------------
    for module in &modules {
        if matches!(module.id.as_str(), "warrants_and_spikes" | "rejected_options" | "design_constraints") {
            continue;
        }
        if board_is_draw_only_stub(module) {
            continue;
        }
        let name = if module.name.trim().is_empty() { module.id.trim() } else { module.name.trim() };
        if name.is_empty() {
            continue;
        }
        let purpose = module.purpose.trim();
        let stripped = purpose
            .strip_prefix(&format!("{name} :: "))
            .or_else(|| purpose.strip_prefix(&format!("{name} ::")))
            .map(str::trim)
            .unwrap_or(purpose);
        let detail = if !stripped.is_empty() && stripped != name {
            stripped
        } else if !module.aggregate_summary.trim().is_empty() {
            module.aggregate_summary.trim()
        } else if purpose != name {
            purpose
        } else {
            ""
        };
        // Legacy stored purposes cut mid-word: prefer a fuller
        // aggregate summary when one survives (reaudit #7). Any
        // remaining marker-truncated fragment is trimmed only in
        // the final cleanup pass below, after fuller-source
        // recovery and marked-segment dedupe (reaudit R5).
        let detail = if crate::compilers::has_truncation_marker(detail) {
            let agg = module.aggregate_summary.trim();
            let core = crate::compilers::truncation_core(detail);
            let core_no_last = core.rsplit_once(' ').map(|(head, _)| head).unwrap_or(core);
            if !agg.is_empty()
                && !crate::compilers::has_truncation_marker(agg)
                && agg.len() > core.len()
                && crate::compilers::clean_text(agg).to_lowercase().starts_with(&crate::compilers::clean_text(core_no_last).to_lowercase())
            {
                agg
            } else {
                detail
            }
        } else {
            detail
        };
        let source_ref = format!("module:{}", module.id);
        let id = board_upsert_node(graph, &mut expected_sources, &source_ref, BoardNodeKind::Idea, idea_state(name), name, detail);
        idea_id_by_name.insert(slugify(name), id.clone());
        idea_id_by_name.insert(slugify(&module.id), id);
    }

    // --- ideas from archetype options without a module ------------------------
    if let Some(field) = &morphology {
        for dim in &field.dimensions {
            if dim.id != "archetype" {
                continue;
            }
            for opt in &dim.options {
                if idea_id_by_name.contains_key(&slugify(opt)) {
                    continue;
                }
                let source_ref = format!("archetype:{dim}:{opt}", dim = dim.id);
                let id = board_upsert_node(graph, &mut expected_sources, &source_ref, BoardNodeKind::Idea, idea_state(opt), opt, "");
                idea_id_by_name.insert(slugify(opt), id);
            }
        }
    }

    // --- Join edges from combine lineage --------------------------------------
    for module in &modules {
        if module.parent_ideas.is_empty() {
            continue;
        }
        let Some(combined_id) = idea_id_by_name.get(&slugify(&module.name)).cloned() else { continue };
        for parent in &module.parent_ideas {
            if let Some(parent_id) = idea_id_by_name.get(&slugify(parent)).cloned()
                && parent_id != combined_id
            {
                board_upsert_edge(graph, &parent_id, &combined_id, BoardEdgeKind::Join);
            }
        }
    }

    // --- rules ------------------------------------------------------------------
    let mut seen_rule_texts: BTreeSet<String> = BTreeSet::new();
    let mut upsert_rule = |graph: &mut ProspectGraph, source: String, text: &str, detail: &str| {
        if text.trim().is_empty() || !seen_rule_texts.insert(board_norm_text(text)) {
            return;
        }
        board_upsert_node(graph, &mut expected_sources, &source, BoardNodeKind::Rule, BoardNodeState::Open, text, detail);
    };
    for ng in &graph.non_goals.clone() {
        upsert_rule(graph, format!("non_goal:{}", slug_truncate(ng, 48)), ng, "");
    }
    for sc in &scenarios {
        if !sc.is_veto_invariant || sc.context == "Explicitly rejected candidate" {
            continue;
        }
        let expected = sc.expected_outcome.trim();
        let detail = if expected.is_empty()
            || expected == sc.stimulus.trim()
            || expected.strip_prefix("Veto \u{2014} must hold:").is_some_and(|rest| rest.trim() == sc.stimulus.trim())
        {
            ""
        } else {
            expected
        };
        upsert_rule(graph, format!("scenario:{}", sc.id), &sc.stimulus, detail);
    }
    for module in &modules {
        if module.id == "design_constraints" {
            for arg in &module.arguments {
                upsert_rule(graph, format!("argument:{}", arg.id), &arg.claim, &arg.grounds.join("; "));
            }
        }
        for dec in &module.decisions {
            if let Some(veto) = &dec.veto_condition {
                upsert_rule(graph, format!("decision_veto:{}:{}", module.id, dec.id), veto, &dec.title);
            }
        }
    }
    for border in &borders {
        if declined.contains(&border.id) || border.provisional {
            continue;
        }
        let ceiling = if border.ceiling.fract() == 0.0 && border.ceiling.abs() < 1e15 {
            format!("{:.0}", border.ceiling)
        } else {
            format!("{}", border.ceiling)
        };
        upsert_rule(graph, format!("border:{}", border.id), &border.label, &format!("<= {ceiling} {}", border.unit));
    }

    // --- checks -------------------------------------------------------------------
    let mut ordered_node_ids: Vec<String> = Vec::new();
    for check in &ordered_checks {
        let id = board_upsert_node(graph, &mut expected_sources, &format!("ordered_check:{}", check.id), BoardNodeKind::Check, BoardNodeState::Open, &check.label, &check.rationale);
        ordered_node_ids.push(id);
    }
    for pair in ordered_node_ids.windows(2) {
        board_upsert_edge(graph, &pair[0], &pair[1], BoardEdgeKind::Need);
    }
    for (idx, resp) in probe_history.iter().enumerate() {
        // Answered questions are not open tasks: only explicit
        // deferrals/spikes and short uncertainty statements become
        // checks (see `probe_response_is_open_check`).
        if !probe_response_is_open_check(resp) {
            continue;
        }
        let (text, detail) = probe_response_check_parts(resp);
        if text.is_empty() {
            continue;
        }
        board_upsert_node(graph, &mut expected_sources, &format!("probe:{}:{idx}", resp.probe_id), BoardNodeKind::Check, BoardNodeState::Open, &text, &detail);
    }
    let known_arg_ids: BTreeSet<String> = modules.iter().flat_map(|m| &m.arguments).map(|a| a.id.clone()).collect();
    for module in &modules {
        // Open warrants/spikes: every argument carrying a warrant or a
        // free-text undercutter (the `warrants_and_spikes` bucket is the
        // canonical home, but grounded modules surface spikes the same
        // way; undercutters naming a known argument are structural
        // defeaters, not open checks).
        for arg in &module.arguments {
            let has_open_spike = arg.undercutters.iter().any(|u| !u.trim().is_empty() && !known_arg_ids.contains(u.trim()));
            if arg.warrant.trim().is_empty() && !has_open_spike {
                continue;
            }
            if arg.claim.starts_with("Rejected:") || arg.claim.starts_with("Foil:") {
                continue;
            }
            // Separate assumption (the claim), failure/condition text
            // (the warrant remainder) and action (spike undercutters):
            // the warrant repeats the claim verbatim and carries the
            // action in truncated form, so strip the claim prefix,
            // strip internal markers, and keep each action once, in
            // its fullest stated form (audit finding 7).
            let claim_raw = arg.claim.trim();
            let text = if !claim_raw.is_empty() {
                strip_marker_segments(claim_raw)
            } else {
                strip_marker_segments(arg.warrant.trim())
            };
            let mut parts: Vec<String> = Vec::new();
            let warrant_raw = arg.warrant.trim();
            if !warrant_raw.is_empty() {
                // Strip the claim restated at the warrant head only
                // when a complete delimiter follows it (reaudit R4
                // principle): a claim that is merely the first
                // letters of a longer word must never be sliced out.
                let remainder = if !claim_raw.is_empty()
                    && warrant_raw.starts_with(claim_raw)
                    && crate::compilers::has_complete_title_delimiter(&warrant_raw[claim_raw.len()..])
                {
                    warrant_raw[claim_raw.len()..].trim_start_matches([';', ' ', '\t', '\u{2014}', '\u{2013}', '-'])
                } else {
                    warrant_raw
                };
                parts.extend(split_marker_segments(remainder));
            }
            for u in &arg.undercutters {
                if !u.trim().is_empty() {
                    parts.extend(split_marker_segments(u));
                }
            }
            // Marker-truncated segments keep their markers here so
            // the final cleanup pass can recover fuller sources and
            // dedupe marked segments before any destructive trim
            // (reaudit R5); `dedupe_note_segments` above already
            // dropped truncated forms duplicated within `parts`.
            let detail = dedupe_note_segments(&text, parts).join(" \u{2014} ");
            board_upsert_node(graph, &mut expected_sources, &format!("warrant:{}", arg.id), BoardNodeKind::Check, BoardNodeState::Open, &text, &detail);
        }
        for dec in &module.decisions {
            if dec.status == DecisionStatus::DeferredToSpike {
                board_upsert_node(graph, &mut expected_sources, &format!("decision:{}:{}", module.id, dec.id), BoardNodeKind::Check, BoardNodeState::Open, &dec.title, &dec.rationale);
            }
        }
    }

    // --- facts (grounded evidence arguments) ---------------------------------------
    // (`warrants_and_spikes` arguments normally carry no grounds, so
    // they still derive only Check notes; a grounded argument minted
    // there for a manual Fact sticky derives its Fact note here.)
    for module in &modules {
        if matches!(module.id.as_str(), "rejected_options" | "design_constraints") {
            continue;
        }
        for arg in &module.arguments {
            if arg.grounds.is_empty() || arg.claim.starts_with("Rejected:") || arg.claim.starts_with("Foil:") {
                continue;
            }
            board_upsert_node(graph, &mut expected_sources, &format!("argument:{}", arg.id), BoardNodeKind::Fact, BoardNodeState::Open, &arg.claim, &arg.grounds.join("; "));
        }
    }

    // --- rejected / foil candidates as ruled-out ideas ------------------------------
    for module in &modules {
        if module.id != "rejected_options" {
            continue;
        }
        for arg in &module.arguments {
            let rest = arg.claim.strip_prefix("Rejected:").or_else(|| arg.claim.strip_prefix("Foil:")).unwrap_or(&arg.claim).trim();
            let (name, reason) = match rest.split_once(" \u{2014} ") {
                Some((n, r)) => (n.trim(), r.trim()),
                None => (rest.split("::").next().unwrap_or(rest).trim(), ""),
            };
            if name.is_empty() || board_is_provisional_border_reject(name, &border_ids) {
                continue;
            }
            let detail_owned;
            let detail = if !reason.is_empty() { reason } else { detail_owned = arg.grounds.join("; "); &detail_owned };
            let source_ref = format!("rejected:{}", slugify(name));
            expected_sources.insert(source_ref.clone());
            if let Some(existing) = idea_id_by_name.get(&slugify(name)).cloned() {
                if let Some(node) = graph.board_nodes.iter_mut().find(|n| n.id == existing) {
                    if node.state == BoardNodeState::Open {
                        node.state = BoardNodeState::Drop;
                    }
                    if node.detail.trim().is_empty() {
                        node.detail = detail.to_string();
                    }
                }
            } else {
                let id = board_upsert_node(graph, &mut expected_sources, &source_ref, BoardNodeKind::Idea, BoardNodeState::Drop, name, detail);
                idea_id_by_name.insert(slugify(name), id);
            }
        }
    }

    // --- Clash edges from cross-consistency rules between mapped notes --------------
    {
        let mut option_node: BTreeMap<(String, String), String> = BTreeMap::new();
        if let Some(field) = &morphology {
            for dim in &field.dimensions {
                for opt in &dim.options {
                    if let Some(id) = idea_id_by_name.get(&slugify(opt)) {
                        option_node.insert((dim.id.clone(), opt.clone()), id.clone());
                    }
                }
            }
        }
        let resolve = |dim: &str, opt: &str| -> Option<String> {
            option_node.get(&(dim.to_string(), opt.to_string())).cloned().or_else(|| idea_id_by_name.get(&slugify(opt)).cloned())
        };
        if let Some(field) = &morphology {
            for rule in &field.incompatibilities {
                if rule.layer == ConsistencyLayer::Normative {
                    continue;
                }
                if let (Some(a), Some(b)) = (resolve(&rule.dim_a, &rule.opt_a), resolve(&rule.dim_b, &rule.opt_b)) && a != b {
                    board_upsert_edge(graph, &a, &b, BoardEdgeKind::Clash);
                }
            }
        }
        for ng in &commitments.nogoods {
            if ng.layer == ConsistencyLayer::Normative || ng.options.len() != 2 {
                continue;
            }
            let (x, y) = (&ng.options[0], &ng.options[1]);
            if let (Some(a), Some(b)) = (resolve(&x.dimension, &x.option), resolve(&y.dimension, &y.option)) && a != b {
                board_upsert_edge(graph, &a, &b, BoardEdgeKind::Clash);
            }
        }
    }

    // Reaudit #7: derived notes synced before the marker/fragment
    // fixes still carry `spike:` markers, mid-word legacy fragments
    // and internal terms in stored text/detail. Clean derived notes
    // in place at sync time; manual/authored notes are untouched.
    // Reaudit R5: recovery must precede the destructive trim. The
    // exporters enrich marker-truncated segments from fuller graph
    // sources and dedupe marked segments while the marker still
    // survives; trimming first (dropping the marker and the final
    // partial word) made that recovery impossible on the server
    // path (sync runs before render), duplicating check segments
    // and cutting rejected ideas at `dead seed and`. So: enrich
    // from fuller sources, dedupe marked segments, and only then
    // strip markers / trim / scrub — sync+export then equals the
    // enrich-first offline output.
    let fuller_candidates = crate::compilers::fuller_source_candidates_normalized(graph);
    for node in &mut graph.board_nodes {
        let derived = node.source_ref.as_ref().is_some_and(|s| !s.starts_with("manual:"));
        if !derived {
            continue;
        }
        let enriched_text = crate::compilers::enrich_legacy_text(&node.text, &fuller_candidates);
        let enriched_detail = crate::compilers::enrich_legacy_text(&node.detail, &fuller_candidates);
        let deduped_detail = if enriched_detail.trim().is_empty() {
            enriched_detail
        } else {
            crate::compilers::dedupe_detail_body(enriched_text.trim(), &enriched_detail)
        };
        let clean = |t: &str| crate::compilers::clean_legacy_fragments(&crate::compilers::scrub_internal_terms(&crate::compilers::strip_internal_markers(t)));
        let text = clean(&enriched_text);
        if !text.is_empty() {
            node.text = text;
        }
        node.detail = clean(&deduped_detail);
    }

    // --- prune derived notes whose graph source vanished ---------------------------
    graph.board_nodes.retain(|n| match &n.source_ref {
        None => true,
        Some(source) => source.starts_with("manual:") || expected_sources.contains(source),
    });
    let live_ids: BTreeSet<String> = graph.board_nodes.iter().map(|n| n.id.clone()).collect();
    graph.board_edges.retain(|e| live_ids.contains(&e.a) && live_ids.contains(&e.b));
    // Task 3 Round-2 (P1-2): remember this sync so a later sticky
    // deletion (tracked source vanishing from `board_nodes`) can be
    // told apart from a newly derived graph entity.
    graph.board_initialized = true;
    graph.board_synced_sources = expected_sources;
    graph.board_synced_states = graph
        .board_nodes
        .iter()
        .filter_map(|n| n.source_ref.clone().map(|s| (s, n.state)))
        .collect();
}

/// Populate `board_nodes` from the graph when a loaded graph was never
/// board-synced (legacy sessions, hand-written fixtures). A graph the
/// user deliberately emptied (`board_initialized` with no notes) is
/// left empty.
pub fn ensure_board_populated(graph: &mut ProspectGraph) {
    if !graph.board_initialized {
        sync_board_from_graph(graph);
    } else if graph.board_synced_states.is_empty() {
        // Legacy initialized graph (pre-transition-tracking): record
        // the states as they stand so the next gesture is measurable.
        graph.board_synced_states = graph
            .board_nodes
            .iter()
            .filter_map(|n| n.source_ref.clone().map(|s| (s, n.state)))
            .collect();
    }
}

/// Graph-implied board state for one linked option (mirrors the
/// derivation precedence in `sync_board_from_graph`).
fn board_implied_state(graph: &ProspectGraph, dim: &str, opt: &str) -> BoardNodeState {
    let singleton = |layer_normative: bool| {
        graph.morphology_commitments.nogoods.iter().any(|ng| {
            ng.options.len() == 1 && ng.options[0].dimension == dim && ng.options[0].option == opt && (ng.layer == ConsistencyLayer::Normative) == layer_normative
        })
    };
    if singleton(false) {
        BoardNodeState::Drop
    } else if graph.morphology_commitments.locked.get(dim).is_some_and(|v| v == opt) {
        BoardNodeState::Lead
    } else if singleton(true) {
        BoardNodeState::Park
    } else {
        BoardNodeState::Open
    }
}

/// True when `text` names a declined/provisional resource border
/// rather than a genuine ruled-out candidate (Round-2 P1-4):
/// `provisional <border_id> ceiling`, a known border id with a
/// ceiling/limit phrasing, or a `<metric>_usd|_days|_weeks ceiling` slug.
pub fn board_is_provisional_border_reject(text: &str, border_ids: &BTreeSet<String>) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("provisional") && lower.contains("ceiling") {
        return true;
    }
    if (lower.contains("ceiling") || lower.contains("limit"))
        && border_ids.iter().any(|id| !id.is_empty() && lower.contains(&id.to_ascii_lowercase()))
    {
        return true;
    }
    ["_usd ceiling", "_days ceiling", "_weeks ceiling", "_usd limit", "_days limit", "_weeks limit"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn board_linked_option(graph: &ProspectGraph, node: &BoardNode) -> Option<(String, String)> {
    let field = graph.morphology.as_ref()?;
    if let Some(rest) = node.source_ref.as_deref().and_then(|s| s.strip_prefix("archetype:"))
        && let Some((dim, opt)) = rest.split_once(':')
        && dim_exists(graph, dim, opt)
    {
        return Some((dim.to_string(), opt.to_string()));
    }
    let mut candidate_names: Vec<String> = Vec::new();
    if let Some(module_id) = node.source_ref.as_deref().and_then(|s| s.strip_prefix("module:"))
        && let Some(module) = graph.modules.iter().find(|m| m.id == module_id)
    {
        candidate_names.push(module.name.clone());
    }
    candidate_names.push(node.text.clone());
    for name in &candidate_names {
        if let Some(dim) = field.dimensions.iter().find(|d| d.id == "archetype")
            && let Some(opt) = dim.options.iter().find(|o| slugify(o) == slugify(name))
        {
            return Some((dim.id.clone(), opt.clone()));
        }
    }
    for name in &candidate_names {
        for dim in &field.dimensions {
            if let Some(opt) = dim.options.iter().find(|o| *o == name) {
                return Some((dim.id.clone(), opt.clone()));
            }
        }
    }
    for name in &candidate_names {
        for dim in &field.dimensions {
            if let Some(opt) = dim.options.iter().find(|o| slugify(o) == slugify(name)) {
                return Some((dim.id.clone(), opt.clone()));
            }
        }
    }
    None
}

fn board_remove_origin_nogoods(graph: &mut ProspectGraph, dim: &str, opt: &str, prefixes: &[&str]) {
    graph.morphology_commitments.nogoods.retain(|ng| {
        !(ng.options.len() == 1 && ng.options[0].dimension == dim && ng.options[0].option == opt && prefixes.iter().any(|p| ng.reason.starts_with(p)))
    });
}

fn board_upsert_origin_nogood(graph: &mut ProspectGraph, dim: &str, opt: &str, layer: ConsistencyLayer, reason: String) {
    board_remove_origin_nogoods(graph, dim, opt, &[BOARD_DROP_REASON_PREFIX, BOARD_PARK_REASON_PREFIX]);
    let ng = NaryIncompatibility { options: vec![ChoiceRef { dimension: dim.to_string(), option: opt.to_string() }], layer, reason };
    if !graph.morphology_commitments.nogoods.contains(&ng) {
        graph.morphology_commitments.nogoods.push(ng);
    }
}

/// Rename one morphological option and every reference to it
/// (locks, nogoods, costs, incompatibilities, ordered-check refs).
fn board_rename_option(graph: &mut ProspectGraph, dim: &str, old_opt: &str, new_text: &str) {
    let new_text = new_text.trim();
    if new_text.is_empty() || old_opt == new_text {
        return;
    }
    if let Some(field) = &mut graph.morphology {
        for d in &mut field.dimensions {
            if d.id == dim {
                for opt in &mut d.options {
                    if *opt == old_opt {
                        *opt = new_text.to_string();
                    }
                }
            }
        }
        for rule in &mut field.incompatibilities {
            if rule.dim_a == dim && rule.opt_a == old_opt {
                rule.opt_a = new_text.to_string();
            }
            if rule.dim_b == dim && rule.opt_b == old_opt {
                rule.opt_b = new_text.to_string();
            }
        }
    }
    if graph.morphology_commitments.locked.get(dim).is_some_and(|v| v == old_opt) {
        graph.morphology_commitments.locked.insert(dim.to_string(), new_text.to_string());
    }
    for ng in &mut graph.morphology_commitments.nogoods {
        for c in &mut ng.options {
            if c.dimension == dim && c.option == old_opt {
                c.option = new_text.to_string();
            }
        }
    }
    for cost in &mut graph.morphology_commitments.option_costs {
        if cost.dimension == dim && cost.option == old_opt {
            cost.option = new_text.to_string();
        }
    }
    for check in &mut graph.ordered_checks {
        for c in check.requires_options.iter_mut().chain(check.incompatible_options.iter_mut()) {
            if c.dimension == dim && c.option == old_opt {
                c.option = new_text.to_string();
            }
        }
    }
}

fn board_rename_module_idea(graph: &mut ProspectGraph, module_id: &str, new_text: &str) {
    let new_text = new_text.trim();
    if new_text.is_empty() {
        return;
    }
    let Some(module_idx) = graph.modules.iter().position(|m| m.id == module_id) else { return };
    let old_name = graph.modules[module_idx].name.clone();
    if old_name.trim().is_empty() || old_name == new_text {
        return;
    }
    let target: Option<(String, String)> = graph.morphology.as_ref().and_then(|field| {
        let find_in = |dim: &MorphologicalDimension| dim.options.iter().find(|o| slugify(o) == slugify(&old_name)).map(|o| (dim.id.clone(), o.clone()));
        field.dimensions.iter().find(|d| d.id == "archetype").and_then(find_in).or_else(|| field.dimensions.iter().find_map(find_in))
    });
    if let Some((dim, old_opt)) = target {
        board_rename_option(graph, &dim, &old_opt, new_text);
    }
    for module in &mut graph.modules {
        for parent in &mut module.parent_ideas {
            if slugify(parent) == slugify(&old_name) {
                *parent = new_text.to_string();
            }
        }
    }
    let module = &mut graph.modules[module_idx];
    if let Some(rest) = module.purpose.strip_prefix(&format!("{old_name} ::")) {
        module.purpose = format!("{new_text} ::{rest}");
    }
    module.name = new_text.to_string();
}

/// Remove every reference to one morphological option (used when its
/// sticky is deleted): the option itself, locks, nogoods, costs,
/// incompatibilities and ordered-check requirements naming it.
fn board_remove_option_refs(graph: &mut ProspectGraph, dim: &str, opt: &str) {
    if let Some(field) = &mut graph.morphology {
        for d in &mut field.dimensions {
            if d.id == dim {
                d.options.retain(|o| o != opt);
            }
        }
        field.incompatibilities.retain(|r| !(r.dim_a == dim && r.opt_a == opt) && !(r.dim_b == dim && r.opt_b == opt));
    }
    if graph.morphology_commitments.locked.get(dim).is_some_and(|v| v == opt) {
        graph.morphology_commitments.locked.remove(dim);
    }
    graph.morphology_commitments.nogoods.retain(|ng| !ng.options.iter().any(|c| c.dimension == dim && c.option == opt));
    graph.morphology_commitments.option_costs.retain(|c| !(c.dimension == dim && c.option == opt));
    for check in &mut graph.ordered_checks {
        check.requires_options.retain(|c| !(c.dimension == dim && c.option == opt));
        check.incompatible_options.retain(|c| !(c.dimension == dim && c.option == opt));
    }
}

/// True when `node.source_ref` names a graph object that still exists.
fn board_source_recognized(graph: &ProspectGraph, node: &BoardNode) -> bool {
    let Some(src) = node.source_ref.as_deref() else { return false };
    if let Some(id) = src.strip_prefix("module:") {
        return graph.modules.iter().any(|m| m.id == id);
    }
    if let Some(rest) = src.strip_prefix("archetype:") {
        return rest.split_once(':').is_some_and(|(d, o)| dim_exists(graph, d, o));
    }
    if let Some(slug) = src.strip_prefix("non_goal:") {
        return graph.non_goals.iter().any(|ng| slug_truncate(ng, 48) == slug);
    }
    if let Some(id) = src.strip_prefix("scenario:") {
        return graph.scenarios.iter().any(|s| s.id == id);
    }
    if let Some(id) = src.strip_prefix("border:") {
        return graph.resource_borders.iter().any(|b| b.id == id);
    }
    if let Some(id) = src.strip_prefix("ordered_check:") {
        return graph.ordered_checks.iter().any(|c| c.id == id);
    }
    if let Some(rest) = src.strip_prefix("probe:") {
        let pid = rest.rsplit_once(':').map(|(p, _)| p).unwrap_or(rest);
        return graph.probe_history.iter().any(|r| r.probe_id == pid);
    }
    if let Some(id) = src.strip_prefix("warrant:").or_else(|| src.strip_prefix("argument:")) {
        return graph.modules.iter().flat_map(|m| &m.arguments).any(|a| a.id == id);
    }
    if let Some(rest) = src.strip_prefix("decision_veto:").or_else(|| src.strip_prefix("decision:")) {
        return rest.split_once(':').is_some_and(|(mid, did)| {
            graph.modules.iter().filter(|m| m.id == mid).flat_map(|m| &m.decisions).any(|d| d.id == did)
        });
    }
    if let Some(slug) = src.strip_prefix("rejected:") {
        let from_args = graph.modules.iter().filter(|m| m.id == "rejected_options").flat_map(|m| &m.arguments).any(|a| {
            let rest = a.claim.strip_prefix("Rejected:").or_else(|| a.claim.strip_prefix("Foil:")).unwrap_or(&a.claim).trim();
            slugify(rest.split(" \u{2014} ").next().unwrap_or(rest).trim()) == slug
        });
        let from_scenarios = graph.scenarios.iter().any(|s| s.context == "Explicitly rejected candidate" && slugify(&s.stimulus) == slug);
        return from_args || from_scenarios;
    }
    false
}

fn board_ensure_warrants_module(graph: &mut ProspectGraph) -> usize {
    if let Some(idx) = graph.modules.iter().position(|m| m.id == "warrants_and_spikes") {
        return idx;
    }
    graph.modules.push(stub_module("warrants_and_spikes", "Warrants & Spikes", "Unspoken bridge assumptions and the spikes that verify them."));
    graph.modules.len() - 1
}

/// Round-2 P1-3: mint the backing graph object for a source-less (or
/// unrecognized-source) manual sticky and adopt its canonical
/// `source_ref` so later syncs treat it as a derived note.
fn board_mint_manual_node(graph: &mut ProspectGraph, node_id: &str) {
    let Some(node) = graph.board_nodes.iter().find(|n| n.id == node_id).cloned() else { return };
    let text = node.text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let detail = node.detail.trim().to_string();
    let source: String = match node.kind {
        BoardNodeKind::Idea => {
            if let Some(module) = graph.modules.iter().find(|m| {
                !matches!(m.id.as_str(), "warrants_and_spikes" | "rejected_options" | "design_constraints") && slugify(&m.name) == slugify(&text)
            }) {
                let mid = module.id.clone();
                format!("module:{mid}")
            } else {
                if graph.morphology.is_none() {
                    graph.morphology = Some(MorphologicalField::default());
                }
                {
                    let field = graph.morphology.as_mut().expect("morphology just ensured");
                    if !field.dimensions.iter().any(|d| d.id == "archetype") {
                        field.dimensions.push(MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: Vec::new() });
                    }
                    let dim = field.dimensions.iter_mut().find(|d| d.id == "archetype").expect("archetype dim");
                    if !dim.options.iter().any(|o| slugify(o) == slugify(&text)) {
                        dim.options.push(text.clone());
                    }
                }
                let mut mid = format!("arch-{}", slug_truncate(&text, 44));
                let mut suffix = 2usize;
                while graph.modules.iter().any(|m| m.id == mid) {
                    mid = format!("arch-{}-{suffix}", slug_truncate(&text, 40));
                    suffix += 1;
                }
                graph.modules.push(Module {
                    id: mid.clone(),
                    name: text.clone(),
                    purpose: if detail.is_empty() { text.clone() } else { format!("{text} :: {detail}") },
                    aggregate_summary: String::new(),
                    phase: WorkspacePhase::PossibilitySpace,
                    decisions: vec![],
                    arguments: vec![],
                    resource_draws: BTreeMap::new(),
                    parent_ideas: vec![],
                });
                format!("module:{mid}")
            }
        }
        BoardNodeKind::Rule => {
            if !graph.non_goals.iter().any(|ng| board_norm_text(ng) == board_norm_text(&text)) {
                graph.non_goals.push(text.clone());
            }
            if !graph.scenarios.iter().any(|s| board_norm_text(&s.stimulus) == board_norm_text(&text)) {
                let mut id = slug_truncate(&text, 48);
                let mut suffix = 2usize;
                while graph.scenarios.iter().any(|s| s.id == id) {
                    id = format!("{}-{suffix}", slug_truncate(&text, 44));
                    suffix += 1;
                }
                graph.scenarios.push(ScenarioTest {
                    id,
                    module_id: None,
                    stimulus: text.clone(),
                    context: "Board rule".to_string(),
                    expected_outcome: if detail.is_empty() { text.clone() } else { detail.clone() },
                    is_veto_invariant: true,
                });
            }
            // A stated numeric cap mints a real (confirmed) border.
            let cap_src = format!("{text} {detail}");
            if let Some(parsed) = parse_number_unit(&cap_src) {
                let has_existing = graph.resource_borders.iter().any(|b| b.ceiling == parsed.value && b.unit.eq_ignore_ascii_case(&parsed.unit) && board_norm_text(&b.label) == board_norm_text(&text));
                if !has_existing {
                    let mut bid = slug_truncate(&text, 40);
                    let mut suffix = 2usize;
                    while graph.resource_borders.iter().any(|b| b.id == bid) {
                        bid = format!("{}-{suffix}", slug_truncate(&text, 36));
                        suffix += 1;
                    }
                    graph.resource_borders.push(ResourceBorder {
                        id: bid,
                        label: text.clone(),
                        ceiling: parsed.value,
                        unit: parsed.unit.clone(),
                        hard_limit: is_hard_cap_text(&text.to_ascii_lowercase()),
                        stretch_ceiling: None,
                        provisional: false,
                    });
                }
            }
            format!("non_goal:{}", slug_truncate(&text, 48))
        }
        BoardNodeKind::Check => {
            let idx = board_ensure_warrants_module(graph);
            if let Some(arg) = graph.modules[idx].arguments.iter().find(|a| board_norm_text(&a.claim) == board_norm_text(&text)) {
                let aid = arg.id.clone();
                format!("warrant:{aid}")
            } else {
                let mut aid = slug_truncate(&text, 48);
                let mut suffix = 2usize;
                while graph.modules[idx].arguments.iter().any(|a| a.id == aid) {
                    aid = format!("{}-{suffix}", slug_truncate(&text, 44));
                    suffix += 1;
                }
                graph.modules[idx].arguments.push(ArgumentNode {
                    id: aid.clone(),
                    claim: text.clone(),
                    grounds: vec![],
                    warrant: if detail.is_empty() { format!("To verify: {text}") } else { detail.clone() },
                    rebutters: vec![],
                    undercutters: vec![],
                    supports: vec![],
                });
                format!("warrant:{aid}")
            }
        }
        BoardNodeKind::Fact => {
            let idx = board_ensure_warrants_module(graph);
            if let Some(arg) = graph.modules[idx].arguments.iter().find(|a| board_norm_text(&a.claim) == board_norm_text(&text)) {
                let aid = arg.id.clone();
                format!("argument:{aid}")
            } else {
                let mut aid = slug_truncate(&text, 48);
                let mut suffix = 2usize;
                while graph.modules[idx].arguments.iter().any(|a| a.id == aid) {
                    aid = format!("{}-{suffix}", slug_truncate(&text, 44));
                    suffix += 1;
                }
                graph.modules[idx].arguments.push(ArgumentNode {
                    id: aid.clone(),
                    claim: text.clone(),
                    grounds: if detail.is_empty() { vec![text.clone()] } else { vec![detail.clone()] },
                    warrant: String::new(),
                    rebutters: vec![],
                    undercutters: vec![],
                    supports: vec![],
                });
                format!("argument:{aid}")
            }
        }
    };
    if let Some(board_node) = graph.board_nodes.iter_mut().find(|n| n.id == node_id) {
        board_node.source_ref = Some(source);
    }
}

/// Remove every graph backing of a rule with this text (non-goals,
/// veto scenarios, design-constraint arguments, decision vetoes,
/// and matching borders — declined so they never reappear).
/// Rewrite a node's `source_ref` in place (Round-2 final fix 2:
/// a text edit that changes the backing slug must carry the sticky's
/// source along, preserving id/state/detail/position/edges), and
/// retarget the tracked synced source/state to the new ref.
fn board_update_node_source(graph: &mut ProspectGraph, node_id: &str, new_source: &str) {
    let old: Option<Option<String>> = graph.board_nodes.iter_mut().find(|n| n.id == node_id).map(|n| {
        let old = n.source_ref.clone();
        n.source_ref = Some(new_source.to_string());
        old
    });
    if let Some(Some(old)) = old {
        graph.board_synced_sources.remove(&old);
        graph.board_synced_states.remove(&old);
    }
    graph.board_synced_sources.insert(new_source.to_string());
}

/// Convert a present board node into a standalone warrant/spike check
/// (used when its ordered-check sequence is disconnected: the sticky
/// survives as a `warrant:…` check, never as a sequence step again).
fn board_convert_node_to_warrant_check(graph: &mut ProspectGraph, node_id: &str) {
    let Some(node) = graph.board_nodes.iter().find(|n| n.id == node_id).cloned() else { return };
    let text = node.text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let detail = node.detail.trim().to_string();
    let idx = board_ensure_warrants_module(graph);
    let source = if let Some(arg) = graph.modules[idx].arguments.iter().find(|a| board_norm_text(&a.claim) == board_norm_text(&text)) {
        format!("warrant:{}", arg.id)
    } else {
        let mut aid = slug_truncate(&text, 48);
        let mut suffix = 2usize;
        while graph.modules[idx].arguments.iter().any(|a| a.id == aid) {
            aid = format!("{}-{suffix}", slug_truncate(&text, 44));
            suffix += 1;
        }
        graph.modules[idx].arguments.push(ArgumentNode {
            id: aid.clone(),
            claim: text.clone(),
            grounds: vec![],
            warrant: if detail.is_empty() { format!("To verify: {text}") } else { detail.clone() },
            rebutters: vec![],
            undercutters: vec![],
            supports: vec![],
        });
        format!("warrant:{aid}")
    };
    board_update_node_source(graph, node_id, &source);
}

fn board_delete_rule_backings(graph: &mut ProspectGraph, text: &str) {
    let norm = board_norm_text(text);
    if norm.is_empty() {
        return;
    }
    graph.non_goals.retain(|ng| board_norm_text(ng) != norm);
    graph.scenarios.retain(|s| {
        board_norm_text(&s.stimulus) != norm
            && board_norm_text(&s.expected_outcome) != norm
            && board_norm_text(s.expected_outcome.strip_prefix("Veto \u{2014} must hold:").unwrap_or(&s.expected_outcome).trim()) != norm
    });
    if let Some(module) = graph.modules.iter_mut().find(|m| m.id == "design_constraints") {
        module.arguments.retain(|a| board_norm_text(&a.claim) != norm);
    }
    for module in &mut graph.modules {
        for dec in &mut module.decisions {
            if dec.veto_condition.as_deref().is_some_and(|v| board_norm_text(v) == norm) {
                dec.veto_condition = None;
            }
        }
    }
    let mut doomed: Vec<String> = Vec::new();
    graph.resource_borders.retain(|b| {
        let hit = board_norm_text(&b.label) == norm;
        if hit {
            doomed.push(b.id.clone());
        }
        !hit
    });
    for id in doomed {
        graph.declined_border_ids.insert(id);
    }
}

/// Delete the graph backing of one derived sticky whose board note
/// was removed (Round-2 P1-2).
fn board_delete_source_backing(graph: &mut ProspectGraph, source: &str, derived: Option<&BoardNode>) {
    if let Some(mid) = source.strip_prefix("module:") {
        let name = graph.modules.iter().find(|m| m.id == mid).map(|m| m.name.clone());
        graph.modules.retain(|m| m.id != mid);
        graph.seams.retain(|s| s.source_module_id != mid && s.target_module_id != mid);
        if let Some(name) = name {
            for module in &mut graph.modules {
                module.parent_ideas.retain(|p| slugify(p) != slugify(&name));
            }
            let target = graph.morphology.as_ref().and_then(|field| {
                let find_in = |dim: &MorphologicalDimension| dim.options.iter().find(|o| slugify(o) == slugify(&name)).map(|o| (dim.id.clone(), o.clone()));
                field.dimensions.iter().find(|d| d.id == "archetype").and_then(find_in).or_else(|| field.dimensions.iter().find_map(find_in))
            });
            if let Some((dim, opt)) = target {
                board_remove_option_refs(graph, &dim, &opt);
            }
        }
        return;
    }
    if let Some(rest) = source.strip_prefix("archetype:") {
        if let Some((dim, opt)) = rest.split_once(':') {
            board_remove_option_refs(graph, dim, opt);
        }
        return;
    }
    if let Some(id) = source.strip_prefix("border:") {
        graph.resource_borders.retain(|b| b.id != id);
        graph.declined_border_ids.insert(id.to_string());
        if let Some(node) = derived {
            board_delete_rule_backings(graph, &node.text);
        }
        return;
    }
    if source.starts_with("non_goal:") || source.starts_with("scenario:") || source.starts_with("decision_veto:") {
        if let Some(node) = derived {
            board_delete_rule_backings(graph, &node.text);
        }
        return;
    }
    if let Some(id) = source.strip_prefix("ordered_check:") {
        graph.ordered_checks.retain(|c| c.id != id);
        return;
    }
    if let Some(rest) = source.strip_prefix("probe:") {
        if let Some((pid, idx)) = rest.rsplit_once(':')
            && let Ok(idx) = idx.parse::<usize>()
            && graph.probe_history.get(idx).is_some_and(|r| r.probe_id == pid)
        {
            graph.probe_history.remove(idx);
        }
        return;
    }
    if let Some(rest) = source.strip_prefix("decision:") {
        if let Some((mid, did)) = rest.split_once(':') {
            for module in &mut graph.modules {
                if module.id == mid {
                    for dec in &mut module.decisions {
                        if dec.id == did {
                            dec.status = DecisionStatus::Unprobed;
                        }
                    }
                }
            }
        }
        return;
    }
    if let Some(slug) = source.strip_prefix("rejected:") {
        if let Some(module) = graph.modules.iter_mut().find(|m| m.id == "rejected_options") {
            module.arguments.retain(|a| {
                let rest = a.claim.strip_prefix("Rejected:").or_else(|| a.claim.strip_prefix("Foil:")).unwrap_or(&a.claim).trim();
                slugify(rest.split(" \u{2014} ").next().unwrap_or(rest).trim()) != slug
            });
        }
        graph.scenarios.retain(|s| !(s.context == "Explicitly rejected candidate" && slugify(&s.stimulus) == slug));
        return;
    }
    if source.starts_with("warrant:") || source.starts_with("argument:") {
        if derived.is_some_and(|n| n.kind == BoardNodeKind::Rule) {
            board_delete_rule_backings(graph, &derived.expect("rule node").text.clone());
            return;
        }
        let id = source.split_once(':').map(|(_, rest)| rest).unwrap_or("");
        for module in &mut graph.modules {
            module.arguments.retain(|a| a.id != id);
        }
    }
}

/// Apply a sticky text/detail edit to its backing graph object(s)
/// (Round-2 P1-2). `derived_*` are the values the backing object had
/// before the edit (from a fresh-board derivation).
fn board_apply_text_edit(graph: &mut ProspectGraph, node: &BoardNode, derived_text: &str, derived_detail: &str) {
    let text = node.text.trim().to_string();
    let detail = node.detail.trim().to_string();
    let text_changed = board_norm_text(&text) != board_norm_text(derived_text);
    let detail_changed = board_norm_text(&detail) != board_norm_text(derived_detail);
    if !text_changed && !detail_changed {
        return;
    }
    let Some(source) = node.source_ref.clone() else { return };
    if let Some(mid) = source.strip_prefix("module:") {
        let mid = mid.to_string();
        if text_changed {
            board_rename_module_idea(graph, &mid, &text);
        }
        if detail_changed
            && let Some(module) = graph.modules.iter_mut().find(|m| m.id == mid)
        {
            let name = module.name.clone();
            let purpose = module.purpose.clone();
            let mut applied = false;
            for prefix_name in [derived_text, name.as_str()] {
                if purpose.strip_prefix(&format!("{prefix_name} ::")).is_some() {
                    module.purpose = if detail.is_empty() { name.clone() } else { format!("{name} :: {detail}") };
                    applied = true;
                    break;
                }
            }
            if !applied && board_norm_text(&module.aggregate_summary.clone()) == board_norm_text(derived_detail) {
                module.aggregate_summary = detail.clone();
            }
        }
        return;
    }
    if let Some(rest) = source.strip_prefix("archetype:") {
        if text_changed
            && let Some((dim, opt)) = rest.split_once(':')
        {
            let (dim, opt) = (dim.to_string(), opt.to_string());
            board_rename_option(graph, &dim, &opt, &text);
            // The source embeds the option label: carry it along so the
            // next graph->board sync matches this same sticky.
            board_update_node_source(graph, &node.id, &format!("archetype:{dim}:{text}"));
        }
        return;
    }
    if source.starts_with("non_goal:") || source.starts_with("scenario:") || source.starts_with("border:") || source.starts_with("decision_veto:") || (source.starts_with("argument:") && node.kind == BoardNodeKind::Rule) {
        let derived_norm = board_norm_text(derived_text);
        if text_changed {
            for ng in &mut graph.non_goals {
                if board_norm_text(ng) == derived_norm {
                    *ng = text.clone();
                }
            }
            for sc in &mut graph.scenarios {
                if board_norm_text(&sc.stimulus) == derived_norm {
                    sc.stimulus = text.clone();
                    if board_norm_text(&sc.expected_outcome) == derived_norm
                        || board_norm_text(sc.expected_outcome.strip_prefix("Veto \u{2014} must hold:").unwrap_or(&sc.expected_outcome).trim()) == derived_norm
                    {
                        sc.expected_outcome = if detail.is_empty() { text.clone() } else { detail.clone() };
                    }
                }
            }
            if let Some(module) = graph.modules.iter_mut().find(|m| m.id == "design_constraints") {
                for arg in &mut module.arguments {
                    if board_norm_text(&arg.claim) == derived_norm {
                        arg.claim = text.clone();
                        if detail_changed {
                            arg.grounds = if detail.is_empty() { vec![] } else { detail.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect() };
                        }
                    }
                }
            }
            for module in &mut graph.modules {
                for dec in &mut module.decisions {
                    if dec.veto_condition.as_deref().is_some_and(|v| board_norm_text(v) == derived_norm) {
                        dec.veto_condition = Some(text.clone());
                    }
                }
            }
        }
        // Gate 5 #3/#4: a `border:<id>` sticky binds to exactly that
        // border (never by a shared label or number). An updated text
        // that states a number wins over a stale detail; a detail edit
        // applies only when the text did not carry a new ceiling.
        let bound_border_id = source.strip_prefix("border:").map(str::to_string);
        let text_parsed = if text_changed { parse_number_unit(&text) } else { None };
        for border in &mut graph.resource_borders {
            let bound = match &bound_border_id {
                Some(id) => border.id == *id,
                None => board_norm_text(&border.label) == derived_norm,
            };
            if !bound {
                continue;
            }
            if text_changed {
                border.label = text.clone();
            }
            if let Some(parsed) = &text_parsed
                && parsed.unit.eq_ignore_ascii_case(&border.unit)
            {
                border.ceiling = parsed.value;
            } else if detail_changed
                && let Some(parsed) = parse_number_unit(&detail)
            {
                border.ceiling = parsed.value;
                border.unit = parsed.unit.clone();
            }
        }
        if detail_changed {
            for sc in &mut graph.scenarios {
                if board_norm_text(&sc.stimulus) == board_norm_text(&text) {
                    sc.expected_outcome = if detail.is_empty() { text.clone() } else { detail.clone() };
                }
            }
        }
        if text_changed && source.starts_with("non_goal:") {
            // The non-goal source embeds the text slug: rewrite it in
            // place so Park/detail/position/clash edges survive the
            // rename instead of spawning a fresh Open rule.
            board_update_node_source(graph, &node.id, &format!("non_goal:{}", slug_truncate(&text, 48)));
        }
        return;
    }
    if let Some(id) = source.strip_prefix("ordered_check:") {
        if let Some(check) = graph.ordered_checks.iter_mut().find(|c| c.id == id) {
            if text_changed {
                check.label = text.clone();
            }
            if detail_changed {
                check.rationale = detail.clone();
            }
        }
        return;
    }
    if let Some(id) = source.strip_prefix("warrant:") {
        for module in &mut graph.modules {
            if let Some(arg) = module.arguments.iter_mut().find(|a| a.id == id) {
                if text_changed {
                    arg.claim = text.clone();
                }
                if detail_changed {
                    let mut parts = detail.split(" \u{2014} ");
                    arg.warrant = parts.next().unwrap_or("").trim().to_string();
                    arg.undercutters = parts.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
                }
            }
        }
        return;
    }
    if let Some(id) = source.strip_prefix("argument:") {
        for module in &mut graph.modules {
            if let Some(arg) = module.arguments.iter_mut().find(|a| a.id == id) {
                if text_changed {
                    arg.claim = text.clone();
                }
                if detail_changed {
                    arg.grounds = if detail.is_empty() { vec![] } else { detail.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect() };
                }
            }
        }
        return;
    }
    if let Some(rest) = source.strip_prefix("decision:") {
        if let Some((mid, did)) = rest.split_once(':') {
            for module in &mut graph.modules {
                if module.id == mid {
                    for dec in &mut module.decisions {
                        if dec.id == did {
                            if text_changed {
                                dec.title = text.clone();
                            }
                            if detail_changed {
                                dec.rationale = detail.clone();
                            }
                        }
                    }
                }
            }
        }
        return;
    }
    if let Some(rest) = source.strip_prefix("probe:")
        && text_changed
        && let Some((pid, idx)) = rest.rsplit_once(':')
        && let Ok(idx) = idx.parse::<usize>()
    {
        if let Some(resp) = graph.probe_history.get_mut(idx)
            && resp.probe_id == pid
        {
            if resp.spike_question.is_some() {
                resp.spike_question = Some(text.clone());
            } else if resp.depends_condition.is_some() {
                resp.depends_condition = Some(text.clone());
            } else {
                resp.notes = text.clone();
            }
        }
        return;
    }
    if let Some(slug) = source.strip_prefix("rejected:") {
        if let Some(module) = graph.modules.iter_mut().find(|m| m.id == "rejected_options") {
            for arg in &mut module.arguments {
                let rest = arg.claim.strip_prefix("Rejected:").or_else(|| arg.claim.strip_prefix("Foil:")).unwrap_or(&arg.claim).trim().to_string();
                if slugify(rest.split(" \u{2014} ").next().unwrap_or(&rest).trim()) == slug {
                    let prefix = if arg.claim.starts_with("Foil:") { "Foil" } else { "Rejected" };
                    arg.claim = if detail.is_empty() { format!("{prefix}: {text}") } else { format!("{prefix}: {text} \u{2014} {detail}") };
                    if text_changed {
                        arg.grounds = if detail.is_empty() { vec![] } else { vec![detail.clone()] };
                    }
                }
            }
        }
        for sc in &mut graph.scenarios {
            if sc.context == "Explicitly rejected candidate" && slugify(&sc.stimulus) == slug {
                sc.stimulus = text.clone();
            }
        }
        if text_changed {
            board_update_node_source(graph, &node.id, &format!("rejected:{}", slugify(&text)));
        }
    }
}

fn board_unlock_if_linked(graph: &mut ProspectGraph, dim: &str, opt: &str) {
    if graph.morphology_commitments.locked.get(dim).is_some_and(|v| v == opt) {
        graph.morphology_commitments.locked.remove(dim);
    }
}

/// Push direct canvas gestures back into the semantic graph. Called on
/// `/api/workspace` and `/api/analyze` ingestion before
/// `WorkspaceSolver::analyze`:
///
/// - `Lead` ideas lock their linked morphological option (no permanent
///   exclusions are emitted against `Open`/`Park` ideas).
/// - `Park` ideas stay soft, revisitable preferences (a Normative
///   disfavor at most — never an empirical impossibility).
/// - `Drop` ideas gain an empirical singleton exclusion; reopening a
///   board-ruled-out idea removes exactly that board-origin exclusion.
/// - Manual `Rule`/`Check` notes become veto scenarios / ordered
///   checks, and `Join` edges extend `parent_ideas` lineage.
///   `Clash`/`Need` edges need no materialization: the solver enforces
///   them directly from `board_edges`.
pub fn sync_graph_from_board(graph: &mut ProspectGraph) {
    // Reaudit #4: capture each temporal window's full source label
    // BEFORE board-authoritative deletions below can remove its
    // backing scenario/argument (manual replacement nodes + an extra
    // clash otherwise orphan the link, and diagnostics fall back to
    // the slug-truncated id with no unit).
    let preserved_windows: Vec<(String, String)> = graph
        .temporal_links
        .iter()
        .filter_map(|l| crate::workspace_solver::temporal_link_source_text(graph, l).map(|t| (l.id.clone(), t)))
        .collect();
    let nodes = graph.board_nodes.clone();
    let edges = graph.board_edges.clone();

    // Round-2 P1-3: mint backing graph objects for every source-less
    // (or unrecognized-source) manual sticky, whatever its state.
    for node in &nodes {
        if !board_source_recognized(graph, node) && !node.text.trim().is_empty() {
            board_mint_manual_node(graph, &node.id);
            if let Some(fresh) = graph.board_nodes.iter().find(|n| n.id == node.id)
                && let Some(src) = &fresh.source_ref
            {
                graph.board_synced_sources.insert(src.clone());
            }
        }
    }

    // Round-2 P1-2: once the board has been synced from the graph, the
    // board is authoritative for deletions, text edits and edge
    // removals. A fresh-board derivation tells us what each backing
    // object looked like before the gesture.
    if graph.board_initialized {
        let mut derived_graph = graph.clone();
        derived_graph.board_nodes.clear();
        derived_graph.board_edges.clear();
        sync_board_from_graph(&mut derived_graph);
        let derived_by_source: BTreeMap<String, BoardNode> = derived_graph
            .board_nodes
            .iter()
            .filter_map(|n| n.source_ref.clone().map(|s| (s, n.clone())))
            .collect();
        let derived_edges = derived_graph.board_edges.clone();
        let current_sources: BTreeSet<String> = graph.board_nodes.iter().filter_map(|n| n.source_ref.clone()).collect();

        // Sticky deletions: tracked sources whose note vanished.
        let deleted_sources: Vec<String> = graph.board_synced_sources.iter().filter(|s| !current_sources.contains(*s)).cloned().collect();
        for source in &deleted_sources {
            if !source.starts_with("probe:") {
                board_delete_source_backing(graph, source, derived_by_source.get(source));
            }
        }
        let probe_idx = |s: &str| s.rsplit(':').next().and_then(|i| i.parse::<usize>().ok()).unwrap_or(0);
        let mut probe_deleted: Vec<&String> = deleted_sources.iter().filter(|s| s.starts_with("probe:")).collect();
        probe_deleted.sort_by_key(|a| std::cmp::Reverse(probe_idx(a)));
        for source in probe_deleted {
            board_delete_source_backing(graph, source, derived_by_source.get(source.as_str()));
        }
        graph.board_synced_sources.retain(|s| !deleted_sources.contains(s));

        // Text/detail edits land on their backing objects in place.
        let current_nodes = graph.board_nodes.clone();
        for node in &current_nodes {
            if let Some(src) = &node.source_ref {
                if deleted_sources.contains(src) {
                    continue;
                }
                if let Some(derived) = derived_by_source.get(src) {
                    let derived_text = derived.text.clone();
                    let derived_detail = derived.detail.clone();
                    board_apply_text_edit(graph, node, &derived_text, &derived_detail);
                }
            }
        }

        // Edge removals: derived Join/Clash edges missing from the board.
        let current_id_by_source: BTreeMap<String, String> = graph
            .board_nodes
            .iter()
            .filter_map(|n| n.source_ref.clone().map(|s| (s, n.id.clone())))
            .collect();
        let derived_node_by_id: BTreeMap<String, BoardNode> = derived_graph.board_nodes.iter().map(|n| (n.id.clone(), n.clone())).collect();
        for edge in &derived_edges {
            match edge.kind {
                BoardEdgeKind::Join => {
                    let (Some(a_src), Some(b_src)) = (
                        derived_node_by_id.get(&edge.a).and_then(|n| n.source_ref.clone()),
                        derived_node_by_id.get(&edge.b).and_then(|n| n.source_ref.clone()),
                    ) else { continue };
                    let (Some(cur_a), Some(cur_b)) = (current_id_by_source.get(&a_src), current_id_by_source.get(&b_src)) else { continue };
                    let present = graph.board_edges.iter().any(|e| e.kind == BoardEdgeKind::Join && e.a == *cur_a && e.b == *cur_b);
                    if !present && let Some(mid) = b_src.strip_prefix("module:") {
                        let parent_label = derived_node_by_id.get(&edge.a).map(|n| {
                            n.source_ref
                                .as_deref()
                                .and_then(|s| s.strip_prefix("module:"))
                                .and_then(|pmid| derived_graph.modules.iter().find(|m| m.id == pmid))
                                .map(|m| m.name.clone())
                                .unwrap_or_else(|| n.text.clone())
                        });
                        if let (Some(module), Some(label)) = (graph.modules.iter_mut().find(|m| m.id == mid), parent_label) {
                            module.parent_ideas.retain(|p| slugify(p) != slugify(&label));
                        }
                    }
                }
                BoardEdgeKind::Clash => {
                    let (Some(da), Some(db)) = (derived_node_by_id.get(&edge.a), derived_node_by_id.get(&edge.b)) else { continue };
                    let (Some(a_src), Some(b_src)) = (da.source_ref.clone(), db.source_ref.clone()) else { continue };
                    let (Some(cur_a), Some(cur_b)) = (current_id_by_source.get(&a_src), current_id_by_source.get(&b_src)) else { continue };
                    let present = graph.board_edges.iter().any(|e| e.kind == BoardEdgeKind::Clash && ((e.a == *cur_a && e.b == *cur_b) || (e.a == *cur_b && e.b == *cur_a)));
                    if !present
                        && let (Some((da_dim, da_opt)), Some((db_dim, db_opt))) = (board_linked_option(&derived_graph, da), board_linked_option(&derived_graph, db))
                    {
                        if let Some(field) = &mut graph.morphology {
                            field.incompatibilities.retain(|r| r.layer == ConsistencyLayer::Normative || !((r.dim_a == da_dim && r.opt_a == da_opt && r.dim_b == db_dim && r.opt_b == db_opt) || (r.dim_a == db_dim && r.opt_a == db_opt && r.dim_b == da_dim && r.opt_b == da_opt)));
                        }
                        graph.morphology_commitments.nogoods.retain(|ng| {
                            ng.layer == ConsistencyLayer::Normative || !(ng.options.len() == 2 && ((ng.options[0].dimension == da_dim && ng.options[0].option == da_opt && ng.options[1].dimension == db_dim && ng.options[1].option == db_opt) || (ng.options[0].dimension == db_dim && ng.options[0].option == db_opt && ng.options[1].dimension == da_dim && ng.options[1].option == da_opt)))
                        });
                    }
                }
                _ => {}
            }
        }

        // Need-edge rewiring reorders the ordered-check sequence:
        // walk the board's chains (heads by original position).
        {
            let orig_index: BTreeMap<String, usize> = graph.ordered_checks.iter().enumerate().map(|(i, c)| (c.id.clone(), i)).collect();
            let mut node_to_check: BTreeMap<String, String> = BTreeMap::new();
            for n in &graph.board_nodes {
                if let Some(cid) = n.source_ref.as_deref().and_then(|s| s.strip_prefix("ordered_check:"))
                    && orig_index.contains_key(cid)
                {
                    node_to_check.insert(n.id.clone(), cid.to_string());
                }
            }
            if !node_to_check.is_empty() {
                let mut next: BTreeMap<String, Vec<String>> = BTreeMap::new();
                let mut indegree: BTreeMap<String, usize> = node_to_check.values().map(|c| (c.clone(), 0)).collect();
                for e in &graph.board_edges {
                    if e.kind != BoardEdgeKind::Need {
                        continue;
                    }
                    if let (Some(a), Some(b)) = (node_to_check.get(&e.a), node_to_check.get(&e.b)) {
                        next.entry(a.clone()).or_default().push(b.clone());
                        *indegree.entry(b.clone()).or_insert(0) += 1;
                    }
                }
                for v in next.values_mut() {
                    v.sort_by_key(|c| orig_index.get(c).copied().unwrap_or(usize::MAX));
                    v.dedup();
                }
                // Final fix 1: every Need edge disconnected — the
                // sequence no longer exists. Clear `ordered_checks`
                // and keep each sticky as a standalone warrant/spike
                // check so the graph->board sync can never resurrect
                // a Need edge between them.
                let need_edge_count: usize = next.values().map(|v| v.len()).sum();
                if need_edge_count == 0 && orig_index.len() >= 2 {
                    let ordered_node_ids: Vec<String> = graph.board_nodes.iter().filter(|n| node_to_check.contains_key(&n.id)).map(|n| n.id.clone()).collect();
                    for nid in &ordered_node_ids {
                        board_convert_node_to_warrant_check(graph, nid);
                    }
                    graph.ordered_checks.clear();
                    graph.board_synced_sources.retain(|s| !s.starts_with("ordered_check:"));
                } else {
                let mut heads: Vec<String> = indegree.iter().filter(|(_, d)| **d == 0).map(|(c, _)| c.clone()).collect();
                heads.sort_by_key(|c| orig_index.get(c).copied().unwrap_or(usize::MAX));
                let mut order: Vec<String> = Vec::new();
                let mut visited: BTreeSet<String> = BTreeSet::new();
                for head in heads {
                    let mut cur = head;
                    loop {
                        if !visited.insert(cur.clone()) {
                            break;
                        }
                        order.push(cur.clone());
                        match next.get(&cur).and_then(|v| v.iter().find(|c| !visited.contains(*c)).cloned()) {
                            Some(n) => cur = n,
                            None => break,
                        }
                    }
                }
                let mut rest: Vec<String> = orig_index.keys().filter(|c| !visited.contains(*c)).cloned().collect();
                rest.sort_by_key(|c| orig_index.get(c).copied().unwrap_or(usize::MAX));
                order.extend(rest);
                let current_order: Vec<String> = graph.ordered_checks.iter().map(|c| c.id.clone()).collect();
                if order != current_order {
                    let by_id: BTreeMap<String, OrderedCheck> = graph.ordered_checks.drain(..).map(|c| (c.id.clone(), c)).collect();
                    let mut by_id = by_id;
                    let mut reordered: Vec<OrderedCheck> = order.iter().filter_map(|id| by_id.remove(id)).collect();
                    reordered.extend(by_id.into_values());
                    graph.ordered_checks = reordered;
                }
                }
            }
        }
    }

    // Text edits on module-linked ideas rename the module + option.
    for node in &nodes {
        if node.kind != BoardNodeKind::Idea {
            continue;
        }
        if let Some(module_id) = node.source_ref.as_deref().and_then(|s| s.strip_prefix("module:")) {
            board_rename_module_idea(graph, module_id, &node.text);
        }
    }

    // Idea states (Round-2 P1-1): a non-Lead sticky clears any stale
    // lock on its linked option, so Lead -> Open/Park/Drop never snaps
    // back, and Drop -> Lead/Open/Park removes the board-drop nogood
    // (and the park marker when Open/Lead) in both directions.
    for node in &graph.board_nodes.clone() {
        if node.kind != BoardNodeKind::Idea {
            continue;
        }
        let Some((dim, opt)) = board_linked_option(graph, node) else { continue };
        // Gesture gating: only a state CHANGE since the last sync is a
        // board gesture. A stale sticky snapshot must not undo a lock
        // (or nogood) edited directly in the graph — sync_board_from_graph
        // will re-derive the sticky from the graph instead. With no
        // recorded state (fresh mint / legacy), fall back to comparing
        // against the graph-implied state.
        let gesture = match node.source_ref.as_deref().and_then(|s| graph.board_synced_states.get(s)) {
            Some(previous) => *previous != node.state,
            None => board_implied_state(graph, &dim, &opt) != node.state,
        };
        if !gesture {
            continue;
        }
        match node.state {
            BoardNodeState::Lead => {
                board_remove_origin_nogoods(graph, &dim, &opt, &[BOARD_DROP_REASON_PREFIX, BOARD_PARK_REASON_PREFIX]);
                graph.morphology_commitments.locked.insert(dim, opt);
            }
            BoardNodeState::Park => {
                board_unlock_if_linked(graph, &dim, &opt);
                board_upsert_origin_nogood(graph, &dim, &opt, ConsistencyLayer::Normative, format!("{BOARD_PARK_REASON_PREFIX}: {}", node.text.trim()));
            }
            BoardNodeState::Drop => {
                board_unlock_if_linked(graph, &dim, &opt);
                board_upsert_origin_nogood(graph, &dim, &opt, ConsistencyLayer::Empirical, format!("{BOARD_DROP_REASON_PREFIX}: {}", node.text.trim()));
            }
            BoardNodeState::Open => {
                board_unlock_if_linked(graph, &dim, &opt);
                board_remove_origin_nogoods(graph, &dim, &opt, &[BOARD_DROP_REASON_PREFIX, BOARD_PARK_REASON_PREFIX]);
            }
        }
    }

    // Join edges extend the combined module's parent lineage.
    let nodes = graph.board_nodes.clone();
    for edge in &edges {
        if edge.kind != BoardEdgeKind::Join {
            continue;
        }
        let (Some(parent), Some(combined)) = (nodes.iter().find(|n| n.id == edge.a), nodes.iter().find(|n| n.id == edge.b)) else { continue };
        let Some(module_id) = combined.source_ref.as_deref().and_then(|s| s.strip_prefix("module:")) else { continue };
        let parent_label = parent.source_ref.as_deref().and_then(|s| s.strip_prefix("module:")).and_then(|mid| graph.modules.iter().find(|m| m.id == mid)).map(|m| m.name.clone()).unwrap_or_else(|| parent.text.trim().to_string());
        if let Some(module) = graph.modules.iter_mut().find(|m| m.id == module_id)
            && !parent_label.is_empty()
            && !module.parent_ideas.contains(&parent_label)
        {
            module.parent_ideas.push(parent_label);
        }
    }
    // Restore any window label whose backing text was deleted above
    // as a non-veto scenario (never board-derived, so the deletion
    // itself stands) so diagnostics and exports always carry both
    // sides' full labels + units.
    for (link_id, source_text) in &preserved_windows {
        let Some(link) = graph.temporal_links.iter().find(|l| &l.id == link_id) else { continue };
        if crate::workspace_solver::temporal_link_source_text(graph, link).is_some() {
            continue;
        }
        if graph.scenarios.iter().any(|s| board_norm_text(&s.stimulus) == board_norm_text(source_text)) {
            continue;
        }
        let mut id = slug_truncate(source_text, 48);
        let mut suffix = 2usize;
        while graph.scenarios.iter().any(|s| s.id == id) {
            id = format!("{}-{suffix}", slug_truncate(source_text, 44));
            suffix += 1;
        }
        graph.scenarios.push(ScenarioTest {
            id,
            module_id: None,
            stimulus: source_text.clone(),
            context: "AtomicFacts constraint/veto".to_string(),
            expected_outcome: source_text.clone(),
            is_veto_invariant: false,
        });
    }

    // Record the just-applied board states so a repeated sync (e.g.
    // graph_from_value followed by post_analyze) is not mistaken for
    // a fresh gesture, while the next real gesture still registers.
    for node in &graph.board_nodes {
        if let Some(src) = &node.source_ref {
            graph.board_synced_states.insert(src.clone(), node.state);
        }
    }
}

/// Deterministically translate flat [`AtomicFacts`] into a [`GraphDiff`]
/// against `graph` (the seeded graph at Turn 0, the live graph at Turn t):
///
/// - `archetypes` -> an `archetype` dimension (option = short archetype
///   name), one Simonian module per archetype carrying the verbatim
///   string, `dim=opt` litterals found inside archetypes become extra
///   dimensions, one hypothesis per archetype, and a `$`-cost becomes an
///   option cost on the USD border when one is known.
/// - `constraints_or_vetoes` -> veto scenarios (reusing a duplicate
///   existing scenario's id so Turn-t confirmations mark it confirmed),
///   non-goals for exclusion phrasing, temporal links for lead/prep
///   windows, pairwise incompatibilities between mentioned options, and
///   argument claims in a `design_constraints` module.
/// - `caps_or_borders` -> hard/soft resource borders (reusing an existing
///   same-unit border where one exists so confirmations clear
///   provisional ceilings).
/// - `rejected_with_reason` -> `Rejected: <candidate> \u{2014} <reason>`
///   argument claims, rejection scenarios, and single/pair option
///   eliminations when the candidate names known options.
/// - `unspoken_warrants` -> Toulmin arguments (warrant = assumption,
///   undercutter = spike/verification) in `warrants_and_spikes`.
/// - `next_questions` -> candidate [`ProbeCard`]s (`llm_atomic-*` ids),
///   classified by keyword into the five typed moves.
///
/// A clear archetype choice (exactly one known archetype restated in
/// `archetypes`, against a pre-existing archetype dimension) also
/// yields a soft lock/preference for it \u{2014} without exclusions against
/// the unchosen alternatives, which stay revisitable fallbacks.
/// Explicit `CHECK_ORDER` lines and "both, in order" / "first ... then
/// ..." sequences become `ordered_checks` (wholesale set); fact text
/// rejecting provisional guessed limits becomes `borders_decline`.
pub fn facts_to_diff(facts: &AtomicFacts, graph: &ProspectGraph) -> GraphDiff {
    let mut diff = GraphDiff::default();
    let archetype_strs = clean_fact_list(&facts.archetypes);
    let constraints = clean_fact_list(&facts.constraints_or_vetoes);
    let caps = clean_fact_list(&facts.caps_or_borders);
    let rejected = clean_fact_list(&facts.rejected_with_reason);
    let warrants = clean_fact_list(&facts.unspoken_warrants);
    let questions = clean_fact_list(&facts.next_questions);
    let dimension_strs = clean_fact_list(&facts.dimensions);
    let foil_strs = clean_fact_list(&facts.foils);

    // Caps first: archetype option costs need to know the USD border.
    let mut new_borders: Vec<ResourceBorder> = Vec::new();
    for cap in &caps {
        let Some(parsed) = parse_number_unit(cap) else {
            diff.notes.push(format!("cap without a numeric value (recorded for prose only): {}", truncate(cap, 160)));
            continue;
        };
        let mut id = choose_border_id(graph, &new_borders, &parsed.unit, cap);
        // PR #12 P1-1: a cap whose metric differs from the border it would
        // land on (existing graph border or an earlier cap in this batch)
        // must never overwrite that border \u{2014} mint its own metric border.
        {
            let metric = cap_metric_slug(cap);
            let clash = new_borders.iter().find(|b| b.id == id)
                .is_some_and(|existing| cap_metric_slug(&existing.label) != metric)
                || graph.resource_borders.iter().find(|b| b.id == id)
                    .is_some_and(|existing| cap_metric_slug(&existing.label) != metric
                        && (!existing.provisional || milestone_qualifiers_disjoint(cap, &existing.label)));
            if clash {
                // Reuse a border already minted for this exact metric
                // (a restated milestone cap across turns) if one exists;
                // otherwise mint this metric's own border id.
                if let Some(existing) = new_borders.iter().chain(graph.resource_borders.iter()).find(|b| b.unit.eq_ignore_ascii_case(&parsed.unit) && cap_metric_slug(&b.label) == metric) {
                    id = existing.id.clone();
                } else {
                    let mut candidate = metric.clone();
                    let mut n = 2usize;
                    while graph.resource_borders.iter().chain(new_borders.iter()).any(|b| b.id == candidate) {
                        candidate = format!("{metric}-{n}");
                        n += 1;
                    }
                    id = candidate;
                }
            }
        }
        // PR #15: deduplicate identical caps in one batch (the same
        // $15,000 net cap stated twice must become ONE border).
        if new_borders.iter().any(|b| b.id == id && b.ceiling == parsed.value && b.unit.eq_ignore_ascii_case(&parsed.unit)) {
            continue;
        }
        let border = ResourceBorder {
            provisional: true, id: id.clone(), label: truncate(cap, 80), ceiling: parsed.value,
            unit: parsed.unit.clone(), hard_limit: is_hard_cap_text(&cap.to_ascii_lowercase()), stretch_ceiling: None,
        };
        if let Some(existing) = new_borders.iter_mut().find(|b| b.id == id) { *existing = border; } else { new_borders.push(border); }
    }
    diff.borders_add.clone_from(&new_borders);

    // Archetypes. Empty / non-alphanumeric / literal-placeholder names
    // (`::`, `null`, `true`, `{}` from small-model drift) are rejected
    // outright \u{2014} they would otherwise become junk dimension options.
    let mut parsed_arch: Vec<ParsedArchetype> = Vec::new();
    for raw in &archetype_strs {
        let (name, desc) = split_name_desc(raw);
        let name = if name.is_empty() { raw.clone() } else { name };
        if !is_valid_archetype_name(&name) { continue; }
        let option_label = archetype_option_label(&name);
        if parsed_arch.iter().any(|p| p.option_label.eq_ignore_ascii_case(&option_label)) { continue; }
        parsed_arch.push(ParsedArchetype { name: truncate(&name, 90), option_label, full: truncate(raw, 1600), desc: truncate(&desc, 800), literals: parse_dim_literals(raw) });
    }
    if !parsed_arch.is_empty() {
        diff.dimensions_add.push(MorphologicalDimension {
            id: "archetype".to_string(), label: "Archetype".to_string(),
            options: parsed_arch.iter().map(|p| p.option_label.clone()).collect(),
        });
        let mut literal_dims: Vec<(String, Vec<String>)> = Vec::new();
        for p in &parsed_arch {
            for (dim, opt) in &p.literals {
                if let Some((_, opts)) = literal_dims.iter_mut().find(|(d, _)| d == dim) {
                    if !opts.contains(opt) { opts.push(opt.clone()); }
                } else {
                    literal_dims.push((dim.clone(), vec![opt.clone()]));
                }
            }
        }
        for (dim, opts) in literal_dims {
            diff.dimensions_add.push(MorphologicalDimension { id: dim.clone(), label: dim.replace('_', " "), options: opts });
        }
        let usd_border = graph.resource_borders.iter().chain(new_borders.iter())
            .find(|b| b.unit.eq_ignore_ascii_case("USD"))
            .map(|b| b.id.clone());
        for p in &parsed_arch {
            diff.modules_add.push(Module {
                id: format!("arch-{}", slug_truncate(&p.name, 44)), name: p.name.clone(), purpose: p.full.clone(),
                aggregate_summary: if p.desc.is_empty() || p.desc == p.name { String::new() } else { p.desc.clone() },
                phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new(), parent_ideas: vec![], 
            });
            let mut plan_parts = vec![format!("archetype={}", p.option_label)];
            for (dim, opt) in &p.literals { plan_parts.push(format!("{dim}={opt}")); }
            diff.hypotheses_add.push(Hypothesis { id: format!("hyp-{}", slug_truncate(&p.name, 44)), prior: 1.0, answer_model: BTreeMap::new(), winning_plan: plan_parts.join("|") });
            if let (Some(border_id), Some(amount)) = (&usd_border, parse_dollar_amount(&p.full))
                && amount > 0.0
            {
                diff.option_costs_add.push(OptionCost {
                    dimension: "archetype".to_string(), option: p.option_label.clone(), border_id: border_id.clone(),
                    lower: ((amount * 0.7) * 10.0).round() / 10.0, upper: amount,
                });
            }
        }
    }

    // Orthogonal dimensions (Iteration 5 SBCE): DIM lines become real
    // morphological dimensions so set-based narrowing / coverage can
    // reason over genuinely independent axes instead of one archetype blob.
    let mut parsed_dims: Vec<(String, String, Vec<String>)> = Vec::new();
    for raw in &dimension_strs {
        let (name, rest) = split_name_desc(raw);
        let name = if name.is_empty() { raw.clone() } else { name };
        let mut opts: Vec<String> = Vec::new();
        for part in rest.split('|') {
            let opt = archetype_option_label(part);
            if opt != "unnamed_archetype" && !opts.iter().any(|o| o.eq_ignore_ascii_case(&opt)) { opts.push(opt); }
        }
        if opts.len() < 2 || !name.chars().any(|c| c.is_ascii_alphanumeric()) { continue; }
        let dim_id = slug_truncate(&name, 40);
        if parsed_dims.iter().any(|(id, _, _)| *id == dim_id) { continue; }
        parsed_dims.push((dim_id.clone(), truncate(&name, 80), opts.clone()));
        diff.dimensions_add.push(MorphologicalDimension { id: dim_id, label: truncate(&name, 80), options: opts });
    }

    // Candidate options for mention-matching: live graph + new archetypes.
    let mut candidates: Vec<(String, String)> = Vec::new();
    if let Some(field) = &graph.morphology {
        for d in &field.dimensions {
            for o in &d.options {
                let pair = (d.id.clone(), o.clone());
                if !candidates.contains(&pair) { candidates.push(pair); }
            }
        }
    }
    for p in &parsed_arch {
        let pair = ("archetype".to_string(), p.option_label.clone());
        if !candidates.contains(&pair) { candidates.push(pair); }
        for lit in &p.literals {
            if !candidates.contains(lit) { candidates.push(lit.clone()); }
        }
    }
    for (dim_id, _, opts) in &parsed_dims {
        for opt in opts {
            let pair = (dim_id.clone(), opt.clone());
            if !candidates.contains(&pair) { candidates.push(pair); }
        }
    }

    // PR #15 executable accounting (COST / DRAW / INCOMPAT): stated
    // estimates become solver evidence (OptionCost / module draws /
    // CrossConsistencyRule) instead of prose the solver never sees —
    // the Astra "green workspace with $0 booked" failure.
    for raw in clean_fact_list(&facts.costs) {
        match parse_cost_directive(&raw) {
            Some((dim_t, opt_t, amt)) => {
                let (dimension, option) = resolve_choice_literal(&dim_t, &opt_t, &candidates);
                let border_id = resolve_accounting_border(graph, &new_borders, &amt.unit, amt.on.as_deref());
                if let Some(existing) = diff.option_costs_add.iter_mut().find(|c| c.dimension == dimension && c.option == option && c.border_id == border_id) {
                    existing.lower = amt.lower;
                    existing.upper = amt.upper;
                } else {
                    diff.option_costs_add.push(OptionCost { dimension, option, border_id, lower: amt.lower, upper: amt.upper });
                }
            }
            None => diff.notes.push(format!("unparseable COST (recorded for prose only): {}", truncate(&raw, 160))),
        }
    }
    for raw in clean_fact_list(&facts.draws) {
        match parse_draw_directive(&raw) {
            Some((component, amt)) => {
                let border_id = resolve_accounting_border(graph, &new_borders, &amt.unit, amt.on.as_deref());
                let comp_slug = slugify(&component);
                let matched_graph = graph.modules.iter().find(|m| slugify(&m.id) == comp_slug || slugify(&m.name) == comp_slug || m.name.eq_ignore_ascii_case(&component));
                let matched_diff_idx = diff.modules_add.iter().position(|m| slugify(&m.id) == comp_slug || slugify(&m.name) == comp_slug || m.name.eq_ignore_ascii_case(&component));
                let module_id = matched_diff_idx.map(|i| diff.modules_add[i].id.clone())
                    .or_else(|| matched_graph.map(|m| m.id.clone()))
                    .unwrap_or_else(|| slug_truncate(&component, 44));
                let draw = CredalInterval::new(amt.lower, amt.upper, amt.unit.clone()).unwrap_or(CredalInterval { lower: amt.lower, median: None, upper: amt.upper, unit: amt.unit.clone(), provenance: "human_prior".to_string() });
                if let Some(idx) = matched_diff_idx {
                    diff.modules_add[idx].resource_draws.insert(border_id, draw);
                } else if let Some(existing) = matched_graph {
                    // Merge stub: empty purpose/summary so apply preserves
                    // the existing module's prose; only the draw lands.
                    diff.modules_add.push(Module {
                        id: existing.id.clone(), name: existing.name.clone(), purpose: String::new(),
                        aggregate_summary: String::new(), phase: existing.phase,
                        decisions: vec![], arguments: vec![],
                        resource_draws: BTreeMap::from([(border_id, draw)]), parent_ideas: vec![], 
                    });
                } else {
                    diff.modules_add.push(Module {
                        id: module_id, name: truncate(&component, 90), purpose: truncate(&raw, 300),
                        aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace,
                        decisions: vec![], arguments: vec![],
                        resource_draws: BTreeMap::from([(border_id, draw)]), parent_ideas: vec![], 
                    });
                }
            }
            None => diff.notes.push(format!("unparseable DRAW (recorded for prose only): {}", truncate(&raw, 160))),
        }
    }
    for raw in clean_fact_list(&facts.incompatibilities) {
        match parse_incompat_directive(&raw) {
            Some(((da_t, oa_t), (db_t, ob_t), reason)) => {
                let (dim_a, opt_a) = resolve_choice_literal(&da_t, &oa_t, &candidates);
                let (dim_b, opt_b) = resolve_choice_literal(&db_t, &ob_t, &candidates);
                let rule = CrossConsistencyRule {
                    dim_a, opt_a, dim_b, opt_b,
                    layer: ConsistencyLayer::Empirical,
                    reason: truncate(if reason.is_empty() { &raw } else { &reason }, 170),
                };
                let dup = diff.incompatibilities_add.iter().any(|r| (r.dim_a == rule.dim_a && r.opt_a == rule.opt_a && r.dim_b == rule.dim_b && r.opt_b == rule.opt_b) || (r.dim_a == rule.dim_b && r.opt_a == rule.opt_b && r.dim_b == rule.dim_a && r.opt_b == rule.opt_a));
                if !dup { diff.incompatibilities_add.push(rule); }
            }
            None => diff.notes.push(format!("unparseable INCOMPAT (recorded for prose only): {}", truncate(&raw, 160))),
        }
    }

    let mut arg_ids: BTreeSet<String> = graph.modules.iter().flat_map(|m| &m.arguments).map(|a| a.id.clone()).collect();
    let mut scenario_ids: BTreeSet<String> = graph.scenarios.iter().map(|s| s.id.clone()).collect();
    let mut stub_ids: BTreeSet<String> = BTreeSet::new();
    let push_stub = |diff: &mut GraphDiff, stub_ids: &mut BTreeSet<String>, id: &str, name: &str, purpose: &str| {
        if stub_ids.insert(id.to_string()) && !graph.modules.iter().any(|m| m.id == id) {
            diff.modules_add.push(stub_module(id, name, purpose));
        }
    };

    // Constraints / vetoes.
    for c in &constraints {
        let lower = c.to_ascii_lowercase();
        let veto = veto_like_text(&lower);
        let template = ScenarioTest {
            id: slug_truncate(c, 48), module_id: None, stimulus: truncate(c, 280), context: "AtomicFacts constraint/veto".to_string(),
            expected_outcome: truncate(c, 280), is_veto_invariant: veto,
        };
        if let Some(existing) = find_duplicate_scenario(&graph.scenarios, &template).or_else(|| diff.scenarios_add.iter().find(|s| scenarios_duplicate(s, &template))) {
            let mut sc = existing.clone();
            sc.is_veto_invariant = sc.is_veto_invariant || veto;
            if !diff.scenarios_add.iter().any(|s| s.id == sc.id) { diff.scenarios_add.push(sc); }
        } else {
            let id = unique_fact_id(&slug_truncate(c, 48), &mut scenario_ids);
            diff.scenarios_add.push(ScenarioTest {
                id, module_id: None, stimulus: truncate(c, 280), context: "AtomicFacts constraint/veto".to_string(),
                expected_outcome: if veto { format!("Veto \u{2014} must hold: {}", truncate(c, 220)) } else { truncate(c, 280) },
                is_veto_invariant: veto,
            });
        }
        let first_word = lower.split_whitespace().next().unwrap_or_default().to_string();
        if first_word == "no" || first_word == "not" || lower.contains("non-goal") || lower.contains("out of scope") {
            diff.non_goals_add.push(truncate(c, 200));
        }
        if let Some((lo, hi, unit)) = parse_temporal_window(c) {
            let kind = if ["lead", "vendor", "supplier", "external", "deliver", "fab", "wait"].iter().any(|k| lower.contains(k)) { LinkKind::Contingent } else { LinkKind::Requirement };
            // Carry the explicit duration unit through parsing: the
            // 44-char slug can truncate the unit phrase away, so suffix
            // it when the slug does not already name the unit. The full
            // unit also remains stated in the constraint text stored on
            // the graph (scenario/argument), which the solver resolves
            // explicitly (`temporal_link_unit`).
            let base_id = slug_truncate(c, 44);
            let id = if unit.is_empty() || base_id.split('_').any(|t| t == unit) {
                base_id
            } else {
                format!("{base_id}__{unit}")
            };
            diff.temporal_links_add.push(TemporalLink {
                id, source_event: "start".to_string(),
                target_event: compact_event_name(c), lower: lo, upper: hi, kind,
            });
        }
        push_stub(&mut diff, &mut stub_ids, "design_constraints", "Design Constraints", "Constraints and vetoes stated during elicitation.");
        let arg_id = unique_fact_id(&slug_truncate(c, 48), &mut arg_ids);
        // Iteration 6 (Opus PR #12 P2-2): a user-stated veto's own reason
        // ("No X because Y") is the veto itself, NEVER a Toulmin warrant.
        // Auto-extracting it minted tautological warrants ("Warrant for No
        // X because Y: Y") that polluted warrant slots and starved real
        // unspoken bridge assumptions. Constraint arguments carry no
        // warrant; only explicit WARRANT lines (filtered below) do.
        diff.arguments_add.push(ArgumentAddition {
            module_id: "design_constraints".to_string(),
            argument: ArgumentNode {
                id: arg_id, claim: truncate(c, 260), grounds: vec![],
                warrant: String::new(), rebutters: vec![], undercutters: vec![], supports: vec![],
            },
        });
        let mentioned = mentioned_options(c, &candidates);
        if mentioned.len() >= 2 {
            let second = mentioned.iter().skip(1).find(|(d, _)| *d != mentioned[0].0);
            if let Some((dim_b, opt_b)) = second {
                diff.incompatibilities_add.push(CrossConsistencyRule {
                    dim_a: mentioned[0].0.clone(), opt_a: mentioned[0].1.clone(), dim_b: dim_b.clone(), opt_b: opt_b.clone(),
                    layer: if ["budget", "cost", "time", "squeeze", "environment", "allergy"].iter().any(|k| lower.contains(k)) { ConsistencyLayer::Empirical } else { ConsistencyLayer::Logical },
                    reason: truncate(c, 150),
                });
            } else if veto && ["cannot both", "incompatible", "either"].iter().any(|k| lower.contains(k)) {
                diff.nogoods_add.push(NaryIncompatibility {
                    options: vec![ChoiceRef { dimension: mentioned[0].0.clone(), option: mentioned[0].1.clone() }, ChoiceRef { dimension: mentioned[1].0.clone(), option: mentioned[1].1.clone() }],
                    layer: ConsistencyLayer::Empirical, reason: truncate(c, 150),
                });
            }
        }
    }

    // Rejected candidates with reasons.
    for r in &rejected {
        let (name, reason) = split_name_desc(r);
        let name = if name.is_empty() { r.clone() } else { name };
        let reason_full = if reason.is_empty() { r.clone() } else { reason };
        push_stub(&mut diff, &mut stub_ids, "rejected_options", "Rejected Options", "Candidates explicitly ruled out during elicitation, with reasons.");
        let arg_id = unique_fact_id(&format!("rej-{}", slug_truncate(&name, 42)), &mut arg_ids);
        diff.arguments_add.push(ArgumentAddition {
            module_id: "rejected_options".to_string(),
            argument: ArgumentNode {
                id: arg_id, claim: truncate(&format!("Rejected: {name} \u{2014} {reason_full}"), 280),
                grounds: vec![truncate(&reason_full, 220)], warrant: String::new(), rebutters: vec![], undercutters: vec![], supports: vec![],
            },
        });
        let scen_id = unique_fact_id(&format!("rejected-{}", slug_truncate(&name, 40)), &mut scenario_ids);
        diff.scenarios_add.push(ScenarioTest {
            id: scen_id, module_id: Some("rejected_options".to_string()), stimulus: truncate(&name, 200),
            context: "Explicitly rejected candidate".to_string(), expected_outcome: truncate(&format!("Do not use: {reason_full}"), 280),
            // A rejection is already decided \u{2014} never a Tier-0 veto probe.
            is_veto_invariant: false,
        });
        // P0 (PR #9 red-team): match ONLY the rejected-option side before
        // '::', never the reason text \u{2014} reasons routinely name the CHOSEN
        // option (\u201cuser chose Alpha LoRa instead\u201d), and matching the full
        // string emitted a singleton nogood eliminating the chosen option.
        let mentioned = mentioned_options(&name, &candidates);
        if mentioned.len() == 1 {
            diff.nogoods_add.push(NaryIncompatibility {
                options: vec![ChoiceRef { dimension: mentioned[0].0.clone(), option: mentioned[0].1.clone() }],
                layer: ConsistencyLayer::Empirical, reason: truncate(r, 170),
            });
        } else if mentioned.len() >= 2 {
            match mentioned.iter().skip(1).find(|(d, _)| *d != mentioned[0].0) {
                Some((dim_b, opt_b)) => diff.incompatibilities_add.push(CrossConsistencyRule {
                    dim_a: mentioned[0].0.clone(), opt_a: mentioned[0].1.clone(), dim_b: dim_b.clone(), opt_b: opt_b.clone(),
                    layer: ConsistencyLayer::Empirical, reason: truncate(r, 150),
                }),
                None => diff.nogoods_add.push(NaryIncompatibility {
                    options: vec![ChoiceRef { dimension: mentioned[0].0.clone(), option: mentioned[0].1.clone() }, ChoiceRef { dimension: mentioned[1].0.clone(), option: mentioned[1].1.clone() }],
                    layer: ConsistencyLayer::Empirical, reason: truncate(r, 150),
                }),
            }
        }
    }

    // Tempting foils (Iteration 5): seductive candidates killed by exact
    // coupled constraints. Recorded as Foil claims (Conflict Ledger keeps
    // them visible with their killing rule); a foil naming a known option
    // eliminates it exactly like an explicit rejection.
    for f in &foil_strs {
        let (name, reason) = split_name_desc(f);
        let name = if name.is_empty() { f.clone() } else { name };
        let reason_full = if reason.is_empty() { f.clone() } else { reason };
        push_stub(&mut diff, &mut stub_ids, "rejected_options", "Rejected Options", "Candidates explicitly ruled out during elicitation, with reasons.");
        let arg_id = unique_fact_id(&format!("foil-{}", slug_truncate(&name, 42)), &mut arg_ids);
        diff.arguments_add.push(ArgumentAddition {
            module_id: "rejected_options".to_string(),
            argument: ArgumentNode {
                id: arg_id, claim: truncate(&format!("Foil: {name} \u{2014} {reason_full}"), 280),
                grounds: vec![truncate(&reason_full, 220)], warrant: String::new(), rebutters: vec![], undercutters: vec![], supports: vec![],
            },
        });
        let scen_id = unique_fact_id(&format!("foil-{}", slug_truncate(&name, 40)), &mut scenario_ids);
        diff.scenarios_add.push(ScenarioTest {
            id: scen_id, module_id: Some("rejected_options".to_string()), stimulus: truncate(&name, 200),
            context: "Explicitly rejected candidate".to_string(), expected_outcome: truncate(&format!("Do not use: {reason_full}"), 280),
            is_veto_invariant: false,
        });
        let mentioned = mentioned_options(&name, &candidates);
        if mentioned.len() == 1 {
            diff.nogoods_add.push(NaryIncompatibility {
                options: vec![ChoiceRef { dimension: mentioned[0].0.clone(), option: mentioned[0].1.clone() }],
                layer: ConsistencyLayer::Empirical, reason: truncate(f, 170),
            });
        } else if mentioned.len() >= 2 {
            match mentioned.iter().skip(1).find(|(d, _)| *d != mentioned[0].0) {
                Some((dim_b, opt_b)) => diff.incompatibilities_add.push(CrossConsistencyRule {
                    dim_a: mentioned[0].0.clone(), opt_a: mentioned[0].1.clone(), dim_b: dim_b.clone(), opt_b: opt_b.clone(),
                    layer: ConsistencyLayer::Empirical, reason: truncate(f, 150),
                }),
                None => diff.nogoods_add.push(NaryIncompatibility {
                    options: vec![ChoiceRef { dimension: mentioned[0].0.clone(), option: mentioned[0].1.clone() }, ChoiceRef { dimension: mentioned[1].0.clone(), option: mentioned[1].1.clone() }],
                    layer: ConsistencyLayer::Empirical, reason: truncate(f, 170),
                }),
            }
        }
    }

    // Unspoken warrants + spikes. Iteration 6: tautological warrants
    // (assumption merely restates the claim / a stated veto reason) are
    // dropped so real unspoken bridge assumptions are not starved.
    for w in &warrants {
        if is_tautological_warrant(w) { continue; }
        push_stub(&mut diff, &mut stub_ids, "warrants_and_spikes", "Warrants & Spikes", "Unspoken bridge assumptions and the spikes that verify them.");
        let mut spike: Option<String> = None;
        let mut claim_part = w.clone();
        for part in w.split(';') {
            let p = part.trim();
            let pl = p.to_ascii_lowercase();
            if let Some(rest) = pl.strip_prefix("spike:").or_else(|| pl.strip_prefix("verify:")).or_else(|| pl.strip_prefix("mitigation:")) {
                let _ = rest;
                spike = Some(p.to_string());
                claim_part = w.split(';').next().unwrap_or(w).trim().to_string();
                break;
            }
        }
        let arg_id = unique_fact_id(&slug_truncate(&claim_part, 48), &mut arg_ids);
        let undercutter = spike.unwrap_or_else(|| format!("Quick check before locking \u{2014} {}", truncate(w, 180)));
        diff.arguments_add.push(ArgumentAddition {
            module_id: "warrants_and_spikes".to_string(),
            argument: ArgumentNode {
                id: arg_id, claim: truncate(&claim_part, 600), grounds: vec![], warrant: truncate(w, 1200),
                rebutters: vec![], undercutters: vec![undercutter], supports: vec![],
            },
        });
    }

    // Archetype lock inference (pre-existing archetype dimension only).
    if let Some(field) = &graph.morphology
        && let Some(arch_dim) = field.dimensions.iter().find(|d| d.id == "archetype")
    {
        let chosen: Vec<String> = arch_dim.options.iter()
            .filter(|o| parsed_arch.iter().any(|p| p.option_label == **o) || archetype_strs.iter().any(|s| option_mentioned_in(s, o)))
            .cloned().collect();
        // Match only the rejected candidate NAME (before "::"), never the
        // reason \u{2014} reasons routinely name the chosen archetype
        // (\u201cuser chose X instead\u201d), which would self-veto the lock.
        let rejected_opts: Vec<String> = arch_dim.options.iter()
            .filter(|o| rejected.iter().any(|r| option_mentioned_in(&split_name_desc(r).0, o)))
            .cloned().collect();
        // Task-1 soft preference: restating exactly one known archetype
        // (with at least one alternative on the board) records a soft
        // lock/preference for it — with or without a companion rejection.
        // Merely preferring an idea never emits Empirical exclusions
        // against the unchosen alternatives; they stay revisitable.
        // (Explicit REJECT lines for constraint failures still eliminate
        // in the rejected loop above — that is a stated ruling-out, not
        // a preference.)
        if chosen.len() == 1 && arch_dim.options.len() >= 2 && !rejected_opts.contains(&chosen[0]) {
            diff.locked_add.insert("archetype".to_string(), chosen[0].clone());
        }
    }

    // Task-1 declined provisional limits stated inside the facts
    // (constraints/rejections rejecting a guessed number): record the
    // decline so application removes the border and blocks provisional
    // re-insertion (the raw-answer path in `apply_turn` does the same
    // for direct user phrasing).
    for text in constraints.iter().chain(rejected.iter()).chain(archetype_strs.iter()) {
        for id in declined_border_ids_in_text(graph, text) {
            if !diff.borders_decline.contains(&id) {
                diff.borders_decline.push(id);
            }
        }
    }

    // Task-1 ordered checks: explicit CHECK_ORDER lines win; otherwise
    // detect "both, in order" / "first ... then ..." sequences across
    // known check/control options in any fact string. Either way the
    // sequence replaces `ordered_checks` wholesale and neither step is
    // crossed out by a lock/nogood/incompatibility from this batch.
    {
        let explicit: Vec<OrderedCheck> = clean_fact_list(&facts.ordered_checks)
            .iter()
            .flat_map(|line| parse_ordered_check_steps(line, &candidates))
            .collect::<Vec<_>>()
            .into_iter()
            .fold(Vec::new(), |mut acc: Vec<OrderedCheck>, c| {
                if !acc.iter().any(|x| x.id == c.id && x.label.eq_ignore_ascii_case(&c.label)) {
                    acc.push(c);
                }
                acc
            });
        let sequence: Vec<OrderedCheck> = if !explicit.is_empty() {
            explicit
        } else {
            let mut detected: Vec<OrderedCheck> = Vec::new();
            for text in archetype_strs.iter().chain(constraints.iter()).chain(rejected.iter()).chain(foil_strs.iter()) {
                let seq = detect_ordered_checks_from_text(text, &candidates, None, &graph.morphology_commitments.locked);
                if seq.len() >= 2 {
                    detected = seq;
                    break;
                }
            }
            detected
        };
        if !sequence.is_empty() {
            filter_diff_for_ordered_checks(&mut diff, &sequence);
            diff.ordered_checks_set = Some(sequence);
        }
    }

    // Next questions -> candidate probes.
    let arch_labels: Vec<String> = parsed_arch.iter().map(|p| p.option_label.clone()).collect();
    for (idx, q) in questions.iter().enumerate() {
        diff.probes.push(atomic_question_probe(q, idx, graph, &new_borders, &arch_labels, &candidates));
    }
    diff
}

fn compact_event_name(text: &str) -> String {
    let words: Vec<String> = significant_fact_tokens(text).into_iter().take(3).collect();
    if words.is_empty() { "finish".to_string() } else { words.join("_") }
}

/// Iteration 6: true when a WARRANT line merely restates its own claim
/// (the assumed proposition is already contained in the claim text, e.g.
/// the claim repeats the reason and the assumption copies that reason
/// back). Such tautologies carry no bridge-assumption information and are
/// dropped in [`facts_to_diff`] so genuine unspoken warrants keep their
/// slots. Domain-general token containment only.
fn is_tautological_warrant(text: &str) -> bool {
    let (claim_part, rest) = match text.split_once("::") {
        Some((c, r)) => (c, r),
        None => return false,
    };
    let assumption = rest.split(';').next().unwrap_or(rest).trim();
    let assumption = assumption.strip_prefix("assumes ").unwrap_or(assumption).trim();
    let claim_tokens = fact_token_set(claim_part);
    let assumption_tokens = fact_token_set(assumption);
    if assumption_tokens.len() < 2 || claim_tokens.is_empty() { return false; }
    let covered = assumption_tokens.iter().filter(|t| claim_tokens.contains(*t)).count();
    covered as f64 / assumption_tokens.len() as f64 >= 0.8
}

fn with_natural(mut probe: ProbeCard, natural: impl Into<String>) -> ProbeCard {
    let text = natural.into();
    if !text.trim().is_empty() { probe.natural_question = Some(text); }
    probe
}

fn atomic_question_probe(question: &str, idx: usize, graph: &ProspectGraph, new_borders: &[ResourceBorder], arch_labels: &[String], candidates: &[(String, String)]) -> ProbeCard {
    let lower = question.to_ascii_lowercase();
    let kind = if ["assum", "warrant", "must be true", "unspoken", "believe", "hidden"].iter().any(|k| lower.contains(k)) {
        ElicitationMoveKind::HiddenWarrant
    } else if ["conflict", "bend", "relax"].iter().any(|k| lower.contains(k)) {
        ElicitationMoveKind::TensionCloud
    } else if ["budget", "cost", "ceiling", "deadline", "timeline", "schedule", "$", "cap"].iter().any(|k| lower.contains(k)) && ["keep", "raise", "which", "move", "confirm"].iter().any(|k| lower.contains(k)) {
        ElicitationMoveKind::ExpandedTradeoff
    } else if ["what if", "boundary", "worst", "happens", "expires", "times out", "breaks"].iter().any(|k| lower.contains(k)) || lower.starts_with("if ") || lower.contains(" when ") {
        ElicitationMoveKind::BoundaryScenario
    } else if ["which", "choose", "prefer", "pick", "between"].iter().any(|k| lower.contains(k)) {
        ElicitationMoveKind::SpaceSplitter
    } else if ["versus", " vs", "tradeoff", "trade-off", "either or"].iter().any(|k| lower.contains(k)) {
        ElicitationMoveKind::ExpandedTradeoff
    } else {
        ElicitationMoveKind::HiddenWarrant
    };
    let mut target_ids: Vec<String> = Vec::new();
    for b in graph.resource_borders.iter().chain(new_borders.iter()) {
        if (lower.contains(&b.id.to_ascii_lowercase()) || b.label.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 4).filter(|w| lower.contains(w)).count() >= 2)
            && !target_ids.contains(&b.id)
        {
            target_ids.push(b.id.clone());
        }
    }
    for sc in &graph.scenarios {
        if lower.contains(&sc.id.to_ascii_lowercase()) && !target_ids.contains(&sc.id) { target_ids.push(sc.id.clone()); }
    }
    let mentioned_labels = mentioned_options(question, candidates);
    let (a_label, b_label): (String, String) = match kind {
        ElicitationMoveKind::SpaceSplitter => {
            let mentioned_opts: Vec<String> = mentioned_labels.iter().map(|(_, o)| o.clone()).collect();
            let a = mentioned_opts.first().cloned().or_else(|| arch_labels.first().cloned()).unwrap_or_else(|| "Option described first in the question".to_string());
            let b = mentioned_opts.get(1).cloned().or_else(|| arch_labels.get(1).cloned()).unwrap_or_else(|| "Option described second in the question".to_string());
            (a, b)
        }
        ElicitationMoveKind::HiddenWarrant => ("Warrant holds; proceed on this claim".to_string(), "Warrant fails; add a quick test or fallback".to_string()),
        ElicitationMoveKind::TensionCloud => ("Relax the first-named assumption in the question".to_string(), "Relax the alternative (budget, schedule, or scope)".to_string()),
        ElicitationMoveKind::ExpandedTradeoff => ("Keep the current cap / first option".to_string(), "Move the cap / pick the alternative".to_string()),
        ElicitationMoveKind::BoundaryScenario => ("Must hold (veto invariant); redesign around it".to_string(), "Depends on context (name the context)".to_string()),
    };
    let target_dimension = if kind == ElicitationMoveKind::SpaceSplitter
        && (graph.morphology.as_ref().is_some_and(|f| f.dimensions.iter().any(|d| d.id == "archetype")) || !arch_labels.is_empty())
    {
        Some("archetype".to_string())
    } else { None };
    let mut probe = base_probe(
        format!("llm_atomic-{}-{}", idx + 1, slug_truncate(question, 52)), kind,
        truncate(question, 340), "LLM-proposed next question from AtomicFacts (scored against solver diagnostics at selection time).".to_string(),
        &a_label, &b_label, target_ids, target_dimension, 1.0, vec![], BTreeMap::new(),
    );
    probe.sanitize();
    // LLM-authored ASK lines are already natural conversational prose:
    // surface them verbatim to the human, never wrapped in probe boilerplate.
    with_natural(probe, truncate(question, 340))
}

/// Distinct archetype labels ever surfaced in this session: the
/// `archetype` morphology dimension options union the per-archetype
/// (`arch-*`) modules. Locking/eliminating an option never removes it
/// from either record, so breadth here only grows (Iteration 4
/// archetype-preservation invariant).
pub fn explored_archetypes(state: &ElicitationSessionState) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let add = |label: &str, out: &mut Vec<String>, seen: &mut BTreeSet<String>| {
        let label = label.trim();
        let key = slugify(label);
        if !label.is_empty() && key != "item" && seen.insert(key) {
            out.push(label.to_string());
        }
    };
    if let Some(field) = &state.graph.morphology
        && let Some(dim) = field.dimensions.iter().find(|d| d.id == "archetype")
    {
        for opt in &dim.options { add(opt, &mut out, &mut seen); }
    }
    for module in state.graph.modules.iter().filter(|m| m.id.starts_with("arch-")) {
        add(&module.name, &mut out, &mut seen);
    }
    out
}

/// Some(reason) when the archetype-count coverage gate fails. The gate
/// applies only to sessions that ever had an archetype dimension or
/// per-archetype modules; legacy/manual graphs without either are exempt.
/// Passes with >= 3 distinct archetypes, or an explicit archetype lock
/// after at least one alternative was on the table (>= 2 explored).
/// Liveness (PR #11 P2-1): once the coverage probe itself
/// (`space_splitter-coverage-archetypes`, or an emergency
/// `hidden_warrant-coverage-gate-*` probe) has been asked, the block
/// clears — a legitimately 2-option problem whose user confirmed no
/// third archetype must be able to stop instead of looping to the
/// external turn cap.
fn archetype_coverage_block(state: &ElicitationSessionState) -> Option<String> {
    let applicable = state.graph.morphology.as_ref().is_some_and(|f| f.dimensions.iter().any(|d| d.id == "archetype"))
        || state.graph.modules.iter().any(|m| m.id.starts_with("arch-"));
    if !applicable { return None; }
    if already_asked(state, "space_splitter-coverage-archetypes")
        || already_asked(state, "hidden_warrant-coverage-gate")
    {
        return None;
    }
    let explored = explored_archetypes(state);
    if explored.len() >= 3 { return None; }
    let locked_after_alternatives = state.graph.morphology_commitments.locked.contains_key("archetype") && explored.len() >= 2;
    if locked_after_alternatives { return None; }
    Some(format!(
        "only {} distinct options explored [{}]; need at least 3 (or an explicit lock after seeing alternatives)",
        explored.len(), explored.join(", ")
    ))
}

/// User-answer turns completed (the Turn-0 enumeration answer is empty
/// and never counts). Coverage requires at least 3 unless every border,
/// veto and crux is explicitly addressed (see [`coverage_block_reason`]).
fn completed_user_turns(state: &ElicitationSessionState) -> usize {
    state.turn_history.iter().filter(|t| !t.user_answer.trim().is_empty()).count()
}

fn checklist_probe_id(item: &str) -> String {
    format!("hidden_warrant-checklist-{}", slug_truncate(item, 48))
}

/// Checklist items surfaced in prompts/brief: the pack checklist when the
/// session pack carries one, else the general fallback.
fn surfacing_checklist_items(state: &ElicitationSessionState) -> Vec<String> {
    effective_crux_checklist(state.domain_pack.as_ref())
}

/// Checklist items that *gate* stopping: a pack's own checklist, or (for
/// pack-less sessions that actually enumerated archetypes) the general
/// fallback. Pack-less legacy/manual states stay exempt so converged
/// unit fixtures with no domain pack can still stop.
fn gated_checklist_items(state: &ElicitationSessionState) -> Vec<String> {
    match &state.domain_pack {
        Some(pack) => pack.crux_checklist.clone(),
        None if !explored_archetypes(state).is_empty() => effective_crux_checklist(None),
        None => Vec::new(),
    }
}

fn checklist_haystack_tokens(state: &ElicitationSessionState) -> Vec<String> {
    let graph = &state.graph;
    let mut texts: Vec<String> = vec![state.goal.clone(), graph.vision_statement.clone()];
    texts.extend(graph.non_goals.iter().cloned());
    // PR #11 P2-2: provisional/default pack-seeded borders (zero user
    // facts behind them) must NOT count toward addressing a checklist
    // item — only confirmed (non-provisional) borders do. Turn-t
    // user-stated caps clear `provisional` on application, so they count.
    texts.extend(graph.resource_borders.iter().filter(|b| border_effectively_confirmed(state, b)).map(|b| format!("{} {}", b.id, b.label)));
    texts.extend(graph.scenarios.iter().map(|s| format!("{} {} {}", s.context, s.stimulus, s.expected_outcome)));
    texts.extend(graph.modules.iter().flat_map(|m| {
        let mut parts = vec![format!("{} {}", m.name, m.purpose)];
        parts.extend(m.decisions.iter().map(|d| d.title.clone()));
        parts.extend(m.arguments.iter().flat_map(|a| {
            let mut p = vec![a.claim.clone(), a.warrant.clone()];
            p.extend(a.grounds.iter().cloned());
            p.extend(a.undercutters.iter().cloned());
            p.extend(a.rebutters.iter().cloned());
            p
        }));
        parts
    }));
    texts.extend(graph.temporal_links.iter().map(|l| format!("{} {} {}", l.id, l.source_event, l.target_event)));
    texts.extend(state.turn_history.iter().map(|t| t.user_answer.clone()));
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out: Vec<String> = Vec::new();
    for text in &texts {
        for token in significant_fact_tokens(text) {
            if seen.insert(token.clone()) { out.push(token); }
        }
    }
    out
}

fn checklist_item_addressed(item: &str, haystack: &[String]) -> bool {
    let mut item_tokens: Vec<String> = Vec::new();
    for token in significant_fact_tokens(item) {
        if !item_tokens.contains(&token) { item_tokens.push(token); }
    }
    if item_tokens.is_empty() { return true; }
    let hits = item_tokens.iter().filter(|token| {
        haystack.iter().any(|hay| hay == *token || (token.len() >= 4 && hay.len() >= 4 && (hay.contains(token.as_str()) || token.contains(hay.as_str()))))
    }).count();
    hits >= 2 || (item_tokens.len() <= 3 && hits >= 1) || hits * 2 >= item_tokens.len()
}

/// Items neither addressed in the graph/transcript nor already probed.
fn unaddressed_checklist_items(state: &ElicitationSessionState, items: &[String]) -> Vec<String> {
    let haystack = checklist_haystack_tokens(state);
    items.iter()
        .filter(|item| !checklist_item_addressed(item, &haystack) && !already_asked(state, &checklist_probe_id(item)))
        .cloned()
        .collect()
}

fn gated_unaddressed_checklist_items(state: &ElicitationSessionState) -> Vec<String> {
    unaddressed_checklist_items(state, &gated_checklist_items(state))
}

/// Coverage gate (Iteration 4): `Some(reason)` while EIG/behavioural
/// stopping must NOT halt on an impoverished graph — line-5 cruxes or
/// provisional borders unaddressed, fewer than 3 archetypes explored
/// (without an explicit lock after alternatives), fewer than 3 user
/// turns completed without every border/veto/crux explicitly addressed,
/// or a gated domain checklist item still unaddressed.
pub fn coverage_block_reason(state: &ElicitationSessionState, diag: &WorkspaceDiagnostics) -> Option<String> {
    let unprobed = has_unprobed_cruxes(state, diag);
    let mut parts: Vec<String> = Vec::new();
    if unprobed {
        parts.push("Solver Brief line-5 unprobed cruxes or provisional borders remain unaddressed".to_string());
    }
    if let Some(block) = archetype_coverage_block(state) {
        parts.push(block);
    }
    let completed = completed_user_turns(state);
    if completed < 3 && unprobed {
        parts.push(format!("only {completed} of at least 3 turns completed, and borders/vetoes/cruxes are not all explicitly confirmed"));
    }
    if let Some(item) = gated_unaddressed_checklist_items(state).first() {
        parts.push(format!("domain checklist item unaddressed: {}", truncate(item, 140)));
    }
    if parts.is_empty() { None } else { Some(parts.join("; ")) }
}

/// Crisp five-line solver diagnostic brief for prompts and finalize
/// synthesis: line 1 conflicts, line 2 borders, line 3 STNU, line 4
/// warrants/arguments, line 5 unprobed cruxes. Exactly five lines.
pub fn build_solver_brief(state: &ElicitationSessionState, diag: &WorkspaceDiagnostics) -> String {
    let graph = &state.graph;
    let line1 = if diag.conflicts.is_empty() {
        format!("Conflicts: none (feasible={})", diag.feasible)
    } else {
        let members: Vec<String> = diag.conflicts[0].members.iter().map(|m| m.label.clone()).collect();
        let drop: Vec<String> = diag.preferred_relaxation.iter().map(|m| m.label.clone()).collect();
        format!("Conflicts: QuickXplain [{}] cross_domain={} \u{2014} preferred relaxation drops [{}]", members.join(" + "), diag.conflicts[0].cross_domain, drop.join(", "))
    };
    let line2 = {
        let at_risk: Vec<&BorderStatus> = diag.resource_borders.iter().filter(|b| b.state != BorderState::Within).collect();
        let provisional: Vec<String> = graph.resource_borders.iter().filter(|b| !border_effectively_confirmed(state, b)).map(|b| b.id.clone()).collect();
        // PR #15: a border with $0 booked is UNACCOUNTED, never a
        // reassuring "within" — name it on line 2 so the LLM asks for
        // the missing draws instead of reporting headroom on air.
        let unaccounted: Vec<String> = diag.resource_borders.iter().filter(|b| b.unaccounted).map(|b| b.id.clone()).collect();
        let mut s = if at_risk.is_empty() && unaccounted.is_empty() {
            "Borders: all within ceilings".to_string()
        } else {
            let mut parts: Vec<String> = at_risk.iter().map(|b| format!("{} {:?}: fixed {:.2} + option {:.2} = total {:.2} vs ceiling {:.2} {} (slack {:.2}; min_upper={})", b.label, b.state, b.fixed_draw, b.option_draw, b.total_draw, b.ceiling, b.unit, b.slack, fmt_opt_f64_ctx(b.min_feasible_upper.or(b.upper_at_min)))).collect();
            if parts.is_empty() { parts.push("all accounted borders within ceilings".to_string()); }
            format!("Borders: {}", parts.join("; "))
        };
        if !unaccounted.is_empty() { s.push_str(&format!("; UNACCOUNTED (0 booked fixed+option draws, cap unverifiable): [{}] \u{2014} ask for the missing COST/DRAW estimates", unaccounted.join(", "))); }
        if !provisional.is_empty() { s.push_str(&format!("; provisional unconfirmed: [{}]", provisional.join(", "))); }
        // Iteration 5 subsystem pre-mortem: do the sub-components actually
        // fit inside the user's total ceiling? Sum module draws per border
        // (upper envelope) against each ceiling — hidden component blowups
        // surface here before a probe asks about them generically.
        let mut rollup: Vec<String> = Vec::new();
        for b in &graph.resource_borders {
            let mut upper_sum = 0.0f64;
            let mut draws = 0usize;
            for m in &graph.modules {
                if let Some(draw) = m.resource_draws.get(&b.id) { upper_sum += draw.upper; draws += 1; }
            }
            if draws > 0 && rollup.len() < 2 {
                rollup.push(format!("{} component-upper sum {:.2} {} vs ceiling {:.2} (headroom {:.2})", b.label, upper_sum, b.unit, b.ceiling, b.ceiling - upper_sum));
            }
        }
        if !rollup.is_empty() { s.push_str(&format!("; subsystem rollup: [{}]", rollup.join("; "))); }
        s
    };
    let line3 = match &diag.temporal {
        None => "STNU: no temporal network".to_string(),
        Some(t) => {
            let mut parts = vec![format!("dynamically_controllable={}", t.dynamically_controllable)];
            if !t.squeezed_contingencies.is_empty() {
                parts.push(format!("squeezed [{}]", t.squeezed_contingencies.iter().map(|s| format!("{} declared [{:.1},{:.1}] allowed [{:.1},{:.1}]", s.link_id, s.declared.0, s.declared.1, s.allowed.0, s.allowed.1)).collect::<Vec<_>>().join(", ")));
            }
            if !t.wait_rules.is_empty() {
                parts.push(format!("WAIT gates at [{}]", t.wait_rules.iter().map(|w| w.event.clone()).collect::<Vec<_>>().join(", ")));
            }
            if let Some(r) = &t.violation_reason { parts.push(truncate(r, 160)); }
            format!("STNU: {}", parts.join("; "))
        }
    };
    let line4 = {
        let challenged = diag.arguments.iter().find(|a| !a.open_challenges.is_empty() || !a.defeaters.is_empty() || a.label != crate::solvers::constraint_store::ArgumentLabel::In);
        match challenged {
            Some(a) => {
                let challenge = if !a.open_challenges.is_empty() { a.open_challenges[0].clone() } else if !a.defeaters.is_empty() { format!("defeated by {}", a.defeaters.join(", ")) } else { format!("label {:?}", a.label) };
                format!("Warrants/arguments: '{}' \u{2014} {}: {}", truncate(&a.claim, 120), a.id, truncate(&challenge, 180))
            }
            None => {
                match graph.modules.iter().flat_map(|m| &m.arguments).find(|a| !a.warrant.trim().is_empty()) {
                    Some(a) => format!("Warrants/arguments: warrant for '{}': {}", truncate(&a.claim, 120), truncate(&a.warrant, 180)),
                    None => "Warrants/arguments: no open challenges".to_string(),
                }
            }
        }
    };
    let line5 = {
        let mut unprobed: Vec<String> = Vec::new();
        if let Some(m) = &diag.morphology {
            for (dim, brave) in &m.brave {
                // Probing follows the normatively-preferred set (P1-3);
                // feasibility (brave) itself is unchanged.
                let preferred = preferred_brave_options(graph, dim, brave);
                if preferred.len() > 1 && !graph.morphology_commitments.locked.contains_key(dim) && !splitter_asked(state, dim, &preferred) {
                    unprobed.push(format!("dim {dim} [{}]", preferred.join(", ")));
                }
            }
        }
        for b in &graph.resource_borders {
            if !border_effectively_confirmed(state, b) && !already_asked(state, &format!("expanded_tradeoff-{}", slugify(&b.id))) {
                unprobed.push(format!("cap {} unconfirmed", b.id));
            }
        }
        for sc in &graph.scenarios {
            if sc.is_veto_invariant && !scenario_effectively_confirmed(state, sc) && !already_asked(state, &format!("boundary_scenario-{}", slugify(&sc.id))) {
                unprobed.push(format!("veto scenario {}", sc.id));
            }
        }
        // Iteration 4 coverage: archetype-count deficit and the first
        // unaddressed domain checklist item surface on line 5 so tiny
        // models confirm/probe them instead of inventing off-target cruxes.
        if let Some(block) = archetype_coverage_block(state) {
            unprobed.push(format!("option coverage: {}", truncate(&block, 160)));
        }
        let surfacing = surfacing_checklist_items(state);
        if let Some(first) = unaddressed_checklist_items(state, &surfacing).first() {
            unprobed.push(format!("checklist: {}", truncate(first, 170)));
        }
        if unprobed.is_empty() { "Unprobed: no known cruxes remain".to_string() } else { format!("Unprobed: {}", truncate(&unprobed.join("; "), 520)) }
    };
    [line1, line2, line3, line4, line5].join("\n")
}

fn fmt_opt_f64_ctx(v: Option<f64>) -> String { v.map_or_else(|| "n/a".to_string(), |x| format!("{x:.2}")) }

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

/// PR #15: one scoped-guest proposal queued for the facilitator.
/// Guests (`grill-us`/`soka`) submit these over the server; they NEVER
/// mutate host state directly — the host accepts/rejects each one in
/// Studio (1-click), and only acceptance applies it to the graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuestProposal {
    pub id: String,
    #[serde(default)]
    pub probe_id: Option<String>,
    #[serde(default)]
    pub decision_id: Option<String>,
    /// Free-text proposed answer (the guest's own words).
    #[serde(default)]
    pub answer: String,
    /// Optional structured choice key (`prefer_a`, `dim=opt`, ...).
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub proposer: Option<String>,
    /// `pending` | `accepted` | `rejected`.
    #[serde(default = "default_proposal_status")]
    pub status: String,
    /// Session revision at submission time (informational).
    #[serde(default)]
    pub submitted_at_revision: u64,
}

fn default_proposal_status() -> String { "pending".to_string() }

/// Full headless elicitation session: graph + hypothesis particle set +
/// turn history + latest solver diagnostics. Serialises to a single
/// `state.json` the CLI (`session init|step|finalize`) round-trips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElicitationSessionState {
    pub graph: ProspectGraph,
    /// Versioned decisions live inside the existing session envelope.
    #[serde(default, skip_serializing_if = "crate::decisions::History::is_empty")]
    pub decisions: crate::decisions::History,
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
    /// Native OpenAI tool calling requested (`--tool-calling`); persisted
    /// so `session step` inherits the Turn-0 setting (default false keeps
    /// every pre-v3 session file loadable).
    #[serde(default)] pub tool_calling: bool,
    /// Iteration 5 pointwise 2-call mode for small openai-compat models
    /// (`--pointwise` / `PROSPECTOR_POINTWISE=1` / local small-model auto);
    /// persisted so `session step` inherits the Turn-0 setting.
    #[serde(default)] pub pointwise: bool,
    /// Iteration 6 adaptive thinking level (`--thinking` /
    /// `PROSPECTOR_THINKING`: off|minimal|low|medium|high|xhigh|max);
    /// persisted so `session step`/`finalize` inherit the Turn-0 setting.
    /// `None` = per-phase defaults in the CLI bridge (medium Turn-0,
    /// low Turn-t/finalize).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub thinking: Option<String>,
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
    /// PR #15 monotonic revision: optimistic-concurrency guard shared by
    /// CLI, Studio (`/api/workspace`) and MCP. Every graph/session
    /// mutation persisted through the server bumps it; a writer holding
    /// a stale revision gets a 409 instead of silently overwriting.
    #[serde(default)] pub revision: u64,
    /// PR #15 guest proposals queued by scoped guests, awaiting explicit
    /// facilitator accept/reject in Studio. Persisted inside the session
    /// envelope so reopening `state.json` shows the queue.
    #[serde(default)] pub guest_proposals: Vec<GuestProposal>,
}

impl ElicitationSessionState {
    pub fn new(graph: ProspectGraph, goal: impl Into<String>) -> Self {
        Self {
            decisions: Default::default(),
            graph, hypotheses: Vec::new(), turn_history: Vec::new(), diagnostics: None,
            domain_pack: None, goal: goal.into(), provider: String::new(), model: None, base_url: None, tool_calling: false, pointwise: false, thinking: None,
            pending_probe: None, pending_probe_bundle: Vec::new(), probe_bundle_size: DEFAULT_PROBE_BUNDLE_SIZE, candidate_probes: Vec::new(), stopped: false, confirmed_scenario_ids: Vec::new(), stop_reason: None, divergence: None, active_memory_chips: Vec::new(), ignored_memory_ids: Vec::new(), brain_scope: None, revision: 0, guest_proposals: Vec::new(),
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

    /// Bump the monotonic revision after a persisted mutation (PR #15).
    pub fn bump_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    /// Pending probes for this session: the primary pending probe plus
    /// its orthogonal bundle (deduped, primary first). Empty when the
    /// interview has stopped or nothing is pending.
    pub fn pending_probes(&self) -> Vec<ProbeCard> {
        let mut out: Vec<ProbeCard> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        if let Some(p) = &self.pending_probe && seen.insert(p.id.clone()) { out.push(p.clone()); }
        for p in &self.pending_probe_bundle {
            if seen.insert(p.id.clone()) { out.push(p.clone()); }
        }
        out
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

// ---------------------------------------------------------------------------
// Iteration 5 provenance-aware fact tracking
// ---------------------------------------------------------------------------
//
// Facts the USER themselves stated (opening goal or any Turn-t answer)
// are user-confirmed the moment they are recorded: they must never be
// re-asked as robotic BoundaryScenario / provisional-border confirmation
// probes (the ClarifyGPT/Mu-2024 re-asking bug that burned Turns 2-5 in
// Iteration 4). Provenance is decided deterministically in Rust by
// token/numeric overlap between the recorded fact and the user's own
// words — never by trusting the LLM bridge.

fn state_user_texts(state: &ElicitationSessionState) -> Vec<String> {
    let mut texts = vec![state.goal.clone()];
    texts.extend(state.turn_history.iter().map(|t| t.user_answer.clone()).filter(|a| !a.trim().is_empty()));
    texts.into_iter().filter(|t| !t.trim().is_empty()).collect()
}

fn provenance_token_set(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for token in significant_fact_tokens(text) { out.insert(token); }
    for value in numeric_token_values(text) { out.insert(value); }
    out
}

fn numeric_token_values(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for raw in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')) {
        let token = raw.trim_matches('.');
        if token.is_empty() || !token.chars().any(|c| c.is_ascii_digit()) { continue; }
        if let Ok(v) = token.replace(',', "").parse::<f64>() && v.is_finite() {
            out.insert(if v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.0}") } else { format!("{v}") });
        }
    }
    out
}

/// Generic goal words that must never count toward provenance coverage:
/// sharing only these ("dinner party guests") proves nothing about a veto.
const GENERIC_PROVENANCE_TOKENS: &[&str] = &[
    "guest", "guests", "people", "person", "dinner", "party", "session", "sessions",
    "workshop", "event", "events", "day", "days", "one", "make", "user", "users",
];

fn fact_is_user_stated(fact: &str, user_texts: &[String]) -> bool {
    if user_texts.is_empty() || fact.trim().is_empty() { return false; }
    // Verbatim quote: the whole (normalised) fact appears in user words.
    let fact_norm = scenario_norm_text(fact);
    if fact_norm.len() >= 12 {
        for user in user_texts {
            let user_norm = scenario_norm_text(user);
            if user_norm.contains(&fact_norm) { return true; }
        }
    }
    // High-precision content coverage (PR #12 P1-1): >= 60% of the fact's
    // non-generic content tokens must appear in user text, with at least
    // two distinctive tokens covered. Shared generic words or a single
    // shared number can never auto-confirm a veto.
    let mut user_tokens: BTreeSet<String> = BTreeSet::new();
    for user in user_texts { user_tokens.extend(provenance_token_set(user)); }
    let fact_tokens: BTreeSet<String> = significant_fact_tokens(fact).into_iter()
        .filter(|t| !GENERIC_PROVENANCE_TOKENS.contains(&t.as_str()))
        .collect();
    let covered = fact_tokens.iter().filter(|t| user_tokens.contains(*t)).count();
    let total = fact_tokens.len();
    (total >= 2 && covered >= 2 && covered * 5 >= total * 3)
        || (total == 1 && covered == 1)
}

/// `(value, unit)` pairs actually written in user text: a number counts
/// only when it appears ADJACENT to the same unit/currency (PR #12 P1-1:
/// `8` from "8 guests" must never match a cap of 8 USD via a `$` elsewhere).
fn user_value_unit_pairs(text: &str) -> BTreeSet<(String, String)> {
    let mut out: BTreeSet<(String, String)> = BTreeSet::new();
    let lower = text.to_ascii_lowercase();
    let tokens: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    let fmt_value = |v: f64| if v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.0}") } else { format!("{v}") };
    for (i, token) in tokens.iter().enumerate() {
        let had_dollar = token.contains('$');
        let Some((value, suffix, _)) = parse_leading_number(token) else { continue };
        if !value.is_finite() { continue; }
        let following: Vec<String> = tokens.iter().skip(i + 1).take(3).cloned().collect();
        let next = tokens.get(i + 1).cloned().unwrap_or_default();
        let mut unit = normalize_unit_token(&next, &suffix, &following, &lower, had_dollar)
            .or_else(|| normalize_unit_token(token, &suffix, &following, &lower, had_dollar));
        if unit.is_none() && had_dollar { unit = Some("USD".to_string()); }
        if unit.is_none() && i > 0 {
            // Metric-id unit just before the number (`schedule_days <= 42`).
            for part in tokens[i - 1].split(['_', '-']) {
                if let Some(u) = normalize_time_unit_token(part) { unit = Some(u); break; }
                if let Some(u) = normalize_unit_token(part, "", &[], &lower, false) { unit = Some(u); break; }
            }
        }
        if let Some(u) = unit { out.insert((fmt_value(value), u.to_ascii_lowercase())); }
    }
    out
}

fn border_is_user_stated(state: &ElicitationSessionState, border: &ResourceBorder) -> bool {
    let texts = state_user_texts(state);
    if texts.is_empty() { return false; }
    let value = if border.ceiling.fract() == 0.0 && border.ceiling.abs() < 1e15 { format!("{:.0}", border.ceiling) } else { format!("{}", border.ceiling) };
    let unit = border.unit.to_ascii_lowercase();
    // Strict adjacency: same value AND same unit/currency written together
    // in the user's own text. No cross-number/cross-symbol borrowing.
    texts.iter().any(|user| user_value_unit_pairs(user).contains(&(value.clone(), unit.clone())))
}

fn scenario_is_user_stated(state: &ElicitationSessionState, scenario: &ScenarioTest) -> bool {
    let texts = state_user_texts(state);
    fact_is_user_stated(&scenario.stimulus, &texts) || fact_is_user_stated(&scenario.expected_outcome, &texts)
}

/// A veto scenario counts as confirmed (never a probe target) when the
/// session recorded it as user-confirmed, its text deterministically
/// matches the user's own words (goal / Turn-t answers), OR it was
/// derived from AtomicFacts constraints/vetoes (PR #12 P1-2: circular
/// "when <veto> ... must hold: <same veto>" confirmations of LLM-extracted
/// constraints are never synthesised, confirmed or not).
fn scenario_effectively_confirmed(state: &ElicitationSessionState, scenario: &ScenarioTest) -> bool {
    scenario_confirmed(state, &scenario.id)
        || scenario.context == "AtomicFacts constraint/veto"
        || scenario_is_user_stated(state, scenario)
}

/// A border counts as confirmed when its provisional flag was cleared OR
/// its ceiling deterministically matches a number the user themselves
/// stated (with a matching unit/metric token).
fn border_effectively_confirmed(state: &ElicitationSessionState, border: &ResourceBorder) -> bool {
    !border.provisional || border_is_user_stated(state, border)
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
    // Task-1 declined provisional limits: remove the border and record
    // its id BEFORE any upsert below, so a provisional re-add in this
    // same diff is blocked, and later provisional re-insertions are
    // blocked too (explicit positive non-provisional caps clear the
    // decline — see the borders loop).
    for declined_id in &diff.borders_decline {
        let was_present = graph.resource_borders.iter().any(|b| &b.id == declined_id);
        graph.resource_borders.retain(|b| &b.id != declined_id);
        graph.declined_border_ids.insert(declined_id.clone());
        if was_present {
            summary.push(format!("border- {declined_id} declined provisional limit removed (will not be re-added or re-probed provisionally)"));
        } else {
            summary.push(format!("border- {declined_id} declined (not present; provisional re-add blocked)"));
        }
    }
    // Task-1 ordered checks: wholesale replacement first, then upserts
    // by id in sequence order (an existing id keeps its position).
    if let Some(set) = &diff.ordered_checks_set {
        graph.ordered_checks = set.clone();
        summary.push(format!("ordered_checks_set ({})", graph.ordered_checks.len()));
    }
    for check in &diff.ordered_checks_add {
        if let Some(existing) = graph.ordered_checks.iter_mut().find(|c| c.id == check.id) {
            *existing = check.clone();
            summary.push(format!("ordered_check~ {}", check.id));
        } else {
            graph.ordered_checks.push(check.clone());
            summary.push(format!("ordered_check+ {}", check.id));
        }
    }
    // Task-1 P1-1: whenever the stored sequence spans 2+ options on one
    // dimension, any prior single-choice lock on that dimension is
    // superseded by the sequence (otherwise solver brave keeps only the
    // locked step and crosses the rest out), and singleton nogoods over
    // ordered steps are removed. This runs for diff-applied sequences
    // too, not only raw-answer detection in `apply_turn`.
    if !graph.ordered_checks.is_empty() {
        let stored_checks = graph.ordered_checks.clone();
        summary.extend(remove_crossouts_for_ordered_checks(graph, &stored_checks));
    }
    // Borders upsert (add list then update list). Turn-0 (LLM-guessed)
    // borders are provisional; a user Turn-t diff confirming/updating a
    // border clears the flag.
    for b in diff.borders_add.iter().chain(diff.borders_update.iter()) {
        let mut b = b.clone();
        let incoming_provisional = b.provisional;
        // Task-1: a declined provisional border is never provisionally
        // re-added. An explicit positive cap (non-provisional incoming
        // border, e.g. a structured user-stated cap) clears the decline
        // and lands normally.
        if graph.declined_border_ids.contains(&b.id) {
            if incoming_provisional {
                summary.push(format!("skip provisional border {} (user-declined limit; not re-added)", b.id));
                continue;
            }
            graph.declined_border_ids.remove(&b.id);
            summary.push(format!("border~ {} decline cleared by explicit positive cap", b.id));
        }
        b.provisional = turn0;
        // PR #12 P1-1 overwrite protection, now on EVERY turn (Task-1
        // Round-3): an unconfirmed (provisional) incoming border must
        // never overwrite a user-confirmed border's ceiling/label with
        // different values — including a Turn-t diff whose own
        // `borders_add` just confirmed $800 and whose trailing
        // provisional `borders_update` $500 would otherwise bypass the
        // (already-cleared) decline guard and silently auto-confirm
        // over it via `b.provisional = turn0` above.
        if incoming_provisional
            && let Some(existing) = graph.resource_borders.iter().find(|x| x.id == b.id)
            && !existing.provisional
            && (existing.ceiling != b.ceiling || existing.unit != b.unit || existing.label != b.label)
        {
            summary.push(format!("skip border overwrite {} (confirmed ceiling {:.2} {} kept; provisional incoming {:.2} {} ignored)", b.id, existing.ceiling, existing.unit, b.ceiling, b.unit));
            continue;
        }
        if let Some(existing) = graph.resource_borders.iter_mut().find(|x| x.id == b.id) {
            // P2-1: a label embedding the OLD ceiling number ("<= 9 weeks")
            // must be rewritten when the ceiling changes.
            let refreshed_label = refresh_border_label(&b.label, existing.ceiling, b.ceiling);
            existing.label = refreshed_label; existing.ceiling = b.ceiling; existing.unit = b.unit.clone(); existing.hard_limit = b.hard_limit; existing.stretch_ceiling = b.stretch_ceiling; existing.provisional = b.provisional;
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
            for parent in &m.parent_ideas {
                if !parent.trim().is_empty() && !existing.parent_ideas.contains(parent) { existing.parent_ideas.push(parent.clone()); }
            }
            summary.push(format!("module~ {}", m.id));
        } else { graph.modules.push(m.clone()); summary.push(format!("module+ {}", m.id)); }
    }
    for add in &diff.arguments_add {
        if !graph.modules.iter().any(|m| m.id == add.module_id) {
            graph.modules.push(Module { id: add.module_id.clone(), name: add.module_id.clone(), purpose: "Added during elicitation".to_string(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new(), parent_ideas: vec![]  });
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
        } else if sc.context != "Explicitly rejected candidate"
            && let Some(dup) = find_duplicate_scenario(&graph.scenarios, sc)
        {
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
    // Task 3: keep the spatial board in lock-step with the chat graph.
    sync_board_from_graph(graph);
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
    } else {
        // Iteration 5 provenance (Turn 0): vetoes/caps extracted from the
        // user's OWN opening goal are user-confirmed immediately — never
        // re-asked as boundary/provisional confirmation probes.
        let mut confirmed_now: Vec<String> = Vec::new();
        for sc in state.graph.scenarios.iter().filter(|s| s.is_veto_invariant) {
            if scenario_is_user_stated(state, sc) && !state.confirmed_scenario_ids.contains(&sc.id) {
                confirmed_now.push(sc.id.clone());
            }
        }
        for cid in &confirmed_now {
            state.confirmed_scenario_ids.push(cid.clone());
            summary.push(format!("scenario_confirmed {cid} (user-stated in opening goal)"));
        }
        let user_borders: Vec<String> = state.graph.resource_borders.iter()
            .filter(|b| b.provisional && border_is_user_stated(state, b))
            .map(|b| b.id.clone()).collect();
        for bid in &user_borders {
            if let Some(border) = state.graph.resource_borders.iter_mut().find(|b| &b.id == bid) {
                border.provisional = false;
                summary.push(format!("border~ {} provisional cleared (user-stated in opening goal)", bid));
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
    // Task 3: re-sync after session-level confirmations (user-stated
    // scenarios/borders confirmed above may newly become Rule notes).
    sync_board_from_graph(&mut state.graph);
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
        morphology_commitments: Default::default(), temporal_links: vec![], scenarios: vec![], probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), 
     board_messages: vec![], }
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
    if ensure_hypotheses(&mut state) { summary.push(format!("fallback: synthesised {} option hypotheses", state.hypotheses.len())); }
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

fn micro_dsl_schema_hint() -> &'static str {
    // Domain-neutral placeholders ONLY: a hardcoded worked example from any
    // one domain leaks its vocabulary (parts, numbers, failure modes) into
    // unrelated runs \u{2014} observed directly when a hardware few-shot example
    // surfaced in an unrelated game-design interview (PR #9 red-team).
    // Elicitation v3: one directive per line, zero JSON braces/quoting \u{2014}
    // roughly 5x fewer output tokens than the v2 AtomicFacts JSON blob.
    "Micro-DSL lines (one directive per line, NOTHING else):\nARCHETYPE: <concrete option A> :: <how it works> :: <main tradeoff>\nARCHETYPE: <concrete option B> :: <how it works> :: <main tradeoff>\nDIM: <dimension name> :: <option 1> | <option 2> | <option 3>\nFOIL: <tempting candidate> :: <exact coupled constraints that kill it>\nVETO: <hard limit or veto, one line>\nCAP: <metric> <= <num> <unit> HARD\nCOST: <dim>=<option> :: <lower>..<upper> <unit> [on <border_or_metric>] (a single <num> <unit> is also accepted)\nDRAW: <fixed component or module> :: <lower>..<upper> <unit> [on <border_or_metric>]\nINCOMPAT: <dim_a>=<opt_a> :: <dim_b>=<opt_b> :: <reason>\nCHECK_ORDER: <step 1> -> <step 2> [:: <rationale>] (both steps in this order; never a single-choice lock)\nLEAD: <task> <min>..<max> <unit>\nREJECT: <candidate> :: <reason it fails>\nWARRANT: <claim> :: assumes <unspoken bridge assumption that could silently fail at the stated extremes> ; spike: <Day-1 empirical check>\nASK: <sharp question?>\nOmit any line kind with nothing new. Numbers appear ONLY inside CAP, LEAD, COST and DRAW lines. Whenever the user states what an option or a fixed component costs/takes, emit COST/DRAW lines (never leave estimates as prose the solver cannot book); whenever two named options cannot co-exist, emit INCOMPAT."
}

/// Backwards-compatible alias kept for internal callers/tests that still
/// reference the v2 hint name; the v3 hint is Micro-DSL, not JSON.
fn atomic_schema_hint() -> &'static str {
    micro_dsl_schema_hint()
}

/// Compact Turn-0 Possibility Enumeration prompt, grounded in a domain pack:
/// 3-4 concrete contrasting end-to-end archetypes upfront, key unspoken
/// warrants and provisional caps, plus 2-3 sharp natural opening questions
/// (hidden vetoes, budget/timeline, unspoken assumptions). Output is Micro-DSL lines (v3), not JSON.
pub fn build_turn0_prompt(goal: &str, domain_id: &str, pack: Option<&DomainPack>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "TURN_0_POSSIBILITY_ENUMERATION");
    let _ = writeln!(out, "You are the Prospector co-ideation engine (Turn 1 funnel discovery). Enumerate a SET of viable concepts BEFORE converging \u{2014} never collapse to one favourite yet: propose 3 genuinely distinct viable archetype sketches across orthogonal dimensions (keep 2-3 Pareto-distinct architectures alive with explicit switch triggers), name 2-3 tempting foils that the coupled constraints already kill, surface unspoken warrants, and open with a broad funnel sweep: the user's own gut leaning / tempting 'obvious' plan / personal creative seed, their reaction to the contrasting sketches, and hidden stakeholder/environmental/operational dealbreakers. Do not lock decisions yet. Reply with ONLY concise Micro-DSL delta lines (see OUTPUT FORMAT) \u{2014} a deterministic translator turns your facts into the solver graph.");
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
        _ => { let _ = writeln!(out, "- id=general label=General dimensions (use the seed ids below only as hints for what concrete archetypes must differ on)"); }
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
    // Iteration 4: general domain blind-spot checklist seeds. Tiny models
    // only have to confirm/probe each item (record it or ASK about it),
    // never invent off-target cruxes or settled facts to tick boxes.
    let _ = writeln!(out, "\nDOMAIN CRUX CHECKLIST (general blind-spot checks for this domain; address each in VETO/CAP/LEAD/WARRANT/ASK \u{2014} confirm or probe, never invent a settled fact):");
    for item in effective_crux_checklist(pack) {
        let _ = writeln!(out, "- {}", one_line(&item));
    }
    let _ = writeln!(out, "\nREQUIREMENTS:");
    let _ = writeln!(out, "- ARCHETYPE (REQUIRED, 3-4 lines): ARCHETYPE: \"<short concrete name> :: <how it works, key components> :: <main tradeoff: cost/time/risk>\". The name must be a real choice a person could pick (a named dish+method, a named game loop+failure rule, a named power+radio+build path, a named study design) \u{2014} never an abstract label, a dimension name, or \"approach A\". Make the archetypes genuinely contrast on cost, timeline, environment, and failure behaviour \u{2014} 3 genuinely distinct viable concept sketches across orthogonal dimensions, retained as a set (do NOT collapse to one favourite yet; alternatives stay alive with explicit switch triggers), plus at least one contrarian wildcard that breaks the obvious framing. Each archetype must also describe a concrete moment of use \u{2014} what the person actually does in the first session, job, serving or field day, what can go wrong at the worst realistic moment, and what persists afterwards; if a genre, style or category label would fit the name/description just as well, it is too abstract \u{2014} rewrite it as a concrete situation. Use the SEED_DIMENSIONS and DEFAULT_BORDERS above only as hints for what the archetypes must differ on.");
    let _ = writeln!(out, "- DIM (1-3 lines): orthogonal design dimensions the archetypes differ on, \"DIM: <dimension name> :: <option 1> | <option 2> | <option 3>\", using the SEED_DIMENSIONS above as hints \u{2014} name the axis, never a single fixed choice.");
    let _ = writeln!(out, "- FOIL (2-3 lines): tempting, obvious candidates a person would reach for first, each killed by the exact coupled constraints in the goal, \"FOIL: <candidate> :: <exact coupled constraints, physics, or timeline squeeze that kill it>\". A foil is a real temptation, not a strawman.");
    let _ = writeln!(out, "- VETO: every hard limit, veto, non-negotiable and explicit exclusion stated in or clearly implied by the goal, one plain sentence per entry (e.g. \"No X because Y\", \"Must survive Z\"). Facts the goal itself states are SETTLED user-confirmed facts \u{2014} record them here and never spend an ASK re-confirming them. Include operating-environment extremes and schedule/equipment limits when the goal implies them. Numbers belong here only as part of a sentence; Pure numeric caps go in CAP lines.");
    let _ = writeln!(out, "- CAP: numeric caps only, one CAP line each, ALWAYS <metric> <= <num> <unit> HARD (or SOFT). A numeric limit the goal itself states is a SETTLED cap (record it, never ask to confirm it). Add a provisional cap for every DEFAULT_BORDER above only when the goal does NOT state that number and you are guessing a plausible ceiling to be calibrated later; Lead/prep/fabrication windows use LEAD lines (next bullet).");
    let _ = writeln!(out, "- LEAD: lead/prep/fabrication windows, LEAD: <task> <min>..<max> <unit>, one line per window.");
    let _ = writeln!(out, "- COST (PR #15 accounting): whenever an option's cost/duration is stated or estimable from the goal, COST: <dim>=<option> :: <lower>..<upper> <unit> [on <border>] (single <num> <unit> accepted) \u{2014} costs stated only in prose book $0 in the solver and can never trigger a border conflict. DRAW: <fixed component/module> :: <lower>..<upper> <unit> [on <border>] for fixed draws every option pays. INCOMPAT: <dim_a>=<opt_a> :: <dim_b>=<opt_b> :: <reason> for option pairs that cannot co-exist.");
    let _ = writeln!(out, "- REJECT: obvious tempting candidates that already fail a stated constraint, \"<candidate> :: <reason it fails>\" (e.g. budget bust, environment impossibility, schedule squeeze). Omit REJECT lines if none is clear yet \u{2014} do not invent rejections.");
    let _ = writeln!(out, "- WARRANT (2-4 lines): hidden bridge assumptions that must hold for the archetypes to actually work, WARRANT: <claim> :: assumes <unspoken assumption or what could break it> ; spike: <concrete Day-1 empirical/bench check>. A WARRANT must name an UNSPOKEN physical, operational, safety, timing, or resource/scope bridge assumption that could fail under the user's stated conditions \u{2014} never restate a reason the user already stated for a veto (a stated \"because ...\" reason is the veto itself, not a warrant), and never a generic risk. Pair each warrant with a concrete Day-1 check that could falsify it before irreversible choices lock.");
    let _ = writeln!(out, "- ASK (2-3 lines): sharp, natural opening questions for the human that MUST funnel from broad to specific: (a) draw out the user's initial gut leaning \u{2014} their tempting 'obvious' plan, personal creative seed ideas, or first instinct before analysis (latent biases and creative fantasies surface early, while they can still be adopted as archetypes or recorded as foils); (b) ask for their reaction to the contrasting concrete sketches you just proposed (which feels closer, what would make them switch); (c) sweep broadly for hidden stakeholder/environmental/operational dealbreakers, hidden vetoes / non-negotiables / environment extremes, and any DOMAIN CRUX CHECKLIST item above the goal does not already settle \u{2014} plus the #1 unspoken warrant. NEVER ask the user to confirm a limit their own goal already states. Ask about concrete things (\u{201c}does anyone have allergies or dietary restrictions?\u{201d}, \u{201c}what temperature range must this survive?\u{201d}), never abstract labels (genre, style, \u{201c}what do you prefer?\u{201d}).");
    let _ = writeln!(out, "- CHECKLIST: for each DOMAIN CRUX CHECKLIST item, record it (VETO/CAP/LEAD/WARRANT) only when the goal clearly implies it; otherwise ask about it in ASK \u{2014} never invent a settled fact to tick it off.");
    let _ = writeln!(out, "- DELTA ONLY: emit each fact at most once, never repeat unchanged facts; omit a directive with nothing new. One short line per fact, no JSON.");
    let _ = writeln!(out, "\nOUTPUT FORMAT:\n{}\nReturn ONLY Micro-DSL lines (one directive per line, DELTA ONLY - never repeat unchanged facts). No JSON, no prose, no markdown fences.", atomic_schema_hint());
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

/// Turn-t solver-grounded probe-synthesis prompt. Feeds the full
/// conversation transcript (goal, asked probe bundle, every user answer)
/// and the five-line [`build_solver_brief`] into the AtomicFacts probe
/// generator, with the detailed [`WorkspaceDiagnostics`] (QuickXplain
/// conflicts, border tail risks, STNU wait/squeeze alerts, open argument
/// challenges, surviving morphological sets) and graph summary below.
/// Uses `state.diagnostics` when present, otherwise analyses on the spot.
pub fn build_turn_prompt(state: &ElicitationSessionState, last_answer: &str) -> String {
    build_turn_prompt_inner(state, last_answer, false)
}

/// Final-turn variant (Iteration 6): the interview is over after this
/// answer, so the bridge extracts ONLY the user's final-turn facts and
/// emits NO `ASK:` question-generation lines at all (saves a whole
/// question-generation call in the pointwise pipeline and the wasted
/// ASK tokens in the single-call path).
pub fn build_final_turn_prompt(state: &ElicitationSessionState, last_answer: &str) -> String {
    build_turn_prompt_inner(state, last_answer, true)
}

fn build_turn_prompt_inner(state: &ElicitationSessionState, last_answer: &str, final_turn: bool) -> String {
    let computed;
    let diag: &WorkspaceDiagnostics = match &state.diagnostics {
        Some(d) => d,
        None => { computed = WorkspaceSolver::new().analyze(&state.graph); &computed }
    };
    let graph = &state.graph;
    let mut out = String::new();
    let _ = writeln!(out, "TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS");
    let _ = writeln!(out, "You are the Prospector semantic bridge. Convert the user's latest answer into concise Micro-DSL delta lines, grounded in the FULL conversation transcript and the 5-line Solver Diagnostic Brief below. Never invent constraints the user did not state; record deferrals as WARRANT lines naming what could break, not locks.");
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
    let _ = writeln!(out, "\n## ASKED_THIS_TURN (probe bundle just answered)");
    if state.pending_probe_bundle.is_empty() { let _ = writeln!(out, "- (no bundle recorded)"); }
    for probe in &state.pending_probe_bundle {
        let _ = writeln!(out, "- [{}] {} A={} B={}", probe.kind.slug(), one_line(&probe.question), one_line(&probe.option_a_label), one_line(&probe.option_b_label));
    }
    let _ = writeln!(out, "\n## CONVERSATION TRANSCRIPT (full)");
    let _ = writeln!(out, "- turn 0 USER (goal): {}", one_line(&state.goal));
    if state.turn_history.is_empty() { let _ = writeln!(out, "- (no prior turns)"); }
    for t in &state.turn_history {
        let _ = writeln!(out, "- turn {} probe_ids=[{}] USER: {}", t.turn, t.probe_ids.join(","), truncate(&one_line(&t.user_answer), 320));
    }
    let _ = writeln!(out, "\n## SOLVER DIAGNOSTIC BRIEF (exactly 5 lines, verified Rust solver output on the graph BEFORE this answer)");
    let brief = build_solver_brief(state, diag);
    let brief_lines: Vec<&str> = brief.lines().collect();
    let _ = writeln!(out, "{}", brief);
    // Iteration 4: explicit checklist state (brief line 5 also carries the
    // first unaddressed item) so tiny models confirm/probe, not invent.
    let _ = writeln!(out, "\n## DOMAIN CRUX CHECKLIST (confirm or probe unaddressed items; never invent settled facts)");
    {
        let haystack = checklist_haystack_tokens(state);
        for item in surfacing_checklist_items(state) {
            let mark = if checklist_item_addressed(&item, &haystack) { "addressed" } else { "unaddressed" };
            let _ = writeln!(out, "- [{}] {}", mark, one_line(&item));
        }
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
    // Iteration 6 compact context: only ACTIVE archetypes and
    // UNCONFIRMED borders/cruxes are sent (plus the 5-line brief); the
    // full already-confirmed graph dump is not re-sent every turn.
    let _ = writeln!(out, "ACTIVE_ARCHETYPES:");
    {
        let mut shown = 0usize;
        let mut seen: BTreeSet<String> = BTreeSet::new();
        if let Some(field) = &graph.morphology
            && let Some(dim) = field.dimensions.iter().find(|d| d.id == "archetype") {
            let locked = graph.morphology_commitments.locked.get("archetype");
            for opt in &dim.options {
                if shown >= 8 { break; }
                // PR #13 P1-2: dedup across morphology options and arch-*
                // modules (same archetype must never print twice).
                if !seen.insert(slugify(opt)) { continue; }
                shown += 1;
                let tag = if locked == Some(opt) { " LOCKED" } else { "" };
                let purpose = graph.modules.iter().filter(|m| m.id.starts_with("arch-")).find(|m| m.name == *opt).map(|m| truncate(&one_line(&m.purpose), 180)).unwrap_or_else(|| truncate(opt, 120));
                let _ = writeln!(out, "- archetype {} :: {}{}", truncate(opt, 120), purpose, tag);
            }
        }
        for m in graph.modules.iter().filter(|m| m.id.starts_with("arch-")) {
            if shown >= 8 { break; }
            if !seen.insert(slugify(&m.name)) { continue; }
            shown += 1;
            let _ = writeln!(out, "- archetype {} :: {}", truncate(&m.name, 120), truncate(&one_line(&m.purpose), 180));
        }
        if shown == 0 { let _ = writeln!(out, "- (none recorded yet)"); }
    }
    let _ = writeln!(out, "GRAPH_BORDERS (unconfirmed only):");
    {
        let mut shown = 0usize;
        for b in graph.resource_borders.iter().filter(|b| !border_effectively_confirmed(state, b)) {
            shown += 1;
            let _ = writeln!(out, "- {} {} <= {:.2} {} hard={} provisional={} stretch_ceiling={}", b.id, one_line(&b.label), b.ceiling, b.unit, b.hard_limit, b.provisional, fmt_opt_f64(b.stretch_ceiling));
        }
        if shown == 0 { let _ = writeln!(out, "- (all borders user-confirmed)"); }
    }
    let _ = writeln!(out, "\n## SOLVER DIAGNOSTICS (feasible={}, background_consistent={})", diag.feasible, diag.background_consistent);
    // Iteration 6 compact diagnostics: each verbose section collapses to
    // its single verified Solver Brief line (already printed verbatim
    // above) \u{2014} the brief carries the same members/ceilings/links.
    let brief_line = |idx: usize| brief_lines.get(idx).copied().unwrap_or("(brief unavailable)");
    let _ = writeln!(out, "## QUICKXPLAIN CONFLICTS");
    let _ = writeln!(out, "- {}", brief_line(0));
    let _ = writeln!(out, "## RESOURCE BORDER TAIL RISKS");
    let _ = writeln!(out, "- {}", brief_line(1));
    let _ = writeln!(out, "## STNU WAIT / SQUEEZE ALERTS");
    let _ = writeln!(out, "- {}", brief_line(2));
    let _ = writeln!(out, "## OPEN ARGUMENT CHALLENGES");
    let _ = writeln!(out, "- {}", brief_line(3));
    if let Some(a) = diag.arguments.iter().find(|a| !a.open_challenges.is_empty()) {
        let _ = writeln!(out, "- open challenge: {}", truncate(&a.open_challenges[0], 220));
    }
    let _ = writeln!(out, "## SURVIVING MORPHOLOGICAL SETS");
    match &diag.morphology {
        None => { let _ = writeln!(out, "- no morphological field"); }
        Some(m) => {
            let surv = if m.feasibility_count_capped { "capped/not enumerated".to_string() } else { m.feasibility_surviving.to_string() };
            let _ = writeln!(out, "- feasible configurations: {} of {}", surv, m.total_formal_configurations);
            for (dim, brave) in &m.brave { let _ = writeln!(out, "- {} brave=[{}]", dim, brave.join(", ")); }
        }
    }
    let _ = writeln!(out, "## UNCONFIRMED CRUXES");
    let _ = writeln!(out, "- {}", brief_line(4));
    let _ = writeln!(out, "\nINSTRUCTIONS:");
    let _ = writeln!(out, "- Convert ONLY what the user just stated (USER_ANSWER, in light of ASKED_THIS_TURN and the transcript) into Micro-DSL delta lines \u{2014} never leave a stated fact as prose only: vetoes/non-negotiables/allergy-style prohibitions and environment extremes the user states => VETO (one line each, \"No X because Y\") \u{2014} these are USER-CONFIRMED immediately, never provisional; numeric budget/schedule/time caps the user states or confirms => CAP (<metric> <= <num> <unit> HARD) \u{2014} likewise settled, never re-asked; lead/prep/bake/build windows => LEAD (<task> <min>..<max> <unit>); per-option cost/time estimates the user states => COST (<dim>=<option> :: <lower>..<upper> <unit> [on <border>], single <num> <unit> accepted) and fixed component draws every option pays => DRAW (<component> :: <lower>..<upper> <unit> [on <border>]) \u{2014} never leave a stated estimate as prose only, or the solver books $0 against the cap; option pairs that cannot co-exist => INCOMPAT (<dim_a>=<opt_a> :: <dim_b>=<opt_b> :: <reason>); candidates the user rules out or that fail a stated constraint => REJECT (<candidate> :: <reason>); tempting candidates killed by coupled constraints => FOIL (<candidate> :: <exact killing constraints>); a newly revealed orthogonal axis => DIM (<name> :: <opt1> | <opt2> | <opt3>); hidden assumptions the answer reveals => WARRANT (<claim> :: assumes <unspoken bridge assumption that could silently fail at the stated extremes> ; spike: <Day-1 empirical check>). A WARRANT is never a restated user-stated veto reason (\"because ...\" is the veto itself) and never a generic risk \u{2014} it must name an unspoken physical, operational, safety, timing, or resource/scope bridge assumption that could fail under stated conditions, paired with a concrete empirical check. DYNAMIC RE-CENTERING: if the user volunteers their own creative seed, idea, or initial leaning, adopt a viable version of it as an ARCHETYPE line in their own words, and record a broken initial leaning as an explicit FOIL/REJECT entry with the exact constraint that broke it \u{2014} never silently drop the user's own idea. If the user clearly CHOSE one named archetype over another, emit ONLY the chosen archetype (exact earlier name) as an ARCHETYPE line \u{2014} that alone records a soft preference/lock for it; do NOT emit REJECT lines for merely beaten alternatives (they stay revisitable fallbacks, never permanent exclusions) \u{2014} REJECT only when the user ruled a candidate out for a stated constraint failure. If the user wants two checks/steps both done in a sequence (\"both, in order\", \"first X, then Y\"), emit one CHECK_ORDER line \"<step 1> -> <step 2> [:: <rationale>]\" naming both steps in order \u{2014} never a single-choice lock or a REJECT of the second step. If the user rejects a guessed provisional limit (\"not my limit\", \"no fixed budget/deadline\"), emit NO CAP line for that guessed number. If the answer says roughly-equal/depends/defer/not sure, do NOT force a choice and do NOT re-ask the abstract label \u{2014} instead surface concrete contrasting archetypes or boundary scenarios in ASK lines (and ARCHETYPE lines when a genuinely new concrete option emerges) so latent preferences surface through concrete choices.");
    let _ = writeln!(out, "- NEVER ask the user to confirm a veto, cap, budget, time, scope or equipment limit that the opening goal or any earlier answer already states \u{2014} those are USER-CONFIRMED settled facts, not probes (provenance is tracked deterministically; re-asking them wastes the whole budget). Spend 100% of questions on genuine unknowns, solver conflicts (brief lines 1-3), warrants (line 4), unspoken user leanings/seeds, and unprobed cruxes (line 5) that the user has NOT already answered.");
    let _ = writeln!(out, "- SUBSYSTEM PRE-MORTEM (always): ask whether the sub-components / scope pieces actually fit inside the user's total money/time/calendar ceiling (brief line 2 subsystem rollup \u{2014} name the border and headroom), and what physical, safety, or operational extreme breaks the leading mechanism at its worst moment. If the rollup shows negative or thin headroom, make that your sharpest question; never let a hidden component cost/scope blowup pass silently.");
    if final_turn {
        let _ = writeln!(out, "- FINAL TURN (no questions): emit ONLY fact delta lines (ARCHETYPE/DIM/FOIL/VETO/CAP/LEAD/REJECT/WARRANT) converting what the user just stated \u{2014} NO ASK lines at all. The interview ends after this turn; question generation is skipped entirely.");
    } else {
        let _ = writeln!(out, "- ASK (1-2 lines): the sharpest grill-style follow-ups, each grounded in BOTH the transcript and the Solver Diagnostic Brief and naming the exact evidence: (a) resolve any detected conflict/tension, border tail-risk or STNU squeeze from brief lines 1-3 (name the exact members, ceilings or squeezed link from the brief \u{2014} never a generic question); (b) explicitly challenge the #1 unspoken assumption/warrant or blind spot from brief line 4 (\u{201c}what if <assumption> is false \u{2014} would you still pick X?\u{201d}); (c) run the subsystem pre-mortem from brief line 2 (do the pieces fit the total ceiling? what extreme breaks the leading mechanism?); (d) probe the first unaddressed DOMAIN CRUX CHECKLIST item and the unprobed cruxes from brief line 5 that are NOT already user-stated (still-provisional caps the user has not given a number for, wide-open dimensions) with concrete contrasting archetypes or boundary cases at their worst realistic moment (\u{201c}what happens if \u{2026}?\u{201d}). Whenever the user is unsure or roughly equal, offer concrete contrasting archetypes by full name/description instead of an abstract label. Reference concrete names, numbers and ceilings from the brief/transcript; never ask abstract genre/style/category labels and never ask the user to re-confirm a limit already stated.");
    }
    let _ = writeln!(out, "- DELTA ONLY: never repeat facts already recorded in earlier turns unless the user restated or corrected them; omit a directive entirely when nothing new was stated (ASK lines for the next probe are still expected). One short line per fact, no numbers except inside CAP/LEAD/COST/DRAW lines.");
    let _ = writeln!(out, "OUTPUT FORMAT:\n{}\nReturn ONLY Micro-DSL lines (one directive per line, DELTA ONLY - never repeat unchanged facts). No JSON, no prose, no markdown fences.", atomic_schema_hint());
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
    let tier = match probe.kind {
        ElicitationMoveKind::TensionCloud => 0,
        ElicitationMoveKind::BoundaryScenario => {
            // Confirmed (user-stated) vetoes are never Tier-0 again, and
            // STNU probes only rank as cruxes on graphs with temporal links.
            // Elicitation v2 refinement: veto scenarios translated from
            // Turn-0 AtomicFacts constraints are LLM-inferred, not
            // user-stated \u{2014} confirming each invented \u201cmust\u201d burns
            // turns (observed: LFM game run spent 4 turns confirming the
            // opening budget/hours). They ride at tier 1 behind nothing
            // but alongside the archetype splitter and atomic questions;
            // legacy/user-graph veto scenarios keep tier 0.
            let is_user_veto = probe.target_ids.iter().any(|t| state.graph.scenarios.iter().any(|s| &s.id == t && s.is_veto_invariant && !scenario_effectively_confirmed(state, s) && s.context != "AtomicFacts constraint/veto"));
            let is_atomic_veto = probe.target_ids.iter().any(|t| state.graph.scenarios.iter().any(|s| &s.id == t && s.is_veto_invariant && !scenario_effectively_confirmed(state, s) && s.context == "AtomicFacts constraint/veto"));
            let is_stnu = is_stnu_probe(probe) && !state.graph.temporal_links.is_empty();
            let is_concrete_clash = probe.id == "boundary_scenario-concrete-archetype-clash";
            if is_user_veto || is_stnu { 0 } else if is_atomic_veto || is_concrete_clash { 1 } else { 3 }
        }
        ElicitationMoveKind::SpaceSplitter => {
            // Coverage archetype probe is a first-class crux, never a resplit.
            if probe.id == "space_splitter-coverage-archetypes" { 1 }
            else if is_resplit(state, probe) { 4 } else { 1 }
        }
        ElicitationMoveKind::ExpandedTradeoff => {
            let is_provisional = probe.target_ids.iter().any(|t| state.graph.resource_borders.iter().any(|b| &b.id == t && !border_effectively_confirmed(state, b)));
            let is_at_risk = probe.target_ids.iter().any(|t| diag.resource_borders.iter().any(|b| &b.id == t && matches!(b.state, BorderState::Overrun | BorderState::TailRisk | BorderState::Stretch)));
            if is_provisional || is_at_risk { 2 } else { 3 }
        }
        ElicitationMoveKind::HiddenWarrant => {
            let has_open = probe.target_ids.iter().any(|t| diag.arguments.iter().any(|a| &a.id == t && !a.open_challenges.is_empty()));
            if has_open { 2 } else { 3 }
        }
    };
    // Elicitation v2: LLM-proposed AtomicFacts questions (Turn-0 opening
    // questions targeting hidden vetoes/budgets/warrants, Turn-t brief-
    // grounded probes) are never buried below tier 1, so at least one
    // natural-language question rides in every early bundle alongside the
    // deterministic solver probes instead of being scored to death by
    // its (honestly empty) EIG answer model.
    if probe.id.starts_with("llm_atomic-") { tier.min(1) } else { tier }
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

const GLOBAL_UNSURE_PHRASES: &[&str] = &[
    "not sure", "roughly equal", "roughlyequal", "can't tell", "cannot tell", "can't decide",
    "don't know", "do not know", "no preference", "either way", "genuinely can't",
];

/// Scoped topics an uncertainty phrase may qualify without becoming
/// uncertainty about the whole idea ("I cannot tell you the cost,
/// timing or sample size" — the chosen idea stands; only those facts
/// are unknown).
const SCOPED_UNCERTAINTY_TOPICS: &[&str] = &[
    "cost", "timing", "time", "budget", "price", "deadline", "schedule", "sample size",
    "sample", "cohort", "duration", "turnaround", "when it", "how long",
];

/// Global-choice markers: uncertainty aimed at *which idea/approach*
/// (as opposed to a scoped fact) triggers concrete archetype contrast.
const GLOBAL_UNCERTAINTY_MARKERS: &[&str] = &[
    "archetype", "idea", "approach", "direction", "between", "which one", "which idea",
    "which approach", "prefer", "choose", "choice", "option", "abstract label", "labels",
];

/// True when the answer expresses uncertainty about the *choice itself*.
/// An uncertainty phrase scoped to cost/timing/sample-size (same
/// sentence, no global-choice marker) is fact-scoped uncertainty: it
/// must not trigger global archetype uncertainty or pull the user back
/// to a Turn-0 worst-case archetype re-split.
fn answer_is_globally_unsure(answer: &str) -> bool {
    for sentence in text_sentences(answer) {
        let s_lower = sentence.to_ascii_lowercase();
        if !GLOBAL_UNSURE_PHRASES.iter().any(|p| s_lower.contains(p)) {
            continue;
        }
        let scoped = SCOPED_UNCERTAINTY_TOPICS.iter().any(|t| s_lower.contains(t));
        let global_marker = GLOBAL_UNCERTAINTY_MARKERS.iter().any(|m| s_lower.contains(m));
        if !scoped || global_marker {
            return true;
        }
        // Scoped-only sentence (cost/timing/sample): not global. Keep
        // scanning other sentences for a genuinely global phrase.
    }
    false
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
        probes.push(with_natural(base_probe(
            tension_base,
            ElicitationMoveKind::TensionCloud,
            format!("Which assumption bends? QuickXplain found a minimal conflict: {}", member_labels.join(" + ")),
            format!("Resolves a {} QuickXplain conflict across {:?} — the preferred relaxation drops '{}'.", if conflict.cross_domain { "cross-domain" } else { "single-domain" }, domains, preferred),
            &format!("Relax preferred: {preferred}"), &format!("Relax alternative: {alternative}"),
            conflict.members.iter().map(|m| m.id.to_string()).collect(), None,
            if conflict.cross_domain { 0.7 } else { 0.9 },
            member_labels.clone(), assign_tension_answers(hyps, &diag.preferred_relaxation, &diag.alternative_relaxations),
        ), format!("These constraints pull against each other: {}. If they can't all hold together, which would you rather bend \u{2014} {} or {}? What would bending it cost in practice?", member_labels.join(", "), preferred, alternative)));
        }
    }
    // 2. BoundaryScenario from STNU squeeze / wait rules.
    if !graph.temporal_links.is_empty() && let Some(t) = &diag.temporal && (!t.squeezed_contingencies.is_empty() || !t.wait_rules.is_empty() || !t.dynamically_controllable) && !already_asked(state, "boundary_scenario-stnu-squeeze") {
            let mut evidence: Vec<String> = t.squeezed_contingencies.iter().map(|s| format!("squeezed {} declared [{:.1},{:.1}] allowed [{:.1},{:.1}]", s.link_id, s.declared.0, s.declared.1, s.allowed.0, s.allowed.1)).collect();
            evidence.extend(t.wait_rules.iter().map(|w| w.description.clone()));
            if let Some(r) = &t.violation_reason { evidence.push(r.clone()); }
            let targets: Vec<String> = t.squeezed_contingencies.iter().map(|s| s.link_id.clone()).collect();
            probes.push(with_natural(base_probe(
                "boundary_scenario-stnu-squeeze".to_string(),
                ElicitationMoveKind::BoundaryScenario,
                "If the contingent lead time stretches to its upper bound, do we hold with a conditional WAIT gate / parallel fallback, or proceed on the nominal schedule?".to_string(),
                format!("STNU alert: {} squeezed contingencies, {} WAIT rules — a boundary case where surviving schedules behave differently.", t.squeezed_contingencies.len(), t.wait_rules.len()),
                "Parallel fallback / conditional WAIT gate", "Proceed on nominal schedule",
                targets, None, 1.1, evidence, assign_schedule_answers(hyps),
            ), "Timing could squeeze here: if a step you have to wait on runs to the slow end of its range, would you rather get on with independent work in parallel and hold the deadline, or let the schedule slip / switch approach? What's your call if that happens?".to_string()));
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
        probes.push(with_natural(base_probe(
            format!("hidden_warrant-{}", slugify(&arg_id)),
            ElicitationMoveKind::HiddenWarrant,
            format!("What must be true for '{claim}' to hold — what breaks if this warrant fails: {warrant_text}?"),
            "Surfaces an unspoken Toulmin warrant / open Pollock undercutter before it silently invalidates the plan.".to_string(),
            "Warrant holds; proceed on this claim", "Warrant fails; add a quick test or fallback",
            vec![arg_id.clone()], None, 1.05, evidence, assign_warrant_answers(graph, hyps, &arg_id),
        ), format!("There's an assumption underneath this plan that might not hold: {warrant_text}. If that turned out to be wrong, would you still pick this approach, or would we need a fallback? And how could we check it early, before it matters?")));
    }
    // 4. ExpandedTradeoff from the worst border state, or calibration of any
    // provisional (unconfirmed) border ceiling. Up to two distinct borders
    // are synthesised so calibration of a second provisional border can
    // ride along in the same turn bundle.
    let is_provisional = |b: &BorderStatus| graph.resource_borders.iter().find(|x| x.id == b.id).is_some_and(|x| !border_effectively_confirmed(state, x));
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
        let natural_tradeoff = if calibration {
            format!("How firm is this limit \u{2014} {} at {:.2} {}? Is that a hard ceiling we must design around, or is there room to move it? If we move it, what does that cost us, and if we hold it, what do we give up?", b.label, b.ceiling, b.unit)
        } else {
            format!("{} looks tight against its {:.2} {} ceiling given the current components. Would you rather hold the ceiling and simplify or swap something else, or raise the ceiling \u{2014} and what's the knock-on effect of that? Also worth checking: do the individual pieces actually add up to less than the ceiling, or is something hiding in the rollup?", b.label, b.ceiling, b.unit)
        };
        probes.push(with_natural(base_probe(
            format!("expanded_tradeoff-{}", slugify(&b.id)),
            ElicitationMoveKind::ExpandedTradeoff,
            question,
            rationale,
            &a_label, &b_label, vec![b.id.clone()], None, 1.0,
            evidence,
            assign_border_answers(graph, hyps, &b.id, b.ceiling),
        ), natural_tradeoff));
    }
    // 5. BoundaryScenarios from unprobed graph scenarios: veto-invariant
    // scenarios first (they are tier-0 cruxes), then the first ordinary
    // scenario \u{2014} at most ONE veto probe plus one ordinary case, so a
    // second veto cannot crowd the archetype splitter and the LLM's
    // natural opening question out of the turn bundle.
    // Confirmed (user-stated) scenarios, already-decided rejected-candidate
    // records, and near-duplicates of an already emitted scenario are never
    // re-queued (P1-4 duplicate veto spam).
    let mut scenario_order: Vec<&ScenarioTest> = graph.scenarios.iter().filter(|s| s.is_veto_invariant).collect();
    scenario_order.extend(graph.scenarios.iter().filter(|s| !s.is_veto_invariant));
    let mut scenarios_emitted = 0usize;
    let mut veto_emitted = 0usize;
    let mut emitted_scenarios: Vec<&ScenarioTest> = Vec::new();
    for sc in scenario_order {
        if scenarios_emitted >= 2 { break; }
        if sc.context == "Explicitly rejected candidate" { continue; }
        // PR #12 P1-2: AtomicFacts-derived constraint/veto scenarios are
        // never re-probed (circular confirmation garble).
        if sc.context == "AtomicFacts constraint/veto" { continue; }
        if sc.is_veto_invariant && veto_emitted >= 1 { continue; }
        if scenario_effectively_confirmed(state, sc) { continue; }
        if emitted_scenarios.iter().any(|e| scenarios_duplicate(e, sc)) { continue; }
        let base = format!("boundary_scenario-{}", slugify(&sc.id));
        if already_asked(state, &base) { continue; }
        // PR #12 P1-2 dedup: when expected_outcome merely restates the
        // stimulus ("Veto \u{2014} must hold: <stimulus>"), never embed both \u{2014}
        // that produced garbled circular re-asks. Strip the boilerplate
        // prefix from any distinct expected outcome too.
        let stim_text = truncate(&sc.stimulus, 200);
        let expected_clean = sc.expected_outcome
            .trim()
            .strip_prefix("Veto \u{2014} must hold:")
            .or_else(|| sc.expected_outcome.trim().strip_prefix("Veto - must hold:"))
            .unwrap_or(sc.expected_outcome.trim())
            .trim()
            .to_string();
        let expected_norm = scenario_norm_text(&expected_clean);
        let stim_norm = scenario_norm_text(&stim_text);
        let duplicates_stimulus = !expected_norm.is_empty()
            && (expected_norm.contains(&stim_norm) || stim_norm.contains(&expected_norm));
        let boundary_question = if duplicates_stimulus {
            format!("Boundary case: when {} \u{2014} must this hold as a veto invariant?", stim_text)
        } else {
            format!("Boundary case: when {} \u{2014} must the outcome '{}' hold as a veto invariant?", stim_text, truncate(&expected_clean, 160))
        };
        let boundary_natural = if duplicates_stimulus {
            format!("Edge case to settle: when {} \u{2014} must that always hold, or would some situation change it (and which)?", truncate(&sc.stimulus, 160))
        } else {
            format!("Edge case to settle: when {}, must we always follow through \u{2014} {} \u{2014} or would some situation change it (and which)?", truncate(&sc.stimulus, 160), truncate(&expected_clean, 160))
        };
        probes.push(with_natural(base_probe(
            base, ElicitationMoveKind::BoundaryScenario,
            boundary_question,
            format!("Kruchten +1 scenario '{}' where surviving plans may rule differently.", sc.id),
            "Must hold (veto invariant)", "Depends on context",
            vec![sc.id.clone()], None, 1.15,
            vec![format!("scenario {} context: {}", sc.id, truncate(&sc.context, 160))],
            BTreeMap::new(),
        ), boundary_natural));
        emitted_scenarios.push(sc);
        scenarios_emitted += 1;
        if sc.is_veto_invariant { veto_emitted += 1; }
    }
    // 6. SpaceSplitters over wide-open morphological dimensions.
    // Probing splits the normatively-preferred set (P1-3): soft
    // disfavor narrows what is asked next without banning feasibility.
    if let Some(field) = &graph.morphology {
        let ordered_multi_dims = graph.ordered_multi_option_dimensions();
        for d in &field.dimensions {
            if graph.morphology_commitments.locked.contains_key(&d.id) && !ordered_multi_dims.contains(&d.id) { continue; }
            let feasible_brave: Vec<String> = diag.morphology.as_ref().and_then(|m| m.brave.get(&d.id)).cloned().unwrap_or_else(|| d.options.clone());
            let brave: Vec<String> = preferred_brave_options(graph, &d.id, &feasible_brave);
            if brave.len() <= 1 { continue; }
            let split_at = brave.len().div_ceil(2);
            let side_a: Vec<String> = brave[..split_at].to_vec();
            let side_b: Vec<String> = brave[split_at..].to_vec();
            let surviving = diag.morphology.as_ref().map(|m| m.feasibility_surviving).unwrap_or(0);
            let base = splitter_probe_id(&d.id, &brave);
            if splitter_asked(state, &d.id, &brave) { continue; }
            // Archetype splitters quote the FULL archetype strings in the
            // question (labels stay option names for SBCE narrowing):
            // abstract short labels alone invite \u201croughly equal \u{2014} can't
            // tell\u201d from users with unformed preferences (observed on
            // LFM3 game runs), concrete descriptions surface latent taste.
            let question = if d.id == "archetype" {
                let detail = |opt: &str| graph.modules.iter()
                    .find(|m| m.id.starts_with("arch-") && (m.name == opt || m.purpose.starts_with(opt)))
                    .map(|m| truncate(&m.purpose, 180));
                match (side_a.first().and_then(|o| detail(o)), side_b.first().and_then(|o| detail(o))) {
                    (Some(a_text), Some(b_text)) => format!("Which option group should we explore: A = {} \u{2014} or B = {}? (A side also includes: {}; B side also includes: {})", a_text, b_text, side_a.join(" / "), side_b.join(" / ")),
                    _ => format!("Which side of '{}' ({}) should we explore: {} \u{2014} or {}?", d.label, d.id, side_a.join(" / "), side_b.join(" / ")),
                }
            } else {
                format!("Which side of '{}' ({}) should we explore: {} \u{2014} or {}?", d.label, d.id, side_a.join(" / "), side_b.join(" / "))
            };
            let natural_splitter = if d.id == "archetype" {
                let detail = |opt: &str| graph.modules.iter()
                    .find(|m| m.id.starts_with("arch-") && (m.name == opt || m.purpose.starts_with(opt)))
                    .map(|m| truncate(&m.purpose, 220));
                match (side_a.first().and_then(|o| detail(o)), side_b.first().and_then(|o| detail(o))) {
                    (Some(a_text), Some(b_text)) => format!("Here are two contrasting concrete directions so you can react to something real:\nA \u{2014} {a_text}\nB \u{2014} {b_text}\nWhich feels closer to what you want ({}) vs ({}) \u{2014} or does your own gut point somewhere else entirely? Tell me in your own words, and what would make you switch.", side_a.join("; "), side_b.join("; ")),
                    _ => format!("Here are two contrasting directions:\nA \u{2014} {}\nB \u{2014} {}\nWhich feels closer \u{2014} or does your own gut point somewhere else?", side_a.join("; "), side_b.join("; ")),
                }
            } else {
                format!("Two contrasting directions on {}:\nA \u{2014} {}\nB \u{2014} {}\nWhich feels closer \u{2014} or does your own gut point somewhere else entirely?", d.label, side_a.join("; "), side_b.join("; "))
            };
            probes.push(with_natural(base_probe(
                base,
                ElicitationMoveKind::SpaceSplitter,
                question,
                format!("Splits {} surviving morphological configurations; '{}' still has {} viable options.", surviving, d.id, brave.len()),
                &side_a.join(" / "), &side_b.join(" / "),
                vec![d.id.clone()], Some(d.id.clone()), 1.0,
                vec![format!("{d_id} brave=[{opts}]", d_id = d.id, opts = brave.join(", "))],
                assign_splitter_answers(hyps, &d.id, &side_a),
            ), natural_splitter));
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
            probes.push(with_natural(base_probe(
                base,
                ElicitationMoveKind::SpaceSplitter,
                format!("Which way on decision '{}': {} — or {}?", dec.title, side_a.join(" / "), side_b.join(" / ")),
                format!("Unresolved decision in module {} with {} candidates.", module.id, dec.candidates.len()),
                &side_a.join(" / "), &side_b.join(" / "), vec![dec.id.clone()], Some(dec.id.clone()), 1.0,
                vec![format!("decision {} candidates=[{}]", dec.id, dec.candidates.join(", "))],
                assign_splitter_answers(hyps, &dec.id, &side_a),
            ), format!("On '{}':\nA \u{2014} {}\nB \u{2014} {}\nWhich feels closer \u{2014} or does your own gut point somewhere else entirely?", dec.title, side_a.join("; "), side_b.join("; "))));
        }
    }
    // 8. Concrete archetype clash after an unsure/roughly-equal answer:
    // users with unformed constructive preferences cannot answer abstract
    // labels, but DO answer concrete contrasting situations firmly. Confront
    // the two leading archetypes at their worst realistic moment.
    {
        let last_answer = state.turn_history.last().map(|t| t.user_answer.as_str()).unwrap_or_default();
        // Task-1 scoping: uncertainty about cost/timing/sample-size is
        // fact-scoped, not global archetype uncertainty, and an already
        // confirmed (locked) archetype is never re-opened by a Turn-0
        // worst-case re-split.
        let archetype_locked = graph.morphology_commitments.locked.contains_key("archetype");
        let unsure = !archetype_locked && answer_is_globally_unsure(last_answer);
        if unsure && !already_asked(state, "boundary_scenario-concrete-archetype-clash") {
            let arch_opts: Vec<String> = graph.morphology.as_ref()
                .and_then(|f| f.dimensions.iter().find(|d| d.id == "archetype"))
                .map(|d| {
                    let brave: Vec<String> = diag.morphology.as_ref().and_then(|m| m.brave.get("archetype")).cloned().unwrap_or_else(|| d.options.clone());
                    brave.into_iter().filter(|o| d.options.contains(o)).collect()
                })
                .unwrap_or_default();
            if arch_opts.len() >= 2 {
                let full = |opt: &str| graph.modules.iter()
                    .find(|m| m.id.starts_with("arch-") && (m.name == opt || m.purpose.starts_with(opt)))
                    .map_or_else(|| opt.to_string(), |m| truncate(&m.purpose, 240));
                probes.push(with_natural(base_probe(
                    "boundary_scenario-concrete-archetype-clash".to_string(),
                    ElicitationMoveKind::BoundaryScenario,
                    format!("Concrete situation (you were unsure about the abstract labels): imagine the worst realistic moment with A \u{2014} {} \u{2014} versus the same moment with B \u{2014} {}. Which would you rather live with, what would make you quit or switch, and what must never happen in either?", full(&arch_opts[0]), full(&arch_opts[1])),
                    "Unsure/roughly-equal answer: latent preferences surface through concrete contrasting options, not abstract labels.".to_string(),
                    &arch_opts[0], &arch_opts[1], vec!["archetype".to_string()], None, 1.0,
                    vec![format!("last user answer: {}", truncate(last_answer, 200))],
                    BTreeMap::new(),
                ), format!("Imagine the worst realistic moment with A \u{2014} {} \u{2014} versus the same moment with B \u{2014} {}. Which would you rather live with, what would make you quit or switch, and what must never happen in either?", full(&arch_opts[0]), full(&arch_opts[1]))));
            }
        }
    }
    // 9. Iteration 4 coverage probes: the first gated domain-checklist
    // item still unaddressed, and the archetype-count minimum. These keep
    // STOP gated (see coverage_block_reason) while giving the user one
    // concrete thing to settle per turn instead of an abstract re-ask.
    if let Some(item) = gated_unaddressed_checklist_items(state).first().cloned() {
        let probe_id = checklist_probe_id(&item);
        if !already_asked(state, &probe_id) {
            probes.push(with_natural(base_probe(
                probe_id,
                ElicitationMoveKind::HiddenWarrant,
                format!("Domain checklist crux: {item}. Is this settled as a veto, cap, or warrant \u{2014} or still an open question to check? What would change the leading option?"),
                "Coverage gate: unaddressed general domain checklist item from Solver Brief line 5 \u{2014} confirm or probe it instead of inventing an off-target crux.".to_string(),
                "Settled \u{2014} record it as a veto, cap, or warrant",
                "Still open \u{2014} add a quick test or fallback",
                vec![], None, 1.05, vec![format!("checklist: {item}")], BTreeMap::new(),
            ), format!("One blind spot we haven't covered yet: {item}. Is that settled \u{2014} or should we keep it as an open risk to check early? What would it change about the leading plan?")));
        }
    }
    if let Some(block) = archetype_coverage_block(state)
        && !already_asked(state, "space_splitter-coverage-archetypes")
    {
        let explored = explored_archetypes(state);
        let has_arch_dim = graph.morphology.as_ref().is_some_and(|f| f.dimensions.iter().any(|d| d.id == "archetype"));
        let full = |opt: &str| graph.modules.iter()
            .find(|m| m.id.starts_with("arch-") && (m.name == opt || m.purpose.starts_with(opt)))
            .map_or_else(|| opt.to_string(), |m| truncate(&m.purpose, 200));
        let contrast = explored.iter().take(2).map(|o| full(o)).collect::<Vec<_>>().join(" \u{2014} versus \u{2014} ");
        let question = if contrast.is_empty() {
            format!("Coverage gate: {block}. Name a genuinely contrasting concrete option we have not tried, at its worst realistic moment.")
        } else {
            format!("Coverage gate: {block}. Confront {contrast} at their worst realistic moment \u{2014} and name a genuinely contrasting concrete option we have not tried, or confirm none beats these.")
        };
        probes.push(with_natural(base_probe(
            "space_splitter-coverage-archetypes".to_string(),
            ElicitationMoveKind::SpaceSplitter,
            question,
            "Coverage-gated stopping: at least 3 distinct options must be explored (or one explicitly locked after seeing alternatives) before EIG may halt.".to_string(),
            explored.first().map(String::as_str).unwrap_or("Propose a new concrete option"),
            explored.get(1).map(String::as_str).unwrap_or("Confirm no better contrasting option exists"),
            vec!["archetype".to_string()],
            has_arch_dim.then_some("archetype".to_string()),
            1.0, vec![block], BTreeMap::new(),
        ), if contrast.is_empty() {
            "Before we settle, I want one more genuinely different direction on the table. Is there a contrasting approach we haven't tried that could beat the current ones \u{2014} at its worst realistic moment \u{2014} or can we rule that out?".to_string()
        } else {
            format!("Before we settle, let me put the current directions side by side: {contrast}. Is there a genuinely contrasting approach we haven't tried that could beat these at its worst realistic moment \u{2014} or shall we rule that out and keep these alive as options?", contrast = truncate(&contrast, 420))
        }));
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
    // Task-1: a declined provisional border is never re-probed, even if
    // an LLM candidate card still targets it.
    let mut cards: Vec<ProbeCard> = candidates.into_iter()
        .filter(|c| !asked.contains(&c.id))
        .filter(|c| !c.target_ids.iter().any(|t| state.graph.declined_border_ids.contains(t)))
        .collect();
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
            let preferred = preferred_brave_options(&state.graph, dim, brave);
            if preferred.len() > 1
                && !state.graph.morphology_commitments.locked.contains_key(dim)
                && !splitter_asked(state, dim, &preferred)
            {
                return true;
            }
        }
    } else if let Some(field) = &state.graph.morphology {
        for d in &field.dimensions {
            let preferred = preferred_brave_options(&state.graph, &d.id, &d.options);
            if preferred.len() > 1
                && !state.graph.morphology_commitments.locked.contains_key(&d.id)
                && !splitter_asked(state, &d.id, &preferred)
            {
                return true;
            }
        }
    }
    for b in &state.graph.resource_borders {
        if !border_effectively_confirmed(state, b) && !already_asked(state, &format!("expanded_tradeoff-{}", slugify(&b.id))) {
            return true;
        }
    }
    for sc in &state.graph.scenarios {
        if sc.is_veto_invariant && !scenario_effectively_confirmed(state, sc) && !already_asked(state, &format!("boundary_scenario-{}", slugify(&sc.id))) {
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
    // Iteration 4 coverage cruxes: archetype-count deficit and any
    // gated domain-checklist item still unaddressed/unprobed count as
    // line-5 cruxes for stopping purposes.
    if archetype_coverage_block(state).is_some() { return true; }
    if !gated_unaddressed_checklist_items(state).is_empty() { return true; }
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
        ElicitationMoveKind::ExpandedTradeoff => probe.target_ids.iter().any(|t| state.graph.resource_borders.iter().any(|b| &b.id == t && !border_effectively_confirmed(state, b))),
        ElicitationMoveKind::BoundaryScenario => (is_stnu_probe(probe) && !state.graph.temporal_links.is_empty())
            || probe.target_ids.iter().any(|t| state.graph.scenarios.iter().any(|s| &s.id == t && s.is_veto_invariant && !scenario_effectively_confirmed(state, s))),
        ElicitationMoveKind::HiddenWarrant => probe.id.starts_with("hidden_warrant-checklist-"),
    }
}

/// Last-resort coverage probe used when every stop path is gated but no
/// synthesized/candidate probe remains: ask for the missing concrete
/// fact directly. The turn-indexed id keeps it askable on later turns
/// (each answer advances the minimum-turns coverage) without looping
/// on one identical card within the same turn.
fn emergency_coverage_probe(state: &ElicitationSessionState, reason: &str) -> ProbeCard {
    let id = format!("hidden_warrant-coverage-gate-{}", state.turn_history.len());
    let mut probe = base_probe(
        id,
        ElicitationMoveKind::HiddenWarrant,
        format!("Coverage gate before stopping: {reason}. What concrete option, veto, cap, or warrant are we still missing \u{2014} and what would change the leading plan?"),
        "Coverage-gated stopping (Iteration 4): EIG must not halt on an impoverished graph; surface the missing crux before converging.".to_string(),
        "Settled \u{2014} record the missing fact as a veto, cap, or warrant",
        "Still open \u{2014} add a quick test or a contrasting option",
        vec![], None, 1.0, vec![reason.to_string()], BTreeMap::new(),
    );
    probe.sanitize();
    with_natural(probe, format!("We're missing one concrete piece before this can settle: {reason}. What's the missing fact \u{2014} a hard limit, a number, an assumption to check, or a different approach \u{2014} and what would it change about the leading plan?"))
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
    // Iteration 4 coverage gate: EIG/behavioural stopping may never halt
    // on an impoverished graph (see coverage_block_reason).
    let coverage_reason = coverage_block_reason(state, &diag);
    let mut divergence = 0.0f64;
    let mut plan_mass: BTreeMap<String, f64> = BTreeMap::new();
    if !state.hypotheses.is_empty() {
        let obs = sanitized_observations(&state.hypotheses, &state.observations());
        if let Ok(weights) = posterior_weights(&state.hypotheses, &obs, ElicitationConfig::default().min_likelihood) {
            let stopping: StoppingDecision = behavioral_divergence(&state.hypotheses, &weights, ElicitationConfig::default().divergence_tolerance);
            divergence = stopping.divergence;
            plan_mass = stopping.plan_mass.clone();
            state.divergence = Some(divergence);
            if stopping.halt && (unprobed_cruxes || coverage_reason.is_some()) {
                // STOP suppressed: core dimensions or provisional borders
                // remain unprobed, or the coverage gate blocks (archetype
                // count / minimum turns / checklist); fall through to
                // normal selection below.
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
                    diagnostic.retain(|p| !p.target_ids.iter().any(|t| state.graph.declined_border_ids.contains(t)));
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
    } else if let Some(m) = &diag.morphology && !m.feasibility_count_capped && m.feasibility_surviving == 1 && !unprobed_cruxes && coverage_reason.is_none() {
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
        candidates.retain(|p| !p.target_ids.iter().any(|t| state.graph.declined_border_ids.contains(t)));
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
        if let Some(reason) = &coverage_reason {
            // Coverage-gated STOP: no candidate remains but the graph is
            // still impoverished — ask for the missing fact directly
            // instead of halting (Iteration 4).
            let emergency = emergency_coverage_probe(state, reason);
            return finish_probe_selection(state, emergency.clone(), vec![emergency], divergence, plan_mass);
        }
        let reason = "No remaining candidate probes: surviving space is fully probed or forced.".to_string();
        return finish_stop_selection(state, reason, ranked, divergence, plan_mass);
    }
    if !unprobed_cruxes && coverage_reason.is_none() && !state.hypotheses.is_empty() && ranked[0].plan_eig_bits.is_some_and(|e| e < MIN_PLAN_EIG_BITS) {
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

#[allow(dead_code)] // exercised by unit tests; production paths use the probe-aware form
fn derive_choice(answer: &str) -> (ExpandedChoice, Option<String>, Option<String>) {
    derive_choice_with_probe(answer, None)
}

/// Public classifier (PR #15): map a free-text answer to its expanded
/// choice, using the pending probe's option labels when available so
/// "I lean toward <option>" matches the specific side instead of
/// collapsing into indifference.
pub fn classify_answer_choice(answer: &str, probe: Option<&ProbeCard>) -> ExpandedChoice {
    derive_choice_with_probe(answer, probe).0
}

/// Explicit confidence-strength keyword in free text, when the user
/// actually stated one (`strongly`, `10x`, `decisive`, `noticeable`,
/// `3x`, `even odds`/`1x`). Plain prose with no such keyword yields
/// `None` — freeform answers carry NO fabricated strength badge.
///
/// P1-B (Round 3): matching is on WHOLE ASCII words only, never
/// substrings — `indecisive` must not match `decisive`, `Armstrong`
/// must not match `strong` — and a keyword negated within the two
/// preceding words (`not strong`, `not decisive`) does not count.
pub fn explicit_strength_from_text(answer: &str) -> Option<RelativeOddsBand> {
    let normalized = answer.replace('\u{00d7}', "x").to_ascii_lowercase();
    let tokens: Vec<&str> = normalized.split(|c: char| !(c.is_ascii_alphanumeric() || c == '+')).filter(|t| !t.is_empty()).collect();
    let negated = |idx: usize| -> bool {
        tokens[idx.saturating_sub(2)..idx].iter().any(|t| matches!(*t, "not" | "no" | "never" | "isn" | "nt"))
    };
    let stated = |needles: &[&str]| -> bool {
        tokens.iter().enumerate().any(|(i, t)| needles.contains(t) && !negated(i))
    };
    if stated(&["decisive", "decisively", "30x", "30+"]) {
        Some(RelativeOddsBand::Decisive30xPlus)
    } else if stated(&["strong", "strongly", "10x"]) {
        Some(RelativeOddsBand::Strong10x)
    } else if stated(&["noticeable", "noticeably", "3x"]) {
        Some(RelativeOddsBand::Noticeable3x)
    } else if stated(&["1x"]) || tokens.windows(2).enumerate().any(|(i, w)| w == ["even", "odds"] && !negated(i + 1)) {
        Some(RelativeOddsBand::Even1x)
    } else {
        None
    }
}

/// Strength to store for one answered probe: recognized expanded
/// choices keep the default noticeable band; plain freeform prose
/// carries `None` unless the user explicitly stated a strength
/// keyword (never a fabricated `noticeable (3x)` on freeform text).
pub fn strength_for_answer(choice: ExpandedChoice, answer: &str) -> Option<RelativeOddsBand> {
    if choice == ExpandedChoice::FreeformResponse {
        explicit_strength_from_text(answer)
    } else {
        Some(RelativeOddsBand::Noticeable3x)
    }
}

fn probe_side_labels(label: &str) -> Vec<String> {
    label.split(" / ").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn label_match_score(text: &str, label: &str) -> f64 {
    if option_mentioned_in(text, label) { return 100.0; }
    let label_tokens = significant_fact_tokens(label);
    if label_tokens.is_empty() { return 0.0; }
    let text_tokens = fact_token_set(text);
    let covered = label_tokens.iter().filter(|t| text_tokens.contains(*t)).count();
    if covered == 0 { 0.0 } else { covered as f64 / label_tokens.len() as f64 * 10.0 }
}

fn derive_choice_with_probe(answer: &str, probe: Option<&ProbeCard>) -> (ExpandedChoice, Option<String>, Option<String>) {
    let lower = answer.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let prefers = |letter: &str| -> bool {
        tokens.windows(2).any(|w| w[0] == "prefer" && w[1] == letter)
            || tokens.iter().any(|t| **t == format!("prefer{letter}"))
    };
    if lower.contains("roughly equal") || lower.contains("both acceptable") || lower.contains("both fine") || lower.contains("either is fine") { return (ExpandedChoice::RoughlyEqual, None, None); }
    if lower.contains("depends") { return (ExpandedChoice::DependsOn, Some(answer.to_string()), None); }
    if lower.contains("defer") || lower.contains("don't know") || lower.contains("do not know") || lower.contains("spike") { return (ExpandedChoice::DeferToSpike, None, Some(answer.to_string())); }
    if prefers("b") { return (ExpandedChoice::PreferB, None, None); }
    if prefers("a") { return (ExpandedChoice::PreferA, None, None); }
    // PR #15 lean/choice verbs + option-name tokens: "I lean toward
    // the redundant relay design" must name THAT option (PreferA/B when
    // the pending probe carries it as a side), never "Roughly equal".
    if let Some(p) = probe {
        let side_score = |text: &str, label: &str| -> f64 {
            probe_side_labels(label).iter().map(|l| label_match_score(text, l)).fold(0.0f64, f64::max)
        };
        const LEAN_PHRASES: &[&str] = &["lean toward", "lean towards", "leaning toward", "leaning towards", "leaning to", "lean to", "leaning", "lean", "favoring", "favouring", "favor", "favour", "prefer", "choose", "choosing", "pick", "go with", "going with", "opt for", "opting for", "settle on", "side with"];
        let mut best_lean: Option<(usize, usize)> = None; // (byte idx, phrase len)
        for phrase in LEAN_PHRASES {
            if let Some(idx) = lower.find(phrase) && best_lean.is_none_or(|(b, _)| idx < b) {
                best_lean = Some((idx, phrase.len()));
            }
        }
        let score_pair = |text: &str| (side_score(text, &p.option_a_label), side_score(text, &p.option_b_label));
        let pick = |sa: f64, sb: f64| -> Option<ExpandedChoice> {
            if sa > sb && sa >= 6.0 { Some(ExpandedChoice::PreferA) }
            else if sb > sa && sb >= 6.0 { Some(ExpandedChoice::PreferB) }
            else { None }
        };
        if let Some((idx, len)) = best_lean {
            let tail = &lower[idx + len..];
            let tail = tail.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '\u{2014}'));
            let mut end = tail.len();
            for sep in [".", ";", " over ", " rather than ", " instead of ", " instead", " vs ", " versus "] {
                if let Some(pos) = tail.find(sep) { end = end.min(pos); }
            }
            let leaned = tail[..end].trim();
            let (sa, sb) = score_pair(leaned);
            if let Some(choice) = pick(sa, sb) { return (choice, None, None); }
        }
        // Bare option-name mention anywhere in the answer.
        let (sa, sb) = score_pair(&lower);
        if let Some(choice) = pick(sa, sb) { return (choice, None, None); }
    }
    // PR #15 fallback: unrecognized free text is FREEFORM (raw answer
    // preserved), never fabricated into "Roughly equal" indifference.
    if answer.trim().is_empty() {
        (ExpandedChoice::FreeformResponse, None, None)
    } else {
        (ExpandedChoice::FreeformResponse, Some(answer.to_string()), None)
    }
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
    let (choice, _, _) = derive_choice_with_probe(answer, Some(probe));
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

/// Hard veto/rejection language is the ONLY splitter-answer signal
/// that may permanently eliminate options (Task-1 P1-3). A bare
/// PreferA/PreferB is a soft, revisable preference.
fn splitter_hard_rejection_language(answer: &str) -> bool {
    let lower = answer.to_ascii_lowercase();
    ["veto", "never", "rule out", "ruled out", "impossible", "forbidden"]
        .iter()
        .any(|k| lower.contains(k))
}

/// Options carrying a Normative singleton nogood (soft disfavor from a
/// splitter preference). Normative rules never prune feasibility
/// (Ritchey): these options stay brave/viable and combinable.
fn normative_disfavored_options(graph: &ProspectGraph) -> BTreeSet<(String, String)> {
    graph
        .morphology_commitments
        .nogoods
        .iter()
        .filter(|ng| ng.layer == ConsistencyLayer::Normative && ng.options.len() == 1)
        .map(|ng| (ng.options[0].dimension.clone(), ng.options[0].option.clone()))
        .collect()
}

/// The brave set narrowed by normative disfavor only — used for
/// splitter *probing* (what to ask next), never for feasibility.
fn preferred_brave_options(graph: &ProspectGraph, dim: &str, brave: &[String]) -> Vec<String> {
    let disfavored = normative_disfavored_options(graph);
    if disfavored.is_empty() {
        return brave.to_vec();
    }
    let preferred: Vec<String> = brave
        .iter()
        .filter(|o| !disfavored.contains(&(dim.to_string(), (*o).clone())))
        .cloned()
        .collect();
    if preferred.is_empty() { brave.to_vec() } else { preferred }
}

/// Apply set-based narrowing: a single-option chosen side becomes a
/// (relaxable) lock. A multi-option chosen side WITHOUT explicit hard
/// veto/rejection language records only Normative soft disfavor
/// against the other side — never permanent Empirical exclusions —
/// so unchosen ideas stay revisitable/combinable; probing continues
/// over the normatively-preferred set via [`preferred_brave_options`].
/// Explicit hard language ("veto"/"never"/"rule out"/"impossible"/
/// "forbidden") keeps the old Empirical elimination.
fn apply_splitter_narrowing(state: &mut ElicitationSessionState, dim: &str, chosen: &[String], other: &[String], probe_id: &str, answer: &str) -> Vec<String> {
    let is_morph_dim = state.graph.morphology.as_ref().is_some_and(|f| f.dimensions.iter().any(|d| d.id == dim));
    if is_morph_dim {
        if chosen.len() == 1 {
            state.graph.morphology_commitments.locked.insert(dim.to_string(), chosen[0].clone());
            return vec![format!("lock+ {dim}={} (splitter narrowed to one option)", chosen[0])];
        }
        state.graph.morphology_commitments.locked.remove(dim);
        let hard = splitter_hard_rejection_language(answer);
        let mut notes = Vec::new();
        for opt in other {
            let (layer, reason) = if hard {
                (
                    ConsistencyLayer::Empirical,
                    format!("Eliminated by {probe_id}: user explicitly ruled this option out"),
                )
            } else {
                (
                    ConsistencyLayer::Normative,
                    format!("Softly disfavored by {probe_id}: user preferred the other side of the splitter (revisitable, not ruled out)"),
                )
            };
            let nogood = NaryIncompatibility {
                options: vec![ChoiceRef { dimension: dim.to_string(), option: opt.clone() }],
                layer,
                reason,
            };
            if !state.graph.morphology_commitments.nogoods.contains(&nogood) {
                state.graph.morphology_commitments.nogoods.push(nogood);
            }
            if hard {
                notes.push(format!("eliminate {dim}={opt} (explicit hard rejection; {chosen:?} still viable, none locked)"));
            } else {
                notes.push(format!("disfavor {dim}={opt} (soft normative preference; {chosen:?} preferred, none locked, option still viable)"));
            }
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
    // Elicitation v2: an AtomicFacts natural-language question counts as
    // addressed when the answer or the translated facts engage at least
    // two of its significant tokens (e.g. the dietary question answered
    // by a list of vetoes recorded as constraints/rejections). Without
    // this, a bundled atomic question the user plainly answered would be
    // re-asked next turn and burn the budget.
    // Iteration 4: checklist/coverage probes count as addressed when the
    // answer or translated facts either add an archetype dimension or
    // engage at least two significant tokens of the probe evidence text
    // (the checklist item / coverage deficit), mirroring llm_atomic-.
    if probe.id.starts_with("hidden_warrant-checklist-") || probe.id == "space_splitter-coverage-archetypes" {
        if diff.dimensions_add.iter().any(|d| d.id == "archetype") { return true; }
        let mut hay = answer.to_ascii_lowercase();
        for s in diff.scenarios_add.iter().flat_map(|s| [s.stimulus.clone(), s.expected_outcome.clone()])
            .chain(diff.arguments_add.iter().flat_map(|a| {
                let mut parts = vec![a.argument.claim.clone(), a.argument.warrant.clone()];
                parts.extend(a.argument.undercutters.iter().cloned());
                parts.extend(a.argument.grounds.iter().cloned());
                parts
            }))
            .chain(diff.dimensions_add.iter().flat_map(|d| d.options.iter().cloned()))
            .chain(diff.non_goals_add.iter().cloned())
            .chain(diff.notes.iter().cloned())
            .chain(diff.borders_add.iter().chain(diff.borders_update.iter()).flat_map(|b| [b.id.clone(), b.label.clone()]))
        {
            hay.push(' ');
            hay.push_str(&s.to_ascii_lowercase());
        }
        let evidence_text = probe.solver_evidence.join(" ");
        let hits = significant_fact_tokens(&evidence_text).iter().filter(|t| hay.contains(t.as_str())).count();
        if hits >= 2 { return true; }
    }
    if probe.id.starts_with("llm_atomic-") {
        let mut hay = answer.to_ascii_lowercase();
        for s in diff.scenarios_add.iter().flat_map(|s| [s.stimulus.clone(), s.expected_outcome.clone()])
            .chain(diff.arguments_add.iter().flat_map(|a| {
                let mut parts = vec![a.argument.claim.clone(), a.argument.warrant.clone()];
                parts.extend(a.argument.undercutters.iter().cloned());
                parts.extend(a.argument.grounds.iter().cloned());
                parts
            }))
            .chain(diff.non_goals_add.iter().cloned())
            .chain(diff.notes.iter().cloned())
            .chain(diff.incompatibilities_add.iter().map(|r| r.reason.clone()))
            .chain(diff.nogoods_add.iter().map(|n| n.reason.clone()))
            .chain(diff.borders_add.iter().chain(diff.borders_update.iter()).flat_map(|b| [b.id.clone(), b.label.clone()]))
        {
            hay.push(' ');
            hay.push_str(&s.to_ascii_lowercase());
        }
        let hits = significant_fact_tokens(&probe.question).iter().filter(|t| hay.contains(t.as_str())).count();
        if hits >= 2 { return true; }
    }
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
            probe.target_ids.iter().any(|t| diff.borders_decline.contains(t))
                || diff.borders_add.iter().chain(diff.borders_update.iter()).any(|b| probe.target_ids.contains(&b.id))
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
    // Task-1 raw-answer detection (deterministic, before the LLM diff is
    // applied): an explicit positive cap un-declines its border; a
    // rejection of provisional guessed limits ("not my limits", "no fixed
    // budget/deadline", "who set $500?") declines those borders; and a
    // "both, in order" / "first ... then ..." sequence across known
    // check/control options becomes the ordered-check list verbatim.
    // Scoped uncertainty about cost/timing is neither a decline nor a
    // global unsure signal here.
    let clear_notes = apply_positive_cap_decline_rules(&mut state.graph, answer, &mut diff);
    diff.notes.extend(clear_notes);
    for id in declined_border_ids_in_text(&state.graph, answer) {
        if !diff.borders_decline.contains(&id) {
            diff.borders_decline.push(id);
        }
    }
    let detected_ordered: Vec<OrderedCheck> = {
        let mut det_candidates: Vec<(String, String)> = Vec::new();
        if let Some(field) = &state.graph.morphology {
            for d in &field.dimensions {
                for o in &d.options {
                    let pair = (d.id.clone(), o.clone());
                    if !det_candidates.contains(&pair) {
                        det_candidates.push(pair);
                    }
                }
            }
        }
        for d in &diff.dimensions_add {
            for o in &d.options {
                let pair = (d.id.clone(), o.clone());
                if !det_candidates.contains(&pair) {
                    det_candidates.push(pair);
                }
            }
        }
        let mut detected = detect_ordered_checks_from_text(answer, &det_candidates, pending.as_ref(), &state.graph.morphology_commitments.locked);
        if detected.len() < 2 {
            // The bare-both steps may belong to a bundled probe rather
            // than the primary pending probe.
            for bundled in state.pending_probe_bundle.iter() {
                let seq = detect_ordered_checks_from_text(answer, &det_candidates, Some(bundled), &state.graph.morphology_commitments.locked);
                if seq.len() >= 2 {
                    detected = seq;
                    break;
                }
            }
        }
        detected
    };
    if detected_ordered.len() >= 2 {
        filter_diff_for_ordered_checks(&mut diff, &detected_ordered);
    }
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
    let (choice, depends, spike) = derive_choice_with_probe(answer, pending.as_ref());
    // Set-based narrowing (SBCE): a PreferA/PreferB answer to a splitter
    // with a multi-option side must not be collapsed to a premature single
    // lock by the LLM diff. Strip any such lock and narrow deterministically.
    let mut narrowing = splitter_narrowing_plan(state, pending.as_ref(), choice);
    // An ordered sequence spanning multiple options on the splitter's
    // dimension must not be collapsed by narrowing (that is the
    // single-choice cross-out ordered checks exist to prevent).
    if let Some((dim, _, _)) = &narrowing {
        let selected = ordered_selected_refs(&detected_ordered);
        let spanned: BTreeSet<&str> = selected.iter().map(|(d, _)| d.as_str()).collect();
        let multi_on_dim = selected.iter().filter(|(d, _)| d == dim).count() >= 2;
        if spanned.contains(dim.as_str()) && multi_on_dim {
            narrowing = None;
        }
    }
    if let Some((dim, _, _)) = &narrowing { diff.locked_add.remove(dim); }
    let mut summary = apply_diff(state, &diff);
    if let Some((dim, chosen, other)) = &narrowing {
        let probe_id = pending.as_ref().map(|p| p.id.as_str()).unwrap_or("splitter");
        summary.extend(apply_splitter_narrowing(state, dim, chosen, other, probe_id, answer));
    }
    if detected_ordered.len() >= 2 {
        summary.extend(remove_crossouts_for_ordered_checks(&mut state.graph, &detected_ordered));
        state.graph.ordered_checks = detected_ordered.clone();
        summary.push(format!("ordered_checks detected from answer ({})", detected_ordered.len()));
    }
    // PR #15: every applied turn is a persisted session mutation and
    // advances the shared revision guard (CLI/Studio/MCP continuity).
    state.bump_revision();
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
            strength: strength_for_answer(choice, answer), depends_condition: depends,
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
    // Task 3: the recorded answer (probe history, narrowing locks,
    // ordered checks) lands on the spatial board before diagnostics.
    sync_board_from_graph(&mut state.graph);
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
            crux_checklist: vec![],
            scouts: BTreeMap::new(), compilers: BTreeMap::new(),
        }
    }

    fn arg(id: &str, undercutters: &[&str], supports: Vec<ChoiceRef>) -> ArgumentNode {
        ArgumentNode { id: id.to_string(), claim: format!("claim {id}"), grounds: vec![], warrant: String::new(), rebutters: vec![], undercutters: undercutters.iter().map(|s| s.to_string()).collect(), supports }
    }

    fn module(id: &str, draw: f64, args: Vec<ArgumentNode>) -> Module {
        let mut draws = BTreeMap::new();
        if draw > 0.0 { draws.insert("bom_usd".to_string(), CredalInterval::new(draw, draw + 1.0, "USD").unwrap()); }
        Module { id: id.to_string(), name: id.to_string(), purpose: String::new(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: args, resource_draws: draws, parent_ideas: vec![]  }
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
            scenarios: vec![], probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), 
         board_messages: vec![], }
    }

    fn empty_graph() -> ProspectGraph {
        ProspectGraph { id: "empty".to_string(), title: "Empty".to_string(), domain_id: "general".to_string(), vision_statement: String::new(), non_goals: vec![], phase: WorkspacePhase::PossibilitySpace, modules: vec![], seams: vec![], resource_borders: vec![], morphology: None, morphology_commitments: MorphologyCommitments::default(), temporal_links: vec![], scenarios: vec![], probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default()  , board_messages: vec![], }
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
        assert!(prompt.contains("3-4 lines"), "{prompt}");
        assert!(prompt.contains("genuinely distinct viable"), "{prompt}");
        assert!(prompt.contains("FOIL: <candidate>"), "{prompt}");
        assert!(prompt.contains("DIM: <dimension name>"), "{prompt}");
        assert!(prompt.contains("gut leaning"), "{prompt}");
        assert!(prompt.contains("USER-CONFIRMED") || prompt.contains("SETTLED"), "{prompt}");
        assert!(prompt.contains("contrarian wildcard"), "{prompt}");
        assert!(prompt.contains("ASK (2-3 lines)"), "{prompt}");
        assert!(prompt.contains("hidden vetoes"), "{prompt}");
        assert!(prompt.contains("Micro-DSL lines (one directive per line"), "{prompt}");
        assert!(prompt.contains("ARCHETYPE: <concrete option A>"), "{prompt}");
        assert!(prompt.contains("CAP: <metric> <= <num> <unit> HARD"), "{prompt}");
        assert!(prompt.contains("DELTA ONLY"), "{prompt}");
        assert!(!prompt.contains("dimensions_add"), "Turn-0 prompt must not ask for nested GraphDiff: {prompt}");
        assert!(!prompt.contains("AtomicFacts JSON keys"), "Turn-0 prompt must request Micro-DSL only, not JSON: {prompt}");
        assert!(!prompt.contains("USD HARD max"), "v3 prompt must use '<num> <unit> HARD' with no trailing max text: {prompt}");
        assert!(prompt.contains("Return ONLY Micro-DSL lines"));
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
        // P1-2: brief line 2 state derives from the lock-respecting booked
        // total (30.5 lower > 30 ceiling) -> Overrun, not TailRisk.
        assert!(prompt.contains("Overrun"), "{prompt}");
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
        // lock and record only Normative soft disfavor on the other side
        // (Task-1 P1-3: PreferA is a revisable preference, not a ban).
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
        // No premature lock; other side softly disfavored via Normative
        // singleton nogoods only - never Empirical bans.
        assert!(!state.graph.morphology_commitments.locked.contains_key("cell"), "locked: {:?}", state.graph.morphology_commitments.locked);
        let disfavored: Vec<String> = state.graph.morphology_commitments.nogoods.iter().flat_map(|n| n.options.iter().map(|c| c.option.clone())).collect();
        assert!(disfavored.contains(&"b1".to_string()) && disfavored.contains(&"b2".to_string()), "nogoods: {:?}", state.graph.morphology_commitments.nogoods);
        assert!(state.graph.morphology_commitments.nogoods.iter().all(|n| n.layer == ConsistencyLayer::Normative), "soft disfavor must be Normative, not Empirical: {:?}", state.graph.morphology_commitments.nogoods);
        // Diagnostics: feasibility brave still treats BOTH sides as viable
        // (Ritchey separation); probing narrows via the preferred set.
        let brave = &state.diagnostics.as_ref().unwrap().morphology.as_ref().unwrap().brave["cell"];
        assert_eq!(brave, &vec!["a1".to_string(), "a2".to_string(), "b1".to_string(), "b2".to_string()]);
        assert_eq!(preferred_brave_options(&state.graph, "cell", brave), vec!["a1".to_string(), "a2".to_string()]);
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
        // P2/PR #15: unparseable free text is never fabricated into
        // PreferA — nor into fake indifference; it is FREEFORM.
        assert_eq!(derive_choice("the flux capacitor looks shiny").0, ExpandedChoice::FreeformResponse);
        assert_eq!(derive_choice("I lean toward the redundant relay design").0, ExpandedChoice::FreeformResponse, "no probe context: lean stays freeform, not roughly-equal");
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
        // PreferA side = [li_socl2, lipo]; coin/wifi only NORMATIVELY
        // disfavored (P1-3), none locked, feasibility brave intact.
        let third = apply_turn(&mut state, "PreferA", GraphDiff::default());
        assert!(!state.graph.morphology_commitments.locked.contains_key("cell"));
        assert!(state.graph.morphology_commitments.nogoods.iter().filter(|n| n.options.iter().any(|o| o.option == "coin")).all(|n| n.layer == ConsistencyLayer::Normative));
        let brave = &state.diagnostics.as_ref().unwrap().morphology.as_ref().unwrap().brave["cell"];
        assert_eq!(brave, &vec!["li_socl2".to_string(), "lipo".to_string(), "coin".to_string(), "wifi_cell".to_string()]);
        // The normatively-preferred 2-option set gets RE-SPLIT (new
        // asked-key over the preferred set), not skipped.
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
    fn prompt_contracts_require_caps_temporal_windows_and_atomicfacts_constraints() {
        let p = pack();
        let t0 = build_turn0_prompt("Design a sensor with a fabrication lead window", "hardware-design", Some(&p));
        assert!(t0.contains("CAP:"), "{t0}");
        assert!(t0.contains("<min>..<max> <unit>"), "window placeholder: {t0}");
        assert!(!t0.contains("14-28"), "hardware few-shot numbers must not leak into prompts: {t0}");
        assert!(t0.contains("REJECT:"), "{t0}");
        assert!(t0.contains("WARRANT:"), "{t0}");
        assert!(t0.contains("assumes"), "{t0}");
        assert!(t0.contains("VETO:"), "{t0}");
        assert!(!t0.contains("dimensions_add"), "{t0}");
        let mut state = ElicitationSessionState::new(conflict_graph(), "sensor");
        state.hypotheses = vec![hyp_of("h1", "radio=lora")];
        let tp = build_turn_prompt(&state, "Guest Maya has a severe peanut allergy, budget is $60 max");
        assert!(tp.contains("CONVERSATION TRANSCRIPT (full)"), "{tp}");
        assert!(tp.contains("SOLVER DIAGNOSTIC BRIEF (exactly 5 lines"), "{tp}");
        assert!(tp.contains("Conflicts:"), "brief line 1 in: {tp}");
        assert!(tp.contains("never leave a stated fact as prose only"), "{tp}");
        assert!(tp.contains("CAP (<metric> <= <num> <unit> HARD)"), "{tp}");
        assert!(tp.contains("REJECT (<candidate>"), "{tp}");
        assert!(tp.contains("brief lines 1-3"), "{tp}");
        assert!(tp.contains("brief line 4"), "{tp}");
        assert!(tp.contains("brief line 5"), "{tp}");
        assert!(tp.contains("concrete contrasting archetypes"), "{tp}");
        assert!(!tp.contains("dimensions_add"), "{tp}");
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
            conflict_certificate: None,
            squeezed_contingencies: vec![crate::solvers::stnu::SqueezedContingency { link_id: "fab".to_string(), declared: (10.0, 24.0), allowed: (10.0, 17.0), source_text: String::new(), unit: String::new() }],
            wait_rules: vec![],
            tightened_bounds: vec![],
            deadline_slacks: vec![],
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

    fn hardware_facts() -> AtomicFacts {
        AtomicFacts {
            archetypes: vec![
                "Li-SOCl2 + hybrid cap + off-shelf carrier :: primary cell buffers LoRa bursts on a dev carrier :: $18 USD".to_string(),
                "LiFePO4 solar + custom 2-layer board :: rechargeable with solar trickle :: board lead time risk".to_string(),
                "BLE mesh + solar gateway :: cheap nodes relay via a gateway :: spacing risk".to_string(),
            ],
            constraints_or_vetoes: vec![
                "Must survive -20C winter nights without brownout".to_string(),
                "Custom PCBA fabrication lead time is 14-28 days".to_string(),
                "No cellular modem in Rev 1".to_string(),
            ],
            caps_or_borders: vec!["$30 USD HARD max unit BOM".to_string(), "42 days HARD pilot deadline".to_string()],
            rejected_with_reason: vec![
                "Wi-Fi radio :: cannot cover 20 acres on battery".to_string(),
                "BLE mesh + solar gateway :: spacing over 80m eliminates this archetype".to_string(),
            ],
            dimensions: vec![], foils: vec![],
            unspoken_warrants: vec!["Li-SOCl2 life holds ONLY IF hybrid cap buffers passivation dip ; spike: measure dip at -20C after 90 days".to_string()],
            next_questions: vec![
                "What temperature extremes must the node survive?".to_string(),
                "Which matters more, keeping the $30 budget or hitting the deadline?".to_string(),
            ],
            costs: vec![], draws: vec![], incompatibilities: vec![], ordered_checks: vec![],
        }
    }

    #[test]
    fn atomic_facts_translate_to_dimensions_borders_temporal_warrants_and_rejections() {
        let p = pack();
        let seed = seed_session_graph(Some(&p), "hardware-design", "outdoor sensor");
        let diff = facts_to_diff(&hardware_facts(), &seed);
        // Archetypes -> dimension + modules + hypotheses + $-derived cost.
        let arch = diff.dimensions_add.iter().find(|d| d.id == "archetype").expect("archetype dimension");
        assert_eq!(arch.options.len(), 3, "{arch:?}");
        assert!(arch.options[0].contains("Li-SOCl2"), "{arch:?}");
        assert!(diff.modules_add.iter().any(|m| m.id.starts_with("arch-") && m.purpose.contains("Li-SOCl2")), "{:?}", diff.modules_add);
        assert_eq!(diff.hypotheses_add.len(), 3);
        assert!(diff.hypotheses_add[0].winning_plan.contains("archetype="));
        let cost = diff.option_costs_add.iter().find(|c| c.option.contains("Li-SOCl2")).expect("archetype option cost");
        assert_eq!(cost.border_id, "unit_bom_usd");
        assert!((cost.lower - 12.6).abs() < 1e-9 && (cost.upper - 18.0).abs() < 1e-9, "{cost:?}");
        // Caps -> borders reusing the seeded pack borders by unit.
        let bom = diff.borders_add.iter().find(|b| b.id == "unit_bom_usd").expect("bom border");
        assert_eq!(bom.ceiling, 30.0);
        assert!(bom.hard_limit && bom.unit == "USD");
        let sched = diff.borders_add.iter().find(|b| b.id == "schedule_days").expect("schedule border");
        assert_eq!(sched.ceiling, 42.0);
        assert!(sched.unit == "days");
        // Lead-time constraint -> STNU temporal link with the parsed range.
        let link = diff.temporal_links_add.iter().find(|l| l.lower == 14.0 && l.upper == 28.0).expect("fab temporal link");
        assert_eq!(link.kind, LinkKind::Contingent, "{link:?}");
        // Veto constraint -> veto scenario; exclusion -> non-goal.
        assert!(diff.scenarios_add.iter().any(|s| s.is_veto_invariant && s.stimulus.contains("-20C")), "{:?}", diff.scenarios_add);
        assert!(diff.non_goals_add.iter().any(|n| n.contains("cellular")), "{:?}", diff.non_goals_add);
        // Warrant -> Toulmin argument with spike undercutter.
        let warg = diff.arguments_add.iter().find(|a| a.module_id == "warrants_and_spikes").expect("warrant argument");
        assert!(warg.argument.warrant.contains("passivation"), "{:?}", warg.argument);
        assert!(warg.argument.undercutters.iter().any(|u| u.contains("measure dip")), "{:?}", warg.argument);
        // Rejected -> explicit argument + single-option elimination for the
        // archetype named verbatim.
        assert!(diff.arguments_add.iter().any(|a| a.module_id == "rejected_options" && a.argument.claim.starts_with("Rejected: Wi-Fi")), "{:?}", diff.arguments_add);
        assert!(diff.nogoods_add.iter().any(|n| n.options.len() == 1 && n.options[0].option.contains("BLE mesh")), "{:?}", diff.nogoods_add);
        // Next questions -> classified llm_atomic probes.
        assert!(diff.probes.iter().any(|pr| pr.id.starts_with("llm_atomic-") && pr.kind == ElicitationMoveKind::HiddenWarrant), "{:?}", diff.probes);
        assert!(diff.probes.iter().any(|pr| pr.kind == ElicitationMoveKind::ExpandedTradeoff), "{:?}", diff.probes);
        // Turn-0 facts must never lock an archetype before the user speaks.
        assert!(diff.locked_add.is_empty(), "{diff:?}");
    }

    #[test]
    fn atomic_turn0_session_bundles_archetype_splitter_and_atomic_question() {
        let p = pack();
        let seed = seed_session_graph(Some(&p), "hardware-design", "outdoor sensor");
        let diff = facts_to_diff(&hardware_facts(), &seed);
        let state = init_session("outdoor sensor", Some(p.clone()), diff).unwrap();
        assert_eq!(state.hypotheses.len(), 3, "archetype hypotheses");
        let bundle = &state.pending_probe_bundle;
        assert!(bundle.iter().any(|pr| pr.kind == ElicitationMoveKind::SpaceSplitter && pr.target_dimension.as_deref() == Some("archetype")), "bundle: {bundle:?}");
        assert!(bundle.iter().any(|pr| pr.id.starts_with("llm_atomic-")), "atomic question not in first bundle: {bundle:?}");
        assert!(state.graph.scenarios.iter().any(|s| s.stimulus.contains("-20C")));
        assert!(state.graph.resource_borders.iter().any(|b| b.id == "unit_bom_usd" && b.ceiling == 30.0));
        assert!(state.graph.temporal_links.iter().any(|l| l.lower == 14.0 && l.upper == 28.0));
    }

    #[test]
    fn atomic_turn_records_user_vetoes_rejections_and_confirms_scenario() {
        let p = pack();
        let seed = seed_session_graph(Some(&p), "hardware-design", "outdoor sensor");
        let mut state = init_session("outdoor sensor", Some(p), facts_to_diff(&hardware_facts(), &seed)).unwrap();
        let answer = "Maya has a severe peanut allergy \u{2014} no peanuts anywhere, and Thai peanut curry is out";
        let facts2 = AtomicFacts {
            archetypes: vec![],
            constraints_or_vetoes: vec!["Guest Maya has a severe peanut allergy \u{2014} no peanuts anywhere".to_string()],
            caps_or_borders: vec![],
            rejected_with_reason: vec!["Thai peanut curry :: peanut allergy veto".to_string()],
            unspoken_warrants: vec![],
            dimensions: vec![], foils: vec![],
            next_questions: vec!["Does anyone else have a hard dietary veto?".to_string()],
            costs: vec![], draws: vec![], incompatibilities: vec![], ordered_checks: vec![],
        };
        let diff2 = facts_to_diff(&facts2, &state.graph);
        let _ = apply_turn(&mut state, answer, diff2);
        assert!(state.graph.scenarios.iter().any(|s| s.stimulus.contains("peanut allergy")), "{:?}", state.graph.scenarios);
        assert!(state.graph.modules.iter().flat_map(|m| &m.arguments).any(|a| a.claim.contains("Thai peanut curry")), "rejected argument missing");
        let peanut_ids: Vec<&str> = state.graph.scenarios.iter().filter(|s| s.stimulus.contains("peanut allergy")).map(|s| s.id.as_str()).collect();
        assert!(peanut_ids.iter().any(|id| state.confirmed_scenario_ids.iter().any(|c| c == id)), "user-stated veto not confirmed: {:?} vs {:?}", peanut_ids, state.confirmed_scenario_ids);
    }

    #[test]
    fn solver_brief_is_exactly_five_lines_and_grounded_in_diagnostics() {
        let mut state = ElicitationSessionState::new(conflict_graph(), "sensor");
        state.hypotheses = vec![hyp_of("h1", "radio=lora")];
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let brief = build_solver_brief(&state, &diag);
        let lines: Vec<&str> = brief.lines().collect();
        assert_eq!(lines.len(), 5, "{brief}");
        assert!(lines[0].starts_with("Conflicts:"), "{brief}");
        assert!(lines[1].starts_with("Borders:"), "{brief}");
        assert!(lines[2].starts_with("STNU:"), "{brief}");
        assert!(lines[3].starts_with("Warrants/arguments:"), "{brief}");
        assert!(lines[4].starts_with("Unprobed:"), "{brief}");
        // The Turn-t prompt embeds the brief verbatim plus the transcript.
        state.diagnostics = Some(diag);
        let prompt = build_turn_prompt(&state, "answer");
        assert!(prompt.contains(&brief), "brief not embedded verbatim:\n{prompt}");
        assert!(prompt.contains("CONVERSATION TRANSCRIPT (full)"), "{prompt}");
    }

    #[test]
    fn coverage_gate_blocks_premature_stop_on_impoverished_graph() {
        // Converged hypotheses + archetype splitter already asked, but only
        // 2 archetypes explored: EIG must not halt (Iteration 4 gate).
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha approach".to_string(), "Beta approach".to_string()] }], incompatibilities: vec![] });
        let mut state = ElicitationSessionState::new(graph, "goal");
        state.hypotheses = vec![hyp_of("h1", "archetype=Alpha approach"), hyp_of("h2", "archetype=Alpha approach")];
        let key = splitter_probe_id("archetype", &["Alpha approach".to_string(), "Beta approach".to_string()]);
        state.turn_history.push(SessionTurn { turn: 1, user_answer: "Alpha approach fits best".to_string(), probe_id: Some(key), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::SpaceSplitter), observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        assert!(coverage_block_reason(&state, &diag).is_some(), "coverage gate must block");
        let selection = select_next_probe(&mut state);
        assert!(!selection.stopped, "STOP fired on impoverished graph: {selection:?}");
        let probe = selection.probe.expect("coverage probe emitted");
        assert_eq!(probe.id, "space_splitter-coverage-archetypes", "{probe:?}");
    }

    #[test]
    fn coverage_gate_allows_stop_with_three_archetypes_and_confirmed_turns() {
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha approach".to_string(), "Beta approach".to_string(), "Gamma approach".to_string()] }], incompatibilities: vec![] });
        graph.morphology_commitments.locked.insert("archetype".to_string(), "Alpha approach".to_string());
        let mut state = ElicitationSessionState::new(graph, "goal");
        state.domain_pack = Some(pack());
        state.hypotheses = vec![hyp_of("h1", "archetype=Alpha approach"), hyp_of("h2", "archetype=Alpha approach")];
        for turn in 1..=3usize {
            state.turn_history.push(SessionTurn { turn, user_answer: format!("answer {turn}"), probe_id: None, probe_ids: vec![], probe_kind: None, observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        }
        assert_eq!(completed_user_turns(&state), 3);
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        assert!(coverage_block_reason(&state, &diag).is_none(), "coverage satisfied");
        let selection = select_next_probe(&mut state);
        assert!(selection.stopped && selection.probe.is_none(), "{selection:?}");
    }

    #[test]
    fn coverage_archetype_block_clears_once_coverage_probe_asked_p2_1() {
        // Legitimately 2-option problem: gate blocks until the coverage
        // probe has been asked, then clears so the session can stop.
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha approach".to_string(), "Beta approach".to_string()] }], incompatibilities: vec![] });
        let mut state = ElicitationSessionState::new(graph, "goal");
        state.domain_pack = Some(pack());
        state.hypotheses = vec![hyp_of("h1", "archetype=Alpha approach"), hyp_of("h2", "archetype=Alpha approach")];
        assert!(archetype_coverage_block(&state).is_some(), "2 archetypes must block before any coverage probe");
        let splitter_key = splitter_probe_id("archetype", &["Alpha approach".to_string(), "Beta approach".to_string()]);
        state.turn_history.push(SessionTurn { turn: 1, user_answer: "roughly equal".to_string(), probe_id: Some(splitter_key), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::SpaceSplitter), observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        assert!(archetype_coverage_block(&state).is_some(), "archetype splitter alone does not clear the coverage block");
        state.turn_history.push(SessionTurn { turn: 2, user_answer: "no third archetype exists".to_string(), probe_id: Some("space_splitter-coverage-archetypes".to_string()), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::SpaceSplitter), observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        assert!(archetype_coverage_block(&state).is_none(), "coverage probe asked must clear the block (liveness)");
        state.turn_history.push(SessionTurn { turn: 3, user_answer: "confirmed".to_string(), probe_id: None, probe_ids: vec![], probe_kind: None, observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        assert!(coverage_block_reason(&state, &diag).is_none(), "no remaining coverage block");
        let selection = select_next_probe(&mut state);
        assert!(selection.stopped && selection.probe.is_none(), "{selection:?}");
        // Emergency coverage-gate probes clear the block the same way.
        let mut state2 = ElicitationSessionState::new(state.graph.clone(), "goal");
        state2.domain_pack = Some(pack());
        assert!(archetype_coverage_block(&state2).is_some());
        state2.turn_history.push(SessionTurn { turn: 1, user_answer: "settled".to_string(), probe_id: Some("hidden_warrant-coverage-gate-1".to_string()), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::HiddenWarrant), observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        assert!(archetype_coverage_block(&state2).is_none(), "emergency coverage probe asked must clear the block");
    }

    #[test]
    fn provisional_default_borders_do_not_address_checklist_p2_2() {
        // A provisional pack-seeded border label alone must not mark a
        // checklist item addressed; confirming the border (clearing
        // `provisional`) does.
        let mut p = pack();
        p.crux_checklist = vec!["All-in unit & NRE cost ceiling".to_string()];
        let mut graph = empty_graph();
        graph.resource_borders.push(ResourceBorder { provisional: true, id: "unit_bom_usd".to_string(), label: "Target Unit BOM Cost".to_string(), ceiling: 100.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None });
        let mut state = ElicitationSessionState::new(graph, "goal");
        state.domain_pack = Some(p);
        let haystack = checklist_haystack_tokens(&state);
        assert!(!checklist_item_addressed("All-in unit & NRE cost ceiling", &haystack), "provisional seeded border must not address: {haystack:?}");
        assert_eq!(gated_unaddressed_checklist_items(&state).len(), 1);
        state.graph.resource_borders[0].provisional = false;
        let haystack2 = checklist_haystack_tokens(&state);
        assert!(checklist_item_addressed("All-in unit & NRE cost ceiling", &haystack2), "confirmed border must address: {haystack2:?}");
        assert!(gated_unaddressed_checklist_items(&state).is_empty());
    }

    #[test]
    fn checklist_surfaces_in_brief_line5_and_synthesizes_probe_until_addressed() {
        let mut p = pack();
        p.crux_checklist = vec![
            "operating environment enclosure protection field".to_string(),
            "energy source duty cycle lifetime budget".to_string(),
        ];
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha approach".to_string(), "Beta approach".to_string(), "Gamma approach".to_string()] }], incompatibilities: vec![] });
        let mut state = ElicitationSessionState::new(graph, "goal");
        state.domain_pack = Some(p.clone());
        state.hypotheses = vec![hyp_of("h1", "archetype=Alpha approach")];
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let brief = build_solver_brief(&state, &diag);
        let lines: Vec<&str> = brief.lines().collect();
        assert_eq!(lines.len(), 5, "{brief}");
        assert!(lines[4].contains("checklist:") && lines[4].contains("operating environment"), "line5: {}", lines[4]);
        let probes = synthesize_probes(&state, &diag);
        assert!(probes.iter().any(|pr| pr.id.starts_with("hidden_warrant-checklist-")), "{probes:?}");
        let t0 = build_turn0_prompt("goal", "hardware-design", Some(&p));
        assert!(t0.contains("DOMAIN CRUX CHECKLIST") && t0.contains("operating environment enclosure protection field"), "{t0}");
        let tp = build_turn_prompt(&state, "answer");
        assert!(tp.contains("DOMAIN CRUX CHECKLIST") && tp.contains("[unaddressed]"), "{tp}");
        assert!(tp.contains("ASK (1-2 lines)"), "{tp}");
        // Addressing the first item in the graph moves the probe/brief on.
        state.graph.scenarios.push(ScenarioTest { id: "sc_thermal".to_string(), module_id: None, stimulus: "operating environment and enclosure protection verified in the field".to_string(), context: "enclosure".to_string(), expected_outcome: "operating environment enclosure protection holds".to_string(), is_veto_invariant: false });
        let diag2 = WorkspaceSolver::new().analyze(&state.graph);
        let brief2 = build_solver_brief(&state, &diag2);
        assert!(!brief2.lines().nth(4).unwrap().contains("operating environment enclosure protection field"), "{brief2}");
        let probes2 = synthesize_probes(&state, &diag2);
        let first_item = "operating environment enclosure protection field";
        assert!(probes2.iter().all(|pr| pr.id != checklist_probe_id(first_item)), "{probes2:?}");
    }

    #[test]
    fn unsure_answer_triggers_concrete_archetype_clash_and_splitter_quotes_full_archetypes() {
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Robot repair workshop".to_string(), "Memory garden restoration".to_string(), "Postcard delivery".to_string()] }], incompatibilities: vec![] });
        graph.modules = vec![
            stub_module("arch-robot_repair_workshop", "Robot repair workshop", "Robot repair workshop :: mend a tiny robot from salvaged parts in 15 minutes, repaired robots persist between sessions"),
            stub_module("arch-memory_garden_restoration", "Memory garden restoration", "Memory garden restoration :: replant a neighbour's garden scene with no timer and no permadeath"),
            stub_module("arch-postcard_delivery", "Postcard delivery", "Postcard delivery :: walk letters to people who moved away, taking 15 quiet minutes"),
        ];
        let mut state = ElicitationSessionState::new(graph, "indie game");
        state.hypotheses = vec![hyp_of("h1", "archetype=Robot repair workshop"), hyp_of("h2", "archetype=Memory garden restoration")];
        state.turn_history.push(SessionTurn { turn: 1, user_answer: "RoughlyEqual \u{2014} I genuinely can't tell from those abstract labels".to_string(), probe_id: Some("space_splitter-archetype-x".to_string()), probe_ids: vec![], probe_kind: Some(ElicitationMoveKind::SpaceSplitter), observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let probes = synthesize_probes(&state, &diag);
        let clash = probes.iter().find(|p| p.id == "boundary_scenario-concrete-archetype-clash").expect("concrete clash probe");
        assert!(clash.question.contains("mend a tiny robot"), "{}", clash.question);
        assert_eq!(probe_priority_tier(&state, &diag, clash), 1);
        let splitter = probes.iter().find(|p| p.kind == ElicitationMoveKind::SpaceSplitter && p.target_dimension.as_deref() == Some("archetype")).expect("archetype splitter");
        assert!(splitter.question.contains("mend a tiny robot"), "splitter must quote full archetype: {}", splitter.question);
        // Labels stay option names so SBCE narrowing still parses sides.
        assert!(splitter.option_a_label.contains("Robot repair workshop"), "{}", splitter.option_a_label);
    }

    #[test]
    fn atomic_context_veto_is_never_reprobed_p1_2() {
        // PR #12 P1-2: Turn-0 LLM-inferred \u201cmust\u201d scenarios (AtomicFacts
        // context) are NEVER synthesised as circular confirmation probes
        // (the garbled \u201cwhen <veto> ... Veto \u{2014} must hold: <same veto>\u201d re-asks).
        // The concrete archetype splitter heads the bundle instead.
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha dish".to_string(), "Beta dish".to_string()] }], incompatibilities: vec![] });
        graph.scenarios.push(ScenarioTest { id: "must_stay_under_budget".to_string(), module_id: None, stimulus: "Meal must stay under $60".to_string(), context: "AtomicFacts constraint/veto".to_string(), expected_outcome: "Veto \u{2014} must hold".to_string(), is_veto_invariant: true });
        let mut state = ElicitationSessionState::new(graph, "dinner");
        state.hypotheses = vec![hyp_of("h1", "archetype=Alpha dish"), hyp_of("h2", "archetype=Beta dish")];
        let selection = refresh_session(&mut state);
        let head = selection.probe.expect("head probe");
        assert_eq!(head.kind, ElicitationMoveKind::SpaceSplitter, "head: {head:?} bundle: {:?}", selection.probe_bundle);
        assert!(!selection.probe_bundle.iter().any(|p| p.target_ids.iter().any(|t| t == "must_stay_under_budget")), "atomic veto re-probed in bundle: {:?}", selection.probe_bundle);
        // Regression: zero circular veto re-asks anywhere in synthesis.
        let diag = crate::workspace_solver::WorkspaceSolver::new().analyze(&state.graph);
        let probes = synthesize_probes(&state, &diag);
        assert!(!probes.iter().any(|p| p.target_ids.iter().any(|t| t == "must_stay_under_budget")), "atomic veto synthesised: {probes:?}");
        for p in &probes {
            assert!(!p.question.contains("Veto \u{2014} must hold:"), "circular question: {}", p.question);
            if let Some(n) = &p.natural_question {
                assert!(!n.contains("Veto \u{2014} must hold:"), "circular natural question: {n}");
            }
        }
    }

    #[test]
    fn boundary_natural_never_duplicates_stimulus_and_outcome_p1_2() {
        // Non-atomic scenario whose expected_outcome restates the stimulus:
        // question + natural_question must mention the stimulus once and
        // never embed the boilerplate outcome.
        let mut graph = empty_graph();
        graph.scenarios.push(ScenarioTest { id: "manual_veto".to_string(), module_id: None, stimulus: "The hall projector is dead".to_string(), context: "user graph".to_string(), expected_outcome: "Veto \u{2014} must hold: The hall projector is dead".to_string(), is_veto_invariant: true });
        let state = ElicitationSessionState::new(graph, "workshop");
        let diag = crate::workspace_solver::WorkspaceSolver::new().analyze(&state.graph);
        let probes = synthesize_probes(&state, &diag);
        let probe = probes.iter().find(|p| p.target_ids.contains(&"manual_veto".to_string())).expect("manual veto probe still synthesised");
        assert!(!probe.question.contains("Veto \u{2014} must hold:"), "question garbled: {}", probe.question);
        assert_eq!(probe.question.matches("projector is dead").count(), 1, "stimulus duplicated in question: {}", probe.question);
        let natural = probe.natural_question.clone().expect("natural question");
        assert!(!natural.contains("Veto \u{2014} must hold:"), "natural garbled: {natural}");
        assert_eq!(natural.matches("projector is dead").count(), 1, "stimulus duplicated in natural: {natural}");
    }

    #[test]
    fn rejected_reason_text_never_eliminates_the_chosen_option_p0() {
        // PR #9 red-team P0 repro: the reason half names the CHOSEN option
        // (\"user chose Alpha LoRa instead\"); matching the full string emitted
        // a singleton nogood eliminating Alpha LoRa \u{2014} the very option the
        // user just picked. Matching must use only the name side before '::'.
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Wi-Fi mesh".to_string(), "Alpha LoRa".to_string()] }], incompatibilities: vec![] });
        let facts = AtomicFacts {
            rejected_with_reason: vec!["Wi-Fi mesh :: user chose Alpha LoRa instead".to_string()],
            ..AtomicFacts::default()
        };
        let diff = facts_to_diff(&facts, &graph);
        // Positive control: the rejected candidate itself IS eliminated.
        assert!(diff.nogoods_add.iter().any(|n| n.options.len() == 1 && n.options[0].option == "Wi-Fi mesh"), "{:?}", diff.nogoods_add);
        // The chosen option named only in the reason must survive.
        assert!(!diff.nogoods_add.iter().flat_map(|n| &n.options).any(|o| o.option == "Alpha LoRa"), "chosen option eliminated by reason text: {:?}", diff.nogoods_add);
        assert!(diff.incompatibilities_add.is_empty(), "{:?}", diff.incompatibilities_add);
        // The rejected argument still preserves the full reason prose.
        assert!(diff.arguments_add.iter().any(|a| a.argument.claim.contains("Alpha LoRa")), "{:?}", diff.arguments_add);
        // Multi-option NAMES still eliminate as a pair (name-side matching).
        let facts2 = AtomicFacts {
            rejected_with_reason: vec!["Wi-Fi mesh + Alpha LoRa :: both bust the power budget together".to_string()],
            ..AtomicFacts::default()
        };
        let diff2 = facts_to_diff(&facts2, &graph);
        assert!(diff2.nogoods_add.iter().any(|n| n.options.len() == 2 && n.options.iter().any(|o| o.option == "Alpha LoRa")), "pair nogood from name side: {:?}", diff2.nogoods_add);
    }

    #[test]
    fn caps_with_conflicting_qualifiers_stay_separate_borders_p1() {
        // PR #9 P1: a per-unit BOM cap and a total-project cap share the USD
        // unit but are semantically different borders \u{2014} merging them silently
        // overwrote one ceiling with the other.
        let p = pack();
        let seed = seed_session_graph(Some(&p), "hardware-design", "sensor");
        for caps in [
            vec!["$30 USD HARD unit BOM".to_string(), "$500 USD HARD total project budget".to_string()],
            vec!["$500 USD HARD total project budget".to_string(), "$30 USD HARD unit BOM".to_string()],
        ] {
            let facts = AtomicFacts { caps_or_borders: caps, ..AtomicFacts::default() };
            let diff = facts_to_diff(&facts, &seed);
            assert_eq!(diff.borders_add.len(), 2, "both caps kept: {:?}", diff.borders_add);
            let bom = diff.borders_add.iter().find(|b| b.ceiling == 30.0).expect("unit BOM border");
            let total = diff.borders_add.iter().find(|b| b.ceiling == 500.0).expect("total project border");
            assert_ne!(bom.id, total.id);
            assert!(bom.id.contains("bom") || bom.id.contains("unit"), "bom id: {}", bom.id);
        }
        // Control: an unqualified restatement still merges into the seeded
        // same-unit border (no spurious split).
        let facts = AtomicFacts { caps_or_borders: vec!["$25 USD HARD max".to_string()], ..AtomicFacts::default() };
        let diff = facts_to_diff(&facts, &seed);
        assert_eq!(diff.borders_add.len(), 1);
        assert_eq!(diff.borders_add[0].id, "unit_bom_usd");
        assert_eq!(diff.borders_add[0].ceiling, 25.0);
    }

    #[test]
    fn iso_date_tokens_are_never_numeric_cap_ranges_p1() {
        // PR #9 P1: YYYY-MM-DD must not parse as a hyphen range (2027-03-01
        // formerly became schedule_days=2027 via the range-dash path).
        assert!(parse_number_unit("2027-03-01 days HARD").is_none());
        let parsed = parse_number_unit("deadline 2027-03-01, 42 days HARD").expect("skips date, finds real cap");
        assert_eq!(parsed.value, 42.0);
        assert_eq!(parsed.unit, "days");
        assert!(parse_temporal_window("fab lead time ends 2027-03-01").is_none());
        let p = pack();
        let seed = seed_session_graph(Some(&p), "hardware-design", "sensor");
        let facts = AtomicFacts {
            caps_or_borders: vec!["Ship by 2027-03-01 deadline".to_string(), "42 days HARD pilot".to_string()],
            ..AtomicFacts::default()
        };
        let diff = facts_to_diff(&facts, &seed);
        assert!(!diff.borders_add.iter().any(|b| b.ceiling == 2027.0), "{:?}", diff.borders_add);
        assert!(diff.borders_add.iter().any(|b| b.ceiling == 42.0 && b.unit == "days"), "{:?}", diff.borders_add);
    }

    #[test]
    fn temporal_window_swaps_reversed_bounds_and_rounds_halved_lower() {
        // PR #9 P2: reversed ranges normalize to [min, max]; a single
        // duration's halved lower bound rounds to 1 decimal (3 -> 1.5,
        // not the old (1.5).round()*10/10 = 2.0).
        assert_eq!(parse_temporal_window("prep takes between 9 and 3 hours"), Some((3.0, 9.0, "hours".to_string())));
        assert_eq!(parse_temporal_window("cook window 9-3 hours"), Some((3.0, 9.0, "hours".to_string())));
        assert_eq!(parse_temporal_window("prep takes 3 days"), Some((1.5, 3.0, "days".to_string())));
    }

    #[test]
    fn empty_and_literal_archetype_names_are_rejected() {
        let facts = AtomicFacts {
            archetypes: vec!["::".to_string(), "null".to_string(), "{}".to_string(), "true".to_string(), "Real Option :: concrete description".to_string()],
            ..AtomicFacts::default()
        };
        let diff = facts_to_diff(&facts, &empty_graph());
        let arch = diff.dimensions_add.iter().find(|d| d.id == "archetype").expect("archetype dimension");
        assert_eq!(arch.options, vec!["Real Option".to_string()], "{arch:?}");
        assert_eq!(diff.hypotheses_add.len(), 1);
        assert!(is_valid_archetype_name("None of the above"));
        assert!(!is_valid_archetype_name("::"));
        assert!(!is_valid_archetype_name("{} "));
    }

    #[test]
    fn prompts_carry_no_domain_fewshot_leak() {
        // PR #9 high-impact: the hardcoded hardware worked example in the
        // schema hint leaked parts/numbers into unrelated domains. Prompts
        // must use domain-neutral placeholders only.
        let t0 = build_turn0_prompt("make a small indie game", "general", None);
        let state = ElicitationSessionState::new(empty_graph(), "make a small indie game");
        let tp = build_turn_prompt(&state, "answer");
        for leak in ["Arduino", "14-28", "fab lead", "custom board", "off-the-shelf", "distributor stock", "-10C", "40C"] {
            assert!(!t0.contains(leak), "Turn-0 prompt leaks {leak:?}:\n{t0}");
            assert!(!tp.contains(leak), "Turn-t prompt leaks {leak:?}:\n{tp}");
        }
        assert!(t0.contains("<concrete option A>"), "{t0}");
        assert!(t0.contains("<metric> <= <num> <unit>"), "{t0}");
        assert!(tp.contains("Return ONLY Micro-DSL lines"), "{tp}");
        assert!(!tp.contains("USD HARD max"), "{tp}");
    }

    #[test]
    fn micro_dsl_parses_every_directive_and_truncation_keeps_prior_lines() {
        // A 0.9B/1.7B reply cut mid-line: the trailing CAP has no unit yet
        // and must be dropped; every preceding valid line still parses.
        let raw = "ARCHETYPE: Alpha traybake :: oven traybake cooked once and served hot :: fastest but no stovetop control\nVETO: No peanuts anywhere because of a severe allergy\nCAP: unit BOM <= 30 USD HARD\nCAP: weekly time <= 4 hours/week SOFT\nLEAD: Custom PCBA fabrication 14..28 days\nREJECT: Wi-Fi radio :: cannot cover the orchard on battery\nWARRANT: Hybrid cap buffers the TX dip :: assumes passivation stays bounded at -20C\nASK: What temperature range must this survive?\nCAP: budget <= 3";
        let facts = parse_micro_dsl(raw).expect("micro-dsl facts");
        assert_eq!(facts.archetypes.len(), 1, "{facts:?}");
        assert!(facts.archetypes[0].starts_with("Alpha traybake ::"), "{facts:?}");
        assert_eq!(facts.constraints_or_vetoes.len(), 2, "{facts:?}");
        assert!(facts.constraints_or_vetoes[0].contains("peanuts"), "{facts:?}");
        assert!(facts.constraints_or_vetoes[1].contains("14-28 days"), "LEAD becomes a temporal constraint sentence: {facts:?}");
        assert_eq!(facts.caps_or_borders.len(), 2, "truncated CAP without unit dropped: {facts:?}");
        assert_eq!(facts.rejected_with_reason.len(), 1, "{facts:?}");
        assert_eq!(facts.unspoken_warrants.len(), 1, "{facts:?}");
        assert!(facts.unspoken_warrants[0].contains("assumes passivation"), "{facts:?}");
        assert_eq!(facts.next_questions, vec!["What temperature range must this survive?".to_string()]);
        // Bullet/numbering decoration on UPPERCASE directives still parses.
        let drift = parse_micro_dsl("- ARCHETYPE: Bullet option :: works :: trades\n1. ASK: Which matters more?").expect("drift micro-dsl");
        assert_eq!(drift.archetypes.len(), 1);
        assert_eq!(drift.next_questions.len(), 1);
        // No directive lines -> None (caller falls back to JSON schemas).
        assert!(parse_micro_dsl("just prose\n{\"archetypes\":[]}").is_none());
        assert!(parse_micro_dsl("").is_none());
        assert!(parse_micro_dsl("LEAD: task 5..").is_none(), "incomplete LEAD dropped");
        // Tiny-model drift observed live (K2-Horizon-0.9B): metric ids
        // naming the unit (`schedule_days <= 30 HARD`) and dash ranges
        // (`5-7 days`, `5 - 7 weeks`) still parse.
        let k2 = parse_micro_dsl("CAP: schedule_days <= 30 HARD\nCAP: unit_bom_usd <= $15 HARD\nLEAD: 3D-printing lead 5-7 days\nLEAD: spaced task 5 - 7 weeks").expect("k2 drift micro-dsl");
        assert_eq!(k2.caps_or_borders.len(), 2, "{k2:?}");
        assert_eq!(k2.constraints_or_vetoes.len(), 2, "{k2:?}");
        assert!(k2.constraints_or_vetoes[0].contains("5-7 days"), "{k2:?}");
        assert!(k2.constraints_or_vetoes[1].contains("5-7 weeks"), "{k2:?}");
    }

    #[test]
    fn micro_dsl_facts_translate_to_borders_temporal_and_arguments() {
        let raw = "ARCHETYPE: Alpha traybake :: oven traybake served hot :: fastest\nARCHETYPE: Beta stew :: stovetop stew reheated :: deeper flavour\nCAP: unit BOM <= 30 USD HARD\nCAP: weekly time <= 4 hours/week SOFT\nLEAD: Custom PCBA fabrication 14..28 days\nREJECT: Wi-Fi radio :: cannot cover the orchard on battery\nWARRANT: Hybrid cap buffers the TX dip :: assumes passivation stays bounded\nASK: What hard cap must not be crossed?";
        let facts = parse_micro_dsl(raw).expect("micro-dsl facts");
        let diff = facts_to_diff(&facts, &empty_graph());
        let arch = diff.dimensions_add.iter().find(|d| d.id == "archetype").expect("archetype dimension");
        assert_eq!(arch.options.len(), 2, "{arch:?}");
        let bom = diff.borders_add.iter().find(|b| b.unit == "USD").expect("USD border");
        assert_eq!(bom.ceiling, 30.0);
        assert!(bom.hard_limit, "HARD cap stays hard: {bom:?}");
        let weekly = diff.borders_add.iter().find(|b| b.unit == "hours/week").expect("weekly border");
        assert_eq!(weekly.ceiling, 4.0);
        assert!(!weekly.hard_limit, "SOFT cap must read as soft: {weekly:?}");
        let link = diff.temporal_links_add.iter().find(|l| l.lower == 14.0 && l.upper == 28.0).expect("LEAD temporal link");
        assert_eq!(link.kind, LinkKind::Contingent, "{link:?}");
        assert!(diff.arguments_add.iter().any(|a| a.module_id == "rejected_options" && a.argument.claim.starts_with("Rejected: Wi-Fi")), "{:?}", diff.arguments_add);
        assert!(diff.arguments_add.iter().any(|a| a.module_id == "warrants_and_spikes" && a.argument.warrant.contains("passivation")), "{:?}", diff.arguments_add);
        assert!(diff.probes.iter().any(|p| p.id.starts_with("llm_atomic-")), "{:?}", diff.probes);
    }

    #[test]
    fn micro_dsl_p1_markdown_decoration_and_think_block_stripping() {
        // P1-1: markdown decoration around the directive head / colon.
        let decorated = parse_micro_dsl("**ARCHETYPE:** Bold arch :: works :: trades\n**CAP**: unit BOM <= 30 USD HARD\n### VETO: No peanuts anywhere\n`ASK: Which cap must hold?`").expect("decorated micro-dsl");
        assert_eq!(decorated.archetypes, vec!["Bold arch :: works :: trades".to_string()], "{decorated:?}");
        assert_eq!(decorated.caps_or_borders, vec!["unit BOM <= 30 USD HARD".to_string()], "{decorated:?}");
        assert_eq!(decorated.constraints_or_vetoes.len(), 1, "{decorated:?}");
        assert_eq!(decorated.next_questions, vec!["Which cap must hold?".to_string()], "{decorated:?}");
        // P1-5: <think> blocks stripped before parsing (closed and unclosed).
        let thought = parse_micro_dsl("<think>\nARCHETYPE: Fake :: inside think\nVETO: hallucinated veto\n</think>\nARCHETYPE: Real arch :: works :: trades").expect("think-stripped micro-dsl");
        assert_eq!(thought.archetypes.len(), 1, "{thought:?}");
        assert!(thought.archetypes[0].starts_with("Real arch"), "{thought:?}");
        assert!(thought.constraints_or_vetoes.is_empty(), "think-block veto must not inject: {thought:?}");
        assert!(parse_micro_dsl("<think>ARCHETYPE: Fake :: x\nVETO: never closed").is_none(), "unclosed think block drops the rest");
        // Iteration 4: the seven canonical tags accept exact lowercase;
        // aliases and title/mixed case stay rejected so prose never injects.
        let lower = parse_micro_dsl("archetype: lower :: x\nask: why?\nveto: No x anywhere\ncap: budget <= 30 USD HARD\nreject: y :: z\nwarrant: claim :: assumes d\nlead: task 1..2 days").expect("lowercase canonical tags");
        assert_eq!(lower.archetypes.len(), 1, "{lower:?}");
        assert_eq!(lower.next_questions, vec!["why?".to_string()]);
        assert_eq!(lower.constraints_or_vetoes.len(), 2, "veto + lead-as-constraint: {lower:?}");
        assert_eq!(lower.caps_or_borders.len(), 1, "{lower:?}");
        assert_eq!(lower.rejected_with_reason.len(), 1, "{lower:?}");
        assert_eq!(lower.unspoken_warrants.len(), 1, "{lower:?}");
        assert!(parse_micro_dsl("constraint: lower alias\nquestion: lower alias?").is_none(), "lowercase aliases must not parse");
        assert!(parse_micro_dsl("Constraint: I need to think\nQuestion: why not?").is_none());
        assert!(parse_micro_dsl("Archetype: Mixed case :: x").is_none(), "titlecase canonical tags must not parse");
        // UPPERCASE aliases still work.
        let alias = parse_micro_dsl("CONSTRAINT: No peanuts\nQUESTION: Which cap?").expect("uppercase aliases");
        assert_eq!(alias.constraints_or_vetoes.len(), 1);
        assert_eq!(alias.next_questions.len(), 1);
    }

    #[test]
    fn micro_dsl_p1_cap_sentinel_scaling_and_hardware_word() {
        // P1-2 sentinel: truncated CAP without trailing HARD/SOFT is dropped
        // (previously became a bogus 1-unit HARD border via inference).
        assert!(parse_micro_dsl("CAP: unit_bom_usd <= 1").is_none(), "no sentinel, no cap");
        assert!(parse_micro_dsl("CAP: budget <= 30 USD").is_none(), "unit but no HARD/SOFT sentinel");
        assert!(parse_micro_dsl("CAP: budget <= 30 USD HARD").is_some());
        // P1-2 whole-word: `hardware` must not match `hard`.
        let hw = parse_micro_dsl("CAP: hardware budget <= 30 USD SOFT").expect("hardware SOFT cap");
        assert_eq!(hw.caps_or_borders.len(), 1);
        let diff = facts_to_diff(&hw, &empty_graph());
        assert!(!diff.borders_add[0].hard_limit, "SOFT + hardware word stays soft: {:?}", diff.borders_add);
        assert!(is_hard_cap_text("hardware budget <= 30 usd hard"));
        assert!(!is_hard_cap_text("hardware budget <= 30 usd soft"));
        assert!(is_hard_cap_text("plain budget <= 30 usd"), "legacy plain-cap default stays hard");
        // P1-2 numeric integrity: k/M scaling and scientific-overflow rejection.
        assert_eq!(parse_number_unit("budget <= 1.5k USD HARD").expect("1.5k cap").value, 1500.0);
        assert_eq!(parse_number_unit("budget <= .5k USD HARD").expect(".5k cap").value, 500.0);
        assert_eq!(parse_number_unit("budget <= 2M USD HARD").expect("2M cap").value, 2_000_000.0);
        assert!(parse_number_unit("budget <= 1e400 USD HARD").is_none(), "scientific overflow rejected");
        assert!(parse_micro_dsl("CAP: budget <= 1e400 USD HARD").is_none(), "overflow CAP dropped at the DSL layer");
        let scaled = parse_micro_dsl("CAP: unit BOM <= 1.5k USD HARD\nCAP: total budget <= 2M USD SOFT").expect("scaled caps");
        assert_eq!(scaled.caps_or_borders.len(), 2, "{scaled:?}");
        let diff = facts_to_diff(&scaled, &empty_graph());
        let ceilings: Vec<f64> = diff.borders_add.iter().map(|b| b.ceiling).collect();
        assert!(ceilings.contains(&1500.0) && ceilings.contains(&2_000_000.0), "scaled ceilings: {ceilings:?}");
    }

    #[test]
    fn iteration5_dim_and_foil_dsl_become_dimensions_and_ledger_foils() {
        let raw = "ARCHETYPE: Alpha path :: works one way :: trades cost\nARCHETYPE: Beta path :: works another way :: trades time\nDIM: power_source :: primary_cell | rechargeable | mains\nFOIL: Coin-cell everything board :: peak draw and cost ceiling kill it together\nASK: What was your first instinct here?";
        let facts = parse_micro_dsl(raw).expect("dim/foil dsl");
        assert_eq!(facts.dimensions.len(), 1, "{facts:?}");
        assert_eq!(facts.foils.len(), 1, "{facts:?}");
        let diff = facts_to_diff(&facts, &empty_graph());
        let dim = diff.dimensions_add.iter().find(|d| d.id == "power_source").expect("dim dimension");
        assert_eq!(dim.options.len(), 3, "{dim:?}");
        assert!(diff.arguments_add.iter().any(|a| a.argument.claim.starts_with("Foil: Coin-cell")), "foil claim missing: {:?}", diff.arguments_add);
        // Lowercase dim/foil parse; title-case prose must not inject.
        let lower = parse_micro_dsl("dim: axis :: a | b\nfoil: x :: killed by y").expect("lowercase dim/foil");
        assert_eq!(lower.dimensions.len(), 1);
        assert_eq!(lower.foils.len(), 1);
        assert!(parse_micro_dsl("Dim: axis :: a | b").is_none(), "title-case dim must not parse");
    }

    #[test]
    fn iteration5_user_stated_goal_facts_are_confirmed_never_reprobed() {
        // Regression for the Iteration-4 smoking gun: facts extracted from
        // the user's OWN opening goal must be confirmed at Turn 0 and must
        // never be synthesised as boundary/provisional confirmation probes.
        // Synthetic neutral fixture (workshop logistics; no benchmark text).
        let goal = "Run a community workshop for 12 people, total budget roughly $200 or less, one small hall only, projector is dead, but no latex gloves in any session and no spare projector on hand.";
        let raw = "ARCHETYPE: Alpha bench rotation :: hands-on benches in the hall :: fastest setup\nARCHETYPE: Beta field kit :: portable kits carried between rooms :: deeper practice\nARCHETYPE: Gamma classroom demo :: presenter-led demo at one bench :: hands off for participants\nVETO: No latex gloves in any session\nVETO: Projector must not be required for any session\nCAP: budget_usd <= 200 USD HARD\nCAP: avg_power_mw <= 5 mW HARD\nASK: What is your gut leaning here?";
        let facts = parse_micro_dsl(raw).expect("goal facts");
        let seed = seed_session_graph(None, "general", goal);
        let state = init_session(goal, None, facts_to_diff(&facts, &seed)).unwrap();
        // User-stated veto scenario + the $200 cap are confirmed immediately.
        let gloves = state.graph.scenarios.iter().find(|s| s.stimulus.contains("latex")).expect("gloves scenario");
        assert!(scenario_effectively_confirmed(&state, gloves), "goal-stated veto not confirmed: {:?}", state.confirmed_scenario_ids);
        let budget = state.graph.resource_borders.iter().find(|b| b.ceiling == 200.0).expect("$200 border");
        assert!(border_effectively_confirmed(&state, budget), "goal-stated cap stays provisional: {budget:?}");
        // The invented 5 mW cap (number never stated by the user) stays provisional.
        let power = state.graph.resource_borders.iter().find(|b| b.ceiling == 5.0).expect("5mW border");
        assert!(!border_effectively_confirmed(&state, power), "invented cap must stay provisional: {power:?}");
        // Synthesis must never emit a boundary probe for the user-stated veto,
        // nor a provisional-calibration probe for the user-stated $200 cap.
        let diag = crate::workspace_solver::WorkspaceSolver::new().analyze(&state.graph);
        let probes = synthesize_probes(&state, &diag);
        assert!(!probes.iter().any(|p| p.target_ids.contains(&gloves.id)), "user-stated veto re-probed: {probes:?}");
        assert!(!probes.iter().any(|p| p.id.contains("expanded_tradeoff") && p.target_ids.contains(&budget.id)), "user-stated cap re-probed: {probes:?}");
        // Solver brief line 5 must not list them as unprobed cruxes.
        let brief = build_solver_brief(&state, &diag);
        assert!(!brief.contains(&gloves.id), "brief re-lists user-stated veto: {brief}");
        // Deterministic probes carry a natural conversational rendering.
        assert!(probes.iter().filter(|p| p.kind != ElicitationMoveKind::HiddenWarrant).all(|p| p.natural_question.is_some() || p.id.starts_with("llm_atomic")), "missing natural_question: {probes:?}");
    }

    #[test]
    fn provenance_precision_p1_1_shellfish_and_wine_budget_never_auto_confirm() {
        // PR #12 P1-1 repro: goal states 8 guests and a 50 budget. An
        // invented shellfish veto (sharing only generic words) and an
        // invented wine_budget cap of 8 (number borrowed from guest count)
        // must NOT be auto-confirmed, and must not overwrite the 50 budget.
        let goal = "Hosting a gathering for 8 guests with a total budget of 50 USD.";
        let raw = "ARCHETYPE: Alpha shared plates :: family-style shared plates :: simple\nARCHETYPE: Beta buffet line :: buffet service :: varied\nARCHETYPE: Gamma plated courses :: plated servings :: formal\nVETO: No shellfish for dinner party guests\nCAP: budget_usd <= 50 USD HARD\nCAP: wine_budget <= 8 USD HARD";
        let facts = parse_micro_dsl(raw).expect("p1-1 facts");
        let seed = seed_session_graph(None, "general", goal);
        let state = init_session(goal, None, facts_to_diff(&facts, &seed)).unwrap();
        let shellfish = state.graph.scenarios.iter().find(|s| s.stimulus.to_ascii_lowercase().contains("shellfish")).expect("shellfish scenario");
        assert!(!scenario_is_user_stated(&state, shellfish), "invented shellfish veto auto-confirmed from generic words");
        let budget = state.graph.resource_borders.iter().find(|b| b.id == "budget_usd").expect("budget border");
        assert_eq!(budget.ceiling, 50.0, "user budget overwritten by wine cap: {budget:?}");
        assert!(border_effectively_confirmed(&state, budget), "genuinely user-stated 50 USD cap must confirm: {budget:?}");
        let wine = state.graph.resource_borders.iter().find(|b| b.id.contains("wine")).expect("separate wine border");
        assert_eq!(wine.ceiling, 8.0);
        assert!(!border_effectively_confirmed(&state, wine), "wine_budget 8 auto-confirmed by borrowing guest-count 8: {wine:?}");
    }

    #[test]
    fn iteration5_solver_brief_carries_subsystem_rollup_premortem() {
        let mut state = ElicitationSessionState::new(conflict_graph(), "sensor node goal");
        state.hypotheses = vec![hyp_of("h1", "cell=coin")];
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let brief = build_solver_brief(&state, &diag);
        assert!(brief.contains("subsystem rollup"), "rollup missing: {brief}");
        let tp = build_turn_prompt(&state, "answer");
        assert!(tp.contains("SUBSYSTEM PRE-MORTEM"), "{tp}");
        assert!(tp.contains("USER-CONFIRMED"), "{tp}");
        assert!(tp.contains("FOIL"), "{tp}");
    }

    #[test]
    fn veto_because_reason_never_becomes_tautological_warrant_p2_2() {
        // Iteration 6 / Opus PR #12 P2-2: a user-stated veto's own reason
        // must NOT be auto-extracted into a Toulmin warrant argument.
        let facts = AtomicFacts {
            constraints_or_vetoes: vec!["No alpha output because beta condition holds".to_string()],
            unspoken_warrants: vec![
                // Tautological: the assumption just restates the claim.
                "Alpha output is safe because beta condition holds :: assumes beta condition holds".to_string(),
                // Genuine bridge assumption with a spike: kept.
                "Leading option works at extremes :: assumes the core mechanism stays within its rated envelope ; spike: measure at the stated extreme on Day 1".to_string(),
            ],
            ..AtomicFacts::default()
        };
        let diff = facts_to_diff(&facts, &empty_graph());
        let constraint_args: Vec<_> = diff.arguments_add.iter().filter(|a| a.module_id == "design_constraints").collect();
        assert_eq!(constraint_args.len(), 1, "{constraint_args:?}");
        assert!(constraint_args[0].argument.warrant.trim().is_empty(), "veto reason leaked into warrant: {:?}", constraint_args[0].argument);
        assert!(!diff.arguments_add.iter().any(|a| a.module_id == "warrants_and_spikes" && a.argument.claim.contains("Alpha output is safe")), "tautological warrant kept: {:?}", diff.arguments_add);
        assert!(diff.arguments_add.iter().any(|a| a.module_id == "warrants_and_spikes" && a.argument.warrant.contains("rated envelope")), "real bridge warrant dropped: {:?}", diff.arguments_add);
    }

    #[test]
    fn active_archetypes_deduped_across_dim_and_modules_p1_2() {
        // PR #13 P1-2: the same archetype listed in the morphology
        // dimension AND as an arch-* module must print exactly once.
        let mut graph = empty_graph();
        graph.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".into(), label: "Archetype".into(), options: vec!["Alpha approach".into(), "Beta approach".into()] }], incompatibilities: vec![] });
        graph.modules.push(Module { id: "arch-alpha_approach".into(), name: "Alpha approach".into(), purpose: "Alpha approach :: first sketch".into(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new(), parent_ideas: vec![]  });
        let state = ElicitationSessionState::new(graph, "goal");
        let tp = build_turn_prompt(&state, "answer\nwith a second line");
        let section = tp.split("ACTIVE_ARCHETYPES:").nth(1).unwrap_or_default();
        assert_eq!(section.matches("- archetype Alpha approach ::").count(), 1, "archetype duplicated in compact prompt:\n{section}");
        // Multi-line prior answers flatten onto one line before truncation.
        assert!(tp.contains("answer with a second line"), "prior answer not flattened: {tp}");
        assert!(!tp.contains("answer\nwith a second line"), "prior answer kept its newline");
    }

    #[test]
    fn final_turn_prompt_emits_no_ask_and_turn_prompt_is_compact_p6() {
        let mut state = ElicitationSessionState::new(conflict_graph(), "goal");
        state.hypotheses = vec![hyp_of("h1", "radio=lora")];
        let fp = build_final_turn_prompt(&state, "settled answer");
        assert!(fp.contains("FINAL TURN"), "{fp}");
        assert!(fp.contains("NO ASK lines at all"), "{fp}");
        assert!(!fp.contains("- ASK (1-2 lines)"), "final prompt still asks for questions: {fp}");
        // Compact Turn-t context: brief + active archetypes + unconfirmed
        // cruxes, no verbose already-confirmed graph/issue dumps.
        let tp = build_turn_prompt(&state, "answer");
        assert!(tp.contains("ACTIVE_ARCHETYPES"), "{tp}");
        assert!(tp.contains("UNCONFIRMED CRUXES"), "{tp}");
        assert!(!tp.contains("GRAPH_MODULES"), "verbose module dump retained: {tp}");
        assert!(!tp.contains("## ISSUES"), "verbose issue dump retained: {tp}");
        assert!(tp.contains("Day-1 empirical check"), "warrant guidance not sharpened: {tp}");
    }

    #[test]
    fn micro_dsl_cost_draw_incompat_become_solver_evidence_pr15() {
        let raw = "DIM: Rollout scope :: Staged pilot | Full rollout\nDIM: Radio path :: Direct radio | Relay mesh\nCAP: grant budget <= 18000 USD HARD\nCAP: deployment deadline <= 9 weeks HARD\nCOST: Rollout scope=Full rollout :: 10000 USD on budget_usd\nCOST: Rollout scope=Staged pilot :: 5000..6000 USD\nCOST: rollout_scope=Full rollout :: 11 weeks\nDRAW: Common kit :: 11000 USD on budget_usd\nINCOMPAT: Rollout scope=Full rollout :: Radio path=Direct radio :: direct radio cannot forward the rollout traffic";
        let facts = parse_micro_dsl(raw).expect("accounting micro-dsl");
        assert_eq!(facts.costs.len(), 3, "{facts:?}");
        assert_eq!(facts.draws.len(), 1);
        assert_eq!(facts.incompatibilities.len(), 1);
        let diff = facts_to_diff(&facts, &empty_graph());
        let find_cost = |dim: &str, opt: &str, border: &str| diff.option_costs_add.iter().find(|c| c.dimension == dim && c.option == opt && c.border_id == border);
        let full_usd = find_cost("rollout_scope", "Full rollout", "budget_usd").expect("full USD cost");
        assert_eq!((full_usd.lower, full_usd.upper), (10_000.0, 10_000.0), "single-number COST must book lower==upper");
        let staged = find_cost("rollout_scope", "Staged pilot", "budget_usd").expect("staged USD cost");
        assert_eq!((staged.lower, staged.upper), (5_000.0, 6_000.0));
        let full_wk = find_cost("rollout_scope", "Full rollout", "schedule_weeks").expect("full weeks cost");
        assert_eq!((full_wk.lower, full_wk.upper), (11.0, 11.0));
        let kit = diff.modules_add.iter().find(|m| m.name == "Common kit").expect("draw module");
        assert_eq!(kit.resource_draws.get("budget_usd").map(|d| (d.lower, d.upper)), Some((11_000.0, 11_000.0)));
        assert!(diff.incompatibilities_add.iter().any(|r| r.dim_a == "rollout_scope" && r.opt_a == "Full rollout" && r.dim_b == "radio_path" && r.opt_b == "Direct radio"), "{:?}", diff.incompatibilities_add);
        // Applied: the solver now BOOKS the draws (no more $0 green).
        let mut state = ElicitationSessionState::new(empty_graph(), "goal");
        let _ = apply_diff(&mut state, &diff);
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let budget = diag.resource_borders.iter().find(|b| b.id == "budget_usd").expect("budget border");
        assert!(!budget.unaccounted, "{budget:?}");
        assert!((budget.fixed_draw - 11_000.0).abs() < 1e-9, "{budget:?}");
        assert!((budget.total_draw - 17_000.0).abs() < 1e-9, "cheapest robust (staged upper) books 17k: {budget:?}");
        assert!((budget.total_lower - 16_000.0).abs() < 1e-9, "{budget:?}");
    }

    #[test]
    fn milestone_caps_get_distinct_ids_and_identical_caps_dedupe_pr15() {
        let mk = |caps: &[&str]| AtomicFacts { caps_or_borders: caps.iter().map(|s| s.to_string()).collect(), ..AtomicFacts::default() };
        let diff = facts_to_diff(&mk(&["quote checkpoint <= 2 weeks HARD", "deployment deadline <= 9 weeks HARD"]), &empty_graph());
        assert_eq!(diff.borders_add.len(), 2, "distinct milestones must not share schedule_weeks: {:?}", diff.borders_add);
        let mut ceilings: Vec<f64> = diff.borders_add.iter().map(|b| b.ceiling).collect();
        ceilings.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(ceilings, vec![2.0, 9.0]);
        assert!(diff.borders_add.iter().any(|b| b.ceiling == 9.0 && b.id.contains("deadline")), "the 9-week deployment deadline needs its own border: {:?}", diff.borders_add);
        assert!(diff.borders_add.iter().any(|b| b.ceiling == 2.0 && !b.id.contains("deadline")), "the 2-week checkpoint keeps a distinct border: {:?}", diff.borders_add);
        // Identical cap restated (same metric/value/unit, $-phrasing) dedupes.
        let diff2 = facts_to_diff(&mk(&["net cap <= 15000 USD HARD", "net cap <= $15,000 USD HARD"]), &empty_graph());
        assert_eq!(diff2.borders_add.len(), 1, "identical $15k cap twice must dedupe: {:?}", diff2.borders_add);
        // Across turns: a provisional checkpoint border must not absorb
        // the deployment deadline.
        let mut state = ElicitationSessionState::new(empty_graph(), "goal");
        let _ = apply_diff(&mut state, &diff);
        let diff3 = facts_to_diff(&mk(&["deployment deadline <= 9 weeks HARD"]), &state.graph);
        assert!(diff3.borders_add.iter().all(|b| !b.id.contains("checkpoint")), "{:?}", diff3.borders_add);
    }

    #[test]
    fn lean_toward_option_classifies_to_that_side_pr15() {
        let probe = base_probe(
            "p-lean".to_string(), ElicitationMoveKind::SpaceSplitter, "Which direction?".to_string(), "r".to_string(),
            "Redundant relay design", "Direct satellite design", vec![], Some("archetype".to_string()), 1.0, vec![], BTreeMap::new(),
        );
        assert_eq!(derive_choice_with_probe("I lean toward the redundant relay design", Some(&probe)).0, ExpandedChoice::PreferA);
        assert_eq!(derive_choice_with_probe("I lean toward the direct satellite design", Some(&probe)).0, ExpandedChoice::PreferB);
        assert_eq!(derive_choice_with_probe("the redundant relay design", Some(&probe)).0, ExpandedChoice::PreferA);
        assert_eq!(derive_choice_with_probe("I lean toward something entirely new", Some(&probe)).0, ExpandedChoice::FreeformResponse);
        assert_eq!(classify_answer_choice("Preferring direct satellite design", Some(&probe)), ExpandedChoice::PreferB);
        // apply_turn records the lean (never "Roughly equal") + bumps revision.
        let mut g = empty_graph();
        g.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".into(), label: "Archetype".into(), options: vec!["Redundant relay design".into(), "Direct satellite design".into()] }], incompatibilities: vec![] });
        let mut state = ElicitationSessionState::new(g, "relay pilot");
        state.pending_probe = Some(probe);
        let before = state.revision;
        let _ = apply_turn(&mut state, "I lean toward the redundant relay design", GraphDiff::default());
        assert_eq!(state.graph.probe_history.last().map(|p| p.choice), Some(ExpandedChoice::PreferA), "{:?}", state.graph.probe_history);
        assert_eq!(state.revision, before + 1);
    }

    #[test]
    fn solver_brief_flags_lock_respecting_border_overrun_p1_2() {
        // $11,000 fixed + $10,000 locked option = $21,000 booked vs an
        // $18,000 cap: BorderStatus.state must be Overrun and the brief
        // must say so (never "all accounted borders within ceilings").
        let mut g = empty_graph();
        g.resource_borders.push(ResourceBorder { provisional: false, id: "budget_usd".into(), label: "Grant cap <= 18000 USD".into(), ceiling: 18_000.0, unit: "USD".into(), hard_limit: true, stretch_ceiling: None });
        g.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "rollout_scope".into(), label: "Rollout scope".into(), options: vec!["Staged pilot".into(), "Full rollout".into()] }], incompatibilities: vec![] });
        g.morphology_commitments.locked.insert("rollout_scope".to_string(), "Full rollout".to_string());
        g.morphology_commitments.option_costs = vec![
            OptionCost { dimension: "rollout_scope".into(), option: "Full rollout".into(), border_id: "budget_usd".into(), lower: 10_000.0, upper: 10_000.0 },
            OptionCost { dimension: "rollout_scope".into(), option: "Staged pilot".into(), border_id: "budget_usd".into(), lower: 6_000.0, upper: 6_000.0 },
        ];
        g.modules.push(Module { id: "common_kit".into(), name: "Common kit".into(), purpose: "fixed".into(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![], resource_draws: BTreeMap::from([("budget_usd".to_string(), CredalInterval::new(11_000.0, 11_000.0, "USD").unwrap())]), parent_ideas: vec![]  });
        let state = ElicitationSessionState::new(g, "goal");
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let b = &diag.resource_borders[0];
        assert_eq!(b.state, BorderState::Overrun, "{b:?}");
        assert!((b.total_draw - 21_000.0).abs() < 1e-9, "{b:?}");
        let brief = build_solver_brief(&state, &diag);
        let line2 = brief.lines().nth(1).unwrap_or_default();
        assert!(line2.contains("Overrun"), "brief line2 must flag the overrun: {line2}");
        assert!(line2.contains("21000"), "brief line2 must book the total: {line2}");
        assert!(!line2.contains("all accounted borders within"), "brief must not reassure: {line2}");
    }

    #[test]
    fn solver_brief_names_unaccounted_borders_pr15() {
        let mut g = empty_graph();
        g.resource_borders.push(ResourceBorder { provisional: false, id: "budget_usd".into(), label: "Grant cap".into(), ceiling: 18_000.0, unit: "USD".into(), hard_limit: true, stretch_ceiling: None });
        let state = ElicitationSessionState::new(g, "goal");
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let brief = build_solver_brief(&state, &diag);
        let line2 = brief.lines().nth(1).unwrap_or_default();
        assert!(line2.contains("UNACCOUNTED (0 booked"), "line2: {line2}");
    }

    // ---- Task 1: ordered checks, declined limits, soft prefs, lineage ----

    fn ordered_check_graph() -> ProspectGraph {
        let mut g = empty_graph();
        g.morphology = Some(MorphologicalField {
            dimensions: vec![
                MorphologicalDimension { id: "control".to_string(), label: "Control".to_string(), options: vec!["permute matched junctions".to_string(), "shuffle time within each colony".to_string()] },
                MorphologicalDimension { id: "data".to_string(), label: "Data".to_string(), options: vec!["snapshot graph search".to_string(), "archived observations with history".to_string()] },
            ],
            incompatibilities: vec![],
        });
        g
    }

    #[test]
    fn task1_both_in_order_stores_two_ordered_checks_neither_crossed_out() {
        let mut g = ordered_check_graph();
        // Simulate the original bug state: step 2 crossed out by a
        // singleton nogood and step 1 locked as a single-choice control.
        g.morphology_commitments.nogoods.push(NaryIncompatibility {
            options: vec![ChoiceRef { dimension: "control".to_string(), option: "shuffle time within each colony".to_string() }],
            layer: ConsistencyLayer::Empirical,
            reason: "crossed out by single-choice control".to_string(),
        });
        g.morphology_commitments.locked.insert("control".to_string(), "permute matched junctions".to_string());
        let mut state = ElicitationSessionState::new(g, "fungal twins with history");
        // Even a diff that tries to re-lock/reject must not cross a step out.
        let mut diff = GraphDiff::default();
        diff.locked_add.insert("control".to_string(), "permute matched junctions".to_string());
        diff.nogoods_add.push(NaryIncompatibility {
            options: vec![ChoiceRef { dimension: "control".to_string(), option: "shuffle time within each colony".to_string() }],
            layer: ConsistencyLayer::Empirical,
            reason: "second check ruled out".to_string(),
        });
        let _ = apply_turn(
            &mut state,
            "Permute matched junctions first, then shuffle the history within each colony. I mean both, in order.",
            diff,
        );
        let checks = &state.graph.ordered_checks;
        assert_eq!(checks.len(), 2, "both steps stored: {checks:?}");
        assert_eq!(checks[0].label, "permute matched junctions");
        assert_eq!(checks[1].label, "shuffle time within each colony");
        assert_eq!(checks[0].id, "permute_matched_junctions");
        assert_eq!(checks[1].id, "shuffle_time_within_each_colony");
        // Step 2 cannot run on a static snapshot (automatic rule).
        assert!(checks[1].incompatible_options.iter().any(|r| r.dimension == "data" && r.option == "snapshot graph search"), "{:?}", checks[1]);
        // Neither step crossed out: no singleton lock/nogood remains.
        assert!(!state.graph.morphology_commitments.locked.contains_key("control"), "{:?}", state.graph.morphology_commitments.locked);
        assert!(state.graph.morphology_commitments.nogoods.iter().all(|ng| ng.options.len() != 1), "{:?}", state.graph.morphology_commitments.nogoods);
        // Solver agrees: snapshot is not brave under the ordered plan.
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        assert!(diag.feasible, "{:?}", diag.issues);
        assert_eq!(diag.morphology.as_ref().and_then(|m| m.brave.get("data")).map(|v| v.as_slice()), Some(["archived observations with history".to_string()].as_slice()));
        // Round-trip preserves the sequence.
        let text = toml::to_string_pretty(&state.graph).unwrap();
        let back: ProspectGraph = toml::from_str(&text).unwrap();
        assert_eq!(back.ordered_checks.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), vec!["permute matched junctions", "shuffle time within each colony"]);
        // Compiler exports render the numbered sequence in order.
        for format in [crate::compilers::OutputFormat::Decision, crate::compilers::OutputFormat::Spec, crate::compilers::OutputFormat::Shortlist] {
            let rendered = crate::compilers::render_output_format(&back, &format);
            let first = rendered.find("1. **permute matched junctions**").unwrap_or_else(|| panic!("missing step 1 in {format:?}:\n{rendered}"));
            let second = rendered.find("2. **shuffle time within each colony**").unwrap_or_else(|| panic!("missing step 2 in {format:?}:\n{rendered}"));
            assert!(first < second, "ordered sequence out of order in {format:?}");
            assert!(rendered.contains("### Ordered Checks"), "{rendered}");
        }
        let bundle = crate::compilers::compile_agent_bundle(&back);
        assert_eq!(bundle.ordered_checks.len(), 2);
    }

    #[test]
    fn task1_check_order_micro_dsl_and_facts_to_diff() {
        let facts = parse_micro_dsl("CHECK_ORDER: Permute matched junctions -> Shuffle time within each colony :: history must matter\nASK: Which order?\n").expect("CHECK_ORDER parses");
        assert_eq!(facts.ordered_checks.len(), 1);
        assert!(facts.ordered_checks[0].contains("history must matter"));
        let g = ordered_check_graph();
        let diff = facts_to_diff(&facts, &g);
        let set = diff.ordered_checks_set.clone().expect("ordered sequence set");
        assert_eq!(set.len(), 2, "{set:?}");
        assert_eq!(set[0].label, "permute matched junctions");
        assert_eq!(set[1].label, "shuffle time within each colony");
        assert_eq!(set[0].rationale, "history must matter");
        assert!(set[1].requires_options.iter().any(|r| r.dimension == "control" && r.option == "shuffle time within each colony"));
        let mut g2 = g.clone();
        let summary = apply_graph_diff(&mut g2, &diff);
        assert!(summary.iter().any(|s| s.contains("ordered_checks_set")), "{summary:?}");
        assert_eq!(g2.ordered_checks.len(), 2);
        assert_eq!(g2.ordered_checks[1].label, "shuffle time within each colony");
    }

    #[test]
    fn task1_ordered_check_conflicts_with_snapshot_and_relaxation_restores_archived_data() {
        let mut g = ordered_check_graph();
        g.ordered_checks = vec![
            OrderedCheck { id: "permute_matched_junctions".to_string(), label: "permute matched junctions".to_string(), rationale: String::new(), requires_options: vec![ChoiceRef { dimension: "control".to_string(), option: "permute matched junctions".to_string() }], incompatible_options: vec![] },
            OrderedCheck { id: "shuffle_time_within_each_colony".to_string(), label: "shuffle time within each colony".to_string(), rationale: String::new(), requires_options: vec![ChoiceRef { dimension: "control".to_string(), option: "shuffle time within each colony".to_string() }], incompatible_options: vec![ChoiceRef { dimension: "data".to_string(), option: "snapshot graph search".to_string() }] },
        ];
        // Preview the incompatible static-snapshot data choice.
        g.morphology_commitments.locked.insert("data".to_string(), "snapshot graph search".to_string());
        let diag = WorkspaceSolver::new().analyze(&g);
        assert!(!diag.feasible, "snapshot under a time-shuffle check must conflict");
        let labels: Vec<String> = diag.conflicts.first().map(|c| c.members.iter().map(|m| m.label.clone()).collect()).unwrap_or_default();
        let joined = labels.join(" + ");
        assert!(joined.contains("Ordered check"), "conflict must name the ordered check: {joined}");
        assert!(joined.contains("shuffle time within each colony"), "{joined}");
        assert!(joined.contains("snapshot graph search"), "{joined}");
        // Preferred relaxation drops the preview lock, keeping the check
        // step, and the witness restores the compatible data option.
        let dropped: Vec<String> = diag.preferred_relaxation.iter().map(|m| m.id.to_string()).collect();
        assert!(dropped.iter().any(|id| id == "lock:data"), "preferred relaxation must drop the preview lock: {dropped:?}");
        assert!(!dropped.iter().any(|id| id.starts_with("ordered_check:")), "{dropped:?}");
        assert_eq!(diag.witness.as_ref().and_then(|w| w.get("data")).map(|s| s.as_str()), Some("archived observations with history"));
        // Automatic rule alone (no explicit incompatible_options) flags it too.
        let mut g_auto = g.clone();
        g_auto.ordered_checks[1].incompatible_options.clear();
        let diag_auto = WorkspaceSolver::new().analyze(&g_auto);
        assert!(!diag_auto.feasible);
        let joined_auto: String = diag_auto.conflicts.first().map(|c| c.members.iter().map(|m| m.label.clone()).collect::<Vec<_>>().join(" + ")).unwrap_or_default();
        assert!(joined_auto.contains("Ordered check 2") && joined_auto.contains("snapshot"), "auto rule must name check + snapshot: {joined_auto}");
        assert_eq!(diag_auto.witness.as_ref().and_then(|w| w.get("data")).map(|s| s.as_str()), Some("archived observations with history"));
    }

    fn provisional_limits_graph() -> ProspectGraph {
        let mut g = empty_graph();
        g.morphology = Some(MorphologicalField {
            dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["History twins forecast".to_string(), "Tracer forecast".to_string(), "Static twins forecast".to_string()] }],
            incompatibilities: vec![],
        });
        g.modules.push(stub_module("arch-history_twins_forecast", "History twins forecast", "History twins forecast :: does history matter"));
        g.modules.push(stub_module("arch-tracer_forecast", "Tracer forecast", "Tracer forecast :: tracer alternative"));
        g.resource_borders = vec![
            ResourceBorder { provisional: true, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None },
            ResourceBorder { provisional: true, id: "schedule_days".to_string(), label: "Deadline".to_string(), ceiling: 30.0, unit: "days".to_string(), hard_limit: true, stretch_ceiling: None },
        ];
        g.morphology_commitments.locked.insert("archetype".to_string(), "History twins forecast".to_string());
        g
    }

    #[test]
    fn task1_declining_provisional_limits_removes_and_blocks_reinsertion() {
        let mut state = ElicitationSessionState::new(provisional_limits_graph(), "history twins");
        let _ = apply_turn(&mut state, "Who set $500 and 30 days? Those are not my limits.", GraphDiff::default());
        assert!(state.graph.resource_borders.is_empty(), "declined provisional borders removed: {:?}", state.graph.resource_borders);
        assert!(state.graph.declined_border_ids.contains("budget_usd"), "{:?}", state.graph.declined_border_ids);
        assert!(state.graph.declined_border_ids.contains("schedule_days"));
        // A later provisional re-guess of the same $500 cap is blocked.
        let readd = GraphDiff { borders_add: vec![ResourceBorder { provisional: true, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }], ..GraphDiff::default() };
        let _ = apply_turn(&mut state, "keep going", readd);
        assert!(state.graph.resource_borders.iter().all(|b| b.id != "budget_usd"), "provisional $500 must stay declined: {:?}", state.graph.resource_borders);
        assert!(state.graph.declined_border_ids.contains("budget_usd"));
        // And it is never re-probed, even by an LLM candidate card.
        let recal_probe = base_probe("expanded_tradeoff-budget_usd".to_string(), ElicitationMoveKind::ExpandedTradeoff, "Confirm the $500 ceiling?".to_string(), "stale candidate".to_string(), "Keep", "Raise", vec!["budget_usd".to_string()], None, 1.0, vec![], BTreeMap::new());
        assert!(score_probes(&state, vec![recal_probe]).is_empty(), "declined border must never be re-probed");
        // An explicit positive non-provisional cap clears the decline.
        let positive = GraphDiff { borders_add: vec![ResourceBorder { provisional: false, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 800.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }], ..GraphDiff::default() };
        let _ = apply_graph_diff(&mut state.graph, &positive);
        let budget = state.graph.resource_borders.iter().find(|b| b.id == "budget_usd").expect("explicit positive cap lands");
        assert_eq!(budget.ceiling, 800.0);
        assert!(!state.graph.declined_border_ids.contains("budget_usd"));
        assert!(state.graph.declined_border_ids.contains("schedule_days"), "other decline untouched");
        // Explicit GraphDiff decline also works and is recorded.
        let decline = GraphDiff { borders_decline: vec!["budget_usd".to_string()], ..GraphDiff::default() };
        let _ = apply_graph_diff(&mut state.graph, &decline);
        assert!(state.graph.resource_borders.iter().all(|b| b.id != "budget_usd"));
        assert!(state.graph.declined_border_ids.contains("budget_usd"));
        // Facts-level decline detection (LLM fact text rejecting a guess).
        let g = provisional_limits_graph();
        let facts = AtomicFacts { constraints_or_vetoes: vec!["User rejects the $500 guess \u{2014} not my limit".to_string()], ..AtomicFacts::default() };
        let diff = facts_to_diff(&facts, &g);
        assert!(diff.borders_decline.contains(&"budget_usd".to_string()), "{:?}", diff.borders_decline);
    }

    #[test]
    fn task1_scoped_cost_uncertainty_does_not_reset_chosen_archetype() {
        let mut state = ElicitationSessionState::new(provisional_limits_graph(), "history twins");
        let _ = apply_turn(&mut state, "Yes, keep history effect; I cannot tell you the cost, timing or sample size.", GraphDiff::default());
        assert_eq!(state.graph.morphology_commitments.locked.get("archetype").map(|s| s.as_str()), Some("History twins forecast"), "chosen archetype must stand");
        // Scoped uncertainty is not a decline either: borders stay.
        assert_eq!(state.graph.resource_borders.len(), 2);
        assert!(state.graph.declined_border_ids.is_empty());
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        let probes = synthesize_probes(&state, &diag);
        assert!(!probes.iter().any(|p| p.id == "boundary_scenario-concrete-archetype-clash"), "scoped uncertainty must not trigger Turn-0 re-split clash: {:?}", probes.iter().map(|p| p.id.clone()).collect::<Vec<_>>());
        assert!(!probes.iter().any(|p| p.kind == ElicitationMoveKind::SpaceSplitter && p.target_dimension.as_deref() == Some("archetype")));
        // Unlocked variant: scoped cost/timing uncertainty alone never
        // synthesises the worst-case archetype clash; a genuinely global
        // "can't tell between these archetypes" still does.
        let mut g2 = provisional_limits_graph();
        g2.morphology_commitments.locked.clear();
        let mut state2 = ElicitationSessionState::new(g2, "history twins");
        state2.turn_history.push(SessionTurn { turn: 1, user_answer: "I cannot tell you the cost, timing or sample size".to_string(), probe_id: None, probe_ids: vec![], probe_kind: None, observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let diag2 = WorkspaceSolver::new().analyze(&state2.graph);
        let probes2 = synthesize_probes(&state2, &diag2);
        assert!(!probes2.iter().any(|p| p.id == "boundary_scenario-concrete-archetype-clash"), "scoped uncertainty triggered clash");
        state2.turn_history.last_mut().expect("turn").user_answer = "I genuinely can't tell between these archetypes".to_string();
        let probes3 = synthesize_probes(&state2, &diag2);
        assert!(probes3.iter().any(|p| p.id == "boundary_scenario-concrete-archetype-clash"), "global uncertainty should still clash");
    }

    #[test]
    fn task1_soft_preference_no_empirical_exclusions_and_combine_lineage() {
        let mut g = empty_graph();
        g.morphology = Some(MorphologicalField {
            dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha idea".to_string(), "Beta idea".to_string()] }],
            incompatibilities: vec![],
        });
        g.modules.push(stub_module("arch-alpha_idea", "Alpha idea", "Alpha idea :: first sketch"));
        g.modules.push(stub_module("arch-beta_idea", "Beta idea", "Beta idea :: second sketch"));
        // Soft preference path: restating one known archetype locks it
        // softly, with no Empirical exclusion of the alternative.
        let facts = AtomicFacts { archetypes: vec!["Alpha idea :: chosen sketch".to_string()], ..AtomicFacts::default() };
        let diff = facts_to_diff(&facts, &g);
        assert_eq!(diff.locked_add.get("archetype").map(|s| s.as_str()), Some("Alpha idea"));
        assert!(diff.nogoods_add.is_empty(), "soft preference must not nogood alternatives: {:?}", diff.nogoods_add);
        assert!(diff.incompatibilities_add.is_empty(), "{:?}", diff.incompatibilities_add);
        let _ = apply_graph_diff(&mut g, &diff);
        assert_eq!(g.morphology_commitments.locked.get("archetype").map(|s| s.as_str()), Some("Alpha idea"));
        assert!(g.morphology_commitments.nogoods.is_empty());
        assert!(g.morphology.as_ref().expect("field").incompatibilities.is_empty());
        assert!(g.morphology.as_ref().expect("field").dimensions[0].options.contains(&"Beta idea".to_string()), "alternative stays available");
        // Direct soft-preference helper behaves the same way.
        assert!(record_soft_preference(&mut g, "archetype", "Beta idea"));
        assert_eq!(g.morphology_commitments.locked.get("archetype").map(|s| s.as_str()), Some("Beta idea"));
        assert!(g.morphology_commitments.nogoods.is_empty() && g.morphology.as_ref().expect("field").incompatibilities.is_empty());
        assert!(!record_soft_preference(&mut g, "archetype", "No such idea"));
        assert!(!record_soft_preference(&mut g, "nope", "Beta idea"));
        g.morphology_commitments.locked.clear();
        // Combine: lineage recorded, parents parked (not excluded).
        let module_id = combine_ideas(&mut g, &["Alpha idea", "Beta idea"], "Alpha + Beta idea", "Merged description with history");
        assert_eq!(module_id, "arch-alpha_beta_idea");
        let merged = g.modules.iter().find(|m| m.id == module_id).expect("merged module");
        assert_eq!(merged.parent_ideas, vec!["Alpha idea".to_string(), "Beta idea".to_string()]);
        assert_eq!(merged.purpose, "Merged description with history");
        assert!(merged.aggregate_summary.contains("Merged from: Alpha idea + Beta idea"), "{}", merged.aggregate_summary);
        let arch_opts = &g.morphology.as_ref().expect("field").dimensions[0].options;
        assert!(arch_opts.contains(&"Alpha idea".to_string()) && arch_opts.contains(&"Beta idea".to_string()) && arch_opts.contains(&"Alpha + Beta idea".to_string()), "{arch_opts:?}");
        assert!(g.modules.iter().any(|m| m.id == "arch-alpha_idea") && g.modules.iter().any(|m| m.id == "arch-beta_idea"), "parents parked as fallbacks");
        assert!(g.morphology_commitments.nogoods.is_empty() && g.morphology.as_ref().expect("field").incompatibilities.is_empty(), "combining must not exclude parents");
        let diag = WorkspaceSolver::new().analyze(&g);
        let brave_arch = diag.morphology.as_ref().and_then(|m| m.brave.get("archetype")).cloned().unwrap_or_default();
        assert!(brave_arch.contains(&"Alpha idea".to_string()) && brave_arch.contains(&"Beta idea".to_string()) && brave_arch.contains(&"Alpha + Beta idea".to_string()), "all three viable: {brave_arch:?}");
        let rendered = crate::compilers::render_output_format(&g, &crate::compilers::OutputFormat::Decision);
        assert!(rendered.contains("**Alpha + Beta idea** (merged from Alpha idea + Beta idea)"), "lineage visible in export:\n{rendered}");
    }

    // ---- Task 1 Round 2 (Astra P1/P2 fixes) ----

    fn task1r2_ordered_checks() -> Vec<OrderedCheck> {
        vec![
            OrderedCheck { id: "permute_matched_junctions".to_string(), label: "permute matched junctions".to_string(), rationale: String::new(), requires_options: vec![ChoiceRef { dimension: "control".to_string(), option: "permute matched junctions".to_string() }], incompatible_options: vec![] },
            OrderedCheck { id: "shuffle_time_within_each_colony".to_string(), label: "shuffle time within each colony".to_string(), rationale: String::new(), requires_options: vec![ChoiceRef { dimension: "control".to_string(), option: "shuffle time within each colony".to_string() }], incompatible_options: vec![ChoiceRef { dimension: "data".to_string(), option: "snapshot graph search".to_string() }] },
        ]
    }

    #[test]
    fn task1r2_prior_lock_and_singleton_cleared_when_ordered_span_dimension() {
        // P1-1: a prior single-choice lock (and a preference singleton)
        // on a dimension the ordered sequence spans must not survive.
        let mut g = ordered_check_graph();
        g.morphology_commitments.locked.insert("control".to_string(), "permute matched junctions".to_string());
        g.morphology_commitments.nogoods.push(NaryIncompatibility {
            options: vec![ChoiceRef { dimension: "control".to_string(), option: "shuffle time within each colony".to_string() }],
            layer: ConsistencyLayer::Empirical,
            reason: "soft preference singleton".to_string(),
        });
        let diff = GraphDiff { ordered_checks_add: task1r2_ordered_checks(), ..GraphDiff::default() };
        let _ = apply_graph_diff(&mut g, &diff);
        assert!(!g.morphology_commitments.locked.contains_key("control"), "prior lock superseded: {:?}", g.morphology_commitments.locked);
        assert!(g.morphology_commitments.nogoods.iter().all(|ng| ng.options.len() != 1), "singleton cross-out removed: {:?}", g.morphology_commitments.nogoods);
        let diag = WorkspaceSolver::new().analyze(&g);
        let brave_control = diag.morphology.as_ref().and_then(|m| m.brave.get("control")).cloned().unwrap_or_default();
        assert!(brave_control.contains(&"permute matched junctions".to_string()) && brave_control.contains(&"shuffle time within each colony".to_string()), "both steps brave: {brave_control:?}");
        // Manual graphs too: solver + compiler survival supersede the lock.
        let mut manual = g.clone();
        manual.morphology_commitments.locked.insert("control".to_string(), "permute matched junctions".to_string());
        let diag2 = WorkspaceSolver::new().analyze(&manual);
        let brave2 = diag2.morphology.as_ref().and_then(|m| m.brave.get("control")).cloned().unwrap_or_default();
        assert!(brave2.len() == 2, "solver brave keeps both steps despite manual lock: {brave2:?}");
        let survival = crate::compilers::morph_survival(&manual).expect("survival");
        let surv_control = survival.brave_viable_options.get("control").cloned().unwrap_or_default();
        assert!(surv_control.len() == 2, "compiler survival keeps both steps: {surv_control:?}");
    }

    #[test]
    fn task1r2_bare_both_in_order_resolves_from_probe_and_sibling() {
        // From active-probe A/B labels (no option names in the answer).
        let mut g = ordered_check_graph();
        g.morphology_commitments.locked.insert("control".to_string(), "permute matched junctions".to_string());
        let mut state = ElicitationSessionState::new(g, "fungal twins");
        let probe = base_probe("space_splitter-control".to_string(), ElicitationMoveKind::SpaceSplitter, "Which check first?".to_string(), "r".to_string(), "permute matched junctions", "shuffle time within each colony", vec!["control".to_string()], Some("control".to_string()), 1.0, vec![], BTreeMap::new());
        state.pending_probe = Some(probe.clone());
        state.pending_probe_bundle = vec![probe];
        let _ = apply_turn(&mut state, "I mean both, in order", GraphDiff::default());
        assert_eq!(state.graph.ordered_checks.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), vec!["permute matched junctions", "shuffle time within each colony"], "{:?}", state.graph.ordered_checks);
        assert!(!state.graph.morphology_commitments.locked.contains_key("control"));
        let diag = WorkspaceSolver::new().analyze(&state.graph);
        assert_eq!(diag.morphology.as_ref().and_then(|m| m.brave.get("control")).map(|v| v.len()), Some(2));
        // From previously locked option + sole sibling (generic probe labels).
        let mut g2 = ordered_check_graph();
        g2.morphology_commitments.locked.insert("control".to_string(), "permute matched junctions".to_string());
        let mut state2 = ElicitationSessionState::new(g2, "fungal twins");
        let probe2 = base_probe("expanded_tradeoff-control".to_string(), ElicitationMoveKind::ExpandedTradeoff, "Which check?" .to_string(), "r".to_string(), "Option A", "Option B", vec!["control".to_string()], Some("control".to_string()), 1.0, vec![], BTreeMap::new());
        state2.pending_probe = Some(probe2.clone());
        state2.pending_probe_bundle = vec![probe2];
        let _ = apply_turn(&mut state2, "run both in order", GraphDiff::default());
        assert_eq!(state2.graph.ordered_checks.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), vec!["permute matched junctions", "shuffle time within each colony"], "{:?}", state2.graph.ordered_checks);
        assert!(!state2.graph.morphology_commitments.locked.contains_key("control"));
    }

    #[test]
    fn task1r2_estimate_or_mismatched_value_never_undeclines_stale_border() {
        // P1-2: $50 estimate mention must not un-decline $500, and a
        // $50 stated limit must not confirm a $500 incoming border.
        let mut state = ElicitationSessionState::new(provisional_limits_graph(), "history twins");
        let _ = apply_turn(&mut state, "Who set $500 and 30 days? Those are not my limits.", GraphDiff::default());
        assert!(state.graph.declined_border_ids.contains("budget_usd"));
        let stale = GraphDiff { borders_add: vec![ResourceBorder { provisional: true, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }], ..GraphDiff::default() };
        let _ = apply_turn(&mut state, "archive access estimate $50", stale);
        assert!(state.graph.resource_borders.iter().all(|b| b.id != "budget_usd"), "estimate must not re-add $500: {:?}", state.graph.resource_borders);
        assert!(state.graph.declined_border_ids.contains("budget_usd"), "estimate must not un-decline");
        let mismatched = GraphDiff { borders_add: vec![ResourceBorder { provisional: false, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }], ..GraphDiff::default() };
        let _ = apply_turn(&mut state, "my budget limit is $50", mismatched);
        assert!(state.graph.resource_borders.iter().all(|b| b.id != "budget_usd"), "$50 limit must not confirm $500 border: {:?}", state.graph.resource_borders);
        assert!(state.graph.declined_border_ids.contains("budget_usd"));
        // Matching explicit cap (intent + exact value) DOES un-decline.
        let good = GraphDiff { borders_add: vec![ResourceBorder { provisional: false, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 800.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }], ..GraphDiff::default() };
        let _ = apply_turn(&mut state, "my budget limit is $800", good);
        let budget = state.graph.resource_borders.iter().find(|b| b.id == "budget_usd").expect("matching cap lands");
        assert_eq!(budget.ceiling, 800.0);
        assert!(!state.graph.declined_border_ids.contains("budget_usd"));
    }

    #[test]
    fn task1r2_clause_bound_cap_intent_costs500_but_budget800() {
        // Round-2 P1-2 edge: intent is bound to the clause governing
        // THAT number. "costs $500" must never borrow "my budget"
        // from the next clause.
        let sentence = "The archive costs $500 to access, but my budget is $800";
        assert_eq!(positive_cap_pairs_in_text(sentence), vec![(800.0, "usd".to_string())]);
        let mut state = ElicitationSessionState::new(provisional_limits_graph(), "history twins");
        let _ = apply_turn(&mut state, "Who set $500 and 30 days? Those are not my limits.", GraphDiff::default());
        assert!(state.graph.declined_border_ids.contains("budget_usd"));
        // Stale $500 incoming border + the exact sentence: NOT confirmed.
        let stale = GraphDiff { borders_add: vec![ResourceBorder { provisional: true, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }], ..GraphDiff::default() };
        let _ = apply_turn(&mut state, sentence, stale);
        assert!(state.graph.resource_borders.iter().all(|b| b.id != "budget_usd"), "stale $500 must not be confirmed: {:?}", state.graph.resource_borders);
        assert!(state.graph.declined_border_ids.contains("budget_usd"), "costs-$500 clause must not un-decline");
        // The $800 in the same sentence IS the confirmed cap when a
        // border carrying that exact value arrives.
        let good = GraphDiff { borders_add: vec![ResourceBorder { provisional: false, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 800.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }], ..GraphDiff::default() };
        let _ = apply_turn(&mut state, sentence, good);
        let budget = state.graph.resource_borders.iter().find(|b| b.id == "budget_usd").expect("$800 clause-bound cap lands");
        assert_eq!(budget.ceiling, 800.0);
        assert!(!state.graph.declined_border_ids.contains("budget_usd"));
    }

    #[test]
    fn task1r2_borders_update_provisional_never_overwrites_confirmed() {
        // Round-3 exact case: Turn-t, same diff carries confirmed $800
        // in borders_add and provisional $500 in borders_update. The
        // trailing provisional update must never overwrite/auto-confirm
        // over the confirmed border (guard runs on Turn-t too).
        let confirmed800 = ResourceBorder { provisional: false, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 800.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None };
        let stale500 = ResourceBorder { provisional: true, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None };
        for sentence in [
            "The archive costs $500 to access, but my budget is $800",
            "$500 fee and $800 max budget",
            "budget of $800 even if access costs $500",
        ] {
            assert_eq!(positive_cap_pairs_in_text(sentence), vec![(800.0, "usd".to_string())], "clause-bound pairs for: {sentence}");
            let mut state = ElicitationSessionState::new(provisional_limits_graph(), "history twins");
            let _ = apply_turn(&mut state, "Who set $500 and 30 days? Those are not my limits.", GraphDiff::default());
            assert!(state.graph.declined_border_ids.contains("budget_usd"));
            let diff = GraphDiff { borders_add: vec![confirmed800.clone()], borders_update: vec![stale500.clone()], ..GraphDiff::default() };
            let _ = apply_turn(&mut state, sentence, diff);
            let budget = state.graph.resource_borders.iter().find(|b| b.id == "budget_usd")
                .unwrap_or_else(|| panic!("budget_usd missing for sentence {sentence:?}: {:?}", state.graph.resource_borders));
            assert_eq!(budget.ceiling, 800.0, "sentence: {sentence}");
            assert!(!budget.provisional, "confirmed $800 must stay confirmed (sentence: {sentence}): {budget:?}");
            assert!(!state.graph.declined_border_ids.contains("budget_usd"), "sentence: {sentence}");
        }
        // Same-diff case at the session-diff layer too (no answer path):
        // declined set cleared by the confirmed add, trailing provisional
        // update still blocked by the all-turns overwrite guard.
        let mut state = ElicitationSessionState::new(provisional_limits_graph(), "history twins");
        state.graph.resource_borders.retain(|b| b.id != "budget_usd");
        state.graph.declined_border_ids.insert("budget_usd".to_string());
        state.turn_history.push(SessionTurn { turn: 0, user_answer: String::new(), probe_id: None, probe_ids: vec![], probe_kind: None, observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None });
        let diff = GraphDiff { borders_add: vec![confirmed800], borders_update: vec![stale500], ..GraphDiff::default() };
        let summary = apply_diff(&mut state, &diff);
        assert!(summary.iter().any(|s| s.contains("skip border overwrite")), "{summary:?}");
        let budget = state.graph.resource_borders.iter().find(|b| b.id == "budget_usd").expect("budget present");
        assert_eq!(budget.ceiling, 800.0);
        assert!(!budget.provisional, "{budget:?}");
    }

    #[test]
    fn task1r2_splitter_prefer_soft_unless_hard_language() {
        // P1-3 soft: bare PreferA on a multi-option splitter records
        // Normative disfavor only; feasibility brave is intact.
        let build = || {
            let mut g = empty_graph();
            g.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "cell".to_string(), label: "Cell".to_string(), options: vec!["a1".to_string(), "a2".to_string(), "b1".to_string(), "b2".to_string()] }], incompatibilities: vec![] });
            let mut state = ElicitationSessionState::new(g, "sensor");
            let probe = base_probe("space_splitter-cell-x".to_string(), ElicitationMoveKind::SpaceSplitter, "Which side?".to_string(), "r".to_string(), "a1 / a2", "b1 / b2", vec!["cell".to_string()], Some("cell".to_string()), 1.0, vec![], BTreeMap::new());
            state.pending_probe = Some(probe.clone());
            state.pending_probe_bundle = vec![probe];
            state
        };
        let mut soft = build();
        let _ = apply_turn(&mut soft, "PreferA", GraphDiff::default());
        assert!(!soft.graph.morphology_commitments.locked.contains_key("cell"));
        assert!(!soft.graph.morphology_commitments.nogoods.is_empty());
        assert!(soft.graph.morphology_commitments.nogoods.iter().all(|n| n.layer == ConsistencyLayer::Normative), "soft PreferA must be Normative only: {:?}", soft.graph.morphology_commitments.nogoods);
        let diag = WorkspaceSolver::new().analyze(&soft.graph);
        let brave = diag.morphology.as_ref().and_then(|m| m.brave.get("cell")).cloned().unwrap_or_default();
        assert_eq!(brave, vec!["a1".to_string(), "a2".to_string(), "b1".to_string(), "b2".to_string()], "normatively disfavored options stay feasible");
        assert_eq!(preferred_brave_options(&soft.graph, "cell", &brave), vec!["a1".to_string(), "a2".to_string()]);
        // Hard: explicit veto language keeps Empirical elimination.
        let mut hard = build();
        let _ = apply_turn(&mut hard, "PreferA - veto the other side, never use b1 or b2", GraphDiff::default());
        assert!(hard.graph.morphology_commitments.nogoods.iter().any(|n| n.layer == ConsistencyLayer::Empirical), "hard language must eliminate empirically: {:?}", hard.graph.morphology_commitments.nogoods);
        let diag_hard = WorkspaceSolver::new().analyze(&hard.graph);
        let brave_hard = diag_hard.morphology.as_ref().and_then(|m| m.brave.get("cell")).cloned().unwrap_or_default();
        assert_eq!(brave_hard, vec!["a1".to_string(), "a2".to_string()]);
    }

    #[test]
    fn task1r2_three_step_ordered_checks_split_all_separators() {
        // P2-1: "first A, then B, then C" and "A -> B -> C" both yield 3.
        let mut g = ordered_check_graph();
        if let Some(field) = &mut g.morphology {
            field.dimensions[0].options.push("hold-out validation".to_string());
        }
        let facts = parse_micro_dsl("CHECK_ORDER: first permute matched junctions, then shuffle time within each colony, then hold-out validation :: three steps\nASK: ok?").expect("facts");
        let diff = facts_to_diff(&facts, &g);
        let set = diff.ordered_checks_set.clone().expect("set");
        assert_eq!(set.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), vec!["permute matched junctions", "shuffle time within each colony", "hold-out validation"], "{set:?}");
        let facts2 = parse_micro_dsl("CHECK_ORDER: permute matched junctions -> shuffle time within each colony -> hold-out validation").expect("facts2");
        let diff2 = facts_to_diff(&facts2, &g);
        let set2 = diff2.ordered_checks_set.clone().expect("set2");
        assert_eq!(set2.len(), 3, "{set2:?}");
        assert_eq!(set2[2].label, "hold-out validation");
        // Raw-answer three-step detection as well.
        let mut state = ElicitationSessionState::new(g, "fungal twins");
        let _ = apply_turn(&mut state, "first permute matched junctions, then shuffle time within each colony, then hold-out validation", GraphDiff::default());
        assert_eq!(state.graph.ordered_checks.len(), 3, "{:?}", state.graph.ordered_checks);
        assert_eq!(state.graph.ordered_checks[2].label, "hold-out validation");
    }

    #[test]
    fn task1r2_combine_ideas_resolves_arch_module_ids() {
        // P2-2: arch-* ids resolve to option labels, no duplicate options.
        let mut g = empty_graph();
        g.morphology = Some(MorphologicalField {
            dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha idea".to_string(), "Beta idea".to_string()] }],
            incompatibilities: vec![],
        });
        g.modules.push(stub_module("arch-alpha_idea", "Alpha idea", "Alpha idea :: first sketch"));
        g.modules.push(stub_module("arch-beta_idea", "Beta idea", "Beta idea :: second sketch"));
        let module_id = combine_ideas(&mut g, &["arch-alpha_idea", "arch-beta_idea"], "Alpha + Beta idea", "Merged description");
        let merged = g.modules.iter().find(|m| m.id == module_id).expect("merged module");
        assert_eq!(merged.parent_ideas, vec!["Alpha idea".to_string(), "Beta idea".to_string()]);
        let opts = &g.morphology.as_ref().expect("field").dimensions[0].options;
        assert_eq!(opts.len(), 3, "no duplicate archetype options from arch ids: {opts:?}");
        assert!(opts.iter().all(|o| !o.starts_with("arch-")), "{opts:?}");
    }

    #[test]
    fn prefilled_think_prefix_stripped_in_micro_dsl_pr15() {
        // Qwen3/R1-style prefilled think: reasoning (incl. directive-
        // looking lines) precedes the first </think> and must not inject.
        let raw = "thinking through VETO: bogus reasoning veto\nARCHETYPE: Bogus reasoning archetype :: x :: y\n</think>\nCAP: budget <= 10 USD HARD";
        let facts = parse_micro_dsl(raw).expect("facts after leading think");
        assert!(facts.constraints_or_vetoes.is_empty(), "reasoning veto leaked: {:?}", facts.constraints_or_vetoes);
        assert!(facts.archetypes.is_empty(), "reasoning archetype leaked: {:?}", facts.archetypes);
        assert_eq!(facts.caps_or_borders.len(), 1);
    }

    #[test]
    fn freeform_prose_carries_no_fabricated_strength_p1_1() {
        // P1-1 (Task 2 Round 2): plain freeform prose must store NO
        // strength band — never a fabricated noticeable (3x).
        let card = base_probe("p1".to_string(), ElicitationMoveKind::SpaceSplitter, "Which tray method?".to_string(), "r".to_string(), "Alpha tray", "Beta tray", vec![], None, 1.0, vec![], BTreeMap::new());
        let mut state = ElicitationSessionState::new(empty_graph(), "dinner");
        state.pending_probe = Some(card.clone());
        state.pending_probe_bundle = vec![card];
        apply_turn(&mut state, "the kitchen light works best in the mornings", GraphDiff::default());
        let last = state.graph.probe_history.last().expect("probe response recorded");
        assert_eq!(last.choice, ExpandedChoice::FreeformResponse, "plain prose is freeform: {last:?}");
        assert_eq!(last.strength, None, "freeform prose must not fabricate noticeable (3x): {last:?}");
        // An explicitly stated strength keyword IS recorded.
        let card2 = base_probe("p2".to_string(), ElicitationMoveKind::SpaceSplitter, "Which tray method?".to_string(), "r".to_string(), "Alpha tray", "Beta tray", vec![], None, 1.0, vec![], BTreeMap::new());
        state.pending_probe = Some(card2.clone());
        state.pending_probe_bundle = vec![card2];
        apply_turn(&mut state, "I strongly feel the mornings matter most", GraphDiff::default());
        let last2 = state.graph.probe_history.last().expect("second response");
        assert_eq!(last2.choice, ExpandedChoice::FreeformResponse, "{last2:?}");
        assert_eq!(last2.strength, Some(RelativeOddsBand::Strong10x), "explicit 'strongly' keyword recorded: {last2:?}");
        // Recognized choices keep the default noticeable band.
        assert_eq!(strength_for_answer(ExpandedChoice::PreferA, "Alpha tray"), Some(RelativeOddsBand::Noticeable3x));
        assert_eq!(explicit_strength_from_text("nothing stated here"), None);
        // P1-B (Round 3): substring lookalikes and negations must
        // NEVER attach a strength — whole ASCII words only.
        assert_eq!(explicit_strength_from_text("I feel indecisive about Armstrong"), None, "indecisive/Armstrong substrings must not match decisive/strong");
        assert_eq!(explicit_strength_from_text("not strong at all"), None);
        assert_eq!(explicit_strength_from_text("not decisive, barely"), None);
        assert_eq!(explicit_strength_from_text("never noticeable, honestly"), None);
        assert_eq!(explicit_strength_from_text("a strongly held view"), Some(RelativeOddsBand::Strong10x));
        assert_eq!(explicit_strength_from_text("decisive, no question"), Some(RelativeOddsBand::Decisive30xPlus));
        // End-to-end through apply_turn: the Astra repro sentence.
        let card3 = base_probe("p3".to_string(), ElicitationMoveKind::SpaceSplitter, "Which tray method?".to_string(), "r".to_string(), "Alpha tray", "Beta tray", vec![], None, 1.0, vec![], BTreeMap::new());
        state.pending_probe = Some(card3.clone());
        state.pending_probe_bundle = vec![card3];
        apply_turn(&mut state, "I feel indecisive about Armstrong", GraphDiff::default());
        let last3 = state.graph.probe_history.last().expect("third response");
        assert_eq!(last3.choice, ExpandedChoice::FreeformResponse, "{last3:?}");
        assert_eq!(last3.strength, None, "indecisive/Armstrong prose carries no fabricated strength: {last3:?}");
    }

    #[test]
    fn probe_response_strength_serde_backcompat_p1_1() {
        // Legacy JSON WITH a strength field still loads as Some(..);
        // a missing field loads as None (no fabricated default), and
        // None serializes without the key at all (toml stands in for
        // JSON here — prospector-core stays serde_json-free).
        let legacy: ProbeResponse = toml::from_str("probe_id = \"p1\"\nchoice = \"prefer_a\"\nstrength = \"noticeable3x\"\n").expect("legacy strength loads");
        assert_eq!(legacy.strength, Some(RelativeOddsBand::Noticeable3x));
        let modern: ProbeResponse = toml::from_str("probe_id = \"p1\"\nchoice = \"freeform_response\"\n").expect("missing strength loads as None");
        assert_eq!(modern.strength, None);
        let text = toml::to_string(&modern).expect("serialize");
        assert!(!text.contains("strength"), "None strength omitted on serialize: {text}");
    }

    // ---- Task 3 board sync ---------------------------------------------------

    fn board_test_graph() -> ProspectGraph {
        let mut g = empty_graph();
        g.title = "Board test".to_string();
        g.morphology = Some(MorphologicalField {
            dimensions: vec![MorphologicalDimension {
                id: "archetype".to_string(),
                label: "Archetype".to_string(),
                options: vec!["Alpha idea".to_string(), "Beta idea".to_string(), "Gamma idea".to_string()],
            }],
            incompatibilities: vec![],
        });
        for (id, name, desc) in [
            ("arch-alpha_idea", "Alpha idea", "first sketch"),
            ("arch-beta_idea", "Beta idea", "second sketch"),
            ("arch-gamma_idea", "Gamma idea", "third sketch"),
        ] {
            g.modules.push(Module {
                id: id.to_string(),
                name: name.to_string(),
                purpose: format!("{name} :: {desc}"),
                aggregate_summary: String::new(),
                phase: WorkspacePhase::PossibilitySpace,
                decisions: vec![],
                arguments: vec![],
                resource_draws: BTreeMap::new(),
                parent_ideas: vec![],
            });
        }
        g.resource_borders = vec![
            ResourceBorder { id: "budget_usd".to_string(), label: "Budget <= 500 USD".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None, provisional: false },
            ResourceBorder { id: "schedule_days".to_string(), label: "Deadline <= 30 days".to_string(), ceiling: 30.0, unit: "days".to_string(), hard_limit: true, stretch_ceiling: None, provisional: false },
        ];
        g.declined_border_ids.insert("schedule_days".to_string());
        g
    }

    fn board_node_by_text<'a>(g: &'a ProspectGraph, text: &str) -> &'a BoardNode {
        g.board_nodes.iter().find(|n| n.text == text).unwrap_or_else(|| panic!("no board node {text:?} in {:?}", g.board_nodes.iter().map(|n| &n.text).collect::<Vec<_>>()))
    }

    #[test]
    fn sync_board_from_graph_makes_three_ideas_on_a_grid() {
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        let ideas: Vec<&BoardNode> = g.board_nodes.iter().filter(|n| n.kind == BoardNodeKind::Idea).collect();
        assert_eq!(ideas.len(), 3, "{:?}", g.board_nodes);
        // Non-overlapping auto-layout.
        for pair in ideas.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert!((a.x - b.x).abs() >= 264.0 || (a.y - b.y).abs() >= 180.0, "overlapping ideas: {a:?} {b:?}");
        }
        assert_eq!(board_node_by_text(&g, "Alpha idea").detail, "first sketch");
    }

    #[test]
    fn combine_ideas_preserves_parent_coordinates_and_makes_join_edges() {
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        let beta_pos = (board_node_by_text(&g, "Beta idea").x, board_node_by_text(&g, "Beta idea").y);
        // Manual board gestures: drag + edit + park Alpha.
        {
            let alpha = g.board_nodes.iter_mut().find(|n| n.text == "Alpha idea").expect("alpha");
            alpha.x = 999.0;
            alpha.y = 777.0;
            alpha.text = "Alpha idea (edited)".to_string();
            alpha.state = BoardNodeState::Park;
        }
        combine_ideas(&mut g, &["Alpha idea", "Beta idea"], "Alpha Beta idea", "merged sketch");
        let alpha = board_node_by_text(&g, "Alpha idea (edited)");
        assert_eq!((alpha.x, alpha.y), (999.0, 777.0), "parent coordinates preserved");
        assert_eq!(alpha.state, BoardNodeState::Park, "manual Park preserved");
        let beta = board_node_by_text(&g, "Beta idea");
        assert_eq!((beta.x, beta.y), beta_pos, "beta coordinates preserved");
        let merged = board_node_by_text(&g, "Alpha Beta idea");
        for parent_text in ["Alpha idea (edited)", "Beta idea"] {
            let parent = board_node_by_text(&g, parent_text);
            assert!(g.board_edges.iter().any(|e| e.a == parent.id && e.b == merged.id && e.kind == BoardEdgeKind::Join), "Join {parent_text} -> merged missing: {:?}", g.board_edges);
        }
    }

    #[test]
    fn factual_unknown_answer_becomes_a_check_card() {
        let mut g = board_test_graph();
        g.probe_history.push(ProbeResponse {
            probe_id: "p_unknown".to_string(),
            target_node_ids: vec![],
            choice: ExpandedChoice::FreeformResponse,
            strength: None,
            depends_condition: Some("I am not sure whether archives exist".to_string()),
            spike_question: None,
            bucket_allocation: None,
            notes: "I am not sure whether archives exist".to_string(),
        });
        g.probe_history.push(ProbeResponse {
            probe_id: "p_spike".to_string(),
            target_node_ids: vec![],
            choice: ExpandedChoice::DeferToSpike,
            strength: None,
            depends_condition: None,
            spike_question: Some("Check whether archive holdings exist".to_string()),
            bucket_allocation: None,
            notes: "DeferToSpike".to_string(),
        });
        sync_board_from_graph(&mut g);
        assert!(g.board_nodes.iter().any(|n| n.kind == BoardNodeKind::Check && n.text.contains("archives exist")), "uncertain answer must become a Check: {:?}", g.board_nodes);
        assert!(g.board_nodes.iter().any(|n| n.kind == BoardNodeKind::Check && n.text.contains("archive holdings")), "DeferToSpike must become a Check: {:?}", g.board_nodes);
    }

    #[test]
    fn t6_warrant_note_separates_assumption_and_action_once() {
        // Audit finding 7 (captured seed graph shape): claim repeats
        // inside the warrant, and the spike action appears truncated
        // in the warrant and full in the undercutter. The board note
        // must show the assumption once and the full action once,
        // with no internal marker.
        let mut g = board_test_graph();
        g.modules.push(crate::models::Module {
            id: "warrants_and_spikes".to_string(),
            name: "Warrants & Spikes".to_string(),
            purpose: "Unspoken bridge assumptions and the spikes that verify them.".to_string(),
            aggregate_summary: String::new(),
            phase: WorkspacePhase::PossibilitySpace,
            decisions: vec![],
            arguments: vec![ArgumentNode {
                id: "neighbors_will_return".to_string(),
                claim: "Neighbors will return seed :: assumes enough experienced gardeners live nearby".to_string(),
                grounds: vec![],
                warrant: "Neighbors will return seed :: assumes enough experienced gardeners live nearby; one person taking everything empties the stock after year one ; spike: survey 20 households this week, counting how many alre\u{2026}".to_string(),
                rebutters: vec![],
                undercutters: vec!["spike: survey 20 households this week, counting how many already garden and how many have saved seed before".to_string()],
                supports: vec![],
            }],
            resource_draws: BTreeMap::new(),
            parent_ideas: vec![],
        });
        sync_board_from_graph(&mut g);
        let node = g
            .board_nodes
            .iter()
            .find(|n| n.kind == BoardNodeKind::Check && n.text.contains("Neighbors will return"))
            .expect("warrant check note");
        let joined = format!("{} \u{2014} {}", node.text, node.detail);
        assert!(!joined.contains("spike:"), "internal marker leaked: {joined}");
        assert!(!joined.contains("alre\u{2026}"), "truncated action kept: {joined}");
        assert_eq!(joined.matches("Neighbors will return").count(), 1, "assumption repeated: {joined}");
        assert_eq!(joined.matches("survey 20 households").count(), 1, "action repeated: {joined}");
        assert!(joined.contains("already garden and how many have saved seed before"), "full action missing: {joined}");
        assert!(joined.contains("one person taking everything"), "failure condition missing: {joined}");
    }

    #[test]
    fn reaudit_n6_note_dedupe_keeps_authored_prefix_segments() {
        // Reaudit N6 (sync-side mirror): `Call Jo` is a plain prefix
        // of `Call Jordan` with no truncation marker, so it is a
        // complete instruction, not a truncated duplicate. An
        // explicitly marker-truncated segment still yields to its
        // fuller form.
        let kept = dedupe_note_segments(
            "Calendar",
            vec!["Call Jo".to_string(), "Call Jordan".to_string(), "order labels".to_string()],
        );
        assert_eq!(kept, vec!["Call Jo", "Call Jordan", "order labels"]);
        let deduped = dedupe_note_segments(
            "Calendar",
            vec![
                "survey households, counting how many alre\u{2026}".to_string(),
                "survey households, counting how many already garden".to_string(),
            ],
        );
        assert_eq!(deduped, vec!["survey households, counting how many already garden"]);
    }

    #[test]
    fn reaudit_7_sync_cleans_stored_derived_node_markers_and_terms() {
        // A derived note stored before the marker/fragment fixes is
        // cleaned in place by the next graph->board sync; the same
        // legacy text on a manual note is authored and untouched by
        // the cleanup pass (exports still scrub it).
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        let idea = g.board_nodes.iter_mut().find(|n| n.text == "Alpha idea").expect("alpha idea");
        assert!(idea.source_ref.as_deref().is_some_and(|s| s.starts_with("module:")));
        idea.detail = "spike: survey households this week \u{2014} spike: survey households this week; budget is a hard border for archetypes".to_string();
        sync_board_from_graph(&mut g);
        let idea = g.board_nodes.iter().find(|n| n.text == "Alpha idea").expect("alpha idea after sync");
        assert!(!idea.detail.contains("spike:"), "marker leaked: {}", idea.detail);
        assert!(!idea.detail.contains("hard border"), "internal term leaked: {}", idea.detail);
        assert!(!idea.detail.contains("archetypes"), "internal term leaked: {}", idea.detail);
        assert!(idea.detail.contains("survey households this week"), "action lost: {}", idea.detail);
    }

    #[test]
    fn t6_answered_probe_replies_do_not_become_open_checks() {
        // Audit finding 7 (recorded session shape): a substantive
        // free-form reply recorded as depends_condition/notes is an
        // answered question, not an open task -- even when the prose
        // happens to contain uncertainty vocabulary. A plain choice
        // is likewise answered. Short uncertainty and explicit
        // deferral remain open checks (covered above).
        let mut g = board_test_graph();
        let long_answer = "Yes, I would keep a real history effect even if ordinary graphs suffice. But then I would drop the category theory headline. Until we find usable records I cannot tell you the cost, timing or sample size. What is the smallest decisive test and how should we verify it on held-out colonies?".to_string();
        g.probe_history.push(ProbeResponse {
            probe_id: "p_answered".to_string(),
            target_node_ids: vec![],
            choice: ExpandedChoice::FreeformResponse,
            strength: None,
            depends_condition: Some(long_answer.clone()),
            spike_question: None,
            bucket_allocation: None,
            notes: long_answer.clone(),
        });
        g.probe_history.push(ProbeResponse {
            probe_id: "p_try".to_string(),
            target_node_ids: vec![],
            choice: ExpandedChoice::FreeformResponse,
            strength: None,
            depends_condition: Some("Try twins first.".to_string()),
            spike_question: None,
            bucket_allocation: None,
            notes: "Try twins first.".to_string(),
        });
        g.probe_history.push(ProbeResponse {
            probe_id: "p_chosen".to_string(),
            target_node_ids: vec!["archetype".to_string()],
            choice: ExpandedChoice::PreferA,
            strength: None,
            depends_condition: None,
            spike_question: None,
            bucket_allocation: None,
            notes: "A, specifically the combined forecast. A faint cord we cannot see should count as unknown.".to_string(),
        });
        sync_board_from_graph(&mut g);
        let check_texts: Vec<&str> = g.board_nodes.iter().filter(|n| n.kind == BoardNodeKind::Check).map(|n| n.text.as_str()).collect();
        assert!(!check_texts.iter().any(|t| t.contains("real history effect")), "answered reply became a check: {check_texts:?}");
        assert!(!check_texts.iter().any(|t| t.contains("Try twins first")), "answered reply became a check: {check_texts:?}");
        assert!(!check_texts.iter().any(|t| t.contains("count as unknown")), "answered choice became a check: {check_texts:?}");
    }

    #[test]
    fn apply_turn_uncertain_answer_lands_on_board_as_check() {
        let mut state = ElicitationSessionState::new(board_test_graph(), "goal");
        state.hypotheses = vec![hyp_of("h1", "archetype=Alpha idea")];
        let card = base_probe("p_board".to_string(), ElicitationMoveKind::SpaceSplitter, "Which idea?" .to_string(), "r".to_string(), "Alpha idea", "Beta idea", vec![], Some("archetype".to_string()), 1.0, vec![], BTreeMap::new());
        state.pending_probe = Some(card.clone());
        state.pending_probe_bundle = vec![card];
        apply_turn(&mut state, "I am not sure whether archives exist", GraphDiff::default());
        assert!(state.graph.board_nodes.iter().any(|n| n.kind == BoardNodeKind::Check && n.text.contains("archives")), "apply_turn must sync the board: {:?}", state.graph.board_nodes);
    }

    #[test]
    fn declined_border_never_becomes_a_rule_card() {
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        assert!(g.board_nodes.iter().any(|n| n.kind == BoardNodeKind::Rule && n.text.contains("500")), "confirmed budget is a Rule: {:?}", g.board_nodes);
        assert!(!g.board_nodes.iter().any(|n| n.kind == BoardNodeKind::Rule && n.text.contains("30 days")), "declined border must not appear: {:?}", g.board_nodes);
        // Even if a declined border lingers in the list, re-sync prunes it.
        g.declined_border_ids.remove("schedule_days");
        sync_board_from_graph(&mut g);
        assert!(g.board_nodes.iter().any(|n| n.kind == BoardNodeKind::Rule && n.text.contains("30 days")), "un-declined border becomes a Rule");
        g.declined_border_ids.insert("schedule_days".to_string());
        sync_board_from_graph(&mut g);
        assert!(!g.board_nodes.iter().any(|n| n.kind == BoardNodeKind::Rule && n.text.contains("30 days")), "re-declined border is pruned: {:?}", g.board_nodes);
    }

    #[test]
    fn sync_graph_from_board_lead_locks_park_stays_soft_drop_excludes() {
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        for (text, state) in [("Alpha idea", BoardNodeState::Lead), ("Beta idea", BoardNodeState::Park), ("Gamma idea", BoardNodeState::Drop)] {
            g.board_nodes.iter_mut().find(|n| n.text == text).expect(text).state = state;
        }
        sync_graph_from_board(&mut g);
        assert_eq!(g.morphology_commitments.locked.get("archetype"), Some(&"Alpha idea".to_string()));
        let nogoods_for = |graph: &ProspectGraph, opt: &str| {
            graph.morphology_commitments.nogoods.iter().filter(|ng| ng.options.len() == 1 && ng.options[0].option == opt).map(|ng| (ng.layer, ng.reason.clone())).collect::<Vec<_>>()
        };
        assert!(nogoods_for(&g, "Alpha idea").is_empty(), "Lead emits no exclusions: {:?}", nogoods_for(&g, "Alpha idea"));
        assert!(nogoods_for(&g, "Beta idea").iter().all(|(layer, _)| *layer == ConsistencyLayer::Normative), "Park is soft only: {:?}", nogoods_for(&g, "Beta idea"));
        assert!(nogoods_for(&g, "Gamma idea").iter().any(|(layer, reason)| *layer == ConsistencyLayer::Empirical && reason.starts_with("Ruled out on the board")), "Drop excludes: {:?}", nogoods_for(&g, "Gamma idea"));
        // Reopening Gamma removes exactly the board-origin exclusion.
        g.board_nodes.iter_mut().find(|n| n.text == "Gamma idea").expect("gamma").state = BoardNodeState::Open;
        sync_graph_from_board(&mut g);
        assert!(nogoods_for(&g, "Gamma idea").is_empty(), "reopened board exclusion removed: {:?}", nogoods_for(&g, "Gamma idea"));
    }

    #[test]
    fn ordered_checks_chain_with_need_edges_on_board() {
        let mut g = board_test_graph();
        g.ordered_checks = vec![
            OrderedCheck { id: "step_one".to_string(), label: "Permute matched junctions".to_string(), rationale: String::new(), requires_options: vec![], incompatible_options: vec![] },
            OrderedCheck { id: "step_two".to_string(), label: "Shuffle history".to_string(), rationale: "second".to_string(), requires_options: vec![], incompatible_options: vec![] },
        ];
        sync_board_from_graph(&mut g);
        let s1 = board_node_by_text(&g, "Permute matched junctions");
        let s2 = board_node_by_text(&g, "Shuffle history");
        assert_eq!(s1.kind, BoardNodeKind::Check);
        assert!(g.board_edges.iter().any(|e| e.a == s1.id && e.b == s2.id && e.kind == BoardEdgeKind::Need), "step1 -> step2 Need missing: {:?}", g.board_edges);
    }

    // ---- Task 3 Round-2 regression tests --------------------------------------

    fn set_board_state(g: &mut ProspectGraph, text: &str, state: BoardNodeState) {
        g.board_nodes.iter_mut().find(|n| n.text == text).unwrap_or_else(|| panic!("no node {text}")).state = state;
    }

    #[test]
    fn round2_lead_to_open_park_drop_clears_lock_and_restores_cleanly() {
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        let locked = |g: &ProspectGraph| g.morphology_commitments.locked.get("archetype").cloned();
        let board_nogoods = |g: &ProspectGraph, opt: &str| g.morphology_commitments.nogoods.iter().filter(|ng| ng.options.len() == 1 && ng.options[0].option == opt && (ng.reason.starts_with("Ruled out on the board") || ng.reason.starts_with("Set aside on the board"))).count();
        set_board_state(&mut g, "Alpha idea", BoardNodeState::Lead);
        sync_graph_from_board(&mut g);
        assert_eq!(locked(&g).as_deref(), Some("Alpha idea"));
        // Lead -> Open: lock cleared, and the board sync must not snap back.
        set_board_state(&mut g, "Alpha idea", BoardNodeState::Open);
        sync_graph_from_board(&mut g);
        assert_eq!(locked(&g), None, "Open must clear the stale lock");
        sync_board_from_graph(&mut g);
        assert_eq!(board_node_by_text(&g, "Alpha idea").state, BoardNodeState::Open, "Open must not snap back to Lead");
        // Lead -> Drop: lock cleared (no false self-conflict), nogood added.
        set_board_state(&mut g, "Alpha idea", BoardNodeState::Lead);
        sync_graph_from_board(&mut g);
        assert_eq!(locked(&g).as_deref(), Some("Alpha idea"));
        set_board_state(&mut g, "Alpha idea", BoardNodeState::Drop);
        sync_graph_from_board(&mut g);
        assert_eq!(locked(&g), None, "Drop must clear the lock");
        assert_eq!(board_nogoods(&g, "Alpha idea"), 1, "Drop adds exactly its nogood");
        // Drop -> Lead: nogood removed, lock restored.
        set_board_state(&mut g, "Alpha idea", BoardNodeState::Lead);
        sync_graph_from_board(&mut g);
        assert_eq!(locked(&g).as_deref(), Some("Alpha idea"));
        assert_eq!(board_nogoods(&g, "Alpha idea"), 0, "Choose must remove the board-drop nogood");
        // Lead -> Park: lock cleared, soft marker only. Park -> Open cleans both.
        set_board_state(&mut g, "Alpha idea", BoardNodeState::Park);
        sync_graph_from_board(&mut g);
        assert_eq!(locked(&g), None);
        assert_eq!(board_nogoods(&g, "Alpha idea"), 1);
        set_board_state(&mut g, "Alpha idea", BoardNodeState::Open);
        sync_graph_from_board(&mut g);
        assert_eq!(board_nogoods(&g, "Alpha idea"), 0, "Reopen must remove park/drop markers");
    }

    #[test]
    fn round2_stale_board_snapshot_does_not_undo_graph_lock() {
        // A board snapshot that has NOT changed since the last sync is
        // not a gesture: a lock edited directly in the graph (e.g. a
        // stateless /api/analyze preview candidate) must survive
        // sync_graph_from_board, and the board then re-derives from it.
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        g.morphology_commitments.locked.insert("archetype".to_string(), "Alpha idea".to_string());
        g.morphology_commitments.nogoods.push(NaryIncompatibility { options: vec![ChoiceRef { dimension: "archetype".to_string(), option: "Alpha idea".to_string() }], layer: ConsistencyLayer::Empirical, reason: "preview-only elimination".to_string() });
        sync_graph_from_board(&mut g);
        assert_eq!(g.morphology_commitments.locked.get("archetype").map(String::as_str), Some("Alpha idea"), "stale Open sticky must not unlock");
        sync_board_from_graph(&mut g);
        assert_eq!(board_node_by_text(&g, "Alpha idea").state, BoardNodeState::Drop);
        sync_graph_from_board(&mut g);
        assert_eq!(g.morphology_commitments.locked.get("archetype").map(String::as_str), Some("Alpha idea"));
        assert_eq!(g.morphology_commitments.nogoods.iter().filter(|ng| ng.options.len() == 1 && ng.options[0].option == "Alpha idea").count(), 1, "no duplicate board nogood minted");
    }

    #[test]
    fn round2_deleted_stickies_remove_backings_and_never_resurrect() {
        let mut g = board_test_graph();
        sync_board_from_graph(&mut g);
        // Deleting a locked idea removes module + option + lock.
        g.morphology_commitments.locked.insert("archetype".to_string(), "Beta idea".to_string());
        sync_board_from_graph(&mut g);
        assert_eq!(board_node_by_text(&g, "Beta idea").state, BoardNodeState::Lead);
        g.board_nodes.retain(|n| n.text != "Beta idea");
        sync_graph_from_board(&mut g);
        assert!(!g.modules.iter().any(|m| m.id == "arch-beta_idea"), "module backing deleted");
        assert!(!g.morphology.as_ref().expect("morph").dimensions.iter().any(|d| d.options.iter().any(|o| o == "Beta idea")), "archetype option deleted");
        assert!(!g.morphology_commitments.locked.contains_key("archetype"), "lock cleaned");
        sync_board_from_graph(&mut g);
        assert!(!g.board_nodes.iter().any(|n| n.text.contains("Beta")), "deleted idea never resurrects: {:?}", g.board_nodes.iter().map(|n| &n.text).collect::<Vec<_>>());
        // Deleting a border rule declines the border.
        g.board_nodes.retain(|n| !(n.source_ref.as_deref() == Some("border:budget_usd")));
        sync_graph_from_board(&mut g);
        assert!(!g.resource_borders.iter().any(|b| b.id == "budget_usd"), "border backing deleted");
        assert!(g.declined_border_ids.contains("budget_usd"), "deleted border declined");
        sync_board_from_graph(&mut g);
        assert!(!g.board_nodes.iter().any(|n| n.text.contains("500")), "deleted rule never resurrects");
        // Deleting an ordered-check sticky removes the step.
        g.ordered_checks = vec![
            OrderedCheck { id: "step_a".to_string(), label: "Step A".to_string(), rationale: String::new(), requires_options: vec![], incompatible_options: vec![] },
            OrderedCheck { id: "step_b".to_string(), label: "Step B".to_string(), rationale: String::new(), requires_options: vec![], incompatible_options: vec![] },
        ];
        sync_board_from_graph(&mut g);
        g.board_nodes.retain(|n| n.text != "Step B");
        sync_graph_from_board(&mut g);
        assert_eq!(g.ordered_checks.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["step_a"]);
        sync_board_from_graph(&mut g);
        assert!(!g.board_nodes.iter().any(|n| n.text == "Step B"), "deleted check never resurrects");
        // Deleting a non-goal rule removes the non-goal.
        g.non_goals.push("No smoking anywhere".to_string());
        sync_board_from_graph(&mut g);
        assert!(g.board_nodes.iter().any(|n| n.text == "No smoking anywhere"));
        g.board_nodes.retain(|n| n.text != "No smoking anywhere");
        sync_graph_from_board(&mut g);
        assert!(!g.non_goals.iter().any(|ng| ng == "No smoking anywhere"));
        sync_board_from_graph(&mut g);
        assert!(!g.board_nodes.iter().any(|n| n.text == "No smoking anywhere"));
    }

    #[test]
    fn round2_text_and_detail_edits_update_backings_in_place() {
        let mut g = board_test_graph();
        g.ordered_checks = vec![OrderedCheck { id: "step_a".to_string(), label: "Step A".to_string(), rationale: "first".to_string(), requires_options: vec![], incompatible_options: vec![] }];
        sync_board_from_graph(&mut g);
        {
            let alpha = g.board_nodes.iter_mut().find(|n| n.text == "Alpha idea").expect("alpha");
            alpha.text = "Alpha renamed".to_string();
            alpha.detail = "new detail".to_string();
        }
        sync_graph_from_board(&mut g);
        let module = g.modules.iter().find(|m| m.id == "arch-alpha_idea").expect("alpha module");
        assert_eq!(module.name, "Alpha renamed");
        assert!(module.purpose.contains("new detail"), "purpose updated: {}", module.purpose);
        let arch = g.morphology.as_ref().expect("morph").dimensions.iter().find(|d| d.id == "archetype").expect("arch dim");
        assert!(arch.options.iter().any(|o| o == "Alpha renamed") && !arch.options.iter().any(|o| o == "Alpha idea"), "no stale option: {:?}", arch.options);
        // Rule text edit updates the border label.
        {
            let rule = g.board_nodes.iter_mut().find(|n| n.source_ref.as_deref() == Some("border:budget_usd")).expect("budget rule");
            rule.text = "Budget cap revised".to_string();
        }
        sync_graph_from_board(&mut g);
        assert_eq!(g.resource_borders.iter().find(|b| b.id == "budget_usd").expect("border").label, "Budget cap revised");
        // Ordered-check label edit updates the step in place (no duplicate).
        {
            let step = g.board_nodes.iter_mut().find(|n| n.text == "Step A").expect("step node");
            step.text = "Step edited".to_string();
            step.detail = "edited rationale".to_string();
        }
        sync_graph_from_board(&mut g);
        assert_eq!(g.ordered_checks.len(), 1);
        assert_eq!(g.ordered_checks[0].label, "Step edited");
        assert_eq!(g.ordered_checks[0].rationale, "edited rationale");
    }

    #[test]
    fn round2_edge_removals_and_need_reordering_update_graph() {
        let mut g = board_test_graph();
        if let Some(field) = &mut g.morphology {
            field.incompatibilities.push(CrossConsistencyRule { dim_a: "archetype".to_string(), opt_a: "Alpha idea".to_string(), dim_b: "archetype".to_string(), opt_b: "Beta idea".to_string(), layer: ConsistencyLayer::Empirical, reason: "alpha and beta clash".to_string() });
        }
        sync_board_from_graph(&mut g);
        assert!(g.board_edges.iter().any(|e| e.kind == BoardEdgeKind::Clash), "clash derived: {:?}", g.board_edges);
        combine_ideas(&mut g, &["Alpha idea", "Beta idea"], "Alpha Beta idea", "merged sketch");
        let alpha_id = board_node_by_text(&g, "Alpha idea").id.clone();
        let merged_id = board_node_by_text(&g, "Alpha Beta idea").id.clone();
        g.board_edges.retain(|e| e.kind != BoardEdgeKind::Clash && !(e.kind == BoardEdgeKind::Join && e.a == alpha_id && e.b == merged_id));
        sync_graph_from_board(&mut g);
        assert!(g.morphology.as_ref().expect("morph").incompatibilities.is_empty(), "removed Clash removes its rule");
        let merged = g.modules.iter().find(|m| m.name == "Alpha Beta idea").expect("merged");
        assert!(!merged.parent_ideas.iter().any(|p| p == "Alpha idea"), "removed Join clears parent: {:?}", merged.parent_ideas);
        assert!(merged.parent_ideas.iter().any(|p| p == "Beta idea"), "kept Join remains: {:?}", merged.parent_ideas);
        // Need rewiring reorders ordered_checks.
        let mut g2 = board_test_graph();
        g2.ordered_checks = ["step_a", "step_b", "step_c"].iter().map(|id| OrderedCheck { id: id.to_string(), label: format!("{} label", id.replace('_', " ")), rationale: String::new(), requires_options: vec![], incompatible_options: vec![] }).collect();
        sync_board_from_graph(&mut g2);
        let id_of = |g: &ProspectGraph, label: &str| board_node_by_text(g, label).id.clone();
        let (a, b, c) = (id_of(&g2, "step a label"), id_of(&g2, "step b label"), id_of(&g2, "step c label"));
        g2.board_edges.retain(|e| e.kind != BoardEdgeKind::Need);
        g2.board_edges.push(BoardEdge { a: b.clone(), b: a.clone(), kind: BoardEdgeKind::Need });
        g2.board_edges.push(BoardEdge { a: a.clone(), b: c.clone(), kind: BoardEdgeKind::Need });
        sync_graph_from_board(&mut g2);
        assert_eq!(g2.ordered_checks.iter().map(|chk| chk.id.as_str()).collect::<Vec<_>>(), vec!["step_b", "step_a", "step_c"], "Need rewiring reorders the sequence");
    }

    #[test]
    fn round2_manual_stickies_mint_backing_graph_objects() {
        let mut g = board_test_graph();
        let manual = |id: &str, kind: BoardNodeKind, state: BoardNodeState, text: &str, detail: &str| BoardNode {
            id: id.to_string(), kind, state, text: text.to_string(), detail: detail.to_string(), x: 0.0, y: 0.0, source_ref: None,
        };
        g.board_nodes.push(manual("manual-idea", BoardNodeKind::Idea, BoardNodeState::Lead, "Manual idea", "manual detail"));
        g.board_nodes.push(manual("manual-rule", BoardNodeKind::Rule, BoardNodeState::Open, "Manual rule <= 250 USD HARD", ""));
        g.board_nodes.push(manual("manual-check", BoardNodeKind::Check, BoardNodeState::Open, "Manual check", "look it up"));
        g.board_nodes.push(manual("manual-fact", BoardNodeKind::Fact, BoardNodeState::Open, "Manual fact", "lab result"));
        sync_graph_from_board(&mut g);
        // Idea -> arch module + archetype option (+ Lead lock).
        assert!(g.modules.iter().any(|m| m.id == "arch-manual_idea" && m.name == "Manual idea"), "manual idea module minted: {:?}", g.modules.iter().map(|m| &m.id).collect::<Vec<_>>());
        assert!(g.morphology.as_ref().expect("morph").dimensions.iter().any(|d| d.id == "archetype" && d.options.iter().any(|o| o == "Manual idea")));
        assert_eq!(g.morphology_commitments.locked.get("archetype").map(String::as_str), Some("Manual idea"));
        // Rule -> non_goal + veto scenario + numeric border.
        assert!(g.non_goals.iter().any(|ng| ng == "Manual rule <= 250 USD HARD"));
        assert!(g.scenarios.iter().any(|s| s.stimulus == "Manual rule <= 250 USD HARD" && s.is_veto_invariant));
        let border = g.resource_borders.iter().find(|b| b.label == "Manual rule <= 250 USD HARD").expect("minted border");
        assert_eq!(border.ceiling, 250.0);
        assert_eq!(border.unit, "USD");
        assert!(!border.provisional);
        // Check -> warrant/spike argument; Fact -> grounded argument.
        let warrants = g.modules.iter().find(|m| m.id == "warrants_and_spikes").expect("warrants module");
        let check_arg = warrants.arguments.iter().find(|a| a.claim == "Manual check").expect("check argument");
        assert_eq!(check_arg.warrant, "look it up");
        let fact_arg = warrants.arguments.iter().find(|a| a.claim == "Manual fact").expect("fact argument");
        assert_eq!(fact_arg.grounds, vec!["lab result".to_string()]);
        // Every manual sticky adopted a canonical source_ref.
        for (id, prefix) in [("manual-idea", "module:"), ("manual-rule", "non_goal:"), ("manual-check", "warrant:"), ("manual-fact", "argument:")] {
            let node = g.board_nodes.iter().find(|n| n.id == id).expect(id);
            assert!(node.source_ref.as_deref().is_some_and(|s| s.starts_with(prefix)), "{id} source: {:?}", node.source_ref);
        }
        // And a board re-sync must not duplicate any of them.
        sync_board_from_graph(&mut g);
        for text in ["Manual idea", "Manual rule <= 250 USD HARD", "Manual check", "Manual fact"] {
            assert_eq!(g.board_nodes.iter().filter(|n| n.text == text).count(), 1, "exactly one sticky for {text}: {:?}", g.board_nodes.iter().map(|n| &n.text).collect::<Vec<_>>());
        }
    }

    #[test]
    fn final_need_disconnect_clears_ordered_checks_keeps_warrant_checks() {
        let mut g = board_test_graph();
        g.ordered_checks = vec![
            OrderedCheck { id: "step_a".to_string(), label: "Step A".to_string(), rationale: "first".to_string(), requires_options: vec![], incompatible_options: vec![] },
            OrderedCheck { id: "step_b".to_string(), label: "Step B".to_string(), rationale: "second".to_string(), requires_options: vec![], incompatible_options: vec![] },
        ];
        sync_board_from_graph(&mut g);
        assert!(g.board_edges.iter().any(|e| e.kind == BoardEdgeKind::Need));
        g.board_edges.retain(|e| e.kind != BoardEdgeKind::Need);
        sync_graph_from_board(&mut g);
        assert!(g.ordered_checks.is_empty(), "disconnected sequence cleared: {:?}", g.ordered_checks);
        for label in ["Step A", "Step B"] {
            let node = board_node_by_text(&g, label);
            assert_eq!(node.kind, BoardNodeKind::Check);
            assert!(node.source_ref.as_deref().is_some_and(|s| s.starts_with("warrant:")), "{label} converted to standalone warrant check: {:?}", node.source_ref);
        }
        let warrants = g.modules.iter().find(|m| m.id == "warrants_and_spikes").expect("warrants module");
        assert!(warrants.arguments.iter().any(|a| a.claim == "Step A"));
        assert!(warrants.arguments.iter().any(|a| a.claim == "Step B"));
        // The graph->board sync must never resurrect the Need edge.
        sync_board_from_graph(&mut g);
        assert!(g.ordered_checks.is_empty());
        assert!(!g.board_edges.iter().any(|e| e.kind == BoardEdgeKind::Need), "Need edge resurrects: {:?}", g.board_edges);
        assert_eq!(g.board_nodes.iter().filter(|n| n.text == "Step A").count(), 1);
        assert_eq!(g.board_nodes.iter().filter(|n| n.text == "Step B").count(), 1);
    }

    #[test]
    fn final_rule_and_archetype_renames_preserve_sticky_identity() {
        // Rule backed by a non_goal: renaming the text must carry the
        // slug-embedded source_ref along, preserving everything else.
        let mut g = board_test_graph();
        g.non_goals.push("No peanuts anywhere".to_string());
        sync_board_from_graph(&mut g);
        let rule_id = board_node_by_text(&g, "No peanuts anywhere").id.clone();
        let alpha_id = board_node_by_text(&g, "Alpha idea").id.clone();
        {
            let rule = g.board_nodes.iter_mut().find(|n| n.id == rule_id).expect("rule");
            rule.state = BoardNodeState::Park;
            rule.detail = "because allergy".to_string();
            rule.x = 555.0;
            rule.y = 666.0;
            rule.text = "No peanuts at all".to_string();
        }
        g.board_edges.push(BoardEdge { a: rule_id.clone(), b: alpha_id, kind: BoardEdgeKind::Clash });
        sync_graph_from_board(&mut g);
        assert!(g.non_goals.iter().any(|ng| ng == "No peanuts at all") && !g.non_goals.iter().any(|ng| ng == "No peanuts anywhere"), "non_goal renamed: {:?}", g.non_goals);
        let renamed = g.board_nodes.iter().find(|n| n.id == rule_id).expect("same sticky id");
        assert_eq!(renamed.state, BoardNodeState::Park);
        assert_eq!(renamed.detail, "because allergy");
        assert_eq!((renamed.x, renamed.y), (555.0, 666.0));
        assert_eq!(renamed.source_ref.as_deref(), Some("non_goal:no_peanuts_at_all"));
        sync_board_from_graph(&mut g);
        assert_eq!(g.board_nodes.iter().filter(|n| n.text == "No peanuts at all").count(), 1, "no fresh duplicate rule spawned");
        let kept = g.board_nodes.iter().find(|n| n.text == "No peanuts at all").expect("renamed rule");
        assert_eq!(kept.id, rule_id);
        assert_eq!(kept.state, BoardNodeState::Park);
        assert_eq!((kept.x, kept.y), (555.0, 666.0));
        assert!(g.board_edges.iter().any(|e| e.a == rule_id && e.kind == BoardEdgeKind::Clash), "clash edge preserved: {:?}", g.board_edges);
        // Archetype-option-backed idea: the source embeds the label too.
        let mut g2 = empty_graph();
        g2.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Solo idea".to_string()] }], incompatibilities: vec![] });
        sync_board_from_graph(&mut g2);
        let solo_id = board_node_by_text(&g2, "Solo idea").id.clone();
        {
            let solo = g2.board_nodes.iter_mut().find(|n| n.id == solo_id).expect("solo");
            solo.state = BoardNodeState::Park;
            solo.x = 111.0;
            solo.y = 222.0;
            solo.text = "Solo renamed".to_string();
        }
        sync_graph_from_board(&mut g2);
        sync_board_from_graph(&mut g2);
        assert_eq!(g2.board_nodes.iter().filter(|n| n.text == "Solo renamed").count(), 1);
        let solo = board_node_by_text(&g2, "Solo renamed");
        assert_eq!(solo.id, solo_id);
        assert_eq!(solo.state, BoardNodeState::Park);
        assert_eq!((solo.x, solo.y), (111.0, 222.0));
        assert_eq!(solo.source_ref.as_deref(), Some("archetype:archetype:Solo renamed"));
    }

    #[test]
    fn round2_provisional_border_rejections_never_become_ideas() {
        // Mirrors the real mycelial session.json structure: provisional
        // borders still present, rejected_options carrying
        // "provisional <border_id> ceiling — I did not set this …" claims.
        let mut g = empty_graph();
        g.title = "Research & Strong Inference".to_string();
        g.resource_borders = vec![
            ResourceBorder { id: "compute_or_assay_cost_usd".to_string(), label: "compute_or_assay_cost_usd <= 500 USD SOFT".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: false, stretch_ceiling: None, provisional: true },
            ResourceBorder { id: "turnaround_days".to_string(), label: "turnaround_days <= 30 days SOFT".to_string(), ceiling: 30.0, unit: "days".to_string(), hard_limit: false, stretch_ceiling: None, provisional: true },
        ];
        let rej = |id: &str, claim: &str, grounds: &[&str]| ArgumentNode {
            id: id.to_string(), claim: claim.to_string(), grounds: grounds.iter().map(|s| s.to_string()).collect(), warrant: String::new(), rebutters: vec![], undercutters: vec![], supports: vec![],
        };
        g.modules = vec![Module {
            id: "rejected_options".to_string(), name: "Rejected Options".to_string(), purpose: "Candidates explicitly ruled out during elicitation, with reasons.".to_string(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![],
            arguments: vec![
                rej("rej-provisional_compute", "Rejected: provisional compute_or_assay_cost_usd ceiling \u{2014} I did not set this budget", &["I did not set this budget"]),
                rej("rej-provisional_turnaround", "Rejected: provisional turnaround_days ceiling \u{2014} I did not set this deadline", &["I did not set this deadline"]),
                rej("rej-wifi", "Rejected: Wi-Fi radio \u{2014} cannot cover the orchard on battery", &["cannot cover the orchard on battery"]),
            ],
            resource_draws: BTreeMap::new(), parent_ideas: vec![],
        }];
        sync_board_from_graph(&mut g);
        assert!(!g.board_nodes.iter().any(|n| n.text.contains("provisional")), "no provisional reject sticky: {:?}", g.board_nodes);
        assert!(!g.board_nodes.iter().any(|n| n.text.contains("compute_or_assay_cost_usd") || n.text.contains("turnaround_days")), "no raw border-id sticky: {:?}", g.board_nodes);
        let wifi = g.board_nodes.iter().find(|n| n.text == "Wi-Fi radio").expect("genuine rejection kept");
        assert_eq!(wifi.state, BoardNodeState::Drop);
        assert_eq!(wifi.kind, BoardNodeKind::Idea);
    }
}
