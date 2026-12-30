//! Import a decision record, never a local workspace or its permissions.
//! Graphs and pre-decision sessions supply a single baseline, with no invented
//! fact attribution. A portable history must reproduce each dated check.
use super::Session;
use prospector_core::{
    decisions::{
        Change, Decision, History, OutcomeReport, Patch, Status, apply_limit, validate_id,
    },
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
                    "claim_results",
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
            json!({"decision_id":d.id,"checks":checks,"next_test":d.next_test,"claim_results":d.claim_results,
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
    main.scope = Decision::graph_scope(graph);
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

pub(super) fn validate_graph(graph: &ProspectGraph) -> Result<(), String> {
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
    if d.archived || (h.decisions.contains_key(id) && h.decision(id).is_none()) {
        return Err("A decision can be archived only by undo.".into());
    }
    let prior = h.decision(id);
    if d.outcomes != prior.map_or(&[][..], |p| p.outcomes.as_slice()) {
        return Err(format!("Missing outcome change for '{id}'."));
    }
    if d.commitment.as_ref() != prior.and_then(|p| p.commitment.as_ref()) {
        return Err(format!("Missing commitment change for '{id}'."));
    } else if d.status == Status::Committed
        && prior.is_some_and(|p| {
            p.status == Status::NeedsReview
                || change.decision_id != id
                || p.priority != d.priority
                || p.objective != d.objective
                || p.scope != d.scope
                || p.checks != d.checks
                || p.claims.iter().any(|c| !d.claims.contains(c))
                || p.sources != d.sources
                || p.owners != d.owners
                || p.joint != d.joint
                || p.menu != d.menu
                || change.border.is_some()
                || p.depends_on != d.depends_on
                || p.sources.iter().any(|s| change.facts.contains(s))
        })
    {
        return Err(format!("Commitment '{id}' requires owner review."));
    }
    Ok(())
}

fn without_cache(mut d: Decision) -> Decision {
    d.results.clear();
    d.claim_results.clear();
    d.comparison = None;
    d.witness = None;
    d.selection = Default::default();
    d.active_condition = None;
    d
}

/// Only these transitions can introduce, replace or restore a commitment.
/// Derive each one from the graph or the preceding history, then check the
/// entire proposed change, including its facts and dependent decisions.
fn replay_transition(
    state: &mut Session,
    input: &mut History,
    change: &Change,
) -> Result<bool, String> {
    let id = &change.decision_id;
    let proposed = || {
        input
            .decisions
            .get(id)
            .and_then(|v| v.last())
            .ok_or("Missing decision version.")
    };
    let outcome = change.kind == "decide"
        && proposed()?.outcomes.len()
            > state.decisions.decision(id).map_or(0, |d| d.outcomes.len());
    match change.kind.as_str() {
        "import" => {
            if !state.decisions.changes.is_empty() {
                return Err("The legacy baseline must be the first change.".into());
            }
            state.decisions = upgrade(&state.graph, &proposed()?.objective, change.revision)?;
            evaluate_affected(&mut state.decisions, &state.graph, change)?;
        }
        "commit" | "undo" | "decide" if change.kind != "decide" || outcome => {
            let mut patch = Patch::default();
            let mut intent = Default::default();
            if change.kind == "commit" {
                let d = proposed()?;
                patch.commitment.clone_from(&d.commitment);
                intent = d.intent;
            } else if outcome {
                let d = proposed()?;
                let report = d.outcomes.last().ok_or("Missing outcome.")?;
                patch.outcome = Some(OutcomeReport {
                    claim_id: report.claim_id.clone(),
                    verdict: report.verdict,
                    text: report.text.clone(),
                });
                intent = d.intent;
            }
            // Local settings and jobs may have consumed intervening revisions.
            state.revision = change.revision - 1;
            *state = state.project(id, &change.kind, &patch, intent)?;
        }
        _ => return Ok(false),
    }
    let history = &state.decisions;
    if history.changes.last() != Some(change) {
        return Err(format!("Inconsistent {} record.", change.kind));
    }
    for key in &change.facts {
        let supplied = next_version(&mut input.evidence, key)?;
        if history.evidence.get(key).and_then(|v| v.last()) != Some(&supplied) {
            return Err(format!("Invalid restored evidence for '{key}'."));
        }
    }
    for key in &change.affected {
        let supplied = next_version(&mut input.decisions, key)?;
        let expected = history
            .decisions
            .get(key)
            .and_then(|v| v.last())
            .ok_or("Missing replayed version.")?;
        if without_cache(supplied) != without_cache(expected.clone()) {
            return Err(format!("Invalid {} version for '{key}'.", change.kind));
        }
    }
    Ok(true)
}

fn evaluate_affected(
    h: &mut History,
    model: &ProspectGraph,
    change: &Change,
) -> Result<(), String> {
    // Evaluate only after inserting all versions so same-revision links resolve.
    for id in &change.affected {
        let mut d = h.decision(id).ok_or("Missing affected decision.")?.clone();
        d.validate_links(h)?;
        d.evaluate(h, model)?;
        *h.decisions.get_mut(id).unwrap().last_mut().unwrap() = d;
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
    for change in input.changes.iter().rev() {
        if let Some(old) = &change.border {
            restore_border(&mut model, old)?;
        }
        if let Some(choice) = &change.choice {
            if change.kind != "commit" {
                return Err("Only a commitment may change a graph lock.".into());
            }
            choice.restore(&mut model, &change.decision_id)?;
        }
    }
    validate_graph(&model)?;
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
    let mut state = Session::new(model, "");
    for change in std::mem::take(&mut input.changes) {
        let h = &state.decisions;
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
        if h.changes.is_empty()
            && change.kind != "import"
            && (rev != 1
                || !matches!(change.kind.as_str(), "create" | "decide")
                || change.affected != std::slice::from_ref(&change.decision_id))
        {
            return Err("Invalid initial decision change.".into());
        }
        if replay_transition(&mut state, &mut input, &change)? {
            continue;
        }
        let h = &mut state.decisions;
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
        let id = &change.decision_id;
        if matches!(change.kind.as_str(), "focus" | "layout") {
            let d = h.decision(id).ok_or("Missing focused decision.")?;
            apply_change(&mut state.graph, h, &change, d)?;
        } else {
            // Trust only the owner's focused version. Recompute its checks
            // and every dependent revision. A missing child must not leave
            // a previously committed choice looking current.
            let mut d = next_version(&mut input.decisions, id)?;
            validate_version(id, &d, &change, h)?;
            d.validate_links(h)?;
            let scope = change
                .border
                .as_ref()
                .and_then(|_| h.imported_scope(&state.graph));
            apply_change(&mut state.graph, h, &change, &d)?;
            d.evaluate(h, &state.graph)?;
            let expected = h.propagate_revision(
                &state.graph,
                d,
                &change.facts,
                change.border.is_some(),
                scope.as_deref(),
            )?;
            if expected != change.affected {
                return Err(format!(
                    "Inconsistent affected decisions at revision {rev}."
                ));
            }
            for key in expected.iter().filter(|key| *key != id) {
                let supplied = next_version(&mut input.decisions, key)?;
                let actual = h.decision(key).ok_or("Missing dependent decision.")?;
                if without_cache(supplied) != without_cache(actual.clone()) {
                    return Err(format!("Invalid dependent revision for '{key}'."));
                }
            }
        }
        h.focus.clone_from(&change.decision_id);
        h.changes.push(change);
    }
    let h = &mut state.decisions;
    for (id, layout) in input.layouts {
        if !input.decisions.contains_key(&id) {
            return Err("Unknown decision for canvas.".into());
        }
        super::canvas::validate(&layout).map_err(|_| "Invalid canvas layout.")?;
        h.layouts.insert(id, layout);
    }
    if input.focus != h.focus
        || h.decision(&h.focus).is_none()
        || graph != state.graph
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
    let last_model_change = h
        .changes
        .iter()
        .rev()
        .find(|c| c.border.is_some() || c.choice.is_some());
    for d in h.current() {
        if d.sources
            .iter()
            .any(|id| h.evidence[id].last().unwrap().revision > d.revision)
            || d.depends_on.iter().any(|id| h.decision(id).is_none())
            || (d.joint.is_some() && last_model_change.is_some_and(|c| c.revision > d.revision))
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
    state.goal = goal;
    state.revision = revision;
    Ok(state)
}

fn apply_change(
    model: &mut ProspectGraph,
    h: &History,
    change: &Change,
    d: &Decision,
) -> Result<(), String> {
    if (change.kind == "create" && !h.changes.is_empty())
        || (matches!(change.kind.as_str(), "focus" | "layout")
            && (!change.affected.is_empty() || !change.facts.is_empty()))
        || (!matches!(change.kind.as_str(), "focus" | "layout") && !change.affected.contains(&d.id))
    {
        return Err("Invalid affected decisions.".into());
    }
    if change.reverses.is_some()
        || !matches!(
            change.kind.as_str(),
            "create"
                | "focus"
                | "layout"
                | "decide"
                | "adopt"
                | "correct"
                | "withdraw"
                | "prioritize"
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
