//! Translate a single message and a snapshot into a proposal. The host owns
//! the history, applies checks, and is the only component that can commit.

use crate::experiments::{Input, Proposal as Experiment};
use prospector_core::calculation::{self, Expr, Rule};
use prospector_core::decisions::{Check, Fact, Kind, Patch};
use prospector_core::menu::{self, MenuEvidence, MenuSpec, MenuStatus};
use prospector_core::reasoning::{
    ActionKind, Intent, Outcome, OwnerChoice, OwnerStatus, select_action_for,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

mod subscription;
mod table;
#[cfg(test)]
mod tests;
mod tools;

const MAX_TEXT: usize = 32 * 1024;
const MAX_PROMPT: usize = 192 * 1024;
const MAX_REPLY: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(120);
const INSTRUCTIONS: &str = include_str!("decision_provider/prompt.txt");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub patch: Option<Patch>,
    pub clarification: Option<String>,
    #[serde(default)]
    pub preview: bool,
    pub experiment: Option<Experiment>,
}

pub(crate) fn table_model(text: &str) -> Option<Patch> {
    let menu = table::extract(text)?;
    let target = &menu.target;
    Some(Patch {
        objective: Some(format!("Find the smallest {target} concession that keeps all other limits.")),
        menu: Some(menu),
        scope: Some("One option per row. Exact additive base costs and all supplied exclusions. Check the extracted model before adopting a change.".into()),
        ..Default::default()
    })
}

pub fn propose(
    provider: &str,
    model: Option<&str>,
    text: &str,
    intent: Intent,
    context: &Value,
    max_words: usize,
) -> Result<Proposal, String> {
    if text.trim().is_empty() || text.len() > MAX_TEXT {
        return Err("Supply a message of 1 to 32768 bytes.".into());
    }
    if provider == "mock" {
        return Ok(capture(text, context));
    }
    // A complete, explicitly priced comparison needs neither a generative
    // search nor a round trip to a provider. Existing records go through
    // proposal review before displacing any rules, locks or priorities.
    if context["decision"].is_null()
        && matches!(provider, "codex" | "pi" | "claude")
        && let Some(patch) = table_model(text)
    {
        return Ok(Proposal {
            patch: Some(patch),
            clarification: None,
            preview: hypothetical(text),
            experiment: None,
        });
    }
    let cli = subscription::Cli::new(provider, model)?;
    let deadline = Instant::now() + DEADLINE;
    let mut proposal = translate(text, intent, context, max_words, |prompt| {
        cli.complete(prompt, deadline)
    })?;
    if context["decision"].is_null()
        && let Some(patch) = proposal.patch.as_mut()
    {
        preserve_source(text, patch);
    }
    Ok(proposal)
}

fn label_scenario(proposal: &mut Proposal) {
    if proposal.preview
        && let Some(patch) = &mut proposal.patch
    {
        for f in &mut patch.facts {
            if f.source == "Current message" {
                f.source = "Owner proposal".into();
            }
        }
    }
}

