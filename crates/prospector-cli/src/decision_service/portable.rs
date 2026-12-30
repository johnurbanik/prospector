//! Import a decision record, never a local workspace or its permissions.
//! Graphs and pre-decision sessions supply a single baseline, with no invented
//! fact attribution. A portable history must reproduce each dated check.
use super::Session;
use prospector_core::{
    decisions::{Change, Decision, History, Status, apply_limit, validate_id},
    models::{DecisionStatus, ProspectGraph, ResourceBorder},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const FORMAT: &str = "prospector.portable.v3";

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("Invalid decision import. {e}"))
}

pub(super) fn import(mut value: Value) -> Result<Session, String> {
    let portable = value.get("format").is_some();
    if portable && value["format"] != FORMAT {
        return Err("Unsupported portable decision format.".into());
    }
    if !portable && value.get("history").is_some() {
        return Err("Missing portable decision format.".into());
    }
    let envelope = portable || value.get("graph").is_some();
    let revision = if envelope && (portable || value.get("revision").is_some()) {
        decode::<u64>(value["revision"].take())?
    } else {
        0
    };
    let mut graph = if envelope {
        value["graph"].take()
    } else {
        value.take()
    };
    if let Some(fields) = graph.as_object_mut() {
        fields.remove("probe_history");
        fields.remove("board_messages");
    }
    if !graph.is_object() {
        return Err("Supply a graph object.".into());
    }
    let graph: ProspectGraph = decode(graph)?;
    let history_key = if portable { "history" } else { "decisions" };
    let goal = value["goal"].as_str().unwrap_or_default();
    if !portable && value.get(history_key).is_none() {
        let goal = [goal, &graph.vision_statement, &graph.title]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .ok_or("Missing decision objective.")?;
        let revision = revision.max(1);
        let history = upgrade(&graph, goal, revision)?;
        return rebuild(graph, history, revision);
    }

    // Discard even malformed caches before decoding. Imported answers,
    // experiment state, retry receipts and provider configuration have no
    // authority on the receiving machine.
    let mut record = value[history_key].take();
    if let Some(fields) = record.as_object_mut() {
        fields.remove("workspace_id");
        fields.remove("experiments");
    }
    if let Some(decisions) = record.get_mut("decisions").and_then(Value::as_object_mut) {
        for versions in decisions.values_mut().filter_map(Value::as_array_mut) {
            for fields in versions.iter_mut().filter_map(Value::as_object_mut) {
                for key in [
                    "selection",
                    "results",
                    "comparison",
                    "witness",
                    "active_condition",
                ] {
                    fields.remove(key);
                }
            }
        }
    }
    let history: History = decode(record)?;
    if portable && value["focus"] != history.focus {
        return Err("Portable decision focus does not match its history.".into());
    }
    let mut session = rebuild(graph, history, revision)?;
    if portable && let Some(reports) = value.get_mut("experiment_history") {
        let archived = decode(reports.take())?;
        session.decisions.experiments =
            crate::experiments::Book::from_reports(archived, &session.decisions, revision)?
                .encode()?;
    }
    Ok(session)
}

