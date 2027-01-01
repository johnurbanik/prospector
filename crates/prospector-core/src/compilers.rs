//! Dual-Target Compilers: Human Domain Report & Simonian-Modular Agent Execution Bundle.
//!
//! Phase 2.1b adds flexible open output formats ([`OutputFormat`]) so a
//! compiled graph can render as a recipe card, an option shortlist, a game
//! design doc, an assertion-evidence slide plan, a system spec, a decision
//! memo, or a custom-labelled document — not only an engineering spec. The
//! [`AgentExecutionBundle`] is now strictly opt-in (`--format agent-bundle`
//! or `--target agent`); non-agent formats never force it.

use std::collections::{BTreeMap, BTreeSet};
use serde::{Deserialize, Serialize};

use crate::epistemic::ExpandedChoice;
use crate::models::{
    BoardEdge, BoardNode, BoardNodeKind, BoardNodeState, DecisionStatus, OrderedCheck,
    ProspectGraph, ScenarioTest,
};
use crate::morphology::{MorphologicalField, MorphologicalPropagationResult, NaryIncompatibility};
use crate::workspace_solver::WorkspaceDiagnostics;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentModuleTask {
    pub module_id: String,
    pub module_name: String,
    pub purpose: String,
    pub aggregate_interface_contract: String,
    pub locked_decisions: BTreeMap<String, String>,
    pub neighbor_seam_contracts: Vec<String>,
    pub veto_invariants: Vec<String>,
    pub resource_allocations: BTreeMap<String, (f64, f64, String)>,
    pub acceptance_scenarios: Vec<ScenarioTest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpikeTask {
    pub source_id: String,
    pub question: String,
    pub blocking_modules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentExecutionBundle {
    pub workspace_id: String,
    pub title: String,
    pub domain_id: String,
    pub vision_statement: String,
    pub non_goals: Vec<String>,
    pub border_warnings: Vec<String>,
    pub module_tasks: Vec<AgentModuleTask>,
    /// Locked morphological dimension -> option commitments.
    #[serde(default)]
    pub morphology_commitments: BTreeMap<String, String>,
    /// Ordered multi-step checks in sequence ("both, in order").
    #[serde(default)]
    pub ordered_checks: Vec<OrderedCheck>,
    /// Solver-grounded governing IF/THEN/BECAUSE decision & boundary rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub governing_rules: Vec<String>,
    pub research_spikes: Vec<SpikeTask>,
}

/// Border ids (live + declined) a rejected-options text may name.
fn provisional_border_ids(graph: &ProspectGraph) -> BTreeSet<String> {
    graph.resource_borders.iter().map(|b| b.id.clone()).chain(graph.declined_border_ids.iter().cloned()).collect()
}

/// True when a rejected-candidate text is really a declined/provisional
/// border guess (`provisional <border_id> ceiling`, …) — same filter
/// the board sync applies, so guesses never leak into any export.
fn is_provisional_border_reject(graph: &ProspectGraph, text: &str) -> bool {
    crate::elicitation::board_is_provisional_border_reject(text, &provisional_border_ids(graph))
}

pub fn compile_agent_bundle(graph: &ProspectGraph) -> AgentExecutionBundle {
    let mut module_tasks = Vec::new();
    let mut spikes = Vec::new();
    // PR #15: a global (module-less) veto/scenario must appear ONCE in
    // the bundle, not once per module (one camera veto ID repeated 20x).
    let mut seen_global_scenarios: BTreeSet<String> = BTreeSet::new();

    for module in &graph.modules {
        let mut locked = BTreeMap::new();
        let mut vetoes = Vec::new();
        let push_veto = |vetoes: &mut Vec<String>, v: String| {
            if !vetoes.contains(&v) { vetoes.push(v); }
        };
        for dec in &module.decisions {
            if dec.status == DecisionStatus::Locked
                && let Some(sel) = &dec.selected
            {
                locked.insert(dec.title.clone(), sel.clone());
            }
            if let Some(veto) = &dec.veto_condition {
                let v = veto.clone();
                push_veto(&mut vetoes, v);
            }
            if dec.status == DecisionStatus::DeferredToSpike {
                spikes.push(SpikeTask {
                    source_id: dec.id.clone(),
                    question: format!("Resolve deferred decision: {}", dec.title),
                    blocking_modules: vec![module.id.clone()],
                });
            }
        }

        let seam_contracts = graph
            .seams
            .iter()
            .filter(|s| s.source_module_id == module.id || s.target_module_id == module.id)
            .map(|s| {
                format!(
                    "[{} <-> {}] {}",
                    s.source_module_id, s.target_module_id, s.interface_contract
                )
            })
            .collect();

        let acceptance_scenarios: Vec<ScenarioTest> = graph
            .scenarios
            .iter()
            .filter(|sc| !(sc.context == "Explicitly rejected candidate" && is_provisional_border_reject(graph, &sc.stimulus)))
            .filter(|sc| match &sc.module_id {
                Some(m) => m == &module.id,
                // Global scenarios attach to the FIRST module task only.
                None => seen_global_scenarios.insert(sc.id.clone()),
            })
            .cloned()
            .collect();
        // Dedupe repeated scenario ids within this task as well.
        let mut seen_scen: BTreeSet<String> = BTreeSet::new();
        let acceptance_scenarios: Vec<ScenarioTest> = acceptance_scenarios
            .into_iter().filter(|sc| seen_scen.insert(sc.id.clone())).collect();

        for sc in &acceptance_scenarios {
            if sc.is_veto_invariant {
                let v = format!("Scenario '{}': {} => {}", sc.id, sc.stimulus, sc.expected_outcome);
                push_veto(&mut vetoes, v);
            }
        }

        let resource_allocations = module
            .resource_draws
            .iter()
            .map(|(k, v)| (k.clone(), (v.lower, v.upper, v.unit.clone())))
            .collect();

        module_tasks.push(AgentModuleTask {
            module_id: module.id.clone(),
            module_name: module.name.clone(),
            purpose: module.purpose.clone(),
            aggregate_interface_contract: module.aggregate_summary.clone(),
            locked_decisions: locked,
            neighbor_seam_contracts: seam_contracts,
            veto_invariants: vetoes,
            resource_allocations,
            acceptance_scenarios,
        });
    }

    for resp in &graph.probe_history {
        if resp.choice == ExpandedChoice::DeferToSpike
            && let Some(q) = &resp.spike_question
        {
            spikes.push(SpikeTask {
                source_id: resp.probe_id.clone(),
                question: q.clone(),
                blocking_modules: resp.target_node_ids.clone(),
            });
        }
    }

    // Dedupe spikes by (source, question) preserving order.
    let mut seen_spikes: BTreeSet<(String, String)> = BTreeSet::new();
    spikes.retain(|s| seen_spikes.insert((s.source_id.clone(), s.question.clone())));

    let governing_rules = synthesize_governing_rules(graph, ledger_diag(graph).as_ref());

    AgentExecutionBundle {
        workspace_id: graph.id.clone(),
        title: graph.title.clone(),
        domain_id: graph.domain_id.clone(),
        vision_statement: graph.vision_statement.clone(),
        non_goals: graph.non_goals.clone(),
        border_warnings: graph.check_resource_borders(),
        module_tasks,
        morphology_commitments: graph.morphology_commitments.locked.clone(),
        ordered_checks: graph.ordered_checks.clone(),
        governing_rules,
        research_spikes: spikes,
    }
}

/// Synthesize explicit, quote-auditable Governing Decision Rules (`IF ... THEN ... BECAUSE ...`)
/// directly from verified `ResourceBorder` margins/thresholds, Toulmin `ArgumentNode` warrants &
/// undercutters, `ScenarioTest` boundary invariants, and off-diagonal `Seam` tensions.
pub fn synthesize_governing_rules(
    graph: &ProspectGraph,
    diag: Option<&WorkspaceDiagnostics>,
) -> Vec<String> {
    let mut rules = Vec::new();
    if let Some(d) = diag {
        for bs in &d.resource_borders {
            if bs.unaccounted {
                continue;
            }
            let min_ceil = bs
                .exact_minimum_ceiling
                .map(|m| format!("; minimum feasible ceiling: {m:.2} {}", bs.unit))
                .unwrap_or_default();
            let fallback = match bs.stretch_ceiling {
                Some(sc) if !bs.hard_limit => format!(
                    "authorize elastic stretch up to {sc:.2} {} or swap to the next lower-draw configuration",
                    bs.unit
                ),
                _ => "swap to a lower-draw surviving configuration or relax a locked high-draw choice".into(),
            };
            rules.push(format!(
                "IF `{}` ({}) exceeds {:.2} {} (booked: {:.2} {}, slack: {:+.2} {}{min_ceil}), THEN {fallback} BECAUSE `{}` is a {} conservation border.",
                bs.id,
                bs.label,
                bs.ceiling,
                bs.unit,
                bs.total_draw,
                bs.unit,
                bs.slack,
                bs.unit,
                bs.id,
                if bs.hard_limit { "hard" } else { "elastic" }
            ));
        }
    } else {
        for b in &graph.resource_borders {
            if b.provisional {
                continue;
            }
            rules.push(format!(
                "IF `{}` ({}) exceeds {:.2} {}, THEN retire the highest-draw unlocked option BECAUSE `{}` is a {} ceiling.",
                b.id,
                b.label,
                b.ceiling,
                b.unit,
                b.id,
                if b.hard_limit { "hard" } else { "elastic" }
            ));
        }
    }

    for module in &graph.modules {
        for arg in &module.arguments {
            if arg.claim.starts_with("Rejected:") || arg.claim.starts_with("Foil:") {
                continue;
            }
            let has_warrant = !arg.warrant.trim().is_empty();
            let has_defeater = !arg.undercutters.is_empty() || !arg.rebutters.is_empty();
            if !has_warrant && !has_defeater {
                continue;
            }
            let grounds = if arg.grounds.is_empty() {
                String::new()
            } else {
                format!(" [grounds: {}]", arg.grounds.join("; "))
            };
            let warrant_clause = if has_warrant {
                format!("BECAUSE warrant \"{}\"{grounds}", arg.warrant.trim())
            } else {
                format!("on grounds{grounds}")
            };
            if has_defeater {
                let defeaters: Vec<&str> = arg
                    .undercutters
                    .iter()
                    .chain(&arg.rebutters)
                    .map(String::as_str)
                    .collect();
                let affected = if arg.supports.is_empty() {
                    format!("module `{}`", module.name)
                } else {
                    arg.supports
                        .iter()
                        .map(|c| format!("{}={}", c.dimension, c.option))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                rules.push(format!(
                    "HOLD \"{}\" {warrant_clause}; REOPEN {affected} IF defeater [{}] holds.",
                    arg.claim.trim(),
                    defeaters.join("; ")
                ));
            } else {
                rules.push(format!("HOLD \"{}\" {warrant_clause}.", arg.claim.trim()));
            }
        }
    }

    for sc in &graph.scenarios {
        if sc.context == "Explicitly rejected candidate" {
            continue;
        }
        let ctx = if sc.context.trim().is_empty() {
            String::new()
        } else {
            format!(" (context: {})", sc.context.trim())
        };
        let tier = if sc.is_veto_invariant {
            "hard veto invariant"
        } else {
            "boundary ruling"
        };
        rules.push(format!(
            "WHEN {}{ctx}, THEN {} [{tier} `{}`].",
            sc.stimulus.trim(),
            sc.expected_outcome.trim(),
            sc.id
        ));
    }

    for seam in &graph.seams {
        if let Some(ref tension) = seam.unresolved_tension
            && !tension.trim().is_empty()
        {
            rules.push(format!(
                "ACROSS SEAM `{}` <-> `{}` (\"{}\"): RESOLVE \"{}\" before locking downstream interface.",
                seam.source_module_id,
                seam.target_module_id,
                seam.interface_contract.trim(),
                tension.trim()
            ));
        }
    }

    rules
}

// ---------------------------------------------------------------------------
// Flexible open output formats (Phase 2.1b)
// ---------------------------------------------------------------------------

/// Requested human-facing output format for `session finalize --format`.
///
/// `Custom(String)` carries the caller's own label verbatim: any unknown
/// format string is treated as a custom format instead of an error, so
/// users can ask for e.g. `--format "wedding_run_of_show"` and still get a
/// clean, tailored markdown document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputFormat {
    Auto,
    Recipe,
    Shortlist,
    Gdd,
    Slides,
    Spec,
    Decision,
    /// Task 3 clean board decision note (`notes` / `decision-note`).
    DecisionNote,
    /// Task 3 board-order outline (`outline` / `path`).
    Outline,
    /// Task 3 verification checklist (`checklist` / `tasks`).
    Checklist,
    AgentBundle,
    /// Self-contained worker briefs, one per module task and research spike
    /// (`subagent-briefs` / `subagents`).
    SubagentBriefs,
    Custom(String),
}

impl OutputFormat {
    /// Parse a CLI format string (case-insensitive, `_`/`-` tolerant).
    /// Unknown non-empty strings become [`OutputFormat::Custom`].
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Self::Auto);
        }
        if let Some(rest) = trimmed.strip_prefix("custom:").or_else(|| trimmed.strip_prefix("Custom:")) {
            let name = rest.trim();
            if name.is_empty() {
                return Err("invalid format 'custom:': custom format requires a name after 'custom:' (e.g. --format custom:WeddingPlan)".to_string());
            }
            return Ok(Self::Custom(name.to_string()));
        }
        if trimmed.eq_ignore_ascii_case("custom") {
            return Err("invalid format 'custom': custom format requires a name (e.g. --format custom:WeddingPlan)".to_string());
        }
        let key = trimmed.to_ascii_lowercase().replace('_', "-");
        Ok(match key.as_str() {
            "auto" => Self::Auto,
            "recipe" | "cooking" | "meal" | "dish" => Self::Recipe,
            "shortlist" | "restaurant-shortlist" | "restaurant" | "ranked-shortlist"
            | "options" => Self::Shortlist,
            "gdd" | "game-design" | "game-design-doc" | "game" | "design-doc" | "game-mechanics" => Self::Gdd,
            "itinerary" | "travel" | "travel-planning" | "vacation" => {
                Self::Custom("Travel Itinerary & Contingency Playbook".to_string())
            }
            "habit" | "habits" | "habit-protocol" | "habit-coaching" => {
                Self::Custom("Habit Protocol & Relapse Playbook".to_string())
            }
            "slides" | "slide" | "deck" | "presentation" | "slide-plan" => Self::Slides,
            "spec" | "specification" | "system-spec" | "engineering-spec" => Self::Spec,
            "decision" | "decision-memo" | "memo" => Self::Decision,
            "notes" | "decision-note" => Self::DecisionNote,
            "outline" | "path" => Self::Outline,
            "checklist" | "tasks" => Self::Checklist,
            "agent" | "agent-bundle" | "agent-execution-bundle" | "bundle" => Self::AgentBundle,
            "subagent-briefs" | "subagents" => Self::SubagentBriefs,
            _ => Self::Custom(trimmed.to_string()),
        })
    }

    /// Stable slug for this format (custom formats return their label).
    pub fn slug(&self) -> String {
        match self {
            Self::Auto => "auto".to_string(),
            Self::Recipe => "recipe".to_string(),
            Self::Shortlist => "shortlist".to_string(),
            Self::Gdd => "gdd".to_string(),
            Self::Slides => "slides".to_string(),
            Self::Spec => "spec".to_string(),
            Self::Decision => "decision".to_string(),
            Self::DecisionNote => "decision-note".to_string(),
            Self::Outline => "outline".to_string(),
            Self::Checklist => "checklist".to_string(),
            Self::AgentBundle => "agent-bundle".to_string(),
            Self::SubagentBriefs => "subagent-briefs".to_string(),
            Self::Custom(label) => label.clone(),
        }
    }

    /// True for formats written for executing agents. They expose the whole
    /// plan and carry exact JSON, so scoped guests cannot export them and a
    /// prose polish pass must not rewrite them.
    pub fn is_agent_handoff(&self) -> bool {
        matches!(self, Self::AgentBundle | Self::SubagentBriefs)
    }
}

/// Infer a sensible format from domain/title/vision keywords when the
/// caller asked for [`OutputFormat::Auto`]. Auto never forces the agent
/// bundle: agent bundles are strictly opt-in.
pub fn detect_output_format(graph: &ProspectGraph) -> OutputFormat {
    let hay = format!(
        "{} {} {} {}",
        graph.domain_id, graph.title, graph.vision_statement, graph.id
    )
    .to_ascii_lowercase();
    let has = |needle: &str| hay.contains(needle);
    if has("recipe") || has("dinner") || has("meal") || has("dish") || has("cooking") || has("dinner_party") {
        OutputFormat::Recipe
    } else if graph.domain_id.contains("game") || has("game") || has("gdd") || has("playtest") || has("indie game") {
        OutputFormat::Gdd
    } else if graph.domain_id.contains("travel") || has("vacation") || has("itinerary") {
        OutputFormat::Custom("Travel Itinerary & Contingency Playbook".to_string())
    } else if graph.domain_id.contains("habit") || has("habit protocol") {
        OutputFormat::Custom("Habit Protocol & Relapse Playbook".to_string())
    } else if graph.domain_id.contains("presentation") || has("slide") || has("deck") || has("pitch") {
        OutputFormat::Slides
    } else if has("shortlist") || has("restaurant") {
        OutputFormat::Shortlist
    } else if graph.domain_id.contains("hardware") || has("sensor") || has("spec") {
        OutputFormat::Spec
    } else {
        OutputFormat::Decision
    }
}

/// One feasible morphological configuration, ranked for shortlists and
/// "recommended configuration" slots in formatted reports.
#[derive(Debug, Clone, PartialEq)]
pub struct RankedConfiguration {
    pub choices: Vec<(String, String)>,
    /// Upper-envelope option-cost draw per border id.
    pub border_upper: BTreeMap<String, f64>,
    /// Hard-border ids whose upper draw exceeds the ceiling.
    pub border_violations: Vec<String>,
}

impl RankedConfiguration {
    pub fn signature(&self) -> String {
        self.choices.iter().map(|(d, o)| format!("{d}={o}")).collect::<Vec<_>>().join(" | ")
    }
}

/// The single morphology survival computation for one render: bounded,
/// component-factored propagation ([`MorphologicalField::propagate_bounded_fast`])
/// instead of exhaustive propagate_with per section. Callers thread the
/// result through every section so a render performs ZERO redundant
/// propagation calls (P1-3).
/// Graph nogoods plus Task-1 ordered-check exclusions, so compiler
/// survival/rankings agree with the unified solver store.
fn ordered_augmented_nogoods(graph: &ProspectGraph) -> Vec<NaryIncompatibility> {
    let mut nogoods = graph.morphology_commitments.nogoods.clone();
    nogoods.extend(graph.ordered_check_nogoods());
    nogoods
}