fn instructions_for(input: &Value) -> String {
    let text = input["text"].as_str().unwrap_or_default().to_lowercase();
    let quantitative = input["experiments_enabled"] == true
        || text.contains(|c: char| c.is_ascii_digit())
        || input["facts"]
            .as_array()
            .is_some_and(|facts| facts.iter().any(|f| f["value"].is_number()))
        || ["checks", "menu", "contingencies"].iter().any(|key| {
            let item = &input["decision"][*key];
            !item.is_null() && item.as_array().is_none_or(|a| !a.is_empty())
        })
        || [
            "budget",
            "threshold",
            "limit",
            "cost",
            "recurring",
            "percentile",
        ]
        .iter()
        .any(|word| text.contains(word));
    let scout = input["project_search"] == true;
    let solvable = quantitative
        || scout
        || [
            "schedul",
            "deadline",
            "depend",
            "cycle",
            "sequence",
            "rank",
            "criteria",
            "compare",
            "trade-off",
            "tradeoff",
            "hypothes",
            "rival",
        ]
        .iter()
        .any(|word| text.contains(word));
    INSTRUCTIONS
        .replace("\r\n", "\n")
        .split("\n\n")
        .take_while(|part| {
            input["experiments_enabled"] == true
                || !part.starts_with("Optional numerical experiment")
        })
        .filter(|part| solvable || !part.starts_with("Optional solver calls"))
        .filter(|part| scout || !part.starts_with("Optional project search"))
        .filter(|part| {
            quantitative
                || ![
                    "Every feasibility calculation",
                    "For a nearest-rank",
                    "For recurring decisions",
                    "Optional patch.menu",
                ]
                .iter()
                .any(|prefix| part.starts_with(prefix))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[test]
fn match_instructions_to_the_active_decision() {
    let simple = instructions_for(&json!({"text":"Choose a narrative voice"}));
    let numeric = instructions_for(&json!({"text":"Fit 32 samples"}));
    assert!(!simple.contains("Every feasibility calculation"));
    assert!(numeric.contains("Every feasibility calculation"));
    assert!(!numeric.contains("Optional numerical experiment"));
    assert!(!simple.contains("Optional solver calls"));
    assert!(numeric.contains("Optional solver calls"));
    assert!(!numeric.contains("Optional project search"));
    let scout = instructions_for(&json!({"text":"Choose a voice","project_search":true}));
    assert!(scout.contains("Optional solver calls") && scout.contains("Optional project search"));
    assert!(
        instructions_for(&json!({"experiments_enabled":true}))
            .contains("Optional numerical experiment")
    );
}

fn translate(
    text: &str,
    intent: Intent,
    context: &Value,
    max_words: usize,
    mut complete: impl FnMut(String) -> Result<String, String>,
) -> Result<Proposal, String> {
    // Never forward the entire request, inline state, experiment settings,
    // retry receipts, history or host transcript to a subscription provider.
    // The project root stays on the host. The provider only learns whether
    // it can ask for a search.
    let root = context["project_root"].as_str().filter(|r| !r.is_empty());
    let input = json!({
        "text":text, "intent":intent, "max_words":max_words,
        "decision":context.get("decision"), "facts":context.get("facts"),
        "temporary":context["temporary"] == true,
        "experiments_enabled":context["experiments_enabled"] == true && !hypothetical(text),
        "project_search":root.is_some()
    });
    let instructions = instructions_for(&input);
    let original = format!("{instructions}\nInput JSON\n{input}");
    // Reserve space for the one possible, fixed-size repair instruction.
    if original.len() > MAX_PROMPT - 512 {
        return Err("The decision and evidence are too large for one provider request.".into());
    }
    // Solver rounds share the turn's deadline. Stop offering them halfway so
    // there is time left for the answer itself.
    let started = Instant::now();
    let mut tools = tools::Session::new(root, (MAX_PROMPT - 1536).saturating_sub(original.len()));
    let mut prompt = original.clone();
    let mut asked_for_preview = false;
    let raw = loop {
        let raw = complete(prompt.clone())?;
        let wire = (raw.len() <= MAX_REPLY)
            .then(|| crate::decision_service::parse(raw.as_bytes()).ok())
            .flatten()
            .unwrap_or_default();
        // A branch isolated in any round stays isolated.
        asked_for_preview |= wire["preview"] == true;
        match tools::request(&wire) {
            Some(request) if tools.open() => {
                tools.round(request);
                if started.elapsed() > DEADLINE / 2 {
                    tools.close();
                }
                prompt = format!("{original}{}", tools.transcript());
            }
            _ => break raw,
        }
    };
    let isolate = |proposal: &mut Proposal| {
        if asked_for_preview && proposal.patch.is_some() {
            proposal.preview = true;
            proposal.experiment = None;
        }
        label_scenario(proposal);
    };
    let (problem, fallback) = match parse(&raw, text, &input) {
        Ok(mut proposal) => match proposal
            .patch
            .as_ref()
            .and_then(|p| calculation_feedback(p, &input))
        {
            Some(problem) => (problem, Some(proposal)),
            None => {
                isolate(&mut proposal);
                return Ok(proposal);
            }
        },
        Err(problem) => (problem, None),
    };
    // One repair for a broken proposal or a check the calculator could not use.
    // Give the provider a fixed reason, never untrusted completion text.
    let repair = format!(
        "Your last proposal was rejected. {problem} Produce a fresh answer from the original input. Do not return tool_calls.\n{prompt}"
    );
    let retry = complete(repair).and_then(|answer| {
        let mut proposal = parse(&answer, text, &input)
            .map_err(|reason| format!("Provider proposal rejected after one repair. {reason}"))?;
        isolate(&mut proposal);
        Ok(proposal)
    });
    // A valid proposal may carry an explicitly unsupported check. Keep that
    // limitation if an optional repair fails, without launching an experiment.
    match (retry, fallback) {
        // A second attempt at arithmetic cannot gain execution authority
        // or silently adopt a branch that the first attempt isolated.
        (Ok(mut repaired), Some(original)) => {
            repaired.preview |= original.preview && repaired.patch.is_some();
            if repaired.preview || original.experiment.is_none() {
                repaired.experiment = None;
            }
            label_scenario(&mut repaired);
            Ok(repaired)
        }
        (Err(_), Some(original)) if original.experiment.is_none() => Ok(original),
        (result, _) => result,
    }
}

fn fact_ids(context: &Value) -> BTreeSet<&str> {
    context["facts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|fact| fact["id"].as_str())
        .collect()
}

// A model can recognize a hypothetical in any language. Keep an independent
// backstop for ordinary preview requests even if its reply omits the flag.
fn hypothetical(text: &str) -> bool {
    let words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let line = format!(" {words} ");
    [
        " what if ",
        " what happens if ",
        " what would happen if ",
        " suppose ",
        " supposing ",
        " hypothetically ",
        " hypothetical ",
        " preview this ",
        " as a preview ",
        " without saving ",
        " don t save ",
        " do not save ",
        " imagine we ",
        " if we were to ",
        " if we had ",
        " if we changed ",
        " if we raised ",
    ]
    .iter()
    .any(|pattern| line.contains(*pattern))
        || line.starts_with(" preview ")
        || text
            .split_terminator(['.', '!', '?', '\n', ';'])
            .any(|sentence| {
                let sentence = sentence.trim().to_lowercase();
                // A criterion for changing one's mind belongs to the decision.
                // Keep an explicit alternative in another sentence isolated.
                if sentence.contains("change my mind") || sentence.contains("change our minds") {
                    return false;
                }
                let conditional = sentence.starts_with("if ") || sentence.contains(" if ");
                conditional
                    && (sentence.starts_with("would ")
                        || sentence.starts_with("could ")
                        || sentence.contains(" were ")
                        || sentence.contains(" instead")
                        || sentence.contains(" would ")
                        || sentence.contains(" could "))
            })
}

// The owner record is authoritative for the question. A linked ask may
// omit redundant phrasing. This grants no new preference or commitment.
fn complete_owner_links(wire: &mut Value) {
    let Some(owners) = wire.pointer("/patch/owners").and_then(Value::as_array) else {
        return;
    };
    let questions = owners
        .iter()
        .filter_map(|o| {
            if o["status"] == "open" && o["consequential"] == true {
                Some((
                    o["id"].as_str()?.to_owned(),
                    o["question"].as_str()?.to_owned(),
                ))
            } else {
                None
            }
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    if let Some(candidates) = wire
        .pointer_mut("/patch/reasoning/candidates")
        .and_then(Value::as_array_mut)
    {
        for c in candidates {
            if c["kind"] == "ask"
                && let Some(question) = c["owner"].as_str().and_then(|id| questions.get(id))
            {
                if c.get("text").is_none() {
                    c["text"] = json!(question);
                }
                if c.get("reason").is_none() {
                    c["reason"] =
                        json!("The owner has an open choice that affects the final commitment.");
                }
            }
        }
    }
}

fn parse(raw: &str, text: &str, context: &Value) -> Result<Proposal, &'static str> {
    const SHAPE: &str = "Return only a clarification, or a patch with at most one optional sibling, preview or experiment. Use the specified JSON field names and types.";
    if raw.len() > MAX_REPLY {
        return Err("Use less than 64 KiB of JSON.");
    }
    // Detect duplicate keys before any normalization, including keys in
    // dynamic cost and outcome maps. Never echo provider text in a repair.
    let mut wire = crate::decision_service::parse(raw.as_bytes()).map_err(|_| SHAPE)?;
    // Tool requests are handled before this point and never form a proposal.
    if wire.get("tool_calls").is_some() {
        return Err(tools::CLOSED);
    }
    complete_owner_links(&mut wire);
    let mut proposal: Proposal = serde_json::from_value(wire.clone()).map_err(|error| {
        let message = error.to_string();
        if message.contains("missing field `reason`") || message.contains("missing field `text`") {
            "Supply id, kind, text and reason for every candidate. Each fact needs id and text. Omit any unused candidate."
        } else if message.contains("missing field `consequential`") || message.contains("missing field `question`") {
            "Each owner entry needs id, question, status and consequential. Omit owner entries for factual questions."
        } else if message.contains("unknown field") {
            "Use only the documented patch fields. Place alternatives, explanations, counterexamples and candidates inside patch.reasoning. Omit unknown fields, empty placeholders and private state."
        } else {
            SHAPE
        }
    })?;
    let envelope = wire.as_object().ok_or(SHAPE)?;
    let Some(patch) = &mut proposal.patch else {
        return match proposal.clarification.as_deref() {
            Some(q) if envelope.len() == 1 && !q.trim().is_empty() && q.len() <= 1024 => {
                Ok(proposal)
            }
            _ => Err("Give a short, nonempty clarification or a patch."),
        };
    };
    if envelope.contains_key("clarification")
        || envelope.len() > 2
        || (envelope.contains_key("experiment") && !wire["experiment"].is_object())
    {
        return Err(SHAPE);
    }
    let object = wire["patch"].as_object().ok_or(SHAPE)?;
    if object.contains_key("commitment") || patch.commitment.is_some() {
        return Err("Omit commitment. Only the owner can commit.");
    }
    // Adding a new host operation to Patch must not automatically make it
    // provider-writable. The host links facts and manages dependencies.
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "objective"
                | "priority"
                | "recommendation"
                | "rationale"
                | "scope"
                | "next_test"
                | "owners"
                | "reasoning"
                | "claims"
                | "checks"
                | "primary_check"
                | "contingencies"
                | "menu"
                | "facts"
                | "withdraw"
        )
    }) {
        return Err("Use only the listed proposal fields. The host links facts and decisions.");
    }
    if let Some(priority) = &patch.priority
        && (priority.trim().is_empty() || !text.contains(priority))
    {
        return Err("Quote the chosen priority exactly from the new message or omit it.");
    }
    if !object.values().any(|v| match v {
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        Value::String(s) => !s.trim().is_empty(),
        _ => false,
    }) {
        return Err("The proposed patch is empty.");
    }
    validate_facts(patch, &wire["patch"], text, context)?;
    proposal.preview |= hypothetical(text) || changes_model(patch, context);
    let mut ids = BTreeSet::new();
    for check in patch.checks.iter().flatten() {
        if prospector_core::decisions::validate_id(&check.id).is_err() {
            return Err(ID_FORMAT);
        }
        if !ids.insert(check.id.as_str()) {
            return Err("Use each check ID at most once. Omit unchanged checks.");
        }
    }
    ids.extend(
        context["decision"]["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["id"].as_str()),
    );
    if let Some(primary) = &patch.primary_check
        && !primary.is_empty()
        && !ids.contains(primary.as_str())
    {
        return Err("Use an existing or newly supplied check ID for primary_check.");
    }
    if ids.len() > 64 {
        return Err("Keep at most 64 checks including those already saved.");
    }
    if let Some(branches) = &patch.contingencies {
        prospector_core::decisions::validate_contingencies(branches, ids)?;
    }
    if let Some(menu) = &patch.menu {
        validate_menu(menu, text)?;
    }
    if let Some(experiment) = &proposal.experiment {
        if context["experiments_enabled"] != true || proposal.preview {
            return Err(
                "Omit experiment. Experiments must be enabled and cannot accompany previews.",
            );
        }
        if wire["experiment"].get("follow_up").is_some() || experiment.follow_up.is_some() {
            return Err("Omit follow_up. Propose at most one numerical test.");
        }
        validate_experiment(experiment, patch, context)?;
    }
    validate_reasoning(patch, context, proposal.experiment.is_some())?;
    label_scenario(&mut proposal);
    Ok(proposal)
}

// A new cost model displaces the old one. Rebinding an existing check
// changes the meaning of past evidence. Either needs explicit adoption.
fn changes_model(patch: &Patch, context: &Value) -> bool {
    let current = &context["decision"];
    if patch.claims.is_some()
        && current["claims"]
            .as_array()
            .is_some_and(|list| !list.is_empty())
    {
        return true;
    }
    if let Some(branches) = &patch.contingencies
        && current["contingencies"].is_array()
        && current["contingencies"] != json!(branches)
    {
        return true;
    }
    if patch.menu.is_some() && (!current["menu"].is_null() || !current["joint"].is_null()) {
        return true;
    }
    if patch.reasoning.is_some() && !current["reasoning"]["table"].is_null() {
        return true;
    }
    patch.checks.iter().flatten().any(|check| {
        current["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|prior| {
                prior["id"] == check.id
                    && prior["rule"] != json!(check.rule)
                    && !fills_open_measurement(prior, check, patch, context)
            })
    })
}

// Filling an explicitly unresolved measurement with a supported computation
// leaves the limit and operator intact. Any existing value, commitment,
// missing input or new limit keeps the replacement on a preview branch.
fn fills_open_measurement(prior: &Value, check: &Check, patch: &Patch, context: &Value) -> bool {
    if !context["decision"]["commitment"].is_null() {
        return false;
    }
    let Ok(Rule::Compare {
        left: Expr::Fact(id),
        op,
        right,
    }) = serde_json::from_value(prior["rule"].clone())
    else {
        return false;
    };
    let Rule::Compare {
        left,
        op: next_op,
        right: next_right,
    } = &check.rule
    else {
        return false;
    };
    if op != *next_op
        || right != *next_right
        || matches!(left, Expr::Fact(_))
        || !context["facts"].as_array().into_iter().flatten().any(|f| {
            f["id"] == id
                && f["kind"] == "unresolved"
                && f["value"].is_null()
                && f["withdrawn"] != true
        })
        || patch.facts.iter().any(|f| f.id == id)
        || patch.withdraw.contains(&id)
    {
        return false;
    }
    let refs = check.rule.references();
    if !patch
        .facts
        .iter()
        .any(|f| refs.contains(&f.id) && f.input().is_some())
    {
        return false;
    }
    let evaluated = proposed_history(patch, context).evaluate(check);
    matches!(
        evaluated.evaluation.status,
        calculation::Status::Met | calculation::Status::Failed
    )
}

fn proposed_history(patch: &Patch, context: &Value) -> prospector_core::decisions::History {
    let mut h = prospector_core::decisions::History::default();
    for f in context["facts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| serde_json::from_value::<Fact>(f.clone()).ok())
        .chain(patch.facts.iter().cloned())
    {
        h.evidence.insert(f.id.clone(), vec![f]);
    }
    for key in &patch.withdraw {
        h.evidence.remove(key);
    }
    h
}

// Use the same arithmetic as the eventual transaction. Offer one repair for
// a modeling error, never for a failing verdict or simply missing evidence.
// If a repaired model remains unsupported, the ordinary evaluator says so.
// Never promote an observation or choose a unit on the provider's behalf.
fn calculation_feedback(patch: &Patch, context: &Value) -> Option<&'static str> {
    let checks = patch.checks.as_deref().unwrap_or_default();
    if checks.is_empty() {
        let request = context["text"].as_str()?.to_lowercase();
        let asked = [
            "calculate",
            "arithmetic",
            "how many",
            "how much",
            "jointly achievable",
            "jointly feasible",
            "still promise",
            "memory budget",
            "storage budget",
        ]
        .iter()
        .any(|q| request.contains(q));
        let has_numbers = [&patch.recommendation, &patch.rationale]
            .into_iter()
            .flatten()
            .any(|s| s.bytes().any(|b| b.is_ascii_digit()));
        if asked
            && has_numbers
            && patch.menu.is_none()
            && context["decision"]["checks"]
                .as_array()
                .is_none_or(Vec::is_empty)
            && (patch.facts.iter().any(|f| f.value.is_some())
                || literals(&request, false).len() >= 2
                || context["facts"].as_array().is_some_and(|facts| {
                    facts.iter().any(|f| {
                        f["withdrawn"] != true
                            && (f["value"].is_number()
                                || f["quote"]
                                    .as_str()
                                    .is_some_and(|q| !literals(q, false).is_empty()))
                    })
                }))
        {
            return Some(
                "The owner requested arithmetic. Include a typed compare check with quoted input facts. Give the calculation as an expression. If a required fact lacks numeric evidence, explain the missing piece. Never invent data to complete it.",
            );
        }
        return None;
    }
    let facts = proposed_history(patch, context);
    for check in checks {
        let result = facts.evaluate(check).evaluation;
        if result.status == calculation::Status::Unsupported {
            return Some(
                "An expression is unsupported. Check units on both sides. Multiply a 1/s rate by bytes and duration, or items/s by bytes/items and duration. Use distinct units consistently. Do not create numeric constants or change the constraint. Keep an unsupported check explicit if necessary.",
            );
        }
        if matches!(check.rule, Rule::Exponent { .. })
            && result
                .coverage
                .values()
                .any(|q| matches!(q.as_str(), "hard_bound" | "exact"))
        {
            return Some(
                "For exponent checks, only certified first-passage intervals use first_crossing. Continuous above-threshold coverage through a time uses above_through for a long clock. Use sample for an isolated value. A generic bound cannot certify a first crossing. Preserve uncertainty when certification is absent.",
            );
        }
    }
    None
}

fn validate_reasoning(
    patch: &Patch,
    context: &Value,
    active_test: bool,
) -> Result<(), &'static str> {
    let Some(reasoning) = &patch.reasoning else {
        return Ok(());
    };
    if reasoning.table.is_some() {
        return Err("Use qualitative predictions. Do not invent or replace loss tables.");
    }
    // Match the host's merge rules for existing open questions and settled
    // policies, including questions omitted from a partial update.
    let mut owners = patch.owners.clone().unwrap_or_default();
    for prior in context["decision"]["owners"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let old: OwnerChoice = serde_json::from_value(prior.clone())
            .map_err(|_| "The current owner choices could not be checked.")?;
        match owners.iter_mut().find(|o| o.id == old.id) {
            Some(o) if old.status == OwnerStatus::Settled => *o = old,
            None => owners.push(old),
            _ => {}
        }
    }
    let intent = serde_json::from_value(context["intent"].clone()).unwrap_or_default();
    let selection = select_action_for(reasoning, &owners, intent)
        .map_err(|_| "Use unique candidate IDs, valid owner links, and distinct outcome labels.")?;
    if active_test
        && selection
            .action
            .is_none_or(|a| a.kind != ActionKind::Experiment)
    {
        return Err(
            "Omit the active experiment. An owner choice or a more useful action takes precedence.",
        );
    }
    Ok(())
}

fn validate_experiment(
    test: &Experiment,
    patch: &mut Patch,
    context: &Value,
) -> Result<(), &'static str> {
    let Input::Numerical(spec) = &test.input else {
        return Err("Only built-in numerical tests may be proposed.");
    };
    // Check syntax and resource bounds only. Execution and approvals are
    // exclusively a host operation against the current saved settings.
    spec.validate()
        .map_err(|_| "Use a valid bounded numerical spec or omit experiment.")?;
    let valid = |s: &str, limit| {
        !s.trim().is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
    };
    if !valid(&test.purpose, 2048)
        || !valid(&test.expected_cost, 512)
        || !(2..=16).contains(&test.outcomes.len())
    {
        return Err(
            "Give the test a purpose, expected cost and two to sixteen predicted outcomes.",
        );
    }
    let mut labels = BTreeSet::new();
    let mut effects = BTreeSet::new();
    for o in &test.outcomes {
        if !valid(&o.label, 128)
            || !valid(&o.effect, 2048)
            || !labels.insert(o.label.trim().to_lowercase())
        {
            return Err("Give each prediction a distinct short label and a concrete effect.");
        }
        effects.insert(
            o.effect
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .trim_end_matches(['.', '!', '?'])
                .to_lowercase(),
        );
    }
    if effects.len() < 2 {
        return Err("Omit experiments whose outcomes lead to the same action.");
    }
    let mut seen = BTreeSet::new();
    if !(1..=64).contains(&test.fact_refs.len())
        || test.fact_refs.iter().any(|id| {
            !seen.insert(id)
                || patch.withdraw.contains(id)
                || !(patch.facts.iter().any(|f| f.id == *id)
                    || context["facts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|f| f["id"] == *id && f["withdrawn"] != true))
        })
    {
        return Err("Link the test to distinct, active or newly supplied input fact IDs.");
    }
    let mut tests = patch
        .reasoning
        .iter_mut()
        .flat_map(|r| &mut r.candidates)
        .filter(|c| c.kind == ActionKind::Experiment);
    let Some(candidate) = tests.next() else {
        return Err(
            "Include an experiment candidate explaining why this numerical check is valuable.",
        );
    };
    let outcomes: Vec<Outcome> = test
        .outcomes
        .iter()
        .map(|o| Outcome {
            label: o.label.clone(),
            consequence: Some(o.effect.clone()),
        })
        .collect();
    if tests.next().is_some() || (!candidate.outcomes.is_empty() && candidate.outcomes != outcomes)
    {
        return Err(
            "Use one experiment candidate. Its predictions must agree with the proposed test.",
        );
    }
    candidate.outcomes = outcomes;
    Ok(())
}

fn mentions(text: &str, id: &str) -> bool {
    text.match_indices(id).any(|(pos, _)| {
        !text[..pos].ends_with(char::is_alphanumeric)
            && !text[pos + id.len()..].starts_with(char::is_alphanumeric)
    })
}

fn validate_menu(spec: &MenuSpec, text: &str) -> Result<(), &'static str> {
    const INCOMPLETE: &str = "Omit menu unless the new text supplies complete, exact additive integer costs, including every cap and fixed amount, in the same units and order. Quote the entire input in order, including every alternative and constraint.";
    if spec.status != MenuStatus::Model
        || spec.evidence != MenuEvidence::ExactAdditive
        || spec.condition.is_some()
        || spec.maximize_within_limit
        || spec.support.is_empty()
        || spec.support.iter().any(|q| !text.contains(q))
    {
        return Err(INCOMPLETE);
    }
    menu::compare(spec).map_err(|_| INCOMPLETE)?;
    let support = spec.support.join("\n");
    // An excerpt cannot justify the completeness of a finite comparison.
    // Require the entire input, in order, including any cheaper final row,
    // exceptions and accounting instructions, before weighing a proposal.
    if !text.split_whitespace().eq(support.split_whitespace())
        || table::excludes_exact_addition(text)
    {
        return Err(INCOMPLETE);
    }
    let positive = support.to_lowercase();
    if !mentions(&positive, "exact")
        || !mentions(&positive, "additive")
        || [
            "some costs",
            "some prices",
            "some figures",
            "only some",
            "at most",
            "except",
            "without",
            "extra cost",
            "free option",
            "each estimate",
            "some options",
        ]
        .iter()
        .any(|word| positive.contains(*word))
        || spec.units.iter().any(|u| !support.contains(u))
    {
        return Err(INCOMPLETE);
    }
    if !table::agrees_with_rules(text, spec) {
        return Err(INCOMPLETE);
    }
    let numbers = literals(text, true);
    let mut available = (0..numbers.len()).collect::<BTreeSet<_>>();
    // Every vector must have its own quoted amounts. Match option costs
    // next to the actual option name before checking the ceiling and setup.
    #[derive(Clone, Copy)]
    enum Row<'a> {
        Option(&'a str),
        Caps,
        Fixed,
    }
    let mut reserve = |row: Row<'_>, costs: &[u64]| -> Result<(), &'static str> {
        if let Row::Option(id) = row
            && !mentions(&support, id)
        {
            return Err(INCOMPLETE);
        }
        let expected = costs
            .iter()
            .map(|v| decimal(&v.to_string()).unwrap())
            .collect::<Vec<_>>();
        let at = numbers
            .windows(costs.len())
            .enumerate()
            .position(|(i, group)| {
                let from = if i == 0 { 0 } else { numbers[i - 1].end };
                let section = &text[from..group[0].start];
                let matches = match row {
                    Row::Option(id) => mentions(section, id),
                    Row::Caps => ["cap", "limit", "ceiling", "budget", "maximum", "allowance"]
                        .iter()
                        .any(|&word| section.to_lowercase().contains(word)),
                    Row::Fixed => ["fixed", "base", "setup", "overhead", "one-time"]
                        .iter()
                        .any(|&word| section.to_lowercase().contains(word)),
                };
                matches
                    && group
                        .iter()
                        .enumerate()
                        .all(|(j, n)| available.contains(&(i + j)) && n.value == expected[j])
            })
            .ok_or(INCOMPLETE)?;
        for i in at..at + costs.len() {
            available.remove(&i);
        }
        Ok(())
    };
    for (id, costs) in spec.groups.iter().flat_map(|group| &group.0) {
        reserve(Row::Option(id), costs)?;
    }
    reserve(Row::Caps, &spec.caps)?;
    reserve(Row::Fixed, &spec.fixed)?;
    if !available.is_empty() {
        return Err(INCOMPLETE);
    }
    Ok(())
}

/// Type an earlier, explicitly classified observation without letting a
/// model reassign the source, raise its certainty or revive a withdrawal.
/// Corrections to an already numeric fact always need fresh owner evidence.
fn earlier_input(fact: &Fact, context: &Value) -> Option<Fact> {
    let mut prior: Fact = serde_json::from_value(
        context["facts"]
            .as_array()?
            .iter()
            .find(|f| f["id"] == fact.id)?
            .clone(),
    )
    .ok()?;
    if prior.withdrawn
        || prior.value.is_some()
        || prior.upper.is_some()
        || prior.kind != fact.kind
        || prior.quality != fact.quality
        || matches!(prior.quality.as_str(), "" | "unknown")
        || prior.quote != fact.quote
        || prior.quote.trim().is_empty()
        || (!prior.unit.is_empty() && prior.unit != fact.unit)
    {
        return None;
    }
    let value = fact.value?;
    let numbers = literals(&prior.quote, false);
    if !reported_numbers(
        &prior.quote,
        &numbers,
        &prior.quote,
        value,
        fact.upper,
        &fact.unit,
        &fact.quality,
    ) {
        return None;
    }
    prior.revision = 0;
    prior.value = Some(value);
    prior.upper = fact.upper;
    prior.unit.clone_from(&fact.unit);
    Some(prior)
}

const ID_FORMAT: &str = "Use distinct IDs under 96 characters with ASCII letters, digits and hyphens. The names prototype, constructor and __proto__ are reserved. Prefix new IDs with fact- or check- and update references.";

fn validate_facts(
    patch: &mut Patch,
    wire: &Value,
    text: &str,
    context: &Value,
) -> Result<(), &'static str> {
    let mut ids = fact_ids(context);
    for old in context["facts"].as_array().into_iter().flatten() {
        if old["withdrawn"] == true
            && let Some(id) = old["id"].as_str()
        {
            ids.remove(id);
        }
    }
    let numbers = literals(text, false);
    let mut changed = BTreeSet::new();
    for id in &patch.withdraw {
        if !ids.contains(id.as_str()) || !changed.insert(id.clone()) {
            return Err("Withdraw only existing fact IDs, at most once.");
        }
    }
    for (index, fact) in patch.facts.iter_mut().enumerate() {
        let item = wire["facts"][index]
            .as_object()
            .ok_or("Use one JSON object per fact.")?;
        if item.contains_key("revision") || item.contains_key("withdrawn") {
            return Err("Omit fact revision and withdrawn. Use withdraw for a retraction.");
        }
        if fact.id.trim().is_empty()
            || fact.text.trim().is_empty()
            || !changed.insert(fact.id.clone())
        {
            return Err(
                "Every fact needs a distinct ID and text. Correct an existing fact in place.",
            );
        }
        let reported = matches!(fact.kind, Kind::Supplied | Kind::Observed);
        if reported
            && !text.contains(&fact.quote)
            && let Some(old) = earlier_input(fact, context)
        {
            *fact = old;
        } else if (reported && fact.quote.trim().is_empty()) || !text.contains(&fact.quote) {
            return Err(
                "Quotes must be verbatim spans of the new message. Supply one for each supplied or observed fact. Omit unchanged facts.",
            );
        } else if reported {
            if let Some(value) = fact.value
                && !reported_numbers(
                    text,
                    &numbers,
                    &fact.quote,
                    value,
                    fact.upper,
                    &fact.unit,
                    &fact.quality,
                )
                && !percentile_literal(text, fact, value)
            {
                return Err(
                    "Quote the complete original number (both endpoints for a range) with its own unit, including the scale and any rate denominator. A fact holding one endpoint must quote the whole range with its unit and use quality hard_bound or estimate. Keep spelled-out quantities qualitative. For pNN use value NN, unit %, quote pNN and quality exact for a fixed rank. Omit unsupported quantities.",
                );
            }
            // A reported observation is evidence from the owner. Do not
            // impersonate a locally verified result or a third party.
            fact.source = "Current message".into();
        } else if matches!(
            fact.quality.as_str(),
            "exact" | "hard_bound" | "first_crossing" | "above_through"
        ) {
            return Err(
                "An inferred or missing value cannot certify a bound or measurement. For the owner's explicit hypothetical, set preview to true and use kind supplied with a verbatim quote for the proposed input. Only in that branch may its proposed quality be used. Otherwise use unknown.",
            );
        }
        fact.validate().map_err(|message| {
            if message.starts_with("Use a short ID") {
                ID_FORMAT
            } else if message.starts_with("Unknown evidence quality") {
                "Use only these quality values: exact, hard_bound, point, estimate, sample, first_crossing, above_through or unknown. For qualitative evidence omit quality, value, unit and upper entirely."
            } else if message.starts_with("Invalid range") {
                "Every value needs a nonempty unit. Use unit 1 for counts. For ranges supply both value and upper in increasing order. Otherwise omit upper."
            } else {
                "Use unique ASCII letters, numbers and hyphens for IDs. Keep each claim and quote below 16 KiB. Give a complete verbatim quote for supplied and observed evidence."
            }
        })?;
    }
    Ok(())
}

