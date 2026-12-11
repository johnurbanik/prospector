//! End-to-end CLI tests for Phase 2.2 Personal Brain commands
//! (`brain list|resolve|add|edit|move|forget|mine|inbox|approve|reject`)
//! and Turn-0 Memory Chip seeding in `session init`, all offline.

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

fn temp_root(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "prospector_brain_cli_{}_{}_{}",
        std::process::id(),
        name,
        nanos
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp root");
    dir
}

fn ok(args: &[&str]) -> String {
    let out = prospector(args);
    assert!(out.status.success(), "args={args:?} stderr={}", stderr(&out));
    stdout(&out)
}

fn json_of(args: &[&str]) -> serde_json::Value {
    let text = ok(args);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout not JSON ({e}): {text}"))
}

fn ids_of(entries: &serde_json::Value) -> Vec<String> {
    entries
        .as_array()
        .expect("entry array")
        .iter()
        .filter_map(|e| e["id"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn brain_crud_ancestor_isolation_traversal_and_move() {
    let root = temp_root("crud");
    let brain = root.join("brain");
    let brain_s = brain.to_string_lossy().into_owned();

    let out = ok(&["brain", "add", "--dir", &brain_s, "--scope", "root", "--kind", "interaction_style", "--id", "root-style", "--text", "prefers concise probes"]);
    assert!(out.contains("root-style") && out.contains("prefers concise probes"), "{out}");
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "side-projects", "--kind", "soft_prior", "--id", "sp-general", "--text", "weekend projects only"]);
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "side-projects/hardware", "--kind", "default_border", "--id", "hw-bom", "--text", "BOM <= $50", "--border-id", "unit_bom_usd", "--border-ceiling", "50", "--border-unit", "USD"]);
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "life/food-dinner", "--kind", "hard_veto", "--id", "food-peanut", "--text", "peanut allergy never peanut oil"]);
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "work/engineering", "--kind", "hard_veto", "--id", "work-saas", "--text", "no cloud SaaS lock-in"]);
    // --notes is redacted on add/edit, exactly like --text.
    let notes_out = ok(&["brain", "add", "--dir", &brain_s, "--scope", "root", "--kind", "soft_prior", "--id", "notes-test", "--text", "notes redaction check", "--notes", "db --password=NotesSecret12345 and token NotesTokSecret678"]);
    assert!(!notes_out.contains("NotesSecret12345") && !notes_out.contains("NotesTokSecret678"), "notes leaked on add: {notes_out}");
    assert!(notes_out.contains("REDACTED"), "notes placeholder missing: {notes_out}");
    let notes_edit = ok(&["brain", "edit", "--dir", &brain_s, "--id", "notes-test", "--notes", "Authorization: Bearer NotesBearerSecret99"]);
    assert!(!notes_edit.contains("NotesBearerSecret99"), "notes leaked on edit: {notes_edit}");
    let listed = json_of(&["brain", "list", "--dir", &brain_s, "--json"]);
    let notes_entry = listed.as_array().unwrap().iter().find(|e| e["id"] == "notes-test").expect("notes entry listed");
    assert!(!notes_entry["notes"].as_str().unwrap().contains("NotesBearerSecret99"));
    assert!(notes_entry["notes"].as_str().unwrap().contains("REDACTED"));
    ok(&["brain", "forget", "--dir", &brain_s, "--id", "notes-test"]);
    assert!(brain.join("root.toml").is_file());
    assert!(brain.join("side-projects/hardware.toml").is_file());

    let all = json_of(&["brain", "list", "--dir", &brain_s, "--json"]);
    assert_eq!(ids_of(&all).len(), 5, "{all}");
    let dinner_only = json_of(&["brain", "list", "--dir", &brain_s, "--scope", "life/food-dinner", "--json"]);
    assert_eq!(ids_of(&dinner_only), vec!["food-peanut".to_string()]);

    // Ancestor-only: root -> side-projects -> side-projects/hardware.
    let resolved = json_of(&["brain", "resolve", "--dir", &brain_s, "--scope", "side-projects/hardware", "--json"]);
    assert_eq!(ids_of(&resolved), vec!["root-style".to_string(), "sp-general".to_string(), "hw-bom".to_string()], "{resolved}");
    let resolved_text = serde_json::to_string(&resolved).unwrap();
    assert!(!resolved_text.contains("peanut") && !resolved_text.contains("SaaS"), "sibling leakage: {resolved_text}");
    let hw = &resolved.as_array().unwrap()[2];
    assert_eq!(hw["border_hint"]["ceiling"], 50.0);
    assert_eq!(hw["border_hint"]["border_id"], "unit_bom_usd");

    // Edit: deactivate hides from resolve; reactivate restores.
    let edited = ok(&["brain", "edit", "--dir", &brain_s, "--id", "hw-bom", "--text", "BOM <= $40", "--kind", "capability", "--active", "false"]);
    assert!(edited.contains("BOM <= $40"));
    let resolved2 = json_of(&["brain", "resolve", "--dir", &brain_s, "--scope", "side-projects/hardware", "--json"]);
    assert_eq!(ids_of(&resolved2), vec!["root-style".to_string(), "sp-general".to_string()]);
    ok(&["brain", "edit", "--dir", &brain_s, "--id", "hw-bom", "--active", "true", "--kind", "default_border"]);

    // Move across branches + forget.
    ok(&["brain", "move", "--dir", &brain_s, "--id", "food-peanut", "--to", "life/health"]);
    assert_eq!(ids_of(&json_of(&["brain", "list", "--dir", &brain_s, "--scope", "life/health", "--json"])), vec!["food-peanut".to_string()]);
    assert!(json_of(&["brain", "list", "--dir", &brain_s, "--scope", "life/food-dinner", "--json"]).as_array().unwrap().is_empty());
    ok(&["brain", "forget", "--dir", &brain_s, "--id", "work-saas"]);
    assert!(!ids_of(&json_of(&["brain", "list", "--dir", &brain_s, "--json"])).contains(&"work-saas".to_string()));

    // Path traversal + invalid kind are clean failures; nothing escapes.
    let bad = prospector(&["brain", "add", "--dir", &brain_s, "--scope", "../evil", "--text", "escape"]);
    assert!(!bad.status.success());
    assert!(stderr(&bad).contains("invalid scope"), "{}", stderr(&bad));
    assert!(!root.join("evil.toml").exists());
    let bad_kind = prospector(&["brain", "add", "--dir", &brain_s, "--scope", "root", "--kind", "bogus", "--text", "x"]);
    assert!(!bad_kind.status.success() && stderr(&bad_kind).contains("unknown memory kind"), "{}", stderr(&bad_kind));
    let bad_active = prospector(&["brain", "edit", "--dir", &brain_s, "--id", "hw-bom", "--active", "maybe"]);
    assert!(!bad_active.status.success());
    let missing = prospector(&["brain", "resolve", "--dir", &brain_s]);
    assert!(!missing.status.success() && stderr(&missing).contains("--scope"));
    let forget_missing = prospector(&["brain", "forget", "--dir", &brain_s, "--id", "nope"]);
    assert!(!forget_missing.status.success());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn brain_mine_dry_run_inbox_approve_reject_and_no_secret_leak() {
    let root = temp_root("mine");
    let brain = root.join("brain");
    let brain_s = brain.to_string_lossy().into_owned();
    let transcripts = root.join("transcripts");
    std::fs::create_dir_all(&transcripts).unwrap();
    let secret = "sk-ant-api03-SECRETLEAKME1234567890abcdef";
    std::fs::write(transcripts.join("session.jsonl"), format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"I prefer concise probes and visual buckets over long quizzes. My key is {secret} do not share\"}}]}}}}\n")).unwrap();
    std::fs::write(transcripts.join("notes.txt"), "I own a 3D printer and hot-air rework station for PCB work. Keep BOM under $50 for hardware side projects. I have a peanut allergy and never use peanut oil at dinner. Authorization: Bearer abcdef0123456789tokensecret should not leak. {\"password\": \"CliQuotedPass123456\"} --api-key=CliFlagKey1234567 --password CliFlagPass123456 hf_CliHfSecret1234567890abc postgres://alice:Pa#ssCli99@db.local/app x-api-key: CliXApiKey1234567 DB_PASS=CliDbPass12345678\n").unwrap();
    let t_s = transcripts.to_string_lossy().into_owned();
    let bearer = "abcdef0123456789tokensecret";

    // Dry-run: candidates printed, nothing written anywhere.
    let dry_args: Vec<&str> = vec!["brain", "mine", "--dir", &brain_s, "--sources", "claude", "--transcript-dir", &t_s, "--provider", "mock", "--dry-run", "--json"];
    let dry_text = ok(&dry_args);
    assert!(!dry_text.contains(secret) && !dry_text.contains(bearer), "dry-run leaked: {dry_text}");
    for leaked in ["CliQuotedPass123456", "CliFlagKey1234567", "CliFlagPass123456", "hf_CliHfSecret1234567890abc", "Pa#ssCli99", "CliXApiKey1234567", "CliDbPass12345678"] {
        assert!(!dry_text.contains(leaked), "dry-run leaked P0 secret {leaked}: {dry_text}");
    }
    let dry: serde_json::Value = serde_json::from_str(&dry_text).unwrap();
    assert_eq!(dry["dry_run"], true);
    assert!(dry["candidates"].as_array().unwrap().len() >= 3, "{dry}");
    assert!(!brain.join("inbox.toml").exists(), "dry-run wrote inbox");
    assert!(json_of(&["brain", "list", "--dir", &brain_s, "--json"]).as_array().unwrap().is_empty());

    // Live mine: inbox staging only; Brain scope files untouched.
    let mine_text = ok(&["brain", "mine", "--dir", &brain_s, "--sources", "claude", "--transcript-dir", &t_s, "--provider", "mock", "--json"]);
    assert!(!mine_text.contains(secret) && !mine_text.contains(bearer), "mine leaked: {mine_text}");
    for leaked in ["CliQuotedPass123456", "CliFlagKey1234567", "CliFlagPass123456", "hf_CliHfSecret1234567890abc", "Pa#ssCli99", "CliXApiKey1234567", "CliDbPass12345678"] {
        assert!(!mine_text.contains(leaked), "mine leaked P0 secret {leaked}: {mine_text}");
    }
    let mined: serde_json::Value = serde_json::from_str(&mine_text).unwrap();
    assert_eq!(mined["dry_run"], false);
    assert!(!mined["candidates"].as_array().unwrap().is_empty());
    let inbox_toml = std::fs::read_to_string(brain.join("inbox.toml")).unwrap();
    assert!(!inbox_toml.contains(secret) && !inbox_toml.contains(bearer), "inbox.toml leaked");
    for leaked in ["CliQuotedPass123456", "CliFlagKey1234567", "CliFlagPass123456", "hf_CliHfSecret1234567890abc", "Pa#ssCli99", "CliXApiKey1234567", "CliDbPass12345678"] {
        assert!(!inbox_toml.contains(leaked), "inbox.toml leaked P0 secret {leaked}");
    }
    assert!(json_of(&["brain", "list", "--dir", &brain_s, "--json"]).as_array().unwrap().is_empty(), "mining must not mutate Brain");

    let inbox = json_of(&["brain", "inbox", "--dir", &brain_s, "--json"]);
    let candidates = inbox.as_array().unwrap().clone();
    assert!(candidates.len() >= 3, "{inbox}");
    assert!(candidates.iter().all(|c| c["provenance"].to_string().contains("mined")));
    let printer = candidates.iter().find(|c| c["text"].as_str().unwrap_or_default().contains("3D printer")).expect("printer candidate").clone();
    let allergy = candidates.iter().find(|c| c["text"].as_str().unwrap_or_default().contains("peanut")).expect("allergy candidate").clone();

    // Approve printer into hardware (already its proposed scope).
    let approved = ok(&["brain", "approve", "--dir", &brain_s, "--id", printer["id"].as_str().unwrap()]);
    assert!(approved.contains("3D printer"), "{approved}");
    let resolved = json_of(&["brain", "resolve", "--dir", &brain_s, "--scope", "side-projects/hardware", "--json"]);
    assert!(ids_of(&resolved).contains(&printer["id"].as_str().unwrap().to_string()), "{resolved}");
    // Approved text resolves only in hardware ancestors, not dinner.
    let dinner = json_of(&["brain", "resolve", "--dir", &brain_s, "--scope", "life/food-dinner", "--json"]);
    assert!(!ids_of(&dinner).contains(&printer["id"].as_str().unwrap().to_string()));

    // Reject allergy candidate: never enters Brain.
    ok(&["brain", "reject", "--dir", &brain_s, "--id", allergy["id"].as_str().unwrap()]);
    assert!(!ids_of(&json_of(&["brain", "inbox", "--dir", &brain_s, "--json"])).contains(&allergy["id"].as_str().unwrap().to_string()));
    assert!(!ids_of(&json_of(&["brain", "list", "--dir", &brain_s, "--json"])).contains(&allergy["id"].as_str().unwrap().to_string()));

    // Approve with scope override.
    let inbox2 = json_of(&["brain", "inbox", "--dir", &brain_s, "--json"]);
    if let Some(first) = inbox2.as_array().unwrap().first().cloned() {
        let fid = first["id"].as_str().unwrap().to_string();
        ok(&["brain", "approve", "--dir", &brain_s, "--id", &fid, "--scope", "root"]);
        assert!(ids_of(&json_of(&["brain", "list", "--dir", &brain_s, "--scope", "root", "--json"])).contains(&fid));
    }
    // Errors.
    assert!(!prospector(&["brain", "approve", "--dir", &brain_s, "--id", "nope"]).status.success());
    assert!(!prospector(&["brain", "reject", "--dir", &brain_s, "--id", "nope"]).status.success());
    assert!(!prospector(&["brain", "mine", "--dir", &brain_s, "--sources", "bogus", "--provider", "mock"]).status.success());
    assert!(!prospector(&["brain", "mine", "--dir", &brain_s, "--sources", "claude", "--transcript-dir", &t_s, "--since", "bogus"]).status.success());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn session_init_seeds_chips_and_ignore_is_session_only() {
    let root = temp_root("session");
    let brain = root.join("brain");
    let brain_s = brain.to_string_lossy().into_owned();
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "root", "--kind", "interaction_style", "--id", "root-style", "--text", "prefers concise probes"]);
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "side-projects/hardware", "--kind", "default_border", "--id", "hw-bom", "--text", "BOM <= $50"]);
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "life/food-dinner", "--kind", "hard_veto", "--id", "food-peanut", "--text", "peanut allergy never peanut oil"]);

    let state_path = root.join("state.json");
    let state_s = state_path.to_string_lossy().into_owned();
    let init_text = ok(&["session", "init", "--domain", "hardware-design", "--goal", "Design a cheap 2-year outdoor orchard sensor node", "--provider", "mock", "--out", &state_s, "--brain-dir", &brain_s, "--brain-scope", "side-projects/hardware"]);
    let init: serde_json::Value = serde_json::from_str(&init_text).unwrap();
    assert_eq!(init["brain_scope"], "side-projects/hardware", "{init}");
    let chip_ids: Vec<String> = init["memory_chips"].as_array().unwrap().iter().map(|c| c["memory_id"].as_str().unwrap().to_string()).collect();
    assert_eq!(chip_ids, vec!["root-style".to_string(), "hw-bom".to_string()], "siblings must not seed chips: {init}");
    let state: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(state["active_memory_chips"].as_array().unwrap().len(), 2, "{state}");
    assert!(state["ignored_memory_ids"].as_array().unwrap().is_empty());

    // Init-time ignore: chip removed for that session only.
    let state2_path = root.join("state2.json");
    let state2_s = state2_path.to_string_lossy().into_owned();
    let init2_text = ok(&["session", "init", "--domain", "hardware-design", "--goal", "Design a cheap 2-year outdoor orchard sensor node", "--provider", "mock", "--out", &state2_s, "--brain-dir", &brain_s, "--brain-scope", "side-projects/hardware", "--ignore-memory-chip", "hw-bom"]);
    let init2: serde_json::Value = serde_json::from_str(&init2_text).unwrap();
    let chip_ids2: Vec<String> = init2["memory_chips"].as_array().unwrap().iter().map(|c| c["memory_id"].as_str().unwrap().to_string()).collect();
    assert_eq!(chip_ids2, vec!["root-style".to_string()], "{init2}");
    assert_eq!(init2["ignored_memory_ids"].as_array().unwrap().len(), 1);
    // Brain on disk still resolves hw-bom (ignore is session-only).
    let resolved = json_of(&["brain", "resolve", "--dir", &brain_s, "--scope", "side-projects/hardware", "--json"]);
    assert!(ids_of(&resolved).contains(&"hw-bom".to_string()));

    // Step-time ignore persists into state (and only state).
    let step_text = ok(&["session", "step", "--state", &state_s, "--answer", "Prefer the LoRa option please", "--provider", "mock", "--ignore-memory-chip", "root-style"]);
    let step: serde_json::Value = serde_json::from_str(&step_text).unwrap();
    let step_chips: Vec<String> = step["memory_chips"].as_array().unwrap().iter().map(|c| c["memory_id"].as_str().unwrap().to_string()).collect();
    assert_eq!(step_chips, vec!["hw-bom".to_string()], "{step}");
    let state_after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(state_after["ignored_memory_ids"], serde_json::json!(["root-style"]));
    assert!(ids_of(&json_of(&["brain", "list", "--dir", &brain_s, "--scope", "root", "--json"])).contains(&"root-style".to_string()));

    // Invalid brain scope on init is a clean failure.
    let bad = prospector(&["session", "init", "--domain", "hardware-design", "--goal", "x", "--provider", "mock", "--out", &state2_s, "--brain-dir", &brain_s, "--brain-scope", "../evil"]);
    assert!(!bad.status.success() && stderr(&bad).contains("invalid scope"), "{}", stderr(&bad));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn brain_reserved_scopes_and_corrupt_toml_fail_cleanly() {
    let root = temp_root("reserved");
    let brain = root.join("brain");
    let brain_s = brain.to_string_lossy().into_owned();
    ok(&["brain", "add", "--dir", &brain_s, "--scope", "root", "--kind", "soft_prior", "--id", "ok-1", "--text", "valid root prior"]);
    // Reserved collision scope: staging an inbox candidate first proves
    // an `inbox` scope write cannot clobber the triage queue.
    std::fs::write(root.join("seed.jsonl"), "{\"content\": \"I own a 3D printer and hot-air rework station\"}\n").unwrap();
    let transcripts_s = root.to_string_lossy().into_owned();
    ok(&["brain", "mine", "--dir", &brain_s, "--sources", "claude", "--transcript-dir", &transcripts_s, "--provider", "mock"]);
    let inbox_before = std::fs::read_to_string(brain.join("inbox.toml")).unwrap();
    for bad_scope in ["inbox", "_scope", "root/life", "root/evil", "con.txt", "COM1.log"] {
        let out = prospector(&["brain", "add", "--dir", &brain_s, "--scope", bad_scope, "--text", "must never be written"]);
        assert!(!out.status.success(), "scope {bad_scope} unexpectedly accepted: {}", stdout(&out));
        assert!(stderr(&out).contains("invalid scope"), "scope {bad_scope} stderr: {}", stderr(&out));
    }
    assert_eq!(std::fs::read_to_string(brain.join("inbox.toml")).unwrap(), inbox_before, "inbox scope attempt overwrote triage inbox");
    assert!(!brain.join("con.txt.toml").exists() && !brain.join("root").exists());
    // Corrupt TOML: list/add must fail cleanly, never silently skip.
    std::fs::write(brain.join("life.toml"), "scope = \"life\"\n[[entries]]\nid = [broken\n").unwrap();
    let list_out = prospector(&["brain", "list", "--dir", &brain_s]);
    assert!(!list_out.status.success(), "corrupt life.toml was silently ignored: {}", stdout(&list_out));
    assert!(stderr(&list_out).contains("parsing scope file") && stderr(&list_out).contains("life.toml"), "{}", stderr(&list_out));
    let add_out = prospector(&["brain", "add", "--dir", &brain_s, "--scope", "work", "--kind", "soft_prior", "--id", "new-1", "--text", "must fail on corrupt brain"]);
    assert!(!add_out.status.success(), "add silently ignored corrupt brain: {}", stdout(&add_out));
    assert!(stderr(&add_out).contains("parsing scope file"), "{}", stderr(&add_out));
    let add_gen = prospector(&["brain", "add", "--dir", &brain_s, "--scope", "work", "--text", "generated id must also fail"]);
    assert!(!add_gen.status.success(), "generated-id add silently ignored corrupt brain");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn brain_help_and_unknown_subcommand() {
    let out = prospector(&["brain", "--help"]);
    assert!(out.status.success());
    let text = stdout(&out);
    assert!(text.contains("brain mine") && text.contains("brain inbox") && text.contains("brain approve"), "{text}");
    assert!(!prospector(&["brain", "bogus"]).status.success());
    assert!(!prospector(&["brain", "add", "--text"]).status.success());
}
