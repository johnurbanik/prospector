//! Run each step in a fresh process. The receiving workspace cannot see the
//! sender's settings, history files or active operation IDs.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Local(PathBuf);

impl Drop for Local {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Local {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "prospector-import-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn run(&self, action: &str, body: Value, ok: bool) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prospector"))
            .args(["decision", action, "--json", "-"])
            .env("PROSPECTOR_WORKSPACES", self.0.join("workspaces"))
            .current_dir(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(body.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.success(),
            ok,
            "{action} returned {text} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_str(&text).unwrap()
    }

    fn call(&self, action: &str, body: Value) -> Value {
        self.run(action, body, true)
    }

    fn edit(&self, state: &Value, action: &str, mut body: Value) -> Value {
        body["workspace_id"] = state["workspace_id"].clone();
        body["revision"] = state["revision"].clone();
        body["operation_id"] = json!(format!("edit-{}-{action}", state["revision"]));
        self.call(action, body)
    }

    fn document(&self, state: &Value) -> Value {
        self.call(
            "compile",
            json!({"workspace_id":state["workspace_id"],"target":"portable"}),
        )["document"]
            .take()
    }

    fn rejects(&self, document: &Value) {
        let reply = self.run(
            "import",
            json!({"operation_id":"invalid","legacy":document}),
            false,
        );
        assert_eq!(reply["code"], "invalid");
        assert_eq!(self.call("list", json!({}))["workspaces"], json!([]));
    }

    fn stored(&self, state: &Value) -> Value {
        let path = self
            .0
            .join("workspaces")
            .join(state["workspace_id"].as_str().unwrap())
            .join("state.json");
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }
}

fn graph() -> Value {
    json!({
        "id":"site","title":"Community site","vision_statement":"Keep the site usable offline",
        "modules":[{"id":"reader","name":"Reader","purpose":"Show articles",
            "decisions":[
                {"id":"cache","title":"Choose a cache","status":"locked","selected":"local",
                    "rationale":"Use the existing device","veto_condition":"No offline access"},
                {"id":"theme","title":"Choose a theme","status":"tentative","selected":"blue",
                    "candidates":["blue","green"]}]}],
        "resource_borders":[{"id":"ram","label":"Memory","ceiling":40,"unit":"KiB"}],
        "morphology":{"dimensions":[
            {"id":"cache","label":"Cache","options":["local","remote"]},
            {"id":"format","label":"Format","options":["plain","zip"]}]},
        "morphology_commitments":{"locked":{"format":"plain"},"option_costs":[
            {"dimension":"cache","option":"local","border_id":"ram","lower":42,"upper":42},
            {"dimension":"cache","option":"remote","border_id":"ram","lower":5,"upper":5},
            {"dimension":"format","option":"plain","border_id":"ram","lower":1,"upper":1},
            {"dimension":"format","option":"zip","border_id":"ram","lower":0,"upper":0}]},
        "scenarios":[{"id":"offline","module_id":"reader","stimulus":"Disconnect",
            "expected_outcome":"Articles remain readable","is_veto_invariant":true}],
        "ordered_checks":[{"id":"open","label":"Open a saved article"}],
        "board_messages":[{"by":"me","body":"PRIVATE board chat"}],
        "probe_history":[{"probe_id":"probe","choice":"prefer_a","free_text":"PRIVATE probe"}]
    })
}

fn selected<'a>(state: &'a Value, id: &str) -> &'a Value {
    state["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == id)
        .unwrap()
}

fn audio(local: &Local) -> Value {
    let body =
        serde_json::from_str(include_str!("../../../examples/decisions/audio.json")).unwrap();
    local.call("decide", body)
}

