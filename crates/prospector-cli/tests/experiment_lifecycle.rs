//! Exercise the public decision commands in separate processes, including
//! the queue proposal from the lifecycle guide and transfers to a new store.
use serde_json::{Value, json};
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Local(PathBuf);

impl Drop for Local {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Local {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prospector-experiment-{:016x}",
            RandomState::new().hash_one(std::process::id())
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn run(&self, action: &str, input: Value, success: bool) -> Value {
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
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.success(),
            success,
            "{action} returned {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn edit(&self, state: &Value, action: &str, mut fields: Value) -> Value {
        fields["workspace_id"] = state["workspace_id"].clone();
        fields["revision"] = state["revision"].clone();
        fields["operation_id"] = json!(format!("edit-{}-{action}", state["revision"]));
        self.run(action, fields, true)
    }

    fn get(&self, state: &Value) -> Value {
        self.run("get", json!({"workspace_id":state["workspace_id"]}), true)
    }

    fn compile(&self, state: &Value, id: &str, target: &str) -> Value {
        self.run(
            "compile",
            json!({"workspace_id":state["workspace_id"],"decision_id":id,"target":target}),
            true,
        )["document"]
            .take()
    }

    fn pending(&self) -> Value {
        let main = self.run(
            "create",
            json!({"operation_id":"first","text":"Choose a buffer"}),
            true,
        );
        let child = self.edit(
            &main,
            "decide",
            json!({"decision_id":"child","patch":{
                "objective":"Choose service rate","scope":"Two repeated bursts"
            }}),
        );
        let review = self.edit(
            &child,
            "policy",
            json!({"policy":{"enabled":true,"require_approval":true}}),
        );
        let proposal = include_str!("../../../docs/EXPERIMENT_LIFECYCLE.md")
            .split("```json")
            .skip(1)
            .filter_map(|block| block.split_once("```"))
            .map(|(raw, _)| serde_json::from_str::<Value>(raw).unwrap())
            .find_map(|request| request.get("experiment").cloned())
            .expect("queue example");
        let pending = self.edit(&review, "experiment", json!({"experiment":proposal}));
        let job = &pending["experiments"]["jobs"][0];
        assert_eq!(job["decision_id"], "child");
        assert_eq!(job["status"], "pending");
        pending
    }
}

#[test]
fn archived_owner_round_trips_as_inert_history_but_missing_or_future_owners_fail() {
    let origin = Local::new();
    let pending = origin.pending();
    let undone = origin.edit(&pending, "undo", json!({}));
    assert_eq!(undone["focus"], "main");
    assert_eq!(undone["versions"]["child"][1]["archived"], true);
    let doc = origin.compile(&undone, "main", "portable");
    let report = &doc["experiment_history"][0];
    assert_eq!(report["reported_status"], "stale");
    assert_eq!(report["decision_id"], "child");

    let receiver = Local::new();
    let restored = receiver.run("import", json!({"operation_id":"copy","legacy":doc}), true);
    assert_eq!(restored["experiments"]["archived"][0], *report);
    assert_eq!(restored["experiments"]["jobs"], json!([]));
    assert_eq!(restored["experiments"]["settings"]["enabled"], false);
    assert_eq!(
        receiver.compile(&restored, "main", "portable")["experiment_history"],
        doc["experiment_history"]
    );
    assert_eq!(
        receiver.compile(&restored, "main", "agent")["experiment_history"],
        json!([])
    );
    let enabled = receiver.edit(
        &restored,
        "policy",
        json!({"policy":{"enabled":true,"require_approval":true}}),
    );
    receiver.run(
        "approve",
        json!({"workspace_id":enabled["workspace_id"],"revision":enabled["revision"],
        "operation_id":"attempt","job_id":report["id"]}),
        false,
    );
    for (field, value) in [("decision_id", json!("absent")), ("revision", json!(1))] {
        let mut changed = doc.clone();
        changed["experiment_history"][0][field] = value;
        let error = receiver.run(
            "import",
            json!({"operation_id":field,"legacy":changed}),
            false,
        );
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("historical experiment")
        );
    }
}