pub(super) fn export(s: &Session) -> Result<Value, String> {
    let mut graph = s.graph.clone();
    graph.probe_history.clear();
    graph.board_messages.clear();
    let mut book = super::research::book(s)?;
    book.archived.extend(book.jobs.iter().map(|j| j.report()));
    // The workspace is the unit of transfer. Keep every decision, including
    // prerequisites and the older versions needed for undo.
    let session = rebuild(
        graph,
        History {
            version: s.decisions.version,
            focus: s.decisions.focus.clone(),
            decisions: s.decisions.decisions.clone(),
            evidence: s.decisions.evidence.clone(),
            changes: s.decisions.changes.clone(),
            layouts: s.decisions.layouts.clone(),
            ..Default::default()
        },
        s.revision,
    )?;
    let h = &session.decisions;
    let mut history = json!(h);
    if let Some(fields) = history.as_object_mut() {
        fields.remove("workspace_id");
    }
    let acceptance = h
        .current()
        .map(|d| {
            let checks = d
                .results
                .iter()
                .map(|c| {
                    json!({
                        "id":c.id,"label":c.label,"status":c.evaluation.status
                    })
                })
                .collect::<Vec<_>>();
            json!({"decision_id":d.id,"checks":checks,"next_test":d.next_test,
            "reversal_conditions":d.reasoning.counterexamples,"conditional_advice":d.contingencies,
            "open_choices":d.selection.open_owners})
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "format":FORMAT,"revision":session.revision,"focus":h.focus,
        "experiment_history":book.archived,
        "answer":h.answer(&h.focus, 220)?,"history":history,"graph":session.graph,
        "acceptance":{"decisions":acceptance,"scenarios":session.graph.scenarios,
            "ordered_checks":session.graph.ordered_checks},
        "instructions":"Import this document with a fresh operation ID. The latest version of each record is current. Withdrawn evidence cannot support a check. Confirm commitments marked needs_review with the owner. Experiment reports are unverified history. Recheck their assumptions before use. Configure local permissions separately."
    }))
}

fn upgrade(graph: &ProspectGraph, goal: &str, revision: u64) -> Result<History, String> {
    let mut h = History::default();
    let mut main = Decision {
        id: "main".into(),
        objective: goal.into(),
        revision,
        ..Default::default()
    };
    let mut constraints = graph
        .non_goals
        .iter()
        .map(|s| format!("Exclude {s}."))
        .collect::<Vec<_>>();
    for b in &graph.resource_borders {
        let kind = if b.provisional {
            "Provisional"
        } else if b.hard_limit {
            "Hard"
        } else {
            "Elastic"
        };
        constraints.push(format!(
            "{kind} limit on {} is {} {}.",
            b.label, b.ceiling, b.unit
        ));
    }
    main.scope = constraints.join(" ");
    main.next_test = graph
        .scenarios
        .iter()
        .map(|s| {
            let kind = if s.is_veto_invariant {
                "Required"
            } else {
                "Check"
            };
            let context = if s.context.is_empty() {
                String::new()
            } else {
                format!("{} — ", s.context)
            };
            format!("{kind} {context}{} → {}", s.stimulus, s.expected_outcome)
        })
        .chain(
            graph
                .ordered_checks
                .iter()
                .enumerate()
                .map(|(i, step)| format!("Step {}. {}", i + 1, step.label)),
        )
        .collect::<Vec<_>>()
        .join("\n");
    for module in &graph.modules {
        for node in &module.decisions {
            let mut d = Decision {
                id: node.id.clone(),
                objective: node.title.clone(),
                scope: module.name.clone(),
                rationale: node.rationale.clone(),
                revision,
                ..Default::default()
            };
            d.reasoning.alternatives.clone_from(&node.candidates);
            d.reasoning
                .counterexamples
                .extend(node.veto_condition.clone());
            match node.status {
                DecisionStatus::Locked => {
                    d.commitment = node.selected.clone();
                    d.status = Status::Committed;
                }
                DecisionStatus::Tentative => {
                    d.recommendation = node.selected.clone().unwrap_or_default()
                }
                DecisionStatus::DeferredToSpike => d.next_test = node.rationale.clone(),
                DecisionStatus::Unprobed => {}
            }
            if h.decisions.insert(d.id.clone(), vec![d]).is_some() {
                return Err(format!("Duplicate legacy decision '{}'.", node.id));
            }
        }
    }
    // The legacy solver treats a decision with a dimension's ID as a lock
    // on that very dimension. Merge it instead of making a second decision.
    if let Some(field) = &graph.morphology {
        for dim in &field.dimensions {
            let d = &mut h.decisions.entry(dim.id.clone()).or_insert_with(|| {
                vec![Decision {
                    id: dim.id.clone(),
                    objective: dim.label.clone(),
                    revision,
                    ..Default::default()
                }]
            })[0];
            for option in &dim.options {
                if !d.reasoning.alternatives.contains(option) {
                    d.reasoning.alternatives.push(option.clone());
                }
            }
            if let Some(lock) = graph.morphology_commitments.locked.get(&dim.id) {
                if d.commitment.as_ref().is_some_and(|prior| prior != lock) {
                    return Err(format!("Conflicting legacy locks on '{}'.", dim.id));
                }
                d.commitment = Some(lock.clone());
                d.status = Status::Committed;
                d.recommendation.clear();
            }
        }
    }
    main.depends_on = h.decisions.keys().cloned().collect();
    // Preserve an existing node called "main" under its original ID.
    for index in 1.. {
        if !h.decisions.contains_key(&main.id) {
            break;
        }
        main.id = format!("main-{index}");
    }
    h.focus = main.id.clone();
    h.decisions.insert(main.id.clone(), vec![main]);
    h.changes.push(Change {
        revision,
        decision_id: h.focus.clone(),
        kind: "import".into(),
        affected: h.decisions.keys().cloned().collect(),
        summary: "Imported the legacy graph as one baseline.".into(),
        ..Default::default()
    });
    Ok(h)
}

