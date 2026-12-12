//! End-to-end CLI tests for the Phase 2.1 headless elicitation session
//! (`session init|step|finalize`) using the deterministic offline mock
//! provider — fast, no network, no subscription CLI required.

use std::io::Write;
use std::process::{Command, Output};

fn prospector(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_prospector"))
        .args(args)
        .output()
        .expect("prospector binary should run")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn temp_state_path(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "prospector_phase2_{}_{}_{}.json",
        std::process::id(),
        name,
        nanos
    ))
}

fn write_temp(name: &str, contents: &str) -> std::path::PathBuf {
    let path = temp_state_path(name);
    let mut file = std::fs::File::create(&path).expect("create temp file");
    file.write_all(contents.as_bytes()).expect("write temp file");
    path
}

#[test]
fn mock_session_init_step_finalize_both_flow() {
    let state_path = temp_state_path("flow");
    let state_str = state_path.to_string_lossy().into_owned();

    // init: Turn-0 enumeration via mock -> first probe emitted as JSON.
    let out = prospector(&[
        "session", "init",
        "--domain", "hardware-design",
        "--goal", "Design a cheap 2-year outdoor orchard sensor node, pilot in 6 weeks",
        "--provider", "mock",
        "--out", &state_str,
    ]);
    assert!(out.status.success(), "init stderr: {}", stderr(&out));
    let init_json: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("init stdout is JSON");
    assert_eq!(init_json["status"], "probe", "{init_json}");
    // First probe is solver-ranked (mock hardware graph: the cold-TX boundary
    // scenario wins on Plan-EIG/cost over the space splitters).
    assert!(
        ["space_splitter", "boundary_scenario", "tension_cloud", "hidden_warrant", "expanded_tradeoff"]
            .contains(&init_json["probe"]["kind"].as_str().unwrap()),
        "{init_json}"
    );
    assert!(!init_json["probe"]["question"].as_str().unwrap().is_empty());
    assert!(!init_json["probe"]["rationale"].as_str().unwrap().is_empty());
    assert_eq!(init_json["probe"]["expanded_options"].as_array().unwrap().len(), 5);

    // state file: rich possibility space + hypothesis particle set.
    let state_text = std::fs::read_to_string(&state_path).expect("state file written");
    let state: serde_json::Value = serde_json::from_str(&state_text).expect("state is JSON");
    let dims = state["graph"]["morphology"]["dimensions"].as_array().unwrap();
    let arch = dims.iter().find(|d| d["id"] == "archetype").expect("archetype dimension");
    assert_eq!(arch["options"].as_array().unwrap().len(), 3, "mock AtomicFacts archetypes: {arch}");
    assert!(state["graph"]["resource_borders"].as_array().unwrap().len() >= 2);
    assert!(state["hypotheses"].as_array().unwrap().len() >= 3);
    assert_eq!(state["pending_probe"]["id"], init_json["probe"]["id"]);

    // step: free-text answer naming concrete mock options -> locked, next probe.
    let out = prospector(&[
        "session", "step",
        "--state", &state_str,
        "--answer", "PreferA \u{2014} Li-SOCl2 primary cell + hybrid pulse cap + off-the-shelf LoRa carrier please",
        "--provider", "mock",
    ]);
    assert!(out.status.success(), "step stderr: {}", stderr(&out));
    let step_json: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("step stdout is JSON");
    assert!(step_json["status"] == "probe" || step_json["status"] == "stop", "{step_json}");
    let state2: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(state2["turn_history"].as_array().unwrap().len(), 2, "turn0 + one step: {state2}");
    let locked = &state2["graph"]["morphology_commitments"]["locked"];
    // The head probe is now the archetype splitter: PreferA narrows to its
    // side (SBCE) instead of prematurely locking one option, and the mock
    // step's rejected siblings are eliminated via nogoods.
    let nogoods = &state2["graph"]["morphology_commitments"]["nogoods"].to_string();
    assert!(nogoods.contains("BLE mesh") || locked["archetype"].as_str().is_some_and(|v| v.contains("Li-SOCl2")), "locked: {locked}, nogoods: {nogoods}");

    // finalize --target both: human report + agent bundle wrapper.
    let out = prospector(&["session", "finalize", "--state", &state_str, "--target", "both"]);
    assert!(out.status.success(), "finalize stderr: {}", stderr(&out));
    let fin: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("finalize both is JSON");
    assert!(fin["human_report"].as_str().unwrap().contains("Li-SOCl2"), "{fin}");
    // Task 6 N1: `session init` mints a unique durable board id
    // instead of reusing the domain-shared core session id.
    let workspace_id = fin["agent_bundle"]["workspace_id"].as_str().expect("workspace id");
    assert_ne!(workspace_id, "session-hardware_design");
    assert_eq!(workspace_id, state2["graph"]["id"].as_str().unwrap());
    assert!(!fin["agent_bundle"]["module_tasks"].as_array().unwrap().is_empty());

    // finalize --target human is plain text; --target agent is a bundle.
    let out = prospector(&["session", "finalize", "--state", &state_str, "--target", "human"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("# "), "{}", stdout(&out));
    let out = prospector(&["session", "finalize", "--state", &state_str, "--target", "agent"]);
    assert!(out.status.success());
    let bundle: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(bundle["domain_id"], "hardware-design");

    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn mock_session_other_domain_and_scenario_alias() {
    let state_path = temp_state_path("research");
    let state_str = state_path.to_string_lossy().into_owned();
    let out = prospector(&[
        "session", "init",
        "--domain", "research_study",
        "--goal", "Does the AI code-review assistant reduce production bugs?",
        "--provider", "mock",
        "--out", &state_str,
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let init_json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(init_json["status"], "probe", "{init_json}");
    let state: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(state["graph"]["domain_id"], "research");
    let dims = state["graph"]["morphology"]["dimensions"].as_array().unwrap();
    assert!(dims.iter().any(|d| d["id"] == "archetype" && d["options"].as_array().is_some_and(|o| o.len() == 3)), "expected archetype dimension, got {dims:?}");
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn session_errors_are_clean_failures() {
    // Unknown domain.
    let out = prospector(&[
        "session", "init", "--domain", "nope-unknown", "--goal", "x", "--provider", "mock",
        "--out", "/tmp/never.json",
    ]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unknown domain"), "{}", stderr(&out));

    // Missing --goal value: '--goal --provider' must fail cleanly, not
    // swallow '--provider' as the goal text.
    let out = prospector(&["session", "init", "--goal", "--provider", "mock"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--goal"), "{}", stderr(&out));

    // Missing --goal.
    let out = prospector(&["session", "init", "--domain", "hardware-design", "--provider", "mock"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--goal"), "{}", stderr(&out));

    // Step without --answer (state need not load first: answer check precedes provider use,
    // but a minimal valid state is supplied anyway).
    let path = write_temp("bogus", "{}");
    let path_str = path.to_string_lossy().into_owned();
    let out = prospector(&["session", "step", "--state", &path_str, "--provider", "mock"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--answer"), "{}", stderr(&out));
    let _ = std::fs::remove_file(&path);

    // Unknown provider.
    let out = prospector(&[
        "session", "init", "--domain", "hardware-design", "--goal", "x", "--provider", "gpt-xyz",
    ]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unknown provider"), "{}", stderr(&out));

    // Unknown subcommand.
    let out = prospector(&["session", "bogus"]);
    assert!(!out.status.success());
}

#[test]
fn step_after_stop_is_noop_without_llm_or_new_turns() {
    // Init a real mock session, then flip it to stopped: a further step must
    // return STOP immediately without calling the provider or appending turns.
    let state_path = temp_state_path("stopped");
    let state_str = state_path.to_string_lossy().into_owned();
    let out = prospector(&[
        "session", "init", "--domain", "hardware-design",
        "--goal", "Design a cheap 2-year outdoor orchard sensor node",
        "--provider", "mock", "--out", &state_str,
    ]);
    assert!(out.status.success(), "init stderr: {}", stderr(&out));
    let mut state: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    let turns_before = state["turn_history"].as_array().unwrap().len();
    state["stopped"] = serde_json::Value::Bool(true);
    state["pending_probe"] = serde_json::Value::Null;
    state["stop_reason"] = serde_json::Value::String("converged".to_string());
    std::fs::write(&state_path, serde_json::to_string_pretty(&state).unwrap()).unwrap();

    let out = prospector(&[
        "session", "step", "--state", &state_str,
        "--answer", "this answer must be ignored", "--provider", "mock",
    ]);
    assert!(out.status.success(), "step stderr: {}", stderr(&out));
    let step_json: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("step stdout is JSON");
    assert_eq!(step_json["status"], "stop", "{step_json}");
    assert_eq!(step_json["probe"], serde_json::Value::Null);
    let after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(after["turn_history"].as_array().unwrap().len(), turns_before, "no turns appended after stop");
    assert_eq!(after["stop_reason"], "converged");
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn help_lists_session_commands() {
    let out = prospector(&["--help"]);
    assert!(out.status.success());
    let text = stdout(&out);
    assert!(text.contains("session init"), "{text}");
    assert!(text.contains("session step"), "{text}");
    assert!(text.contains("session finalize"), "{text}");
}

#[test]
fn finalize_format_auto_detects_and_empty_custom_rejected() {
    let state_path = temp_state_path("fmtauto");
    let state_str = state_path.to_string_lossy().into_owned();
    let out = prospector(&[
        "session", "init", "--domain", "hardware-design",
        "--goal", "Design a cheap 2-year outdoor orchard sensor node",
        "--provider", "mock", "--out", &state_str,
    ]);
    assert!(out.status.success(), "init stderr: {}", stderr(&out));
    // --format auto wires to detect_output_format: hardware domain -> Spec.
    let out = prospector(&["session", "finalize", "--state", &state_str, "--target", "human", "--format", "auto"]);
    assert!(out.status.success(), "finalize stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("# System Specification"), "auto should detect spec format: {text}");
    // Explicit recipe format renders the recipe card.
    let out = prospector(&["session", "finalize", "--state", &state_str, "--target", "human", "--format", "recipe"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("## Ingredients & Components"), "{}", stdout(&out));
    // Empty custom name is a clean failure, not an empty-titled document.
    let out = prospector(&["session", "finalize", "--state", &state_str, "--target", "human", "--format", "custom:"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("custom"), "{}", stderr(&out));
    let _ = std::fs::remove_file(&state_path);
}