/// Locks effective for compilation: single-choice locks on dimensions
/// the ordered checks span with 2+ options are superseded by the
/// sequence (Task-1 P1-1), so every step stays brave/viable.
fn effective_locked(graph: &ProspectGraph) -> BTreeMap<String, String> {
    let multi = graph.ordered_multi_option_dimensions();
    graph
        .morphology_commitments
        .locked
        .iter()
        .filter(|(dim, _)| !multi.contains(*dim))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn morph_survival(graph: &ProspectGraph) -> Option<MorphologicalPropagationResult> {
    graph.morphology.as_ref().map(|f| {
        f.propagate_bounded_fast(
            &effective_locked(graph),
            false,
            &ordered_augmented_nogoods(graph),
        )
    })
}

fn survival_or_compute(
    survival: Option<&MorphologicalPropagationResult>,
    morph: &MorphologicalField,
    graph: &ProspectGraph,
) -> MorphologicalPropagationResult {
    match survival {
        Some(s) => s.clone(),
        None => morph.propagate_bounded_fast(
            &effective_locked(graph),
            false,
            &ordered_augmented_nogoods(graph),
        ),
    }
}

/// Hard node-visit budget for [`ranked_configurations`] DFS: heavily
/// pruned / infeasible fields abort promptly instead of hanging,
/// returning whatever feasible configurations were found so far.
pub const MAX_RANKED_CONFIG_VISITS: usize = 10_000;

/// Enumerate feasible configurations (respecting locks and logical/
/// empirical incompatibilities + nogoods), rank them by hard-border
/// violations then by normalised upper-envelope cost, and return the top
/// `limit`. Per-dimension options are pre-filtered by surviving brave
/// sets (an infeasible dimension returns empty immediately) and sorted
/// cheapest-first by total option cost so low-cost configurations are
/// found first; enumeration stops at [`MAX_RANKED_CONFIG_VISITS`] node
/// visits or a few hundred feasible configurations, whichever is first.
pub fn ranked_configurations(graph: &ProspectGraph, limit: usize) -> Vec<RankedConfiguration> {
    ranked_configurations_with_survival(graph, limit, None)
}

pub fn ranked_configurations_with_survival(
    graph: &ProspectGraph,
    limit: usize,
    survival: Option<&MorphologicalPropagationResult>,
) -> Vec<RankedConfiguration> {
    let Some(field) = &graph.morphology else { return Vec::new() };
    if field.dimensions.is_empty() || limit == 0 { return Vec::new(); }
    let locked_owned = effective_locked(graph);
    let locked = &locked_owned;
    // Brave pre-filter: options in no surviving configuration can never
    // appear in a ranked one - and an empty brave set proves the whole
    // field infeasible without any DFS at all.
    let feas_owned = survival_or_compute(survival, field, graph);
    let feas = &feas_owned;
    let cost_total = |dim: &str, opt: &str| -> f64 {
        graph.morphology_commitments.option_costs.iter()
            .filter(|c| c.dimension == dim && c.option == opt)
            .map(|c| c.upper)
            .sum()
    };
    let mut domains: Vec<Vec<String>> = Vec::with_capacity(field.dimensions.len());
    for d in &field.dimensions {
        let base: Vec<String> = match locked.get(&d.id) {
            Some(opt) if d.options.contains(opt) => vec![opt.clone()],
            _ => d.options.clone(),
        };
        let brave: Option<&Vec<String>> = feas.brave_viable_options.get(&d.id);
        let mut filtered: Vec<String> = match brave {
            Some(viable) => base.into_iter().filter(|o| viable.contains(o)).collect(),
            None => base,
        };
        if filtered.is_empty() { return Vec::new(); }
        // Cheapest-first ordering (stable for equal costs).
        let mut indexed: Vec<(usize, String)> = filtered.drain(..).enumerate().collect();
        indexed.sort_by(|a, b| {
            cost_total(&d.id, &a.1).partial_cmp(&cost_total(&d.id, &b.1))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        domains.push(indexed.into_iter().map(|(_, o)| o).collect());
    }
    let dim_ids: Vec<&str> = field.dimensions.iter().map(|d| d.id.as_str()).collect();
    let mut found: Vec<RankedConfiguration> = Vec::new();
    let mut current: Vec<(String, String)> = Vec::with_capacity(dim_ids.len());

    fn conflicts(graph: &ProspectGraph, current: &[(String, String)], cand: &(String, String)) -> bool {
        if let Some(field) = &graph.morphology {
            for r in &field.incompatibilities {
                if r.layer == crate::morphology::ConsistencyLayer::Normative { continue; }
                let a = (&r.dim_a, &r.opt_a);
                let b = (&r.dim_b, &r.opt_b);
                if (cand.0.as_str(), cand.1.as_str()) == (a.0.as_str(), a.1.as_str())
                    && current.iter().any(|c| c.0 == *b.0 && c.1 == *b.1)
                {
                    return true;
                }
                if (cand.0.as_str(), cand.1.as_str()) == (b.0.as_str(), b.1.as_str())
                    && current.iter().any(|c| c.0 == *a.0 && c.1 == *a.1)
                {
                    return true;
                }
            }
        }
        // Normative nogoods are soft disfavor (Task-1 P1-3), never
        // feasibility bans: ranked enumeration stays revisitable.
        graph.morphology_commitments.nogoods.iter().filter(|ng| ng.layer != crate::morphology::ConsistencyLayer::Normative).any(|ng| {
            ng.options.iter().any(|o| o.dimension == cand.0 && o.option == cand.1)
                && ng.options.iter().all(|o| {
                    (o.dimension == cand.0 && o.option == cand.1)
                        || current.iter().any(|c| c.0 == o.dimension && c.1 == o.option)
                })
        })
    }

    fn dfs(
        graph: &ProspectGraph,
        idx: usize,
        domains: &[Vec<String>],
        dim_ids: &[&str],
        current: &mut Vec<(String, String)>,
        found: &mut Vec<RankedConfiguration>,
        visits: &mut usize,
    ) {
        *visits += 1;
        if *visits > MAX_RANKED_CONFIG_VISITS || found.len() >= 512 { return; }
        if idx == domains.len() {
            let mut border_upper: BTreeMap<String, f64> = BTreeMap::new();
            for cost in &graph.morphology_commitments.option_costs {
                if current.iter().any(|(d, o)| d == &cost.dimension && o == &cost.option) {
                    *border_upper.entry(cost.border_id.clone()).or_default() += cost.upper;
                }
            }
            let mut border_violations = Vec::new();
            for b in &graph.resource_borders {
                if let Some(upper) = border_upper.get(&b.id) {
                    let limit_val = if b.hard_limit { b.ceiling } else { b.stretch_ceiling.unwrap_or(b.ceiling) };
                    if *upper > limit_val && !border_violations.contains(&b.id) {
                        border_violations.push(b.id.clone());
                    }
                }
            }
            found.push(RankedConfiguration { choices: current.clone(), border_upper, border_violations });
            return;
        }
        for opt in &domains[idx] {
            let cand = (dim_ids[idx].to_string(), opt.clone());
            if !conflicts(graph, current, &cand) {
                current.push(cand);
                dfs(graph, idx + 1, domains, dim_ids, current, found, visits);
                current.pop();
                if found.len() >= 512 || *visits > MAX_RANKED_CONFIG_VISITS { return; }
            }
        }
    }

    let mut visits: usize = 0;
    dfs(graph, 0, &domains, &dim_ids, &mut current, &mut found, &mut visits);
    let ceiling_of = |border_id: &str| -> f64 {
        graph.resource_borders.iter().find(|b| b.id == border_id)
            .map_or(1.0, |b| if b.hard_limit { b.ceiling } else { b.stretch_ceiling.unwrap_or(b.ceiling) }.abs().max(f64::MIN_POSITIVE))
    };
    found.sort_by(|a, b| {
        a.border_violations.len().cmp(&b.border_violations.len()).then_with(|| {
            let score = |c: &RankedConfiguration| -> f64 {
                c.border_upper.iter().map(|(bid, up)| up / ceiling_of(bid)).sum()
            };
            score(a).partial_cmp(&score(b)).unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    found.truncate(limit);
    found
}

fn none_or(lines: Vec<String>) -> Vec<String> {
    if lines.is_empty() { vec!["- None recorded yet.".to_string()] } else { lines }
}

// ---------------------------------------------------------------------------
// Conflict Ledger (Iteration 4)
// ---------------------------------------------------------------------------

fn ledger_slug(text: &str) -> String {
    text.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>().trim_matches('_').to_string()
}

fn ledger_token_set(text: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &["the", "and", "for", "with", "that", "this", "must", "should", "would", "from", "into", "over", "under", "only", "than", "then", "them", "they", "were", "been", "have", "has", "are", "was", "will", "your", "you", "our", "its", "it", "is", "a", "an", "per", "all"];
    text.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| t.len() >= 3 && !STOP.contains(t)).map(str::to_string).collect()
}

fn ledger_text_mentions(text: &str, needle: &str) -> bool {
    let hay = text.to_ascii_lowercase();
    let need = needle.trim().to_ascii_lowercase();
    if !need.is_empty() && hay.contains(&need) { return true; }
    let need_tokens = ledger_token_set(needle);
    if need_tokens.is_empty() { return false; }
    let hay_tokens = ledger_token_set(text);
    let hits = need_tokens.iter().filter(|t| hay_tokens.contains(*t)).count();
    (need_tokens.len() == 1 && hits == 1) || (hits >= 2 && hits as f64 / need_tokens.len() as f64 >= 0.6)
}

fn ledger_diag(graph: &ProspectGraph) -> Option<WorkspaceDiagnostics> {
    // Preserve the P1-3 bounded-render invariant: for oversized fields the
    // full unified-solver pass is skipped and the ledger falls back to the
    // graph's incompatibility/nogood cores verbatim (still deterministic).
    if let Some(field) = &graph.morphology {
        let mut formal: usize = 1;
        for dim in &field.dimensions {
            formal = formal.saturating_mul(dim.options.len().max(1));
            if formal > 250_000 { return None; }
        }
    }
    Some(crate::workspace_solver::WorkspaceSolver::new().analyze(graph))
}

struct LedgerArchetype { label: String, purpose: String }

fn ledger_archetypes(graph: &ProspectGraph) -> Vec<LedgerArchetype> {
    let mut out: Vec<LedgerArchetype> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let push = |out: &mut Vec<LedgerArchetype>, seen: &mut BTreeSet<String>, label: String, purpose: String| {
        if !label.trim().is_empty() && seen.insert(ledger_slug(&label)) { out.push(LedgerArchetype { label, purpose }); }
    };
    if let Some(field) = &graph.morphology
        && let Some(dim) = field.dimensions.iter().find(|d| d.id == "archetype")
    {
        for opt in &dim.options {
            let purpose = graph.modules.iter()
                .find(|m| m.id.starts_with("arch-") && (m.name == *opt || m.purpose.starts_with(opt.as_str())))
                .map_or_else(|| opt.clone(), |m| m.purpose.clone());
            push(&mut out, &mut seen, opt.clone(), purpose);
        }
    }
    for module in graph.modules.iter().filter(|m| m.id.starts_with("arch-")) {
        push(&mut out, &mut seen, module.name.clone(), module.purpose.clone());
    }
    out
}

fn ledger_explicit_rejected(graph: &ProspectGraph) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for module in &graph.modules {
        for arg in &module.arguments {
            if let Some(rest) = arg.claim.strip_prefix("Rejected:").or_else(|| arg.claim.strip_prefix("Foil:")) {
                let text = rest.trim();
                let (candidate, rest_reason) = match text.split_once(" \u{2014} ") {
                    Some((name, reason)) => (name.trim().to_string(), reason.trim().to_string()),
                    None => (text.to_string(), String::new()),
                };
                let grounds = arg.grounds.join("; ");
                let reason = if !grounds.is_empty() { grounds } else if !rest_reason.is_empty() { rest_reason } else { text.to_string() };
                if !candidate.is_empty() && !is_provisional_border_reject(graph, &candidate) && seen.insert(ledger_slug(&candidate)) { out.push((candidate, reason)); }
            }
        }
    }
    for sc in graph.scenarios.iter().filter(|s| s.context == "Explicitly rejected candidate") {
        let candidate = sc.stimulus.trim().to_string();
        let reason = sc.expected_outcome.trim().strip_prefix("Do not use:").unwrap_or(sc.expected_outcome.trim()).trim().to_string();
        if !candidate.is_empty() && !is_provisional_border_reject(graph, &candidate) && seen.insert(ledger_slug(&candidate)) { out.push((candidate, reason)); }
    }
    out
}

fn ledger_killed_by(graph: &ProspectGraph, candidate: &str, reason: &str) -> String {
    let mut rules: Vec<String> = Vec::new();
    for ng in &graph.morphology_commitments.nogoods {
        if ng.options.iter().any(|o| ledger_text_mentions(candidate, &o.option)) {
            let opts: Vec<String> = ng.options.iter().map(|o| format!("{}={}", o.dimension, o.option)).collect();
            rules.push(format!("nogood [{}] \u{2014} {}", opts.join(", "), ng.reason));
        }
    }
    if let Some(field) = &graph.morphology {
        for r in &field.incompatibilities {
            if ledger_text_mentions(candidate, &r.opt_a) || ledger_text_mentions(candidate, &r.opt_b) {
                rules.push(format!("incompatible pair {}={} x {}={} \u{2014} {}", r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.reason));
            }
        }
    }
    let cand_reason_tokens = ledger_token_set(&format!("{candidate} {reason}"));
    for sc in graph.scenarios.iter().filter(|s| s.is_veto_invariant) {
        let scen_tokens = ledger_token_set(&format!("{} {}", sc.stimulus, sc.expected_outcome));
        let overlap = cand_reason_tokens.intersection(&scen_tokens).count();
        if overlap >= 2 || ledger_text_mentions(&format!("{} {}", sc.stimulus, sc.expected_outcome), candidate) {
            rules.push(format!("veto scenario `{}`: when {} -> {}", sc.id, sc.stimulus, sc.expected_outcome));
        }
    }
    for b in &graph.resource_borders {
        if reason.to_ascii_lowercase().contains(&b.id.to_ascii_lowercase()) || ledger_text_mentions(reason, &b.label) && ["cap", "budget", "cost", "ceiling", "limit"].iter().any(|k| reason.to_ascii_lowercase().contains(k)) {
            rules.push(format!("border `{}` {} <= {} {}", b.id, b.label, b.ceiling, b.unit));
        }
    }
    if rules.is_empty() {
        format!("explicit rejection record: {reason}")
    } else {
        format!("{reason} | exact rule: {}", rules.join("; "))
    }
}

fn ledger_archetype_line(graph: &ProspectGraph, diag: Option<&WorkspaceDiagnostics>, survival: Option<&MorphologicalPropagationResult>, arch: &LedgerArchetype) -> String {
    let locked = graph.morphology_commitments.locked.get("archetype").is_some_and(|o| ledger_slug(o) == ledger_slug(&arch.label));
    let brave: Option<Vec<String>> = diag.and_then(|d| d.morphology.as_ref()).and_then(|m| m.brave.get("archetype").cloned())
        .or_else(|| survival.and_then(|s| s.brave_viable_options.get("archetype").cloned()));
    let viable = brave.as_ref().is_some_and(|v| v.iter().any(|o| ledger_slug(o) == ledger_slug(&arch.label)));
    let mut reasons: Vec<String> = Vec::new();
    for ng in &graph.morphology_commitments.nogoods {
        if ng.options.iter().any(|o| o.dimension == "archetype" && ledger_slug(&o.option) == ledger_slug(&arch.label)) {
            let opts: Vec<String> = ng.options.iter().map(|o| format!("{}={}", o.dimension, o.option)).collect();
            reasons.push(format!("nogood [{}] \u{2014} {}", opts.join(", "), ng.reason));
        }
    }
    if let Some(field) = &graph.morphology {
        for r in &field.incompatibilities {
            if (r.dim_a == "archetype" && ledger_slug(&r.opt_a) == ledger_slug(&arch.label)) || (r.dim_b == "archetype" && ledger_slug(&r.opt_b) == ledger_slug(&arch.label)) {
                reasons.push(format!("incompatible pair {}={} x {}={} \u{2014} {}", r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.reason));
            }
        }
    }
    for module in &graph.modules {
        for arg in &module.arguments {
            if (arg.claim.starts_with("Rejected:") || arg.claim.starts_with("Foil:")) && ledger_text_mentions(&arg.claim, &arch.label) && !is_provisional_border_reject(graph, &arg.claim) {
                reasons.push(truncate_words(arg.claim.trim_start_matches("Rejected:").trim_start_matches("Foil:").trim(), 200));
            }
        }
    }
    for sc in graph.scenarios.iter().filter(|s| s.context == "Explicitly rejected candidate") {
        if ledger_text_mentions(&sc.stimulus, &arch.label) && !is_provisional_border_reject(graph, &sc.stimulus) {
            reasons.push(format!("rejected candidate `{}`: {}", sc.stimulus, sc.expected_outcome));
        }
    }
    if let Some(locked_opt) = graph.morphology_commitments.locked.get("archetype")
        && ledger_slug(locked_opt) != ledger_slug(&arch.label)
    {
        reasons.push(format!("archetype locked to `{locked_opt}`"));
    }
    let status = if locked {
        "LOCKED (explicit lock \u{2014} every other archetype stays listed here with why)".to_string()
    } else if viable {
        "still viable".to_string()
    } else if !reasons.is_empty() {
        "ruled out".to_string()
    } else if brave.is_some() {
        "ruled out (no surviving configuration uses it)".to_string()
    } else {
        "surfaced".to_string()
    };
    let why = if reasons.is_empty() {
        match (&status, locked) {
            (s, _) if s.starts_with("LOCKED") => "explicit user/system lock".to_string(),
            (s, _) if s == "still viable" => "appears in a surviving feasible configuration".to_string(),
            _ => "recorded at enumeration/discovery".to_string(),
        }
    } else { reasons.join("; ") };
    let purpose = if arch.purpose.is_empty() || arch.purpose == arch.label { String::new() } else { format!(" \u{2014} {}", truncate_words(&arch.purpose, 200)) };
    format!("- Archetype `{}`: {status} \u{2014} why: {why}{purpose}", arch.label)
}

/// Deterministic Conflict Ledger (Iteration 4): every active QuickXplain
/// conflict with its preferred minimal relaxation, every STNU squeeze /
/// conditional WAIT gate with contingent window vs deadline-side
/// requirement windows and the fallback/parallelisation rule, every
/// explicitly rejected or rule-eliminated candidate paired with the exact
/// constraint/veto that killed it, and ALL archetypes ever surfaced
/// (surviving and ruled-out, with why) so breadth never collapses after
/// locking. Derived only from the graph + unified solver diagnostics.
pub fn conflict_ledger_lines(graph: &ProspectGraph) -> Vec<String> {
    let survival = morph_survival(graph);
    conflict_ledger_lines_with_survival(graph, survival.as_ref())
}

pub fn conflict_ledger_lines_with_survival(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> Vec<String> {
    let diag = ledger_diag(graph);
    let mut out: Vec<String> = vec![
        "### Conflict Ledger".to_string(), String::new(),
        "- Deterministic record (QuickXplain conflicts, STNU squeezes/WAIT gates, rejected/rule-eliminated candidates, ALL archetypes): breadth is preserved even after locking \u{2014} ruled-out options stay listed with the rule that eliminated them.".to_string(),
        String::new(),
        "**Active QuickXplain conflicts**".to_string(), String::new(),
    ];
    match &diag {
        Some(d) if !d.conflicts.is_empty() => {
            for (i, conflict) in d.conflicts.iter().enumerate() {
                let members: Vec<String> = conflict.members.iter().map(|m| m.label.clone()).collect();
                out.push(format!("- Conflict {} (cross_domain={}; domains={:?}): {} \u{2014} these colliding items must not all hold together.", i + 1, conflict.cross_domain, conflict.domains, members.join(" + ")));
            }
            if !d.preferred_relaxation.is_empty() {
                let drop: Vec<String> = d.preferred_relaxation.iter().map(|m| m.label.clone()).collect();
                let mut line = format!("- Preferred minimal relaxation: drop [{}] (preferred minimal correction set restoring feasibility).", drop.join("; "));
                if !d.alternative_relaxations.is_empty() {
                    let alts: Vec<String> = d.alternative_relaxations.iter().map(|alt| alt.iter().map(|m| m.label.clone()).collect::<Vec<_>>().join("; ")).collect();
                    line.push_str(&format!(" Alternative relaxations: [{}].", alts.join(" | ")));
                }
                out.push(line);
            }
        }
        Some(d) => {
            // PR #12 P2: distinguish "nothing was ever ruled out" from
            // "feasible now BECAUSE tempting options were eliminated".
            let eliminated = ledger_explicit_rejected(graph).len();
            if eliminated > 0 {
                out.push(format!("- Active unresolved conflicts: 0 ({eliminated} tempting foils / infeasible options eliminated below)."));
            } else {
                out.push(format!("- No active QuickXplain conflict (feasible={}).", d.feasible));
            }
        }
        None => {
            let mut cores: Vec<String> = Vec::new();
            if let Some(field) = &graph.morphology {
                for r in &field.incompatibilities {
                    cores.push(format!("- Conflict core (graph rule): {}={} x {}={} \u{2014} {} (preferred relaxation: drop one side of this pair).", r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.reason));
                }
            }
            for ng in &graph.morphology_commitments.nogoods {
                let opts: Vec<String> = ng.options.iter().map(|o| format!("{}={}", o.dimension, o.option)).collect();
                cores.push(format!("- Conflict core (graph rule): nogood [{}] \u{2014} {} (preferred relaxation: retire one option in this nogood).", opts.join(", "), ng.reason));
            }
            if cores.is_empty() { out.push("- No incompatibility/nogood conflict cores recorded.".to_string()); } else { out.extend(cores); }
        }
    }
    out.push(String::new());
    out.push("**STNU squeezes & conditional WAIT gates**".to_string());
    out.push(String::new());
    if graph.temporal_links.is_empty() {
        out.push("- No temporal links recorded: no STNU squeeze or conditional WAIT gate.".to_string());
    } else {
        if diag.is_none() {
            out.push("- Squeeze/WAIT derivation skipped for this oversized field; contingent and requirement windows are listed verbatim below.".to_string());
        }
        let squeezed_full: BTreeMap<&str, &(f64, f64)> = diag.as_ref().and_then(|d| d.temporal.as_ref()).map(|t| t.squeezed_contingencies.iter().map(|s| (s.link_id.as_str(), &s.allowed)).collect()).unwrap_or_default();
        let wait_by_event: BTreeMap<&str, &str> = diag.as_ref().and_then(|d| d.temporal.as_ref()).map(|t| t.wait_rules.iter().map(|w| (w.event.as_str(), w.description.as_str())).collect()).unwrap_or_default();
        if let Some(t) = diag.as_ref().and_then(|d| d.temporal.as_ref()) {
            for s in &t.squeezed_contingencies {
                let label_part = if s.source_text.trim().is_empty() {
                    String::new()
                } else if s.unit.trim().is_empty() {
                    format!(" \u{201c}{}\u{201d}", clean_text(s.source_text.trim()))
                } else {
                    format!(" \u{201c}{}\u{201d} ({}\u{2013}{} {})", clean_text(s.source_text.trim()), fmt_num(s.declared.0), fmt_num(s.declared.1), clean_text(s.unit.trim()))
                };
                out.push(format!("- Squeezed contingent `{}`{}: declared contingent window [{:.1},{:.1}] narrowed to allowed [{:.1},{:.1}] by the deadline/requirement window \u{2014} the full contingent range cannot fit. Fallback/parallelisation: parallelise independent work, WAIT to observe the contingent event (or its expiry) before the dependent step, and if the allowed window cannot hold, relax the deadline or switch to the parallel fallback; never proceed blind on the nominal date.", s.link_id, label_part, s.declared.0, s.declared.1, s.allowed.0, s.allowed.1));
            }
            for w in &t.wait_rules {
                out.push(format!("- Conditional WAIT gate at `{}`: {}. Fallback/parallelisation: parallelise independent work while waiting; do not start the dependent step before the contingent event or its expiry.", w.event, w.description));
            }
        }
        for link in &graph.temporal_links {
            let deadline_ids: Vec<String> = graph.temporal_links.iter()
                .filter(|other| other.kind == crate::solvers::stnu::LinkKind::Requirement && (other.target_event == link.target_event || other.source_event == link.source_event))
                .map(|other| other.id.clone()).collect();
            let deadline_parts: Vec<String> = deadline_ids.iter().map(|oid| {
                match graph.temporal_links.iter().find(|o| &o.id == oid) {
                    Some(other) => {
                        let label = crate::workspace_solver::temporal_link_source_text(graph, other).map(|t| clean_text(t.trim())).filter(|t| !t.is_empty()).unwrap_or_else(|| pretty_phrase(&other.id));
                        let unit = crate::workspace_solver::temporal_link_unit(graph, other).map(|u| format!(" {}", clean_text(&u))).unwrap_or_default();
                        format!("\"{label}\" ({:.1}\u{2013}{:.1}{unit}; `{oid}`)", other.lower, other.upper)
                    }
                    None => format!("`{oid}`"),
                }
            }).collect();
            let deadline_suffix = if deadline_parts.is_empty() { String::new() } else { format!(" Requirement/deadline windows it must fit inside: [{}].", deadline_parts.join(", ")) };
            let src_label = crate::workspace_solver::temporal_link_source_text(graph, link).map(|t| clean_text(t.trim())).filter(|t| !t.is_empty());
            let label_part = src_label.as_ref().map(|t| format!("\"{t}\" ")).unwrap_or_default();
            let unit_part = crate::workspace_solver::temporal_link_unit(graph, link).map(|u| format!(" {}", clean_text(&u))).unwrap_or_default();
            match link.kind {
                crate::solvers::stnu::LinkKind::Contingent => {
                    if squeezed_full.contains_key(link.id.as_str()) {
                        out.push(format!("- Contingent `{}`: {label_part}{} -> {} declared [{:.1},{:.1}{unit_part}] (squeezed; see above).{deadline_suffix}", link.id, link.source_event, link.target_event, link.lower, link.upper));
                    } else if let Some(desc) = wait_by_event.get(link.target_event.as_str()) {
                        out.push(format!("- Contingent `{}`: {label_part}{} -> {} in [{:.1},{:.1}{unit_part}] \u{2014} WAIT: {desc}.{deadline_suffix}", link.id, link.source_event, link.target_event, link.lower, link.upper));
                    } else {
                        out.push(format!("- Contingent `{}`: {label_part}{} -> {} in [{:.1},{:.1}{unit_part}] \u{2014} conditional WAIT: observe completion before the dependent step (or its expiry); parallelise independent work meanwhile.{deadline_suffix}", link.id, link.source_event, link.target_event, link.lower, link.upper));
                    }
                }
                crate::solvers::stnu::LinkKind::Requirement => {
                    out.push(format!("- Requirement (deadline-side) `{}`: {label_part}{} -> {} in [{:.1},{:.1}{unit_part}] \u{2014} the window contingent windows must fit inside; if a contingent window cannot fit, relax this deadline or parallelise.", link.id, link.source_event, link.target_event, link.lower, link.upper));
                }
            }
        }
    }
    out.push(String::new());
    out.push("**Explicitly rejected / rule-eliminated candidates**".to_string());
    out.push(String::new());
    let mut rejected_lines: Vec<String> = Vec::new();
    for (candidate, reason) in ledger_explicit_rejected(graph) {
        rejected_lines.push(format!("- Explicitly rejected `{candidate}` \u{2014} killed by: {}", ledger_killed_by(graph, &candidate, &reason)));
    }
    for ng in &graph.morphology_commitments.nogoods {
        let opts: Vec<String> = ng.options.iter().map(|o| format!("{}={}", o.dimension, o.option)).collect();
        rejected_lines.push(format!("- Rule-eliminated: nogood [{}] \u{2014} {}", opts.join(", "), ng.reason));
    }
    if let Some(field) = &graph.morphology {
        for r in &field.incompatibilities {
            let eliminated_hit = diag.as_ref().and_then(|d| d.morphology.as_ref()).is_some_and(|m| {
                m.eliminated.get(&r.dim_a).is_some_and(|v| v.contains(&r.opt_a)) || m.eliminated.get(&r.dim_b).is_some_and(|v| v.contains(&r.opt_b))
            });
            let locked_hit = graph.morphology_commitments.locked.get(&r.dim_a).is_some_and(|o| o == &r.opt_b) || graph.morphology_commitments.locked.get(&r.dim_b).is_some_and(|o| o == &r.opt_a);
            if diag.is_none() || eliminated_hit || locked_hit {
                rejected_lines.push(format!("- Rule-eliminated pair: {}={} x {}={} \u{2014} {}", r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.reason));
            }
        }
    }
    if rejected_lines.is_empty() {
        rejected_lines.push("- None recorded: no explicit rejection, nogood, or eliminated pair.".to_string());
    }
    out.extend(rejected_lines);
    out.push(String::new());
    out.push("**Archetype preservation (ALL archetypes ever surfaced)**".to_string());
    out.push(String::new());
    let archetypes = ledger_archetypes(graph);
    if archetypes.is_empty() {
        out.push("- No archetypes recorded yet.".to_string());
    } else {
        for arch in &archetypes {
            out.push(ledger_archetype_line(graph, diag.as_ref(), survival, arch));
        }
    }
    out.push(String::new());
    out.push("**Governing decision rules, warrants & boundary rulings**".to_string());
    out.push(String::new());
    let gov_rules = synthesize_governing_rules(graph, diag.as_ref());
    if gov_rules.is_empty() {
        out.push("- No governing border, warrant, or boundary scenario rules recorded yet.".to_string());
    } else {
        for r in gov_rules {
            out.push(format!("- {r}"));
        }
    }
    out
}

/// Grounded synthesis block shared by every human-facing format:
/// Conflict Ledger (Iteration 4: QuickXplain conflicts + preferred
/// relaxation, STNU squeezes/WAIT gates with fallback rules, rejected/
/// rule-eliminated candidates with the exact killing rule, ALL archetypes
/// preserved with why), Locked Decisions & Rationale, Archetypes Considered, Ruled-Out Options
/// & Why (including every explicitly rejected candidate with its reason),
/// Unspoken Warrants & Spikes (every surfaced Toulmin warrant with its
/// verification spike), Active Gates / Wait Rules, Open Challenges, and
/// Research Spikes — all derived from the graph (locks, eliminations,
/// incompatibilities, temporal links, seams, arguments, deferred probes),
/// never invented prose.
pub fn synthesis_lines(graph: &ProspectGraph) -> Vec<String> {
    let survival = morph_survival(graph);
    synthesis_lines_with_survival(graph, survival.as_ref())
}

pub fn synthesis_lines_with_survival(
    graph: &ProspectGraph,
    survival: Option<&MorphologicalPropagationResult>,
) -> Vec<String> {
    let mut out: Vec<String> = vec!["## Synthesis".to_string(), String::new()];
    out.extend(conflict_ledger_lines_with_survival(graph, survival));
    out.push(String::new());
    out.push("### Locked Decisions & Rationale".to_string());
    out.push(String::new());
    let mut locked_lines: Vec<String> = Vec::new();
    for (dim, opt) in &graph.morphology_commitments.locked {
        locked_lines.push(format!("- **{dim} = {opt}** (locked morphology commitment)"));
    }
    for module in &graph.modules {
        for dec in &module.decisions {
            if dec.status == DecisionStatus::Locked {
                let sel = dec.selected.as_deref().unwrap_or("UNRESOLVED");
                let rationale = if dec.rationale.trim().is_empty() { String::new() } else { format!(" — rationale: {}", dec.rationale.trim()) };
                locked_lines.push(format!("- **{}** = `{sel}`{rationale}", dec.title));
            }
        }
    }
    if locked_lines.is_empty()
        && let Some(top) = ranked_configurations_with_survival(graph, 1, survival).first()
    {
        locked_lines.push(format!(
            "- No dimension is locked yet; the leading feasible configuration is `{}`.",
            top.signature()
        ));
    }
    out.extend(none_or(locked_lines));
    out.push(String::new());
    // Elicitation v2: concrete archetype breadth must be visible in EVERY
    // format (dimension options and/or per-archetype modules), not only
    // where a renderer happens to list modules.
    let mut archetype_lines: Vec<String> = Vec::new();
    if let Some(morph) = &graph.morphology
        && let Some(dim) = morph.dimensions.iter().find(|d| d.id == "archetype")
    {
        archetype_lines.push(format!("- Option dimension options considered: [{}]", dim.options.join("; ")));
    }
    for module in graph.modules.iter().filter(|m| m.id.starts_with("arch-")) {
        let lineage = if module.parent_ideas.is_empty() {
            String::new()
        } else {
            format!(" (merged from {})", module.parent_ideas.join(" + "))
        };
        archetype_lines.push(format!("- **{}**{}: {}", module.name, lineage, truncate_words(&module.purpose, 300)));
    }
    if !archetype_lines.is_empty() {
        out.push("### Options Considered".to_string());
        out.push(String::new());
        out.extend(archetype_lines);
        out.push(String::new());
    }
    // Task-1 ordered checks: the agreed sequence verbatim, numbered.
    // Synthesis is included in every format (decision note, spec,
    // shortlist, research protocol/human report, agent bundle), so the
    // sequence renders identically everywhere.
    if !graph.ordered_checks.is_empty() {
        out.push("### Ordered Checks".to_string());
        out.push(String::new());
        for (idx, check) in graph.ordered_checks.iter().enumerate() {
            let mut line = format!("{}. **{}**", idx + 1, check.label);
            if !check.rationale.trim().is_empty() {
                line.push_str(&format!(" \u{2014} {}", check.rationale.trim()));
            }
            if !check.requires_options.is_empty() {
                let reqs: Vec<String> = check.requires_options.iter().map(|r| format!("{}={}", r.dimension, r.option)).collect();
                line.push_str(&format!(" (requires: {})", reqs.join(", ")));
            }
            if !check.incompatible_options.is_empty() {
                let incs: Vec<String> = check.incompatible_options.iter().map(|r| format!("{}={}", r.dimension, r.option)).collect();
                line.push_str(&format!(" (incompatible with: {})", incs.join(", ")));
            }
            out.push(line);
        }
        out.push(String::new());
    }
    // Iteration 5 SBCE set-based finalizer sections: retained viable
    // alternatives (possibility breadth is never collapsed to the locked
    // point in the final spec) and tempting foils with killing constraints.
    {
        let locked_arch = graph.morphology_commitments.locked.get("archetype").cloned();
        let mut retained: Vec<String> = Vec::new();
        if let Some(morph) = &graph.morphology
            && let Some(dim) = morph.dimensions.iter().find(|d| d.id == "archetype")
        {
            let feas_owned = survival_or_compute(survival, morph, graph);
            let viable: Vec<&String> = feas_owned.brave_viable_options.get("archetype")
                .map(|v| v.iter().filter(|o| dim.options.contains(o)).collect())
                .unwrap_or_default();
            for opt in &viable {
                if locked_arch.as_deref() == Some(opt.as_str()) { continue; }
                retained.push(format!("- Retained viable alternative `{opt}` \u{2014} switch trigger: adopt it if the primary's named quick check fails, a limit above is overrun by the primary, or the primary's worst-moment proves unacceptable; otherwise keep it alive, do not discard it."));
            }
        }
        out.push("### Retained Viable Alternatives & Switch Triggers".to_string());
        out.push(String::new());
        out.extend(none_or(retained));
        out.push(String::new());
        let mut foil_lines: Vec<String> = Vec::new();
        for module in &graph.modules {
            for arg in &module.arguments {
                if let Some(text) = arg.claim.strip_prefix("Foil:") {
                    let foil_name = text.trim().split(" \u{2014} ").next().unwrap_or(text.trim()).trim();
                    if !is_provisional_border_reject(graph, foil_name) {
                        foil_lines.push(format!("- Tempting foil \u{2014} {}", trim_legacy_fragment(&clean_text(text.trim()))));
                    }
                }
            }
        }
        out.push("### Tempting Foils & Killing Constraints".to_string());
        out.push(String::new());
        out.extend(none_or(foil_lines));
        out.push(String::new());
    }
    out.push("### Ruled-Out Options & Why".to_string());
    out.push(String::new());
    let mut ruled: Vec<String> = Vec::new();
    for ng in &graph.non_goals {
        ruled.push(format!("- Excluded scope (non-goal): {ng}"));
    }
    if let Some(morph) = &graph.morphology {
        let feas_owned = survival_or_compute(survival, morph, graph);
        let feas = &feas_owned;
        for dim in &morph.dimensions {
            let viable: BTreeSet<&str> = feas.brave_viable_options.get(&dim.id)
                .map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default();
            let eliminated: Vec<&str> = dim.options.iter().map(String::as_str).filter(|o| !viable.contains(o)).collect();
            if !eliminated.is_empty() {
                ruled.push(format!("- **{}**: ruled out [{}] (incompatible with locks/rules above)", dim.label, eliminated.join(", ")));
            }
        }
        for r in &morph.incompatibilities {
            ruled.push(format!(
                "- Incompatible pair: {}={} x {}={} ({:?}) — {}",
                r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.layer, r.reason
            ));
        }
    }
    for ng in &graph.morphology_commitments.nogoods {
        let opts: Vec<String> = ng.options.iter().map(|o| format!("{}={}", o.dimension, o.option)).collect();
        if ng.layer == crate::morphology::ConsistencyLayer::Normative {
            // Soft disfavor (splitter preference) is NOT a ruling-out:
            // the option stays feasible/viable and combinable (P1-3).
            ruled.push(format!("- Softly disfavored (Normative, still viable): [{}] — {}", opts.join(", "), ng.reason));
        } else {
            ruled.push(format!("- Nogood ({:?}): [{}] may not co-occur — {}", ng.layer, opts.join(", "), ng.reason));
        }
    }
    // Elicitation v2: every explicitly rejected candidate + reason, verbatim.
    for module in &graph.modules {
        for arg in &module.arguments {
            if arg.claim.starts_with("Rejected:") || arg.claim.starts_with("Foil:") {
                let text = arg.claim.trim_start_matches("Rejected:").trim_start_matches("Foil:").trim();
                let reject_name = text.split(" \u{2014} ").next().unwrap_or(text).trim();
                if is_provisional_border_reject(graph, reject_name) {
                    continue;
                }
                let grounds = arg.grounds.join("; ");
                if grounds.is_empty() || text.contains(&grounds) {
                    ruled.push(format!("- Explicitly rejected: {text}"));
                } else {
                    ruled.push(format!("- Explicitly rejected: {text} (grounds: {grounds})"));
                }
            }
        }
    }
    out.extend(none_or(ruled));
    out.push(String::new());
    // Elicitation v2: every surfaced unspoken warrant + its spike, prominent
    // (previously warrants only surfaced if a renderer printed arguments).
    let mut warrant_lines: Vec<String> = Vec::new();
    for module in &graph.modules {
        for arg in &module.arguments {
            if !arg.warrant.trim().is_empty() {
                warrant_lines.push(format!("- Warrant for '{}': {}", truncate_words(&arg.claim, 140), clean_text(arg.warrant.trim())));
                for u in &arg.undercutters {
                    warrant_lines.push(format!("  - Quick check: {}", clean_text(u.trim())));
                }
            }
        }
    }
    if !warrant_lines.is_empty() {
        out.push("### Unspoken Warrants & Spikes".to_string());
        out.push(String::new());
        out.extend(warrant_lines);
        out.push(String::new());
    }
    out.push("### Active Gates / Wait Rules".to_string());
    out.push(String::new());
    // PR #15: gates carry the same fixed+option=total reconciliation.
    let acct_diag = ledger_diag(graph);
    let acct_status = |bid: &str| acct_diag.as_ref().and_then(|d| d.resource_borders.iter().find(|s| s.id == bid));
    let mut gates: Vec<String> = Vec::new();
    for b in &graph.resource_borders {
        let suffix = accounting_suffix(graph, b, acct_status(&b.id));
        if b.hard_limit {
            gates.push(format!("- Hard gate: **{}** <= {} {} (`{}`){}", b.label, b.ceiling, b.unit, b.id, suffix));
        } else if let Some(stretch) = b.stretch_ceiling {
            gates.push(format!("- Elastic gate: **{}** <= {} {} (stretch {}) (`{}`){}", b.label, b.ceiling, b.unit, stretch, b.id, suffix));
        } else {
            gates.push(format!("- Target gate: **{}** <= {} {} (`{}`){}", b.label, b.ceiling, b.unit, b.id, suffix));
        }
    }
    for link in &graph.temporal_links {
        let kind = match link.kind {
            crate::solvers::stnu::LinkKind::Requirement => "Requirement gate",
            crate::solvers::stnu::LinkKind::Contingent => "WAIT / observe before proceeding",
        };
        let label = crate::workspace_solver::temporal_link_source_text(graph, link)
            .map(|t| clean_text(t.trim()))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| pretty_phrase(&link.id));
        let range = match crate::workspace_solver::temporal_link_unit(graph, link) {
            Some(unit) => format!("{:.1}, {:.1} {}", link.lower, link.upper, clean_text(&unit)),
            None => format!("{:.1}, {:.1}", link.lower, link.upper),
        };
        gates.push(format!(
            "- {kind}: \u{201c}{label}\u{201d} ({} -> {} in [{range}]) (`{}`)",
            link.source_event, link.target_event, link.id
        ));
    }
    for sc in graph.scenarios.iter().filter(|s| s.is_veto_invariant) {
        gates.push(format!("- Veto invariant `{}`: when *{}* -> **{}**", sc.id, trim_legacy_fragment(&clean_text(&sc.stimulus)), trim_legacy_fragment(&clean_text(&sc.expected_outcome))));
    }
    out.extend(none_or(gates));
    out.push(String::new());
    // Iteration 5 Section 4: sub-budget allocation (do the pieces fit the
    // total ceiling?) + behavioural boundary decision rules.
    out.push("### Sub-Budget Allocation & Boundary Decision Rules".to_string());
    out.push(String::new());
    {
        let mut alloc: Vec<String> = Vec::new();
        for b in &graph.resource_borders {
            let mut parts: Vec<String> = Vec::new();
            let mut upper_sum = 0.0f64;
            for m in &graph.modules {
                if let Some(draw) = m.resource_draws.get(&b.id) {
                    upper_sum += draw.upper;
                    parts.push(format!("{} [{:.2},{:.2}] {}", m.name, draw.lower, draw.upper, draw.unit));
                }
            }
            let acct = border_accounting(graph, b, acct_status(&b.id));
            if !parts.is_empty() || acct.unaccounted || acct.option_upper > 0.0 || acct.fixed_upper > 0.0 {
                alloc.push(format!("- **{}** <= {} {}: components [{}] \u{2014} fixed upper sum {:.2}{}.", b.label, b.ceiling, b.unit, parts.join("; "), upper_sum, accounting_suffix(graph, b, acct_status(&b.id))));
            }
        }
        for sc in graph.scenarios.iter().filter(|s| s.is_veto_invariant) {
            alloc.push(format!("- If *{}* \u{2192} {}", truncate_words(&sc.stimulus, 140), truncate_words(&sc.expected_outcome, 160)));
        }
        // General closed-world substitution rule (domain-neutral): unseen
        // surprises at execution time are decided by re-checking against
        // every standing veto, not by improvising a new exception.
        alloc.push("- If an unseen ingredient, participant, input, or constraint appears late \u{2192} re-check it against EVERY standing veto and border above; reject anything that introduces a vetoed category or busts a hard ceiling, and keep the primary plan's safe variant (with its retained alternatives as fallback).".to_string());
        out.extend(none_or(alloc));
    }
    out.push(String::new());
    out.push("### Open Challenges".to_string());
    out.push(String::new());
    let mut open: Vec<String> = Vec::new();
    for module in &graph.modules {
        for arg in &module.arguments {
            for u in arg.undercutters.iter().chain(arg.rebutters.iter()) {
                open.push(format!("- Undercutter on '{}' [{}]: {}", truncate_words(&arg.claim, 90), module.id, clean_text(u.trim())));
            }
        }
        for dec in &module.decisions {
            if dec.status != DecisionStatus::Locked {
                open.push(format!("- Unresolved decision in {}: {} [{:?}]", module.id, dec.title, dec.status));
            }
        }
    }
    for seam in &graph.seams {
        if let Some(tension) = &seam.unresolved_tension {
            open.push(format!("- Seam tension {} ({} <-> {}): {}", seam.id, seam.source_module_id, seam.target_module_id, tension));
        }
    }
    for sc in graph.scenarios.iter().filter(|s| !s.is_veto_invariant && s.context != "Explicitly rejected candidate") {
        open.push(format!("- Open boundary scenario `{}`: when *{}* -> **{}**", sc.id, trim_legacy_fragment(&clean_text(&sc.stimulus)), trim_legacy_fragment(&clean_text(&sc.expected_outcome))));
    }
    out.extend(none_or(open));
    out.push(String::new());
    out.push("### Research Spikes".to_string());
    out.push(String::new());
    let mut spikes: Vec<String> = Vec::new();
    for module in &graph.modules {
        for dec in &module.decisions {
            if dec.status == DecisionStatus::DeferredToSpike {
                spikes.push(format!("- Spike (deferred decision `{}` in {}): resolve '{}' before locking.", dec.id, module.id, dec.title));
            }
        }
    }
    for resp in &graph.probe_history {
        if resp.choice == ExpandedChoice::DeferToSpike
            && let Some(q) = &resp.spike_question
        {
            spikes.push(format!("- Spike (probe `{}`): {}", resp.probe_id, q));
        }
    }
    if spikes.is_empty() {
        for module in &graph.modules {
            for arg in &module.arguments {
                for u in &arg.undercutters {
                    spikes.push(format!("- Verify (undercutter on '{}'): {}", truncate_words(&arg.claim, 90), clean_text(u.trim())));
                }
            }
        }
    }
    out.extend(none_or(spikes));
    out
}

fn truncate_words(s: &str, max: usize) -> String {
    let flat = scrub_internal_terms(&s.split_whitespace().collect::<Vec<_>>().join(" "));
    if flat.chars().count() <= max {
        // Legacy stored text already cut mid-word: end at a word
        // boundary instead of leaking the partial word + marker.
        return trim_legacy_fragment(&flat);
    }
    // Never cut mid-word: cut at the last whitespace inside the budget.
    let prefix: String = flat.chars().take(max.saturating_sub(1)).collect();
    let cut = prefix.rfind(|c: char| c.is_whitespace()).unwrap_or(prefix.len());
    format!("{}…", prefix[..cut].trim_end())
}

fn dimension_lines(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(morph) = &graph.morphology {
        let feas_owned = survival_or_compute(survival, morph, graph);
        let feas = &feas_owned;
        for dim in &morph.dimensions {
            let viable = feas.brave_viable_options.get(&dim.id).map(|v| v.join(", ")).unwrap_or_default();
            let locked = graph.morphology_commitments.locked.get(&dim.id)
                .map_or(String::new(), |o| format!(" locked={o}"));
            lines.push(format!("- **{}** (`{}`): viable [{}]{}", dim.label, dim.id, viable, locked));
        }
    }
    lines
}

fn fmt_amt(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.0}") } else { format!("{v:.2}") }
}

/// PR #15 ONE accounting truth for compiled exports: fixed module draws
/// plus option draws (locked/accounting assignment) equals total, vs
/// the effective ceiling, with slack, exact repair and unaccounted flags.
///
/// Solver BorderStatus is preferred; the manual fallback (oversized
/// fields where the full pass is skipped) books locked choices only.
#[allow(dead_code)] // lower-envelope fields retained for range-faithful callers
struct BorderAccounting {
    fixed_lower: f64,
    fixed_upper: f64,
    option_lower: f64,
    option_upper: f64,
    total_lower: f64,
    total_upper: f64,
    effective_ceiling: f64,
    slack: f64,
    unaccounted: bool,
    exact_minimum_ceiling: Option<f64>,
}

fn border_accounting(graph: &ProspectGraph, border: &crate::models::ResourceBorder, status: Option<&crate::workspace_solver::BorderStatus>) -> BorderAccounting {
    let effective_ceiling = if border.hard_limit { border.ceiling } else { border.stretch_ceiling.unwrap_or(border.ceiling) };
    if let Some(s) = status {
        return BorderAccounting {
            fixed_lower: s.fixed_lower,
            fixed_upper: s.fixed_upper,
            option_lower: s.option_lower,
            option_upper: s.option_draw,
            total_lower: s.total_lower,
            total_upper: s.total_draw,
            effective_ceiling,
            slack: s.slack,
            unaccounted: s.unaccounted,
            exact_minimum_ceiling: s.exact_minimum_ceiling,
        };
    }
    let mut fixed_lower = 0.0f64;
    let mut fixed_upper = 0.0f64;
    for m in &graph.modules {
        if let Some(d) = m.resource_draws.get(&border.id) {
            fixed_lower += d.lower;
            fixed_upper += d.upper;
        }
    }
    let (mut option_lower, mut option_upper) = (0.0f64, 0.0f64);
    for c in &graph.morphology_commitments.option_costs {
        if c.border_id == border.id
            && graph.morphology_commitments.locked.get(&c.dimension).is_some_and(|o| o == &c.option)
        {
            option_lower += c.lower;
            option_upper += c.upper;
        }
    }
    let booked_all: f64 = fixed_upper
        + graph.morphology_commitments.option_costs.iter().filter(|c| c.border_id == border.id).map(|c| c.upper).sum::<f64>();
    BorderAccounting {
        fixed_lower,
        fixed_upper,
        option_lower,
        option_upper,
        total_lower: fixed_lower + option_lower,
        total_upper: fixed_upper + option_upper,
        effective_ceiling,
        slack: effective_ceiling - (fixed_upper + option_upper),
        unaccounted: booked_all <= 0.0,
        exact_minimum_ceiling: None,
    }
}

fn accounting_suffix(graph: &ProspectGraph, border: &crate::models::ResourceBorder, status: Option<&crate::workspace_solver::BorderStatus>) -> String {
    let a = border_accounting(graph, border, status);
    if a.unaccounted {
        return " \u{2014} UNACCOUNTED (0 booked fixed+option draws; solver cannot verify this cap)".to_string();
    }
    let range_txt = if (a.total_lower - a.total_upper).abs() > 1e-9 {
        format!(" (lower total {} {})", fmt_amt(a.total_lower), border.unit)
    } else { String::new() };
    let exact_txt = match a.exact_minimum_ceiling {
        Some(ex) if a.total_upper > a.effective_ceiling + 1e-9 => format!(" \u{2014} independent minimum {} {} (other limits excluded)", fmt_amt(ex), border.unit),
        _ => String::new(),
    };
    format!(
        " \u{2014} booked: fixed {} + option {} = total {} {}{} vs effective ceiling {} {} (slack {}){}",
        fmt_amt(a.fixed_upper), fmt_amt(a.option_upper), fmt_amt(a.total_upper), border.unit, range_txt,
        fmt_amt(a.effective_ceiling), border.unit, fmt_amt(a.slack), exact_txt,
    )
}

fn border_lines(graph: &ProspectGraph) -> Vec<String> {
    let diag = ledger_diag(graph);
    graph.resource_borders.iter().map(|b| {
        let kind = if b.hard_limit { "Hard Cap" } else { "Elastic Target" };
        let status = diag.as_ref().and_then(|d| d.resource_borders.iter().find(|s| s.id == b.id));
        format!("- **{}:** <= {} {} (*{}*){}", b.label, b.ceiling, b.unit, kind, accounting_suffix(graph, b, status))
    }).collect()
}

fn scenario_lines(graph: &ProspectGraph) -> Vec<String> {
    graph.scenarios.iter().filter(|sc| !(sc.context == "Explicitly rejected candidate" && is_provisional_border_reject(graph, &sc.stimulus))).map(|sc| {
        let tag = if sc.is_veto_invariant { " [VETO INVARIANT]" } else { "" };
        format!("- **`{}`{tag}:** When *{}* -> **{}**", sc.id, sc.stimulus, sc.expected_outcome)
    }).collect()
}

fn top_configuration_lines(graph: &ProspectGraph, limit: usize, survival: Option<&MorphologicalPropagationResult>) -> Vec<String> {
    ranked_configurations_with_survival(graph, limit, survival).iter().enumerate().map(|(i, c)| {
        let mut line = format!("{}. `{}`", i + 1, c.signature());
        if !c.border_upper.is_empty() {
            let draws: Vec<String> = c.border_upper.iter().map(|(bid, up)| {
                // PR #15: never show the option draw alone — always the
                // full fixed + option = total reconciliation vs ceiling.
                let fixed: f64 = graph.modules.iter().filter_map(|m| m.resource_draws.get(bid)).map(|d| d.upper).sum();
                let total = fixed + up;
                let b = graph.resource_borders.iter().find(|x| &x.id == bid);
                match b {
                    Some(b) => format!("{bid} fixed {fixed:.2} + option {up:.2} = total {total:.2} {} (ceiling {})", b.unit, b.ceiling),
                    None => format!("{bid} fixed {fixed:.2} + option {up:.2} = total {total:.2}"),
                }
            }).collect();
            line.push_str(&format!(" — border draws: {}", draws.join("; ")));
        }
        if !c.border_violations.is_empty() {
            line.push_str(&format!(" — VETO CHECK FAILED on limit(s): {}", c.border_violations.join(", ")));
        }
        line
    }).collect()
}

/// Clean char truncation (PR #12 P1-4): never cut mid-word. Cuts at the
/// last newline near the budget when one is close, else at the last
/// whitespace, and marks the cut with an ellipsis.
pub fn clean_truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max { return s.to_string(); }
    let prefix: String = s.chars().take(max).collect();
    let cut = prefix.rfind('\n').filter(|&i| i + 400 >= prefix.len().saturating_sub(1))
        .or_else(|| prefix.rfind(|c: char| c.is_whitespace()))
        .unwrap_or(prefix.len());
    let mut out = prefix[..cut].trim_end().to_string();
    out.push('\u{2026}');
    out
}

fn finish(lines: Vec<String>) -> String {
    // PR #15: user exports are NEVER truncated (the old hardcoded
    // 8,000-char cap cut specs mid-list before Warrants & Spikes).
    // Bounded/preview budgets live only in the CLI polish helper
    // (`clean_truncate_chars` callers that explicitly request them).
    format!("{}\n", lines.join("\n").trim())
}

fn render_recipe(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> String {
    let mut lines = vec![
        format!("# Recipe: {}", graph.title), String::new(),
        format!("- **Domain:** `{}` | **Phase:** `{:?}`", graph.domain_id, graph.phase),
    ];
    if !graph.vision_statement.is_empty() {
        lines.push(String::new());
        lines.push(graph.vision_statement.clone());
    }
    lines.push(String::new());
    lines.push("## Ingredients & Components".to_string());
    lines.push(String::new());
    lines.extend(none_or(dimension_lines(graph, survival)));
    for module in &graph.modules {
        lines.push(format!("- **{}** (`{}`): {}", module.name, module.id, module.purpose));
    }
    lines.push(String::new());
    lines.push("## Steps (sequence & timing)".to_string());
    lines.push(String::new());
    if graph.temporal_links.is_empty() && graph.modules.is_empty() {
        lines.push("- None recorded yet — add modules or lead/prep-time links as steps.".to_string());
    } else {
        let mut step = 1usize;
        for link in &graph.temporal_links {
            lines.push(format!(
                "{step}. `{}` -> `{}` in [{:.1}, {:.1}] ({:?}, `{}`) — allow this lead/prep window; do not start the dependent step before it can complete.",
                link.source_event, link.target_event, link.lower, link.upper, link.kind, link.id
            ));
            step += 1;
        }
        for module in &graph.modules {
            lines.push(format!("{step}. Prepare **{}** (`{}`): {}", module.name, module.id, module.purpose));
            step += 1;
            for dec in &module.decisions {
                if dec.status == DecisionStatus::Locked
                    && let Some(sel) = &dec.selected
                {
                    lines.push(format!("   - Locked choice for '{}': `{sel}`", dec.title));
                }
            }
        }
    }
    lines.push(String::new());
    lines.push("## Constraint Checks".to_string());
    lines.push(String::new());
    lines.extend(none_or(border_lines(graph)));
    for w in graph.check_resource_borders() {
        lines.push(format!("- WARNING: {w}"));
    }
    for sc in graph.scenarios.iter().filter(|s| s.is_veto_invariant) {
        lines.push(format!("- Veto check `{}`: when *{}* -> **{}**", sc.id, sc.stimulus, sc.expected_outcome));
    }
    let tops = top_configuration_lines(graph, 1, survival);
    if !tops.is_empty() {
        lines.push(format!("- Leading feasible combination: {}", tops[0]));
    }
    lines.push(String::new());
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

fn render_shortlist(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> String {
    let mut lines = vec![
        format!("# Shortlist: {}", graph.title), String::new(),
        "Ranked feasible picks with veto checks. A pick that fails a hard-border veto check is ranked last and labelled, never silently recommended.".to_string(), String::new(),
        "## Ranked Picks".to_string(), String::new(),
    ];
    let picks = top_configuration_lines(graph, 5, survival);
    if picks.is_empty() {
        lines.push("- No morphological configuration recorded yet.".to_string());
        for module in &graph.modules {
            for dec in &module.decisions {
                if !dec.candidates.is_empty() {
                    lines.push(format!("- **{}**: candidates [{}]", dec.title, dec.candidates.join(", ")));
                }
            }
        }
    } else {
        lines.extend(picks);
    }
    lines.push(String::new());
    lines.push("## Veto Checks".to_string());
    lines.push(String::new());
    lines.extend(none_or(border_lines(graph)));
    for w in graph.check_resource_borders() {
        lines.push(format!("- WARNING: {w}"));
    }
    lines.extend(scenario_lines(graph).into_iter().filter(|_| true).collect::<Vec<_>>().iter().map(|s| format!("- Check: {s}")));
    if let Some(morph) = &graph.morphology {
        for r in &morph.incompatibilities {
            lines.push(format!(
                "- Veto pair: {}={} x {}={} ({:?}) — {}",
                r.dim_a, r.opt_a, r.dim_b, r.opt_b, r.layer, r.reason
            ));
        }
    }
    lines.push(String::new());
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

fn render_gdd(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> String {
    let mut lines = vec![
        format!("# Game Design Doc: {}", graph.title), String::new(),
        format!("- **Domain:** `{}` | **Phase:** `{:?}`", graph.domain_id, graph.phase),
    ];
    if !graph.vision_statement.is_empty() {
        lines.push(String::new());
        lines.push("## Fantasy & Vision".to_string());
        lines.push(String::new());
        lines.push(graph.vision_statement.clone());
    }
    lines.push(String::new());
    lines.push("## Core Loop".to_string());
    lines.push(String::new());
    let mut step = 1usize;
    if graph.modules.is_empty() && graph.temporal_links.is_empty() {
        lines.push("- No core-loop steps recorded yet — concrete contrasting options and a short completable loop should be playtested before locking genre labels.".to_string());
    }
    for module in &graph.modules {
        lines.push(format!("{step}. **{}** (`{}`): {}", module.name, module.id, module.purpose));
        step += 1;
    }
    for link in &graph.temporal_links {
        lines.push(format!("{step}. `{}` -> `{}` in [{:.1}, {:.1}] ({:?})", link.source_event, link.target_event, link.lower, link.upper, link.kind));
        step += 1;
    }
    lines.push(String::new());
    lines.push("## Mechanics & Systems".to_string());
    lines.push(String::new());
    lines.extend(none_or(dimension_lines(graph, survival)));
    for module in &graph.modules {
        for dec in &module.decisions {
            let sel = dec.selected.as_deref().unwrap_or("UNRESOLVED");
            lines.push(format!("- **{}** [{:?}]: `{sel}`", dec.title, dec.status));
        }
    }
    let tops = top_configuration_lines(graph, 3, survival);
    if !tops.is_empty() {
        lines.push(String::new());
        lines.push("## Leading Option Configurations".to_string());
        lines.push(String::new());
        lines.extend(tops);
    }
    lines.push(String::new());
    lines.push("## Boundary Playtest Scenarios".to_string());
    lines.push(String::new());
    if graph.scenarios.is_empty() {
        lines.push("- No playtest boundary scenario recorded yet — add concrete stuck/failed/timed-out cases where the loop must respond kindly.".to_string());
    } else {
        lines.extend(scenario_lines(graph));
    }
    lines.push(String::new());
    lines.push("## Scope Borders".to_string());
    lines.push(String::new());
    lines.extend(none_or(border_lines(graph)));
    lines.push(String::new());
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

fn render_slides(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> String {
    let mut lines = vec![
        format!("# Assertion-Evidence Slide Plan: {}", graph.title), String::new(),
        "One assertion per slide; evidence and backup live under each claim (Garner & Alley).".to_string(), String::new(),
    ];
    let mut slide = 1usize;
    let push_slide = |lines: &mut Vec<String>, slide: &mut usize, assertion: &str, evidence: &[String], visual: &str, backup: &[String]| {
        lines.push(format!("## Slide {} — {}", *slide, assertion));
        lines.push(String::new());
        lines.push(format!("- **Assertion:** {assertion}"));
        for e in evidence {
            lines.push(format!("- **Evidence:** {e}"));
        }
        lines.push(format!("- **Visual:** {visual}"));
        for b in backup {
            lines.push(format!("- **Backup / Q&A:** {b}"));
        }
        lines.push(String::new());
        *slide += 1;
    };
    let opening = if graph.vision_statement.is_empty() { graph.title.clone() } else { graph.vision_statement.clone() };
    push_slide(&mut lines, &mut slide, &truncate_words(&opening, 140), &dimension_lines(graph, survival), "Title visual + one-line takeaway", &[]);
    for module in graph.modules.iter().take(6) {
        let mut evidence: Vec<String> = Vec::new();
        if !module.aggregate_summary.is_empty() {
            evidence.push(format!("{}: {}", module.name, module.aggregate_summary));
        }
        for arg in &module.arguments {
            if !is_provisional_border_reject(graph, &arg.claim) {
                evidence.push(format!("Claim: {}", arg.claim));
            }
        }
        for dec in &module.decisions {
            evidence.push(format!("Decision [{:?}] {} = {}", dec.status, dec.title, dec.selected.as_deref().unwrap_or("UNRESOLVED")));
        }
        let backup: Vec<String> = module.arguments.iter().flat_map(|a| a.undercutters.iter().cloned()).collect();
        push_slide(
            &mut lines, &mut slide,
            &truncate_words(&module.purpose, 140),
            &evidence,
            "Diagram or table for this subsystem / section",
            &backup,
        );
    }
    let mut constraint_backup: Vec<String> = graph.scenarios.iter().filter(|s| !(s.context == "Explicitly rejected candidate" && is_provisional_border_reject(graph, &s.stimulus))).map(|s| format!("Scenario {}: {} -> {}", s.id, s.stimulus, s.expected_outcome)).collect();
    constraint_backup.extend(graph.check_resource_borders());
    push_slide(
        &mut lines, &mut slide,
        "Constraints, vetoes and gates bound what we can claim",
        &border_lines(graph),
        "Border / budget chart with hard caps marked",
        &constraint_backup,
    );
    let mut closing_backup: Vec<String> = Vec::new();
    for module in &graph.modules {
        for arg in &module.arguments {
            closing_backup.extend(arg.undercutters.iter().map(|u| format!("Undercutter to answer live: {u}")));
        }
    }
    push_slide(
        &mut lines, &mut slide,
        "Decision requested and next gated steps",
        &top_configuration_lines(graph, 1, survival),
        "Decision box + gated timeline",
        &closing_backup,
    );
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

fn render_spec(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> String {
    let mut lines = vec![
        format!("# System Specification: {}", graph.title), String::new(),
        format!("- **Domain:** `{}` | **Phase:** `{:?}`", graph.domain_id, graph.phase),
    ];
    lines.push(String::new());
    lines.push("## 1. Vision & Scope".to_string());
    lines.push(String::new());
    lines.push(if graph.vision_statement.is_empty() { "No vision statement recorded.".to_string() } else { graph.vision_statement.clone() });
    if !graph.non_goals.is_empty() {
        lines.push(String::new());
        lines.push("### Non-Goals".to_string());
        for ng in &graph.non_goals { lines.push(format!("- {ng}")); }
    }
    lines.push(String::new());
    lines.push("## 2. Requirements & Resource Borders".to_string());
    lines.push(String::new());
    lines.extend(none_or(border_lines(graph)));
    for w in graph.check_resource_borders() {
        lines.push(format!("- WARNING: {w}"));
    }
    lines.push(String::new());
    lines.push("## 3. Architecture (Modules & Seams)".to_string());
    lines.push(String::new());
    if graph.modules.is_empty() {
        lines.push("- No modules recorded yet.".to_string());
    }
    for module in &graph.modules {
        lines.push(format!("### {} (`{}`)", module.name, module.id));
        lines.push(format!("*{}*", module.purpose));
        if !module.aggregate_summary.is_empty() {
            lines.push(format!("- **Interface Summary:** {}", module.aggregate_summary));
        }
        for dec in &module.decisions {
            lines.push(format!("- **Decision [{:?}] {}:** `{}`", dec.status, dec.title, dec.selected.as_deref().unwrap_or("UNRESOLVED")));
        }
        for arg in &module.arguments {
            if is_provisional_border_reject(graph, &arg.claim) {
                continue;
            }
            lines.push(format!("- **Assertion:** {}", arg.claim));
        }
        lines.push(String::new());
    }
    for seam in &graph.seams {
        lines.push(format!("- **Seam `{}`** ({} <-> {}): {} [{:?}]", seam.id, seam.source_module_id, seam.target_module_id, seam.interface_contract, seam.coupling_strength));
    }
    lines.push(String::new());
    lines.push("## 4. Recommended Configuration".to_string());
    lines.push(String::new());
    lines.extend(none_or(top_configuration_lines(graph, 3, survival)));
    lines.push(String::new());
    lines.push("## 5. Morphological Options".to_string());
    lines.push(String::new());
    lines.extend(none_or(dimension_lines(graph, survival)));
    lines.push(String::new());
    lines.push("## 6. Acceptance Scenarios".to_string());
    lines.push(String::new());
    lines.extend(none_or(scenario_lines(graph)));
    lines.push(String::new());
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

fn render_decision(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> String {
    let mut lines = vec![
        format!("# Decision Memo: {}", graph.title), String::new(),
        format!("- **Domain:** `{}` | **Phase:** `{:?}`", graph.domain_id, graph.phase),
    ];
    if !graph.vision_statement.is_empty() {
        lines.push(String::new());
        lines.push(graph.vision_statement.clone());
    }
    lines.push(String::new());
    lines.push("## Recommendation".to_string());
    lines.push(String::new());
    let tops = top_configuration_lines(graph, 3, survival);
    if tops.is_empty() {
        let locked: Vec<String> = graph.morphology_commitments.locked.iter().map(|(d, o)| format!("{d}={o}")).collect();
        if locked.is_empty() {
            lines.push("- No recommendation is locked yet; the synthesis below records what is settled and what remains open.".to_string());
        } else {
            lines.push(format!("- Locked commitments: {}", locked.join(" | ")));
        }
    } else {
        lines.extend(tops);
    }
    lines.push(String::new());
    lines.push("## Rationale & Constraint Checks".to_string());
    lines.push(String::new());
    lines.extend(none_or(border_lines(graph)));
    for w in graph.check_resource_borders() {
        lines.push(format!("- WARNING: {w}"));
    }
    lines.extend(scenario_lines(graph));
    lines.push(String::new());
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

fn render_custom(graph: &ProspectGraph, label: &str, survival: Option<&MorphologicalPropagationResult>) -> String {
    let mut lines = vec![
        format!("# {}: {}", label, graph.title), String::new(),
        format!("- **Format:** `{label}` | **Domain:** `{}` | **Phase:** `{:?}`", graph.domain_id, graph.phase),
    ];
    if !graph.vision_statement.is_empty() {
        lines.push(String::new());
        lines.push("## Overview".to_string());
        lines.push(String::new());
        lines.push(graph.vision_statement.clone());
    }
    lines.push(String::new());
    lines.push("## Recommended Configuration".to_string());
    lines.push(String::new());
    lines.extend(none_or(top_configuration_lines(graph, 3, survival)));
    lines.push(String::new());
    lines.push("## Constraints & Veto Checks".to_string());
    lines.push(String::new());
    lines.extend(none_or(border_lines(graph)));
    lines.extend(scenario_lines(graph));
    lines.push(String::new());
    lines.push("## Details".to_string());
    lines.push(String::new());
    lines.extend(dimension_lines(graph, survival));
    for module in &graph.modules {
        lines.push(format!("- **{}** (`{}`): {}", module.name, module.id, module.purpose));
        for dec in &module.decisions {
            lines.push(format!("  - Decision [{:?}] {} = `{}`", dec.status, dec.title, dec.selected.as_deref().unwrap_or("UNRESOLVED")));
        }
    }
    lines.push(String::new());
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

/// Board view for the Task-3 clean exporters: the graph's own board
/// when populated, otherwise a derived view synced from the graph
/// (legacy graphs / fixtures without board state still export fully).
struct BoardView {
    nodes: Vec<BoardNode>,
    edges: Vec<BoardEdge>,
}

/// Full source texts on the graph that a legacy truncated board
/// detail may be a cut-down form of (reaudit #7): scenario stimuli /
/// outcomes, argument claims, grounds, warrants and undercutters,
/// module purposes and aggregate summaries, border labels, non-goals
/// and ordered-check text.
fn fuller_source_candidates(graph: &ProspectGraph) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |t: &str| {
        let t = t.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    };
    for sc in &graph.scenarios {
        push(&sc.stimulus);
        push(sc.expected_outcome.strip_prefix("Do not use: ").unwrap_or(&sc.expected_outcome));
        push(sc.expected_outcome.strip_prefix("Veto \u{2014} must hold:").unwrap_or(&sc.expected_outcome).trim());
    }
    for module in &graph.modules {
        let purpose = module.purpose.trim();
        push(purpose.strip_prefix(&format!("{} :: ", module.name.trim())).unwrap_or(purpose));
        push(&module.aggregate_summary);
        for arg in &module.arguments {
            push(&arg.claim);
            for ground in &arg.grounds {
                push(ground);
            }
            push(&arg.warrant);
            for undercutter in &arg.undercutters {
                push(undercutter);
            }
        }
        for dec in &module.decisions {
            push(&dec.title);
            push(&dec.rationale);
            if let Some(veto) = &dec.veto_condition {
                push(veto);
            }
        }
    }
    for border in &graph.resource_borders {
        push(&border.label);
    }
    for non_goal in &graph.non_goals {
        push(non_goal);
    }
    for check in &graph.ordered_checks {
        push(&check.label);
        push(&check.rationale);
    }
    out
}

/// The fuller source text a marker-truncated fragment was cut from,
/// when the graph still carries one: a candidate whose text extends
/// the fragment's final partial word. Candidates that are themselves
/// the same (or a shorter) truncation never win.
fn find_fuller_source<'a>(candidates: &'a [(String, String)], truncated: &str) -> Option<&'a str> {
    if !has_truncation_marker(truncated) {
        return None;
    }
    fn norm(s: &str) -> String {
        clean_text(s).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
    }
    let core = norm(truncation_core(truncated));
    let i = core.rfind(' ')?;
    let (core_no_last, partial) = (&core[..i], &core[i + 1..]);
    if partial.is_empty() {
        return None;
    }
    let mut best: Option<(&str, usize)> = None;
    for (raw, cand_norm) in candidates {
        let cand_core = norm(truncation_core(cand_norm));
        if !cand_core.starts_with(core_no_last) {
            continue;
        }
        let rest = cand_core[core_no_last.len()..].trim_start();
        if !rest.starts_with(partial) {
            continue;
        }
        let score = if cand_core.len() > core.len() || (!has_truncation_marker(cand_norm) && cand_core == core) {
            cand_core.len()
        } else {
            continue;
        };
        if best.is_none_or(|(_, s)| score > s) {
            best = Some((raw.as_str(), score));
        }
    }
    best.map(|(raw, _)| raw)
}

/// Fuller source candidates with their normalized forms, for
/// [`enrich_legacy_text`] (shared by the export board view and by
/// board sync, which must recover fuller sources before it trims
/// legacy fragments — reaudit R5).
pub(crate) fn fuller_source_candidates_normalized(graph: &ProspectGraph) -> Vec<(String, String)> {
    fuller_source_candidates(graph)
        .into_iter()
        .map(|raw| {
            let norm = clean_text(&raw).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
            (raw, norm)
        })
        .collect()
}

/// Prefer the graph's full source text over a legacy mid-word
/// truncation, segment by segment. Segments without an explicit
/// truncation marker (authored text) are never touched.
pub(crate) fn enrich_legacy_text(text: &str, candidates: &[(String, String)]) -> String {
    if let Some(full) = find_fuller_source(candidates, text) {
        return full.trim().to_string();
    }
    let parts: Vec<String> = text
        .split(" \u{2014} ")
        .map(|part| {
            part.split(';')
                .map(|seg| match find_fuller_source(candidates, seg) {
                    Some(full) => full.trim().to_string(),
                    None => seg.to_string(),
                })
                .collect::<Vec<_>>()
                .join(";")
        })
        .collect();
    parts.join(" \u{2014} ")
}

fn board_view(graph: &ProspectGraph) -> BoardView {
    let mut view = if !graph.board_nodes.is_empty() {
        BoardView { nodes: graph.board_nodes.clone(), edges: graph.board_edges.clone() }
    } else {
        let mut derived = graph.clone();
        crate::elicitation::sync_board_from_graph(&mut derived);
        BoardView { nodes: derived.board_nodes, edges: derived.board_edges }
    };
    // Round-2 P1-4: declined/provisional border rejections must never
    // render as raw-snake_case Ruled-out Ideas, even from a board
    // synced before the fix.
    let border_ids: BTreeSet<String> = graph.resource_borders.iter().map(|b| b.id.clone()).chain(graph.declined_border_ids.iter().cloned()).collect();
    view.nodes.retain(|n| !(n.kind == BoardNodeKind::Idea && crate::elicitation::board_is_provisional_border_reject(&n.text, &border_ids)));
    // T6 audit finding 7: probe-sourced check stickies minted from
    // answered replies (before the sync fix) must not render as open
    // tasks in exports. Eligibility is recomputed from the recorded
    // probe response, so stored boards clean up at export time.
    view.nodes.retain(|n| {
        if n.kind != BoardNodeKind::Check {
            return true;
        }
        let Some(source) = n.source_ref.as_deref() else { return true };
        let Some(rest) = source.strip_prefix("probe:") else { return true };
        let Some(idx) = rest.rsplit(':').next().and_then(|s| s.parse::<usize>().ok()) else { return true };
        graph.probe_history.get(idx).is_none_or(crate::elicitation::probe_response_is_open_check)
    });
    // Reaudit #7: legacy stored board text cut mid-word by older
    // truncation paths prefers the graph's full source text when one
    // survives; otherwise the export trims at a word boundary.
    {
        let candidates = fuller_source_candidates_normalized(graph);
        for node in &mut view.nodes {
            // Only derived notes carry legacy truncations; authored
            // (manual / source-less) details are never rewritten.
            if !node.source_ref.as_deref().is_some_and(|s| !s.starts_with("manual:")) {
                continue;
            }
            node.text = enrich_legacy_text(&node.text, &candidates);
            node.detail = enrich_legacy_text(&node.detail, &candidates);
        }
    }
    let live: BTreeSet<&str> = view.nodes.iter().map(|n| n.id.as_str()).collect();
    view.edges.retain(|e| live.contains(e.a.as_str()) && live.contains(e.b.as_str()));
    view
}

/// Board-node state for a check label, when a check sticky represents
/// an ordered-check step (Round-2 P2-1).
fn board_check_state_by_label(view: &BoardView) -> BTreeMap<String, BoardNodeState> {
    view.nodes
        .iter()
        .filter(|n| n.kind == BoardNodeKind::Check)
        .map(|n| (norm_label(&n.text), n.state))
        .collect()
}

fn board_title(graph: &ProspectGraph) -> String {
    // Gate 5 #10: one title policy shared with Studio's local report —
    // a default "Prospector Session" title shows the stated goal.
    let title = graph.title.trim();
    let vision = graph.vision_statement.trim();
    let raw = if title == "Prospector Session" && !vision.is_empty() {
        vision
    } else if title.is_empty() {
        "Untitled board"
    } else {
        title
    };
    clean_text(raw)
}

/// Whether a text/segment ends with an explicit truncation marker
/// (`\u{2026}` or `...`). Only marker-carrying segments may be treated
/// as truncated forms of a fuller segment (reaudit N6): a complete
/// authored instruction that happens to be a prefix of another
/// (`Call Jo` vs `Call Jordan`) is NOT a truncation.
pub(crate) fn has_truncation_marker(s: &str) -> bool {
    let t = s.trim_end();
    t.ends_with('\u{2026}') || t.ends_with("...")
}

/// The segment text without its trailing truncation marker.
pub(crate) fn truncation_core(s: &str) -> &str {
    let mut t = s.trim_end();
    loop {
        if let Some(rest) = t.strip_suffix('\u{2026}') {
            t = rest.trim_end();
        } else if let Some(rest) = t.strip_suffix("...") {
            t = rest.trim_end();
        } else {
            return t;
        }
    }
}

/// End a legacy fragment (already cut mid-word and marked with `\u{2026}`
/// by an older stored-truncation path) at a word boundary: drop the
/// marker and the partial final word. A marker separated from the last
/// word by whitespace already sits at a boundary, so only the marker
/// is dropped. Text without a marker is returned verbatim.
pub(crate) fn trim_legacy_fragment(s: &str) -> String {
    let t = s.trim();
    if !has_truncation_marker(t) {
        return t.to_string();
    }
    if t.ends_with(" \u{2026}") || t.ends_with(" ...") {
        return truncation_core(t).trim().to_string();
    }
    let core = truncation_core(t);
    match core.rfind(|c: char| c.is_whitespace()) {
        Some(i) => core[..i].trim_end_matches([';', ':', ',', '\u{2014}', '\u{2013}', '-']).trim().to_string(),
        None => String::new(),
    }
}

/// Apply [`trim_legacy_fragment`] to every `;` / ` \u{2014} ` segment of a
/// stored detail, dropping segments that become empty.
pub(crate) fn clean_legacy_fragments(s: &str) -> String {
    let parts: Vec<String> = s
        .split(" \u{2014} ")
        .map(|part| {
            part.split(';')
                .map(trim_legacy_fragment)
                .filter(|seg| !seg.is_empty())
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" \u{2014} ")
}

/// Scrub solver-internal terms from user-facing text (reaudit #7):
/// whole-word, case-preserving replacements only.
pub(crate) fn scrub_internal_terms(s: &str) -> String {
    const REPLACEMENTS: &[(&str, &str)] = &[
        ("hard border(s)", "limit(s)"),
        ("hard borders", "limits"),
        ("hard border", "limit"),
        ("archetypes", "options"),
        ("archetype", "option"),
    ];
    let mut out = s.to_string();
    for (pattern, replacement) in REPLACEMENTS {
        let lower = out.to_ascii_lowercase();
        let mut rebuilt = String::with_capacity(out.len());
        let mut cursor = 0usize;
        let mut search_from = 0usize;
        while let Some(rel) = lower[search_from..].find(pattern) {
            let start = search_from + rel;
            let end = start + pattern.len();
            let boundary = |b: Option<u8>| b.is_none_or(|c| !(c as char).is_ascii_alphabetic());
            if boundary(out.as_bytes()[..start].last().copied()) && boundary(out.as_bytes().get(end).copied()) {
                rebuilt.push_str(&out[cursor..start]);
                let matched = &out[start..end];
                let cased = if matched.chars().all(|c| !c.is_ascii_lowercase()) && matched.chars().any(|c| c.is_ascii_alphabetic()) {
                    replacement.to_ascii_uppercase()
                } else if matched.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    let mut chars = replacement.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                } else {
                    replacement.to_string()
                };
                rebuilt.push_str(&cased);
                cursor = end;
            }
            search_from = end;
        }
        rebuilt.push_str(&out[cursor..]);
        out = rebuilt;
    }
    out
}

/// Deduped detail body for export: segments split on ` \u{2014} ` and
/// `;`, dropping any segment that repeats the note text or another
/// segment, and keeping only the fullest form when one segment is the
/// explicitly truncated (`\u{2026}`-marked) form of another. Stored
/// board notes synced before the elicitation-side fix repeat the
/// assumption (the note text) at the head of the detail and repeat the
/// action once truncated and once full (audit finding 7). A plain
/// prefix relationship WITHOUT a truncation marker is never treated
/// as duplication (reaudit N6): authored details survive verbatim.
pub(crate) fn dedupe_detail_body(text: &str, body: &str) -> String {
    fn norm(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
    }
    fn core(s: &str) -> &str {
        truncation_core(s)
    }
    let text_norm = norm(text);
    let mut parts: Vec<Vec<String>> = body
        .split(" \u{2014} ")
        .map(|p| p.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .collect();
    let norms: Vec<Vec<String>> = parts.iter().map(|p| p.iter().map(|s| norm(s)).collect()).collect();
    let mut drop_sub: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (pi, part_norms) in norms.iter().enumerate() {
        for (si, sn) in part_norms.iter().enumerate() {
            let sc = core(sn);
            if sn.is_empty() || *sn == text_norm || (has_truncation_marker(sn) && text_norm.starts_with(sc) && sc.chars().count() >= 12) {
                drop_sub.insert((pi, si));
                continue;
            }
            for (pj, other_norms) in norms.iter().enumerate() {
                for (sj, on) in other_norms.iter().enumerate() {
                    if (pj, sj) <= (pi, si) {
                        continue;
                    }
                    let oc = core(on);
                    let dup = *on == *sn;
                    let truncated_of_other = has_truncation_marker(sn) && !sc.is_empty() && oc.len() > sc.len() && oc.starts_with(sc);
                    let other_truncated_of_this = has_truncation_marker(on) && !oc.is_empty() && sc.len() > oc.len() && sc.starts_with(oc);
                    if dup || truncated_of_other {
                        drop_sub.insert((pi, si));
                    } else if other_truncated_of_this {
                        drop_sub.insert((pj, sj));
                    }
                }
            }
        }
    }
    let mut kept_parts: Vec<String> = Vec::new();
    for (pi, part) in parts.iter_mut().enumerate() {
        let subs: Vec<String> = part
            .iter()
            .enumerate()
            .filter(|(si, _)| !drop_sub.contains(&(pi, *si)))
            .map(|(_, s)| s.clone())
            .collect();
        if !subs.is_empty() {
            kept_parts.push(subs.join("; "));
        }
    }
    kept_parts.join(" \u{2014} ")
}

/// Byte length of the case-insensitive `text` prefix of `detail`,
/// when `detail` starts with `text` (per-character lowercase, so a
/// character whose lowercase expands cannot shift the boundary).
fn case_insensitive_prefix_len(detail: &str, text: &str) -> Option<usize> {
    if text.is_empty() {
        return None;
    }
    let mut len = 0usize;
    let mut chars = detail.chars();
    for tc in text.chars() {
        let dc = chars.next()?;
        if !dc.to_lowercase().eq(tc.to_lowercase()) {
            return None;
        }
        len += dc.len_utf8();
    }
    Some(len)
}

/// Whether the text following a repeated title is a complete
/// delimiter (`:` / `;` / ` \u{2014} `, allowing the spaces around
/// `::`/`:`/`;`/`\u{2014}` that generated repetitions carry) or the
/// end of the detail. A title that is merely the first letters of a
/// longer authored word (`Call Jo` of `Call Jordan`, `Book` of
/// `Bookkeeping`, `Water` of `Waterproof`) is followed by a letter,
/// never a delimiter — reaudit R4.
pub(crate) fn has_complete_title_delimiter(rest: &str) -> bool {
    if rest.is_empty() {
        return true;
    }
    let after = rest.trim_start_matches([' ', '\t']);
    if after.is_empty() {
        return true;
    }
    if after.starts_with(':') || after.starts_with(';') {
        return true;
    }
    if let Some(em_rest) = after.strip_prefix('\u{2014}') {
        return em_rest.is_empty() || em_rest.starts_with([' ', '\t']);
    }
    false
}

fn board_node_line(node: &BoardNode) -> String {
    // Legacy mid-word fragments only exist on derived notes; authored
    // details export verbatim (reaudit N6).
    let derived = node.source_ref.as_deref().is_some_and(|s| !s.starts_with("manual:"));
    let text = if derived { trim_legacy_fragment(&clean_text(node.text.trim())) } else { clean_text(node.text.trim()) };
    let detail_raw = node.detail.trim();
    // Gate 5 #10: a detail that only repeats the note (or the
    // synthesized "To verify: <note>" warrant detail) is suppressed.
    if detail_raw.is_empty() {
        return text;
    }
    let detail = clean_text(detail_raw);
    if detail.is_empty() || detail == text || detail == format!("To verify: {text}") {
        return text;
    }
    // The detail of a pre-fix synced warrant note restates the whole
    // note text at its head; strip that repetition (case-insensitive)
    // before deduping the remaining segments — but only when the
    // title is followed by a complete delimiter (`:` / ` \u{2014} ` /
    // `;` / end of text), i.e. a known generated repetition. An
    // authored detail that merely starts with the title's letters
    // (`Call Jordan` for title `Call Jo`) survives verbatim (reaudit
    // R4; the N6 `Call Jo; Call Jordan; order labels` instruction).
    let mut body: &str = &detail;
    if let Some(prefix_len) = case_insensitive_prefix_len(&detail, &text) {
        let rest = &detail[prefix_len..];
        if has_complete_title_delimiter(rest) {
            body = rest;
        }
    }
    let body = body.trim_start_matches(|c: char| matches!(c, ';' | '\u{2014}' | '\u{2013}' | '-' | ':') || c.is_whitespace());
    if body.is_empty() {
        return text;
    }
    // Legacy stored fragments that survived dedupe (no fuller form
    // anywhere on the graph) end at a word boundary, never mid-word.
    let deduped = dedupe_detail_body(&text, body);
    let deduped = if derived { clean_legacy_fragments(&deduped) } else { deduped };
    if deduped.is_empty() {
        text
    } else {
        format!("{text} \u{2014} {deduped}")
    }
}

fn board_items(view: &BoardView, pred: impl Fn(&BoardNode) -> bool) -> Vec<String> {
    view.nodes.iter().filter(|n| pred(n)).map(board_node_line).collect()
}

fn board_connections(view: &BoardView) -> Vec<String> {
    let text_of = |id: &str| view.nodes.iter().find(|n| n.id == id).map(|n| clean_text(n.text.trim()));
    let mut out = Vec::new();
    for edge in &view.edges {
        if let (Some(a), Some(b)) = (text_of(&edge.a), text_of(&edge.b)) {
            out.push(format!("{a} \u{2192} {} \u{2192} {b}", edge.kind.label()));
        }
    }
    out
}

/// Gate 5 #9: the export's `Conflicts to resolve` covers board edge
/// conflicts AND live solver conflicts (budget/limit overruns, schedule
/// windows, rule/choice collisions) in plain language — the same set
/// Studio shows on the board, so a Finish never hides an active overrun.
fn board_conflicts_for(graph: &ProspectGraph, view: &BoardView) -> Vec<String> {
    let mut tmp = graph.clone();
    if graph.board_nodes.is_empty() && !view.nodes.is_empty() {
        tmp.board_nodes = view.nodes.clone();
        tmp.board_edges = view.edges.clone();
    }
    let diagnostics = crate::workspace_solver::WorkspaceSolver::new().analyze(&tmp);
    plain_conflict_lines(&tmp, &diagnostics)
}

const TOKEN_WORDS: &[(&str, &str)] = &[
    ("lora", "LoRa"), ("ble", "BLE"), ("wifi", "Wi-Fi"), ("lipo", "LiPo"), ("lifepo4", "LiFePO4"),
    ("socl2", "Li-SOCl2"), ("lisocl2", "Li-SOCl2"), ("li", "Li"), ("cr2032", "CR2032"),
    ("ip67", "IP67"), ("ip65", "IP65"), ("mah", "mAh"), ("ui", "UI"),
];

/// `premium_hall` -> `Premium hall` (mirrors Studio's `prettyPhrase`).
pub fn pretty_phrase(s: &str) -> String {
    s.split(['_', '-'])
        .filter(|p| !p.is_empty())
        .enumerate()
        .map(|(i, p)| {
            let low = p.to_lowercase();
            if let Some((_, word)) = TOKEN_WORDS.iter().find(|(k, _)| *k == low) {
                return (*word).to_string();
            }
            if p.chars().all(|c| c.is_ascii_digit()) {
                return p.to_string();
            }
            if i == 0 {
                let mut chars = low.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            } else {
                low
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_class_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Strip internal micro-DSL segment markers (`spike:`/`verify:`/
/// `mitigation:`) at segment starts (start of text, or after `;`/`\u{2014}`/
/// `\u{2013}`), keeping the action text that follows them. Board notes
/// synced before the elicitation-side fix can still carry these markers
/// in their stored text/detail (audit finding 7).
pub(crate) fn strip_internal_markers(s: &str) -> String {
    const MARKERS: &[&str] = &["spike:", "verify:", "mitigation:"];
    let lower = s.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < s.len() {
        let matched = MARKERS.iter().find(|m| bytes[i..].starts_with(m.as_bytes())).map(|m| m.len());
        if let Some(mlen) = matched {
            // "Empirical spike: ..." (a generated undercutter prefix)
            // loses both the adjective and the marker.
            let trimmed_end = out.trim_end();
            if trimmed_end.len() >= 9 && trimmed_end[trimmed_end.len() - 9..].eq_ignore_ascii_case("empirical") {
                let cut = trimmed_end.len() - 9;
                out.truncate(cut);
                i += mlen;
                while i < s.len() && s.as_bytes()[i] == b' ' {
                    i += 1;
                }
                continue;
            }
            let prev = out.chars().rev().find(|c| !c.is_whitespace());
            if matches!(prev, None | Some(';') | Some('\u{2014}') | Some('\u{2013}')) {
                i += mlen;
                while i < s.len() && s.as_bytes()[i] == b' ' {
                    i += 1;
                }
                continue;
            }
        }
        let ch_len = s[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        out.push_str(&s[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Humanize identifier-like tokens for people (mirrors Studio's
/// `cleanText`): `dim=opt` pairs become `Dim = Opt`, and bare
/// `snake_case` words become `Snake case`.
pub fn clean_text(s: &str) -> String {
    let stripped = strip_internal_markers(s);
    let s: &str = &stripped;
    // Pass 1: ([A-Za-z][A-Za-z0-9_-]*)=([A-Za-z0-9][A-Za-z0-9_-]*)
    let chars: Vec<char> = s.chars().collect();
    let mut pass1 = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_alphabetic() {
            let mut j = i;
            while j < chars.len() && is_class_char(chars[j]) {
                j += 1;
            }
            if j < chars.len() && chars[j] == '=' && j + 1 < chars.len() && chars[j + 1].is_ascii_alphanumeric() {
                let mut k = j + 1;
                while k < chars.len() && is_class_char(chars[k]) {
                    k += 1;
                }
                let lhs: String = chars[i..j].iter().collect();
                let rhs: String = chars[j + 1..k].iter().collect();
                pass1.push_str(&pretty_phrase(&lhs));
                pass1.push_str(" = ");
                pass1.push_str(&pretty_phrase(&rhs));
                i = k;
                continue;
            }
        }
        pass1.push(chars[i]);
        i += 1;
    }
    // Pass 2: whole ASCII words matching [a-z][a-z0-9]*(_[a-z0-9]+)+
    let is_snake = |w: &str| {
        let b = w.as_bytes();
        if b.is_empty() || !b[0].is_ascii_lowercase() || !w.contains('_') || w.ends_with('_') || w.contains("__") {
            return false;
        }
        w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    let mut out = String::with_capacity(pass1.len());
    let mut word = String::new();
    for c in pass1.chars() {
        if is_word_char(c) {
            word.push(c);
        } else {
            if !word.is_empty() {
                out.push_str(&if is_snake(&word) { pretty_phrase(&word) } else { std::mem::take(&mut word) });
                word.clear();
            }
            out.push(c);
        }
    }
    if !word.is_empty() {
        out.push_str(&if is_snake(&word) { pretty_phrase(&word) } else { word });
    }
    scrub_internal_terms(&out)
}

/// Plain-language text with solver jargon removed (Studio `sanitizePlain`).
fn plain_text(s: &str) -> String {
    let mut out = clean_text(s);
    for w in ["ResourceBorder", "MorphologyLock", "QuickXplain", "STNU", "CrossConsistency"] {
        out = out.replace(w, "");
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn group_thousands(int_part: &str) -> String {
    let (sign, digits) = match int_part.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", int_part),
    };
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

/// en-US number with grouping and at most two decimals (Studio `fmtNum`).
pub fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    if v.fract() == 0.0 {
        return group_thousands(&format!("{v:.0}"));
    }
    let fixed = format!("{v:.2}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    match trimmed.split_once('.') {
        Some((int_part, frac)) => format!("{}.{frac}", group_thousands(int_part)),
        None => group_thousands(trimmed),
    }
}

fn fmt_amount(v: f64, unit: &str) -> String {
    let u = unit.trim();
    let n = fmt_num(v);
    if n.is_empty() {
        return String::new();
    }
    let lower = u.to_ascii_lowercase();
    if lower.contains("usd") || lower.contains("dollar") || u.contains('$') {
        format!("${n}")
    } else if u.is_empty() {
        n
    } else {
        format!("{n} {}", clean_text(u))
    }
}

fn border_haystack(b: &crate::workspace_solver::BorderStatus) -> String {
    format!("{} {} {}", b.unit, b.label, b.id).to_ascii_lowercase()
}

fn border_is_money(b: &crate::workspace_solver::BorderStatus) -> bool {
    let h = border_haystack(b);
    ["usd", "dollar", "$", "budget", "cost", "bom"].iter().any(|k| h.contains(k))
}

fn border_is_time(b: &crate::workspace_solver::BorderStatus) -> bool {
    let h = border_haystack(b);
    ["week", "day", "month", "hour", "minute", "schedule", "deadline", "timeline", "horizon", "milestone"].iter().any(|k| h.contains(k))
}

fn border_pretty(b: &crate::workspace_solver::BorderStatus) -> String {
    let cleaned = clean_text(&b.label);
    let cut = cleaned.split_once("<=").map(|(head, _)| head).unwrap_or(&cleaned);
    let t = cut.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() { pretty_phrase(if b.id.is_empty() { "limit" } else { &b.id }) } else { t }
}

fn border_effective_limit(b: &crate::workspace_solver::BorderStatus) -> f64 {
    if b.hard_limit { b.ceiling } else { b.stretch_ceiling.unwrap_or(b.ceiling) }
}

/// Plain-language conflicts for the board exports (Gate 5 #9/#14/#15).
/// Mirrors Studio's `allConflicts` set so the board, the Finish draft
/// status, the local report and the compiled Markdown always agree.
pub fn plain_conflict_lines(graph: &ProspectGraph, diag: &WorkspaceDiagnostics) -> Vec<String> {
    use crate::workspace_solver::BorderState;
    let mut out: Vec<String> = Vec::new();
    let push = |out: &mut Vec<String>, line: String| {
        if !line.trim().is_empty() && !out.contains(&line) {
            out.push(line);
        }
    };
    // 1. Board edge conflicts, keyed by relation + endpoint ids.
    let mut seen_edges: BTreeSet<(String, String, String)> = BTreeSet::new();
    for edge in &graph.board_edges {
        let kind = format!("{:?}", edge.kind);
        let key = if edge.kind == crate::models::BoardEdgeKind::Clash {
            (kind, edge.a.clone().min(edge.b.clone()), edge.a.clone().max(edge.b.clone()))
        } else {
            (kind, edge.a.clone(), edge.b.clone())
        };
        if !seen_edges.insert(key) {
            continue;
        }
        let (Some(a), Some(b)) = (graph.board_node(&edge.a), graph.board_node(&edge.b)) else { continue };
        let active = crate::models::board_node_active;
        match edge.kind {
            crate::models::BoardEdgeKind::Clash if active(a) && active(b) => {
                push(&mut out, format!("\u{201c}{}\u{201d} conflicts with \u{201c}{}\u{201d}", clean_text(a.text.trim()), clean_text(b.text.trim())));
            }
            crate::models::BoardEdgeKind::Need if active(a) && matches!(b.state, BoardNodeState::Park | BoardNodeState::Drop) && edge.a != edge.b => {
                push(&mut out, format!("\u{201c}{}\u{201d} requires set-aside/ruled-out item \u{201c}{}\u{201d}", clean_text(a.text.trim()), clean_text(b.text.trim())));
            }
            _ => {}
        }
    }
    // 2. Resource borders over their limit.
    let mut over_ids: Vec<String> = Vec::new();
    let mut has_time = false;
    for b in &diag.resource_borders {
        let limit0 = if b.state == BorderState::Stretch { b.ceiling } else { border_effective_limit(b) };
        let mut total_draw = b.total_draw;
        let mut state = b.state;
        if !matches!(b.state, BorderState::Overrun | BorderState::TailRisk | BorderState::Stretch) {
            if diag.feasible {
                continue;
            }
            let locked_cost: f64 = graph
                .morphology_commitments
                .option_costs
                .iter()
                .filter(|c| c.border_id == b.id && graph.morphology_commitments.locked.get(&c.dimension) == Some(&c.option))
                .map(|c| c.upper)
                .sum();
            let committed = if locked_cost > 0.0 { locked_cost + b.fixed_draw } else { 0.0 };
            if committed <= limit0 {
                continue;
            }
            total_draw = committed;
            state = BorderState::Overrun;
        }
        over_ids.push(b.id.clone());
        let limit = if state == BorderState::Stretch { b.ceiling } else { border_effective_limit(b) };
        let committed = if total_draw > 0.0 {
            total_draw
        } else if b.total_lower > 0.0 {
            b.total_lower
        } else if b.state == state {
            b.exact_minimum_ceiling.unwrap_or(limit)
        } else {
            total_draw
        };
        let time = border_is_time(b);
        if time {
            has_time = true;
        }
        let label_or_id = if b.label.is_empty() { b.id.to_ascii_lowercase() } else { b.label.to_ascii_lowercase() };
        let noun = if border_is_money(b) && label_or_id.contains("budget") { "Budget".to_string() } else { border_pretty(b) };
        let line = if time {
            format!("Timeline exceeds deadline ({} committed vs {} limit)", fmt_amount(committed, &b.unit), fmt_amount(limit, &b.unit))
        } else {
            format!("{noun} limit exceeded ({} committed vs {} limit)", fmt_amount(committed, &b.unit), fmt_amount(limit, &b.unit))
        };
        push(&mut out, line);
    }
    // 3. Other solver conflicts (rules, locks, nogoods ...), keyed by members.
    let mut seen_members: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut time_conflict = false;
    if !diag.feasible {
        for c in &diag.conflicts {
            let ids: Vec<&str> = c.members.iter().map(|m| m.id.as_str()).collect();
            if !ids.is_empty() && ids.iter().all(|id| id.starts_with("board:")) {
                continue;
            }
            if !ids.is_empty() && ids.iter().all(|id| id.starts_with("time:")) {
                time_conflict = true;
                continue;
            }
            if ids.iter().any(|id| id.strip_prefix("cap:").is_some_and(|bid| over_ids.iter().any(|o| o == bid))) {
                continue;
            }
            let mut key: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
            key.sort();
            if !seen_members.insert(key) {
                continue;
            }
            let labels: Vec<String> = c.members.iter().filter(|m| !m.id.0.starts_with("board:")).map(|m| plain_text(&m.label)).filter(|l| !l.is_empty()).collect();
            if labels.is_empty() {
                continue;
            }
            push(&mut out, format!("These cannot all hold together: {}", labels.join("; ")));
        }
    }
    // 4. Contradictory schedule windows, in plain words.
    let not_dc = diag.temporal.as_ref().is_some_and(|t| !t.dynamically_controllable);
    if (not_dc || time_conflict) && !has_time {
        push(&mut out, schedule_conflict_text(graph, diag));
    }
    if !diag.feasible && out.is_empty() {
        push(&mut out, "This plan cannot work as drawn \u{2014} something needs to change.".to_string());
    }
    out
}

/// The schedule windows implicated in a temporal conflict (ids of
/// `graph.temporal_links`, in a stable order).
pub fn implicated_temporal_link_ids(graph: &ProspectGraph, diag: &WorkspaceDiagnostics) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut add = |id: &str| {
        if graph.temporal_links.iter().any(|l| l.id == id) && !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
    };
    if !diag.feasible {
        for c in &diag.conflicts {
            for m in &c.members {
                if let Some(id) = m.id.0.strip_prefix("time:") {
                    add(id);
                }
            }
        }
    }
    if let Some(t) = &diag.temporal {
        for s in &t.squeezed_contingencies {
            add(&s.link_id);
        }
        if let Some(cycle) = &t.negative_cycle {
            for l in &graph.temporal_links {
                if cycle.contains(&l.source_event) && cycle.contains(&l.target_event) {
                    add(&l.id);
                }
            }
        }
    }
    ids
}

fn schedule_conflict_text(graph: &ProspectGraph, diag: &WorkspaceDiagnostics) -> String {
    let ids = implicated_temporal_link_ids(graph, diag);
    // Both sides in full: the stated window with its full source label
    // and explicit unit (link ids are slug-truncated at parse time and
    // can end mid-word), versus the deadline border it misses, also
    // with its full label and unit (audit finding 4).
    let mut parts: Vec<String> = ids
        .iter()
        .filter_map(|id| graph.temporal_links.iter().find(|l| &l.id == id))
        .map(|l| {
            // Diagnostics carry the full label + unit (member labels /
            // squeezed contingencies) even when the graph source text
            // is no longer reachable from this graph (reaudit #4):
            // prefer graph source, then the diagnostic member label,
            // then the `__<unit>` id suffix, and only then the slug.
            let member_label = diag.conflicts.iter().flat_map(|c| &c.members).find(|m| m.id.0 == format!("time:{}", l.id)).map(|m| m.label.clone());
            let quoted_label = member_label.as_deref().and_then(|t| {
                let start = t.find('"')?;
                let rest = &t[start + 1..];
                rest.split('"').next().filter(|q| !q.trim().is_empty())
            }).map(str::to_string);
            let label = crate::workspace_solver::temporal_link_source_text(graph, l)
                .map(|t| clean_text(t.trim()))
                .filter(|t| !t.is_empty())
                .or_else(|| quoted_label.map(|t| clean_text(t.trim())))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| pretty_phrase(&l.id));
            let unit_from_label = member_label.as_deref().and_then(|t| {
                let after = t.split("] ").nth(1)?;
                let word: String = after.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
                (!word.is_empty()).then_some(word)
            });
            let unit_from_id = l.id.rsplit("__").next().filter(|suffix| {
                matches!(*suffix, "minutes" | "minute" | "mins" | "min" | "hours" | "hour" | "hrs" | "hr" | "days" | "day" | "weeks" | "week" | "wks" | "wk" | "months" | "month" | "mo" | "years" | "year" | "yrs" | "yr")
            }).map(str::to_string);
            let range = match crate::workspace_solver::temporal_link_unit(graph, l).or(unit_from_label).or(unit_from_id) {
                Some(unit) => format!("{}\u{2013}{} {}", fmt_num(l.lower), fmt_num(l.upper), clean_text(&unit)),
                None => format!("{}\u{2013}{}", fmt_num(l.lower), fmt_num(l.upper)),
            };
            format!(
                "\u{201c}{}\u{201d} ({} to {}: {})",
                label,
                pretty_phrase(&l.source_event),
                pretty_phrase(&l.target_event),
                range
            )
        })
        .collect();
    let mut seen_borders: BTreeSet<String> = BTreeSet::new();
    for c in &diag.conflicts {
        for m in &c.members {
            let rest = m.id.0
                .strip_prefix("time:deadline_bind:")
                .or_else(|| m.id.0.strip_prefix("time:deadline:"));
            let Some(rest) = rest else { continue };
            let border_id = rest.split(':').next().unwrap_or(rest);
            if !seen_borders.insert(border_id.to_string()) {
                continue;
            }
            if let Some(b) = graph.resource_borders.iter().find(|b| b.id == border_id) {
                let label = clean_text(b.label.trim());
                let label = if label.is_empty() { pretty_phrase(&b.id) } else { label };
                let unit = b.unit.trim();
                if unit.is_empty() {
                    parts.push(format!("\u{201c}{}\u{201d} (0\u{2013}{})", label, fmt_num(b.ceiling)));
                } else {
                    parts.push(format!("\u{201c}{}\u{201d} (0\u{2013}{} {})", label, fmt_num(b.ceiling), clean_text(unit)));
                }
            } else if let Some(label) = m.label.split("; deadline ").nth(1).map(str::trim).filter(|t| !t.is_empty()) {
                parts.push(format!("\u{201c}{}\u{201d}", clean_text(label)));
            }
        }
    }
    // No deadline member in the conflict set (e.g. only a board clash
    // plus a squeezed contingency): the synthesized deadline border
    // still names the opposing side in full.
    if seen_borders.is_empty() {
        for synth in crate::workspace_solver::synthesized_deadline_links(graph) {
            let rest = synth.id.strip_prefix("deadline_bind:").or_else(|| synth.id.strip_prefix("deadline:")).unwrap_or(&synth.id);
            let border_id = rest.split(':').next().unwrap_or(rest);
            if !seen_borders.insert(border_id.to_string()) {
                continue;
            }
            if let Some(b) = graph.resource_borders.iter().find(|b| b.id == border_id) {
                let label = clean_text(b.label.trim());
                let label = if label.is_empty() { pretty_phrase(&b.id) } else { label };
                let unit = b.unit.trim();
                if unit.is_empty() {
                    parts.push(format!("\u{201c}{}\u{201d} (0\u{2013}{})", label, fmt_num(b.ceiling)));
                } else {
                    parts.push(format!("\u{201c}{}\u{201d} (0\u{2013}{} {})", label, fmt_num(b.ceiling), clean_text(unit)));
                }
            }
        }
    }
    if parts.is_empty() {
        "The schedule windows on this board can\u{2019}t all be met.".to_string()
    } else {
        format!("Schedule windows can\u{2019}t all be met \u{2014} {}", parts.join(" vs "))
    }
}

fn norm_label(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

/// `To check` lines: open check notes plus the numbered ordered-check
/// sequence (steps already represented by a check note are not repeated
/// as bullets, but the full numbered sequence always appears).
fn board_to_check_lines(graph: &ProspectGraph, view: &BoardView) -> Vec<String> {
    let ordered_labels: BTreeSet<String> = graph.ordered_checks.iter().map(|c| norm_label(&c.label)).collect();
    let mut lines: Vec<String> = view
        .nodes
        .iter()
        .filter(|n| n.kind == BoardNodeKind::Check && n.state == BoardNodeState::Open)
        .filter(|n| !ordered_labels.contains(&norm_label(&n.text)))
        .map(|n| format!("- {}", board_node_line(n)))
        .collect();
    // Round-2 P2-1: an ordered step whose check sticky is Park/Drop
    // belongs in Set aside / Ruled out, not in To check.
    let check_states = board_check_state_by_label(view);
    let mut numbered = 0usize;
    for check in &graph.ordered_checks {
        if check_states.get(&norm_label(&check.label)).is_some_and(|st| *st != BoardNodeState::Open) {
            continue;
        }
        numbered += 1;
        let mut line = format!("{numbered}. {}", clean_text(check.label.trim()));
        if !check.rationale.trim().is_empty() && check.rationale.trim() != check.label.trim() {
            line.push_str(&format!(" \u{2014} {}", clean_text(check.rationale.trim())));
        }
        lines.push(line);
    }
    lines
}

fn push_board_section(lines: &mut Vec<String>, title: &str, items: Vec<String>) {
    if items.is_empty() {
        return;
    }
    lines.push(String::new());
    lines.push(format!("## {title}"));
    lines.push(String::new());
    for item in items {
        lines.push(format!("- {item}"));
    }
}

fn render_decision_note(graph: &ProspectGraph) -> String {
    let view = board_view(graph);
    let mut lines = vec![format!("# {}", board_title(graph))];
    push_board_section(&mut lines, "Conflicts to resolve", board_conflicts_for(graph, &view));
    push_board_section(&mut lines, "Chosen", board_items(&view, |n| n.state == BoardNodeState::Lead));
    push_board_section(&mut lines, "Rules", board_items(&view, |n| n.kind == BoardNodeKind::Rule && n.state == BoardNodeState::Open));
    push_board_section(&mut lines, "Open ideas", board_items(&view, |n| n.kind == BoardNodeKind::Idea && n.state == BoardNodeState::Open));
    push_board_section(&mut lines, "Evidence", board_items(&view, |n| n.kind == BoardNodeKind::Fact && n.state == BoardNodeState::Open));
    let to_check = board_to_check_lines(graph, &view);
    if !to_check.is_empty() {
        lines.push(String::new());
        lines.push("## To check".to_string());
        lines.push(String::new());
        lines.extend(to_check);
    }
    push_board_section(&mut lines, "Set aside", board_items(&view, |n| n.state == BoardNodeState::Park));
    push_board_section(&mut lines, "Ruled out", board_items(&view, |n| n.state == BoardNodeState::Drop));
    push_board_section(&mut lines, "Connections", board_connections(&view));
    finish(lines)
}

fn render_outline(graph: &ProspectGraph) -> String {
    let view = board_view(graph);
    let mut lines = vec![format!("# {}", board_title(graph)), String::new(), "## Outline in board order".to_string(), String::new()];
    let mut ideas: Vec<&BoardNode> = view
        .nodes
        .iter()
        .filter(|n| n.kind == BoardNodeKind::Idea && !matches!(n.state, BoardNodeState::Drop | BoardNodeState::Park))
        .collect();
    ideas.sort_by(|a, b| {
        let row = |n: &BoardNode| (n.y / 90.0).round() as i64;
        row(a).cmp(&row(b)).then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });
    for (idx, node) in ideas.iter().enumerate() {
        lines.push(format!("{}. {}", idx + 1, board_node_line(node)));
    }
    push_board_section(&mut lines, "Conflicts to resolve", board_conflicts_for(graph, &view));
    push_board_section(&mut lines, "Rules", board_items(&view, |n| n.kind == BoardNodeKind::Rule && n.state == BoardNodeState::Open));
    push_board_section(&mut lines, "Evidence", board_items(&view, |n| n.kind == BoardNodeKind::Fact && n.state == BoardNodeState::Open));
    let to_check = board_to_check_lines(graph, &view);
    if !to_check.is_empty() {
        lines.push(String::new());
        lines.push("## To check".to_string());
        lines.push(String::new());
        lines.extend(to_check);
    }
    push_board_section(&mut lines, "Set aside", board_items(&view, |n| n.state == BoardNodeState::Park));
    push_board_section(&mut lines, "Ruled out", board_items(&view, |n| n.state == BoardNodeState::Drop));
    push_board_section(&mut lines, "Connections", board_connections(&view));
    finish(lines)
}

fn render_checklist(graph: &ProspectGraph) -> String {
    let view = board_view(graph);
    let mut lines = vec![format!("# {}", board_title(graph)), String::new(), "## Work to verify".to_string(), String::new()];
    let ordered_labels: BTreeSet<String> = graph.ordered_checks.iter().map(|c| norm_label(&c.label)).collect();
    let check_states = board_check_state_by_label(&view);
    let mut tasks: Vec<String> = Vec::new();
    for check in &graph.ordered_checks {
        if check_states.get(&norm_label(&check.label)).is_some_and(|st| *st != BoardNodeState::Open) {
            continue;
        }
        let mut task = clean_text(check.label.trim());
        if !check.rationale.trim().is_empty() && check.rationale.trim() != check.label.trim() {
            task.push_str(&format!(" \u{2014} {}", clean_text(check.rationale.trim())));
        }
        tasks.push(task);
    }
    for node in &view.nodes {
        if node.kind == BoardNodeKind::Check && node.state == BoardNodeState::Open && !ordered_labels.contains(&norm_label(&node.text)) {
            tasks.push(board_node_line(node));
        }
    }
    if tasks.is_empty() {
        lines.push("No checks recorded.".to_string());
    } else {
        for task in tasks {
            lines.push(format!("- [ ] {task}"));
        }
    }
    push_board_section(&mut lines, "Conflicts to resolve", board_conflicts_for(graph, &view));
    push_board_section(&mut lines, "Chosen", board_items(&view, |n| n.state == BoardNodeState::Lead));
    push_board_section(&mut lines, "Rules", board_items(&view, |n| n.kind == BoardNodeKind::Rule && n.state == BoardNodeState::Open));
    push_board_section(&mut lines, "Open ideas", board_items(&view, |n| n.kind == BoardNodeKind::Idea && n.state == BoardNodeState::Open));
    push_board_section(&mut lines, "Evidence", board_items(&view, |n| n.kind == BoardNodeKind::Fact && n.state == BoardNodeState::Open));
    push_board_section(&mut lines, "Set aside", board_items(&view, |n| n.state == BoardNodeState::Park));
    push_board_section(&mut lines, "Ruled out", board_items(&view, |n| n.state == BoardNodeState::Drop));
    push_board_section(&mut lines, "Connections", board_connections(&view));
    finish(lines)
}

fn render_agent_bundle_markdown(graph: &ProspectGraph, survival: Option<&MorphologicalPropagationResult>) -> String {
    let bundle = compile_agent_bundle(graph);
    let mut lines = vec![
        format!("# Agent Execution Bundle: {}", bundle.title), String::new(),
        "Markdown summary of the machine-readable agent bundle (JSON via `--target agent` / `--format agent-bundle` in the CLI).".to_string(), String::new(),
    ];
    for task in &bundle.module_tasks {
        lines.push(format!("## {} (`{}`)", task.module_name, task.module_id));
        lines.push(format!("*{}*", task.purpose));
        if !task.aggregate_interface_contract.is_empty() {
            lines.push(format!("- **Interface:** {}", task.aggregate_interface_contract));
        }
        for (k, v) in &task.locked_decisions {
            lines.push(format!("- Locked: {k} = {v}"));
        }
        for veto in &task.veto_invariants {
            lines.push(format!("- Veto: {veto}"));
        }
        lines.push(String::new());
    }
    if !bundle.research_spikes.is_empty() {
        lines.push("## Research Spikes".to_string());
        lines.push(String::new());
        for spike in &bundle.research_spikes {
            lines.push(format!("- `{}`: {}", spike.source_id, spike.question));
        }
        lines.push(String::new());
    }
    lines.extend(synthesis_lines_with_survival(graph, survival));
    finish(lines)
}

/// ADR-0003 authorship rule carried by every worker brief.
pub const SUBAGENT_GUARDRAIL: &str = "You may propose observed facts and verification results only. Never commit a choice, change a priority, policy or setting, or approve an experiment. Those acts belong to the owner (ADR-0003). A finding without a verbatim quote and a source is recorded as an unverified assumption.";

/// Minimal JSON string encoder. The core crate has no JSON dependency.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Workspace text is data. Keep it on one line so it cannot open a heading
/// or a code fence inside a brief.
fn brief_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn push_brief_list(lines: &mut Vec<String>, title: &str, items: impl IntoIterator<Item = String>) {
    let mut seen = BTreeSet::new();
    let items: Vec<String> = items
        .into_iter()
        .map(|s| brief_line(&s))
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect();
    lines.push(format!("### {title}"));
    lines.push(String::new());
    if items.is_empty() {
        lines.push("- None recorded.".to_string());
    }
    lines.extend(items.into_iter().map(|s| format!("- {s}")));
    lines.push(String::new());
}

fn push_subagent_callback(lines: &mut Vec<String>, workspace_id: &str, decision_id: &str, worker_id: &str, spike_id: Option<&str>) {
    lines.push("### Authorship guardrail".to_string());
    lines.push(String::new());
    lines.push(SUBAGENT_GUARDRAIL.to_string());
    lines.push(String::new());
    lines.push("### Report back".to_string());
    lines.push(String::new());
    lines.push("Return this JSON for `prospector decision ingest_results --json -` or the `prospect_decision` tool. Replace `revision` with the current workspace revision and use a unique `operation_id`. Confirm that `decision_id` names a live decision. Repeat the entry in `findings` once per fact and leave `quote` and `source` empty when you have none.".to_string());
    lines.push(String::new());
    lines.push("```json".to_string());
    lines.push("{".to_string());
    lines.push("  \"action\": \"ingest_results\",".to_string());
    lines.push(format!("  \"workspace_id\": {},", json_string(workspace_id)));
    lines.push(format!("  \"decision_id\": {},", json_string(decision_id)));
    lines.push(format!("  \"operation_id\": {},", json_string(&format!("ingest-{worker_id}"))));
    lines.push("  \"revision\": null,".to_string());
    lines.push(format!("  \"worker_id\": {},", json_string(worker_id)));
    if let Some(spike) = spike_id {
        lines.push(format!("  \"spike_id\": {},", json_string(spike)));
    }
    lines.push("  \"findings\": [".to_string());
    lines.push("    {\"fact\": {\"id\": \"\", \"text\": \"\", \"kind\": \"observed\", \"quote\": \"\", \"source\": \"\", \"as_of\": null, \"value\": null, \"unit\": \"\", \"quality\": \"unknown\"}, \"script_digest\": \"\", \"verification_note\": \"\"}".to_string());
    lines.push("  ]".to_string());
    lines.push("}".to_string());
    lines.push("```".to_string());
    lines.push(String::new());
}

/// Render one self-contained worker brief per [`AgentModuleTask`] and
/// [`SpikeTask`]. Each brief names only its own constraints, the seams it
/// touches and the invariants that bind the whole workspace.
pub fn render_subagent_briefs(bundle: &AgentExecutionBundle) -> String {
    // The bundle stores a module-less scenario once, on the first task. A
    // worker sees a single brief, so repeat these invariants in each one.
    let global: Vec<&ScenarioTest> = bundle
        .module_tasks
        .iter()
        .flat_map(|t| &t.acceptance_scenarios)
        .filter(|s| s.module_id.is_none())
        .collect();
    let scenario = |s: &ScenarioTest| {
        let context = if s.context.trim().is_empty() { String::new() } else { format!(" ({})", s.context) };
        format!("`{}`: {}{context} => {}", s.id, s.stimulus, s.expected_outcome)
    };
    let global_vetoes = || {
        global
            .iter()
            .filter(|s| s.is_veto_invariant)
            .map(|s| format!("Scenario '{}': {} => {}", s.id, s.stimulus, s.expected_outcome))
    };
    let mut lines = vec![
        format!("# Subagent Briefs: {}", brief_line(&bundle.title)), String::new(),
        "Give each worker exactly one brief.".to_string(), String::new(),
    ];
    for task in &bundle.module_tasks {
        lines.push(format!("## Module brief: {} (`{}`)", brief_line(&task.module_name), task.module_id));
        lines.push(String::new());
        if !task.purpose.trim().is_empty() {
            lines.push(format!("**Purpose:** {}", brief_line(&task.purpose)));
        }
        if !task.aggregate_interface_contract.trim().is_empty() {
            lines.push(format!("**Interface:** {}", brief_line(&task.aggregate_interface_contract)));
        }
        lines.push(format!("**Scope:** Work only on `{}`. Treat neighbor contracts as fixed.", task.module_id));
        lines.push(String::new());
        push_brief_list(&mut lines, "Local constraints", task.locked_decisions.iter().map(|(k, v)| format!("Locked: {k} = {v}"))
            .chain(bundle.non_goals.iter().map(|g| format!("Out of scope: {g}"))));
        push_brief_list(&mut lines, "Neighbor seam contracts", task.neighbor_seam_contracts.iter().cloned());
        push_brief_list(&mut lines, "Resource slice", task.resource_allocations.iter()
            .map(|(id, (lo, hi, unit))| format!("`{id}`: {} to {} {unit}", fmt_num(*lo), fmt_num(*hi))));
        push_brief_list(&mut lines, "Veto invariants", task.veto_invariants.iter().cloned().chain(global_vetoes()));
        push_brief_list(&mut lines, "Acceptance scenarios", task.acceptance_scenarios.iter().map(scenario)
            .chain(global.iter().map(|s| scenario(s))));
        push_subagent_callback(&mut lines, &bundle.workspace_id, &task.module_id, &format!("module-{}", task.module_id), None);
    }
    for spike in &bundle.research_spikes {
        let blocked: Vec<&AgentModuleTask> = bundle.module_tasks.iter()
            .filter(|t| spike.blocking_modules.contains(&t.module_id)).collect();
        lines.push(format!("## Spike brief: `{}`", brief_line(&spike.source_id)));
        lines.push(String::new());
        lines.push(format!("**Question:** {}", brief_line(&spike.question)));
        lines.push("**Scope:** Answer this question only. Do not implement or select an option.".to_string());
        lines.push(String::new());
        push_brief_list(&mut lines, "Blocks", spike.blocking_modules.iter().map(|m| format!("`{m}`")));
        push_brief_list(&mut lines, "Local constraints", blocked.iter()
            .flat_map(|t| t.locked_decisions.iter().map(|(k, v)| format!("Locked: {k} = {v}")))
            .chain(bundle.non_goals.iter().map(|g| format!("Out of scope: {g}"))));
        push_brief_list(&mut lines, "Neighbor seam contracts", blocked.iter().flat_map(|t| t.neighbor_seam_contracts.iter().cloned()));
        push_brief_list(&mut lines, "Resource slice", blocked.iter().flat_map(|t| t.resource_allocations.iter()
            .map(|(id, (lo, hi, unit))| format!("`{}` draws `{id}`: {} to {} {unit}", t.module_id, fmt_num(*lo), fmt_num(*hi)))));
        push_brief_list(&mut lines, "Veto invariants", blocked.iter().flat_map(|t| t.veto_invariants.iter().cloned()).chain(global_vetoes()));
        push_brief_list(&mut lines, "Acceptance scenarios", blocked.iter().flat_map(|t| t.acceptance_scenarios.iter()).map(scenario)
            .chain(global.iter().map(|s| scenario(s))));
        let owner = spike.blocking_modules.first().map_or(spike.source_id.as_str(), String::as_str);
        push_subagent_callback(&mut lines, &bundle.workspace_id, owner, &format!("spike-{}", spike.source_id), Some(&spike.source_id));
    }
    if bundle.module_tasks.is_empty() && bundle.research_spikes.is_empty() {
        lines.push("No module tasks or research spikes are open.".to_string());
    }
    finish(lines)
}

/// Render `graph` in the requested [`OutputFormat`] as clean markdown.
/// [`OutputFormat::Auto`] is resolved via [`detect_output_format`];
/// [`OutputFormat::AgentBundle`] renders a markdown summary here (the CLI
/// prints the JSON bundle for that format).
pub fn render_output_format(graph: &ProspectGraph, format: &OutputFormat) -> String {
    let effective = if *format == OutputFormat::Auto { detect_output_format(graph) } else { format.clone() };
    // P1-3: computed ONCE here and threaded through every section.
    let survival = morph_survival(graph);
    let survival = survival.as_ref();
    match effective {
        OutputFormat::Auto => render_decision(graph, survival),
        OutputFormat::Recipe => render_recipe(graph, survival),
        OutputFormat::Shortlist => render_shortlist(graph, survival),
        OutputFormat::Gdd => render_gdd(graph, survival),
        OutputFormat::Slides => render_slides(graph, survival),
        OutputFormat::Spec => render_spec(graph, survival),
        OutputFormat::Decision => render_decision(graph, survival),
        OutputFormat::DecisionNote => render_decision_note(graph),
        OutputFormat::Outline => render_outline(graph),
        OutputFormat::Checklist => render_checklist(graph),
        OutputFormat::AgentBundle => render_agent_bundle_markdown(graph, survival),
        OutputFormat::SubagentBriefs => render_subagent_briefs(&compile_agent_bundle(graph)),
        OutputFormat::Custom(label) => render_custom(graph, &label, survival),
    }
}

/// Alias for [`render_output_format`] (formatted human report).
pub fn compile_formatted_report(graph: &ProspectGraph, format: &OutputFormat) -> String {
    render_output_format(graph, format)
}

/// Alias for [`render_output_format`] taking a parsed format reference.
pub fn compile_human_report_with_format(graph: &ProspectGraph, format: &OutputFormat) -> String {
    render_output_format(graph, format)
}

pub fn compile_human_report(graph: &ProspectGraph) -> String {
    // P1-3: ONE bounded survival computation for the whole render,
    // threaded through the morphology section and the synthesis block.
    let survival = morph_survival(graph);
    let mut lines = vec![
        format!("# {}", graph.title),
        String::new(),
        format!("- **Domain:** `{}` | **Phase:** `{:?}`", graph.domain_id, graph.phase),
    ];

    if !graph.vision_statement.is_empty() {
        lines.push(String::new());
        lines.push("## Vision & Governing Intent".to_string());
        lines.push(String::new());
        lines.push(graph.vision_statement.clone());
    }

    if !graph.non_goals.is_empty() {
        lines.push(String::new());
        lines.push("## Explicit Non-Goals".to_string());
        lines.push(String::new());
        for ng in &graph.non_goals {
            lines.push(format!("- {ng}"));
        }
    }

    let warnings = graph.check_resource_borders();
    if !graph.resource_borders.is_empty() {
        lines.push(String::new());
        lines.push("## Global Resource Borders".to_string());
        lines.push(String::new());
        lines.extend(border_lines(graph));
        for w in warnings {
            lines.push(format!("  - WARNING: {w}"));
        }
    }

    if let Some(morph) = &graph.morphology {
        // Honour locks + n-ary eliminations: locked/eliminated options must
        // not be reported as viable (they are commitments, not possibilities).
        let feas_owned = survival_or_compute(survival.as_ref(), morph, graph);
        let feas = &feas_owned;
        lines.push(String::new());
        lines.push("## Morphological Solution Space (Feasibility-First CCA)".to_string());
        lines.push(String::new());
        let surviving_txt = if feas.count_capped {
            "not enumerated (bounded; field too large to census)".to_string()
        } else {
            feas.surviving_count.to_string()
        };
        lines.push(format!(
            "- **Surviving Feasible Configurations:** {} / {}",
            surviving_txt, feas.total_formal_configurations
        ));
        for dim in &morph.dimensions {
            let viable = feas.brave_viable_options.get(&dim.id).map(|v| v.join(", ")).unwrap_or_default();
            let forced = feas.cautious_forced_options.get(&dim.id).filter(|v| !v.is_empty());
            let locked = graph.morphology_commitments.locked.get(&dim.id);
            lines.push(format!(
                "- **{}** (`{}`): viable [{}]{}{}",
                dim.label,
                dim.id,
                viable,
                forced.map_or(String::new(), |f| format!(" FORCED [{}]", f.join(", "))),
                locked.map_or(String::new(), |o| format!(" locked={}={}", dim.id, o)),
            ));
        }
    }

    // Grounded synthesis (Phase 2.1b): locked/ruled-out/gates/open/spikes
    // derived from the graph so the human report answers "what was decided
    // and why" crisply instead of leaving the reader to re-derive it.
    lines.push(String::new());
    lines.extend(synthesis_lines_with_survival(graph, survival.as_ref()));

    if !graph.modules.is_empty() {
        lines.push(String::new());
        lines.push("## Simonian Sub-Assemblies (Modules)".to_string());
        lines.push(String::new());
        for module in &graph.modules {
            lines.push(format!("### {} (`{}`)", module.name, module.id));
            lines.push(format!("*{}*", module.purpose));
            if !module.aggregate_summary.is_empty() {
                lines.push(format!("- **Interface Summary:** {}", module.aggregate_summary));
            }
            for dec in &module.decisions {
                let sel = dec.selected.as_deref().unwrap_or("UNRESOLVED");
                lines.push(format!("- **Decision [{:?}] {}:** `{sel}`", dec.status, dec.title));
            }
            for arg in &module.arguments {
                if is_provisional_border_reject(graph, &arg.claim) {
                    continue;
                }
                lines.push(format!("- **Assertion:** {}", arg.claim));
                if !arg.warrant.is_empty() {
                    lines.push(format!("  - *Warrant:* {}", arg.warrant));
                }
                for u in &arg.undercutters {
                    lines.push(format!("  - *Undercutter / Backup Check:* {u}"));
                }
            }
            lines.push(String::new());
        }
    }

    if !graph.scenarios.is_empty() {
        lines.push("## Scenario Acceptance Tests".to_string());
        lines.push(String::new());
        for sc in &graph.scenarios {
            let tag = if sc.is_veto_invariant { " [VETO INVARIANT]" } else { "" };
            lines.push(format!(
                "- **`{}`{tag}:** When *{}* -> **{}**",
                sc.id, sc.stimulus, sc.expected_outcome
            ));
        }
    }

    // Temporal links are first-class gates in formatted outputs; surface
    // them in the default human report too when present.
    if !graph.temporal_links.is_empty() {
        lines.push(String::new());
        lines.push("## Temporal Links (Lead / Prep / Wait Windows)".to_string());
        lines.push(String::new());
        for link in &graph.temporal_links {
            lines.push(format!(
                "- `{}` {} -> {} [{:.1}, {:.1}] ({:?})",
                link.id, link.source_event, link.target_event, link.lower, link.upper, link.kind
            ));
        }
    }

    // PR #15: complete user export — no 8,000-char truncation.
    format!("{}\n", lines.join("\n").trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ArgumentNode, DecisionNode, DecisionStatus, DoorKind, Module, ResourceBorder, ScenarioTest, WorkspacePhase};
    use crate::morphology::{ChoiceRef, ConsistencyLayer, CrossConsistencyRule, MorphologicalDimension, MorphologicalField, NaryIncompatibility, OptionCost};
    use crate::solvers::stnu::{LinkKind, TemporalLink};

    fn sample_graph() -> ProspectGraph {
        let dim = |id: &str, opts: &[&str]| MorphologicalDimension {
            id: id.to_string(), label: id.to_string(),
            options: opts.iter().map(|s| s.to_string()).collect(),
        };
        ProspectGraph {
            id: "fmt-test".to_string(), title: "Test Graph".to_string(), domain_id: "hardware-design".to_string(),
            vision_statement: "A test system.".to_string(), non_goals: vec!["No cellular modem".to_string()],
            phase: WorkspacePhase::PossibilitySpace,
            modules: vec![Module {
                id: "mod1".to_string(), name: "Main Module".to_string(), purpose: "Do the main thing.".to_string(),
                aggregate_summary: "Main interface".to_string(), phase: WorkspacePhase::PossibilitySpace,
                decisions: vec![DecisionNode {
                    id: "d1".to_string(), title: "Power choice".to_string(), door_kind: DoorKind::OneWay,
                    status: DecisionStatus::Locked, candidates: vec!["lisocl2".to_string(), "lipo".to_string()],
                    selected: Some("lisocl2".to_string()), rationale: "Survives cold.".to_string(),
                    volatility_rank: 1, priority_rank: 1, veto_condition: None,
                }],
                arguments: vec![ArgumentNode {
                    id: "a1".to_string(), claim: "LiSOCl2 survives winter.".to_string(), grounds: vec![],
                    warrant: "Hybrid cap buffers bursts.".to_string(), rebutters: vec![],
                    undercutters: vec!["Verify leakage at +60C.".to_string()], supports: vec![],
                }],
                resource_draws: BTreeMap::new(), parent_ideas: vec![], 
            }],
            seams: vec![],
            resource_borders: vec![ResourceBorder {
                provisional: false, id: "bom".to_string(), label: "Unit BOM".to_string(), ceiling: 30.0,
                unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None,
            }],
            morphology: Some(MorphologicalField {
                dimensions: vec![
                    dim("cell", &["lisocl2", "lipo", "coin"]),
                    dim("radio", &["lora", "ble"]),
                ],
                incompatibilities: vec![CrossConsistencyRule {
                    dim_a: "cell".to_string(), opt_a: "coin".to_string(),
                    dim_b: "radio".to_string(), opt_b: "lora".to_string(),
                    layer: ConsistencyLayer::Empirical, reason: "coin cannot source LoRa".to_string(),
                }],
            }),
            morphology_commitments: crate::morphology::MorphologyCommitments {
                locked: BTreeMap::from([("radio".to_string(), "lora".to_string())]),
                nogoods: vec![NaryIncompatibility {
                    options: vec![ChoiceRef { dimension: "cell".to_string(), option: "lipo".to_string() }],
                    layer: ConsistencyLayer::Empirical, reason: "lipo ruled out by lock test".to_string(),
                }],
                option_costs: vec![
                    OptionCost { dimension: "cell".to_string(), option: "lisocl2".to_string(), border_id: "bom".to_string(), lower: 5.0, upper: 6.0 },
                    OptionCost { dimension: "cell".to_string(), option: "coin".to_string(), border_id: "bom".to_string(), lower: 0.1, upper: 0.2 },
                    OptionCost { dimension: "radio".to_string(), option: "lora".to_string(), border_id: "bom".to_string(), lower: 4.0, upper: 5.0 },
                ],
            },
            temporal_links: vec![TemporalLink {
                id: "fab".to_string(), source_event: "order".to_string(), target_event: "arrive".to_string(),
                lower: 14.0, upper: 28.0, kind: LinkKind::Contingent,
            }],
            scenarios: vec![ScenarioTest {
                id: "sc_cold".to_string(), module_id: None, stimulus: "TX burst at -20C".to_string(),
                context: "winter".to_string(), expected_outcome: "no brownout".to_string(), is_veto_invariant: true,
            }],
            probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), 
         board_messages: vec![], }
    }

    fn briefs(report: &str) -> Vec<&str> {
        report.split("\n## ").skip(1).collect()
    }

    fn two_module_graph() -> ProspectGraph {
        use crate::epistemic::CredalInterval;
        use crate::models::Seam;
        let mut g = sample_graph();
        g.modules[0].resource_draws.insert("bom".into(), CredalInterval::new(5.0, 6.0, "USD").unwrap());
        g.modules[0].decisions[0].veto_condition = Some("Cell swells".into());
        let mut radio = g.modules[0].clone();
        radio.id = "mod2".into();
        radio.name = "Radio".into();
        radio.resource_draws = BTreeMap::from([("airtime".into(), CredalInterval::new(1.0, 2.0, "s").unwrap())]);
        radio.decisions = vec![DecisionNode {
            id: "band".into(), title: "Pick \"the\" band".into(), status: DecisionStatus::DeferredToSpike,
            selected: None, veto_condition: Some("Duty cycle above 1%".into()), ..g.modules[0].decisions[0].clone()
        }];
        let mut third = radio.clone();
        third.id = "mod3".into();
        third.name = "Shell".into();
        third.decisions.clear();
        third.resource_draws.clear();
        g.modules.extend([radio, third]);
        g.seams = vec![
            Seam { id: "s1".into(), source_module_id: "mod1".into(), target_module_id: "mod2".into(),
                interface_contract: "3V3 rail at 150 mA".into(), coupling_strength: "weak".into(), unresolved_tension: None },
            Seam { id: "s2".into(), source_module_id: "mod2".into(), target_module_id: "mod3".into(),
                interface_contract: "Antenna keepout 8 mm".into(), coupling_strength: "weak".into(), unresolved_tension: None },
        ];
        g
    }

    #[test]
    fn subagent_briefs_are_scoped_and_self_contained() {
        for raw in ["subagents", "subagent-briefs", "Subagent_Briefs"] {
            assert_eq!(OutputFormat::parse(raw).unwrap(), OutputFormat::SubagentBriefs);
        }
        assert_eq!(OutputFormat::SubagentBriefs.slug(), "subagent-briefs");
        assert!(OutputFormat::SubagentBriefs.is_agent_handoff() && !OutputFormat::Spec.is_agent_handoff());

        let report = render_output_format(&two_module_graph(), &OutputFormat::SubagentBriefs);
        let parts = briefs(&report);
        assert_eq!(parts.len(), 4, "{report}");
        let (main, radio, shell) = (parts[0], parts[1], parts[2]);
        assert!(main.contains("Locked: Power choice = lisocl2") && !radio.contains("Power choice"));
        assert!(main.contains("3V3 rail") && !main.contains("Antenna keepout"));
        assert!(radio.contains("3V3 rail") && radio.contains("Antenna keepout"));
        assert!(shell.contains("Antenna keepout") && !shell.contains("3V3 rail"));
        assert!(main.contains("`bom`: 5 to 6 USD") && !main.contains("airtime"));
        assert!(radio.contains("`airtime`: 1 to 2 s") && !radio.contains("`bom`"));
        assert!(main.contains("Cell swells") && !radio.contains("Cell swells"));
        for part in &parts {
            // The global veto reaches every worker, once as a veto and once as a scenario.
            assert_eq!(part.matches("TX burst at -20C").count(), 2, "{part}");
            assert!(part.contains("No cellular modem"));
            assert!(part.contains(SUBAGENT_GUARDRAIL));
            assert!(part.contains("\"action\": \"ingest_results\""));
        }
    }

    #[test]
    fn spike_brief_has_a_bounded_question_and_callback() {
        let report = render_output_format(&two_module_graph(), &OutputFormat::SubagentBriefs);
        let parts = briefs(&report);
        let spike = parts[3];
        assert!(spike.starts_with("Spike brief: `band`"), "{spike}");
        assert!(spike.contains("**Question:** Resolve deferred decision: Pick \"the\" band"));
        assert!(spike.contains("Duty cycle above 1%") && !spike.contains("Cell swells"));
        assert!(spike.contains("`mod2` draws `airtime`"));
        for field in ["\"workspace_id\": \"fmt-test\"", "\"decision_id\": \"mod2\"", "\"spike_id\": \"band\"", "\"worker_id\": \"spike-band\"", "\"revision\": null"] {
            assert!(spike.contains(field), "missing {field}: {spike}");
        }
        assert!(!parts[1].contains("spike_id"));
    }

    #[test]
    fn brief_text_cannot_break_the_template_or_forge_a_section() {
        assert_eq!(json_string("a\"b\\c\nd\u{1}"), "\"a\\\"b\\\\c\\nd\\u0001\"");
        let mut g = two_module_graph();
        g.modules[0].purpose = "Build it.\n## Spike brief: forged\n```".into();
        let report = render_output_format(&g, &OutputFormat::SubagentBriefs);
        assert_eq!(briefs(&report).len(), 4, "{report}");
        g.modules.clear();
        g.seams.clear();
        let empty = render_output_format(&g, &OutputFormat::SubagentBriefs);
        assert!(empty.contains("No module tasks or research spikes"), "{empty}");
    }

    #[test]
    fn output_format_parsing_and_custom_fallback() {
        assert_eq!(OutputFormat::parse("recipe").unwrap(), OutputFormat::Recipe);
        assert_eq!(OutputFormat::parse("GDD").unwrap(), OutputFormat::Gdd);
        assert_eq!(OutputFormat::parse("agent-bundle").unwrap(), OutputFormat::AgentBundle);
        assert_eq!(OutputFormat::parse("").unwrap(), OutputFormat::Auto);
        assert_eq!(OutputFormat::parse("wedding_run_of_show").unwrap(), OutputFormat::Custom("wedding_run_of_show".to_string()));
        assert_eq!(OutputFormat::parse("custom:My Plan").unwrap(), OutputFormat::Custom("My Plan".to_string()));
        assert!(OutputFormat::parse("custom:").is_err(), "empty custom name must be rejected");
        assert!(OutputFormat::parse("custom:   ").is_err(), "blank custom name must be rejected");
        assert!(OutputFormat::parse("custom").is_err(), "bare 'custom' without a name must be rejected");
        assert_eq!(OutputFormat::Recipe.slug(), "recipe");
    }

    #[test]
    fn auto_detects_recipe_gdd_slides_and_spec() {
        let mut g = sample_graph();
        assert_eq!(detect_output_format(&g), OutputFormat::Spec);
        g.domain_id = "general".to_string();
        g.title = "Saturday Dinner Party".to_string();
        assert_eq!(detect_output_format(&g), OutputFormat::Recipe);
        g.title = "My Indie Game".to_string();
        assert_eq!(detect_output_format(&g), OutputFormat::Gdd);
        g.domain_id = "presentation-decks".to_string();
        g.title = "Quarterly Pitch".to_string();
        assert_eq!(detect_output_format(&g), OutputFormat::Slides);
    }

    #[test]
    fn human_report_has_grounded_synthesis() {
        let report = compile_human_report(&sample_graph());
        for heading in ["## Synthesis", "### Locked Decisions & Rationale", "### Ruled-Out Options & Why",
                        "### Active Gates / Wait Rules", "### Open Challenges", "### Research Spikes"] {
            assert!(report.contains(heading), "missing {heading}:\n{report}");
        }
        assert!(report.contains("radio = lora"), "{report}");
        assert!(report.contains("Survives cold"), "{report}");
        assert!(report.contains("coin"), "{report}");
        assert!(report.contains("Verify leakage"), "{report}");
    }


    #[test]
    fn conflict_ledger_preserves_conflicts_stnu_rejections_and_all_archetypes() {
        let mut g = sample_graph();
        g.morphology.as_mut().unwrap().dimensions.push(MorphologicalDimension { id: "archetype".to_string(), label: "Archetype".to_string(), options: vec!["Alpha path".to_string(), "Beta path".to_string(), "Gamma path".to_string()] });
        g.morphology_commitments.locked.insert("archetype".to_string(), "Alpha path".to_string());
        g.morphology_commitments.nogoods.push(NaryIncompatibility { options: vec![ChoiceRef { dimension: "archetype".to_string(), option: "Beta path".to_string() }], layer: ConsistencyLayer::Empirical, reason: "Beta path busts the unit BOM hard cap".to_string() });
        g.morphology_commitments.option_costs.push(OptionCost { dimension: "archetype".to_string(), option: "Alpha path".to_string(), border_id: "bom".to_string(), lower: 5.0, upper: 5.0 });
        g.morphology_commitments.option_costs.push(OptionCost { dimension: "archetype".to_string(), option: "Gamma path".to_string(), border_id: "bom".to_string(), lower: 5.0, upper: 5.0 });
        g.resource_borders[0].ceiling = 9.0;
        for (id, name) in [("arch-alpha_path", "Alpha path"), ("arch-beta_path", "Beta path"), ("arch-gamma_path", "Gamma path")] {
            g.modules.push(Module { id: id.to_string(), name: name.to_string(), purpose: format!("{name} :: concrete {name} description"), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new(), parent_ideas: vec![]  });
        }
        g.modules.push(Module { id: "rejected_options".to_string(), name: "Rejected Options".to_string(), purpose: "Candidates ruled out.".to_string(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![], arguments: vec![ArgumentNode { id: "rej-beta".to_string(), claim: "Rejected: Beta path \u{2014} busts the unit BOM hard cap".to_string(), grounds: vec!["unit BOM hard cap".to_string()], warrant: String::new(), rebutters: vec![], undercutters: vec![], supports: vec![] }], resource_draws: BTreeMap::new(), parent_ideas: vec![]  });
        g.temporal_links[0].lower = 10.0;
        g.temporal_links[0].upper = 24.0;
        g.temporal_links.push(TemporalLink { id: "jig".to_string(), source_event: "order".to_string(), target_event: "lock_jig".to_string(), lower: 5.0, upper: 12.0, kind: LinkKind::Requirement });
        g.temporal_links.push(TemporalLink { id: "sync".to_string(), source_event: "lock_jig".to_string(), target_event: "arrive".to_string(), lower: -6.0, upper: 2.0, kind: LinkKind::Requirement });
        let report = compile_human_report(&g);
        assert!(report.contains("### Conflict Ledger"), "{report}");
        assert!(report.find("### Conflict Ledger").unwrap() < report.find("### Locked Decisions").unwrap(), "ledger must be prominent/first in synthesis:\n{report}");
        let ledger = report.split("### Conflict Ledger").nth(1).unwrap().split("### Locked").next().unwrap();
        assert!(ledger.contains("QuickXplain"), "{ledger}");
        assert!(ledger.contains("Preferred minimal relaxation") && ledger.contains("drop ["), "{ledger}");
        assert!(ledger.contains("Squeezed contingent `fab`") && ledger.contains("declared") && ledger.contains("allowed"), "{ledger}");
        assert!(ledger.contains("WAIT") && ledger.contains("parallel"), "{ledger}");
        assert!(ledger.contains("Explicitly rejected `Beta path`") && ledger.contains("killed by:") && ledger.contains("busts the unit BOM"), "{ledger}");
        assert!(ledger.contains("Archetype `Alpha path`: LOCKED"), "{ledger}");
        assert!(ledger.contains("Archetype `Beta path`: ruled out"), "{ledger}");
        assert!(ledger.contains("Archetype `Gamma path`:"), "{ledger}");
        let recipe = render_output_format(&g, &OutputFormat::Recipe);
        assert!(recipe.contains("### Conflict Ledger"), "{recipe}");
    }

    #[test]
    fn formatted_outputs_are_tailored() {
        let g = sample_graph();
        let recipe = render_output_format(&g, &OutputFormat::Recipe);
        assert!(recipe.contains("## Ingredients & Components"), "{recipe}");
        assert!(recipe.contains("## Steps (sequence & timing)"), "{recipe}");
        assert!(recipe.contains("## Constraint Checks"), "{recipe}");
        assert!(recipe.contains("### Ruled-Out Options & Why"), "{recipe}");

        let shortlist = render_output_format(&g, &OutputFormat::Shortlist);
        assert!(shortlist.contains("## Ranked Picks"), "{shortlist}");
        assert!(shortlist.contains("cell=lisocl2"), "{shortlist}");
        // coin x lora is incompatible and radio is locked to lora: coin
        // never appears as a ranked pick (it may appear in Veto Checks).
        let picks_section = shortlist.split("## Veto Checks").next().unwrap_or("");
        assert!(!picks_section.contains("cell=coin"), "{shortlist}");

        let gdd = render_output_format(&g, &OutputFormat::Gdd);
        assert!(gdd.contains("## Core Loop"), "{gdd}");
        assert!(gdd.contains("## Mechanics & Systems"), "{gdd}");
        assert!(gdd.contains("## Boundary Playtest Scenarios"), "{gdd}");

        let slides = render_output_format(&g, &OutputFormat::Slides);
        assert!(slides.contains("Assertion-Evidence Slide Plan"), "{slides}");
        assert!(slides.contains("## Slide 1"), "{slides}");

        let spec = render_output_format(&g, &OutputFormat::Spec);
        assert!(spec.contains("## 4. Recommended Configuration"), "{spec}");

        let decision = render_output_format(&g, &OutputFormat::Decision);
        assert!(decision.contains("## Recommendation"), "{decision}");

        let custom = render_output_format(&g, &OutputFormat::Custom("Wedding Run of Show".to_string()));
        assert!(custom.contains("Wedding Run of Show"), "{custom}");
        assert!(custom.contains("## Synthesis"), "{custom}");

        let auto = render_output_format(&g, &OutputFormat::Auto);
        assert!(auto.contains("# System Specification"), "{auto}");
    }

    #[test]
    fn ranked_configurations_respect_locks_and_incompatibilities() {
        let ranked = ranked_configurations(&sample_graph(), 5);
        assert!(!ranked.is_empty());
        for c in &ranked {
            assert!(c.choices.contains(&("radio".to_string(), "lora".to_string())), "{c:?}");
            assert!(!c.choices.contains(&("cell".to_string(), "coin".to_string())), "{c:?}");
            assert!(!c.choices.contains(&("cell".to_string(), "lipo".to_string())), "{c:?}");
        }
        assert_eq!(ranked[0].choices[0], ("cell".to_string(), "lisocl2".to_string()));
    }

    fn many_dim_graph(n_dims: usize, locked_first: bool) -> ProspectGraph {
        let mut g = sample_graph();
        let dims: Vec<MorphologicalDimension> = (0..n_dims).map(|i| MorphologicalDimension {
            id: format!("d{i}"), label: format!("d{i}"),
            options: vec!["o0".to_string(), "o1".to_string(), "o2".to_string(), "o3".to_string()],
        }).collect();
        g.morphology = Some(MorphologicalField { dimensions: dims, incompatibilities: vec![] });
        g.morphology_commitments.locked.clear();
        g.morphology_commitments.nogoods.clear();
        g.morphology_commitments.option_costs.clear();
        if locked_first { g.morphology_commitments.locked.insert("d0".to_string(), "o0".to_string()); }
        g
    }

    #[test]
    fn ranked_infeasible_last_dim_returns_empty_fast() {
        // 12x4 field (16.7M formal configs) whose last dimension is
        // entirely incompatible with the locked first option: brave
        // pre-filter must prove infeasibility immediately.
        let mut g = many_dim_graph(12, true);
        let rules: Vec<CrossConsistencyRule> = (0..4).map(|i| CrossConsistencyRule {
            dim_a: "d0".to_string(), opt_a: "o0".to_string(),
            dim_b: "d11".to_string(), opt_b: format!("o{i}"),
            layer: ConsistencyLayer::Empirical, reason: "locked o0 blocks every d11 option".to_string(),
        }).collect();
        g.morphology.as_mut().unwrap().incompatibilities = rules;
        let started = std::time::Instant::now();
        let ranked = ranked_configurations(&g, 5);
        let elapsed = started.elapsed();
        assert!(ranked.is_empty(), "infeasible field must rank nothing: {ranked:?}");
        assert!(elapsed < std::time::Duration::from_millis(50), "took {elapsed:?}");
    }

    #[test]
    fn ranked_cheapest_last_option_found_first() {
        // Options listed most-expensive first; the cheapest (listed last
        // in each dimension) must be ranked configuration #1.
        let mut g = many_dim_graph(3, false);
        g.resource_borders[0].ceiling = 1_000.0;
        for dim in ["d0", "d1", "d2"] {
            for (opt, cost) in [("o0", 30.0), ("o1", 20.0), ("o2", 10.0), ("o3", 1.0)] {
                g.morphology_commitments.option_costs.push(OptionCost {
                    dimension: dim.to_string(), option: opt.to_string(), border_id: "bom".to_string(),
                    lower: cost - 0.5, upper: cost,
                });
            }
        }
        let ranked = ranked_configurations(&g, 5);
        assert!(!ranked.is_empty());
        for (dim, opt) in &ranked[0].choices {
            assert_eq!(opt, "o3", "cheapest-last {dim} should win, got {dim}={opt}");
        }
    }

    #[test]
    fn ranked_visit_budget_bounds_dead_end_search() {
        // Cheapest d0 option dead-ends against every d11 option: naive DFS
        // would wander 4^10 subtrees; the 10k visit budget aborts fast.
        let mut g = many_dim_graph(12, false);
        g.morphology_commitments.option_costs.push(OptionCost {
            dimension: "d0".to_string(), option: "o0".to_string(), border_id: "bom".to_string(), lower: 0.1, upper: 0.2,
        });
        let rules: Vec<CrossConsistencyRule> = (0..4).map(|i| CrossConsistencyRule {
            dim_a: "d0".to_string(), opt_a: "o0".to_string(),
            dim_b: "d11".to_string(), opt_b: format!("o{i}"),
            layer: ConsistencyLayer::Empirical, reason: "cheap d0 blocks d11".to_string(),
        }).collect();
        g.morphology.as_mut().unwrap().incompatibilities = rules;
        let started = std::time::Instant::now();
        let ranked = ranked_configurations(&g, 5);
        let elapsed = started.elapsed();
        // Budget abort returns promptly (whatever was found); it must not hang.
        assert!(elapsed < std::time::Duration::from_millis(50), "took {elapsed:?}");
        assert!(ranked.len() <= 5);
        let _ = ranked;
    }

    #[test]
    fn compile_infeasible_12x4_field_completes_under_100ms() {
        // P1-3 regression (Opus round-2): 12 dims x 4 options (16.7M formal
        // configs), last dims infeasible via binary incompatibilities
        // forming ONE giant component. Previously every section called
        // exhaustive propagate_with independently (>120s end-to-end);
        // now one bounded survival computation per render threads through.
        let mut g = many_dim_graph(12, false);
        let mut rules = Vec::new();
        for i in 0..11 {
            for a in ["o0", "o1", "o2", "o3"] {
                for b in ["o0", "o1", "o2", "o3"] {
                    rules.push(CrossConsistencyRule {
                        dim_a: format!("d{i}"), opt_a: a.to_string(),
                        dim_b: format!("d{}", i + 1), opt_b: b.to_string(),
                        layer: ConsistencyLayer::Empirical, reason: "adjacent dims fully incompatible".to_string(),
                    });
                }
            }
        }
        g.morphology.as_mut().unwrap().incompatibilities = rules;
        let started = std::time::Instant::now();
        let report = compile_human_report(&g);
        let human_elapsed = started.elapsed();
        assert!(human_elapsed < std::time::Duration::from_millis(100), "compile_human_report took {human_elapsed:?}");
        assert!(report.contains("## Synthesis"), "{report}");
        // PR #15: exports are complete — the tail sections (Warrants &
        // Spikes / Research Spikes) are never cut off by a char cap.
        assert!(report.contains("### Unspoken Warrants & Spikes") || report.contains("### Research Spikes"), "tail sections truncated: {}", report.chars().count());
        let started = std::time::Instant::now();
        let shortlist = compile_human_report_with_format(&g, &OutputFormat::Shortlist);
        let shortlist_elapsed = started.elapsed();
        assert!(shortlist_elapsed < std::time::Duration::from_millis(100), "shortlist took {shortlist_elapsed:?}");
        assert!(shortlist.contains("## Ranked Picks"), "{shortlist}");
        assert!(shortlist.contains("### Research Spikes"), "shortlist tail truncated: {}", shortlist.chars().count());
    }

    #[test]
    fn compiled_memo_shows_fixed_plus_option_equals_total_pr15() {
        let mut g = sample_graph();
        g.modules[0].resource_draws.insert("bom".to_string(), crate::epistemic::CredalInterval::new(11.0, 11.0, "USD").unwrap());
        let memo = render_output_format(&g, &OutputFormat::Decision);
        assert!(memo.contains("fixed 11.00 + option 11.00 = total 22.00"), "top-config reconciliation missing:\n{memo}");
        assert!(memo.contains("booked: fixed 11 + option 11 = total 22 USD"), "border reconciliation missing:\n{memo}");
        let report = compile_human_report(&g);
        assert!(report.contains("booked: fixed 11 + option 11 = total 22 USD"), "human report reconciliation missing:\n{report}");
    }

    #[test]
    fn user_exports_never_truncated_at_8000_pr15() {
        let mut g = sample_graph();
        for i in 0..30 {
            g.modules.push(Module {
                id: format!("pad{i}"), name: format!("Padding Module {i}"),
                purpose: format!("Padding purpose {i} with a reasonably long descriptive sentence to swell the export."),
                aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace,
                decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new(), parent_ideas: vec![], 
            });
        }
        g.modules.push(Module {
            id: "rejected_options".to_string(), name: "Rejected Options".to_string(), purpose: "Ruled out.".to_string(),
            aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![],
            arguments: (0..5).map(|i| ArgumentNode {
                id: format!("rej{i}"), claim: format!("Rejected: Bad Option {i} \u{2014} fails the winter test"),
                grounds: vec!["winter test".to_string()], warrant: String::new(), rebutters: vec![], undercutters: vec![], supports: vec![],
            }).collect(),
            resource_draws: BTreeMap::new(), parent_ideas: vec![],
        });
        let spec = render_output_format(&g, &OutputFormat::Spec);
        assert!(spec.chars().count() > 8000, "fixture should exceed the old cap: {}", spec.chars().count());
        assert!(spec.contains("Bad Option 4"), "last rejected option cut off:\n{}", &spec[spec.len().saturating_sub(2000)..]);
        assert!(spec.contains("### Research Spikes"), "tail section cut off");
        let human = compile_human_report(&g);
        assert!(human.contains("Bad Option 4") && human.contains("### Research Spikes"), "human export truncated");
    }

    #[test]
    fn agent_bundle_dedupes_global_veto_scenario_pr15() {
        let mut g = sample_graph();
        for i in 0..3 {
            g.modules.push(Module {
                id: format!("extra{i}"), name: format!("Extra {i}"), purpose: "Extra module.".to_string(),
                aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace,
                decisions: vec![], arguments: vec![], resource_draws: BTreeMap::new(), parent_ideas: vec![], 
            });
        }
        g.modules[0].decisions[0].veto_condition = Some("Must not overheat".to_string());
        let dup_dec = g.modules[0].decisions[0].clone();
        g.modules[0].decisions.push(dup_dec);
        let bundle = compile_agent_bundle(&g);
        let veto_hits = bundle.module_tasks.iter().flat_map(|t| &t.veto_invariants).filter(|v| v.contains("sc_cold")).count();
        assert_eq!(veto_hits, 1, "global veto repeated across tasks: {:?}", bundle.module_tasks.iter().map(|t| &t.veto_invariants).collect::<Vec<_>>());
        let scen_hits = bundle.module_tasks.iter().flat_map(|t| &t.acceptance_scenarios).filter(|s| s.id == "sc_cold").count();
        assert_eq!(scen_hits, 1);
        for t in &bundle.module_tasks {
            let mut uniq = t.veto_invariants.clone();
            let n = uniq.len();
            uniq.dedup();
            assert_eq!(uniq.len(), n, "duplicate veto strings in {}: {:?}", t.module_id, t.veto_invariants);
        }
    }

    // ---- Task 3 clean board export layouts ------------------------------------

    fn board_export_graph() -> ProspectGraph {
        use crate::models::{BoardEdge, BoardEdgeKind, BoardNode, BoardNodeKind, BoardNodeState};
        let node = |id: &str, kind: BoardNodeKind, state: BoardNodeState, text: &str, detail: &str, x: f64, y: f64| BoardNode {
            id: id.to_string(), kind, state, text: text.to_string(), detail: detail.to_string(), x, y, source_ref: None,
        };
        let mut g = sample_graph();
        g.title = "Board Export Test".to_string();
        g.board_nodes = vec![
            node("n_alpha", BoardNodeKind::Idea, BoardNodeState::Lead, "Alpha path", "main route", 640.0, 10.0),
            node("n_gamma", BoardNodeKind::Idea, BoardNodeState::Open, "Gamma path", "", 320.0, 0.0),
            node("n_beta", BoardNodeKind::Idea, BoardNodeState::Lead, "Beta path", "backup route", 0.0, 100.0),
            node("n_parked", BoardNodeKind::Idea, BoardNodeState::Park, "Set aside path", "", 0.0, 428.0),
            node("n_dropped", BoardNodeKind::Idea, BoardNodeState::Drop, "Ruled out path", "", 320.0, 428.0),
            node("n_rule", BoardNodeKind::Rule, BoardNodeState::Open, "No peanuts anywhere", "", 640.0, 214.0),
            node("n_fact", BoardNodeKind::Fact, BoardNodeState::Open, "Cold test passed", "lab report", 0.0, 642.0),
            node("n_check", BoardNodeKind::Check, BoardNodeState::Open, "Verify archives", "ask the librarian", 320.0, 642.0),
        ];
        g.board_edges = vec![BoardEdge { a: "n_alpha".to_string(), b: "n_beta".to_string(), kind: BoardEdgeKind::Clash }];
        g.ordered_checks = vec![
            crate::models::OrderedCheck { id: "step1".to_string(), label: "First check step".to_string(), rationale: "do first".to_string(), requires_options: vec![], incompatible_options: vec![] },
            crate::models::OrderedCheck { id: "step2".to_string(), label: "Second check step".to_string(), rationale: String::new(), requires_options: vec![], incompatible_options: vec![] },
        ];
        g
    }

    #[test]
    fn task3_parse_aliases_and_slugs() {
        for raw in ["notes", "decision-note", "decision_note"] {
            assert_eq!(OutputFormat::parse(raw).unwrap(), OutputFormat::DecisionNote, "{raw}");
        }
        assert_eq!(OutputFormat::DecisionNote.slug(), "decision-note");
        for raw in ["outline", "path"] {
            assert_eq!(OutputFormat::parse(raw).unwrap(), OutputFormat::Outline, "{raw}");
        }
        assert_eq!(OutputFormat::Outline.slug(), "outline");
        for raw in ["checklist", "tasks"] {
            assert_eq!(OutputFormat::parse(raw).unwrap(), OutputFormat::Checklist, "{raw}");
        }
        assert_eq!(OutputFormat::Checklist.slug(), "checklist");
    }

    #[test]
    fn task3_decision_note_is_clean_prose_with_all_sections() {
        let g = board_export_graph();
        let out = render_output_format(&g, &OutputFormat::DecisionNote);
        assert!(out.starts_with("# Board Export Test"), "{out}");
        for needle in ["## Conflicts to resolve", "conflicts with", "## Chosen", "Alpha path", "## Rules", "No peanuts anywhere", "## Open ideas", "Gamma path", "## Evidence", "Cold test passed \u{2014} lab report", "## To check", "Verify archives", "1. First check step", "2. Second check step", "## Set aside", "Set aside path", "## Ruled out", "Ruled out path", "## Connections", "Alpha path \u{2192} Conflicts with \u{2192} Beta path"] {
            assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
        }
        for banned in ["QuickXplain", "STNU", "n_alpha", "n_beta", "board_export"] {
            assert!(!out.contains(banned), "decision-note leaked {banned:?}:\n{out}");
        }
    }

    #[test]
    fn task3_outline_respects_spatial_reading_order() {
        let g = board_export_graph();
        let out = render_output_format(&g, &OutputFormat::Outline);
        assert!(out.contains("## Outline in board order"), "{out}");
        let gamma = out.find("1. Gamma path").expect(&out);
        let alpha = out.find("2. Alpha path").expect(&out);
        let beta = out.find("3. Beta path").expect(&out);
        assert!(gamma < alpha && alpha < beta, "board (y,x) order expected:\n{out}");
        assert!(!out.contains("4. Set aside path") && !out.contains("4. Ruled out path"), "parked/dropped excluded from outline:\n{out}");
        for needle in ["## Rules", "## Evidence", "## To check", "## Set aside", "## Ruled out", "## Connections"] {
            assert!(out.contains(needle), "missing {needle} in:\n{out}");
        }
    }

    #[test]
    fn task3_checklist_emits_unchecked_boxes() {
        let g = board_export_graph();
        let out = render_output_format(&g, &OutputFormat::Checklist);
        assert!(out.starts_with("# Board Export Test"), "{out}");
        assert!(out.contains("## Work to verify"), "{out}");
        assert!(out.contains("- [ ] First check step"), "{out}");
        assert!(out.contains("- [ ] Second check step"), "{out}");
        assert!(out.contains("- [ ] Verify archives \u{2014} ask the librarian"), "{out}");
        assert!(out.find("## Work to verify").unwrap() < out.find("## Chosen").unwrap(), "{out}");
        for needle in ["## Rules", "## Open ideas", "## Set aside", "## Ruled out"] {
            assert!(out.contains(needle), "missing {needle} in:\n{out}");
        }
    }

    #[test]
    fn task3_exports_fall_back_to_derived_board_without_board_nodes() {
        let g = sample_graph();
        assert!(g.board_nodes.is_empty());
        let out = render_output_format(&g, &OutputFormat::DecisionNote);
        assert!(out.contains("Main Module"), "derived idea missing:\n{out}");
        assert!(out.contains("No cellular modem"), "non-goal rule missing:\n{out}");
        assert!(out.contains("Verify leakage at +60C"), "open spike from module warrant missing:\n{out}");
    }

    fn section_of<'a>(text: &'a str, heading: &str) -> &'a str {
        let start = text.find(heading).unwrap_or_else(|| panic!("missing {heading} in:\n{text}"));
        let rest = &text[start + heading.len()..];
        match rest.find("\n## ") {
            Some(end) => &text[start..start + heading.len() + end],
            None => &text[start..],
        }
    }

    #[test]
    fn round2_parked_and_dropped_checks_leave_to_check_and_checklist() {
        use crate::models::{BoardNode, BoardNodeKind, BoardNodeState};
        let mut g = board_export_graph();
        let node = |id: &str, kind: BoardNodeKind, state: BoardNodeState, text: &str| BoardNode {
            id: id.to_string(), kind, state, text: text.to_string(), detail: String::new(), x: 0.0, y: 0.0, source_ref: None,
        };
        g.board_nodes.push(node("n_parked_check", BoardNodeKind::Check, BoardNodeState::Park, "Parked check"));
        g.board_nodes.push(node("n_dropped_check", BoardNodeKind::Check, BoardNodeState::Drop, "Dropped check"));
        // An ordered step represented by the parked check sticky.
        g.ordered_checks.insert(0, crate::models::OrderedCheck { id: "parked_step".to_string(), label: "Parked check".to_string(), rationale: "later".to_string(), requires_options: vec![], incompatible_options: vec![] });
        let notes = render_output_format(&g, &OutputFormat::DecisionNote);
        let to_check = section_of(&notes, "## To check");
        assert!(!to_check.contains("Parked check"), "parked check must leave To check:\n{to_check}");
        assert!(!to_check.contains("Dropped check"), "dropped check must leave To check:\n{to_check}");
        assert!(to_check.contains("1. First check step"), "remaining steps renumber:\n{to_check}");
        assert!(section_of(&notes, "## Set aside").contains("Parked check"), "{notes}");
        assert!(section_of(&notes, "## Ruled out").contains("Dropped check"), "{notes}");
        let checklist = render_output_format(&g, &OutputFormat::Checklist);
        assert!(!checklist.contains("- [ ] Parked check"), "{checklist}");
        assert!(!checklist.contains("- [ ] Dropped check"), "{checklist}");
        assert!(checklist.contains("- [ ] First check step"), "{checklist}");
    }

    #[test]
    fn round2_outline_and_checklist_carry_conflicts_evidence_connections() {
        let g = board_export_graph();
        let outline = render_output_format(&g, &OutputFormat::Outline);
        for heading in ["## Conflicts to resolve", "## Evidence", "## Connections"] {
            assert!(outline.contains(heading), "outline missing {heading}:\n{outline}");
        }
        assert!(section_of(&outline, "## Conflicts to resolve").contains("conflicts with"), "{outline}");
        assert!(section_of(&outline, "## Evidence").contains("Cold test passed"), "{outline}");
        let checklist = render_output_format(&g, &OutputFormat::Checklist);
        for heading in ["## Conflicts to resolve", "## Evidence", "## Connections"] {
            assert!(checklist.contains(heading), "checklist missing {heading}:\n{checklist}");
        }
        assert!(section_of(&checklist, "## Evidence").contains("Cold test passed"), "{checklist}");
        assert!(section_of(&checklist, "## Connections").contains("Conflicts with"), "{checklist}");
    }

    #[test]
    fn final_agent_bundle_and_human_exports_skip_provisional_rejects() {
        let mut g = sample_graph();
        g.resource_borders.push(ResourceBorder { provisional: true, id: "compute_or_assay_cost_usd".to_string(), label: "compute_or_assay_cost_usd <= 500 USD SOFT".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: false, stretch_ceiling: None });
        g.resource_borders.push(ResourceBorder { provisional: true, id: "turnaround_days".to_string(), label: "turnaround_days <= 30 days SOFT".to_string(), ceiling: 30.0, unit: "days".to_string(), hard_limit: false, stretch_ceiling: None });
        let arg = |id: &str, claim: &str| ArgumentNode { id: id.to_string(), claim: claim.to_string(), grounds: vec!["reason".to_string()], warrant: String::new(), rebutters: vec![], undercutters: vec![], supports: vec![] };
        g.modules.push(Module {
            id: "rejected_options".to_string(), name: "Rejected Options".to_string(), purpose: "Candidates explicitly ruled out.".to_string(), aggregate_summary: String::new(), phase: WorkspacePhase::PossibilitySpace, decisions: vec![],
            arguments: vec![
                arg("rej-prov1", "Rejected: provisional compute_or_assay_cost_usd ceiling \u{2014} I did not set this budget"),
                arg("rej-prov2", "Rejected: provisional turnaround_days ceiling \u{2014} I did not set this deadline"),
                arg("rej-beta", "Rejected: Beta path \u{2014} busts the unit BOM hard cap"),
            ],
            resource_draws: BTreeMap::new(), parent_ideas: vec![],
        });
        let rej_scen = |id: &str, stimulus: &str| ScenarioTest { id: id.to_string(), module_id: Some("rejected_options".to_string()), stimulus: stimulus.to_string(), context: "Explicitly rejected candidate".to_string(), expected_outcome: "Do not use: reason".to_string(), is_veto_invariant: false };
        g.scenarios.push(rej_scen("rej-prov1", "provisional compute_or_assay_cost_usd ceiling"));
        g.scenarios.push(rej_scen("rej-prov2", "provisional turnaround_days ceiling"));
        g.scenarios.push(rej_scen("rej-beta", "Beta path"));
        let bundle_debug = format!("{:?}", compile_agent_bundle(&g));
        assert!(!bundle_debug.contains("provisional compute_or_assay_cost_usd"), "agent bundle leaked provisional reject: {bundle_debug}");
        assert!(!bundle_debug.contains("turnaround_days ceiling"), "agent bundle leaked provisional reject: {bundle_debug}");
        assert!(bundle_debug.contains("Beta path"), "genuine rejection kept in bundle: {bundle_debug}");
        for format in [OutputFormat::Decision, OutputFormat::Spec, OutputFormat::Slides] {
            let out = render_output_format(&g, &format);
            assert!(!out.contains("provisional compute_or_assay_cost_usd"), "{format:?} leaked: {out}");
            assert!(!out.contains("provisional turnaround_days"), "{format:?} leaked: {out}");
            assert!(out.contains("Beta path"), "{format:?} must keep genuine rejection: {out}");
        }
    }

    #[test]
    fn round2_provisional_border_rejects_never_render_in_exports() {
        use crate::models::{BoardNode, BoardNodeKind, BoardNodeState};
        let mut g = board_export_graph();
        g.resource_borders.push(ResourceBorder { provisional: true, id: "compute_or_assay_cost_usd".to_string(), label: "compute_or_assay_cost_usd <= 500 USD SOFT".to_string(), ceiling: 500.0, unit: "USD".to_string(), hard_limit: false, stretch_ceiling: None });
        g.board_nodes.push(BoardNode { id: "n_prov".to_string(), kind: BoardNodeKind::Idea, state: BoardNodeState::Drop, text: "provisional compute_or_assay_cost_usd ceiling".to_string(), detail: "I did not set this budget".to_string(), x: 0.0, y: 0.0, source_ref: None });
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let out = render_output_format(&g, &format);
            assert!(!out.contains("provisional compute_or_assay_cost_usd"), "{format:?} leaked provisional reject:\n{out}");
            assert!(!out.contains("compute_or_assay_cost_usd"), "{format:?} leaked raw border id:\n{out}");
        }
    }

    #[test]
    fn gate5_board_exports_include_solver_conflicts_and_humanize() {
        use crate::models::{BoardNode, BoardNodeKind, BoardNodeState};
        use crate::morphology::{MorphologicalDimension, OptionCost};
        // #9: a chosen $165 hall over a $100 budget is listed in all layouts.
        let mut g: ProspectGraph = toml::from_str("id = \"g5\"\ntitle = \"Prospector Session\"").expect("minimal graph");
        g.vision_statement = "Choose a venue for the local fair".to_string();
        g.resource_borders.push(ResourceBorder { provisional: false, id: "budget_usd".to_string(), label: "Budget <= 100 USD".to_string(), ceiling: 100.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None });
        g.morphology = Some(MorphologicalField { dimensions: vec![MorphologicalDimension { id: "venue".to_string(), label: "Venue".to_string(), options: vec!["premium_hall".to_string(), "Library annex".to_string()] }], incompatibilities: vec![] });
        g.morphology_commitments.locked.insert("venue".to_string(), "premium_hall".to_string());
        for (o, c) in [("premium_hall", 165.0), ("Library annex", 40.0)] {
            g.morphology_commitments.option_costs.push(OptionCost { dimension: "venue".to_string(), option: o.to_string(), border_id: "budget_usd".to_string(), lower: c, upper: c });
        }
        g.board_nodes.push(BoardNode { id: "q".to_string(), kind: BoardNodeKind::Check, state: BoardNodeState::Open, text: "Can the venue lend tables?".to_string(), detail: "To verify: Can the venue lend tables?".to_string(), x: 0.0, y: 0.0, source_ref: None });
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let out = render_output_format(&g, &format);
            assert!(out.starts_with("# Choose a venue for the local fair\n"), "{format:?} title policy:\n{out}");
            assert!(out.contains("## Conflicts to resolve") && out.contains("Budget limit exceeded ($165 committed vs $100 limit)"), "{format:?} omits overrun:\n{out}");
            assert!(!out.contains("To verify"), "{format:?} repeats the check:\n{out}");
            assert!(out.ends_with("\n") && !out.ends_with("\n\n"), "{format:?} newline policy");
        }
        assert_eq!(clean_text("Locked venue=premium_hall and wifi_link"), "Locked Venue = Premium hall and Wi-Fi link");
        assert_eq!(fmt_num(1234.5), "1,234.5");
        assert_eq!(fmt_num(165.0), "165");
    }

    #[test]
    fn gate5_schedule_windows_export_in_plain_words() {
        use crate::solvers::stnu::{LinkKind, TemporalLink};
        let mut g: ProspectGraph = toml::from_str("id = \"g5t\"\ntitle = \"Reserve a venue\"").expect("minimal graph");
        for (id, lo, hi) in [("allow_for_setup", 12.0, 20.0), ("opening_deadline", 1.0, 8.0)] {
            g.temporal_links.push(TemporalLink { id: id.to_string(), source_event: "get_approval".to_string(), target_event: "event_opens".to_string(), lower: lo, upper: hi, kind: LinkKind::Requirement });
        }
        let out = render_output_format(&g, &OutputFormat::DecisionNote);
        assert!(out.contains("Schedule windows can\u{2019}t all be met"), "{out}");
        assert!(out.contains("\u{201c}Allow for setup\u{201d} (Get approval to Event opens: 12\u{2013}20)"), "{out}");
        for jargon in ["negative cycle", "contingenc", "Requirement network"] {
            assert!(!out.contains(jargon), "jargon {jargon}: {out}");
        }
    }

    #[test]
    fn t6_genuine_schedule_conflict_shows_both_sides_with_units() {
        // Audit finding 4 companion: a genuine missed deadline still
        // conflicts, and the diagnostic carries BOTH sides' full labels
        // with units -- never a mid-word-truncated slug or bare numbers.
        use crate::models::{ResourceBorder, ScenarioTest};
        use crate::solvers::stnu::{LinkKind, TemporalLink};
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
        g.scenarios.push(ScenarioTest {
            id: "grow_out_cycle_before_first_returned_seed_lead_t".to_string(),
            module_id: None,
            stimulus: "Grow-out cycle before first returned seed lead time is 5-8 months".to_string(),
            context: "AtomicFacts constraint/veto".to_string(),
            expected_outcome: "Grow-out cycle before first returned seed lead time is 5-8 months".to_string(),
            is_veto_invariant: false,
        });
        let out = render_output_format(&g, &OutputFormat::DecisionNote);
        assert!(out.contains("Schedule windows can\u{2019}t all be met"), "{out}");
        assert!(out.contains("Grow-out cycle before first returned seed lead time is 5-8 months"), "full window label missing: {out}");
        assert!(out.contains("5\u{2013}8 months"), "window units missing: {out}");
        assert!(out.contains("Deployment deadline <= 4 weeks"), "deadline label missing: {out}");
        assert!(out.contains("0\u{2013}4 weeks"), "deadline range with units missing: {out}");
        assert!(!out.contains("seed le\u{201d}"), "mid-word truncated slug leaked: {out}");
    }

    #[test]
    fn t6_mycelium_session_exports_clean_once_and_answered_omitted() {
        // Audit finding 7 regression on the recorded from-scratch
        // session graph: all three Markdown layouts must render each
        // check action once, with no internal markers or snake_case,
        // no mid-word truncation, and no answered prior replies
        // masquerading as open tasks.
        let g: ProspectGraph = toml::from_str(include_str!("../tests/fixtures/mycelium-session-graph.toml"))
            .expect("mycelium fixture loads");
        let snake_tokens = |out: &str| -> Vec<String> {
            let mut bad = Vec::new();
            for tok in out.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                if tok.contains('_')
                    && tok.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    && tok.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                {
                    bad.push(tok.to_string());
                }
            }
            bad
        };
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let out = render_output_format(&g, &format);
            assert!(!out.contains("spike:"), "{format:?} leaked spike marker:\n{out}");
            assert!(!out.contains('\u{2026}'), "{format:?} truncated mid-word:\n{out}");
            assert!(snake_tokens(&out).is_empty(), "{format:?} leaked snake_case {:?}:\n{out}", snake_tokens(&out));
            // No bullet repeats a segment of itself (the old warrant
            // lines restated the assumption and the action twice).
            for line in out.lines() {
                let Some(content) = line.strip_prefix("- [ ] ").or_else(|| line.strip_prefix("- ")) else { continue };
                let segs: Vec<String> = content
                    .split(" \u{2014} ")
                    .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase())
                    .collect();
                for (i, a) in segs.iter().enumerate() {
                    for b in segs.iter().skip(i + 1) {
                        assert!(a != b && !a.is_empty(), "{format:?} duplicate segment in line: {line}");
                        let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
                        assert!(
                            !(long.starts_with(short.trim_end_matches('\u{2026}')) && short.len() >= 12),
                            "{format:?} repeated/truncated segment in line: {line}"
                        );
                    }
                }
            }
            // Answered prior replies are not open tasks.
            assert!(!out.contains("- [ ] Try twins first"), "{format:?} answered reply as task:\n{out}");
            assert!(!out.contains("- [ ] Yes, I would keep"), "{format:?} answered reply as task:\n{out}");
        }
        // A genuine warrant action survives, exactly once per layout.
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let out = render_output_format(&g, &format);
            assert_eq!(
                out.matches("construct a small network where their predictions diverge").count(),
                1,
                "{format:?} action must appear once:\n{out}"
            );
        }
        let checklist = render_output_format(&g, &OutputFormat::Checklist);
        assert!(!checklist.contains("Yes, I would keep a real history effect"), "answered reply in checklist:\n{checklist}");
        assert!(!checklist.contains("Permute matched junctions first, then shuffle"), "answered reply in checklist:\n{checklist}");
    }

    #[test]
    fn t6_seed390_stored_board_exports_dedupe_warrant_actions() {
        // The captured seed graph carries pre-fix synced board notes
        // whose details restate the claim and repeat the action
        // (truncated inside the warrant, full in the undercutter).
        // Exports must still show each action once, in full, with no
        // internal marker -- even without a re-sync.
        let g: ProspectGraph = toml::from_str(include_str!("../tests/fixtures/seed390-graph.toml"))
            .expect("seed390 fixture loads");
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let out = render_output_format(&g, &format);
            assert!(!out.contains("spike:"), "{format:?} leaked spike marker:\n{out}");
            assert_eq!(out.matches("survey 20 households").count(), 1, "{format:?} action repeated:\n{out}");
            assert!(out.contains("already garden and how many have saved seed before"), "{format:?} full action missing:\n{out}");
            assert!(!out.contains("alre\u{2026}"), "{format:?} truncated action kept:\n{out}");
            assert_eq!(out.matches("Neighbors will return seed, or at least keep the box").count(), 1, "{format:?} assumption repeated:\n{out}");
            // Reaudit #7: legacy purposes/details already cut mid-word
            // ("worst mo\u{2026}", "crop t\u{2026}", "and lo\u{2026}") must
            // never export that way — the full source text wins when
            // the graph carries it (the foil scenario outcome), and
            // otherwise the fragment ends at a word boundary.
            assert!(!out.contains('\u{2026}'), "{format:?} leaked a legacy mid-word fragment:\n{out}");
            assert!(!out.contains("worst mo\u{2026}") && !out.contains("crop t\u{2026}"), "{format:?} leaked fragment:\n{out}");
            assert!(out.contains("loses trust within one season"), "{format:?} fuller foil reason missing:\n{out}");
        }
    }

    #[test]
    fn reaudit_r5_seed390_sync_before_export_matches_enrich_first_offline() {
        // Reaudit R5: the server syncs the board before rendering,
        // and sync used to strip truncation markers (trimming the
        // final partial word) before the exporters could recover
        // fuller sources or dedupe marked segments. The captured
        // phone seed then repeated "survey 20 households" twice in
        // one check and ended a rejected idea at "dead seed and".
        // Sync must recover + dedupe BEFORE trimming, so
        // sync+export equals the enrich-first offline output.
        let offline: ProspectGraph = toml::from_str(include_str!("../tests/fixtures/seed390-graph.toml")).expect("seed390 fixture loads");
        let mut synced = offline.clone();
        crate::elicitation::sync_board_from_graph(&mut synced);
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let expected = render_output_format(&offline, &format);
            let out = render_output_format(&synced, &format);
            assert_eq!(out.matches("survey 20 households").count(), 1, "{format:?} check segment duplicated after sync:\n{out}");
            assert_eq!(
                out.matches("survey 20 households or the neighborhood group this week, counting how many").count(),
                1,
                "{format:?} check segment duplicated after sync:\n{out}"
            );
            assert!(out.contains("already garden and how many have saved seed before"), "{format:?} full check action missing after sync:\n{out}");
            assert!(out.contains("loses trust within one season"), "{format:?} rejected idea cut at 'dead seed and' after sync:\n{out}");
            assert!(!out.contains('\u{2026}'), "{format:?} truncated fragment leaked after sync:\n{out}");
            assert_eq!(out, expected, "{format:?} sync+export differs from enrich-first offline output:\n{out}\n--- enrich-first offline ---\n{expected}");
        }
    }

    #[test]
    fn reaudit_r4_title_prefix_of_authored_detail_survives_verbatim_all_layouts() {
        // Reaudit R4: a title that is the first letters of a longer
        // authored word must not be stripped from the start of the
        // detail. `Call Jo` + `Call Jordan; order labels` used to
        // export as `Call Jo \u{2014} rdan; order labels`, `Book` +
        // `Bookkeeping due Friday` as `Book \u{2014} keeping due
        // Friday`, and `Water` + `Waterproof the shed ...` as
        // `Water \u{2014} proof the shed ...`. Only a title followed
        // by a complete delimiter (`:` / ` \u{2014} ` / `;` / end of
        // text) is a known generated repetition eligible for
        // stripping; authored details otherwise export verbatim.
        // The earlier N6 instruction (`Call Jo; Call Jordan; ...`
        // under `Calendar`) is covered alongside them.
        use crate::models::{BoardNode, BoardNodeKind, BoardNodeState};
        let mut g: ProspectGraph = toml::from_str("id = \"g6r4\"\ntitle = \"Spring work\"\n").expect("minimal graph");
        let node = |id: &str, text: &str, detail: &str, source: Option<&str>, y: f64| BoardNode {
            id: id.to_string(), kind: BoardNodeKind::Idea, state: BoardNodeState::Open, text: text.to_string(), detail: detail.to_string(), x: 0.0, y, source_ref: source.map(str::to_string),
        };
        g.board_nodes = vec![
            node("n1", "Call Jo", "Call Jordan; order labels", Some("module:arch-call_jo"), 0.0),
            node("n2", "Book", "Bookkeeping due Friday", Some("module:arch-book"), 100.0),
            node("n3", "Water", "Waterproof the shed before stocking seeds", Some("module:arch-water"), 200.0),
            node("n4", "Calendar", "Call Jo; Call Jordan; order labels", None, 300.0),
            // Known generated repetitions: title + complete delimiter.
            node("n5", "Paint", "Paint: mix the colours", None, 400.0),
            node("n6", "Brush", "Brush \u{2014} buy new brushes", None, 500.0),
            node("n7", "Glue", "Glue; order more glue", None, 600.0),
            node("n8", "Labels", "labels", None, 700.0),
        ];
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let out = render_output_format(&g, &format);
            assert!(out.contains("Call Jo \u{2014} Call Jordan; order labels"), "{format:?} R4 Call Jo instruction corrupted:\n{out}");
            assert!(out.contains("Book \u{2014} Bookkeeping due Friday"), "{format:?} R4 Book instruction corrupted:\n{out}");
            assert!(out.contains("Water \u{2014} Waterproof the shed before stocking seeds"), "{format:?} R4 Water instruction corrupted:\n{out}");
            assert!(out.contains("Calendar \u{2014} Call Jo; Call Jordan; order labels"), "{format:?} N6 instruction lost or altered:\n{out}");
            assert!(!out.contains("Call Jo \u{2014} rdan"), "{format:?} R4 corruption leaked:\n{out}");
            assert!(!out.contains("Book \u{2014} keeping"), "{format:?} R4 corruption leaked:\n{out}");
            assert!(!out.contains("Water \u{2014} proof"), "{format:?} R4 corruption leaked:\n{out}");
            // Generated repetitions with a complete delimiter still strip.
            assert!(out.contains("Paint \u{2014} mix the colours"), "{format:?} colon repetition not stripped:\n{out}");
            assert!(!out.contains("Paint \u{2014} Paint:"), "{format:?} colon repetition kept:\n{out}");
            assert!(out.contains("Brush \u{2014} buy new brushes"), "{format:?} em-dash repetition not stripped:\n{out}");
            assert!(!out.contains("Brush \u{2014} Brush"), "{format:?} em-dash repetition kept:\n{out}");
            assert!(out.contains("Glue \u{2014} order more glue"), "{format:?} semicolon repetition not stripped:\n{out}");
            assert!(!out.contains("Glue \u{2014} Glue;"), "{format:?} semicolon repetition kept:\n{out}");
            assert!(!out.contains("Labels \u{2014} labels"), "{format:?} end-of-text repetition kept:\n{out}");
        }
    }

    #[test]
    fn reaudit_n6_authored_detail_survives_verbatim_all_layouts() {
        // Reaudit N6: a complete authored instruction that is a plain
        // prefix of another segment (`Call Jo` of `Call Jordan`) is
        // NOT a truncated duplicate and must export verbatim in all
        // three layouts.
        use crate::models::{BoardNode, BoardNodeKind, BoardNodeState};
        let mut g: ProspectGraph = toml::from_str("id = \"g6n6\"\ntitle = \"Spring work\"\n").expect("minimal graph");
        let node = |id: &str, kind: BoardNodeKind, text: &str, detail: &str, y: f64| BoardNode {
            id: id.to_string(), kind, state: BoardNodeState::Open, text: text.to_string(), detail: detail.to_string(), x: 0.0, y, source_ref: None,
        };
        g.board_nodes = vec![
            node("n1", BoardNodeKind::Idea, "New project", "", 0.0),
            node("n2", BoardNodeKind::Idea, "Old project", "", 100.0),
            node("n3", BoardNodeKind::Idea, "Calendar", "Call Jo; Call Jordan; order labels", 200.0),
            node("n4", BoardNodeKind::Rule, "Stay within budget, because budget is a hard border", "archetypes must fit the cap", 300.0),
        ];
        for format in [OutputFormat::DecisionNote, OutputFormat::Outline, OutputFormat::Checklist] {
            let out = render_output_format(&g, &format);
            assert!(out.contains("Calendar \u{2014} Call Jo; Call Jordan; order labels"), "{format:?} authored detail lost or altered:\n{out}");
            assert!(!out.contains("hard border"), "{format:?} leaked internal term:\n{out}");
            assert!(!out.contains("archetypes"), "{format:?} leaked internal term:\n{out}");
            assert!(out.contains("limit") && out.contains("options must fit the cap"), "{format:?} scrubbed wording missing:\n{out}");
        }
    }

    #[test]
    fn reaudit_4_schedule_labels_survive_manual_clash_nodes() {
        // Reaudit #4 long case: an extra board clash with manually
        // supplied nodes replaces the synced board, so board sync
        // deletes the grow-out rule's backing scenario/argument.
        // Diagnostics and exports must still carry BOTH sides' full
        // labels + units + the synthesized deadline.
        use crate::models::{BoardEdge, BoardEdgeKind, BoardNode, BoardNodeKind, BoardNodeState};
        let mut g: ProspectGraph = toml::from_str(include_str!("../tests/fixtures/seed390-graph.toml")).expect("seed390 fixture loads");
        g.resource_borders[1] = ResourceBorder {
            provisional: false,
            id: "schedule_weeks".to_string(),
            label: "Deployment deadline <= 4 weeks".to_string(),
            ceiling: 4.0,
            unit: "weeks".to_string(),
            hard_limit: true,
            stretch_ceiling: None,
        };
        g.board_nodes = vec![
            BoardNode { id: "first".to_string(), kind: BoardNodeKind::Rule, state: BoardNodeState::Open, text: "Invite a live band".to_string(), detail: String::new(), x: 0.0, y: 240.0, source_ref: None },
            BoardNode { id: "second".to_string(), kind: BoardNodeKind::Rule, state: BoardNodeState::Open, text: "Keep the room quiet".to_string(), detail: String::new(), x: 320.0, y: 240.0, source_ref: None },
        ];
        g.board_edges = vec![BoardEdge { a: "first".to_string(), b: "second".to_string(), kind: BoardEdgeKind::Clash }];
        crate::elicitation::sync_graph_from_board(&mut g);
        let grow = g.temporal_links.iter().find(|l| l.lower == 5.0 && l.upper == 8.0).expect("grow-out link");
        assert_eq!(crate::workspace_solver::temporal_link_unit(&g, grow).as_deref(), Some("months"), "unit lost after sync");
        let d = crate::workspace_solver::WorkspaceSolver::new().analyze(&g);
        assert!(!d.feasible, "{d:?}");
        let member_labels: Vec<String> = d.conflicts.iter().flat_map(|c| c.members.iter().map(|m| m.label.clone())).collect();
        assert!(member_labels.iter().any(|t| t.contains("Grow-out cycle before first returned seed lead time is 5-8 months")), "member labels: {member_labels:?}");
        assert!(member_labels.iter().any(|t| t.contains("months")), "member labels: {member_labels:?}");
        assert!(member_labels.iter().any(|t| t.contains("Deployment deadline <= 4 weeks")), "member labels: {member_labels:?}");
        for s in d.temporal.as_ref().map(|t| &t.squeezed_contingencies).into_iter().flatten() {
            assert!(!s.source_text.is_empty() && !s.unit.is_empty(), "squeezed entry not enriched: {s:?}");
        }
        let out = render_output_format(&g, &OutputFormat::DecisionNote);
        assert!(out.contains("Invite a live band") && out.contains("Keep the room quiet"), "clash missing:\n{out}");
        assert!(out.contains("Grow-out cycle before first returned seed lead time is 5-8 months"), "full window label missing:\n{out}");
        assert!(out.contains("5\u{2013}8 months"), "window unit missing:\n{out}");
        assert!(out.contains("Deployment deadline <= 4 weeks") && out.contains("0\u{2013}4 weeks"), "deadline side missing:\n{out}");
        assert!(!out.contains("seed le\u{201d}"), "shortened slug leaked:\n{out}");
    }
}
