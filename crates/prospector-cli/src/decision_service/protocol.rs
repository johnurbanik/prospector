//! Shared wire guards for the CLI, Studio and MCP. A duplicate option ID
//! changes the model. Reject it before conversion to serde_json::Value.
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use std::fmt;

struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON with unique field names")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut obj: M) -> Result<Unique, M::Error> {
                let mut map = serde_json::Map::new();
                while let Some(key) = obj.next_key::<String>()? {
                    if map.contains_key(&key) {
                        return Err(M::Error::custom("Duplicate JSON field or option ID"));
                    }
                    map.insert(key, obj.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(map)))
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Unique, S::Error> {
                let mut out = Vec::new();
                while let Some(item) = seq.next_element::<Unique>()? {
                    out.push(item.0)
                }
                Ok(Unique(Value::Array(out)))
            }
            fn visit_str<E: Error>(self, value: &str) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_bool<E: Error>(self, value: bool) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_i64<E: Error>(self, value: i64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_u64<E: Error>(self, value: u64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_f64<E: Error>(self, value: f64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_unit<E: Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
        }
        d.deserialize_any(Read)
    }
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice::<Unique>(bytes)
        .map(|v| v.0)
        .map_err(|e| e.to_string())
}

pub(crate) fn trim_logs(reply: &mut Value) {
    if let Some(jobs) = reply
        .pointer_mut("/experiments/jobs")
        .and_then(Value::as_array_mut)
    {
        for job in jobs {
            if let Some(fields) = job.as_object_mut() {
                fields.remove("settings");
                fields.remove("attempt");
                fields.remove("assumptions");
                fields.remove("review_id");
                fields.remove("follow_up_review");
            }
            for field in ["result", "late_result"] {
                if let Some(result) = job.get_mut(field)
                    && result["backend"] == "container"
                    && let Some(fields) = result.get_mut("value").and_then(Value::as_object_mut)
                {
                    fields.remove("stdout");
                    fields.remove("stderr");
                }
            }
        }
    }
}

