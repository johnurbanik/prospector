//! MCP resources (read-only snapshots) and prompts (decision workflows).
use crate::decision_store::Store;
use serde_json::{Map, Value, json};

const MIME: &str = "application/json";
const DOMAINS: &str = "prospector://domains";
const WORKSPACES: &str = "prospector://workspaces";
/// MCP's "resource not found".
const NOT_FOUND: i64 = -32002;

type Reply = Result<Value, (i64, String)>;

fn resource(uri: String, name: String, description: String) -> Value {
    json!({"uri": uri, "name": name, "description": description, "mimeType": MIME})
}

pub(super) fn list_resources() -> Value {
    let mut out = vec![
        resource(
            DOMAINS.into(),
            "Domain packs".into(),
            "Starter domain packs built into Prospector.".into(),
        ),
        resource(
            WORKSPACES.into(),
            "Decision workspaces".into(),
            "Saved private decision workspaces, most recent first.".into(),
        ),
    ];
    for pack in crate::builtin_domain_packs() {
        out.push(resource(
            format!("{DOMAINS}/{}", pack.id),
            pack.name,
            pack.summary,
        ));
    }
    // An unusable store must not hide the domain packs. Reading
    // prospector://workspaces reports the specific error.
    let saved = Store::local().and_then(|s| s.list()).unwrap_or_default();
    for entry in saved {
        out.push(resource(
            format!("prospector://workspace/{}/audit", entry.id),
            format!("Audit: {}", entry.goal),
            format!("Read-only audit at revision {}.", entry.revision),
        ));
    }
    json!({"resources": out})
}

pub(super) fn list_resource_templates() -> Value {
    json!({"resourceTemplates": [
        {"uriTemplate": "prospector://domains/{id}", "name": "Domain pack", "mimeType": MIME,
         "description": "One built-in domain pack."},
        {"uriTemplate": "prospector://workspace/{id}/audit", "name": "Workspace audit", "mimeType": MIME,
         "description": "Status, evidence, contradictions and recent changes of one saved workspace. Reading it changes nothing."},
    ]})
}

pub(super) fn read_resource(params: &Value) -> Reply {
    let uri = params["uri"]
        .as_str()
        .ok_or((-32602, "resources/read requires 'uri'".to_string()))?;
    let missing = || (NOT_FOUND, format!("resource not found: {uri}"));
    let body = if uri == DOMAINS {
        let packs = crate::builtin_domain_packs();
        json!({"count": packs.len(), "domains": packs})
    } else if uri == WORKSPACES {
        store_reply(json!({"action": "list"}), uri)?
    } else if let Some(id) = uri.strip_prefix("prospector://domains/") {
        let pack = crate::builtin_domain_packs()
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(missing)?;
        serde_json::to_value(pack).map_err(|e| (-32603, e.to_string()))?
    } else if let Some(id) = uri
        .strip_prefix("prospector://workspace/")
        .and_then(|rest| rest.strip_suffix("/audit"))
    {
        store_reply(json!({"action": "audit", "workspace_id": id}), uri)?
    } else {
        return Err(missing());
    };
    Ok(json!({"contents": [{"uri": uri, "mimeType": MIME, "text": body.to_string()}]}))
}

fn store_reply(request: Value, uri: &str) -> Reply {
    crate::decision_service::dispatch(request).map_err(|e| {
        let message = e.0["error"].as_str().unwrap_or("Workspace read failed.");
        let code = match e.0["code"].as_str() {
            Some("not_found" | "invalid_id") => NOT_FOUND,
            _ => -32603,
        };
        (code, format!("{message} ({uri})"))
    })
}

struct Prompt {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    /// `(name, description, required)`
    arguments: &'static [(&'static str, &'static str, bool)],
    steps: &'static str,
}