fn percentile_literal(text: &str, fact: &Fact, value: f64) -> bool {
    if !matches!(fact.unit.as_str(), "%" | "percentile" | "percent")
        || value <= 0.0
        || value > 100.0
        || fact.upper.is_some()
    {
        return false;
    }
    let token = format!("p{value}");
    text.match_indices(&fact.quote).any(|(start, _)| {
        fact.quote.match_indices(&token).any(|(offset, _)| {
            let start = start + offset;
            let end = start + token.len();
            !text[..start].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                && !text[end..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
                && !text[end..]
                    .strip_prefix('.')
                    .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit()))
        })
    })
}

// Compare exact decimal spellings, including powers of ten, rather than
// accepting a tolerance or rounding an unrepresentable source to binary64.
#[derive(PartialEq, Eq)]
struct Decimal(String, i32);

fn decimal(raw: &str) -> Option<Decimal> {
    let clean = raw.replace(',', "").replace('−', "-");
    let (base, exponent) = match clean.split_once(['e', 'E']) {
        Some((base, power)) => (base, power.parse::<i32>().ok()?),
        None => (clean.as_str(), 0),
    };
    let fraction = base.split_once('.').map_or(0, |(_, s)| s.len());
    let unsigned = base.trim_start_matches(['+', '-']).replace('.', "");
    let digits = unsigned.trim_start_matches('0');
    if digits.is_empty() {
        return Some(Decimal("0".into(), 0));
    }
    let significant = digits.trim_end_matches('0');
    let sign = if base.starts_with('-') { "-" } else { "" };
    let power = exponent
        .checked_sub(fraction as i32)?
        .checked_add((digits.len() - significant.len()) as i32)?;
    Some(Decimal(format!("{sign}{significant}"), power))
}