/// The full version history is for the local Changes view. Returning every
/// version on each tool call would repeat earlier conclusions and unrelated
/// evidence in the host conversation. Use compile for a complete handoff.
pub(crate) fn compact(reply: &mut Value) {
    trim_logs(reply);
    let Some(fields) = reply.as_object_mut() else {
        return;
    };
    // Only compact `view` envelopes (which carry top-level `decision`);
    // preserve full `audit`, `batch`, `diagnose`, and `compile` structures.
    if !fields.contains_key("decision") {
        return;
    }
    fields.remove("versions");
    fields.remove("evidence");
    fields.remove("resource_borders");
    if let Some(changes) = fields.get_mut("changes").and_then(Value::as_array_mut) {
        changes.drain(..changes.len().saturating_sub(1));
    }
    if let Some(decisions) = fields.get_mut("decisions").and_then(Value::as_array_mut) {
        for item in decisions {
            if let Some(d) = item.as_object_mut() {
                d.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "id" | "objective" | "depends_on" | "status" | "revision"
                    )
                });
            }
        }
    }
    let sources = fields
        .get("decision")
        .and_then(|d| d.get("sources"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(facts) = fields.get_mut("facts").and_then(Value::as_array_mut) {
        facts.retain(|f| sources.contains(&f["id"]));
    }
    // The previous edit and the next undo can describe other decisions or
    // several unrelated facts in the same revision. Keep only operation
    // metadata. The compact answer already explains the focused changes.
    let trim_change = |change: &mut Value| {
        if let Some(c) = change.as_object_mut() {
            c.retain(|name, _| {
                matches!(
                    name.as_str(),
                    "revision" | "kind" | "reverses" | "decision_id" | "affected" | "facts"
                )
            });
            if let Some(facts) = c.get_mut("facts").and_then(Value::as_array_mut) {
                facts.retain(|key| sources.contains(key));
            }
        }
    };
    if let Some(changes) = fields.get_mut("changes").and_then(Value::as_array_mut) {
        changes.iter_mut().for_each(trim_change);
    }
    if let Some(change) = fields.get_mut("undo") {
        trim_change(change);
    }
    let focus = fields
        .get("focus")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(book) = fields.get_mut("experiments") {
        if let Some(focus) = focus {
            for name in ["jobs", "archived"] {
                if let Some(entries) = book.get_mut(name).and_then(Value::as_array_mut) {
                    entries.retain(|job| job["decision_id"] == focus);
                }
            }
        }
        if let Some(settings) = book.get_mut("settings").and_then(Value::as_object_mut) {
            settings.retain(|k, _| matches!(k.as_str(), "enabled" | "require_approval"));
        }
        if let Some(jobs) = book.get_mut("jobs").and_then(Value::as_array_mut) {
            for job in jobs {
                if let Some(entry) = job.as_object_mut() {
                    entry.remove("late_result");
                    if entry.get("status").is_some_and(|s| s != "succeeded") {
                        entry.remove("result");
                    }
                }
            }
        }
    }
}

fn project(v: &mut Value, keys: &[&str]) {
    if let Some(map) = v.as_object_mut() {
        map.retain(|k, _| keys.contains(&k.as_str()));
    }
}

/// Only project decision views. Never trim handoffs, comparison operations,
/// preview tokens or the opaque state used by temporary clients.
pub(super) fn turn(mut reply: Value) -> Value {
    if !reply.get("decision").is_some_and(Value::is_object) {
        return reply;
    }
    compact(&mut reply);
    let fields = reply.as_object_mut().expect("decision view");
    fields.insert("response_format".into(), json!("turn"));
    fields.remove("decisions");
    fields.remove("undo");
    if let Some(facts) = fields.get_mut("facts").and_then(Value::as_array_mut) {
        for fact in facts {
            if let Some(f) = fact.as_object_mut() {
                f.retain(|k, v| {
                    matches!(k.as_str(), "id" | "revision")
                        || (k == "withdrawn" && v.as_bool() == Some(true))
                });
            }
        }
    }
    // The answer applies precedence between stored prose, verified results
    // and stale advice. Do not expose superseded recommendation text.
    if let Some(decision) = fields.get_mut("decision") {
        project(
            decision,
            &[
                "id",
                "revision",
                "status",
                "stale",
                "priority",
                "commitment",
                "next_test",
                "selection",
                "results",
                "comparison",
                "witness",
                "depends_on",
                "advice_claims",
                "claim_results",
                "outcomes",
            ],
        );
        if let Some(selection) = decision.get_mut("selection").and_then(Value::as_object_mut) {
            selection.remove("assessment");
        }
        if let Some(outcomes) = decision.get_mut("outcomes").and_then(Value::as_array_mut) {
            for entry in outcomes {
                project(entry, &["claim_id", "revision", "verdict"]);
            }
        }
        if let Some(checks) = decision.get_mut("results").and_then(Value::as_array_mut) {
            // Several checks often use the same premises. Share their text
            // once while retaining exact membership and order for each check.
            let mut premises = Vec::new();
            let mut ids = std::collections::BTreeMap::new();
            for check in checks {
                project(
                    check,
                    &["id", "status", "summary", "limitations", "assumptions"],
                );
                if let Some(c) = check.as_object_mut()
                    && let Some(Value::Array(items)) = c.remove("assumptions")
                {
                    let indices = items
                        .into_iter()
                        .map(|item| {
                            let key = item.as_str().expect("serialized assumption").to_owned();
                            let id = ids.entry(key).or_insert_with(|| {
                                premises.push(item);
                                premises.len() - 1
                            });
                            json!(*id)
                        })
                        .collect();
                    c.insert("assumption_ids".into(), Value::Array(indices));
                }
            }
            if !premises.is_empty() {
                decision["assumptions"] = Value::Array(premises);
            }
        }
        if let Some(report) = decision.get_mut("comparison") {
            project(report, &["summary", "target", "examined", "verification"]);
        }
        if let Some(report) = decision.get_mut("witness") {
            project(
                report,
                &[
                    "status",
                    "claim",
                    "border_id",
                    "passing_ceiling",
                    "nearest_failing_ceiling",
                    "reasons",
                ],
            );
        }
    }
    if let Some(book) = fields.get_mut("experiments").and_then(Value::as_object_mut) {
        if let Some(archived) = book
            .remove("archived")
            .and_then(|x| x.as_array().map(Vec::len))
        {
            book.insert("archived_count".into(), json!(archived));
        }
        if let Some(jobs) = book.get_mut("jobs").and_then(Value::as_array_mut) {
            for job in jobs {
                project(
                    job,
                    &[
                        "id",
                        "revision",
                        "status",
                        "limitations",
                        "reason",
                        "parent_id",
                        "result",
                    ],
                );
                if let Some(value) = job
                    .pointer_mut("/result/value")
                    .and_then(Value::as_object_mut)
                {
                    value.remove("points");
                }
            }
        }
    }
    reply
}

pub(crate) fn tool() -> Value {
    let mut schema = json!({
        "name":"prospect_decision",
        "description":"Start or revise a private decision. Give advice from this chat in patch. Save advice and its evidence together with decide using patch.facts and patch.checks or patch.menu. Returns workspace_id and revision. Include operation_id on every write. For edits add revision. Reuse the ID on retry. Model checks a complete cost or capacity brief using text only. Investigate ranks missing evidence and optionally searches named project files. Model, investigate and compare save nothing. Use verify to run a solver and record its result on a decision in one call, instead of calling the solver tool first or copying its output into facts. Use preview for hypotheticals. Only commit for the owner's explicit choice. Use compile with target subagents to brief workers, then ingest_results to record what they found. Workers can only report facts. Parallel workers keep the revision in their brief. A submitted experiment may run under prior local permissions.",
        "inputSchema":{
            "type":"object","required":["action"],"additionalProperties":false,
            "properties":{
                "version":{"type":"integer","enum":[1]},
                "response_format":{"type":"string","enum":["turn","full"],"description":"Use turn for concise decision updates. Omit on get for evidence, models or proposal review."},
                "action":{"type":"string","enum":["batch","decide","verify","diagnose","model","investigate","audit","create","canvas","board","bulk","import","import_result","ingest_results","get","list","focus","compare","correct","withdraw","prioritize","commit","preview","adopt","discard","undo","compile","inspect","policy","experiment","approve","cancel"]},
                "policy":{"type":"object","description":"Only on the owner's explicit request. Controls numerical experiments and never grants local file or container access.","additionalProperties":false,"required":["enabled","require_approval"],"properties":{"enabled":{"type":"boolean"},"require_approval":{"type":"boolean"}}},
                "operation_id":{"type":"string","description":"Unique per logical write, such as a UUID."},
                "revision":{"type":"integer","minimum":0},
                "workspace_id":{"type":"string"},
                "decision_id":{"type":"string","description":"A short stable name. Omit to use current focus."},
                "intent":{"type":"string","enum":["advise","challenge","investigate"]},
                "temporary":{"type":"boolean"},
                "inline":{"type":"object","description":"Unmodified inline state of a temporary workspace."},
                "patch":{"type":"object","description":"Optional fields objective, priority (owner words), recommendation, rationale, scope, next_test, depends_on, sources, facts [{id,text,kind,quote,source,scope,as_of,supersedes,conflicts_with,value,upper,unit,quality}], withdraw [ids], owners, reasoning, checks [{id,label,rule}], primary_check (ID to show first), contingencies, claims, advice_claims (explicit claim IDs supporting advice), outcome, menu or joint. Fact kind is provenance (supplied, observed, assumption, derived or unresolved). Set quality separately (e.g. hard_bound). Use ISO-8601 dates in as_of (YYYY-MM-DD) and conflicts_with to track contradicting dated sources. menu.banned lists pairs of incompatible IDs. Use {fact:'id'} for quantities, limits and changing counts. Fixed positive integers can scale a quantity in mul or divide it in div, e.g. {mul:[2,{fact:'visit'}]}. Supplied and observed facts require id, text, verbatim quote and source. Include unit with value. Compute totals from the original operands inside checks. Never quote your own arithmetic as supplied. In preview use supplied for an explicitly proposed value. Reuse the fact ID on correction. Use decide to update facts and advice together. For correct use facts alone. For commit use commitment alone."},
                "text":{"type":"string","description":"Brief objective if not in patch. Omit transcripts."},
                "preview":{"type":"object","description":"The returned preview including its base revision. Adopt it unchanged."},
                "board":{"type":"object","description":"Complete nodes and edges from canvas. Only positions, manual cards and the focused objective are editable."},
                "legacy":{"type":"object","description":"Graph, legacy session or portable decision document to import as a new workspace."},
                "notes":{"type":"array","items":{"type":"string"},"description":"Individual notes, only for bulk. A multiline brief is a single decision."},
                "observation":{"type":"object","description":"External result to attach for review to an unavailable experiment."},
                "target":{"type":"string","description":"Only for compile. Use subagents for one bounded worker brief per decision, unresolved check and open spike, each with an ingest_results callback.","enum":["short","explanation","agent","subagents","portable","spec","slides","checklist","decision-note","outline","shortlist","recipe","gdd","graph"]},
                "max_words":{"type":"integer","minimum":1},
                "menu":{"type":"object","description":"banned is a list of incompatible pairs of option IDs."},"rule":{"type":"object"},"facts":{"type":"array","items":{"type":"object","properties":{"kind":{"type":"string","enum":["supplied","observed","assumption","derived","unresolved"]},"quality":{"type":"string","description":"Use hard_bound for a hard limit or exact for an exact value."}}}},
                "reasoning":{"type":"object"},"owners":{"type":"array","items":{"type":"object"}},
                "joint":{"type":"object"},"graph":{"type":"object"},
                "inspect":{"type":"object","description":"file relative to the chosen workspace root and inclusive first and last line numbers."},
                "experiment":{"type":"object","description":"purpose, expected_cost, outcomes [{label,effect}], fact_refs [ids], input {backend,spec}. Review the permission and inputs first."},
                "job_id":{"type":"string"}
            }
        }
    });
    schema["inputSchema"]["properties"]["files"] = json!({"type":"array","uniqueItems":true,"items":{"type":"string"},"description":"Only for investigate. Explicitly authorized project-relative filenames."});
    schema["inputSchema"]["properties"]["operations"] = json!({"type":"array","items":{"type":"object"},"description":"For action='batch': ordered list of decision operations ({action, decision_id?, commitment?, patch?}, {action:'verify', decision_id?, solver, input}, or {action:'ingest_results', decision_id, worker_id, findings}) executed atomically in one Rust transaction, returning per-step results and final audit."});
    let fields = &mut schema["inputSchema"]["properties"];
    fields["solver"] = json!({"type":"string","enum":super::verify::SOLVERS,"description":"Only for verify. The deterministic solver to run on input."});
    fields["input"] = json!({"description":"Only for verify. The same arguments the solver's own tool takes: prospect_options, prospect_models or prospect_schedule arguments, or the dsm, dynamics, outranking, tail_bounds or lines value from prospect_check.","anyOf":[{"type":"object"},{"type":"array","items":{"type":"object"}},{"type":"string"}]});
    fields["evidence_id"] = json!({"type":"string","description":"Only for verify. Names the saved record. Defaults to verify.<decision>.<solver>, which a later run revises."});
    fields["gates_advice"] = json!({"type":"boolean","description":"Only for verify. Set true when an advice claim will cite the record. A failed verdict always reopens the advice."});
    fields["worker_id"] = json!({"type":"string","description":"Only for ingest_results. The worker that reported the findings."});
    fields["spike_id"] = json!({"type":"string","description":"Only for ingest_results. The spike or check the findings answer."});
    fields["findings"] = json!({"type":"array","minItems":1,"maxItems":64,"description":"Only for ingest_results, with an explicit workspace_id and decision_id. A finding with a verbatim quote and source is recorded as observed. Any other finding is recorded as an assumption of unknown quality. Commitments, priorities, policy, settings and approvals are refused. Top-level facts is accepted as shorthand.","items":{"type":"object","additionalProperties":false,"required":["fact"],"properties":{"fact":{"type":"object"},"script_digest":{"type":"string"},"verification_note":{"type":"string"}}}});
    schema["inputSchema"]["properties"]["commitment"] = json!({"type":"string","description":"Optional explicit owner commitment text (may be supplied inline on decide or inside batch steps)."});
    schema
}

#[test]
fn reject_duplicate_ids_before_decoding_the_model() {
    assert!(parse(br#"{"menu":{"groups":[{"a":[1],"\u0061":[7]}]}}"#).is_err());
    let bytes = br#"{"input":[0,1,-42,1.25,true,null,{"label":"x"}]}"#;
    assert_eq!(
        parse(bytes).unwrap(),
        serde_json::from_slice::<Value>(bytes).unwrap()
    );
}

#[test]
fn host_get_only_returns_relevant_current_evidence_and_omits_execution_logs() {
    let log = json!({"backend":"container","value":{"stdout":"secret","stderr":"hidden","exit":0}});
    let mut full = json!({
        "decision":{"sources":["wanted"]},
        "decisions":[{"id":"a","objective":"Goal","rationale":"prior proposal"}],
        "facts":[{"id":"ignored"},{"id":"wanted"}],
        "versions":[{"old":"proposal"}],"evidence":{"versions":[1]},
        "changes":[{"revision":1},{"revision":2,"summary":"private choice"}],
        "undo":{"revision":2,"summary":"private choice","facts":["ignored","wanted"]},
        "experiments":{"settings":{"root":"private","enabled":true,"require_approval":false},
            "jobs":[{"status":"succeeded","settings":{"root":"private"},"result":log,
                       "late_result":log,"assumptions":"sensitive","attempt":"token","review_id":"key"},
                    {"status":"stale","result":log,"late_result":log}]}
    });
    trim_logs(&mut full);
    let jobs = &full["experiments"]["jobs"];
    assert_eq!(
        jobs[0],
        json!({"status":"succeeded","result":{"backend":"container","value":{"exit":0}},
                              "late_result":{"backend":"container","value":{"exit":0}}})
    );
    compact(&mut full);
    assert_eq!(full["facts"], json!([{"id":"wanted"}]));
    assert_eq!(full["decisions"], json!([{"id":"a","objective":"Goal"}]));
    assert_eq!(
        full["experiments"]["settings"],
        json!({"enabled":true,"require_approval":false})
    );
    assert!(full["experiments"]["jobs"][0].get("late_result").is_none());
    assert_eq!(full["experiments"]["jobs"][1], json!({"status":"stale"}));
    assert_eq!(full["changes"], json!([{"revision":2}]));
    assert_eq!(full["undo"], json!({"revision":2,"facts":["wanted"]}));
    for k in ["versions", "evidence"] {
        assert!(full.get(k).is_none());
    }
}
