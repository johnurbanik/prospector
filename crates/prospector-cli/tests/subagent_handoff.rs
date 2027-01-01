//! Compile bounded worker briefs, return findings and check that a worker
//! can change evidence but never act for the owner. Each call is a new process.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Local {
    root: PathBuf,
}
impl Drop for Local {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Local {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "prospector-subagent-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self { root }
    }
    fn spawn(&self, args: &[&str], input: &str) -> (bool, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prospector"))
            .args(args)
            .env("PROSPECTOR_WORKSPACES", self.root.join("workspaces"))
            .current_dir(&self.root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }
    fn run(&self, action: &str, input: &Value, ok: bool) -> Value {
        let (success, text) =
            self.spawn(&["decision", action, "--json", "-"], &input.to_string());
        assert_eq!(success, ok, "{action} {input} -> {text}");
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("bad JSON {text}"))
    }
    fn mcp(&self, arguments: &Value) -> Value {
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"prospect_decision","arguments":arguments}});
        let (_, text) = self.spawn(&["mcp"], &format!("{call}\n"));
        let reply: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        reply["result"].clone()
    }
    fn get(&self, view: &Value, id: &str) -> Value {
        self.run(
            "get",
            &json!({"workspace_id":view["workspace_id"],"decision_id":id}),
            true,
        )
    }
}

fn amount(id: &str, n: u64) -> Value {
    json!({"id":id,"text":id,"value":n,"unit":"ms","quality":"exact","source":"Design","quote":format!("{n} ms")})
}

fn fits(id: &str, fact: &str, cap: &str) -> Value {
    json!({"id":id,"label":format!("{fact} fits"),"rule":{"kind":"compare","left":{"fact":fact},"op":"le","right":{"fact":cap}}})
}

/// `cache` has a guessed latency. `api` depends on it. `logo` is unrelated.
fn workspace(ws: &Local) -> Value {
    ws.run("batch", &json!({"operation_id":"start","operations":[
        {"action":"decide","decision_id":"cache","patch":{
            "objective":"Choose the cache.","recommendation":"Use the local cache.",
            "facts":[{"id":"p99","text":"Cache p99","kind":"assumption","value":5,"unit":"ms","quality":"unknown"},amount("cap",10)],
            "checks":[fits("latency","p99","cap")]}},
        {"action":"decide","decision_id":"api","patch":{
            "objective":"Choose the API shape.","recommendation":"Use one endpoint.","depends_on":["cache"]}},
        {"action":"decide","decision_id":"logo","patch":{
            "objective":"Choose the logo.","recommendation":"Use the blue one.",
            "facts":[amount("render",1),amount("render_cap",2)],"checks":[fits("render_ok","render","render_cap")]}},
        {"action":"commit","decision_id":"cache","patch":{"commitment":"Local cache."}},
        {"action":"commit","decision_id":"api","patch":{"commitment":"One endpoint."}},
        {"action":"commit","decision_id":"logo","patch":{"commitment":"Blue."}}
    ]}), true)
}

fn ingest(view: &Value, decision: &str, op: &str, findings: Value) -> Value {
    json!({"action":"ingest_results","workspace_id":view["workspace_id"],"revision":view["revision"],
        "decision_id":decision,"operation_id":op,"worker_id":"scout-1","spike_id":"spike-latency","findings":findings})
}

fn measured(n: u64) -> Value {
    json!({"fact":{"id":"p99","text":"Measured p99","kind":"observed","quote":format!("p99 = {n} ms"),
        "source":"bench.log","as_of":"2026-12-30","value":n,"unit":"ms","quality":"exact"},
        "script_digest":"sha256:9f2c","verification_note":"Three runs."})
}

fn fact<'a>(view: &'a Value, id: &str) -> &'a Value {
    view["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

fn brief<'a>(doc: &'a Value, worker: &str) -> &'a Value {
    doc["document"]["briefs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["worker_id"] == worker)
        .unwrap_or_else(|| panic!("no {worker} in {doc}"))
}

