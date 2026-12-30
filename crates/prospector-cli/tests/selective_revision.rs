//! Black-box decision lifecycle. Each call reopens from a new process.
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
            "prospector-decision-{}-{}-{}",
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
    fn run(&self, action: &str, input: Value, ok: bool) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prospector"))
            .args(["decision", action, "--json", "-"])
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
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let response = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.success(),
            ok,
            "{action} -> {response}, {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_str(&response).unwrap_or_else(|_| panic!("bad JSON {response}"))
    }
    fn call(&self, action: &str, body: Value) -> Value {
        self.run(action, body, true)
    }
    fn edit(&self, view: &Value, action: &str, mut fields: Value) -> Value {
        fields["workspace_id"] = view["workspace_id"].clone();
        fields["revision"] = view["revision"].clone();
        fields["operation_id"] = json!(format!("{}-{action}", view["revision"]));
        self.call(action, fields)
    }
}

fn amount(id: &str, n: u64) -> Value {
    json!({"id":id,"text":id,"value":n,"unit":"MiB","quality":"exact","source":"Design","quote":format!("{n} MiB")})
}

fn request() -> Value {
    json!({"operation_id":"start","patch":{
        "objective":"Choose the small deployment.",
        "recommendation":"Use the small deployment.",
        "advice_claims":["launch"],
        "facts":[amount("small",32),amount("large",48),amount("limit",64),amount("extra",1)],
        "checks":[
            {"id":"small-fit","label":"Small fits","rule":{"kind":"compare","left":{"fact":"small"},"op":"le","right":{"fact":"limit"}}},
            {"id":"large-fit","label":"Large fits","rule":{"kind":"compare","left":{"fact":"large"},"op":"le","right":{"fact":"limit"}}}
        ],
        "claims":[
            {"id":"launch","text":"We can launch small.","depends_on":["capacity"]},
            {"id":"capacity","text":"Small fits.","checks":["small-fit"]},
            {"id":"upgrade","text":"Large fits.","checks":["large-fit"]},
            {"id":"order","text":"We can order large.","depends_on":["upgrade"]}
        ]
    }})
}

fn lock(ws: &Local, body: Value) -> Value {
    let first = ws.call("decide", body);
    ws.edit(
        &first,
        "commit",
        json!({"patch":{"commitment":"Launch small."}}),
    )
}

fn result<'a>(d: &'a Value, id: &str) -> &'a Value {
    d["claim_results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap()
}

#[test]
fn independent_failure_retains_advice_and_commitment_through_replay() {
    let ws = Local::new();
    let locked = lock(&ws, request());
    let edited = ws.edit(
        &locked,
        "correct",
        json!({"patch":{"facts":[amount("large",80)]}}),
    );
    let d = &edited["decision"];
    assert_eq!(d["status"], "committed");
    assert_eq!(d["stale"], false);
    assert_eq!(d["recommendation"], locked["decision"]["recommendation"]);
    assert_eq!(result(d, "launch"), result(&locked["decision"], "launch"));
    assert_eq!(result(d, "upgrade")["status"], "contradicted");
    assert_eq!(result(d, "order")["status"], "unresolved");
    let answer = edited["answer"].as_str().unwrap();
    assert!(
        answer.contains("Use the small deployment.") && answer.contains("upgrade"),
        "{answer}"
    );

    let doc = ws.call(
        "compile",
        json!({"workspace_id":edited["workspace_id"],"target":"portable"}),
    );
    let copy = Local::new();
    let loaded = copy.call(
        "import",
        json!({"operation_id":"copy","legacy":doc["document"]}),
    );
    assert_eq!(loaded["decision"], *d);
    let restored = copy.edit(&loaded, "undo", json!({}));
    assert_eq!(
        restored["decision"]["claim_results"],
        locked["decision"]["claim_results"]
    );
    assert_eq!(restored["decision"]["status"], "committed");
}

#[test]
fn shared_and_unknown_sources_require_review_and_empty_scope_is_conservative() {
    for (key, scope) in [
        ("extra", json!(["launch"])),
        ("limit", json!(["launch"])),
        ("large", json!([])),
    ] {
        let ws = Local::new();
        let mut body = request();
        body["patch"]["advice_claims"] = scope;
        let locked = lock(&ws, body);
        let edited = ws.edit(&locked, "withdraw", json!({"patch":{"withdraw":[key]}}));
        assert_eq!(edited["decision"]["status"], "needs_review", "{key}");
        assert_eq!(edited["decision"]["recommendation"], "");
    }
}

#[test]
fn outcomes_follow_prerequisites_and_reject_dangling_or_duplicate_roots() {
    let ws = Local::new();
    for roots in [json!(["missing"]), json!(["launch", "launch"])] {
        let mut body = request();
        body["patch"]["advice_claims"] = roots;
        ws.run("decide", body, false);
    }
    let mut view = lock(&ws, request());
    for (id, status) in [("upgrade", "committed"), ("capacity", "needs_review")] {
        view=ws.edit(&view,"decide",json!({"patch":{"outcome":{"claim_id":id,"verdict":"contradicted","text":"Allocation failed."}}}));
        assert_eq!(view["decision"]["status"], status);
    }
    assert_eq!(result(&view["decision"], "launch")["status"], "unresolved");
    assert_eq!(view["decision"]["recommendation"], "");
}

#[test]
fn shared_evidence_refreshes_sibling_predictions_without_invalidating_independent_advice() {
    let ws = Local::new();
    let locked = lock(&ws, request());
    let edited=ws.edit(&locked,"decide",json!({"decision_id":"sizing","patch":{"objective":"Size large","facts":[amount("large",80)]}}));
    let main = edited["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "main")
        .unwrap();
    assert_eq!(result(main, "upgrade")["status"], "contradicted");
    assert_eq!(main["status"], "committed");
    assert_eq!(main["recommendation"], locked["decision"]["recommendation"]);
}

#[test]
fn a_local_auxiliary_fact_can_still_change_a_parent_decision() {
    let ws = Local::new();
    let parent = ws.call(
        "decide",
        json!({
            "operation_id":"start",
            "patch":{"objective":"Set size.","facts":[amount("large",48)]}
        }),
    );
    let mut body = request();
    body["decision_id"] = json!("child");
    body["patch"]["depends_on"] = json!(["main"]);
    let child = ws.edit(&parent, "decide", body);
    let locked = ws.edit(
        &child,
        "commit",
        json!({
            "decision_id":"child","patch":{"commitment":"Launch small."}
        }),
    );
    let edited = ws.edit(
        &locked,
        "correct",
        json!({
            "decision_id":"child","patch":{"facts":[amount("large",80)]}
        }),
    );
    assert_eq!(result(&edited["decision"], "launch")["status"], "supported");
    assert_eq!(edited["decision"]["status"], "needs_review");
    assert_eq!(edited["decision"]["recommendation"], "");
}
