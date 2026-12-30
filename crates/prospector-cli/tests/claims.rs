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
    fn disk(&self, id: &Value) -> Vec<u8> {
        fs::read(
            self.root
                .join("workspaces")
                .join(id.as_str().unwrap())
                .join("state.json"),
        )
        .unwrap()
    }
}

fn limit(n: u64) -> Value {
    json!({"id":"limit","text":"Available GPU memory","value":n,"unit":"MiB","quality":"hard_bound","source":"Scheduler","quote":format!("{n} MiB")})
}

fn request() -> Value {
    json!({"operation_id":"initial","patch":{
        "objective":"Can the simulation run on one device?",
        "recommendation":"Schedule one device.",
        "facts":[limit(128),{"id":"grid","text":"Grid allocation","value":64,"unit":"MiB","quality":"exact","source":"Design","quote":"64 MiB"}],
        "checks":[{"id":"fits","label":"Grid fits","rule":{"kind":"compare","left":{"fact":"grid"},"op":"le","right":{"fact":"limit"}}}],
        "claims":[
            {"id":"launch","text":"The launch will succeed.","depends_on":["fits-grid"]},
            {"id":"fits-grid","text":"The grid fits.","checks":["fits"],"reverse_if":"the budget falls below 64 MiB."},
            {"id":"reservation","text":"We have 128 MiB.","facts":["limit"]},
            {"id":"cost","text":"The grid requires 64 MiB.","facts":["grid"]}
        ]
    }})
}

fn status<'a>(view: &'a Value, id: &str) -> &'a str {
    view["decision"]["claim_results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap()["status"]
        .as_str()
        .unwrap()
}

#[test]
fn preview_correction_withdrawal_and_undo_recompute_claim_support() {
    let ws = Local::new();
    let first = ws.call("decide", request());
    let locked = ws.edit(
        &first,
        "commit",
        json!({"patch":{"commitment":"Reserve one device"}}),
    );
    assert_eq!(status(&locked, "launch"), "supported");
    let id = &locked["workspace_id"];
    let state = ws.disk(id);
    let patch = json!({"facts":[limit(32)]});
    let preview = ws.call(
        "preview",
        json!({"workspace_id":id,"revision":2,"patch":patch}),
    );
    assert_eq!(ws.disk(id), state);
    assert_eq!(status(&preview, "fits-grid"), "contradicted");
    assert!(preview["answer"].as_str().unwrap().contains("contradicted"));
    let corrected = ws.edit(&locked, "correct", json!({"patch":patch}));
    assert_eq!(status(&corrected, "launch"), "unresolved");
    assert_eq!(status(&corrected, "reservation"), "unresolved");
    assert_eq!(status(&corrected, "cost"), "supported");
    assert_eq!(corrected["decision"]["status"], "needs_review");
    assert_eq!(corrected["decision"]["recommendation"], "");
    let restored = ws.edit(&corrected, "undo", json!({}));
    assert_eq!(status(&restored, "launch"), "supported");
    assert_eq!(status(&restored, "reservation"), "supported");
    let withdrawn = ws.edit(
        &restored,
        "withdraw",
        json!({"patch":{"withdraw":["limit"]}}),
    );
    assert_eq!(status(&withdrawn, "fits-grid"), "unresolved");
    assert_eq!(status(&withdrawn, "reservation"), "unresolved");
}

#[test]
fn short_answers_lead_with_unresolved_conflicts_and_retain_menu_inputs() {
    let ws = Local::new();
    let mut body = request();
    let menu = json!({"status":"model","condition":null,"support":[],
        "evidence":"exact_additive","units":["KiB"],"caps":[4],"fixed":[0],
        "target":"KiB","groups":[{"basic":[4],"full":[6]}],"banned":[],"locked":[]});
    body["patch"]["menu"] = menu.clone();
    let first = ws.call("decide", body.clone());
    let failed = ws.edit(&first, "decide", json!({"patch":{"outcome":{
        "claim_id":"launch","verdict":"contradicted","text":"Scratch allocation failed."}}}));
    let retry = ws.edit(&failed, "decide", json!({"max_words":32,"patch":{"outcome":{
        "claim_id":"launch","verdict":"confirmed","text":"Launch passed. ".repeat(24)}}}));
    assert_eq!(status(&retry, "launch"), "contradicted");
    assert!(retry["answer"].as_str().unwrap().starts_with("Claim launch is contradicted"));
    body["patch"]["facts"][1]["kind"] = json!("assumption");
    let uncertain = Local::new().call("decide", body);
    for view in [failed, retry, uncertain] {
        assert_eq!(view["decision"]["menu"], menu);
        assert!(view["decision"]["comparison"].is_null());
    }
}

#[test]
fn outcomes_keep_the_prediction_and_replay_across_portable_import() {
    let ws = Local::new();
    let first = ws.call("decide", request());
    let locked = ws.edit(
        &first,
        "commit",
        json!({"patch":{"commitment":"Reserve one device"}}),
    );
    let report=ws.edit(&locked,"decide",json!({"patch":{"outcome":{"claim_id":"launch","verdict":"contradicted","text":"Scratch space exhausted."}}}));
    assert_eq!(status(&report, "launch"), "contradicted");
    assert_eq!(report["decision"]["status"], "needs_review");
    assert_eq!(
        report["decision"]["outcomes"][0]["prediction"],
        "The launch will succeed."
    );
    let mut doc = ws.call(
        "compile",
        json!({"workspace_id":first["workspace_id"],"target":"portable"}),
    )["document"]
        .clone();
    let id = doc["focus"].as_str().unwrap().to_owned();
    doc["history"]["decisions"][&id][2]["claim_results"] = json!("ignored");
    let target = Local::new();
    let loaded = target.call("import", json!({"operation_id":"copy","legacy":doc}));
    assert_eq!(status(&loaded, "launch"), "contradicted");
    let restored = target.edit(&loaded, "undo", json!({}));
    assert_eq!(status(&restored, "launch"), "supported");
    assert!(restored["decision"].get("outcomes").is_none());
    doc["history"]["decisions"][&id][2]["outcomes"][0]["prediction"] =
        json!("Different prediction.");
    target.run(
        "import",
        json!({"operation_id":"tampered","legacy":doc}),
        false,
    );
}

#[test]
fn rejects_invalid_dependencies_and_outcome_rewrites() {
    let ws = Local::new();
    for (i, bad) in [
        json!({"depends_on":["launch"]}),
        json!({"checks":["missing"]}),
        json!({"facts":["missing"]}),
        json!({"facts":["grid","grid"]}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut r = request();
        r["operation_id"] = json!(format!("invalid-{i}"));
        let c = &mut r["patch"]["claims"][1];
        c.as_object_mut().unwrap().remove("checks");
        c.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        ws.run("decide", r, false);
    }
    let first = ws.call("decide", request());
    ws.run("decide",json!({"workspace_id":first["workspace_id"],"revision":1,"operation_id":"rewrite",
        "patch":{"claims":[],"outcome":{"claim_id":"launch","verdict":"confirmed","text":"Worked"}}}),false);
}