#[test]
fn scope_changes_stale_the_completed_queue_model_and_its_pending_follow_up() {
    let local = Local::new();
    let pending = local.pending();
    let approved = local.edit(
        &pending,
        "approve",
        json!({
            "decision_id":"child","job_id":pending["experiments"]["jobs"][0]["id"]
        }),
    );
    let unrelated = local.edit(
        &approved,
        "decide",
        json!({
            "decision_id":"main","patch":{"scope":"A different decision"}
        }),
    );
    let jobs = &unrelated["experiments"]["jobs"];
    assert_eq!(jobs[0]["status"], "succeeded");
    assert_eq!(jobs[0]["result"]["value"]["metrics"]["dropped"], 4.0);
    assert_eq!(jobs[1]["status"], "pending");
    let revised = local.edit(
        &unrelated,
        "decide",
        json!({
            "decision_id":"child","patch":{"scope":"Ten repeated bursts"}
        }),
    );
    let read = local.get(&revised);
    for state in [&revised, &read] {
        let current = &state["experiments"]["jobs"];
        assert_eq!(current[0]["status"], "stale");
        assert_eq!(current[0]["result"], jobs[0]["result"]);
        assert_eq!(current[1]["status"], "stale");
        assert!(current[1]["attempt"].is_null());
    }
    local.run(
        "approve",
        json!({"workspace_id":read["workspace_id"],"revision":read["revision"],
        "operation_id":"obsolete","job_id":jobs[1]["id"]}),
        false,
    );
    let agent = local.compile(&read, "child", "agent");
    assert_eq!(agent["experiments"][0]["status"], "stale");
    assert!(agent["experiments"][0].get("result").is_none());
    let explanation = local.compile(&read, "child", "explanation");
    assert!(!explanation.as_str().unwrap().contains("dropped = 4"));
    let portable = local.compile(&read, "child", "portable");
    assert_eq!(
        portable["experiment_history"][0]["reported_status"],
        "stale"
    );
    assert_eq!(
        portable["experiment_history"][0]["result"],
        jobs[0]["result"]["value"]
    );
}

#[test]
fn job_edits_and_retries_use_the_owner_even_when_another_decision_has_focus() {
    let local = Local::new();
    let pending = local.pending();
    let mut state = local.edit(&pending, "focus", json!({"decision_id":"main"}));
    for (action, index) in [("approve", 0_usize), ("cancel", 1), ("import_result", 0)] {
        if action == "import_result" {
            let changed = local.edit(
                &state,
                "decide",
                json!({
                    "decision_id":"child","patch":{"scope":"Ten repeated bursts"}
                }),
            );
            state = local.edit(&changed, "focus", json!({"decision_id":"main"}));
        }
        let before = local.get(&state);
        assert_eq!(before["focus"], "main");
        let mut request = json!({
            "workspace_id":state["workspace_id"],"revision":state["revision"],
            "operation_id":action,"job_id":state["experiments"]["jobs"][index]["id"]
        });
        if action == "import_result" {
            request["observation"] = json!({"text":"No drops","source":"Bench log",
                "quote":"dropped = 0","scope":"One manual trial"});
        }
        let mut wrong = request.clone();
        wrong["decision_id"] = json!("main");
        let error = local.run(action, wrong, false);
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("different decision")
        );
        assert_eq!(local.get(&state), before);

        state = local.run(action, request.clone(), true);
        let replay = local.run(action, request, true);
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["revision"], state["revision"]);
        assert_eq!(replay["experiments"], state["experiments"]);
        for reply in [&state, &replay] {
            assert_eq!(reply["focus"], "child");
            assert_eq!(reply["decision"]["id"], "child");
            let changes = reply["changes"].as_array().unwrap();
            let start = before["changes"].as_array().unwrap().len();
            assert_eq!(changes[start]["kind"], action);
            assert!(
                changes[start..]
                    .iter()
                    .all(|change| change["decision_id"] == "child")
            );
        }
        assert_eq!(local.get(&state)["focus"], "main");
        assert_eq!(
            local.compile(&state, "main", "agent")["experiments"],
            json!([])
        );
        let child = local.compile(&state, "child", "agent");
        let job = &child["experiments"][index];
        assert_eq!(job["decision_id"], "child");
        match action {
            "approve" => {
                assert_eq!(job["status"], "succeeded");
                assert_eq!(job["result"]["value"]["metrics"]["dropped"], 4.0);
                assert_eq!(child["experiments"][1]["status"], "pending");
            }
            "cancel" => assert_eq!(job["status"], "cancelled"),
            _ => {
                assert_eq!(job["status"], "stale");
                assert_eq!(job["observations"][0]["verification"], "host_unverified");
            }
        }
    }
}

#[test]
fn a_lost_approval_receipt_replays_after_archiving_the_job_owner() {
    let local = Local::new();
    let pending = local.pending();
    let request = json!({"job_id":pending["experiments"]["jobs"][0]["id"],"decision_id":"child"});
    let approved = local.edit(&pending, "approve", request.clone());
    assert_eq!(approved["experiments"]["jobs"][0]["status"], "succeeded");
    let latest = local.edit(&approved, "undo", json!({}));
    assert_eq!(latest["focus"], "main");
    let ack = local.edit(&pending, "approve", request);
    assert_eq!(ack["replayed"], true);
    assert_eq!(ack["focus"], "main");
    assert_eq!(ack["experiments"], latest["experiments"]);
    assert_eq!(ack["revision"], latest["revision"]);
    assert_eq!(local.get(&latest)["revision"], latest["revision"]);
}