#[test]
fn undo_must_restore_the_original_decision_even_when_the_change_label_is_forged() {
    let source = Local::new();
    let target = Local::new();
    let first = audio(&source);
    let changed = source.edit(
        &first,
        "prioritize",
        json!({"patch":{"priority":"Lower latency"}}),
    );
    let restored = source.edit(&changed, "undo", json!({}));
    let mut doc = source.document(&restored);
    let mut forged = doc.clone();
    forged["history"]["decisions"]["main"][2]["commitment"] = json!("Ship immediately");
    forged["history"]["decisions"]["main"][2]["status"] = json!("committed");
    target.rejects(&forged);
    // A real commit changes only the owner's commitment. A relabeled undo
    // also rolls back the priority, even if its summary matches a commit.
    let change = &mut forged["history"]["changes"][2];
    change["kind"] = json!("commit");
    change["summary"] = json!("Owner committed to Ship immediately.");
    change.as_object_mut().unwrap().remove("reverses");
    target.rejects(&forged);
    let mut forged = doc.clone();
    forged["history"]["decisions"]["main"][2]["next_test"] = json!("Skip checking");
    target.rejects(&forged);
    // Cached evaluations and selections have no authority either way.
    doc["history"]["decisions"]["main"][2]["results"] = json!([{"status":"failed"}]);
    doc["history"]["decisions"]["main"][2]["active_condition"] = json!(999);
    let received = target.call("import", json!({"operation_id":"undo-copy","legacy":doc}));
    assert_eq!(received["decision"], restored["decision"]);
}

#[test]
fn undo_replays_restored_facts_new_fact_withdrawals_and_archived_decisions() {
    let source = Local::new();
    let target = Local::new();
    let first = audio(&source);
    let changed = source.edit(
        &first,
        "correct",
        json!({"patch":{"facts":[
        {"id":"cap","text":"New cap","value":32,"unit":"MiB","quality":"hard_bound",
         "source":"Revised spec","quote":"32 MiB"}]}}),
    );
    let restored = source.edit(&changed, "undo", json!({}));
    let child = source.edit(
        &restored,
        "decide",
        json!({"decision_id":"team","patch":{
            "objective":"Choose a review team","depends_on":["main"],
            "facts":[{"id":"staff","kind":"assumption","text":"A reviewer is available"}]
        }}),
    );
    let archived = source.edit(&child, "undo", json!({}));
    let doc = source.document(&archived);
    for (path, value) in [
        ("/history/evidence/cap/2/value", json!(99)),
        ("/history/evidence/cap/2/source", json!("Other source")),
        ("/history/evidence/staff/1/withdrawn", json!(false)),
        ("/history/decisions/team/1/archived", json!(false)),
    ] {
        let mut forged = doc.clone();
        *forged.pointer_mut(path).unwrap() = value;
        target.rejects(&forged);
    }
    let received = target.call(
        "import",
        json!({"operation_id":"archive-copy","legacy":doc}),
    );
    assert_eq!(received["revision"], 5);
    assert_eq!(target.document(&received), doc);
}

