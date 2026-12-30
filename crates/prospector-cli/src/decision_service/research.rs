//! Only the saved workspace supplies execution permissions. An inline state
//! or generated patch can never enable a backend or claim a running job.
use super::{Request, Result, Session, Store, StoreError, save, view};
use crate::experiments::{Book, Claim, Facts, Job, Output, Status};
use prospector_core::decisions::Change;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Chat may change the built-in experiment controls on explicit request.
/// It cannot grant access to a folder or turn on a container runtime.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    enabled: bool,
    require_approval: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Inspect {
    file: String,
    first: usize,
    last: usize,
}

pub(super) fn inspect(state: &Session, request: Inspect) -> Result<Value> {
    let settings = Book::decode(&state.decisions.experiments)?.settings;
    let root = settings
        .root
        .as_deref()
        .ok_or("Select a project root in this workspace first.")?;
    let Inspect { file, first, last } = request;
    if first == 0 || last < first || last - first >= 100 {
        return Err("Choose 1 to 100 whole lines starting at line 1 or later.".into());
    }
    let text = crate::container_runner::inspect_source(Path::new(root), &file)?;
    let rows = text
        .lines()
        .skip(first - 1)
        .take(last - first + 1)
        .collect::<Vec<_>>();
    let quote = rows.join("\n");
    if rows.len() != last - first + 1 || quote.trim().is_empty() || quote.len() > 16384 {
        return Err("Choose a nonempty excerpt of up to 16 KiB inside this file.".into());
    }
    let digest = format!("sha256:{:x}", Sha256::digest(text.as_bytes()));
    Ok(
        json!({"revision":state.revision,"workspace_id":state.decisions.workspace_id,
        "source":format!("{file}#L{first}-L{last} ({digest})"),"digest":digest,"quote":quote,
        "scope":"Read-only file excerpt. Reinspect to check for later edits."}),
    )
}

fn facts(state: &Session) -> Facts {
    let mut out: Facts = state
        .decisions
        .facts()
        .filter(|f| !f.withdrawn)
        .map(|f| (f.id.clone(), f.revision.to_string()))
        .collect();
    for d in state.decisions.current() {
        // A new owner policy or change to the decision under test invalidates
        // the experiment. Unrelated notes and unrelated decisions do not.
        let context = json!([
            d.objective,
            d.scope,
            d.priority,
            d.commitment,
            d.depends_on
                .iter()
                .map(|id| (id, state.decisions.decision(id).map(|p| p.revision)))
                .collect::<Vec<_>>(),
            d.owners,
            d.results.iter().map(|r| &r.inputs).collect::<Vec<_>>(),
            d.checks,
            d.menu,
            d.joint,
            d.witness
        ]);
        out.insert(format!("@decision/{}", d.id), context.to_string());
    }
    out
}

pub(super) fn book(state: &Session) -> std::result::Result<Book, String> {
    let mut book = Book::decode(&state.decisions.experiments)?;
    if !book.jobs.is_empty() {
        book.invalidate(&facts(state), state.revision)
    }
    Ok(book)
}

pub(super) fn invalidate(state: &mut Session) -> Result<()> {
    if !state.decisions.experiments.is_empty() {
        let mut book = Book::decode(&state.decisions.experiments)?;
        book.invalidate(
            &facts(state),
            state.revision.checked_add(1).ok_or("Revision overflow.")?,
        );
        state.decisions.experiments = book.encode()?;
    }
    Ok(())
}

pub(super) fn schedule(
    state: &mut Session,
    id: &str,
    spec: crate::experiments::Proposal,
    token: &str,
) -> Result<Option<Claim>> {
    if !matches!(spec.input, crate::experiments::Input::Numerical(_)) || spec.follow_up.is_some() {
        return Err("Model proposals are limited to one numerical experiment.".into());
    }
    let mut book = Book::decode(&state.decisions.experiments)?;
    let rev = state.revision.checked_add(1).ok_or("Revision overflow.")?;
    let claim = book.propose_for(id, spec, &facts(state), rev, token)?;
    state.decisions.experiments = book.encode()?;
    Ok(claim)
}