const WORKSPACE_ARG: (&str, &str, bool) = (
    "workspace_id",
    "Saved workspace to continue. Omit for the most recent one.",
    false,
);
const DECISION_ARG: (&str, &str, bool) = (
    "decision_id",
    "Decision within the workspace. Omit for the current focus.",
    false,
);

const PROMPTS: [Prompt; 4] = [
    Prompt {
        name: "decide",
        title: "Work through a decision",
        description: "Turn a question into a recorded decision with sourced facts, solver-backed checks and a recommendation.",
        arguments: &[
            ("question", "The choice to make, in the owner's words.", true),
            ("constraints", "Known limits, deadlines or dealbreakers.", false),
            (
                "workspace_id",
                "Saved workspace to extend. Omit to start a new one.",
                false,
            ),
        ],
        steps: "Help me make this decision with Prospector.\n\
1. If a workspace_id is given, read its current state with prospect_decision audit. Otherwise start a new workspace with your first decide.\n\
2. Use prospect_scout on a directory I have authorized before asking me for facts that are already written down.\n\
3. Record the objective and the facts with prospect_decision decide. Quote each supplied or observed fact and name its source. Mark anything else as an assumption.\n\
4. Where the choice depends on totals, options, timing, coupling, tails or rival models, call prospect_decision verify with the matching solver and input. It saves the result for you, so do not copy solver output into facts.\n\
5. Save your recommendation with decide, including the condition that would change it and the next test.\n\
6. Report the recommendation, the binding constraint and the main uncertainty. Commit only after I explicitly choose.",
    },
    Prompt {
        name: "challenge",
        title: "Challenge a recommendation",
        description: "Look for a concrete failure of the current plan without changing the owner's commitment.",
        arguments: &[
            WORKSPACE_ARG,
            DECISION_ARG,
            ("concern", "A specific worry to test first.", false),
        ],
        steps: "Challenge the current recommendation.\n\
1. Read it with prospect_decision audit, then get the decision.\n\
2. Name the assumption whose failure would do the most damage. Look for contradicting or outdated evidence.\n\
3. Test the failure with prospect_decision preview, or with the prospect_options, prospect_schedule or prospect_check tools. These save nothing.\n\
4. Report the strongest counterexample with its numbers, or say plainly that none was found and what you did not test.\n\
5. Ask before saving a change. Leave my commitment as it is.",
    },
    Prompt {
        name: "investigate",
        title: "Find the evidence that matters",
        description: "Rank missing evidence by whether it could change the decision, then look for it.",
        arguments: &[
            WORKSPACE_ARG,
            DECISION_ARG,
            ("dir", "Local directory you authorize for searching.", false),
        ],
        steps: "Find the evidence most likely to change this decision.\n\
1. Call prospect_decision investigate to rank what is missing. Stop if it reports that nothing further would change the choice.\n\
2. If a dir is given, search it with prospect_scout. Without one, ask me before reading local files.\n\
3. Compare dates and scope, and keep contradictory passages side by side with conflicts_with.\n\
4. If rival explanations remain, run prospect_decision verify with solver models to find the cheapest separating experiment.\n\
5. Record what you found with exact quotes and citations. Propose experiments, but do not approve or run one for me.",
    },
    Prompt {
        name: "grill-us",
        title: "Grill Us",
        description: "Interview several people about one goal, then show where they agree, differ or have blind spots.",
        arguments: &[
            ("goal", "What the group is trying to decide or build.", true),
            ("participants", "Names or roles, separated by commas.", false),
            (
                "domain_id",
                "Optional domain pack. See prospector://domains.",
                false,
            ),
        ],
        steps: "Interview our group about this goal.\n\
1. Start with prospect_session_init and pass the facts you can already extract.\n\
2. Ask one high-value question at a time and say who it is for. Record each answer with prospect_session_step. Keep each person's view separate.\n\
3. Once the options are clear, have each person rank them privately. Compare the rankings with prospect_check soka_align.\n\
4. If people weigh the criteria differently, use prospect_check outranking with stakeholder_ranks. Do not invent numeric weights.\n\
5. Summarize agreements, live disagreements and blind spots without choosing a winner for us. Finish with prospect_session_finalize, and record a commitment only when the group states one.",
    },
];