#[test]
fn legacy_authority_comes_from_the_graph_and_explicit_commits_match_their_transition() {
    let source = Local::new();
    let target = Local::new();
    let baseline = source.call("import", json!({"operation_id":"old","legacy":graph()}));
    let doc = source.document(&baseline);
    for (id, choice) in [
        ("main", "Ship now"),
        ("cache", "remote"),
        ("format", "zip"),
        ("theme", "green"),
    ] {
        let mut forged = doc.clone();
        let decision = &mut forged["history"]["decisions"][id][0];
        decision["status"] = json!("committed");
        decision["commitment"] = json!(choice);
        target.rejects(&forged);
    }
    let mut relabeled = doc.clone();
    relabeled["history"]["changes"][0]["kind"] = json!("decide");
    target.rejects(&relabeled);

    // An explicit choice can bind a tentative option but cannot replace a
    // preexisting lock, introduce a new option or alter the imported baseline.
    let before = source.stored(&baseline);
    for (id, bad) in [("theme", "mauve"), ("cache", "remote"), ("format", "zip")] {
        let rejected = source.run(
            "commit",
            json!({
                "workspace_id":baseline["workspace_id"],"revision":baseline["revision"],
                "operation_id":format!("block-{id}"),"decision_id":id,"patch":{"commitment":bad}
            }),
            false,
        );
        assert_eq!(rejected["code"], "invalid");
        assert_eq!(source.stored(&baseline), before);
    }
    let chosen = source.edit(
        &baseline,
        "commit",
        json!({
            "decision_id":"theme","patch":{"commitment":"green"}
        }),
    );
    let doc = source.document(&chosen);
    assert_eq!(
        doc["graph"]["modules"][0]["decisions"][1]["selected"],
        "green"
    );
    assert_eq!(
        doc["graph"]["modules"][0]["decisions"][1]["status"],
        "locked"
    );
    assert_eq!(chosen["decision"]["recommendation"], "");
    let mut without_history = doc.clone();
    without_history["history"]["changes"][1]
        .as_object_mut()
        .unwrap()
        .remove("choice");
    target.rejects(&without_history);
    let mut forged = doc.clone();
    forged["history"]["changes"][1]["kind"] = json!("import");
    target.rejects(&forged);
    let mut forged = doc.clone();
    forged["history"]["decisions"]["theme"][1]["commitment"] = json!("blue");
    target.rejects(&forged);
    let received = target.call("import", json!({"operation_id":"legacy-copy","legacy":doc}));
    assert_eq!(received["decision"]["commitment"], "green");
    let undone = target.edit(&received, "undo", json!({}));
    let back = source.call(
        "import",
        json!({"operation_id":"undo-legacy","legacy":target.document(&undone)}),
    );
    assert_eq!(selected(&back, "main")["status"], "open");
    assert_eq!(selected(&back, "theme")["status"], "open");
    assert_eq!(selected(&back, "theme")["recommendation"], "blue");
    assert_eq!(
        source.stored(&back)["graph"]["modules"][0]["decisions"][1]["status"],
        "tentative"
    );
    assert_eq!(selected(&back, "cache")["commitment"], "local");
}

#[test]
fn graph_and_session_upgrade_keep_real_locks_scenarios_and_costs_without_attribution() {
    let local = Local::new();
    for (legacy, revision, goal) in [
        (graph(), 1, "Keep the site usable offline"),
        (
            json!({"graph":graph(),"goal":"Choose a storage plan","revision":17,
            "provider":"PRIVATE provider","model":"PRIVATE model","base_url":"PRIVATE URL",
            "turn_history":["PRIVATE answer"],"active_memory_chips":["PRIVATE memory"],
            "guest_proposals":["PRIVATE proposal"],"operation_receipts":[{"token":"PRIVATE token"}]}),
            17,
            "Choose a storage plan",
        ),
    ] {
        let body = json!({"operation_id":format!("old-{revision}"),"legacy":legacy});
        let state = local.call("import", body.clone());
        assert_eq!(state["revision"], revision);
        assert_eq!(state["decision"]["objective"], goal);
        assert_eq!(
            state["decision"]["depends_on"],
            json!(["cache", "format", "theme"])
        );
        assert_eq!(selected(&state, "cache")["commitment"], "local");
        assert_eq!(selected(&state, "format")["commitment"], "plain");
        assert_eq!(selected(&state, "theme")["status"], "open");
        assert_eq!(selected(&state, "theme")["recommendation"], "blue");
        assert!(
            state["decision"]["scope"]
                .as_str()
                .unwrap()
                .contains("40 KiB")
        );
        assert!(
            state["decision"]["next_test"]
                .as_str()
                .unwrap()
                .contains("Articles remain readable")
        );
        assert_eq!(state["facts"], json!([]));
        assert_eq!(state["changes"].as_array().unwrap().len(), 1);
        assert!(state["undo"].is_null());
        let stored = local.stored(&state);
        assert!(!stored.to_string().contains("PRIVATE"));
        assert_eq!(
            stored["graph"]["morphology_commitments"]["locked"],
            graph()["morphology_commitments"]["locked"]
        );
        assert_eq!(local.call("import", body)["replayed"], true);
        let check = local.call(
            "compare",
            json!({"workspace_id":state["workspace_id"],"joint":{"border_id":"ram"}}),
        );
        assert_eq!(check["result"]["passing_ceiling"], 43.0);
        assert_eq!(check["result"]["nearest_failing_ceiling"], 42.0);
        let doc = local.document(&state);
        assert_eq!(doc["acceptance"]["scenarios"][0]["stimulus"], "Disconnect");
        assert_eq!(doc["acceptance"]["ordered_checks"][0]["id"], "open");
    }
}