fn stamp(state: &mut Session, book: &Book, id: &str, kind: &str, summary: String) -> Result<()> {
    state.decisions.experiments = book.encode()?;
    state.decisions.changes.push(Change {
        revision: state.revision.checked_add(1).ok_or("Revision overflow.")?,
        decision_id: id.into(),
        kind: kind.into(),
        summary,
        ..Default::default()
    });
    Ok(())
}

/// A job's saved owner is authoritative. An explicit decision is an
/// additional check, even when another decision has the workspace focus.
fn requested_job<'a>(book: &'a Book, req: &Request) -> Result<&'a Job> {
    let id = req
        .job_id
        .as_deref()
        .ok_or("Supply the experiment job_id.")?;
    let job = book
        .jobs
        .iter()
        .find(|j| j.id == id)
        .ok_or("Unknown experiment.")?;
    if req
        .decision_id
        .as_deref()
        .is_some_and(|id| id != job.decision_id)
    {
        return Err("This experiment belongs to a different decision.".into());
    }
    Ok(job)
}

/// Always select the job's decision, including on an operation receipt
/// replay. Leave the saved workspace focus unchanged.
pub(super) fn job_view(state: &Session, req: &Request, replayed: bool) -> Result<Value> {
    let expected = Book::decode(&state.decisions.experiments)?;
    let job = requested_job(&expected, req)?;
    if replayed && state.decisions.decision(&job.decision_id).is_none() {
        // Ownership was checked above. An archived owner has no current
        // page, so acknowledge the receipt on the live decision.
        return view(state, None, false, true, req.max_words);
    }
    projection(state, req, &job.decision_id, replayed)
}

fn projection(state: &Session, req: &Request, id: &str, replayed: bool) -> Result<Value> {
    let mut reply = view(state, Some(id), false, replayed, req.max_words)?;
    // A concurrent edit may have invalidated this job. Never present an
    // unrelated decision's latest change as this experiment's outcome.
    if !replayed
        && let Some(change) = state.decisions.changes.last()
        && change.decision_id == id
        && (change.kind == req.action || change.kind == "result")
    {
        reply["answer"] = json!(change.summary);
    }
    Ok(reply)
}