pub(super) fn list_prompts() -> Value {
    let prompts: Vec<_> = PROMPTS
        .iter()
        .map(|p| {
            let arguments: Vec<_> = p
                .arguments
                .iter()
                .map(|(name, description, required)| {
                    json!({"name": name, "description": description, "required": required})
                })
                .collect();
            json!({"name": p.name, "title": p.title, "description": p.description, "arguments": arguments})
        })
        .collect();
    json!({"prompts": prompts})
}

pub(super) fn get_prompt(params: &Value) -> Reply {
    let bad = |message: String| (-32602, message);
    let name = params["name"]
        .as_str()
        .ok_or_else(|| bad("prompts/get requires 'name'".into()))?;
    let prompt = PROMPTS
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| bad(format!("unknown prompt '{name}'")))?;
    let empty = Map::new();
    let given = match params.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => return Err(bad("prompt arguments must be an object of strings".into())),
    };
    if let Some(key) = given
        .keys()
        .find(|k| !prompt.arguments.iter().any(|(name, ..)| name == k))
    {
        return Err(bad(format!("unknown argument '{key}' for prompt '{name}'")));
    }
    let mut text = prompt.steps.to_owned();
    let mut inputs = Map::new();
    for (key, _, required) in prompt.arguments {
        let value = match given.get(*key) {
            None => "",
            Some(Value::String(s)) => s.trim(),
            Some(_) => return Err(bad(format!("argument '{key}' must be a string"))),
        };
        if !value.is_empty() {
            inputs.insert((*key).into(), json!(value));
        } else if *required {
            return Err(bad(format!("prompt '{name}' requires '{key}'")));
        }
    }
    if !inputs.is_empty() {
        // JSON keeps multiline values distinct from the steps above.
        text.push_str("\n\nInputs:\n");
        text.push_str(&serde_json::to_string_pretty(&inputs).map_err(|e| (-32603, e.to_string()))?);
    }
    Ok(json!({
        "description": prompt.description,
        "messages": [{"role": "user", "content": {"type": "text", "text": text}}],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_validate_arguments_and_keep_owner_authority() {
        for p in &PROMPTS {
            let arguments: Map<_, _> = p
                .arguments
                .iter()
                .map(|(name, ..)| ((*name).to_owned(), json!("line one\nline two")))
                .collect();
            let out = get_prompt(&json!({"name": p.name, "arguments": arguments})).unwrap();
            let text = out["messages"][0]["content"]["text"].as_str().unwrap();
            assert!(text.contains(r"line one\nline two"), "{text}");
            assert!(text.contains("prospect_"), "{text}");
        }
        for bad in [
            json!({}),
            json!({"name": "nope"}),
            json!({"name": "decide"}),
            json!({"name": "decide", "arguments": {"question": "  "}}),
            json!({"name": "decide", "arguments": {"question": 3}}),
            json!({"name": "challenge", "arguments": {"typo": "x"}}),
            json!({"name": "challenge", "arguments": []}),
        ] {
            assert_eq!(get_prompt(&bad).unwrap_err().0, -32602, "{bad}");
        }
        assert!(get_prompt(&json!({"name": "challenge"})).is_ok());
    }

    #[test]
    fn unknown_resources_are_not_found() {
        for uri in [
            "prospector://domains/none",
            "prospector://workspace/../audit",
            "prospector://workspace/audit",
            "file:///etc/passwd",
        ] {
            let err = read_resource(&json!({"uri": uri})).unwrap_err();
            assert_eq!(err.0, NOT_FOUND, "{uri}: {}", err.1);
        }
        assert_eq!(read_resource(&json!({})).unwrap_err().0, -32602);
    }
}