pub(super) fn exact_scalar(raw: &str, n: f64) -> bool {
    decimal(raw).is_some_and(|original| Some(original) == decimal(&n.to_string()))
}

/// Convert a small rational only if it has a finite decimal expansion.
/// Never round an approximate quotient or count either token separately.
fn fraction_literal(numerator: &str, denominator: &str) -> Option<Decimal> {
    let a = numerator.replace('−', "-").parse::<i128>().ok()?;
    let b = denominator.parse::<i128>().ok().filter(|b| *b > 0)?;
    let mut scaled = a;
    for places in 0..=38 {
        if scaled % b == 0 {
            return decimal(&format!("{}e-{places}", scaled / b));
        }
        scaled = scaled.checked_mul(10)?;
    }
    None
}

struct Literal {
    start: usize,
    end: usize,
    value: Decimal,
}

/// Scan the full message, not just the provider-selected span. A quote
/// cutting the sign, exponent, decimal or last digit cannot certify a value.
fn literals(text: &str, tuples: bool) -> Vec<Literal> {
    let mut result = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    let mut brackets = 0_usize;
    while i < b.len() {
        match b[i] {
            b'[' => brackets += 1,
            b']' => brackets = brackets.saturating_sub(1),
            b'(' if tuples => brackets += 1,
            b')' if tuples => brackets = brackets.saturating_sub(1),
            _ => {}
        }
        let start = i;
        let before = i.checked_sub(1).map(|j| b[j]);
        let sign = if b[i..].starts_with("−".as_bytes()) {
            3
        } else {
            usize::from(matches!(b[i], b'-' | b'+'))
        };
        i += sign;
        // A hyphen between digits is a range separator, as in 8-12.
        if sign != 0 && before.is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        let head = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        // In compact lists [100,200] the comma separates the entries.
        if brackets == 0 && (1..=3).contains(&(i - head)) {
            while b.get(i) == Some(&b',')
                && b.get(i + 1..i + 4)
                    .is_some_and(|s| s.iter().all(u8::is_ascii_digit))
                && !b.get(i + 4).is_some_and(u8::is_ascii_digit)
            {
                i += 4;
            }
        }
        if b.get(i) == Some(&b'.')
            && b.get(i + 1).is_some_and(u8::is_ascii_digit)
            && (i != head || before != Some(b'.'))
        {
            i += 1;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        if i == head {
            i = start + sign.max(1);
            continue;
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(b.get(j), Some(b'-' | b'+')) {
                j += 1;
            }
            if b.get(j).is_some_and(u8::is_ascii_digit) {
                while b.get(j).is_some_and(u8::is_ascii_digit) {
                    j += 1;
                }
                i = j;
            }
        }
        // Consume a contiguous fraction as one literal. A quantity after
        // a symbolic slash (π/8) is not an independent observation.
        if !tuples && b.get(i) == Some(&b'/') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let slash = i;
            i += 1;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if !before.is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'/'))
                && !b
                    .get(i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'/'))
                && !(b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit))
                && let Some(value) = fraction_literal(&text[start..slash], &text[slash + 1..i])
            {
                result.push(Literal {
                    start,
                    end: i,
                    value,
                });
            }
            continue;
        }
        if !tuples && before == Some(b'/') && !text[..start].ends_with("+/-") {
            continue;
        }
        // Ignore numeric suffixes in IDs and percentiles such as A1 or p99.
        if !before.is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            && let Some(value) = decimal(&text[start..i])
        {
            result.push(Literal {
                start,
                end: i,
                value,
            });
        }
    }
    result
}