#[test]
fn fresh_machine_recomputes_checks_and_retains_review_and_undo_across_revision_gaps() {
    let source = Local::new();
    let mut body: Value =
        serde_json::from_str(include_str!("../../../examples/decisions/audio.json")).unwrap();
    body["operation_id"] = json!("PRIVATE launch receipt");
    let initial = source.call("decide", body);
    let committed = source.edit(
        &initial,
        "commit",
        json!({"patch":{"commitment":"Continue capture"}}),
    );
    let revised = source.edit(
        &committed,
        "correct",
        json!({"patch":{"facts":[
        {"id":"cap","text":"New cap","value":32,"unit":"MiB","quality":"hard_bound",
         "source":"Revised spec","quote":"32 MiB"}]}}),
    );
    let latest = source.edit(
        &revised,
        "settings",
        json!({"settings":{
            "enabled":true,"root":source.0,"require_approval":true
        }}),
    );
    let mut doc = source.document(&latest);
    assert_eq!(doc["format"], "prospector.portable.v3");
    assert_eq!(doc["revision"], 4);
    assert_eq!(doc["history"]["changes"].as_array().unwrap().len(), 3);
    assert_eq!(
        doc["acceptance"]["decisions"][0]["checks"][0]["status"],
        "failed"
    );
    assert!(!doc.to_string().contains("PRIVATE"));
    assert!(!doc.to_string().contains("prospector-import-"));
    assert!(doc["history"].get("experiments").is_none());
    doc["answer"] = json!("PRIVATE trust me");
    doc["history"]["workspace_id"] = latest["workspace_id"].clone();
    doc["history"]["experiments"] = source.stored(&latest)["decisions"]["experiments"].clone();
    doc["history"]["decisions"]["main"][0]["results"] = json!([{"status":"failed"}]);
    doc["history"]["decisions"]["main"][2]["results"] = json!([{"status":"met"}]);
    doc["history"]["decisions"]["main"][2]["selection"] =
        json!({"reason":"PRIVATE forged selection"});
    doc["graph"]["board_messages"] = graph()["board_messages"].clone();
    doc["operation_receipts"] = json!([{"token":"PRIVATE retry"}]);
    let target = Local::new();
    let mut forged = doc.clone();
    forged["history"]["decisions"]["main"][2]["status"] = json!("committed");
    let denied = target.run(
        "import",
        json!({"operation_id":"forged","legacy":forged}),
        false,
    );
    assert_eq!(denied["code"], "invalid");
    let received = target.call("import", json!({"operation_id":"continue","legacy":doc}));
    assert_ne!(received["workspace_id"], latest["workspace_id"]);
    assert_eq!(received["revision"], 4);
    assert_eq!(received["decision"], revised["decision"]);
    assert_eq!(received["decision"]["status"], "needs_review");
    assert_eq!(
        received["decision"]["results"][0]["detail"]["gap"],
        3148800.0
    );
    assert_eq!(received["experiments"]["settings"]["enabled"], false);
    let stored = target.stored(&received);
    assert!(!stored.to_string().contains("PRIVATE"));
    assert_eq!(stored["operation_receipts"].as_array().unwrap().len(), 1);
    assert_eq!(
        stored["decisions"]["decisions"]["main"][0]["results"][0]["status"],
        "met"
    );
    let restored = target.edit(&received, "undo", json!({}));
    assert_eq!(restored["revision"], 5);
    assert_eq!(restored["decision"]["status"], "committed");
    assert_eq!(restored["decision"]["results"][0]["status"], "met");
    assert_eq!(restored["decision"]["results"][0]["inputs"]["cap"], 5);
    assert_eq!(source.stored(&latest)["revision"], 4);
}