fn distinct<'a>(ids: impl Iterator<Item = &'a String>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for id in ids {
        validate_id(id)?;
        if !seen.insert(id) {
            return Err(format!("Duplicate ID '{id}'."));
        }
    }
    Ok(())
}

fn validate_graph(graph: &ProspectGraph) -> Result<(), String> {
    validate_id(&graph.id)?;
    distinct(graph.modules.iter().map(|m| &m.id))?;
    distinct(
        graph
            .modules
            .iter()
            .flat_map(|m| m.decisions.iter().map(|d| &d.id)),
    )?;
    distinct(graph.scenarios.iter().map(|s| &s.id))?;
    distinct(graph.seams.iter().map(|s| &s.id))?;
    distinct(graph.temporal_links.iter().map(|s| &s.id))?;
    distinct(graph.resource_borders.iter().map(|b| &b.id))?;
    distinct(graph.ordered_checks.iter().map(|s| &s.id))?;
    let dimensions = graph
        .morphology
        .as_ref()
        .map_or(&[][..], |f| f.dimensions.as_slice());
    distinct(dimensions.iter().map(|d| &d.id))?;
    for dim in dimensions {
        let options = dim.options.iter().collect::<BTreeSet<_>>();
        if options.len() != dim.options.len() || options.iter().any(|o| o.trim().is_empty()) {
            return Err(format!("Invalid or duplicate option on '{}'.", dim.id));
        }
    }
    for d in graph.modules.iter().flat_map(|m| &m.decisions) {
        if d.status == DecisionStatus::Locked
            && d.selected.as_ref().is_none_or(|choice| {
                choice.trim().is_empty()
                    || dimensions
                        .iter()
                        .any(|dim| dim.id == d.id && !dim.options.contains(choice))
            })
        {
            return Err(format!("Unknown selection for locked decision '{}'.", d.id));
        }
    }
    for (id, choice) in &graph.morphology_commitments.locked {
        if !dimensions
            .iter()
            .any(|d| d.id == *id && d.options.contains(choice))
        {
            return Err(format!("Unknown locked choice '{id}={choice}'."));
        }
    }
    Ok(())
}

fn restore_border(graph: &mut ProspectGraph, old: &ResourceBorder) -> Result<(), String> {
    let b = graph
        .resource_borders
        .iter_mut()
        .find(|b| b.id == old.id)
        .ok_or("Unknown historical limit.")?;
    b.clone_from(old);
    Ok(())
}

