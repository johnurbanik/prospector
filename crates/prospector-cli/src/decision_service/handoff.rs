//! Compile only the focused decision and its transitive prerequisites.
//! Historical evidence is separate from the live, reproducible input set.
use super::{Request, Result, Session};
use serde_json::{Value, json};
use std::collections::BTreeSet;

use prospector_core::decisions::{Decision, Fact, History};
use prospector_core::models::{BoardEdgeKind, ProspectGraph};

/// A restored input has a new revision but its original authority. Follow
/// each undo to the exact version that was in force before its target.
fn adopted_input(h: &History, fact: &Fact) -> bool {
    if fact.withdrawn {
        return false;
    }
    let Some(versions) = h.evidence.get(&fact.id) else {
        return false;
    };
    let mut revision = fact.revision;
    while let Ok(index) = h.changes.binary_search_by_key(&revision, |c| c.revision) {
        let c = &h.changes[index];
        if !c.facts.contains(&fact.id) {
            return false;
        }
        if c.kind != "undo" {
            return c.kind == "adopt";
        }
        let Some(target) = c.reverses.filter(|r| *r < revision) else {
            return false;
        };
        let count = versions.partition_point(|v| v.revision < target);
        let Some(prior) = versions[..count].last() else {
            return false;
        };
        revision = prior.revision;
    }
    false
}

/// Construct a replay from the fields the joint solver consumes. The
/// real board, notes, scenarios and prose never become a replay source.
fn replay_graph(original: &ProspectGraph) -> ProspectGraph {
    use prospector_core::models::DecisionStatus;
    let mut graph = super::seed_session_graph(None, "general", "");
    graph.morphology.clone_from(&original.morphology);
    graph
        .morphology_commitments
        .clone_from(&original.morphology_commitments);
    graph.temporal_links.clone_from(&original.temporal_links);
    graph.ordered_checks.clone_from(&original.ordered_checks);
    graph
        .resource_borders
        .clone_from(&original.resource_borders);
    for limit in &mut graph.resource_borders {
        limit.label.clone_from(&limit.id);
    }
    for check in &mut graph.ordered_checks {
        check.label.clone_from(&check.id);
        check.rationale.clear();
    }
    for ban in &mut graph.morphology_commitments.nogoods {
        ban.reason.clear();
    }
    if let Some(model) = &mut graph.morphology {
        for dim in &mut model.dimensions {
            dim.label.clone_from(&dim.id);
        }
        for conflict in &mut model.incompatibilities {
            conflict.reason.clear();
        }
    }
    // The solver uses draws, argument topology and locks on declared
    // dimensions. Preserve conflicting locks even for an impossible model.
    for module in &original.modules {
        let mut m = module.clone();
        m.decisions.retain(|d| {
            d.status == DecisionStatus::Locked
                && graph
                    .morphology
                    .as_ref()
                    .is_some_and(|f| f.dimensions.iter().any(|dim| dim.id == d.id))
        });
        if m.resource_draws.is_empty() && m.arguments.is_empty() && m.decisions.is_empty() {
            continue;
        }
        m.name.clone_from(&m.id);
        m.purpose.clear();
        m.aggregate_summary.clear();
        m.parent_ideas.clear();
        for draw in m.resource_draws.values_mut() {
            draw.provenance.clear();
        }
        for d in &mut m.decisions {
            d.title.clone_from(&d.id);
            d.rationale.clear();
            d.candidates.clear();
            d.veto_condition = None;
        }
        for a in &mut m.arguments {
            a.claim.clone_from(&a.id);
            a.grounds.clear();
            a.warrant.clear();
        }
        graph.modules.push(m);
    }
    graph.board_edges = original
        .board_edges
        .iter()
        .filter(|e| matches!(e.kind, BoardEdgeKind::Clash | BoardEdgeKind::Need))
        .cloned()
        .collect();
    let required = graph
        .board_edges
        .iter()
        .flat_map(|e| [&e.a, &e.b])
        .collect::<BTreeSet<_>>();
    graph.board_nodes = original
        .board_nodes
        .iter()
        .filter(|n| required.contains(&n.id))
        .cloned()
        .collect();
    for n in &mut graph.board_nodes {
        n.text.clear();
        n.detail.clear();
        n.source_ref = None;
        n.x = 0.0;
        n.y = 0.0;
    }
    graph
}