// Bind a known unit to the literal it follows. A matching word elsewhere
// in a multi-measurement sentence is insufficient (3 ms, 12 MiB).
fn unit_spellings(unit: &str) -> &[&str] {
    match unit.split('/').next().unwrap_or_default() {
        "KiB" => &["KiB"],
        "MiB" => &["MiB"],
        "GiB" => &["GiB"],
        "bit" | "bits" => &["bit", "bits"],
        "B" | "byte" | "bytes" => &["B", "byte", "bytes"],
        "Hz" => &["Hz"],
        "kHz" => &["kHz"],
        "mW" => &["mW"],
        "ms" => &["ms", "millisecond", "milliseconds"],
        "us" | "µs" => &["us", "µs", "microsecond", "microseconds"],
        "ns" => &["ns", "nanosecond", "nanoseconds"],
        "s" | "sec" | "second" | "seconds" => &["s", "sec", "second", "seconds"],
        "min" | "minute" | "minutes" => &["min", "minute", "minutes"],
        "h" | "hour" | "hours" => &["h", "hour", "hours"],
        "d" | "day" | "days" => &["d", "day", "days"],
        _ => &[],
    }
}
fn after_unit<'a>(suffix: &'a str, units: &[&str]) -> Option<&'a str> {
    let suffix = suffix
        .trim_start()
        .trim_start_matches([']', ')', '-', '‑'])
        .trim_start();
    // A clock qualifier does not change the scale. Keep the original
    // qualifier in the quote so a reader can distinguish the clocks.
    let suffix = [
        "in-game ",
        "in‑game ",
        "simulated ",
        "wall-clock ",
        "wall‑clock ",
        "real-time ",
    ]
    .iter()
    .find_map(|prefix| suffix.strip_prefix(prefix))
    .unwrap_or(suffix);
    units.iter().find_map(|unit| {
        suffix
            .strip_prefix(unit)
            .filter(|tail| !tail.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    })
}

