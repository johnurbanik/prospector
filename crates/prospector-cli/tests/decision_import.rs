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