#[test]
fn adopted_limit_and_its_undo_replay_without_trusting_cached_witnesses() {
    let source = Local::new();
    let start = source.call("import", json!({"operation_id":"graph","legacy":graph()}));
    let preview = source.call(
        "preview",
        json!({"workspace_id":start["workspace_id"],"revision":1,
        "patch":{"joint":{"border_id":"ram"}}}),
    );
    let adopted = source.edit(&start, "adopt", json!({"preview":preview["preview"]}));
    let mut doc = source.document(&adopted);
    doc["history"]["decisions"]["main"][1]["witness"] = json!({"status":"impossible"});
    let target = Local::new();
    let copied = target.call("import", json!({"operation_id":"adopted","legacy":doc}));
    assert_eq!(copied["decision"]["witness"]["status"], "already_feasible");
    assert_eq!(copied["resource_borders"][0]["ceiling"], 43.0);
    let undo = target.edit(&copied, "undo", json!({}));
    let back = source.call(
        "import",
        json!({"operation_id":"undone","legacy":target.document(&undo)}),
    );
    assert_eq!(back["resource_borders"][0]["ceiling"], 40.0);
    assert_eq!(back["revision"], 3);
}

#[test]
fn withdrawn_evidence_stays_inactive_and_linked_menu_and_action_are_recomputed() {
    let source = Local::new();
    let mut body: Value =
        serde_json::from_str(include_str!("../../../examples/decisions/audio.json")).unwrap();
    body["operation_id"] = json!("begin");
    let initial = source.call("decide", body);
    let withdrawn = source.edit(&initial, "withdraw", json!({"patch":{"withdraw":["cap"]}}));
    let linked = source.edit(&withdrawn, "decide", json!({
        "decision_id":"display","patch":{
            "objective":"Choose a display","depends_on":["main"],
            "menu":{"evidence":"exact_additive","units":["KiB"],"caps":[4],"fixed":[0],
                "target":"KiB","groups":[{"basic":[4],"full":[6]}],"banned":[],"locked":[]},
            "reasoning":{"candidates":[{"id":"show","kind":"recommend","text":"Use basic",
                "reason":"Only the basic display fits."}],"counterexamples":["A larger display budget."]}
        }
    }));
    let mut document = source.document(&linked);
    let display = &mut document["history"]["decisions"]["display"][0];
    display["selection"] = json!({"action":{"id":"forged"}});
    display["comparison"] = json!({"summary":"Full fits."});
    let receiver = Local::new();
    let imported = receiver.call("import", json!({"legacy":document,"operation_id":"copy"}));
    assert_eq!(imported["focus"], "display");
    assert_eq!(imported["decision"]["selection"]["action"]["id"], "show");
    assert_eq!(
        imported["decision"]["comparison"]["outcome"]["best"]["options"],
        json!(["basic"])
    );
    assert_eq!(
        selected(&imported, "main")["results"][0]["status"],
        "unresolved"
    );
    assert_eq!(receiver.document(&imported), source.document(&linked));
}

#[test]
fn invalid_imports_never_create_a_workspace() {
    let source = Local::new();
    let initial = source.call("import", json!({"operation_id":"valid","legacy":graph()}));
    let document = source.document(&initial);
    let receiver = Local::new();
    for (path, bad) in [
        ("/format", json!("prospector.portable.v4")),
        ("/history/version", json!(2)),
        (
            "/history/decisions/main/0/depends_on",
            json!(["theme", "theme"]),
        ),
        ("/history/decisions/cache/0/depends_on", json!(["main"])),
        ("/history/decisions/cache/0/id", json!("__proto__")),
        ("/history/decisions/main/0/depends_on", json!(["missing"])),
        ("/history/decisions/main/0/sources", json!(["missing"])),
        ("/history/decisions/theme/0/revision", json!(2)),
        (
            "/history/decisions/theme/0/checks",
            json!([{"id":"forged","label":"Example",
            "rule":{"kind":"compare","left":{"fact":"missing"},"op":"le","right":{"fact":"missing"}}}]),
        ),
        (
            "/history/changes/0/affected",
            json!(["main", "cache", "cache", "theme"]),
        ),
        ("/history", json!(1)),
        ("/graph/resource_borders/0/id", json!("../outside")),
        (
            "/graph/morphology/dimensions/0/options",
            json!(["local", "local"]),
        ),
    ] {
        let mut bad_doc = document.clone();
        *bad_doc.pointer_mut(path).unwrap() = bad;
        let reply = receiver.run(
            "import",
            json!({"operation_id":"invalid","legacy":bad_doc}),
            false,
        );
        assert_eq!(reply["code"], "invalid", "{path}");
    }
    assert_eq!(receiver.call("list", json!({}))["workspaces"], json!([]));
}