fn after_atom<'a>(suffix: &'a str, atom: &str) -> Option<&'a str> {
    let units = unit_spellings(atom);
    if units.is_empty() {
        let single = atom
            .strip_suffix('s')
            .filter(|s| s.len() > 1)
            .unwrap_or(atom);
        after_unit(suffix, &[atom, single])
    } else {
        after_unit(suffix, units)
    }
}

fn per(rest: &str) -> Option<&str> {
    let rest = rest.trim_start();
    rest.strip_prefix('/').or_else(|| rest.strip_prefix("per "))
}

/// A rate can count any kind of event. Consume only a short noun phrase
/// immediately before the denominator. Never skip a number, punctuation or
/// a measured unit to turn (for example) a byte rate into a count rate.
fn count_label<'a>(suffix: &'a str, top: &str) -> Option<&'a str> {
    let mut rest = suffix.trim_start();
    let mut last = None;
    for _ in 0..=4 {
        if per(rest).is_some() {
            return (top == "1"
                || last == Some(top)
                || last.is_some_and(|s| top.strip_suffix('s') == Some(s)))
            .then_some(rest);
        }
        let end = rest.find(|c: char| !c.is_alphabetic() && !matches!(c, '-' | '‑'))?;
        let word = &rest[..end];
        if word.is_empty()
            || !unit_spellings(word).is_empty()
            || matches!(
                word,
                "MB" | "GB"
                    | "KB"
                    | "TB"
                    | "Kibit"
                    | "kbit"
                    | "bit"
                    | "bits"
                    | "and"
                    | "or"
                    | "to"
                    | "through"
            )
        {
            return None;
        }
        last = Some(word);
        rest = rest[end..].trim_start();
    }
    None
}

