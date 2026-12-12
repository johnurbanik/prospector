//! End-to-end CLI tests for the Phase 1 `check` / `demo --check` subcommands.
//! These exercise the compiled `prospector` binary exactly as a user would.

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

#[test]
fn demo_check_reports_cross_domain_conflict_dsm_cycle_and_wait_rule() {
    let out = prospector(&["demo", "--check"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("# Workspace check: hw-sensor-rev1"), "{text}");
    assert!(text.contains("Feasible: false"), "{text}");
    assert!(text.contains("CROSS-DOMAIN"), "{text}");
    // The single QuickXplain pass spans all three kernel-1 domains.
    for domain in ["Morphology", "Argumentation", "ResourceBorder"] {
        assert!(text.contains(domain), "missing {domain} in:\n{text}");
    }
    assert!(text.contains("Preferred relaxation (MCS)"), "{text}");
    assert!(text.contains("Cyclic cluster"), "{text}");
    assert!(text.contains("WAIT:"), "{text}");
    assert!(text.contains("16 time units"), "{text}");
    assert!(text.contains("Argument acceptance (grounded)"), "{text}");
}

#[test]
fn demo_check_json_emits_structured_diagnostics() {
    let out = prospector(&["demo", "--check", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("\"workspace_id\": \"hw-sensor-rev1\""), "{text}");
    assert!(text.contains("\"feasible\": false"), "{text}");
    assert!(text.contains("\"cross_domain\": true"), "{text}");
    // P1-2: state derives from the lock-respecting booked total
    // (24.5 fixed lower + option lower 6.5 = 31 > 30 ceiling) -> overrun.
    assert!(text.contains("\"state\": \"overrun\""), "{text}");
}

const HEALTHY_GRAPH: &str = r#"{
  "id": "healthy-1",
  "title": "Healthy",
  "domain_id": "general",
  "vision_statement": "",
  "non_goals": [],
  "phase": "possibility_space",
  "modules": [],
  "seams": [],
  "resource_borders": [],
  "morphology": null,
  "temporal_links": [],
  "scenarios": [],
  "probe_history": []
}"#;

fn write_temp_graph(name: &str, contents: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "prospector_cli_check_{}_{}.json",
        std::process::id(),
        name
    ));
    let mut file = std::fs::File::create(&path).expect("create temp graph file");
    file.write_all(contents.as_bytes()).expect("write temp graph");
    path
}

#[test]
fn check_on_legacy_json_without_commitments_field_succeeds() {
    // HEALTHY_GRAPH deliberately omits `morphology_commitments` (added in
    // Phase 1): the serde default must keep pre-Phase-1 files loading.
    let path = write_temp_graph("healthy", HEALTHY_GRAPH);
    let path_str = path.to_string_lossy().into_owned();
    let out = prospector(&["check", &path_str]);
    let _ = std::fs::remove_file(&path);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("# Workspace check: healthy-1"), "{text}");
    assert!(text.contains("Feasible: true"), "{text}");
    assert!(text.contains("Issues (0)"), "{text}");
}

#[test]
fn check_json_on_temp_file_succeeds() {
    let path = write_temp_graph("healthy_json", HEALTHY_GRAPH);
    let path_str = path.to_string_lossy().into_owned();
    let out = prospector(&["check", &path_str, "--json"]);
    let _ = std::fs::remove_file(&path);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("\"workspace_id\": \"healthy-1\""), "{text}");
    assert!(text.contains("\"feasible\": true"), "{text}");
}

#[test]
fn check_missing_file_fails_with_error() {
    let out = prospector(&["check", "/definitely/not/a/real/workspace.json"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("error"), "stderr: {}", stderr(&out));
}

#[test]
fn legacy_demo_compile_output_is_unchanged() {
    let out = prospector(&["demo"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Environmental Sensor Node Rev 1"), "{text}");
}

#[test]
fn check_json_flag_may_precede_the_path() {
    let path = write_temp_graph("healthy_json_first", HEALTHY_GRAPH);
    let path_str = path.to_string_lossy().into_owned();
    let out = prospector(&["check", "--json", &path_str]);
    let _ = std::fs::remove_file(&path);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("\"workspace_id\": \"healthy-1\""), "{text}");
    assert!(text.contains("\"feasible\": true"), "{text}");
}

#[test]
fn check_infinite_coupling_strength_does_not_panic() {
    // P0-1 regression: "inf" coupling strengths previously panicked the
    // binary (exit 101) inside the DSM tear DP.
    let graph = r#"{
      "id": "inf-coupling",
      "title": "Inf coupling",
      "modules": [
        {"id": "a", "name": "A", "purpose": "", "decisions": [], "arguments": [], "resource_draws": {}},
        {"id": "b", "name": "B", "purpose": "", "decisions": [], "arguments": [], "resource_draws": {}}
      ],
      "seams": [
        {"id": "s1", "source_module_id": "a", "target_module_id": "b", "interface_contract": "", "coupling_strength": "inf"},
        {"id": "s2", "source_module_id": "b", "target_module_id": "a", "interface_contract": "", "coupling_strength": "1e309"}
      ],
      "resource_borders": [],
      "morphology": null,
      "temporal_links": [],
      "scenarios": [],
      "probe_history": []
    }"#;
    let path = write_temp_graph("inf_coupling", graph);
    let path_str = path.to_string_lossy().into_owned();
    let out = prospector(&["check", &path_str, "--json"]);
    let _ = std::fs::remove_file(&path);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("\"workspace_id\": \"inf-coupling\""), "{text}");
    assert!(!text.contains("-0.0"), "no negative-zero output:\n{text}");
}
