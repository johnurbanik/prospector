//! Transport-neutral decision operations. Model calls and experiments happen
//! outside the file lock. Save always rechecks the revision under that lock.
use crate::decision_store::{Saved, Store, StoreError};
use prospector_core::decisions::{Change, Check, Decision, Fact};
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
            StoreError::UnsafePath => "Workspace contains an unsafe path.",
            StoreError::UnsupportedVersion => "Unsupported workspace version.",
            StoreError::Io => "Workspace I/O failed. Check the storage directory.",
            StoreError::Corrupt => "Workspace data is damaged. No changes were made.",
        };
        detail["error"] = json!(message);
        Self(detail)
    }
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Request {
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
    joint: Option<joint::JointRequest>,
    rule: Option<calculation::Rule>,
    facts: Vec<Fact>,
    owners: Vec<OwnerChoice>,
    intent: Intent,
}

pub(crate) fn command(args: &[String]) -> ExitCode {
    if args.is_empty() || matches!(args[0].as_str(), "help" | "-h" | "--help") {
        println!(
            "prospector decision <list|get|create|focus|compare> --json -\nUse - for stdin or supply a JSON request file."
        );
        return ExitCode::SUCCESS;
    }
    match read_command(args).and_then(dispatch) {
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
            serde_json::from_str(text.trim_start_matches('\u{feff}'))?
        }
        _ => return Err("Expected --json - or --json FILE.".into()),
    };
    if !body.is_object() || body.get("action").is_some_and(|v| *v != args[0]) {
        return Err("Send a JSON object for the named action.".into());
    }
    body["action"] = json!(args[0]);
    Ok(body)
}

fn view(state: &Session, selected: Option<&str>, temporary: bool, replayed: bool) -> Result<Value> {
    let history = &state.decisions;
    let focus = selected.unwrap_or(&history.focus);
    let decision = history.decision(focus).ok_or("Unknown decision.")?;
    let mut out = json!({
        "workspace_id":history.workspace_id,"revision":state.revision,"focus":focus,
        "decision":decision, "answer":decision.objective,
        "decisions":history.current().collect::<Vec<_>>(),
        "facts":history.facts().collect::<Vec<_>>(),
        "changes":history.changes,"replayed":replayed
    });
    if temporary {
        out["inline"] = json!(state);
    }
    Ok(out)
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

pub(crate) fn dispatch(body: Value) -> Result<Value> {
    let mut req: Request = serde_json::from_value(body.clone())?;
    if req.action == "compare" {
        return compare(req);
    }
    let store = Store::local()?;
    if req.action == "list" {
        return Ok(json!({"workspaces":store.list()?}));
    }
    let fresh = req.workspace_id.is_none() && req.inline.is_none();
    let temporary = req.inline.is_some() || (fresh && req.temporary);
    if req.temporary && !temporary {
        return Err("Private workspaces cannot be submitted as temporary.".into());
    }
    if req.action == "get" {
        let state = open(&mut req, &store)?;
        return view(&state, req.decision_id.as_deref(), temporary, false);
    }
    let _ = Store::id_for(&req.operation_id)?;
    if !temporary && let Some(state) = replay(&store, &req, &body, fresh)? {
        return view(&state, None, false, true);
    }
    let (mut state, revision) = if fresh {
        if req.revision.unwrap_or_default() != 0 || req.action != "create" {
            return Err("Create a workspace or supply workspace_id.".into());
        }
        let goal = req.text.trim();
        if goal.is_empty() || goal.len() > 32_768 {
            return Err("Give the decision a short objective.".into());
        }
        let graph = req
            .graph
            .take()
            .unwrap_or_else(|| seed_session_graph(None, "general", goal));
        (Session::new(graph, goal), 1)
    } else {
        if req.graph.is_some() {
            return Err("The graph can only be supplied at creation.".into());
        }
        let state = open(&mut req, &store)?;
        let revision = check_revision(&req, &state)?;
        (state, revision)
    };
    let id = req.decision_id.as_deref().unwrap_or("main");
    if id.is_empty()
        || id.len() > 96
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("Use a short decision ID containing letters, numbers, -, _ or .".into());
    }
    match req.action.as_str() {
        "create" if fresh => {
            state.decisions.decisions.insert(
                id.into(),
                vec![Decision {
                    id: id.into(),
                    objective: state.goal.clone(),
                    revision,
                    ..Default::default()
                }],
            );
        }
        "focus" if state.decisions.decision(id).is_some() => {}
        _ => return Err("Unknown action or decision.".into()),
    }
    state.decisions.focus = id.into();
    state.decisions.changes.push(Change {
        revision,
        kind: req.action.clone(),
        decision_id: id.into(),
        summary: state.goal.clone(),
        ..Default::default()
    });
    let saved = save(&store, &req, &body, state, temporary, fresh)?;
    view(&saved.state, None, temporary, saved.replayed)
}

fn compare(mut req: Request) -> Result<Value> {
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
        json!(menu::compare(&menu)?)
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
