//! Compile only the focused decision and its transitive prerequisites.
//! Historical evidence is separate from the live, reproducible input set.
use super::{Request, Result, Session};
use serde_json::{Value, json};
use std::collections::BTreeSet;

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
        .filter(|f| {
            !f.withdrawn
                && changes.iter().any(|c| {
                    c.kind == "adopt" && c.revision == f.revision && c.facts.contains(&f.id)
                })
        })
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
                paragraphs.push(format!(
                    "{} · revision {} · {:?} {}{}\n{}\n{} “{}” {}",
                    f.id, f.revision, f.kind, f.quality, value, f.text, f.source, f.quote, f.scope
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
                    // A reproducible cost model does not need Canvas chat or display state.
                    let mut graph = s.graph.clone();
                    graph.board_messages.clear();
                    graph.probe_history.clear();
                    replay.push(json!({"decision_id":d.id,"request":{"action":"compare","joint":joint,"graph":graph}}))
                }
                if d.reasoning.table.is_some() {
                    replay.push(json!({"decision_id":d.id,"request":{"action":"compare","reasoning":d.reasoning,"intent":d.intent,"owners":d.owners}}))
                }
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
                    "unresolved_choices":d.selection.open_owners,"checks":checks,
                    "current_conditions":d.active_condition.and_then(|i|d.contingencies.get(i)).map(|c|&c.when),
                    "reversal_conditions":d.contingencies.iter().enumerate().filter(|(i,_)|Some(*i)!=d.active_condition).map(|(_,c)|c).collect::<Vec<_>>(),
                    "counterexamples":d.reasoning.counterexamples,"next_test":d.next_test})
            }).collect::<Vec<_>>();
            // Preserve the public fields expected by existing agent-bundle
            // readers. Imported graph tasks remain conditional on the live
            // check results and owner reviews in the decision extension.
            let graph = prospector_core::compilers::compile_agent_bundle(&s.graph);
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
        _ => return Err("Choose short, explanation, agent or portable.".into()),
    };
    Ok(
        json!({"workspace_id":h.workspace_id,"revision":s.revision,"focus":id,"answer":answer,"document":document}),
    )
}