pub(super) fn execute(
    store: &Store,
    req: &mut Request,
    body: &Value,
    mut state: Session,
    id: &str,
) -> Result<Value> {
    let mut book = Book::decode(&state.decisions.experiments)?;
    let owner = if matches!(req.action.as_str(), "approve" | "cancel" | "import_result") {
        Some(requested_job(&book, req)?.decision_id.clone())
    } else {
        None
    };
    let id = owner.as_deref().unwrap_or(id);
    if state.decisions.decision(id).is_none() {
        return Err("Select an existing decision.".into());
    }
    let revision = state.revision.checked_add(1).ok_or("Revision overflow.")?;
    let mut claim = None;
    let job = req.job_id.as_deref().unwrap_or_default();
    let summary = match req.action.as_str() {
        "policy" => {
            let update = req
                .policy
                .take()
                .ok_or("Supply both experiment switches in policy.")?;
            let mut settings = book.settings.clone();
            if update.enabled && settings.container.enabled {
                return Err("Use the local settings panel to enable experiments or change approvals while a container runner is configured.".into());
            }
            settings.enabled = update.enabled;
            settings.require_approval = update.require_approval;
            book.configure(settings, revision)?;
            if !update.enabled {
                "Experiments disabled."
            } else if update.require_approval {
                "Review each numerical experiment before it runs."
            } else {
                "Eligible numerical experiments run on submission."
            }
        }
        "import_result" => {
            book.import_result(
                job,
                req.observation
                    .take()
                    .ok_or("Supply the imported observation.")?,
                revision,
            )?;
            "Recorded external evidence for review. It has not been verified locally."
        }
        "settings" => {
            let settings = req
                .settings
                .take()
                .ok_or("Supply the new workspace settings.")?;
            if let Some(root) = &settings.root
                && !Path::new(root).is_absolute()
            {
                return Err("Choose an absolute project root.".into());
            }
            book.configure(settings, revision)?;
            if book.settings.enabled {
                if book.settings.require_approval {
                    "Require approval before each experiment."
                } else {
                    "Run eligible experiments on submission."
                }
            } else {
                "Experiments disabled."
            }
        }
        "experiment" => {
            let proposal = req
                .experiment
                .take()
                .ok_or("Supply the proposed experiment.")?;
            claim = book.propose_for(id, proposal, &facts(&state), revision, &req.operation_id)?;
            if claim.is_some() {
                "Experiment started."
            } else {
                "Experiment awaiting approval."
            }
        }
        "approve" => {
            claim = book.approve(job, &facts(&state), revision, &req.operation_id)?;
            if claim.is_some() {
                "Approved experiment started."
            } else {
                "Approval expired. Review the inputs again."
            }
        }
        "cancel" => {
            book.cancel(job, revision)?;
            "Experiment cancelled."
        }
        _ => return Err("Unknown experiment action.".into()),
    };
    if req.patch.is_some()
        || req.policy.is_some()
        || req.observation.is_some()
        || req.experiment.is_some()
        || req.settings.is_some()
        || req.inspect.is_some()
    {
        return Err("Make one experiment or workspace change at a time.".into());
    }
    stamp(&mut state, &book, id, &req.action, summary.into())?;
    let saved = save(store, req, body, state, false, false)?;
    let finished = if !saved.replayed
        && let Some(claim) = claim
    {
        // Persisting a claim before calling either runner makes retries safe,
        // including a retry while the first request is still running.
        publish(store, &saved.state.decisions.workspace_id, claim)?
    } else {
        saved.state
    };
    if owner.is_some() {
        return job_view(&finished, req, saved.replayed);
    }
    projection(&finished, req, id, saved.replayed)
}

pub(super) fn publish(store: &Store, workspace: &str, claim: Claim) -> Result<Session> {
    let completed = claim.run(|| {
        store.read(workspace).ok().is_some_and(|s| {
            Book::decode(&s.decisions.experiments).is_ok_and(|b| b.active(&claim, &facts(&s)))
        })
    });
    let token = format!("finish-{}", claim.id);
    // Merge a concurrent unrelated edit without rerunning the backend.
    for _ in 0..4 {
        let mut state = store.read(workspace)?;
        let mut book = Book::decode(&state.decisions.experiments)?;
        let next = state.revision.checked_add(1).ok_or("Revision overflow.")?;
        if !book.finish(&claim, completed, &facts(&state), next) {
            return Ok(state);
        }
        let follow = book.follow_up(
            &claim.id,
            &facts(&state),
            next,
            &format!("follow-{}", claim.id),
        )?;
        let job = book
            .jobs
            .iter()
            .find(|j| j.id == claim.id)
            .ok_or("Unknown experiment.")?;
        let outcome = match (&job.status, &job.result) {
            (Status::Succeeded, Some(Output::Numerical(model))) => format!(
                "{} model completed {} steps. {}",
                model.kind,
                model.steps,
                model
                    .metrics
                    .iter()
                    .map(|(k, v)| format!("{k} = {v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            (Status::Succeeded, Some(Output::Container(result))) => format!(
                "The local test exited with {}. The log is available for review.",
                result.exit_code
            ),
            _ => job
                .reason
                .clone()
                .unwrap_or_else(|| "Result unavailable.".into()),
        };
        stamp(&mut state, &book, &job.decision_id, "result", outcome)?;
        match store.save(
            workspace,
            state.revision,
            state,
            &token,
            &json!({"result":claim.id}),
        ) {
            Ok(saved) => {
                if !saved.replayed
                    && let Some(next_claim) = follow
                {
                    return publish(store, workspace, next_claim);
                }
                return Ok(saved.state);
            }
            Err(StoreError::Stale { .. } | StoreError::Busy) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err("Concurrent saves prevented publication. The backend ran once. Cancel the orphaned claim before retrying.".into())
}