fn split_rate(unit: &str) -> Option<(&str, &str)> {
    unit.split_once('/')
        .or_else(|| unit.split_once(" per "))
        .map(|(top, bottom)| (top.trim(), bottom.trim()))
}

/// Match the whole rate against the original message. The quote must span
/// through the denominator, even when the provider ended it after "bytes".
fn reported_unit<'a>(suffix: &'a str, unit: &str) -> Option<&'a str> {
    if let Some((top, bottom)) = split_rate(unit) {
        if top.is_empty()
            || bottom.is_empty()
            || bottom.contains('/')
            || bottom.contains(" per ")
        {
            return None;
        }
        let rest = if top == "1" || unit_spellings(top).is_empty() {
            count_label(suffix, top)?
        } else {
            after_atom(suffix, top)?
        };
        let tail = if let Some(denominator) = per(rest) {
            after_atom(denominator, bottom)?
        } else if unit_spellings(bottom).is_empty() {
            after_unit(rest, &["each"])?
        } else {
            return None;
        };
        return per(tail).is_none().then_some(tail);
    }
    let units = unit_spellings(unit);
    if units.is_empty() {
        return Some(suffix);
    }
    let tail = after_unit(suffix, units)?;
    if let Some(denominator) = per(tail) {
        // A record size may be written "48 bytes per event", but a
        // throughput is not a record size, even if the quote was cropped.
        if tail.trim_start().starts_with('/')
            || ["s", "ms", "us", "ns", "min", "h", "d"]
                .iter()
                .any(|u| after_atom(denominator, u).is_some())
        {
            return None;
        }
    }
    Some(tail)
}

/// Require an explicit unit token even for units outside `unit_spellings`
/// (such as "percent" or custom noun units). Dimensionless "1" has no token.
fn explicit_unit<'a>(suffix: &'a str, unit: &str) -> Option<&'a str> {
    if unit.is_empty() || unit == "1" {
        return None;
    }
    if split_rate(unit).is_some() || !unit_spellings(unit).is_empty() {
        reported_unit(suffix, unit)
    } else {
        after_atom(suffix, unit)
    }
}

/// Return true only when the full source text after a number has no adjacent
/// unit, rate, percentage, or counted noun (so cropping "bits" from a quote
/// can never let a number inherit an earlier "bytes" unit).
fn has_no_adjacent_unit(mut suffix: &str) -> bool {
    loop {
        suffix = suffix.trim_start();
        let Some(first) = suffix.chars().next() else {
            return true;
        };
        if matches!(first, ')' | ']' | '}' | '"' | '\'' | '”' | '’') {
            suffix = &suffix[first.len_utf8()..];
            continue;
        }
        if matches!(first, ';' | ',' | '.' | ':' | '!' | '?' | '—' | '–') {
            return true;
        }
        if !first.is_ascii_alphabetic() {
            return false;
        }
        let end = suffix
            .find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '‑' | '/'))
            .unwrap_or(suffix.len());
        let word = &suffix[..end];
        let rest = &suffix[end..];
        if per(rest).is_some() {
            return false;
        }
        return matches!(
            word.to_ascii_lowercase().as_str(),
            "and"
                | "or"
                | "but"
                | "while"
                | "whereas"
                | "when"
                | "if"
                | "unless"
                | "for"
                | "on"
                | "of"
                | "from"
                | "by"
                | "with"
                | "without"
                | "under"
                | "over"
                | "after"
                | "before"
                | "during"
                | "within"
                | "is"
                | "are"
                | "was"
                | "were"
                | "vs"
                | "versus"
                | "then"
                | "so"
                | "that"
                | "which"
        );
    }
}

/// Match `unit` at a word boundary in a list header (the text before `:` in
/// the same quote). Ambiguous short spellings (`s`, `d`, `h`, `B`, `us`) must
/// be explicitly framed as a unit (`(d)`, `[s]`, `in d`), while full words
/// like `days` or rates like `waits per second` match directly.
fn shared_unit_in_header(header: &str, unit: &str) -> bool {
    for (idx, ch) in header.char_indices() {
        if !ch.is_alphanumeric() && !matches!(ch, 'µ' | 'μ') {
            continue;
        }
        if let Some(prev) = header[..idx].chars().next_back()
            && (prev.is_alphanumeric() || matches!(prev, '_' | '\'' | '’' | '-' | '‑'))
        {
            continue;
        }
        let Some(rest) = explicit_unit(&header[idx..], unit) else {
            continue;
        };
        let matched = &header[idx..header.len() - rest.len()];
        let ambiguous = matched.len() == 1 || matched == "us";
        if !ambiguous {
            return true;
        }
        let before = &header[..idx];
        let framed = (before.ends_with('(') && rest.starts_with(')'))
            || (before.ends_with('[') && rest.starts_with(']'))
            || before
                .strip_suffix("in ")
                .or_else(|| before.strip_suffix("In "))
                .is_some_and(|head| {
                    head.chars()
                        .next_back()
                        .is_none_or(|c| !c.is_alphanumeric() && c != '_')
                });
        if framed {
            return true;
        }
    }
    false
}