fn next_version<T>(versions: &mut BTreeMap<String, Vec<T>>, id: &str) -> Result<T, String> {
    versions
        .get_mut(id)
        .and_then(Vec::pop)
        .ok_or_else(|| format!("Missing version for '{id}'."))
}

fn validate_version(id: &str, d: &Decision, change: &Change, h: &History) -> Result<(), String> {
    if d.id != id
        || d.revision != change.revision
        || d.checks.len() > 64
        || (d.menu.is_some() && d.joint.is_some())
        || (d.commitment.is_none() != (d.status == Status::Open))
        || d.commitment.as_ref().is_some_and(|s| s.trim().is_empty())
        || d.checks
            .iter()
            .flat_map(|c| c.rule.references())
            .any(|s| !d.sources.contains(&s))
    {
        return Err(format!(
            "Invalid decision version or missing check source for '{id}'."
        ));
    }
    if d.archived && change.kind != "undo" {
        return Err("A decision can be archived only by undo.".into());
    }
    if matches!(change.kind.as_str(), "import" | "undo") {
        return Ok(());
    }
    let prior = h.decision(id);
    if change.kind == "commit" && change.decision_id == id {
        if prior.is_none() || d.status != Status::Committed {
            return Err(format!("Invalid owner commitment for '{id}'."));
        }
    } else if d.commitment.as_ref() != prior.and_then(|p| p.commitment.as_ref()) {
        return Err(format!("Missing commitment change for '{id}'."));
    } else if d.status == Status::Committed
        && prior.is_some_and(|p| {
            p.status == Status::NeedsReview
                || change.decision_id != id
                || p.priority != d.priority
                || p.depends_on != d.depends_on
                || p.sources.iter().any(|s| change.facts.contains(s))
        })
    {
        return Err(format!("Commitment '{id}' requires owner review."));
    }
    Ok(())
}

