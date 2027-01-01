//! Transport-neutral decision operations. Model calls and experiments happen
//! outside the file lock. Save always rechecks the revision under that lock.
use crate::decision_store::{Saved, Store, StoreError};
use prospector_core::decisions::{Check, Decision, Fact, Patch, validate_id};
mod auto_model;
pub(crate) mod cancel_turn;
mod canvas;
pub(crate) mod chat;
mod handoff;
mod ingest;
mod investigate;
mod lookup;
mod portable;
mod protocol;
pub(crate) use protocol::{compact, parse, tool, trim_logs};
mod research;
mod turn;
mod verify;
use prospector_core::elicitation::{ElicitationSessionState as Session, seed_session_graph};
use prospector_core::models::ProspectGraph;
use prospector_core::reasoning::{Intent, OwnerChoice, ReasoningInput, select_action_for};
use prospector_core::{calculation, joint, menu};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::process::ExitCode;

#[derive(Debug)]
pub(crate) struct Error(pub Value);
impl From<String> for Error {
    fn from(error: String) -> Self {
        Self(json!({"code":"invalid","error":error}))
    }
}
impl From<&str> for Error {
    fn from(s: &str) -> Self {
        s.to_string().into()
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        e.to_string().into()
    }
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        let mut detail = json!(e);
        let message = match e {
            StoreError::Stale { .. } => {
                "Another client changed this workspace. Reload before applying your edit."
            }
            StoreError::Busy => "A save is in progress. Retry with the same operation ID.",
            StoreError::TokenConflict => {
                "That operation ID has already been used for a different edit."
            }
            StoreError::NotFound => "Workspace not found.",
            StoreError::InvalidToken => "Use a unique operation_id of 1 to 256 bytes.",
            StoreError::InvalidId => "Invalid workspace ID.",
            StoreError::UnsafePath => {
                "Use an absolute workspace directory without redirected files or folders."
            }
            StoreError::UnsupportedVersion => "Unsupported workspace version.",
            StoreError::Io => "Workspace I/O failed. Check the storage directory.",
            StoreError::Corrupt => "Workspace data is damaged. No changes were made.",
        };
        detail["error"] = json!(message);
        Self(detail)
    }
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchRule {
    rule: calculation::Rule,
    #[serde(default)]
    facts: Vec<Fact>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Request {
    version: Option<u32>,
    action: String,
    operation_id: String,
    revision: Option<u64>,
    workspace_id: Option<String>,
    decision_id: Option<String>,
    text: String,
    graph: Option<ProspectGraph>,
    inline: Option<Session>,
    temporary: bool,
    reasoning: Option<ReasoningInput>,
    menu: Option<menu::MenuSpec>,
    analyze: bool,
    batch: Vec<BatchRule>,
    operations: Vec<Value>,
    joint: Option<joint::JointRequest>,
    rule: Option<calculation::Rule>,
    facts: Vec<Fact>,
    owners: Vec<OwnerChoice>,
    intent: Intent,
    provider: Option<String>,
    model: Option<String>,
    max_words: Option<usize>,
    target: Option<String>,
    patch: Option<Patch>,
    preview: Option<Preview>,
    settings: Option<crate::experiments::Settings>,
    policy: Option<research::Policy>,
    experiment: Option<crate::experiments::Proposal>,
    job_id: Option<String>,
    inspect: Option<research::Inspect>,
    files: Vec<String>,
    observation: Option<crate::experiments::Observation>,
    legacy: Option<Value>,
    notes: Vec<String>,
    board: Option<canvas::Board>,
    lines: Option<String>,
    table: Option<menu::MenuTableInput>,
    models_disc: Option<prospector_core::models_disc::ModelDiscriminationRequest>,
    tail_bounds: Option<prospector_core::tail_bounds::TailBoundRequest>,
    schedule: Option<Vec<prospector_core::solvers::stnu::TemporalLink>>,
    schedules: Option<Vec<prospector_core::solvers::stnu::StnuCandidate>>,
    scout: Option<Value>,
    soka_align: Option<Value>,
    dsm: Option<prospector_core::solvers::dsm::Dsm>,
    dynamics: Option<prospector_core::dynamics::DynamicsRequest>,
    outranking: Option<prospector_core::outranking::OutrankingMatrixRequest>,
    solver: Option<String>,
    input: Option<Value>,
    evidence_id: Option<String>,
    gates_advice: bool,
    worker_id: Option<String>,
    spike_id: Option<String>,
    findings: Vec<ingest::Finding>,
}

pub(crate) fn command(args: &[String]) -> ExitCode {
    if args.is_empty() || matches!(args[0].as_str(), "help" | "-h" | "--help") {
        println!(
            "prospector decision <decide|batch|verify|diagnose|model|investigate|audit|get|list|create|canvas|board|bulk|import|import_result|ingest_results|focus|compare|correct|withdraw|prioritize|commit|preview|adopt|discard|undo|compile|settings|policy|inspect|experiment|approve|cancel> --json -\nUse - for stdin or supply a JSON request file.\n\nSubagent handoff\n  compile with \"target\":\"subagents\" returns bounded worker briefs with replay requests and callback templates.\n  ingest_results takes workspace_id, decision_id, revision, operation_id, worker_id or spike_id, and findings [{{fact, script_digest, verification_note}}].\n  Workers can report facts only. A finding without a quote and source is saved as an assumption.\n  Parallel callbacks can keep the revision in their brief while their decision and evidence are unchanged. A batch can hold several."
        );
        return ExitCode::SUCCESS;
    }
    let result = read_command(args).and_then(|body| {
        let is_interactive = body
            .get("interactive")
            .or_else(|| body.get("normalize"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_interactive {
            crate::decision_norm::dispatch_interactive(body)
        } else {
            dispatch(body)
        }
    });
    match result {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            println!("{}", err.0);
            ExitCode::FAILURE
        }
    }
}

fn read_command(args: &[String]) -> Result<Value> {
    let mut body = match &args[1..] {
        [] => json!({}),
        [key, source] if key == "--json" => {
            let reader: Box<dyn Read> = match source.as_str() {
                "-" => Box::new(std::io::stdin().lock()),
                path => Box::new(std::fs::File::open(path).map_err(|e| e.to_string())?),
            };
            let mut text = String::new();
            reader
                .take(16_777_217)
                .read_to_string(&mut text)
                .map_err(|e| e.to_string())?;
            if text.len() > 16_777_216 {
                return Err("Request exceeds 16 MiB.".into());
            }
            parse(text.trim_start_matches('\u{feff}').as_bytes())?
        }
        _ => return Err("Expected --json - or --json FILE.".into()),
    };
    if !body.is_object() || body.get("action").is_some_and(|v| *v != args[0]) {
        return Err("Send a JSON object for the named action.".into());
    }
    body["action"] = json!(args[0]);
    Ok(body)
}

fn view(
    state: &Session,
    selected: Option<&str>,
    temporary: bool,
    replayed: bool,
    limit: Option<usize>,
) -> Result<Value> {
    view_inner(state, selected, temporary, replayed, limit, false)
}

fn view_inner(
    state: &Session,
    selected: Option<&str>,
    temporary: bool,
    replayed: bool,
    limit: Option<usize>,
    turn_mode: bool,
) -> Result<Value> {
    let history = &state.decisions;
    let focus = selected.unwrap_or(&history.focus);
    let decision = history.decision(focus).ok_or("Unknown decision.")?;
    let correction = history.changes.last().is_some_and(|change| {
        change.revision > 1
            && (change.kind != "decide"
                || change
                    .facts
                    .iter()
                    .any(|k| history.evidence.get(k).is_some_and(|v| v.len() > 1)))
    });
    let answer = history.answer(focus, limit.unwrap_or(if correction { 220 } else { 150 }))?;
    let experiments = research::book(state)?;
    let mut experiment_view = json!(&experiments);
    if let Some(jobs) = experiment_view["jobs"].as_array_mut() {
        for (item, job) in jobs.iter_mut().zip(&experiments.jobs) {
            item["limitations"] = json!(job.method().limitations());
        }
    }
    let mut out = if turn_mode {
        let relevant_facts = history
            .facts()
            .filter(|f| decision.sources.contains(&f.id))
            .collect::<Vec<_>>();
        let last_change = history.changes.last().into_iter().collect::<Vec<_>>();
        json!({
            "version":history.version,"workspace_id":history.workspace_id,"revision":state.revision,"focus":focus,
            "decision":decision,"answer":answer,"verification_note":decision.verification_note(),
            "commit_options":prospector_core::decisions::ChoiceChange::available(&state.graph,focus),
            "leading_check": history.ordered_checks(focus).first().map(|r|&r.id),
            "facts":relevant_facts,
            "changes":last_change,"replayed":replayed,
            "experiments":experiment_view
        })
    } else {
        json!({
            "version":history.version,"workspace_id":history.workspace_id,"revision":state.revision,"focus":focus,
            "decision":decision,"answer":answer,"verification_note":decision.verification_note(),
            "commit_options":prospector_core::decisions::ChoiceChange::available(&state.graph,focus),
            "leading_check": history.ordered_checks(focus).first().map(|r|&r.id),
            "resource_borders":state.graph.resource_borders,
            "versions":history.decisions,"evidence":history.evidence,
            "decisions":history.current().collect::<Vec<_>>(),
            "facts":history.facts().collect::<Vec<_>>(),
            "changes":history.changes,"replayed":replayed,"undo":history.undo_target(),
            "experiments":experiment_view
        })
    };
    if !decision.advice_claims.is_empty() {
        out["advice_support"] = json!({
            "claims":decision.advice_claims,
            "blocking_claim":decision.open_advice_claim().map(|r| &r.id),
            "checks":decision.checks.iter().filter(|c|decision.advice_check(&c.id)).map(|c| &c.id).collect::<Vec<_>>()
        });
    }
    let analysis = investigate::analyze(history, decision);
    if let Some(plan) = analysis.plan {
        out["investigation"] = plan;
    }
    if analysis.stop {
        out["stop"] = json!(true);
        out["stop_reason"] = json!(analysis.stop_reason);
    }
    if temporary {
        out["inline"] = json!(state);
    }
    Ok(out)
}

fn impact_summary(
    before: &prospector_core::decisions::History,
    after: &prospector_core::decisions::History,
) -> Value {
    use prospector_core::decisions::Status;
    let mut reopened = Vec::new();
    let mut newly_reopened = Vec::new();
    let mut reopened_commitments = Vec::new();
    let mut affected_open_decisions = Vec::new();
    let mut affected_decisions = Vec::new();
    let mut needs_review = Vec::new();
    let mut refreshed_only = Vec::new();
    let mut survived_commitments = Vec::new();
    let mut unaffected_decisions = Vec::new();

    for cur in after.current() {
        match before.decision(&cur.id) {
            None => {
                affected_decisions.push(cur.id.clone());
                if cur.status == Status::Committed {
                    survived_commitments.push(cur.id.clone());
                } else if cur.status == Status::Open {
                    affected_open_decisions.push(cur.id.clone());
                }
            }
            Some(prev) => {
                let was_stale = prev.stale || prev.status == Status::NeedsReview;
                let now_stale = cur.stale || cur.status == Status::NeedsReview;
                let changed = cur.revision != prev.revision;
                if changed {
                    affected_decisions.push(cur.id.clone());
                    if cur.status == Status::Open {
                        affected_open_decisions.push(cur.id.clone());
                    }
                }
                if changed && now_stale {
                    reopened.push(cur.id.clone());
                    if !was_stale {
                        newly_reopened.push(cur.id.clone());
                    }
                } else if changed {
                    refreshed_only.push(cur.id.clone());
                } else {
                    unaffected_decisions.push(cur.id.clone());
                }
                if prev.status == Status::Committed {
                    if cur.status == Status::NeedsReview {
                        needs_review.push(cur.id.clone());
                        reopened_commitments.push(cur.id.clone());
                    } else if cur.status == Status::Committed {
                        survived_commitments.push(cur.id.clone());
                    }
                } else if changed && cur.status == Status::NeedsReview {
                    reopened_commitments.push(cur.id.clone());
                }
            }
        }
    }
    let contradictions = after
        .all_active_contradictions()
        .into_iter()
        .map(|(a, b)| json!([a, b]))
        .collect::<Vec<_>>();
    let survived_commitments_count = survived_commitments.len();
    let unaffected_count = unaffected_decisions.len();
    json!({
        "reopened": reopened,
        "newly_reopened": newly_reopened,
        "reopened_commitments": reopened_commitments,
        "affected_open_decisions": affected_open_decisions,
        "affected_decisions": affected_decisions,
        "needs_review": needs_review,
        "refreshed_only": refreshed_only,
        "survived_commitments": survived_commitments,
        "unaffected_decisions": unaffected_decisions,
        "survived_commitments_count": survived_commitments_count,
        "unaffected_count": unaffected_count,
        "active_contradictions": contradictions,
    })
}

/// Zero-clone O(N) impact summary computed directly from the append-only
/// decision version stacks at `revision` (used inside native `batch`).
fn impact_at_revision(history: &prospector_core::decisions::History, revision: u64) -> Value {
    use prospector_core::decisions::Status;
    let mut reopened = Vec::new();
    let mut newly_reopened = Vec::new();
    let mut reopened_commitments = Vec::new();
    let mut affected_open_decisions = Vec::new();
    let mut affected_decisions = Vec::new();
    let mut needs_review = Vec::new();
    let mut refreshed_only = Vec::new();
    let mut survived_commitments = Vec::new();
    let mut unaffected_decisions = Vec::new();

    for versions in history.decisions.values() {
        let Some(cur) = versions.last() else {
            continue;
        };
        if cur.archived {
            continue;
        }
        if cur.revision == revision {
            let prev = versions.len().checked_sub(2).and_then(|i| versions.get(i));
            match prev {
                None => {
                    affected_decisions.push(cur.id.clone());
                    if cur.status == Status::Committed {
                        survived_commitments.push(cur.id.clone());
                    } else if cur.status == Status::Open {
                        affected_open_decisions.push(cur.id.clone());
                    }
                }
                Some(prev) => {
                    let was_stale = prev.stale || prev.status == Status::NeedsReview;
                    let now_stale = cur.stale || cur.status == Status::NeedsReview;
                    affected_decisions.push(cur.id.clone());
                    if cur.status == Status::Open {
                        affected_open_decisions.push(cur.id.clone());
                    }
                    if now_stale {
                        reopened.push(cur.id.clone());
                        if !was_stale {
                            newly_reopened.push(cur.id.clone());
                        }
                    } else {
                        refreshed_only.push(cur.id.clone());
                    }
                    if prev.status == Status::Committed {
                        if cur.status == Status::NeedsReview {
                            needs_review.push(cur.id.clone());
                            reopened_commitments.push(cur.id.clone());
                        } else if cur.status == Status::Committed {
                            survived_commitments.push(cur.id.clone());
                        }
                    } else if cur.status == Status::NeedsReview {
                        reopened_commitments.push(cur.id.clone());
                    }
                }
            }
        } else {
            unaffected_decisions.push(cur.id.clone());
            if cur.status == Status::Committed {
                survived_commitments.push(cur.id.clone());
            }
        }
    }
    let contradictions = history
        .all_active_contradictions()
        .into_iter()
        .map(|(a, b)| json!([a, b]))
        .collect::<Vec<_>>();
    let survived_commitments_count = survived_commitments.len();
    let unaffected_count = unaffected_decisions.len();
    json!({
        "reopened": reopened,
        "newly_reopened": newly_reopened,
        "reopened_commitments": reopened_commitments,
        "affected_open_decisions": affected_open_decisions,
        "affected_decisions": affected_decisions,
        "needs_review": needs_review,
        "refreshed_only": refreshed_only,
        "survived_commitments": survived_commitments,
        "unaffected_decisions": unaffected_decisions,
        "survived_commitments_count": survived_commitments_count,
        "unaffected_count": unaffected_count,
        "active_contradictions": contradictions,
    })
}

fn diagnose(state: &Session) -> Result<Value> {
    let projected = prospector_core::decisions::graph_bridge::project_history_to_graph(
        &state.decisions,
        &state.graph,
    );
    let diagnostics = prospector_core::workspace_solver::WorkspaceSolver::new().analyze(&projected);
    let bundle = prospector_core::compilers::compile_agent_bundle(&projected);
    Ok(json!({
        "workspace_id": state.decisions.workspace_id,
        "revision": state.revision,
        "feasible": diagnostics.feasible,
        "diagnostics": diagnostics,
        "agent_bundle_summary": {
            "module_tasks": bundle.module_tasks.len(),
            "research_spikes": bundle.research_spikes.len(),
            "border_warnings": bundle.border_warnings,
        },
        "projected_graph": projected,
    }))
}

fn audit(state: &Session) -> Result<Value> {
    use prospector_core::decisions::Status;
    let h = &state.decisions;
    let decisions: Vec<_> = h.current().collect();
    let mut dependency_count = 0usize;
    let mut committed = 0usize;
    let mut open = 0usize;
    let mut needs_review = Vec::new();
    let mut stale = Vec::new();
    let mut leverage: Vec<(usize, String, String)> = Vec::new();

    for d in &decisions {
        dependency_count += d.depends_on.len();
        match d.status {
            Status::Committed => committed += 1,
            Status::Open => open += 1,
            Status::NeedsReview => needs_review.push(json!({
                "id": d.id,
                "objective": d.objective,
                "commitment": d.commitment,
                "revision": d.revision,
            })),
        }
        if d.stale {
            stale.push(d.id.clone());
        }
        let down = h.downstream_count(&d.id);
        if down > 0 {
            leverage.push((down, d.id.clone(), d.objective.clone()));
        }
    }
    leverage.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    leverage.truncate(10);

    let contradictions = h
        .all_active_contradictions()
        .into_iter()
        .map(|(a, b)| {
            let fa = h.fact(&a);
            let fb = h.fact(&b);
            let affected: Vec<_> = decisions
                .iter()
                .filter(|d| d.sources.contains(&a) || d.sources.contains(&b))
                .map(|d| d.id.clone())
                .collect();
            json!({
                "fact_a": a,
                "source_a": fa.map(|f| &f.source),
                "as_of_a": fa.and_then(|f| f.as_of.as_ref()),
                "fact_b": b,
                "source_b": fb.map(|f| &f.source),
                "as_of_b": fb.and_then(|f| f.as_of.as_ref()),
                "affected_decisions": affected,
            })
        })
        .collect::<Vec<_>>();

    let book = research::book(state)?;
    let stale_experiments: Vec<_> = book
        .jobs
        .iter()
        .filter(|j| j.status == crate::experiments::Status::Stale)
        .map(|j| {
            json!({
                "id": j.id,
                "decision_id": j.decision_id,
                "purpose": j.proposal.purpose,
                "reason": j.reason,
            })
        })
        .collect();

    let total_facts = h.facts().count();
    let withdrawn_facts = h.facts().filter(|f| f.withdrawn).count();
    // Precompute reverse adjacency and exact multi-hop transitive dependents
    // so deep diamond graphs recover exact blast radii in one audit call.
    let mut direct_children: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for d in &decisions {
        for parent in &d.depends_on {
            direct_children
                .entry(parent.clone())
                .or_default()
                .push(d.id.clone());
        }
    }
    let transitive_of = |root: &str| -> Vec<String> {
        let mut visited = std::collections::BTreeSet::new();
        let mut stack: Vec<String> = direct_children.get(root).cloned().unwrap_or_default();
        while let Some(cur) = stack.pop() {
            if visited.insert(cur.clone())
                && let Some(next) = direct_children.get(&cur)
            {
                stack.extend(next.iter().cloned());
            }
        }
        visited.into_iter().collect()
    };
    let mut committed_ids = Vec::new();
    let mut open_ids = Vec::new();
    let mut needs_review_ids = Vec::new();
    let decision_summaries: Vec<_> = decisions
        .iter()
        .map(|d| {
            match d.status {
                Status::Committed => committed_ids.push(d.id.clone()),
                Status::Open => open_ids.push(d.id.clone()),
                Status::NeedsReview => needs_review_ids.push(d.id.clone()),
            }
            let dependents = direct_children.get(&d.id).cloned().unwrap_or_default();
            let transitive_dependents = transitive_of(&d.id);
            json!({
                "id": d.id,
                "objective": d.objective,
                "status": d.status,
                "stale": d.stale,
                "commitment": d.commitment,
                "recommendation": d.recommendation,
                "priority": d.priority,
                "depends_on": d.depends_on,
                "dependents": dependents,
                "transitive_dependents": transitive_dependents,
                "sources": d.sources,
                "results": d.results.iter().map(|r| json!({
                    "id": r.id,
                    "label": r.label,
                    "status": r.evaluation.status,
                    "summary": r.evaluation.summary,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let active_facts: Vec<_> = h
        .facts()
        .filter(|f| !f.withdrawn)
        .map(|f| {
            json!({
                "id": f.id,
                "text": f.text,
                "kind": f.kind,
                "value": f.value,
                "upper": f.upper,
                "unit": f.unit,
                "quality": f.quality,
                "source": f.source,
                "as_of": f.as_of,
                "supersedes": f.supersedes,
                "conflicts_with": f.conflicts_with,
                "auxiliary": f.auxiliary,
            })
        })
        .collect();
    let recent_changes: Vec<_> = h
        .changes
        .iter()
        .rev()
        .take(10)
        .map(|c| {
            json!({
                "revision": c.revision,
                "kind": c.kind,
                "decision_id": c.decision_id,
                "summary": c.summary,
                "affected": c.affected,
                "facts": c.facts,
            })
        })
        .collect();

    let stale_open_ids: Vec<String> = decisions
        .iter()
        .filter(|d| d.status == Status::Open && d.stale)
        .map(|d| d.id.clone())
        .collect();
    Ok(json!({
        "version": h.version,
        "workspace_id": h.workspace_id,
        "revision": state.revision,
        "focus": h.focus,
        "counts": {
            "decisions": decisions.len(),
            "dependencies": dependency_count,
            "committed": committed,
            "needs_review": needs_review.len(),
            "stale": stale.len(),
            "stale_open": stale_open_ids.len(),
            "open": open,
            "facts": total_facts,
            "withdrawn": withdrawn_facts,
            "active_contradictions": contradictions.len(),
            "stale_experiments": stale_experiments.len(),
        },
        "decisions": decision_summaries,
        "buckets": {
            "committed": committed_ids,
            "open": open_ids,
            "needs_review": needs_review_ids,
            "stale_open": stale_open_ids,
        },
        "facts": active_facts,
        "needs_review": needs_review,
        "stale": stale,
        "contradictions": contradictions,
        "stale_experiments": stale_experiments,
        "recent_changes": recent_changes,
        "most_depended": leverage
            .into_iter()
            .map(|(down, id, objective)| json!({"id": id, "downstream_count": down, "objective": objective}))
            .collect::<Vec<_>>(),
    }))
}

fn model(text: &str) -> Result<Value> {
    if text.trim().is_empty() {
        return Err("Supply a nonempty message.".into());
    }
    let Some(patch) =
        auto_model::infer(text).or_else(|| crate::decision_provider::table_model(text))
    else {
        return Ok(
            json!({"matched":false,"saved":false,"reason":"No complete supported model. Keep the original brief and clarify missing constraints."}),
        );
    };
    let state = Session::new(seed_session_graph(None, "general", ""), "").project(
        "main",
        "decide",
        &patch,
        Intent::Advise,
    )?;
    let d = state
        .decisions
        .decision("main")
        .ok_or("Missing decision.")?;
    Ok(
        json!({"matched":true,"saved":false,"patch":patch,"checks":d.results,
        "comparison":d.comparison,"answer":state.decisions.answer("main",150)?}),
    )
}

fn check_revision(req: &Request, state: &Session) -> Result<u64> {
    let expected = req.revision.ok_or("revision is required for edits.")?;
    if expected != state.revision {
        return Err(StoreError::Stale {
            current_revision: state.revision,
        }
        .into());
    }
    expected
        .checked_add(1)
        .ok_or_else(|| "Revision overflow.".into())
}

fn open(req: &mut Request, store: &Store) -> Result<Session> {
    if let Some(state) = req.inline.take() {
        if state.decisions.workspace_id != "temporary"
            || !state.decisions.experiments.is_empty()
            || state.decisions.version != 1
            || req
                .workspace_id
                .as_deref()
                .is_some_and(|id| id != "temporary")
        {
            return Err("Only temporary state is accepted inline.".into());
        }
        return Ok(state);
    }
    Ok(store.read(req.workspace_id.as_deref().ok_or("Missing workspace_id.")?)?)
}

fn replay(store: &Store, req: &Request, body: &Value, fresh: bool) -> Result<Option<Session>> {
    let id = if fresh {
        Store::id_for(&req.operation_id)?
    } else {
        req.workspace_id.clone().ok_or("Missing workspace_id.")?
    };
    match store.replay(&id, &req.operation_id, body) {
        Ok(None) if fresh => Err(StoreError::TokenConflict.into()),
        Err(StoreError::NotFound) if fresh => Ok(None),
        r => Ok(r?),
    }
}

fn save(
    store: &Store,
    req: &Request,
    body: &Value,
    mut state: Session,
    temporary: bool,
    fresh: bool,
) -> Result<Saved> {
    cancel_turn::before_save()?;
    if temporary {
        state.decisions.workspace_id = "temporary".into();
        state.revision = state.revision.checked_add(1).ok_or("Revision overflow.")?;
        return Ok(Saved {
            state,
            replayed: false,
        });
    }
    if fresh {
        return Ok(store.create(state, &req.operation_id, body)?);
    }
    let id = state.decisions.workspace_id.clone();
    Ok(store.save(&id, state.revision, state, &req.operation_id, body)?)
}

/// A preview is a proposal, never authority. Revalidate the patch in its
/// original workspace against the same revision on adoption.
#[derive(serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    workspace_id: String,
    base_revision: u64,
    decision_id: String,
    patch: Patch,
    intent: Intent,
}

// Reject mixed requests before opening a workspace, calling a provider or
// scheduling work. A read returning success must not silently drop an edit.
fn validate_action(req: &Request) -> Result<()> {
    let op = req.action.as_str();
    if (op == "board") != req.board.is_some()
        || (req.settings.is_some() && op != "settings")
        || (req.policy.is_some() && op != "policy")
        || (req.experiment.is_some() && op != "experiment")
        || (req.observation.is_some() && op != "import_result")
        || (!req.operations.is_empty() && op != "batch")
        || (op == "batch" && req.operations.is_empty())
        || (!req.files.is_empty() && op != "investigate")
        || (req.inspect.is_some() && op != "inspect")
        || (req.job_id.is_some() && !matches!(op, "approve" | "cancel" | "import_result"))
        || (req.legacy.is_some() && op != "import")
        || (!req.notes.is_empty() && op != "bulk")
        || (req.preview.is_some() && !matches!(op, "adopt" | "discard"))
        || ((req.lines.is_some()
            || req.table.is_some()
            || req.models_disc.is_some()
            || req.tail_bounds.is_some()
            || req.schedule.is_some()
            || req.schedules.is_some()
            || req.scout.is_some()
            || req.soka_align.is_some()
            || req.dsm.is_some()
            || req.dynamics.is_some()
            || req.outranking.is_some())
            && op != "compare")
        || ((req.solver.is_some()
            || req.input.is_some()
            || req.evidence_id.is_some()
            || req.gates_advice)
            && op != "verify")
        || (req.graph.is_some() && !matches!(op, "create" | "decide" | "compare"))
        || ((req.worker_id.is_some() || req.spike_id.is_some() || !req.findings.is_empty())
            && op != "ingest_results")
        || (req.target.is_some() && op != "compile")
        || (req.patch.is_some()
            && !matches!(
                op,
                "create" | "decide" | "correct" | "withdraw" | "prioritize" | "commit" | "preview"
            ))
        || (!req.text.is_empty() && !matches!(op, "create" | "decide" | "model"))
        || (!req.owners.is_empty() && req.reasoning.is_none())
    {
        return Err("Send only the inputs for one decision action at a time.".into());
    }
    Ok(())
}

pub(crate) fn dispatch(mut body: Value) -> Result<Value> {
    crate::decision_norm::compile_shorthand_checks(&mut body)?;
    verify::canonicalize(&mut body)?;
    // Projection is a transport preference, never part of a mutation. A
    // caller can recover a lost response via another client or format.
    let format = body
        .as_object_mut()
        .and_then(|v| v.remove("response_format"));
    match format {
        None => execute(body, false),
        Some(v) if v == "full" => execute(body, false),
        Some(v) if v == "turn" => execute(body, true).map(protocol::turn),
        _ => Err("Choose turn or full for response_format.".into()),
    }
}

#[test]
fn malformed_models_get_specific_repairs_without_coercion() {
    let fact = json!({"kind":"hard_bound","value":10});
    for input in [
        json!({"action":"compare","facts":[fact]}),
        json!({"action":"decide","patch":{"facts":[fact]}}),
    ] {
        let e = dispatch(input).unwrap_err();
        assert!(e.0["error"].as_str().unwrap().contains("in quality"));
    }
    let menu = json!({"banned":["raw32"]});
    let e = dispatch(json!({"action":"decide","patch":{"menu":menu}})).unwrap_err();
    assert!(
        e.0["error"]
            .as_str()
            .unwrap()
            .contains("/patch/menu/banned/0")
    );
}

fn execute(body: Value, turn_mode: bool) -> Result<Value> {
    if body["action"] == "ingest_results" {
        ingest::guard(&body)?;
    }
    let mut req: Request = serde_json::from_value(body.clone()).map_err(|err| {
        // Give the caller a repair it can apply without dropping the checks.
        // Never guess provenance or silently reinterpret an exclusion.
        for prefix in ["", "/patch"] {
            if let Some(facts) = body.pointer(&format!("{prefix}/facts")).and_then(Value::as_array) {
                for (i, fact) in facts.iter().enumerate() {
                    if matches!(fact["kind"].as_str(), Some("hard_bound" | "exact" | "estimate" | "point" | "sample")) {
                        return Error::from(format!(
                            "{prefix}/facts/{i}/kind describes provenance. Put {} in quality. Choose kind supplied, observed, assumption, unresolved or derived. Keep the original evidence and checks.",
                            fact["kind"]
                        ));
                    }
                }
            }
            if let Some(banned) = body.pointer(&format!("{prefix}/menu/banned")).and_then(Value::as_array)
                && let Some(i) = banned.iter().position(Value::is_string)
            {
                return Error::from(format!(
                    "{prefix}/menu/banned/{i} must be a pair of incompatible option IDs. For a single inadmissible option, omit it from its group and explain the exclusion. Preserve all independent checks."
                ));
            }
        }
        Error::from(err)
    })?;
    if req.version.is_some_and(|v| v != 1) {
        return Err(StoreError::UnsupportedVersion.into());
    }
    validate_action(&req)?;
    if req.action == "model" {
        if body.as_object().is_some_and(|map| {
            map.keys()
                .any(|k| !matches!(k.as_str(), "version" | "action" | "text"))
        }) {
            return Err("Model takes only the original text. It never writes a workspace.".into());
        }
        return model(&req.text);
    }
    if req.action == "compare" {
        return compare(req);
    }
    if req.reasoning.is_some()
        || req.menu.is_some()
        || req.analyze
        || !req.batch.is_empty()
        || req.lines.is_some()
        || req.table.is_some()
        || req.models_disc.is_some()
        || req.tail_bounds.is_some()
        || req.schedule.is_some()
        || req.schedules.is_some()
        || req.scout.is_some()
        || req.soka_align.is_some()
        || req.dsm.is_some()
        || req.dynamics.is_some()
        || req.outranking.is_some()
        || req.joint.is_some()
        || req.rule.is_some()
        || !req.owners.is_empty()
        || (!req.facts.is_empty() && req.action != "ingest_results")
    {
        return Err("Use compare for a one-off model. Put saved changes inside patch.".into());
    }
    if req.max_words.is_some_and(|w| w == 0) {
        return Err("max_words must be at least 1.".into());
    }
    if req.max_words.is_none() {
        req.max_words = requested_length(&req.text)
    }
    let store = Store::local()?;
    if req.action == "list" {
        return Ok(json!({"workspaces":store.list()?}));
    }
    let fresh = req.workspace_id.is_none() && req.inline.is_none();
    let mut temporary = req.inline.is_some() || (fresh && req.temporary);
    if req.temporary && !temporary {
        return Err("Private workspaces cannot be submitted as temporary.".into());
    }
    let limit = req.max_words;
    if matches!(
        req.action.as_str(),
        "get" | "discard" | "compile" | "inspect" | "investigate" | "audit" | "diagnose" | "canvas"
    ) {
        let state = open(&mut req, &store)?;
        if req.revision.is_some() {
            check_revision(&req, &state)?;
        }
        if req.action == "audit" {
            return audit(&state);
        }
        if req.action == "diagnose" {
            return diagnose(&state);
        }
        if req.action == "investigate" {
            let focus = req.decision_id.as_deref().unwrap_or(&state.decisions.focus);
            let d = state.decisions.decision(focus).ok_or("Unknown decision.")?;
            return lookup::search(
                &state,
                d,
                investigate::analyze(&state.decisions, d),
                &req.files,
            );
        }
        if req.action == "inspect" {
            return research::inspect(&state, req.inspect.ok_or("Supply inspect details.")?);
        }
        if req.action == "canvas" {
            if temporary {
                return Err("Save the decision before expanding the canvas.".into());
            }
            return canvas::view(&state, req.decision_id.as_deref(), false);
        }
        if req.action == "compile" {
            return handoff::compile(&state, &req);
        }
        return view_inner(&state, req.decision_id.as_deref(), temporary, false, limit, turn_mode);
    }
    if req.action == "batch" {
        return execute_batch(&store, &mut req, &body, temporary, fresh);
    }
    // Solvers run before the save, outside the file lock.
    let mut verified = (req.action == "verify")
        .then(|| verify::solve(req.solver.as_deref(), req.input.as_ref()))
        .transpose()?;
    if req.action != "preview" {
        Store::id_for(&req.operation_id)?;
        if !temporary && let Some(state) = replay(&store, &req, &body, fresh)? {
            // A matching receipt is still valid after undo archives its
            // original decision. Respond using the live focus in that case.
            let requested = req
                .decision_id
                .as_deref()
                .filter(|id| state.decisions.decision(id).is_some());
            if req.action == "board" {
                return canvas::view(&state, requested, true);
            }
            if req.job_id.is_some() {
                return research::job_view(&state, &req, true);
            }
            let mut out = view_inner(&state, requested, false, true, limit, turn_mode)?;
            if let Some(mut v) = verified.take() {
                let id = requested.unwrap_or(&state.decisions.focus);
                v.recall(&state.decisions, id, req.evidence_id.as_deref());
                v.attach(&mut out);
            }
            return Ok(out);
        }
    }
    if req.action == "import" {
        if !fresh || temporary || req.revision.unwrap_or_default() != 0 {
            return Err(
                "Import opens a new private workspace. Omit workspace_id and revision.".into(),
            );
        }
        let imported = portable::import(
            req.legacy
                .take()
                .ok_or("Supply a graph, session or portable document in legacy.")?,
        )?;
        let saved = store.create(imported, &req.operation_id, &body)?;
        return view(&saved.state, None, false, saved.replayed, limit);
    }
    let state = if fresh {
        if req.revision.unwrap_or_default() != 0
            || !matches!(req.action.as_str(), "create" | "decide" | "bulk")
        {
            return Err("Start with decide or supply a workspace_id.".into());
        }
        if let Some(model) = &req.graph {
            portable::validate_graph(model)?;
        }
        let graph = req
            .graph
            .take()
            .unwrap_or_else(|| seed_session_graph(None, "general", ""));
        Session::new(graph, "")
    } else {
        if req.graph.is_some() || req.action == "create" {
            return Err("Use a new workspace for creation or graph import.".into());
        }
        let state = open(&mut req, &store)?;
        // A worker's callback checks its own revision, because an unrelated
        // save since its brief does not make the findings stale.
        if req.action != "ingest_results" {
            check_revision(&req, &state)?;
        }
        state
    };
    let id = req
        .decision_id
        .as_deref()
        .unwrap_or(if fresh {
            "main"
        } else {
            &state.decisions.focus
        })
        .to_string();
    validate_id(&id)?;
    if req.action == "ingest_results" {
        return ingest::execute(&store, &mut req, &body, state, &id, temporary, turn_mode);
    }
    if let Some(question) = turn::route(&mut req, &state, &id) {
        let mut reply = view(&state, Some(&id), temporary, false, limit)?;
        reply["answer"] = json!(question);
        reply["clarification"] = json!(question);
        return Ok(reply);
    }
    if matches!(
        req.action.as_str(),
        "settings" | "policy" | "experiment" | "approve" | "cancel" | "import_result"
    ) {
        if temporary {
            return Err("Only private, saved workspaces can run experiments.".into());
        }
        return research::execute(&store, &mut req, &body, state, &id);
    }
    if let Some(board) = req.board.take() {
        if temporary || req.patch.is_some() || !req.text.is_empty() || !req.notes.is_empty() {
            return Err("Submit one saved canvas at a time.".into());
        }
        let mut next = canvas::apply(&state, &id, board)?;
        research::invalidate(&mut next)?;
        let saved = save(&store, &req, &body, next, false, false)?;
        return canvas::view(&saved.state, Some(&id), saved.replayed);
    }
    if req.action == "bulk" {
        if req.notes.is_empty() || req.notes.iter().any(|s| s.trim().is_empty()) {
            return Err("Supply one or more nonempty notes.".into());
        }
        let mut notes = Vec::new();
        let mut serial = 1;
        for note in &req.notes {
            while state
                .decisions
                .evidence
                .contains_key(&format!("note-{serial}"))
            {
                serial += 1;
            }
            notes.push(Fact {
                id: format!("note-{serial}"),
                text: note.clone(),
                quote: note.clone(),
                source: "Imported note".into(),
                ..Default::default()
            });
            serial += 1;
        }
        req.patch = Some(Patch {
            facts: notes,
            objective: fresh.then(|| req.notes[0].chars().take(180).collect()),
            ..Default::default()
        });
        req.action = "decide".into();
    } else if !req.notes.is_empty() {
        return Err("Import notes explicitly with bulk.".into());
    }
    if fresh
        && req.action == "decide"
        && req.patch.is_none()
        && req.intent == Intent::Advise
        && matches!(
            req.provider.as_deref(),
            None | Some("codex" | "claude" | "pi" | "mock")
        )
    {
        req.patch = auto_model::infer(&req.text);
    }
    let mut experiment = None;
    let mut patch = match req.action.as_str() {
        "adopt" => {
            let preview = req.preview.take().ok_or("Supply the original preview.")?;
            if preview.workspace_id != state.decisions.workspace_id
                || preview.decision_id != id
                || preview.base_revision != state.revision
            {
                return Err(StoreError::Stale {
                    current_revision: state.revision,
                }
                .into());
            }
            if req.patch.is_some() {
                return Err("Adopt the preview without a second patch.".into());
            }
            req.intent = preview.intent;
            preview.patch
        }
        "focus" | "undo" => {
            if req.patch.is_some() {
                return Err("This operation does not accept a patch.".into());
            }
            Patch::default()
        }
        "create" => req.patch.take().unwrap_or_default(),
        "decide" if req.patch.is_none() => {
            let provider = req.provider.as_deref().unwrap_or("codex");
            let d = state.decisions.decision(&id);
            let facts = state
                .decisions
                .facts()
                .filter(|f| provider == "mock" || d.is_some_and(|v| v.sources.contains(&f.id)))
                .collect::<Vec<_>>();
            let settings = turn_settings(&state, temporary || fresh)?;
            let enabled = settings.enabled;
            let context = json!({"decision":d,"facts":facts,"temporary":temporary,
                "experiments_enabled":enabled,"project_root":settings.root});
            cancel_turn::begin(&req.operation_id)?;
            let proposed = crate::decision_provider::propose(
                provider,
                req.model.as_deref(),
                &req.text,
                req.intent,
                &context,
                limit.unwrap_or(if fresh { 150 } else { 220 }),
            )?;
            if let Some(q) = proposed.clarification {
                let mut reply = if fresh {
                    json!({})
                } else {
                    view(&state, Some(&id), temporary, false, limit)?
                };
                reply["clarification"] = json!(q);
                reply["answer"] = json!(q);
                return Ok(reply);
            }
            let mut patch = proposed.patch.ok_or("Missing decision proposal.")?;
            if proposed.preview {
                if fresh {
                    temporary = true
                } else {
                    req.action = "preview".into()
                }
            } else if enabled {
                experiment = proposed.experiment
            }
            // Keep checks and settled owner policies across partial provider replies.
            if let Some(current) = d {
                merge_proposal(&mut patch, current);
            }
            // A second linked question can have its own automatically
            // preserved brief without overwriting a different decision's.
            let mut source_number = 1;
            let mut reserved = patch
                .facts
                .iter()
                .map(|f| f.id.clone())
                .collect::<std::collections::BTreeSet<_>>();
            for fact in &mut patch.facts {
                if fact.source == "Owner brief" && state.decisions.evidence.contains_key(&fact.id) {
                    loop {
                        let proposed = format!("brief-{source_number}");
                        source_number += 1;
                        if !state.decisions.evidence.contains_key(&proposed)
                            && reserved.insert(proposed.clone())
                        {
                            fact.id = proposed;
                            break;
                        }
                    }
                }
                if state.decisions.evidence.contains_key(&fact.id)
                    && !d.is_some_and(|decision| decision.sources.contains(&fact.id))
                {
                    return Err(format!("Evidence ID '{}' is in use on another decision. Link it first or choose another ID.",fact.id).into());
                }
            }
            patch
        }
        "decide" | "correct" | "withdraw" | "prioritize" | "commit" | "preview" => {
            req.patch.take().ok_or("Supply a patch.")?
        }
        "verify" => {
            let d = state
                .decisions
                .decision(&id)
                .ok_or("Unknown decision. Record it with decide before verifying it.")?;
            req.intent = d.intent;
            verified.as_mut().ok_or("Missing solver result.")?.patch(
                &state.decisions,
                d,
                req.evidence_id.as_deref(),
                req.gates_advice,
            )?
        }
        _ => return Err("Unknown decision action.".into()),
    };
    let new = state.decisions.decision(&id).is_none();
    if new && patch.objective.is_none() && !req.text.trim().is_empty() {
        patch.objective = Some(req.text.trim().chars().take(320).collect());
    }
    if req.action == "adopt" {
        for f in &mut patch.facts {
            if f.source == "Owner proposal" {
                f.source = "Adopted scenario input".into();
            }
        }
    }
    let mut next = state.project(&id, project_as(&req.action), &patch, req.intent)?;
    if fresh {
        next.goal = next
            .decisions
            .decision(&id)
            .ok_or("Missing decision.")?
            .objective
            .clone();
        if next.graph.vision_statement.is_empty() {
            next.graph.vision_statement = next.goal.clone();
        }
    }
    let impact = (!fresh).then(|| impact_summary(&state.decisions, &next.decisions));
    if req.action == "preview" {
        let mut out = view_inner(&next, None, false, false, limit, turn_mode)?;
        out["answer"] = json!(next.decisions.preview_answer(
            &state.decisions,
            &id,
            limit.unwrap_or(220)
        )?);
        if let Some(summary) = impact {
            out["impact"] = summary;
        }
        out["preview"] = json!(Preview {
            workspace_id: state.decisions.workspace_id.clone(),
            base_revision: state.revision,
            decision_id: id,
            patch,
            intent: req.intent
        });
        if temporary {
            out["inline"] = json!(state)
        }
        return Ok(out);
    }
    research::invalidate(&mut next)?;
    let claim = if let Some(spec) = experiment {
        research::schedule(&mut next, &id, spec, &req.operation_id)?
    } else {
        None
    };
    let saved = save(&store, &req, &body, next, temporary, fresh)?;
    if !saved.replayed
        && let Some(claim) = claim
    {
        let finished = research::publish(&store, &saved.state.decisions.workspace_id, claim)?;
        return view_inner(&finished, Some(&id), false, false, limit, turn_mode);
    }
    let mut out = view_inner(&saved.state, None, temporary, saved.replayed, limit, turn_mode)?;
    if !saved.replayed
        && let Some(summary) = impact
    {
        out["impact"] = summary;
    }
    if let Some(v) = verified {
        v.attach(&mut out);
    }
    Ok(out)
}

/// Verifications and worker findings are saved as ordinary revisions. Undo,
/// portable replay and older readers need no extra change kind.
fn project_as(action: &str) -> &str {
    match action {
        "verify" => "decide",
        // Worker findings are facts alone, which is all `correct` accepts.
        "ingest_results" => "correct",
        _ => action,
    }
}

fn requested_length(text: &str) -> Option<usize> {
    let mut previous = None;
    for w in text.split_whitespace() {
        let token = w
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_ascii_lowercase();
        if token == "words" && previous.is_some() {
            return previous;
        }
        previous = token
            .parse::<usize>()
            .ok()
            .filter(|x| (1..=10000).contains(x));
    }
    None
}

fn merge_proposal(patch: &mut Patch, current: &Decision) {
    if let Some(proposed) = &mut patch.checks {
        for check in &current.checks {
            if !proposed.iter().any(|c| c.id == check.id) {
                proposed.push(check.clone())
            }
        }
    }
    if let Some(proposed) = &mut patch.owners {
        for owner in &current.owners {
            if let Some(o) = proposed.iter_mut().find(|o| o.id == owner.id) {
                if owner.status == prospector_core::reasoning::OwnerStatus::Settled {
                    *o = owner.clone()
                }
            } else {
                proposed.push(owner.clone())
            }
        }
    }
}

fn execute_batch(
    store: &Store,
    req: &mut Request,
    body: &Value,
    temporary: bool,
    fresh: bool,
) -> Result<Value> {
    if !temporary {
        Store::id_for(&req.operation_id)?;
        if let Some(replayed) = replay(store, req, body, fresh)? {
            return Ok(json!({
                "workspace_id": replayed.decisions.workspace_id,
                "revision": replayed.revision,
                "replayed": true,
                "steps": [],
                "audit": audit(&replayed)?,
            }));
        }
    }
    let initial = if fresh {
        let graph = req
            .graph
            .take()
            .unwrap_or_else(|| seed_session_graph(None, "general", ""));
        Session::new(graph, "")
    } else {
        let s = open(req, store)?;
        if req.revision.is_some() {
            check_revision(req, &s)?;
        }
        s
    };
    let large_batch = req.operations.len() > 24;
    let base_rev = initial.revision;
    let ws_id = initial.decisions.workspace_id.clone();
    // Worker callbacks are checked against the workspace before this batch.
    let ingest_base = req
        .operations
        .iter()
        .any(|op| op["action"] == "ingest_results")
        .then(|| initial.clone());
    let mut working = initial;
    let mut wrote = false;
    let mut steps = Vec::with_capacity(req.operations.len());
    let mut verified_ids = std::collections::BTreeSet::new();
    let mut reported_ids = std::collections::BTreeSet::new();

    for (idx, raw_op) in req.operations.iter().enumerate() {
        if raw_op["action"] == "ingest_results" {
            ingest::guard(raw_op).map_err(|mut e| {
                let msg = e.0["error"].as_str().unwrap_or_default();
                e.0["error"] = json!(format!("Batch failed at step {idx} (ingest_results): {msg}"));
                e
            })?;
        }
        let mut op: Request = serde_json::from_value(raw_op.clone()).map_err(|err| {
            Error::from(format!(
                "Batch failed at step {idx}: {err}. Zero changes were persisted."
            ))
        })?;
        if op.action == "batch" {
            return Err(format!(
                "Batch failed at step {idx}: nested batch is not allowed. Zero changes were persisted."
            )
            .into());
        }
        let op_action = op.action.clone();
        let dec_id = op
            .decision_id
            .clone()
            .unwrap_or_else(|| working.decisions.focus.clone());
        let fail = |e: Error| -> Error {
            let msg = e
                .0
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| e.0.to_string());
            Error::from(format!(
                "Batch failed at step {idx} ({op_action} {dec_id}): {msg}. Zero changes were persisted."
            ))
        };
        validate_action(&op).map_err(&fail)?;

        match op_action.as_str() {
            "audit" => {
                let a = audit(&working).map_err(&fail)?;
                steps.push(json!({
                    "step": idx,
                    "action": "audit",
                    "revision": working.revision,
                    "counts": a["counts"],
                }));
            }
            "diagnose" => {
                let d = diagnose(&working).map_err(&fail)?;
                steps.push(json!({
                    "step": idx,
                    "action": "diagnose",
                    "revision": working.revision,
                    "feasible": d["feasible"],
                    "diagnostics": d["diagnostics"],
                }));
            }
            "get" => {
                let d = working
                    .decisions
                    .decision(&dec_id)
                    .ok_or_else(|| fail("Unknown decision.".into()))?;
                steps.push(json!({
                    "step": idx,
                    "action": "get",
                    "decision_id": dec_id,
                    "revision": working.revision,
                    "status": d.status,
                    "stale": d.stale,
                    "results": d.results.iter().map(|r| json!({"id": r.id, "status": r.evaluation.status, "summary": r.evaluation.summary})).collect::<Vec<_>>(),
                }));
            }
            "investigate" => {
                let d = working
                    .decisions
                    .decision(&dec_id)
                    .ok_or_else(|| fail("Unknown decision.".into()))?;
                let res = lookup::search(
                    &working,
                    d,
                    investigate::analyze(&working.decisions, d),
                    &op.files,
                )
                .map_err(&fail)?;
                steps.push(json!({
                    "step": idx,
                    "action": "investigate",
                    "decision_id": dec_id,
                    "revision": working.revision,
                    "stop": res["stop"],
                    "stop_reason": res["stop_reason"],
                    "investigation": res["investigation"],
                }));
            }
            "preview" => {
                let patch = op
                    .patch
                    .take()
                    .ok_or_else(|| fail("Supply a patch.".into()))?;
                let next = working
                    .project(&dec_id, "preview", &patch, op.intent)
                    .map_err(|e| fail(e.into()))?;
                let impact = impact_summary(&working.decisions, &next.decisions);
                let answer = next
                    .decisions
                    .preview_answer(&working.decisions, &dec_id, op.max_words.unwrap_or(220))
                    .map_err(|e| fail(e.into()))?;
                let d = next
                    .decisions
                    .decision(&dec_id)
                    .ok_or_else(|| fail("Missing decision.".into()))?;
                let preview = Preview {
                    workspace_id: working.decisions.workspace_id.clone(),
                    base_revision: working.revision,
                    decision_id: dec_id.clone(),
                    patch,
                    intent: op.intent,
                };
                steps.push(json!({
                    "step": idx,
                    "action": "preview",
                    "decision_id": dec_id,
                    "revision": working.revision,
                    "status": d.status,
                    "stale": d.stale,
                    "results": d.results.iter().map(|r| json!({"id": r.id, "status": r.evaluation.status, "summary": r.evaluation.summary})).collect::<Vec<_>>(),
                    "impact": impact,
                    "preview": preview,
                    "answer": answer,
                }));
            }
            "decide" | "create" | "correct" | "withdraw" | "commit" | "prioritize" | "adopt"
            | "undo" | "focus" | "verify" | "ingest_results" => {
                let mut verified = None;
                let mut ingested = None;
                let mut patch = match op_action.as_str() {
                    "adopt" => {
                        let preview = op
                            .preview
                            .take()
                            .ok_or_else(|| fail("Supply the original preview.".into()))?;
                        if preview.decision_id != dec_id || preview.base_revision != working.revision
                        {
                            return Err(fail(
                                StoreError::Stale {
                                    current_revision: working.revision,
                                }
                                .into(),
                            ));
                        }
                        if op.patch.is_some() {
                            return Err(fail("Adopt the preview without a second patch.".into()));
                        }
                        op.intent = preview.intent;
                        let mut p = preview.patch;
                        for f in &mut p.facts {
                            if f.source == "Owner proposal" {
                                f.source = "Adopted scenario input".into();
                            }
                        }
                        p
                    }
                    "focus" | "undo" => {
                        if op.patch.is_some() {
                            return Err(fail("This operation does not accept a patch.".into()));
                        }
                        Patch::default()
                    }
                    "create" => op.patch.take().unwrap_or_default(),
                    "verify" => {
                        let mut v = verify::solve(op.solver.as_deref(), op.input.as_ref())
                            .map_err(&fail)?;
                        let d = working.decisions.decision(&dec_id).ok_or_else(|| {
                            fail("Unknown decision. Record it with decide before verifying it".into())
                        })?;
                        op.intent = d.intent;
                        let patch = v
                            .patch(
                                &working.decisions,
                                d,
                                op.evidence_id.as_deref(),
                                op.gates_advice,
                            )
                            .map_err(&fail)?;
                        let fact_id = v.fact_id().unwrap_or_default().to_owned();
                        if !verified_ids.insert(fact_id.clone()) {
                            return Err(fail(
                                format!("An earlier step already recorded '{fact_id}'. Give each verification its own evidence_id")
                                    .into(),
                            ));
                        }
                        verified = Some(v);
                        patch
                    }
                    "ingest_results" => {
                        let base = ingest_base.as_ref().unwrap_or(&working);
                        let (patch, found) =
                            ingest::batch_step(&mut op, base, &working, &dec_id, &mut reported_ids)
                                .map_err(&fail)?;
                        ingested = Some(found);
                        patch
                    }
                    _ => op
                        .patch
                        .take()
                        .ok_or_else(|| fail("Supply a patch.".into()))?,
                };
                let had_decisions = !working.decisions.decisions.is_empty();
                let is_new = working.decisions.decision(&dec_id).is_none();
                if is_new && patch.objective.is_none() && !op.text.trim().is_empty() {
                    patch.objective = Some(op.text.trim().chars().take(320).collect());
                }
                working
                    .project_in_place(&dec_id, project_as(&op_action), &patch, op.intent)
                    .map_err(|e| fail(e.into()))?;
                if working.goal.is_empty()
                    && let Some(d) = working.decisions.decision(&dec_id)
                {
                    working.goal = d.objective.clone();
                    if working.graph.vision_statement.is_empty() {
                        working.graph.vision_statement = working.goal.clone();
                    }
                }
                research::invalidate(&mut working).map_err(&fail)?;
                working.revision = working
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| fail("Revision overflow.".into()))?;
                let impact = (had_decisions && !large_batch)
                    .then(|| impact_at_revision(&working.decisions, working.revision));
                let focus_id = working.decisions.focus.clone();
                let d = working
                    .decisions
                    .decision(&focus_id)
                    .ok_or_else(|| fail("Missing decision.".into()))?;
                let answer = if large_batch {
                    None
                } else {
                    Some(
                        working
                            .decisions
                            .answer(&focus_id, op.max_words.unwrap_or(220))
                            .map_err(|e| fail(e.into()))?,
                    )
                };
                let mut step = json!({
                    "step": idx,
                    "action": op_action,
                    "decision_id": focus_id,
                    "revision": working.revision,
                    "status": d.status,
                    "stale": d.stale,
                    "results": d.results.iter().map(|r| json!({"id": r.id, "status": r.evaluation.status, "summary": r.evaluation.summary})).collect::<Vec<_>>(),
                    "impact": impact,
                    "answer": answer,
                });
                if let Some(v) = verified {
                    v.attach(&mut step);
                }
                if let Some(found) = ingested {
                    found.attach(&working.decisions, &mut step);
                }
                steps.push(step);
                wrote = true;
            }
            _ => {
                return Err(fail(
                    format!("Action '{op_action}' is not supported inside batch.").into(),
                ));
            }
        }
    }

    if !wrote {
        return Ok(json!({
            "workspace_id": working.decisions.workspace_id,
            "revision": working.revision,
            "replayed": false,
            "steps": steps,
            "audit": audit(&working)?,
        }));
    }
    if temporary {
        working.decisions.workspace_id = "temporary".into();
        let a = audit(&working)?;
        return Ok(json!({
            "workspace_id": "temporary",
            "revision": working.revision,
            "replayed": false,
            "steps": steps,
            "audit": a,
            "inline": working,
        }));
    }
    let saved = if fresh {
        store.create(working, &req.operation_id, body)?
    } else {
        store.save_batch(&ws_id, base_rev, working, &req.operation_id, body)?
    };
    Ok(json!({
        "workspace_id": saved.state.decisions.workspace_id,
        "revision": saved.state.revision,
        "replayed": saved.replayed,
        "steps": steps,
        "audit": audit(&saved.state)?,
    }))
}

/// The saved permissions for a provider turn. Inline or new state comes from
/// the caller, so any settings it carries grant no project access.
fn turn_settings(state: &Session, unsaved: bool) -> Result<crate::experiments::Settings> {
    if unsaved {
        return Ok(Default::default());
    }
    Ok(research::book(state)?.settings)
}

#[test]
fn only_a_saved_workspace_can_authorize_a_project_root() {
    let mut state = Session::new(seed_session_graph(None, "general", ""), "");
    assert_eq!(turn_settings(&state, false).unwrap().root, None);
    let mut book = research::book(&state).unwrap();
    let settings = crate::experiments::Settings {
        root: Some("/project".into()),
        ..Default::default()
    };
    book.configure(settings, 1).unwrap();
    state.decisions.experiments = book.encode().unwrap();
    let saved = turn_settings(&state, false).unwrap();
    assert_eq!(saved.root.as_deref(), Some("/project"));
    assert_eq!(turn_settings(&state, true).unwrap().root, None);
}

fn compare(mut req: Request) -> Result<Value> {
    if let Some(lines) = req.lines.take() {
        let parsed = prospector_core::expr_parse::parse_numeric_lines(&lines)?;
        let mut results = Vec::with_capacity(parsed.len());
        for (raw, res) in parsed {
            match res {
                Err(msg) => {
                    results.push(json!({
                        "line": raw,
                        "status": "unchecked",
                        "repair": msg,
                    }));
                }
                Ok(item) => {
                    let mut history = prospector_core::decisions::History::default();
                    for mut fact in item.facts {
                        fact.revision = 0;
                        history.evidence.insert(fact.id.clone(), vec![fact]);
                    }
                    let eval = history.evaluate(&Check {
                        id: "preview".into(),
                        label: item.label.clone().unwrap_or_else(|| "Comparison".into()),
                        rule: item.rule,
                    });
                    let mut entry = json!({
                        "line": item.line,
                        "status": eval.evaluation.status,
                        "summary": eval.evaluation.summary,
                    });
                    if let Some(lbl) = item.label {
                        entry["label"] = json!(lbl);
                    }
                    if let Some(obj) = entry.as_object_mut() {
                        for (k, v) in eval.evaluation.detail {
                            obj.insert(k, json!(v));
                        }
                    }
                    results.push(entry);
                }
            }
        }
        return Ok(json!({
            "scope": "Arithmetic for proposed numbers only. Verify units, sources, rounding and omitted cases separately. Repair unchecked lines once.",
            "results": results,
        }));
    }
    if let Some(table) = req.table.take() {
        let out = menu::analyze_table(&table)?;
        return Ok(json!({ "result": out }));
    }
    if let Some(md) = req.models_disc.take() {
        let out = prospector_core::models_disc::discriminate_models(&md)?;
        return Ok(json!({ "result": out }));
    }
    if let Some(tb) = req.tail_bounds.take() {
        let out = prospector_core::tail_bounds::analyze_tail_bounds(&tb)?;
        return Ok(json!({ "result": out }));
    }
    if let Some(links) = req.schedule.take() {
        let out = prospector_core::solvers::stnu::check_dynamic_controllability(&links)?;
        return Ok(json!({ "result": out }));
    }
    if let Some(cands) = req.schedules.take() {
        let out = prospector_core::solvers::stnu::check_schedule_candidates(&cands)?;
        return Ok(json!({ "result": { "candidates": out } }));
    }
    if let Some(scout_args) = req.scout.take() {
        let out = crate::mcp::run_scout_search(&scout_args)?;
        return Ok(json!({ "result": out }));
    }
    if let Some(dsm) = req.dsm.take() {
        let out = dsm.analyze();
        return Ok(json!({ "result": out }));
    }
    if let Some(dyn_req) = req.dynamics.take() {
        let out = prospector_core::dynamics::analyze_dynamics(&dyn_req)?;
        return Ok(json!({ "result": out }));
    }
    if let Some(out_req) = req.outranking.take() {
        let out = prospector_core::outranking::analyze_outranking_matrix(&out_req)?;
        return Ok(json!({ "result": out }));
    }
    if let Some(soka_args) = req.soka_align.take() {
        #[derive(Deserialize)]
        struct SokaInput {
            self_ranking: Vec<String>,
            peer_rankings: Vec<Vec<String>>,
        }
        let parsed: SokaInput = serde_json::from_value(soka_args)?;
        let out = prospector_core::team_diff::soka_alignment(
            &parsed.self_ranking,
            &parsed.peer_rankings,
        )?;
        return Ok(json!({ "result": out }));
    }
    if !req.batch.is_empty() {
        if req.joint.is_some()
            || req.reasoning.is_some()
            || req.menu.is_some()
            || req.rule.is_some()
            || req.analyze
            || !req.facts.is_empty()
            || req.graph.is_some()
        {
            return Err("Send batch rules alone in compare.".into());
        }
        let state = if req.workspace_id.is_some() || req.inline.is_some() {
            let state = open(&mut req, &Store::local()?)?;
            if req.revision.is_some() {
                check_revision(&req, &state)?;
            }
            Some(state)
        } else {
            None
        };
        let base_history = state
            .as_ref()
            .map(|s| s.decisions.clone())
            .unwrap_or_default();
        let mut results = Vec::with_capacity(req.batch.len());
        for item in req.batch {
            let mut history = base_history.clone();
            let mut ids = std::collections::BTreeSet::new();
            let mut bad = None;
            for mut fact in item.facts {
                if !ids.insert(fact.id.clone()) || fact.id.is_empty() {
                    bad = Some("Supply one value per named fact.".to_owned());
                    break;
                }
                fact.revision = 0;
                history.evidence.insert(fact.id.clone(), vec![fact]);
            }
            if let Some(err) = bad {
                results.push(json!({"error": err}));
            } else {
                results.push(json!(history.evaluate(&Check {
                    id: "preview".into(),
                    label: "Comparison".into(),
                    rule: item.rule,
                })));
            }
        }
        let mut reply = json!({"results": results});
        if let Some(s) = state {
            reply["workspace_id"] = json!(s.decisions.workspace_id);
            reply["revision"] = json!(s.revision);
        }
        return Ok(reply);
    }
    if req.analyze && req.menu.is_none() {
        return Err("analyze is only valid with a menu in compare.".into());
    }
    if [
        req.joint.is_some(),
        req.reasoning.is_some(),
        req.menu.is_some(),
        req.rule.is_some(),
    ]
    .into_iter()
    .filter(|x| *x)
    .count()
        != 1
    {
        return Err("Compare exactly one joint, reasoning, menu or rule model.".into());
    }
    if req.rule.is_none() && !req.facts.is_empty() || req.joint.is_none() && req.graph.is_some() {
        return Err("Use facts with a rule or a graph with a joint request.".into());
    }
    let state = if req.workspace_id.is_some() || req.inline.is_some() {
        if req.graph.is_some() {
            return Err("Do not override the workspace graph.".into());
        }
        let state = open(&mut req, &Store::local()?)?;
        if req.revision.is_some() {
            check_revision(&req, &state)?;
        }
        Some(state)
    } else {
        None
    };
    let result = if let Some(menu) = req.menu {
        if req.analyze {
            json!(menu::analyze(&menu)?)
        } else {
            json!(menu::compare(&menu)?)
        }
    } else if let Some(rule) = req.rule {
        let mut history = state
            .as_ref()
            .map(|s| s.decisions.clone())
            .unwrap_or_default();
        let mut ids = std::collections::BTreeSet::new();
        for mut fact in req.facts {
            if !ids.insert(fact.id.clone()) || fact.id.is_empty() {
                return Err("Supply one value per named fact.".into());
            }
            fact.revision = 0;
            history.evidence.insert(fact.id.clone(), vec![fact]);
        }
        json!(history.evaluate(&Check {
            id: "preview".into(),
            label: "Comparison".into(),
            rule
        }))
    } else if let Some(request) = req.joint {
        let graph = state
            .as_ref()
            .map(|s| &s.graph)
            .or(req.graph.as_ref())
            .ok_or("Supply a graph or workspace_id.")?;
        json!(joint::preview_joint(graph, &request))
    } else {
        let input = req.reasoning.as_ref().ok_or("Supply a reasoning model.")?;
        json!(select_action_for(input, &req.owners, req.intent)?)
    };
    let mut reply = json!({"result":result});
    if let Some(s) = state {
        reply["workspace_id"] = json!(s.decisions.workspace_id);
        reply["revision"] = json!(s.revision);
    }
    Ok(reply)
}