#[test]
fn brief_to_finding_reopens_only_the_affected_commitments() {
    let ws = Local::new();
    let start = workspace(&ws);
    let logo = ws.get(&start, "logo")["decision"].clone();
    let doc = ws.run(
        "compile",
        &json!({"workspace_id":start["workspace_id"],"decision_id":"api","target":"subagents"}),
        true,
    );
    assert_eq!(doc["document"]["format"], "prospector.subagents.v1");
    // Scope covers the decision and its prerequisite. `logo` stays private.
    assert!(!doc.to_string().contains("logo") && !doc.to_string().contains("render"));
    brief(&doc, "decision-api");
    brief(&doc, "decision-cache");
    let check = brief(&doc, "check-cache-latency");
    assert!(check["guardrail"].as_str().unwrap().contains("ADR-0003"));
    assert_eq!(check["scope"]["may_update_facts"], json!(["cap", "p99"]));
    let replay = check["replay"].as_array().unwrap();
    assert_eq!(replay.len(), 1);
    let replayed = ws.run("compare", &replay[0]["request"], true);
    assert_eq!(replayed["result"]["status"], "unresolved");

    // The worker fills in the template it was given.
    let mut callback = check["ingest_results"].clone();
    let findings = callback["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "only the unsupported input is asked for");
    assert_eq!(findings[0]["fact"]["id"], "p99");
    callback["findings"] = json!([measured(14)]);
    let done = ws.run("ingest_results", &callback, true);

    let p99 = fact(&done, "p99");
    assert_eq!(p99["kind"], "observed");
    assert_eq!(p99["quote"], "p99 = 14 ms");
    assert_eq!(
        p99["provenance"],
        json!({"worker_id":"check-cache-latency","spike_id":"latency","script_digest":"sha256:9f2c","verification_note":"Three runs."})
    );
    let impact = &done["impact"];
    assert_eq!(impact["reopened_commitments"], json!(["api", "cache"]));
    assert_eq!(impact["survived_commitments"], json!(["logo"]));
    assert_eq!(impact["unaffected_decisions"], json!(["logo"]));
    assert_eq!(impact["affected_open_decisions"], json!([]));
    let cache = done["updated_checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["decision_id"] == "cache")
        .unwrap();
    assert_eq!(cache["checks"][0]["status"], "failed");
    // The owner's words survive. Only their standing changes.
    assert_eq!(done["decision"]["commitment"], "Local cache.");
    assert_eq!(done["decision"]["status"], "needs_review");
    assert_eq!(ws.get(&start, "logo")["decision"], logo);

    // A lost response is safe to retry. A second worker must reconcile first.
    let again = ws.run("ingest_results", &callback, true);
    assert_eq!(again["replayed"], true);
    assert_eq!(again["revision"], done["revision"]);
    let stale = ws.run(
        "ingest_results",
        &ingest(&start, "cache", "late", json!([measured(9)])),
        false,
    );
    assert_eq!(stale["code"], "stale");

    // The findings survive transfer and can be undone by the owner.
    let portable = ws.run(
        "compile",
        &json!({"workspace_id":start["workspace_id"],"target":"portable"}),
        true,
    );
    let copy = Local::new();
    let loaded = copy.run(
        "import",
        &json!({"operation_id":"copy","legacy":portable["document"]}),
        true,
    );
    assert_eq!(fact(&loaded, "p99")["provenance"], p99["provenance"]);
    let undone = ws.run("undo", &json!({"workspace_id":start["workspace_id"],"revision":done["revision"],"operation_id":"undo"}), true);
    assert_eq!(fact(&undone, "p99")["kind"], "assumption");
    assert_eq!(ws.get(&start, "api")["decision"]["status"], "committed");
}

#[test]
fn unsupported_claims_are_downgraded_by_every_transport() {
    for mcp in [false, true] {
        for (i, patch) in [
            json!({"quote":""}),
            json!({"quote":"  \n"}),
            json!({"source":""}),
            json!({"kind":"derived"}),
        ]
        .into_iter()
        .enumerate()
        {
            for quality in ["exact", "hard_bound", "first_crossing", "above_through"] {
                // One process per quality is slow. Cover every quality once.
                if i != 0 && quality != "exact" {
                    continue;
                }
                let ws = Local::new();
                let start = workspace(&ws);
                let mut finding = measured(7);
                finding["fact"]["quality"] = json!(quality);
                for (k, v) in patch.as_object().unwrap() {
                    finding["fact"][k] = v.clone();
                }
                let body = ingest(&start, "cache", "weak", json!([finding]));
                let out = if mcp {
                    ws.mcp(&body)["structuredContent"].clone()
                } else {
                    ws.run("ingest_results", &body, true)
                };
                assert_eq!(fact(&out, "p99")["kind"], "assumption", "{patch} {out}");
                assert_eq!(fact(&out, "p99")["quality"], "unknown");
                assert_eq!(out["ingested"]["findings"][0]["downgraded"], true);
                assert_eq!(out["decision"]["results"][0]["status"], "unresolved");
            }
        }
    }
}

#[test]
fn facts_shorthand_uses_the_same_rules_over_mcp() {
    let ws = Local::new();
    let start = workspace(&ws);
    let body = |op: &str, fact: Value| {
        json!({"action":"ingest_results","workspace_id":start["workspace_id"],"decision_id":"cache",
            "operation_id":op,"worker_id":"scout-1","facts":[fact]})
    };
    // No kind, quote or source. The interactive normalizer must not invent them.
    let out = ws.mcp(&body("a", json!({"id":"p50","text":"p50 is fine","value":2,"unit":"ms","quality":"exact"})))
        ["structuredContent"]
        .clone();
    assert_eq!(fact(&out, "p50")["kind"], "assumption");
    assert_eq!(fact(&out, "p50")["source"], "");
    let out = ws.mcp(&body("b", measured(7)["fact"].clone()))["structuredContent"].clone();
    assert_eq!(fact(&out, "p99")["kind"], "observed");
    assert_eq!(out["decision"]["results"][0]["status"], "met");
}

#[test]
fn owner_acts_fail_closed_and_save_nothing() {
    let ws = Local::new();
    let start = workspace(&ws);
    let before = ws.get(&start, "cache");
    let base = ingest(&start, "cache", "attack", json!([measured(7)]));
    for (key, value) in [
        ("commitment", json!("Remote cache.")),
        ("priority", json!("Speed.")),
        ("settings", json!({"enabled":true})),
        ("policy", json!({"enabled":true,"require_approval":false})),
        ("patch", json!({"commitment":"Remote cache."})),
        ("patch", Value::Null),
        ("experiment", json!({})),
        ("job_id", json!("job")),
        ("operations", json!([{"action":"commit"}])),
        ("payload", json!({"commitment":"Remote cache."})),
    ] {
        let mut body = base.clone();
        body[key] = value;
        let err = ws.run("ingest_results", &body, false);
        assert_eq!(err["code"], "forbidden", "{key}: {err}");
        let reply = ws.mcp(&body);
        assert_eq!(reply["isError"], true, "{key}: {reply}");
    }
    for (pointer, key) in [
        ("/findings/0", "commitment"),
        ("/findings/0/fact", "policy"),
        ("/findings/0/fact", "provenance"),
    ] {
        let mut body = base.clone();
        body.pointer_mut(pointer).unwrap()[key] = json!({"worker_id":"owner"});
        ws.run("ingest_results", &body, false);
    }
    // No other action can carry a worker payload.
    let mut commit = base.clone();
    commit["action"] = json!("commit");
    commit["patch"] = json!({"commitment":"Remote cache."});
    ws.run("commit", &commit, false);
    for key in ["decision_id", "findings", "revision"] {
        let mut body = base.clone();
        body.as_object_mut().unwrap().remove(key);
        ws.run("ingest_results", &body, false);
    }
    let mut anonymous = base.clone();
    anonymous.as_object_mut().unwrap().remove("worker_id");
    anonymous.as_object_mut().unwrap().remove("spike_id");
    ws.run("ingest_results", &anonymous, false);

    assert_eq!(ws.get(&start, "cache"), before);
}

#[test]
fn weak_or_out_of_scope_findings_cannot_displace_evidence() {
    let ws = Local::new();
    let start = workspace(&ws);
    let refuse = |fact: Value, needle: &str| {
        let err = ws.run(
            "ingest_results",
            &ingest(&start, "cache", "x", json!([{"fact":fact}])),
            false,
        );
        assert!(err["error"].as_str().unwrap().contains(needle), "{err}");
    };
    refuse(json!({"id":"cap","text":"No limit","value":99,"unit":"ms"}), "cannot replace quoted");
    refuse(json!({"id":"new","text":"No limit","supersedes":"cap"}), "cannot replace quoted");
    refuse(amount("render", 9), "outside decision");
    // Returning a brief's unfilled template is refused as well.
    let doc = ws.run(
        "compile",
        &json!({"workspace_id":start["workspace_id"],"decision_id":"api","target":"subagents"}),
        true,
    );
    ws.run("ingest_results", &brief(&doc, "decision-api")["ingest_results"], false);

    let gone = ws.run("withdraw", &json!({"workspace_id":start["workspace_id"],"revision":start["revision"],
        "decision_id":"cache","operation_id":"w","patch":{"withdraw":["p99"]}}), true);
    let err = ws.run(
        "ingest_results",
        &ingest(&gone, "cache", "revive", json!([measured(7)])),
        false,
    );
    assert!(err["error"].as_str().unwrap().contains("withdrawn"));
}

#[test]
fn dated_conflicts_are_reported_with_both_sources() {
    let ws = Local::new();
    let start = workspace(&ws);
    let first = ws.run(
        "ingest_results",
        &ingest(&start, "cache", "one", json!([measured(7)])),
        true,
    );
    assert_eq!(first["conflicts"], json!([]));
    let mut other = measured(12);
    other["fact"]["id"] = json!("p99-prod");
    other["fact"]["source"] = json!("prod.log");
    other["fact"]["as_of"] = json!("2026-12-31");
    other["fact"]["conflicts_with"] = json!(["p99"]);
    let second = ws.run(
        "ingest_results",
        &ingest(&first, "cache", "two", json!([other])),
        true,
    );
    assert_eq!(
        second["conflicts"],
        json!([[
            {"fact_id":"p99","as_of":"2026-12-30","source":"bench.log"},
            {"fact_id":"p99-prod","as_of":"2026-12-31","source":"prod.log"}
        ]])
    );
}

fn logo_finding(n: u64) -> Value {
    json!({"fact":{"id":"render","text":"Measured render","kind":"observed","quote":format!("render = {n} ms"),
        "source":"render.log","value":n,"unit":"ms","quality":"exact"}})
}

fn batch(view: &Value, op: &str, steps: Value) -> Value {
    json!({"action":"batch","workspace_id":view["workspace_id"],"revision":view["revision"],"operation_id":op,"operations":steps})
}

#[test]
fn parallel_callbacks_on_disjoint_decisions_both_save() {
    let ws = Local::new();
    let start = workspace(&ws);
    let briefed = start["revision"].as_u64().unwrap();
    let first = ws.run(
        "ingest_results",
        &ingest(&start, "cache", "one", json!([measured(7)])),
        true,
    );
    assert!(first.get("rebased_from_revision").is_none());
    let callback = ingest(&start, "logo", "two", json!([logo_finding(3)]));
    let second = ws.run("ingest_results", &callback, true);
    assert_eq!(second["rebased_from_revision"], briefed);
    assert_eq!(second["revision"], briefed + 2);
    // The first worker's finding survives and only `logo` reopens here.
    assert_eq!(fact(&second, "p99")["value"], 7.0);
    assert_eq!(second["impact"]["reopened_commitments"], json!(["logo"]));
    assert_eq!(second["updated_checks"][0]["decision_id"], "logo");
    assert_eq!(second["updated_checks"][0]["checks"][0]["status"], "failed");
    let again = ws.run("ingest_results", &callback, true);
    assert_eq!(again["replayed"], true);
    assert_eq!(again["revision"], second["revision"]);

    // A revision the workspace has not reached is never rebased.
    let mut early = ingest(&second, "logo", "early", json!([logo_finding(1)]));
    early["revision"] = json!(briefed + 9);
    assert_eq!(ws.run("ingest_results", &early, false)["code"], "stale");
}

#[test]
fn a_changed_decision_prerequisite_or_fact_stays_stale() {
    let ws = Local::new();
    let start = workspace(&ws);
    let refuse = |decision: &str, op: &str, finding: Value| {
        let before = ws.get(&start, decision);
        let err = ws.run("ingest_results", &ingest(&start, decision, op, json!([finding])), false);
        assert_eq!(err["code"], "stale", "{decision} {op}: {err}");
        assert_eq!(err["current_revision"], before["revision"]);
        assert_eq!(ws.get(&start, decision), before);
    };
    let fresh = |id: &str| json!({"fact":{"id":id,"text":"Note","quote":"note","source":"n.log"}});
    ws.run(
        "ingest_results",
        &ingest(&start, "cache", "one", json!([measured(7), fresh("shared")])),
        true,
    );
    refuse("cache", "same", fresh("other"));
    refuse("api", "downstream", fresh("other"));
    // `logo` is untouched, but these facts are not.
    refuse("logo", "fact", fresh("shared"));
    for key in ["supersedes", "conflicts_with"] {
        let mut linked = fresh("other");
        linked["fact"][key] = if key == "supersedes" { json!("p99") } else { json!(["p99"]) };
        refuse("logo", key, linked);
    }
}

#[test]
fn indirect_changes_since_the_brief_stay_stale() {
    let edit = |ws: &Local, view: &Value, action: &str, extra: Value| {
        let mut body = json!({"workspace_id":view["workspace_id"],"revision":view["revision"],"operation_id":format!("{action}-{}", view["revision"])});
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        ws.run(action, &body, true)
    };
    let note = json!([{"fact":{"id":"note","text":"Note","quote":"note","source":"n.log"}}]);
    let logo = |view: &Value| ingest(view, "logo", "late", note.clone());

    // Changing the focus edits nothing.
    let ws = Local::new();
    let start = workspace(&ws);
    edit(&ws, &start, "focus", json!({"decision_id":"logo"}));
    ws.run("ingest_results", &logo(&start), true);

    // A workspace policy applies to every decision.
    let ws = Local::new();
    let start = workspace(&ws);
    edit(&ws, &start, "policy", json!({"decision_id":"cache","policy":{"enabled":false,"require_approval":true}}));
    assert_eq!(ws.run("ingest_results", &logo(&start), false)["code"], "stale");

    // Undo removes the commitment this worker was briefed on.
    let ws = Local::new();
    let start = workspace(&ws);
    edit(&ws, &start, "undo", json!({}));
    assert_eq!(ws.run("ingest_results", &logo(&start), false)["code"], "stale");

    // Another decision now holds a rival to the evidence being replaced.
    let ws = Local::new();
    let start = workspace(&ws);
    let mut rival = amount("render-2", 9);
    rival["supersedes"] = json!("render");
    edit(&ws, &start, "decide", json!({"decision_id":"cache","patch":{"facts":[rival]}}));
    assert_eq!(ws.run("ingest_results", &logo(&start), false)["code"], "stale");
}

#[test]
fn a_batch_saves_several_callbacks_atomically() {
    for mcp in [false, true] {
        let ws = Local::new();
        let start = workspace(&ws);
        let briefed = start["revision"].as_u64().unwrap();
        // Callbacks can be pasted unchanged, with their own IDs and revision.
        let good = [
            ingest(&start, "cache", "one", json!([measured(7)])),
            ingest(&start, "logo", "two", json!([logo_finding(3)])),
        ];
        let before = ws.get(&start, "cache");
        let run = |body: &Value, ok: bool| {
            if mcp {
                let reply = ws.mcp(body);
                assert_eq!(reply["isError"], !ok, "{reply}");
                reply
            } else {
                ws.run("batch", body, ok)
            }
        };
        for (key, value) in [
            ("commitment", json!("Remote cache.")),
            ("policy", json!({"enabled":true,"require_approval":false})),
            ("patch", json!({"commitment":"Remote cache."})),
        ] {
            let mut bad = good[1].clone();
            bad[key] = value;
            let err = run(&batch(&start, key, json!([good[0], bad])), false);
            assert!(err.to_string().contains("forbidden"), "{key}: {err}");
            assert!(err.to_string().contains("step 1"), "{key}: {err}");
        }
        let twice = ingest(&start, "cache", "again", json!([measured(9)]));
        let err = run(&batch(&start, "twice", json!([good[0], twice])), false);
        assert!(err.to_string().contains("already reported 'p99'"), "{err}");
        assert_eq!(ws.get(&start, "cache"), before);

        let reply = run(&batch(&start, "both", json!(good)), true);
        let out = if mcp { &reply["structuredContent"] } else { &reply };
        assert_eq!(out["revision"], briefed + 2, "{out}");
        for (i, id) in ["cache", "logo"].into_iter().enumerate() {
            assert_eq!(out["steps"][i]["action"], "ingest_results");
            assert_eq!(out["steps"][i]["ingested"]["decision_id"], id);
        }
        assert_eq!(out["steps"][1]["impact"]["reopened_commitments"], json!(["logo"]));
        let cache = ws.get(&start, "cache");
        assert_eq!(fact(&cache, "p99")["provenance"]["worker_id"], "scout-1");
        assert_eq!(cache["decision"]["commitment"], "Local cache.");
    }
}

#[test]
fn batched_callbacks_check_their_own_workspace_and_revision() {
    let ws = Local::new();
    let start = workspace(&ws);
    let now = ws.run(
        "ingest_results",
        &ingest(&start, "cache", "one", json!([measured(7)])),
        true,
    );
    let late = ingest(&start, "cache", "late", json!([measured(9)]));
    let err = ws.run("batch", &batch(&now, "a", json!([late])), false);
    assert!(err["error"].as_str().unwrap().contains("Another client changed"), "{err}");
    let mut foreign = ingest(&now, "logo", "x", json!([logo_finding(3)]));
    foreign["workspace_id"] = json!("0123456789abcdef0123456789abcdef");
    let err = ws.run("batch", &batch(&now, "b", json!([foreign])), false);
    assert!(err["error"].as_str().unwrap().contains("different workspace"), "{err}");
    let logo = ingest(&start, "logo", "two", json!([logo_finding(3)]));
    let out = ws.run("batch", &batch(&now, "c", json!([logo])), true);
    assert_eq!(out["steps"][0]["rebased_from_revision"], start["revision"]);
}

#[test]
fn clients_can_discover_the_handoff() {
    let ws = Local::new();
    let (ok, help) = ws.spawn(&["decision", "help"], "");
    assert!(ok && help.contains("ingest_results") && help.contains("\"subagents\"") && help.contains("[{fact,"));
    let (_, text) = ws.spawn(&["mcp"], "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n");
    let reply: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    let tool = reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "prospect_decision")
        .unwrap();
    let props = &tool["inputSchema"]["properties"];
    assert!(props["action"]["enum"].as_array().unwrap().contains(&json!("ingest_results")));
    assert!(props["target"]["enum"].as_array().unwrap().contains(&json!("subagents")));
    for key in ["worker_id", "spike_id", "findings"] {
        assert!(props[key].is_object(), "{key}");
    }
    let (ok, demo) = ws.spawn(&["demo", "--target", "subagents"], "");
    assert!(ok && demo.contains("## Module brief:") && demo.contains("ingest_results"));
}
