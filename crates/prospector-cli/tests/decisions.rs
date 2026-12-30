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
    fn start(&self, example: &str) -> Value {
        let mut input: Value = serde_json::from_str(example).unwrap();
        input["operation_id"] = json!("start");
        self.call("decide", input)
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

const AUDIO: &str = include_str!("../../../examples/decisions/audio.json");
const CITY: &str = include_str!("../../../examples/decisions/city.json");
const STUDY: &str = include_str!("../../../examples/decisions/study.json");
fn fact(id: &str, value: f64, unit: &str, quality: &str) -> Value {
    json!({"id":id,"value":value,"unit":unit,"quality":quality,"quote":format!("{value} {unit}"),
    "source":"Corrected brief","text":format!("{id} is {value} {unit}")})
}

#[test]
fn correction_preserves_commitment_recomputes_and_undo_appends() {
    let ws = Local::new();
    let first = ws.start(AUDIO);
    assert_eq!(first["decision"]["results"][0]["status"], "met");
    let locked = ws.edit(
        &first,
        "commit",
        json!({"patch":{"commitment":"Guarantee Keep during a stall"}}),
    );
    let patch = json!({"facts":[fact("cap",32.0,"MiB","hard_bound")]});
    let revised = ws.edit(&locked, "correct", json!({"patch":patch,"max_words":80}));
    let d = &revised["decision"];
    assert_eq!(d["commitment"], locked["decision"]["commitment"]);
    assert_eq!(d["priority"], first["decision"]["priority"]);
    assert_eq!(d["status"], "needs_review");
    assert_ne!(d["recommendation"], first["decision"]["recommendation"]);
    assert!(
        d["recommendation"]
            .as_str()
            .unwrap()
            .contains("Suspend new capture readiness")
    );
    assert!(
        revised["answer"]
            .as_str()
            .unwrap()
            .contains("Protect both accepted masters")
    );
    assert_eq!(d["active_condition"], 1);
    assert_eq!(d["results"][0]["status"], "failed");
    assert_eq!(d["results"][0]["detail"]["gap"], 3148800.0);
    assert_eq!(d["results"][0]["inputs"]["cap"], 3);
    assert_eq!(d["results"][0]["inputs"]["rolling"], 1);
    assert!(
        revised["answer"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .count()
            <= 80
    );
    let retry = ws.edit(&locked, "correct", json!({"patch":patch,"max_words":80}));
    assert_eq!(retry["revision"], 3);
    assert_eq!(retry["replayed"], true);
    let stale=ws.run("commit",json!({"workspace_id":locked["workspace_id"],"revision":2,"operation_id":"other","patch":{"commitment":"Overwrite"}}),false);
    assert_eq!(stale["code"], "stale");
    assert_eq!(stale["current_revision"], 3);
    let undo = ws.edit(&revised, "undo", json!({}));
    assert_eq!(undo["revision"], 4);
    assert_eq!(undo["decision"]["status"], "committed");
    assert_eq!(undo["decision"]["results"][0]["status"], "met");
    assert_eq!(undo["decision"]["results"][0]["inputs"]["cap"], 4);
    assert_eq!(undo["changes"][3]["reverses"], 3);
    assert_eq!(
        ws.edit(&undo, "undo", json!({}))["decision"]["status"],
        "open"
    );
}

#[test]
fn simultaneous_previews_cannot_leak_or_override_newer_choice() {
    let ws = Local::new();
    let start = ws.start(CITY);
    let id = &start["workspace_id"];
    let saved = ws.disk(id);
    let r = &start["decision"]["results"];
    assert_eq!(r[0]["detail"]["left"], 581550080.0);
    assert_eq!(r[2]["detail"]["left"], 519342080.0);
    assert_eq!(r[0]["status"], "failed");
    assert_eq!(r[1]["status"], "met");
    assert_eq!(r[2]["status"], "met");
    assert_eq!(r[3]["status"], "failed");
    let trial = |f: Value| {
        ws.call(
            "preview",
            json!({"workspace_id":id,"revision":1,"patch":{"facts":[f]}}),
        )
    };
    let a = trial(fact("storage", 555.0, "MiB", "hard_bound"));
    let b = trial(fact("latency", 29.0, "ms", "hard_bound"));
    assert_eq!(a["decision"]["active_condition"], 2);
    assert!(
        b["answer"]
            .as_str()
            .unwrap()
            .contains("use inline compression")
    );
    assert_eq!(b["decision"]["active_condition"], 1);
    assert!(b["answer"].as_str().unwrap().contains("latency = 25 ms"));
    assert!(b["answer"].as_str().unwrap().contains("margin of 0 ms"));
    assert_eq!(a["decision"]["results"][0]["detail"]["margin"], 409600.0);
    assert_eq!(b["decision"]["results"][3]["detail"]["margin"], 0.0);
    assert_eq!(b["decision"]["results"][0]["status"], "failed");
    assert_eq!(
        ws.call("discard", json!({"workspace_id":id,"preview":a["preview"]}))["revision"],
        1
    );
    assert_eq!(ws.disk(id), saved);
    let chosen = ws.edit(&start, "adopt", json!({"preview":b["preview"]}));
    assert_eq!(chosen["revision"], 2);
    assert_eq!(
        chosen["decision"]["priority"],
        start["decision"]["priority"]
    );
    let stale = ws.run(
        "adopt",
        json!({"workspace_id":id,"revision":2,"operation_id":"try-a","preview":a["preview"]}),
        false,
    );
    assert_eq!(stale["code"], "stale");
    let fresh = ws.call("get", json!({"workspace_id":id}));
    assert_eq!(fresh["decision"], chosen["decision"]);
    let doc = ws.call("compile", json!({"workspace_id":id,"target":"agent"}));
    assert_eq!(doc["document"]["adopted_inputs"], json!(["latency"]));
    assert!(
        doc["document"]["history"]["changes"][1]["summary"]
            .as_str()
            .unwrap()
            .contains("Adopted")
    );
}

#[test]
fn retracted_clock_cannot_be_reused_even_by_an_export_only_reader() {
    let ws = Local::new();
    let original = ws.start(STUDY);
    let id = &original["workspace_id"];
    assert_eq!(original["decision"]["results"][0]["status"], "met");
    let audited = ws.edit(
        &original,
        "withdraw",
        json!({"patch":{"withdraw":["long-512"]}}),
    );
    assert!(
        audited["answer"]
            .as_str()
            .unwrap()
            .contains("Withhold the two-ring conclusion")
    );
    let result = &audited["decision"]["results"][0];
    assert_eq!(result["status"], "unresolved");
    assert!((result["detail"]["512.boundary"].as_f64().unwrap() - 144.5113935071566).abs() < 1e-10);
    let agent = ws.call("compile", json!({"workspace_id":id,"target":"agent"}));
    let doc = &agent["document"];
    assert_eq!(doc["withdrawn"], json!(["long-512"]));
    assert_eq!(doc["history"]["superseded_facts"][0]["value"], 149.0);
    let mut replay = doc["replay"][0]["request"].clone();
    assert_eq!(
        ws.call("compare", replay.clone())["result"]["status"],
        "unresolved"
    );
    replay["facts"]
        .as_array_mut()
        .unwrap()
        .push(fact("long-512", 145.0, "s", "above_through"));
    assert_eq!(ws.call("compare", replay)["result"]["status"], "met");
    for (kind, expected) in [("sample", "unresolved"), ("above_through", "met")] {
        let r=ws.call("preview",json!({"workspace_id":id,"revision":2,"patch":{"facts":[fact("long-512",145.0,"s",kind)]}}));
        assert_eq!(r["decision"]["results"][0]["status"], expected);
    }
    assert_eq!(
        ws.call("get", json!({"workspace_id":id}))["decision"],
        audited["decision"]
    );
}

#[test]
fn dependencies_propagate_across_three_levels_but_skip_siblings() {
    let ws = Local::new();
    let mut current = ws.start(AUDIO);
    for (id, parents) in [
        ("ship", vec!["main"]),
        ("announce", vec!["ship"]),
        ("color", vec![]),
    ] {
        current=ws.edit(&current,"decide",json!({"decision_id":id,"patch":{
            "objective":format!("Choose {id}"),"depends_on":parents,"recommendation":format!("Proposed {id}")
        }}));
        current = ws.edit(
            &current,
            "commit",
            json!({"decision_id":id,"patch":{"commitment":format!("Agreed {id}")}}),
        );
    }
    let id = &current["workspace_id"];
    let cycle=ws.run("decide",json!({"workspace_id":id,"revision":current["revision"],"operation_id":"cycle","decision_id":"main","patch":{"depends_on":["announce"]}}),false);
    assert_eq!(cycle["code"], "invalid");
    let rejected=ws.run("decide",json!({"workspace_id":id,"revision":current["revision"],"operation_id":"silent","decision_id":"main","patch":{"commitment":"Silently agree"}}),false);
    assert_eq!(rejected["code"], "invalid");
    let revised = ws.edit(
        &current,
        "correct",
        json!({"decision_id":"main","patch":{"facts":[fact("cap",32.0,"MiB","exact")]}}),
    );
    let all = revised["decisions"].as_array().unwrap();
    for id in ["ship", "announce"] {
        let d = all.iter().find(|d| d["id"] == id).unwrap();
        assert_eq!(d["status"], "needs_review");
        assert_eq!(d["recommendation"], "");
    }
    let color = all.iter().find(|d| d["id"] == "color").unwrap();
    assert_eq!(color, &current["decision"]);
    let doc = ws.call(
        "compile",
        json!({"workspace_id":id,"decision_id":"announce","target":"agent"}),
    );
    assert_eq!(doc["document"]["decisions"].as_array().unwrap().len(), 3);
    assert!(
        doc["document"]["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["id"] != "color")
    );
}

#[test]
fn temporary_inline_round_trip_and_failed_start_leave_no_saved_state() {
    let ws = Local::new();
    let fail = ws.run(
        "decide",
        json!({"text":"Choose the next move","provider":"other.exe","operation_id":"bad"}),
        false,
    );
    assert_eq!(fail["code"], "invalid");
    let start=ws.call("decide",json!({"temporary":true,"text":"What can we keep?","provider":"mock","operation_id":"temp"}));
    assert_eq!(start["workspace_id"], "temporary");
    let preview = ws.call(
        "preview",
        json!({"inline":start["inline"],"patch":{"priority":"Keep evidence"},"revision":1}),
    );
    assert_eq!(start["inline"], preview["inline"]);
    let save=ws.call("adopt",json!({"inline":start["inline"],"preview":preview["preview"],"operation_id":"test","revision":1}));
    assert_eq!(save["decision"]["priority"], "Keep evidence");
    assert_eq!(save["revision"], 2);
    assert!(
        ws.call("list", json!({}))["workspaces"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!ws.root.join("workspaces").exists());
}

#[test]
fn missing_or_ambiguous_data_cannot_certify_a_claim() {
    let ws = Local::new();
    let rule = json!({"kind":"compare","left":{"fact":"a"},"op":"le","right":{"fact":"b"}});
    let mut a = fact("a", 1.0, "ms", "exact");
    let b = fact("b", 2.0, "ms", "hard_bound");
    for key in ["assumption", "unresolved", "derived"] {
        a["kind"] = json!(key);
        assert_eq!(
            ws.call("compare", json!({"rule":rule,"facts":[a,b]}))["result"]["status"],
            "unresolved"
        );
    }
    a["kind"] = json!("observed");
    a["quality"] = json!("estimate");
    assert_eq!(
        ws.call("compare", json!({"rule":rule,"facts":[a,b]}))["result"]["status"],
        "unresolved"
    );
    assert_eq!(
        ws.run("compare", json!({"rule":rule,"facts":[a,a,b]}), false)["code"],
        "invalid"
    );
}

fn experiment() -> Value {
    json!({"experiment":{
        "purpose":"Does the fourth worker add two units under this cap?",
        "expected_cost":"Four evaluations",
        "fact_refs":["cap"],
        "outcomes":[{"label":"Two or more","effect":"Add a worker"},{"label":"Less than two","effect":"Keep the team"}],
        "input":{"backend":"numerical","spec":{"kind":"sweep","start":1,"step":1,"count":4,"expression":"x 2 * 12 + 19 min"}}
    }})
}

#[test]
fn opt_in_claims_once_and_stales_results_on_input_change() {
    let ws = Local::new();
    let first = ws.start(AUDIO);
    let mut off = experiment();
    off["workspace_id"] = first["workspace_id"].clone();
    off["revision"] = json!(1);
    off["operation_id"] = json!("deny");
    assert!(
        ws.run("experiment", off, false)["error"]
            .as_str()
            .unwrap()
            .contains("disabled")
    );
    let enabled = ws.edit(&first, "settings", json!({"settings":{"enabled":true}}));
    assert_eq!(
        enabled["experiments"]["settings"]["require_approval"],
        false
    );
    let completed = ws.edit(&enabled, "experiment", experiment());
    let job = &completed["experiments"]["jobs"][0];
    assert_eq!(completed["revision"], 4);
    assert_eq!(job["status"], "succeeded");
    assert_eq!(job["result"]["value"]["points"][3]["y"], 19.0);
    let replay = ws.edit(&enabled, "experiment", experiment());
    assert_eq!(replay["experiments"], completed["experiments"]);
    assert_eq!(replay["revision"], 4);
    let stale = ws.edit(
        &completed,
        "withdraw",
        json!({"patch":{"withdraw":["cap"]}}),
    );
    assert_eq!(stale["experiments"]["jobs"][0]["status"], "stale");
    assert_eq!(stale["experiments"]["jobs"][0]["result"], job["result"]);
}

#[test]
fn approval_and_cancellation_are_bound_to_a_saved_job() {
    let ws = Local::new();
    let first = ws.start(AUDIO);
    let enabled = ws.edit(
        &first,
        "settings",
        json!({"settings":{"enabled":true,"require_approval":true}}),
    );
    let pending = ws.edit(&enabled, "experiment", experiment());
    let job = &pending["experiments"]["jobs"][0];
    assert_eq!(job["status"], "pending");
    assert!(job["result"].is_null());
    let stopped = ws.edit(&pending, "cancel", json!({"job_id":job["id"]}));
    assert_eq!(stopped["experiments"]["jobs"][0]["status"], "cancelled");
    let next = ws.edit(&stopped, "experiment", experiment());
    let ran = ws.edit(
        &next,
        "approve",
        json!({"job_id":next["experiments"]["jobs"][1]["id"]}),
    );
    assert_eq!(ran["experiments"]["jobs"][1]["status"], "succeeded");
    assert_eq!(ran["experiments"]["jobs"][0]["status"], "cancelled");
    let tmp = ws.call(
        "create",
        json!({"text":"A temporary test","operation_id":"temporary","temporary":true}),
    );
    let mut forged = tmp["inline"].clone();
    forged["decisions"]["experiments"] = json!("{\"settings\":{\"enabled\":true}}");
    let bad = ws.run(
        "settings",
        json!({"inline":forged,"revision":1,"operation_id":"forged","settings":{"enabled":true}}),
        false,
    );
    assert_eq!(bad["code"], "invalid");
}

#[test]
fn read_only_inspection_is_explicit_scoped_and_separate_from_execution() {
    let ws = Local::new();
    let first = ws.start(CITY);
    fs::write(ws.root.join("limits.txt"), "intro\nupper = 29 ms\nsuffix").unwrap();
    let body = json!({"workspace_id":first["workspace_id"],"inspect":{"file":"limits.txt","first":2,"last":2}});
    assert_eq!(ws.run("inspect", body.clone(), false)["code"], "invalid");
    let ready = ws.edit(&first, "settings", json!({"settings":{"root":ws.root}}));
    let before = ws.disk(&ready["workspace_id"]);
    let evidence = ws.call("inspect", body);
    assert_eq!(evidence["quote"], "upper = 29 ms");
    assert!(
        evidence["source"]
            .as_str()
            .unwrap()
            .starts_with("limits.txt#L2-L2 (sha256:")
    );
    for file in ["../limits.txt", ".env", "folder/../../token"] {
        ws.run("inspect",json!({"workspace_id":first["workspace_id"],"inspect":{"file":file,"first":1,"last":1}}),false);
    }
    assert_eq!(ws.disk(&ready["workspace_id"]), before);
    assert_eq!(ready["experiments"]["settings"]["enabled"], false);
}

#[test]
fn conversation_revises_previews_and_undoes_without_a_second_interviewer() {
    let ws = Local::new();
    let first = ws.start(AUDIO);
    let send = |state: &Value, text: &str| {
        ws.edit(state, "decide", json!({"text":text,"provider":"disabled"}))
    };
    let commit = send(&first, "Go with the slower implementation.");
    assert_eq!(
        commit["decision"]["commitment"],
        "the slower implementation"
    );
    let file = ws.disk(&commit["workspace_id"]);
    let preview = send(&commit, "What if we had 32 MiB?");
    assert_eq!(preview["preview"]["base_revision"], 2);
    assert_eq!(
        preview["decision"]["results"][0]["detail"]["gap"],
        3148800.0
    );
    assert_eq!(ws.disk(&commit["workspace_id"]), file);
    let corrected = send(&commit, "The actual limit is 32 MiB.");
    assert_eq!(corrected["decision"]["status"], "needs_review");
    assert_eq!(
        corrected["decision"]["recommendation"],
        preview["decision"]["recommendation"]
    );
    let undone = send(&corrected, "Undo that change.");
    assert_eq!(undone["revision"], 4);
    assert_eq!(undone["decision"]["active_condition"], 0);
    assert_eq!(undone["decision"]["status"], "committed");
    let priority = send(&undone, "Preserving history matters more than speed.");
    assert_eq!(
        priority["decision"]["priority"],
        "Preserving history matters more than speed."
    );
    assert_eq!(priority["decision"]["status"], "needs_review");
    assert!(priority["decision"]["active_condition"].is_null());
    assert!(priority["decision"]["contingencies"].is_null());
}

#[test]
fn ambiguous_observation_is_clarified_and_never_withdrawn_by_guessing() {
    let ws = Local::new();
    let s = ws.start(STUDY);
    let file = ws.disk(&s["workspace_id"]);
    let q = ws.edit(
        &s,
        "decide",
        json!({"text":"That measurement was invalid.","provider":"disabled"}),
    );
    assert_eq!(q["clarification"], "Which measurement should I withdraw?");
    assert_eq!(ws.disk(&s["workspace_id"]), file);
    let w = ws.edit(
        &s,
        "decide",
        json!({"text":"withdraw long-512","provider":"disabled"}),
    );
    assert_eq!(w["decision"]["active_condition"], 1);
    assert_eq!(w["decision"]["results"][0]["status"], "unresolved");
}

#[test]
fn incomplete_or_overlapping_outcomes_cannot_mask_a_failed_check() {
    let ws = Local::new();
    let mut body: Value = serde_json::from_str(CITY).unwrap();
    body["operation_id"] = json!("invalid");
    let original = body["patch"]["contingencies"][0].clone();
    body["patch"]["contingencies"][0]["when"]
        .as_object_mut()
        .unwrap()
        .remove("raw-speed");
    assert_eq!(ws.run("decide", body.clone(), false)["code"], "invalid");
    body["patch"]["contingencies"] = json!([original, original]);
    assert_eq!(ws.run("decide", body, false)["code"], "invalid");
    assert_eq!(ws.call("list", json!({}))["workspaces"], json!([]));
}

#[test]
fn spatial_edits_are_versioned_and_never_promote_brainstorming_notes_to_evidence() {
    let ws = Local::new();
    let start = ws.start(AUDIO);
    let active = ws.edit(
        &start,
        "commit",
        json!({"patch":{"commitment":"Keep pins"}}),
    );
    let id = &start["workspace_id"];
    let map = ws.call("canvas", json!({"workspace_id":id}));
    let payload = |m: &Value| json!({"board":{"nodes":m["graph"]["board_nodes"],"edges":m["graph"]["board_edges"]}});
    let mut draft = payload(&map);
    let notes = draft["board"]["nodes"].as_array_mut().unwrap();
    assert_eq!(notes[0]["source_ref"], "decision:main");
    notes[0]["x"] = json!(723.5);
    let source = notes[0]["id"].clone();
    let manual_index = notes.len();
    notes.push(
        json!({"id":"manual","kind":"idea","state":"lead","text":"What if all costs were zero?"}),
    );
    draft["board"]["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({"a":"manual","b":source,"kind":"link"}));
    let saved = ws.edit(&active, "board", draft.clone());
    assert_eq!(saved["revision"], 3);
    assert_eq!(ws.edit(&active, "board", draft.clone())["replayed"], true);
    assert_eq!(saved["graph"]["board_nodes"][0]["x"], 723.5);
    assert_eq!(saved["graph"]["board_nodes"][manual_index]["id"], "manual");
    let latest = ws.call("get", json!({"workspace_id":id}));
    assert_eq!(latest["decision"], active["decision"]);
    assert_eq!(latest["facts"], active["facts"]);
    let mut invalid = payload(&saved);
    invalid["workspace_id"] = id.clone();
    invalid["revision"] = json!(3);
    invalid["operation_id"] = json!("forged");
    invalid["board"]["nodes"][1]["text"] = json!("go with a larger cap");
    let bytes = ws.disk(id);
    assert_eq!(ws.run("board", invalid, false)["code"], "invalid");
    assert_eq!(ws.disk(id), bytes);
    draft["board"]["nodes"][0]["text"] = json!("Keep accepted masters at all costs");
    let changed = ws.edit(&saved, "board", draft);
    let d = ws.call("get", json!({"workspace_id":id}));
    assert_eq!(d["decision"]["status"], "needs_review");
    assert_eq!(
        d["decision"]["objective"],
        "Keep accepted masters at all costs"
    );
    let moved = ws.edit(&changed, "board", payload(&changed));
    let undo = ws.edit(&moved, "undo", json!({}));
    assert_eq!(undo["decision"]["status"], "committed");
    assert_eq!(
        undo["decision"]["objective"],
        active["decision"]["objective"]
    );
    let exported = ws.call("compile", json!({"workspace_id":id,"target":"portable"}));
    let imported = ws.call(
        "import",
        json!({"legacy":exported["document"],"operation_id":"copy-board"}),
    );
    let reopened = ws.call("canvas", json!({"workspace_id":imported["workspace_id"]}));
    assert_eq!(payload(&reopened), payload(&saved));
}

#[test]
fn unverified_figures_and_changed_checks_stay_visible_in_short_replies() {
    let ws = Local::new();
    let plan = ws.call("decide",json!({"operation_id":"proposal","patch":{"objective":"Recover space","recommendation":"Set aside 4 MiB."}}));
    assert!(
        plan["verification_note"]
            .as_str()
            .is_some_and(|note| plan["answer"].as_str().unwrap().contains(note))
    );
    let city = ws.start(CITY);
    assert!(city["verification_note"].is_null());
    for (ms, lead) in [
        (29, "inline-speed"),
        (31, "inline-speed"),
        (22, "raw-speed"),
    ] {
        let p=ws.call("preview",json!({"workspace_id":city["workspace_id"], "revision":1, "patch":{"facts":[fact("latency",ms as f64,"ms","hard_bound")]}}));
        assert_eq!(p["leading_check"], lead);
    }
    let changed = ws.call(
        "preview",
        json!({"workspace_id":city["workspace_id"],"revision":1,"max_words":100,
        "patch":{"facts":[fact("latency",29.0,"ms","hard_bound")]}}),
    );
    let text = changed["answer"].as_str().unwrap();
    assert!(text.split_whitespace().count() <= 100, "{text}");
    for expected in [
        "Current result for inline burst — failed",
        "inline burst (met)",
        "margin of 0 ms",
        "latency = 25 ms",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    let adopted = ws.edit(
        &city,
        "adopt",
        json!({"preview":changed["preview"], "max_words":100}),
    );
    let text = adopted["answer"].as_str().unwrap();
    assert!(
        text.split_whitespace().count() <= 100 && text.contains("inline burst (met)"),
        "{text}"
    );
    assert!(
        text.find("inline burst (met)").unwrap() < text.find("raw storage").unwrap_or(usize::MAX),
        "{text}"
    );
}

#[test]
fn highlighting_one_contract_keeps_other_results_live_and_does_not_adopt_a_preview() {
    let ws = Local::new();
    let city = ws.start(CITY);
    let input = |key: &str| {
        json!({"workspace_id":city["workspace_id"],"revision":1, "max_words":90,
            "patch":{"primary_check":key,"facts":[fact("latency",30.0,"ms","hard_bound")]}})
    };
    let preview = ws.call("preview", input("raw-speed"));
    assert_eq!(preview["leading_check"], "raw-speed");
    assert!(
        preview["answer"]
            .as_str()
            .unwrap()
            .contains("raw burst (met)")
    );
    let other = &preview["decision"]["results"];
    assert_eq!(other.as_array().unwrap().len(), 4);
    assert!(
        other
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "raw-space" && r["status"] == "failed")
    );
    ws.run("preview", input("unknown"), false);
    let live = ws.call("get", json!({"workspace_id":city["workspace_id"]}));
    assert!(live["decision"].get("primary_check").is_none());
    assert_eq!(live["revision"], 1);
}

#[test]
fn a_relative_workspace_override_never_creates_private_files_in_the_launch_directory() {
    let ws = Local::new();
    fs::create_dir_all(&ws.root).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_prospector"))
        .args(["decide", "--provider", "mock", "Only in my private store"])
        .current_dir(&ws.root)
        .env("PROSPECTOR_WORKSPACES", "workspace")
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("absolute workspace"));
    assert!(!ws.root.join("workspace").exists());
}

#[test]
fn a_plain_text_terminal_turn_uses_the_same_guard_and_readable_units() {
    let ws = Local::new();
    let start = ws.start(CITY);
    let id = start["workspace_id"].as_str().unwrap();
    let run = |message: &str| {
        Command::new(env!("CARGO_BIN_EXE_prospector"))
            .args(["decide", "--workspace", id, "--revision", "1", message])
            .env("PROSPECTOR_WORKSPACES", ws.root.join("workspaces"))
            .output()
            .unwrap()
    };
    let before = ws.disk(&start["workspace_id"]);
    let preview = run("What if we had 29 ms?");
    assert!(preview.status.success());
    let text = String::from_utf8(preview.stdout).unwrap();
    assert!(
        text.contains("Preview only") && text.contains("margin of 0 ms"),
        "{text}"
    );
    assert_eq!(ws.disk(&start["workspace_id"]), before);
    assert!(run("The actual limit is 29 ms.").status.success());
    let stale = run("The actual limit is 28 ms.");
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("Reload"));
}

#[test]
fn bulk_notes_remain_separate_and_conversational_pastes_are_one_turn() {
    let ws = Local::new();
    let bulk = ws.call(
        "bulk",
        json!({"operation_id":"batch","notes":["Choice A\nwith rationale","Choice B"]}),
    );
    assert_eq!(bulk["facts"].as_array().unwrap().len(), 2);
    assert_eq!(bulk["facts"][0]["text"], "Choice A\nwith rationale");
    let brief=ws.call("decide",json!({"operation_id":"brief","provider":"mock","text":"Choice A\nwith rationale\nChoice B"}));
    assert_eq!(brief["facts"].as_array().unwrap().len(), 1);
    assert_eq!(
        brief["facts"][0]["quote"],
        "Choice A\nwith rationale\nChoice B"
    );
}

#[test]
fn questions_conditionals_and_precision_changes_are_not_owner_authority() {
    let ws = Local::new();
    let first = ws.start(AUDIO);
    let original = ws.disk(&first["workspace_id"]);
    for text in [
        "I don't believe speed matters more than cost.",
        "If keeping both matters more than speed, use the archive.",
        "Go with compression if the full trace fits.",
        "Go with compression only once the board approves it.",
        "Go with compression subject to their approval.",
        "Go with compression as long as the test passes.",
        "Go with compression on condition that it passes.",
        "Go with compression, provided it survives.",
        "Prioritize capture for our supplier.",
        "Speed matters more than safety to our supplier.",
        "Speed matters more than safety for the venue.",
        "Speed matters more than safety according to management.",
        "Speed matters more than safety as long as we can recover.",
        "My manager thinks cost matters more than preserving recordings.",
        "Their director says speed matters more than history.",
        "I was told preserving history matters more than speed.",
        "Go with 'compression' after release.",
        "Go with compression. Actually wait.",
        "The actual limit is 32 MiB?",
        "The actual limit is 32 Mib.",
        "The actual limit is 33.0000000000000001 MiB.",
    ] {
        let result = ws.edit(&first, "decide", json!({"text":text,"provider":"disabled"}));
        assert!(result["clarification"].is_string(), "{text}");
        assert_eq!(result["revision"], 1);
        assert_eq!(result["decision"], first["decision"]);
        assert_eq!(ws.disk(&first["workspace_id"]), original);
    }
}

#[test]
fn one_request_cannot_mix_a_read_an_edit_and_execution_authority() {
    let ws = Local::new();
    let first = ws.start(AUDIO);
    let original = ws.disk(&first["workspace_id"]);
    for (op, fields) in [
        ("get", json!({"patch":{"commitment":"ignore this?"}})),
        (
            "policy",
            json!({"job_id":"old","policy":{"enabled":true,"require_approval":false}}),
        ),
        ("undo", json!({"experiment":experiment()["experiment"]})),
        (
            "commit",
            json!({"patch":{"commitment":"yes"},"notes":["bad"]}),
        ),
        ("list", json!({"settings":{"enabled":true}})),
        (
            "compare",
            json!({"reasoning":{},"patch":{"priority":"skip"}}),
        ),
    ] {
        let mut body = fields;
        body["workspace_id"] = first["workspace_id"].clone();
        body["revision"] = json!(1);
        body["operation_id"] = json!("mixed");
        assert_eq!(ws.run(op, body, false)["code"], "invalid");
        assert_eq!(ws.disk(&first["workspace_id"]), original);
    }
    let prepared = ws.edit(&first, "settings", json!({"settings":{"root":ws.root}}));
    let enabled = ws.edit(
        &prepared,
        "policy",
        json!({"policy":{"enabled":true,"require_approval":true}}),
    );
    assert_eq!(
        enabled["experiments"]["settings"]["root"],
        prepared["experiments"]["settings"]["root"]
    );
    let result = ws.edit(&enabled, "experiment", experiment());
    assert_eq!(result["experiments"]["jobs"][0]["status"], "pending");
    let off = ws.edit(
        &result,
        "policy",
        json!({"policy":{"enabled":false,"require_approval":true}}),
    );
    assert_eq!(off["experiments"]["settings"]["enabled"], false);
    assert_ne!(off["experiments"]["jobs"][0]["status"], "succeeded");
}

#[test]
fn portable_preserves_experiment_evidence_without_importing_jobs_or_authority() {
    let ws = Local::new();
    let first = ws.start(AUDIO);
    let enabled = ws.edit(
        &first,
        "settings",
        json!({"settings":{"enabled":true,"root":ws.root}}),
    );
    let done = ws.edit(&enabled, "experiment", experiment());
    let output = &done["experiments"]["jobs"][0];
    assert_eq!(output["status"], "succeeded");
    assert!(output["limitations"].as_str().unwrap().contains("grid"));
    let doc = ws.call(
        "compile",
        json!({"workspace_id":first["workspace_id"],"target":"portable"}),
    )["document"]
        .clone();
    assert!(!doc.to_string().contains("prospector-decision-"));
    let report = &doc["experiment_history"][0];
    assert_eq!(report["verification"], "host_unverified");
    assert_eq!(report["result"], output["result"]["value"]);
    assert_eq!(report["method"], output["proposal"]["input"]);
    let target = Local::new();
    let cloned = target.call("import", json!({"legacy":doc,"operation_id":"transfer"}));
    assert_eq!(cloned["experiments"]["archived"][0], *report);
    assert_eq!(cloned["experiments"]["jobs"], json!([]));
    assert_eq!(cloned["experiments"]["settings"]["enabled"], false);
    assert!(cloned["experiments"]["settings"]["root"].is_null());
    let agent = target.call(
        "compile",
        json!({"workspace_id":cloned["workspace_id"],"target":"agent"}),
    );
    assert_eq!(agent["document"]["experiment_history"][0], *report);
    assert_eq!(agent["document"]["experiments"], json!([]));
    let mut invalid = doc.clone();
    invalid["experiment_history"][0]["verification"] = json!("succeeded");
    target.run(
        "import",
        json!({"legacy":invalid,"operation_id":"injected"}),
        false,
    );
    let mut unsafe_method = doc.clone();
    unsafe_method["experiment_history"][0]["method"] =
        json!({"backend":"container","spec":{"argv":["echo","hello"]}});
    target.run(
        "import",
        json!({"legacy":unsafe_method,"operation_id":"inject-command"}),
        false,
    );
}

#[test]
fn pending_jobs_follow_linked_prerequisites_and_ignore_unrelated_decisions() {
    let ws = Local::new();
    let start = ws.start(AUDIO);
    let linked = ws.edit(
        &start,
        "decide",
        json!({"decision_id":"delivery",
        "patch":{"objective":"When can we promise retrieval?", "depends_on":["main"]}}),
    );
    let delivery = ws.edit(
        &linked,
        "decide",
        json!({"decision_id":"service",
        "patch":{"objective":"How fast must export be?", "depends_on":["delivery"]}}),
    );
    let enabled = ws.edit(
        &delivery,
        "policy",
        json!({"policy":{"enabled":true,"require_approval":true}}),
    );
    let mut isolated = experiment();
    isolated["experiment"]["fact_refs"] = json!([]);
    let waiting = ws.edit(&enabled, "experiment", isolated);
    let adjacent = ws.edit(
        &waiting,
        "decide",
        json!({"decision_id":"art",
        "patch":{"objective":"Pick the poster title"}}),
    );
    assert_eq!(adjacent["experiments"]["jobs"][0]["status"], "pending");
    let revised = ws.edit(
        &adjacent,
        "correct",
        json!({"decision_id":"main",
        "patch":{"facts":[fact("cap",32.0,"MiB","hard_bound")]}}),
    );
    assert_eq!(revised["experiments"]["jobs"][0]["status"], "stale");
}

#[test]
fn source_ids_retain_case_and_punctuation_in_conversation() {
    let ws = Local::new();
    let inputs = ["CAP", "cap", "cap.", "limit."].map(|id| fact(id, 20.0, "MiB", "hard_bound"));
    let first = ws.call(
        "decide",
        json!({"operation_id":"case","patch":{"objective":"Review quotas","facts":inputs}}),
    );
    let send = |state: &Value, msg: &str| {
        ws.edit(state, "decide", json!({"provider":"disabled","text":msg}))
    };
    for ambiguous in ["Withdraw cap.", "Withdraw Cap", "Cap is 3 MiB."] {
        let reply = send(&first, ambiguous);
        assert!(reply["clarification"].is_string(), "{reply}");
        assert_eq!(reply["revision"], 1);
    }
    let second = send(&first, "CAP is 21 MiB.");
    assert_eq!(second["evidence"]["CAP"][1]["value"], 21.0);
    let third = send(&second, "Withdraw CAP");
    assert_eq!(third["evidence"]["CAP"][2]["withdrawn"], true);
    assert_eq!(third["evidence"]["cap"].as_array().unwrap().len(), 1);
    let fourth = send(&third, "Withdraw limit.");
    assert_eq!(fourth["evidence"]["limit."][1]["withdrawn"], true);
}

#[test]
fn a_new_scope_reopens_an_existing_commitment_and_cannot_reuse_the_old_advice() {
    let ws = Local::new();
    let start = ws.start(AUDIO);
    let committed = ws.edit(
        &start,
        "commit",
        json!({"patch":{"commitment":"Always preserve both masters"}}),
    );
    let scope = "Four disjoint captures plus one rolling window. Include page rounding.";
    for include_fact in [false, true] {
        let mut patch = json!({"scope":scope});
        if include_fact {
            patch["facts"] = json!([fact("cap", 32.0, "MiB", "hard_bound")]);
        }
        let view=ws.call("preview",json!({"workspace_id":committed["workspace_id"],"revision":committed["revision"],"patch":patch}));
        assert_eq!(view["decision"]["status"], "needs_review");
        assert_eq!(view["decision"]["stale"], true);
        assert!(view["decision"]["active_condition"].is_null());
        assert_eq!(view["decision"]["recommendation"], "");
    }
    let revised = ws.edit(&committed, "decide", json!({"patch":{"scope":scope}}));
    assert_eq!(revised["decision"]["status"], "needs_review");
    assert_eq!(revised["decision"]["stale"], true);
}

#[test]
fn linked_handoff_includes_only_the_inputs_used_by_its_reader() {
    let ws = Local::new();
    let inputs = |rev: f64| {
        json!([fact("quota",rev,"MiB","hard_bound"),
        {"id":"secretNote","source":"Private file","quote":"INTERNALONLY","text":format!("INTERNALONLY {rev}")}])
    };
    let start=ws.call("decide",json!({"operation_id":"start","patch":{"objective":"Manage the archive","facts":inputs(20.)}}));
    let linked = ws.edit(
        &start,
        "decide",
        json!({"decision_id":"report","patch":{"objective":"Confirm quota","sources":["quota"]}}),
    );
    let changed = ws.edit(
        &linked,
        "correct",
        json!({"decision_id":"main","patch":{"facts":inputs(25.)}}),
    );
    for target in ["short", "explanation", "agent"] {
        let doc = ws.call(
            "compile",
            json!({"workspace_id":changed["workspace_id"],"decision_id":"report","target":target}),
        );
        let text = doc.to_string();
        assert!(
            !text.contains("INTERNALONLY") && !text.contains("secretNote"),
            "{text}"
        );
        assert!(text.contains("quota") && text.contains("25"), "{text}");
    }
}

#[test]
fn undo_restores_the_original_adoption_and_the_reader_can_trace_it() {
    let ws = Local::new();
    let start = ws.start(CITY);
    let id = &start["workspace_id"];
    let preview=ws.call("preview",json!({"workspace_id":id,"revision":1,"patch":{"facts":[fact("latency",29.,"ms","hard_bound")]}}));
    let chosen = ws.edit(&start, "adopt", json!({"preview":preview["preview"]}));
    let correction = ws.edit(
        &chosen,
        "correct",
        json!({"patch":{"facts":[fact("latency",30.,"ms","hard_bound")]}}),
    );
    let inputs = || {
        ws.call("compile",json!({"workspace_id":id,"target":"agent"}))["document"]["adopted_inputs"].clone()
    };
    assert_eq!(inputs(), json!([]));
    let back = ws.edit(&correction, "undo", json!({}));
    assert_eq!(inputs(), json!(["latency"]));
    ws.edit(&back, "undo", json!({}));
    assert_eq!(inputs(), json!([]));
}

#[test]
fn concise_answers_never_promote_advice_that_contradicts_a_deterministic_verdict() {
    let ws = Local::new();
    let source: Value = serde_json::from_str(include_str!("../../../examples/joint.json")).unwrap();
    let mut graph = source["graph"].clone();
    graph["morphology_commitments"]["locked"] = json!({"Codec":"Compact"});
    let menu = json!({"evidence":"exact_additive","units":["hours","people"],"caps":[8,1],"fixed":[1,0],"target":"hours",
        "groups":[{"A":[6,2],"B":[7,2]}],"locked":[],"banned":[]});
    for (key, model, claim) in [
        ("joint", source["joint"].clone(), "cannot work"),
        ("menu", menu, "fixed rules"),
    ] {
        let output=ws.call("decide",json!({"operation_id":format!("check-{key}"),"max_words":14,"graph":graph,
            "patch":{"objective":"Choose the best option","recommendation":"Ship Compact immediately.","rationale":"It all fits.",
            "priority":"Ensure we retain every event and lose no prior information about the original plan.",(key):model}}));
        let answer = output["answer"].as_str().unwrap();
        assert!(
            answer.contains(claim)
                && !answer.contains("Ship Compact")
                && !answer.contains("It all fits"),
            "{answer}"
        );
        assert!(answer.split_whitespace().count() <= 14);
    }
}

#[test]
fn joint_handoff_keeps_constraints_without_copying_surrounding_board_notes() {
    let ws = Local::new();
    let source: Value = serde_json::from_str(include_str!("../../../examples/joint.json")).unwrap();
    let mut graph = source["graph"].clone();
    graph["board_nodes"] = json!([
        {"id":"a","text":"INTERNALONLY","kind":"idea","state":"lead"},
        {"id":"b","text":"INTERNALONLY","kind":"idea","state":"park","detail":"INTERNALONLY"},
        {"id":"c","text":"INTERNALONLY","kind":"idea","state":"open"}]);
    graph["board_edges"] = json!([{"a":"a","b":"b","kind":"clash"}]);
    graph["board_synced_sources"] = json!(["INTERNALONLY"]);
    let start=ws.call("decide",json!({"operation_id":"start","graph":graph,"patch":{"objective":"Choose a codec","joint":source["joint"]}}));
    let id = &start["workspace_id"];
    let doc = ws.call("compile", json!({"workspace_id":id,"target":"agent"}));
    assert!(!doc.to_string().contains("INTERNALONLY"));
    let replay = &doc["document"]["replay"][0]["request"];
    assert_eq!(replay["graph"]["board_nodes"].as_array().unwrap().len(), 2);
    let checked = ws.call("compare", replay.clone());
    assert_eq!(checked["result"], start["decision"]["witness"]);
}

#[test]
fn one_edit_updates_the_evidence_and_advice_without_replacing_an_owner_choice() {
    let ws = Local::new();
    let start = ws.call(
        "decide",
        json!({"operation_id":"one-step",
        "patch":{"objective":"Pick a version that fits","recommendation":"Use the full edition.",
            "facts":[fact("cap",144.0,"MiB","hard_bound"),fact("size",140.0,"MiB","exact")],
            "checks":[{"id":"fits","label":"Full edition","rule":{"kind":"compare",
            "left":{"fact":"size"},"op":"le","right":{"fact":"cap"}}}]}}),
    );
    let committed = ws.edit(
        &start,
        "commit",
        json!({"patch":{"commitment":"Use the full edition."}}),
    );
    let revised = ws.edit(
        &committed,
        "decide",
        json!({"patch":{
        "facts":[fact("cap",132.0,"MiB","hard_bound")],
        "recommendation":"Test the smaller edition instead.","next_test":"Measure its peak."}}),
    );
    assert_eq!(revised["revision"], 3);
    assert_eq!(revised["decision"]["status"], "needs_review");
    assert_eq!(revised["decision"]["commitment"], "Use the full edition.");
    assert_eq!(revised["decision"]["results"][0]["status"], "failed");
    assert!(
        revised["answer"]
            .as_str()
            .unwrap()
            .contains("Test the smaller edition")
    );
    let preview = ws.call(
        "preview",
        json!({"workspace_id":start["workspace_id"],"revision":3,
        "patch":{"facts":[{"id":"size","text":"Hypothetical edition","kind":"supplied",
            "source":"Owner proposal","quote":"What if the edition took 131 MiB?",
            "unit":"MiB","value":131,"quality":"exact"}]}}),
    );
    assert_eq!(preview["decision"]["results"][0]["status"], "met");
    assert_eq!(
        ws.call("get", json!({"workspace_id":start["workspace_id"]}))["decision"],
        revised["decision"]
    );
    let restored = ws.edit(&revised, "undo", json!({}));
    assert_eq!(
        restored["decision"]["recommendation"],
        "Use the full edition."
    );
    assert_eq!(restored["decision"]["results"][0]["status"], "met");
    assert_eq!(restored["decision"]["status"], "committed");
}

#[test]
fn a_named_root_and_archived_child_keep_their_titles_and_retry_receipts() {
    let ws = Local::new();
    let first = ws.call(
        "decide",
        json!({"operation_id":"new","decision_id":"queue","patch":{"objective":"Version one"}}),
    );
    let renamed = ws.edit(
        &first,
        "decide",
        json!({"patch":{"objective":"Version two"}}),
    );
    let child = ws.edit(
        &renamed,
        "decide",
        json!({"decision_id":"sizing","patch":{"objective":"Size the queue"}}),
    );
    let body = json!({"operation_id":"undo-child","workspace_id":first["workspace_id"],
        "revision":child["revision"],"decision_id":"sizing"});
    let original = ws.call("undo", body.clone());
    let snapshot = ws.disk(&first["workspace_id"]);
    let retry = ws.call("undo", body);
    assert_eq!(retry["focus"], "queue");
    assert_eq!(retry["decision"], original["decision"]);
    assert_eq!(retry["revision"], 4);
    assert_eq!(retry["replayed"], true);
    assert_eq!(ws.disk(&first["workspace_id"]), snapshot);
    assert_eq!(
        ws.call("list", json!({}))["workspaces"][0]["goal"],
        "Version two"
    );
    ws.edit(&retry, "undo", json!({}));
    assert_eq!(
        ws.call("list", json!({}))["workspaces"][0]["goal"],
        "Version one"
    );
}

#[test]
fn board_receipt_survives_archiving_the_original_decision() {
    let ws = Local::new();
    let main = ws.start(AUDIO);
    let child = ws.edit(
        &main,
        "decide",
        json!({"decision_id":"mix","patch":{"objective":"Mixdown"}}),
    );
    let map = ws.call(
        "canvas",
        json!({"workspace_id":main["workspace_id"],"decision_id":"mix"}),
    );
    let mut payload = json!({"decision_id":"mix","board":{"nodes":map["graph"]["board_nodes"],"edges":map["graph"]["board_edges"]}});
    payload["board"]["nodes"][0]["x"] = json!(411.5);
    let moved = ws.edit(&child, "board", payload.clone());
    let live = ws.edit(&moved, "undo", json!({"decision_id":"mix"}));
    assert_eq!(live["focus"], "main");
    let snapshot = ws.disk(&live["workspace_id"]);
    let replay = ws.edit(&child, "board", payload);
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["focus"], "main");
    assert_eq!(
        replay["graph"]["board_nodes"][0]["source_ref"],
        "decision:main"
    );
    assert_eq!(ws.disk(&live["workspace_id"]), snapshot);
}

#[test]
fn an_independent_joint_handoff_sends_only_the_required_graph_data() {
    let ws = Local::new();
    let source: Value = serde_json::from_str(include_str!("../../../examples/joint.json")).unwrap();
    let mut graph = source["graph"].clone();
    graph["title"] = json!("PRIVATE legacy project");
    graph["non_goals"] = json!(["PRIVATE boundary"]);
    graph["scenarios"] = json!([{"id":"internal","stimulus":"PRIVATE reminder","expected_outcome":"PRIVATE result"}]);
    graph["modules"] = json!([
        {"id":"elsewhere","name":"PRIVATE group","purpose":"PRIVATE purpose",
         "decisions":[{"id":"unrelated","title":"PRIVATE question","status":"tentative","selected":"PRIVATE idea","rationale":"PRIVATE context"}]},
        {"id":"fixed","name":"PRIVATE budget","purpose":"PRIVATE owner",
         "resource_draws":{"ram":{"lower":1,"upper":1,"unit":"MiB","provenance":"PRIVATE org"}},
         "decisions":[{"id":"Codec","title":"PRIVATE reason","status":"locked","selected":"Fast","rationale":"PRIVATE selection"}]}
    ]);
    let main = ws.call(
        "create",
        json!({"operation_id":"context","graph":graph,"text":"PRIVATE original"}),
    );
    let child = ws.edit(
        &main,
        "decide",
        json!({"decision_id":"child","patch":{"objective":"Choose RAM","joint":source["joint"]}}),
    );
    let doc = ws.call(
        "compile",
        json!({"workspace_id":main["workspace_id"],"decision_id":"child","target":"agent"}),
    );
    assert!(!doc.to_string().contains("PRIVATE"));
    let replay = &doc["document"]["replay"][0]["request"];
    assert_eq!(replay["graph"]["modules"].as_array().unwrap().len(), 1);
    let result = ws.call("compare", replay.clone());
    assert_eq!(result["result"], child["decision"]["witness"]);
    assert_eq!(result["result"]["status"], "repaired");
}

#[test]
fn an_owner_commitment_keeps_the_check_that_triggered_the_applicable_alternative() {
    let ws = Local::new();
    let original = ws.start(CITY);
    let adopted = ws.edit(
        &original,
        "correct",
        json!({"patch":{"facts":[fact("latency",29.0,"ms","hard_bound")]}}),
    );
    let committed = ws.edit(
        &adopted,
        "commit",
        json!({"patch":{"commitment":"Keep the full evidence using compression"}}),
    );
    assert_eq!(committed["leading_check"], "inline-speed");
    let revised = ws.edit(
        &committed,
        "correct",
        json!({"patch":{"facts":[fact("latency",25.0,"ms","hard_bound")]}}),
    );
    assert_eq!(revised["leading_check"], "inline-speed");
    assert_eq!(revised["decision"]["status"], "needs_review");
    let restored = ws.edit(&revised, "undo", json!({}));
    assert_eq!(restored["leading_check"], "inline-speed");
    assert_eq!(restored["decision"]["status"], "committed");
}

#[test]
fn integer_factors_round_trip_without_creating_untracked_evidence() {
    let ws = Local::new();
    let rule = json!({"kind":"compare","left":{"div":[{"sub":[{"fact":"total"},{"mul":[{"fact":"gap"},6]}]},7]},"op":"ge","right":{"fact":"minimum"}});
    let start=ws.call("decide",json!({"operation_id":"fixed-factor","patch":{"objective":"Check the equal allocation",
        "facts":[fact("total",234.0,"min","exact"),fact("gap",4.0,"min","exact"),fact("minimum",30.0,"min","hard_bound")],
        "checks":[{"id":"slots","label":"Equal access","rule":rule}]}}));
    let result = &start["decision"]["results"][0];
    assert_eq!(result["status"], "met");
    assert_eq!(result["inputs"].as_object().unwrap().len(), 3);
    assert!(
        start["answer"]
            .as_str()
            .unwrap()
            .contains("fixed dimensionless factors (6, 7)")
    );
    let packet = ws.call(
        "compile",
        json!({"workspace_id":start["workspace_id"],"target":"agent"}),
    );
    let replay = &packet["document"]["replay"][0]["request"];
    assert_eq!(&replay["rule"], &rule);
    assert_eq!(
        ws.call("compare", replay.clone())["result"]["summary"],
        result["summary"]
    );
    let changed = ws.edit(
        &start,
        "correct",
        json!({"patch":{"facts":[fact("total",220.0,"min","hard_bound")]}}),
    );
    assert_eq!(changed["decision"]["results"][0]["status"], "failed");
    for invalid in [
        json!(-1),
        json!(0.5),
        json!(4294967296u64),
        json!({"factor":9}),
        json!({"unknown":2}),
    ] {
        let mut body = replay.clone();
        body["rule"]["left"]["div"][1] = invalid;
        assert_eq!(ws.run("compare", body, false)["code"], "invalid");
    }
}

#[test]
fn highest_feasible_menu_survives_preview_adoption_reopening_and_replay() {
    let ws = Local::new();
    let mut menu = json!({"evidence":"exact_additive","units":["minutes"],"caps":[240],"fixed":[24],
        "target":"minutes","groups":[{"7 at 28":[196],"7 at 29":[203],"7 at 30":[210],"7 at 31":[217],"7 at 32":[224]}],
        "locked":[],"banned":[]});
    let start = ws.call("decide", json!({"operation_id":"reserve","patch":{"objective":"Allocate seven equal visits","menu":menu}}));
    let id = &start["workspace_id"];
    let disk = ws.disk(id);
    assert_eq!(
        start["decision"]["comparison"]["outcome"]["best"]["at"],
        220
    );
    assert!(
        start["decision"]["menu"]
            .get("maximize_within_limit")
            .is_none()
    );
    menu["maximize_within_limit"] = json!(true);
    let preview = ws.call(
        "preview",
        json!({"workspace_id":id,"revision":1,"patch":{"menu":menu}}),
    );
    assert_eq!(ws.disk(id), disk);
    let saved = ws.edit(&start, "adopt", json!({"preview":preview["preview"]}));
    let report = &saved["decision"]["comparison"];
    assert_eq!(report["outcome"]["best"]["at"], 234);
    assert_eq!(report["range"]["next"]["increase"], 1);
    assert!(saved["answer"].as_str().unwrap().contains("7 at 30"));
    let packet = ws.call("compile", json!({"workspace_id":id,"target":"agent"}));
    let replay = &packet["document"]["replay"][0]["request"];
    assert_eq!(replay["menu"]["maximize_within_limit"], true);
    assert_eq!(&ws.call("compare", replay.clone())["result"], report);
    menu["caps"] = json!([219]);
    let failed = ws.call("compare", json!({"menu":menu}));
    assert!(failed["result"]["outcome"]["best"].is_null());
    assert_eq!(failed["result"]["range"]["next"]["at"], 220);
}