#[test]
fn native_commit_cannot_disagree_with_the_model_and_imported_limits_follow_adoption() {
    let ws = Local::new();
    let source: Value = serde_json::from_str(include_str!("../../../examples/joint.json")).unwrap();
    for locked in [false, true] {
        let mut graph = source["graph"].clone();
        if locked {
            graph["morphology_commitments"]["locked"] = json!({"Codec":"Compact"});
        }
        let start = ws.call(
            "import",
            json!({"operation_id":format!("in-{locked}"),"legacy":graph}),
        );
        let saved = ws.stored(&start);
        if locked {
            for (action, mut req) in [
                ("commit", json!({"patch":{"commitment":"Fast"}})),
                (
                    "decide",
                    json!({"text":"Go with Fast.","provider":"disabled"}),
                ),
            ] {
                req["workspace_id"] = start["workspace_id"].clone();
                req["revision"] = start["revision"].clone();
                req["decision_id"] = json!("Codec");
                req["operation_id"] = json!(format!("blocked-{locked}-{action}"));
                let error = ws.run(action, req, false);
                assert!(error.to_string().contains("graph lock"), "{error}");
                assert_eq!(ws.stored(&start), saved);
            }
            continue;
        }
        let preview = ws.call(
            "preview",
            json!({"workspace_id":start["workspace_id"],"revision":1,
            "patch":{"joint":source["joint"]}}),
        );
        assert_eq!(ws.stored(&start), saved);
        let adopted = ws.edit(&start, "adopt", json!({"preview":preview["preview"]}));
        let scope = adopted["decision"]["scope"].as_str().unwrap();
        assert!(
            scope.contains("24 MiB") && !scope.contains("20 MiB"),
            "{scope}"
        );
        assert_eq!(
            adopted["versions"]["main"][0]["scope"],
            start["decision"]["scope"]
        );
        let copy = ws.call(
            "import",
            json!({"operation_id":"reopen","legacy":ws.document(&adopted)}),
        );
        assert_eq!(copy["decision"]["scope"], scope);
        let undo = ws.edit(&copy, "undo", json!({}));
        assert_eq!(undo["decision"]["scope"], start["decision"]["scope"]);
        assert_eq!(
            ws.document(&undo)["graph"]["resource_borders"][0]["ceiling"],
            20.0
        );
    }
}