fn reported_numbers(
    text: &str,
    numbers: &[Literal],
    quote: &str,
    low: f64,
    high: Option<f64>,
    unit: &str,
    quality: &str,
) -> bool {
    let Some(lo) = decimal(&low.to_string()) else {
        return false;
    };
    let hi = high.and_then(|v| decimal(&v.to_string()));
    text.match_indices(quote).any(|(start, _)| {
        let first = numbers.partition_point(|n| n.start < start);
        let end = numbers.partition_point(|n| n.end <= start + quote.len());
        let span = numbers.get(first..end).unwrap_or_default();
        let matches_unit = |n: &Literal| {
            reported_unit(&text[n.end..], unit)
                .is_some_and(|rest| text.len() - rest.len() <= start + quote.len())
        };
        let matches_explicit_unit = |n: &Literal| {
            explicit_unit(&text[n.end..], unit)
                .is_some_and(|rest| text.len() - rest.len() <= start + quote.len())
        };
        // A unitless list entry or parallel clause may inherit an explicit unit
        // stated earlier in the same quote (a header before `:` or an earlier
        // measured quantity) only when the number itself has no adjacent unit.
        let matches_shared_unit = |n: &Literal, limit: usize| {
            if unit.is_empty() || unit == "1" || !has_no_adjacent_unit(&text[n.end..]) {
                return false;
            }
            let earlier_number_has_unit = span.iter().take_while(|p| p.end <= limit).any(|prev| {
                explicit_unit(&text[prev.end..], unit)
                    .is_some_and(|rest| text.len() - rest.len() <= limit)
            });
            if earlier_number_has_unit {
                return true;
            }
            let prefix = &text[start..limit];
            prefix
                .rsplit_once(':')
                .is_some_and(|(header, _)| shared_unit_in_header(header, unit))
        };
        if let Some(upper) = &hi {
            return span.windows(2).any(|pair| {
                let separator = &text[pair[0].end..pair[1].start];
                let separator = reported_unit(separator, unit).unwrap_or(separator).trim();
                pair[0].value == lo
                    && pair[1].value == *upper
                    && (matches_unit(&pair[1]) || matches_shared_unit(&pair[1], pair[0].start))
                    && matches!(
                        separator,
                        "-" | "−"
                            | "–"
                            | "—"
                            | ".."
                            | "..."
                            | "…"
                            | ","
                            | "to"
                            | "and"
                            | ":"
                            | "through"
                    )
            });
        }
        let separator = |a: &Literal, b: &Literal| {
            let middle = &text[a.end..b.start];
            reported_unit(middle, unit).unwrap_or(middle).trim()
        };
        let range = |a: &Literal, b: &Literal| match separator(a, b) {
            "-" | "−" | "–" | "—" | ".." | "..." | "…" | "±" | "+/-" => true,
            "," => {
                text[..a.start].trim_end().ends_with('[')
                    && text[b.end..].trim_start().starts_with(']')
            }
            "and" => text[..a.start].trim_end().ends_with("between"),
            "to" => !text[..a.start].trim_end().ends_with("from"),
            _ => false,
        };
        // An endpoint may be a separate operand only while the quote shows the
        // whole range and a literal unit. It bounds the quantity, so it cannot
        // be labelled an exact value, a measurement or a proven crossing.
        // A tolerance (8 ± 2) has no endpoints in the text.
        let endpoint = matches!(quality, "" | "unknown" | "hard_bound" | "estimate")
            && span.windows(2).any(|pair| {
                (pair[0].value == lo || pair[1].value == lo)
                    && range(&pair[0], &pair[1])
                    && !matches!(separator(&pair[0], &pair[1]), "±" | "+/-")
                    && (matches_explicit_unit(&pair[1])
                        || matches_shared_unit(&pair[1], pair[0].start))
            });
        if endpoint {
            return true;
        }
        span.iter().enumerate().any(|(offset, n)| {
            let pos = first + offset;
            n.value == lo
                && (matches_unit(n) || matches_shared_unit(n, n.start))
                && !numbers.get(pos + 1).is_some_and(|right| range(n, right))
                && !(pos > 0 && range(&numbers[pos - 1], n))
        })
    })
}

/// The offline option is a literal note capture. It performs no extraction,
/// invents no recommendation, and never overwrites an existing note or plan.
fn capture(text: &str, context: &Value) -> Proposal {
    let ids = fact_ids(context);
    let first = context["decision"]["objective"]
        .as_str()
        .is_none_or(str::is_empty);
    let facts = excerpts(text, "Local capture", "note", &ids);
    Proposal {
        patch: Some(Patch {
            objective: first.then(|| caption(text.trim().lines().next().unwrap_or_default(), 160)),
            recommendation: first
                .then(|| "Local capture only. Choose a provider for advice.".into()),
            facts,
            ..Patch::default()
        }),
        clarification: None,
        preview: hypothetical(text),
        experiment: None,
    }
}

// A qualitative proposal can be valid without a number. It still needs the
// owner's wording for a reader to distinguish a settled rule from advice.
// Only ever capture the brief submitted to this operation, never a transcript.
fn preserve_source(text: &str, patch: &mut Patch) {
    if patch.menu.is_some()
        || patch.facts.iter().any(|f| {
            matches!(f.kind, Kind::Supplied | Kind::Observed) && !f.quote.trim().is_empty()
        })
    {
        return;
    }
    let used = patch.facts.iter().map(|f| f.id.as_str()).collect();
    let original = excerpts(text, "Owner brief", "brief", &used);
    patch.facts.extend(original);
}

fn caption(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut title = chars.by_ref().take(limit).collect::<String>();
    if chars.next().is_some() {
        if let Some(at) = title.rfind(char::is_whitespace)
            && at > title.len() / 2
        {
            title.truncate(at);
        }
        title.push('…');
    }
    title
}

fn excerpts(text: &str, source: &str, prefix: &str, used: &BTreeSet<&str>) -> Vec<Fact> {
    let mut rest = text.trim();
    let mut pieces = vec![];
    for id in (1..)
        .map(|i| format!("{prefix}-{i}"))
        .filter(|id| !used.contains(id.as_str()))
    {
        if rest.is_empty() {
            break;
        }
        let end = rest.floor_char_boundary(16_384);
        // Split before whitespace when practical without dropping any text.
        let cut = if end < rest.len() {
            rest[..end]
                .rfind(char::is_whitespace)
                .filter(|&at| at >= 8192)
                .unwrap_or(end)
        } else {
            end
        };
        let (part, tail) = rest.split_at(cut);
        let quote = part.to_owned();
        let caption = caption(quote.trim(), 220);
        pieces.push(Fact {
            id,
            text: if caption.is_empty() {
                "Source excerpt".into()
            } else {
                caption
            },
            quote,
            kind: Kind::Supplied,
            source: source.into(),
            scope: if prefix == "brief" {
                "Original request. Later decisions and corrections take precedence."
            } else {
                "Literal note. No interpretation or measurement."
            }
            .into(),
            quality: "unknown".into(),
            ..Fact::default()
        });
        rest = tail;
    }
    pieces
}