fn rebuild(graph: ProspectGraph, mut input: History, revision: u64) -> Result<Session, String> {
    if input.version != 1 || !(1..u64::MAX).contains(&revision) {
        return Err("Invalid decision history version or revision.".into());
    }
    validate_graph(&graph)?;
    // Exclude machine-specific changes but retain the revision high watermark.
    input.changes.retain(|c| {
        !matches!(
            c.kind.as_str(),
            "settings"
                | "policy"
                | "experiment"
                | "approve"
                | "cancel"
                | "result"
                | "import_result"
        )
    });
    let mut model = graph.clone();
    for old in input.changes.iter().rev().filter_map(|c| c.border.as_ref()) {
        restore_border(&mut model, old)?;
    }
    for versions in input.decisions.values_mut() {
        if versions.is_empty() {
            return Err("Empty decision history.".into());
        }
        versions.reverse();
    }
    for versions in input.evidence.values_mut() {
        if versions.is_empty() {
            return Err("Empty evidence history.".into());
        }
        versions.reverse();
    }
    let mut h = History::default();
    for (id, layout) in input.layouts {
        if !input.decisions.contains_key(&id) {
            return Err("Unknown decision for canvas.".into());
        }
        super::canvas::validate(&layout).map_err(|_| "Invalid canvas layout.")?;
        h.layouts.insert(id, layout);
    }
    for change in input.changes {
        let rev = change.revision;
        if rev == 0
            || rev > revision
            || h.changes.last().is_some_and(|c| c.revision >= rev)
            || change.previous_focus != h.focus
        {
            return Err("Inconsistent decision change sequence.".into());
        }
        distinct(change.affected.iter())?;
        distinct(change.facts.iter())?;
        for id in &change.facts {
            let mut fact = next_version(&mut input.evidence, id)?;
            if fact.id != *id
                || fact.revision != rev
                || (fact.withdrawn && !h.evidence.contains_key(id))
            {
                return Err(format!("Invalid evidence version for '{id}'."));
            }
            let withdrawn = fact.withdrawn;
            fact.revision = 0;
            fact.withdrawn = false;
            fact.validate()?;
            fact.revision = rev;
            fact.withdrawn = withdrawn;
            h.evidence.entry(id.clone()).or_default().push(fact);
        }
        for id in &change.affected {
            let d = next_version(&mut input.decisions, id)?;
            validate_version(id, &d, &change, &h)?;
            h.decisions.entry(id.clone()).or_default().push(d);
        }
        apply_change(&mut model, &h, &change)?;
        // Insert all versions before checking links so peers in a legacy
        // baseline resolve. Recompute with evidence current at this revision.
        for id in &change.affected {
            let mut d = h.decisions[id].last().unwrap().clone();
            d.validate_links(&h)?;
            d.evaluate(&h, &model)?;
            *h.decisions.get_mut(id).unwrap().last_mut().unwrap() = d;
        }
        h.focus.clone_from(&change.decision_id);
        h.changes.push(change);
    }
    if input.focus != h.focus
        || h.decision(&h.focus).is_none()
        || graph != model
        || input.decisions.values().any(|v| !v.is_empty())
        || input.evidence.values().any(|v| !v.is_empty())
    {
        return Err("Incomplete decision history or inconsistent graph.".into());
    }
    let referenced = h
        .decisions
        .values()
        .flatten()
        .flat_map(|d| &d.sources)
        .collect::<BTreeSet<_>>();
    if h.evidence.keys().any(|id| !referenced.contains(id)) {
        return Err("Evidence is not linked to any decision version.".into());
    }
    let last_limit = h.changes.iter().rev().find(|c| c.border.is_some());
    for d in h.current() {
        if d.sources
            .iter()
            .any(|id| h.evidence[id].last().unwrap().revision > d.revision)
            || d.depends_on.iter().any(|id| h.decision(id).is_none())
            || (d.joint.is_some() && last_limit.is_some_and(|c| c.revision > d.revision))
        {
            return Err(format!("Missing dependent revision for '{}'.", d.id));
        }
    }
    let goal = h
        .changes
        .first()
        .and_then(|c| h.decision(&c.decision_id))
        .ok_or("Missing original decision.")?
        .objective
        .clone();
    let mut session = Session::new(graph, goal);
    session.revision = revision;
    session.decisions = h;
    Ok(session)
}

fn apply_change(model: &mut ProspectGraph, h: &History, change: &Change) -> Result<(), String> {
    let d = h
        .decision(&change.decision_id)
        .ok_or("Missing focused decision.")?;
    if (matches!(change.kind.as_str(), "create" | "import") && !h.changes.is_empty())
        || (matches!(change.kind.as_str(), "focus" | "layout")
            && (!change.affected.is_empty() || !change.facts.is_empty()))
        || (!matches!(change.kind.as_str(), "focus" | "undo" | "layout")
            && !change.affected.contains(&d.id))
    {
        return Err("Invalid affected decisions.".into());
    }
    if change.kind == "undo" {
        let target = h.undo_target().ok_or("No matching change to undo.")?;
        if change.reverses != Some(target.revision)
            || target.affected != change.affected
            || target.facts != change.facts
            || change.border.is_some()
        {
            return Err("Invalid undo record.".into());
        }
        if let Some(old) = &target.border {
            restore_border(model, old)?;
        }
    } else if change.reverses.is_some()
        || !matches!(
            change.kind.as_str(),
            "create"
                | "import"
                | "focus"
                | "layout"
                | "decide"
                | "adopt"
                | "correct"
                | "withdraw"
                | "prioritize"
                | "commit"
        )
    {
        return Err("Invalid decision change.".into());
    }
    if let Some(old) = &change.border
        && (change.kind != "adopt"
            || apply_limit(model, d.joint.as_ref().ok_or("Missing adopted model.")?)? != *old)
    {
        return Err("Invalid historical limit change.".into());
    }
    Ok(())
}