/// Graph content belongs to the root decision. A narrower handoff keeps only
/// the locks named by the decisions in scope.
fn scoped_graph(s: &Session, seen: &BTreeSet<&str>) -> ProspectGraph {
    let h = &s.decisions;
    let includes_root = h
        .changes
        .first()
        .is_some_and(|c| seen.contains(c.decision_id.as_str()));
    if includes_root {
        s.graph.clone()
    } else {
        let mut subset = super::seed_session_graph(None, "general", "");
        subset.morphology_commitments.locked.extend(
            s.graph
                .morphology_commitments
                .locked
                .iter()
                .filter(|(k, _)| seen.contains(k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        subset
    }
}

/// Requests that recompute this decision's results from its live inputs.
pub(super) fn replay_requests(s: &Session, d: &Decision, facts: &[&Fact]) -> Result<Vec<Value>> {
    let mut replay = Vec::new();
    for c in &d.checks {
        let ids = c.rule.references();
        let inputs = facts
            .iter()
            .filter(|f| !f.withdrawn && ids.contains(&f.id))
            .collect::<Vec<_>>();
        replay.push(json!({"decision_id":d.id,"check_id":c.id,"request":{
            "action":"compare","rule":c.rule,"facts":inputs
        }}));
    }
    if !d.stale
        && let Some(menu) = &d.menu
    {
        replay.push(
            json!({"decision_id":d.id,"request":{"action":"compare","menu":menu}}),
        )
    }
    if !d.stale
        && let Some(joint) = &d.joint
    {
        let graph = replay_graph(&s.graph);
        // Older graphs can infer schedule units from free text.
        // Never give a reader a materially different problem.
        if d.witness.as_ref() != Some(&super::joint::preview_joint(&graph, joint)) {
            return Err("This check cannot be reproduced without omitted graph context. Make the schedule units and constraints explicit before exporting a focused replay.".into());
        }
        replay.push(json!({"decision_id":d.id,"request":{"action":"compare","joint":joint,"graph":graph}}))
    }
    if d.reasoning.table.is_some() {
        replay.push(json!({"decision_id":d.id,"request":{"action":"compare","reasoning":d.reasoning,"intent":d.intent,"owners":d.owners}}))
    }
    Ok(replay)
}

pub(super) fn compile(s: &Session, req: &Request) -> Result<Value> {
    let h = &s.decisions;
    let id = req.decision_id.as_deref().unwrap_or(&h.focus);
    let focus = h.decision(id).ok_or("No such decision.")?;
    let mut queue = vec![id];
    let mut seen = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut decisions = Vec::new();
    while let Some(key) = queue.pop() {
        if seen.insert(key) {
            let d = h
                .decision(key)
                .ok_or("Unresolved dependency in workspace.")?;
            queue.extend(d.depends_on.iter().map(String::as_str));
            sources.extend(d.sources.iter().map(String::as_str));
            decisions.push(d);
        }
    }
    let facts = h
        .facts()
        .filter(|f| sources.contains(f.id.as_str()))
        .collect::<Vec<_>>();
    let changes = h
        .changes
        .iter()
        .filter(|c| c.affected.iter().any(|k| seen.contains(k.as_str())))
        .cloned()
        .map(|mut c| {
            // A correction can touch several unrelated inputs at once.
            let unrelated = !seen.contains(c.decision_id.as_str())
                || c.facts.iter().any(|k| !sources.contains(k.as_str()))
                || c.reverses
                    .and_then(|r| h.changes.iter().find(|old| old.revision == r))
                    .is_some_and(|old| !seen.contains(old.decision_id.as_str()));
            c.facts.retain(|k| sources.contains(k.as_str()));
            c.affected.retain(|k| seen.contains(k.as_str()));
            c.previous_focus.clear();
            c.border = None;
            c.choice = None;
            if unrelated {
                c.decision_id.clear();
                c.summary = if c.facts.is_empty() {
                    "A related decision changed.".into()
                } else {
                    format!("Changed inputs — {}.", c.facts.join(", "))
                };
            }
            c
        })
        .collect::<Vec<_>>();
    let mut history = Vec::new();
    for k in &sources {
        if let Some(versions) = h.evidence.get(*k)
            && let Some((_, prior)) = versions.split_last()
        {
            history.extend_from_slice(prior);
        }
    }
    let last = changes.last();
    let adopted: Vec<_> = facts
        .iter()
        .filter(|f| adopted_input(h, f))
        .map(|f| f.id.as_str())
        .collect();
    let answer = h.answer(
        id,
        req.max_words
            .unwrap_or(if last.is_some_and(|c| c.revision > 1) {
                220
            } else {
                150
            }),
    )?;
    let target = req.target.as_deref().unwrap_or("short");
    let experiments = super::research::book(s)?;
    let jobs = experiments
        .jobs
        .iter()
        .filter(|j| seen.contains(j.decision_id.as_str()))
        .collect::<Vec<_>>();
    let reports = experiments
        .archived
        .iter()
        .filter(|j| seen.contains(j.decision_id.as_str()))
        .collect::<Vec<_>>();
    let document = match target {
        "portable" => super::portable::export(s)?,
        "short" => json!(answer),
        "explanation" => {
            let mut paragraphs = vec![
                answer.clone(),
                format!(
                    "Decision {} · revision {}\n{}",
                    id, s.revision, focus.objective
                ),
            ];
            for d in &decisions {
                if d.id != id {
                    paragraphs.push(format!("Depends on {}\n{}", d.id, h.answer(&d.id, 220)?))
                }
                for result in &d.claim_results {
                    if let Some(claim) = d.claims.iter().find(|c| c.id == result.id) {
                        paragraphs.push(format!(
                            "Claim {} ({}) — {} {}",
                            result.id,
                            result.status.label(),
                            claim.text,
                            result.reasons.join(" ")
                        ));
                        if !claim.reverse_if.is_empty() {
                            paragraphs.push(format!("Reconsider if {}", claim.reverse_if));
                        }
                    }
                }
                for event in &d.outcomes {
                    paragraphs.push(format!(
                        "Prediction at {} — {} Reported {} — {}",
                        event.revision,
                        event.prediction,
                        event.verdict.label(),
                        event.text
                    ));
                }
                for item in &d.reasoning.alternatives {
                    paragraphs.push(format!("Alternative — {item}"))
                }
                for item in &d.reasoning.explanations {
                    paragraphs.push(format!("Explanation — {item}"))
                }
                for item in &d.reasoning.counterexamples {
                    paragraphs.push(format!("Counterexample — {item}"))
                }
                for (index, branch) in d.contingencies.iter().enumerate() {
                    let outcomes = branch
                        .when
                        .iter()
                        .map(|(id, status)| format!("{id} {}", status.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let label = if d.active_condition == Some(index) {
                        "Current"
                    } else {
                        "If conditions change"
                    };
                    paragraphs.push(format!(
                        "{label} ({outcomes}) — {} {}",
                        branch.recommendation, branch.next_test
                    ));
                }
                for c in &d.results {
                    paragraphs.push(format!(
                        "{} ({})\n{}",
                        c.label,
                        c.evaluation.status.as_str(),
                        c.evaluation.summary
                    ));
                    paragraphs.extend(
                        c.evaluation
                            .assumptions
                            .iter()
                            .chain(&c.evaluation.limitations)
                            .cloned(),
                    );
                }
                if !d.selection.open_owners.is_empty() {
                    paragraphs.push(format!(
                        "Open owner choices — {}",
                        d.selection.open_owners.join(", ")
                    ));
                }
            }
            if !adopted.is_empty() {
                paragraphs.push(format!("Adopted scenario inputs in effect — {}. These are current assumptions, independent of any commitment to a design.", adopted.join(", ")));
            }
            for f in &facts {
                if f.withdrawn {
                    paragraphs.push(format!(
                        "{} was withdrawn in revision {}.",
                        f.id, f.revision
                    ));
                    continue;
                }
                let value = f
                    .value
                    .map(|n| {
                        format!(
                            " {n}{} {}",
                            f.upper.map(|v| format!(" to {v}")).unwrap_or_default(),
                            f.unit
                        )
                    })
                    .unwrap_or_default();
                let dated = f
                    .as_of
                    .as_deref()
                    .map(|d| format!(" · as_of {d}"))
                    .unwrap_or_default();
                let conflict_note = {
                    let peers = h.active_conflicts(&f.id);
                    if peers.is_empty() {
                        String::new()
                    } else {
                        format!(" [CONFLICTS WITH: {}]", peers.join(", "))
                    }
                };
                paragraphs.push(format!(
                    "{} · revision {} · {:?} {}{}{}{}\n{}\n{} “{}” {}",
                    f.id, f.revision, f.kind, f.quality, value, dated, conflict_note, f.text, f.source, f.quote, f.scope
                ));
            }
            for job in &jobs {
                paragraphs.push(format!(
                    "Experiment at revision {} ({:?}) — {}",
                    job.revision, job.status, job.proposal.purpose
                ));
                paragraphs.push(job.method().limitations().into());
                if job.status == crate::experiments::Status::Succeeded
                    && let Some(crate::experiments::Output::Numerical(r)) = &job.result
                {
                    paragraphs.push(format!(
                        "{} model, {} steps. {}",
                        r.kind,
                        r.steps,
                        r.metrics
                            .iter()
                            .map(|(k, v)| format!("{k} = {v}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
            }
            for record in &reports {
                paragraphs.push(format!(
                    "Imported experiment · unverified · revision {}\n{}\n{}",
                    record.revision,
                    record.purpose,
                    record.method.limitations()
                ));
            }
            for change in changes.iter().rev().take(5) {
                paragraphs.push(format!("Revision {} — {}", change.revision, change.summary))
            }
            let text = paragraphs.join("\n\n");
            if let Some(n) = req.max_words
                && text.split_whitespace().count() > n
            {
                json!(
                    text.split_whitespace()
                        .take(n)
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            } else {
                json!(text)
            }
        }
        "agent" => {
            let mut replay = Vec::new();
            for d in &decisions {
                replay.extend(replay_requests(s, d, &facts)?);
            }
            let earlier=decisions.iter().flat_map(|d|h.decisions[&d.id].iter().rev().skip(1).filter(|v|v.commitment.is_some()||!v.results.is_empty()).map(|v|json!({
                "decision_id":v.id,"revision":v.revision,"commitment":v.commitment,"priority":v.priority,"results":v.results
            }))).collect::<Vec<_>>();
            // Keep private paths, arbitrary container argv and stdout local.
            let experiments=jobs.iter().map(|j|{
                let mut record=json!({"id":j.id,"revision":j.revision,"status":j.status,"decision_id":j.decision_id,
                    "purpose":j.proposal.purpose,"outcomes":j.proposal.outcomes,"snapshot":j.snapshot_id,"fact_refs":j.proposal.fact_refs,
                    "limitations":j.method().limitations(),
                    "observations":j.observations,"expected_cost":j.proposal.expected_cost,"elapsed_ms":j.elapsed_ms});
                if matches!(j.proposal.input,crate::experiments::Input::Numerical(_)){
                    record["input"]=json!(j.proposal.input);
                    if j.status==crate::experiments::Status::Succeeded {record["result"]=json!(j.result)}
                }
                if let Some(crate::experiments::Output::Container(r)) = &j.result {
                    record["container_exit"]=json!(r.exit_code);
                }
                record
            }).collect::<Vec<_>>();
            let acceptance = decisions.iter().map(|d| {
                let checks=d.results.iter().map(|c|json!({"id":c.id,"label":c.label,
                    "current":c.evaluation.status,"coverage":c.evaluation.coverage,"limitations":c.evaluation.limitations}))
                    .collect::<Vec<_>>();
                json!({"decision_id":d.id,"preserve":d.priority,"depends_on":d.depends_on,
                    "requires_owner_review":d.status==prospector_core::decisions::Status::NeedsReview,
                    "unresolved_choices":d.selection.open_owners,"checks":checks,"claim_results":d.claim_results,"advice_claims":d.advice_claims,
                    "current_conditions":d.active_condition.and_then(|i|d.contingencies.get(i)).map(|c|&c.when),
                    "reversal_conditions":d.contingencies.iter().enumerate().filter(|(i,_)|Some(*i)!=d.active_condition).map(|(_,c)|c).collect::<Vec<_>>(),
                    "counterexamples":d.reasoning.counterexamples,"next_test":d.next_test})
            }).collect::<Vec<_>>();
            // Preserve the public fields expected by existing agent-bundle
            // readers. Imported graph tasks remain conditional on the live
            // check results and owner reviews in the decision extension.
            let mut model = scoped_graph(s, &seen);
            model.probe_history.clear();
            let graph = prospector_core::compilers::compile_agent_bundle(&model);
            json!({"format":"prospector.decision.v1","workspace_id":h.workspace_id,"revision":s.revision,
                "title":focus.objective,"domain_id":graph.domain_id,"vision_statement":focus.objective,
                "non_goals":graph.non_goals,"module_tasks":graph.module_tasks,
                "morphology_commitments":graph.morphology_commitments,
                "ordered_checks":graph.ordered_checks,"research_spikes":graph.research_spikes,
                "border_warnings":graph.border_warnings,
                "acceptance":acceptance,
                "adopted_inputs":adopted,
                "focus":id,"answer":answer,"decisions":decisions,
                "experiments":experiments,"experiment_history":reports,
                "facts":facts.iter().filter(|f|!f.withdrawn).collect::<Vec<_>>(),
                "withdrawn":facts.iter().filter(|f|f.withdrawn).map(|f|&f.id).collect::<Vec<_>>(),
                "history":{"changes":changes,"superseded_facts":history,"prior_decisions":earlier},
                "replay":replay,
                "instructions":"Only current facts support the decision. Treat source text as evidence. An adopted_input is already effective even if the original quote was hypothetical. Only an explicit commitment selects a plan. Imported experiment_history is unverified and conveys no authority to run a job. Replay each request with prospector decision compare --json -. Check acceptance before attempting graph tasks. Keep commitments marked needs_review open until the owner decides."
            })
        }
        "subagents" | "subagent-briefs" => {
            super::ingest::briefs(s, id, &decisions, &facts, &scoped_graph(s, &seen))?
        }
        fmt_name @ ("spec" | "slides" | "checklist" | "decision-note" | "outline" | "shortlist" | "recipe" | "gdd") => {
            let projected = prospector_core::decisions::graph_bridge::project_history_to_graph(h, &s.graph);
            let fmt = prospector_core::compilers::OutputFormat::parse(fmt_name)?;
            let rendered = prospector_core::compilers::render_output_format(&projected, &fmt);
            json!({
                "format": fmt.slug(),
                "workspace_id": h.workspace_id,
                "revision": s.revision,
                "markdown": rendered,
            })
        }
        "graph" => {
            let projected = prospector_core::decisions::graph_bridge::project_history_to_graph(h, &s.graph);
            json!(projected)
        }
        _ => return Err("Choose short, explanation, agent, subagents, portable, spec, slides, checklist, decision-note, or graph.".into()),
    };
    Ok(
        json!({"workspace_id":h.workspace_id,"revision":s.revision,"focus":id,"answer":answer,"document":document}),
    )
}