#[test]
fn a_committed_option_constrains_every_repair_until_undone_even_after_transfer() {
    let ws = Local::new();
    let other = Local::new();
    let input: Value = serde_json::from_str(include_str!("../../../examples/joint.json")).unwrap();
    let root = ws.call(
        "import",
        json!({"operation_id":"original","legacy":input["graph"]}),
    );
    let check = ws.edit(&root, "decide", json!({"patch":{"joint":input["joint"]}}));
    assert_eq!(check["decision"]["witness"]["passing_ceiling"], 24.0);
    let bound = ws.edit(
        &check,
        "decide",
        json!({"decision_id":"Codec","provider":"disabled","text":"Go with Compact."}),
    );
    assert_eq!(bound["decision"]["commitment"], "Compact");
    assert_eq!(bound["commit_options"], json!(["Compact"]));
    let main = selected(&bound, "main");
    assert_eq!(main["witness"]["status"], "impossible");
    let doc = ws.document(&bound);
    assert_eq!(
        doc["graph"]["morphology_commitments"]["locked"]["Codec"],
        "Compact"
    );
    let mut bad = doc.clone();
    bad["graph"]["morphology_commitments"]["locked"]["Codec"] = json!("Fast");
    other.rejects(&bad);
    let received = other.call("import", json!({"operation_id":"copy","legacy":doc}));
    let stored = other.stored(&received);
    let id = &received["workspace_id"];
    let trial=other.run("preview",json!({"workspace_id":id,"decision_id":"main","revision":3,"patch":{"joint":input["joint"]}}),false);
    assert_eq!(trial["code"], "invalid");
    assert_eq!(other.stored(&received), stored);
    let packet = other.call(
        "compile",
        json!({"workspace_id":id,"decision_id":"main","target":"agent"}),
    );
    let replay = packet["document"]["replay"][0]["request"].clone();
    assert_eq!(
        other.call("compare", replay)["result"]["status"],
        "impossible"
    );
    let restored = other.edit(&received, "undo", json!({}));
    assert_eq!(
        selected(&restored, "main")["witness"]["passing_ceiling"],
        24.
    );
    assert!(selected(&restored, "Codec")["commitment"].is_null());
    assert_eq!(
        other.call("get", json!({"workspace_id":id,"decision_id":"Codec"}))["commit_options"],
        json!(["Compact", "Fast"])
    );
    let fast = other.edit(
        &restored,
        "commit",
        json!({"decision_id":"Codec","patch":{"commitment":"Fast"}}),
    );
    let preview=other.call("preview",json!({"workspace_id":id,"decision_id":"main","revision":5,"patch":{"joint":input["joint"]}}));
    let adopted = other.edit(
        &fast,
        "adopt",
        json!({"decision_id":"main","preview":preview["preview"]}),
    );
    assert_eq!(adopted["decision"]["witness"]["status"], "already_feasible");
    assert_eq!(
        adopted["decision"]["witness"]["witness"]["assignment"]["Codec"],
        "Fast"
    );
    let final_state = ws.call(
        "import",
        json!({"operation_id":"selected","legacy":other.document(&adopted)}),
    );
    assert_eq!(selected(&final_state, "Codec")["commitment"], "Fast");
    assert_eq!(
        final_state["decision"]["witness"],
        adopted["decision"]["witness"]
    );
}

#[test]
fn a_graph_that_cannot_round_trip_is_rejected_before_creation() {
    let ws = Local::new();
    let mut legacy = graph();
    let duplicate = json!({"id":"same","name":"Item","purpose":"Check module identifiers"});
    legacy["modules"] = json!([duplicate, duplicate]);
    let rejected = ws.run(
        "create",
        json!({"operation_id":"duplicate","graph":legacy,"patch":{"objective":"Test"}}),
        false,
    );
    assert!(rejected.to_string().contains("Duplicate ID"), "{rejected}");
    assert_eq!(ws.call("list", json!({}))["workspaces"], json!([]));
}

#[test]
fn dependencies_are_rebuilt_even_if_the_export_omits_both_links_to_a_revision() {
    let source = Local::new();
    let root = audio(&source);
    let child = source.edit(
        &root,
        "decide",
        json!({"decision_id":"child","patch":{
        "objective":"Choose a display","recommendation":"Use the original display.",
        "depends_on":["main"]}}),
    );
    let choice = source.edit(
        &child,
        "commit",
        json!({"decision_id":"child","patch":{"commitment":"Original display"}}),
    );
    let leaf = source.edit(
        &choice,
        "decide",
        json!({"decision_id":"leaf","patch":{
        "objective":"Publish the display","depends_on":["child"]}}),
    );
    let changed = source.edit(
        &leaf,
        "prioritize",
        json!({"decision_id":"main","patch":{"priority":"Preserve the masters first"}}),
    );
    let doc = source.document(&changed);
    let copy = Local::new();
    let restored = copy.call("import", json!({"operation_id":"good","legacy":doc}));
    let view = copy.call(
        "get",
        json!({"workspace_id":restored["workspace_id"],"decision_id":"child"}),
    );
    assert_eq!(view["decision"]["status"], "needs_review");
    for key in ["child", "leaf"] {
        let mut cut = doc.clone();
        let removed = cut["history"]["decisions"][key]
            .as_array_mut()
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(removed["revision"], changed["revision"]);
        cut["history"]["changes"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()["affected"]
            .as_array_mut()
            .unwrap()
            .retain(|d| d != key);
        Local::new().rejects(&cut);
    }
    let mut obsolete = doc.clone();
    let latest = obsolete["history"]["decisions"]["child"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    latest["recommendation"] = json!("An earlier recommendation");
    Local::new().rejects(&obsolete);
}
