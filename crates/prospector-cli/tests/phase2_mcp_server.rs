//! End-to-end tests for the native stdio MCP server (`prospector mcp`):
//! drives the compiled binary over stdin/stdout with newline-delimited
//! JSON-RPC 2.0, exactly as an MCP client (Claude Desktop / Pi / Codex) would.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

struct McpClient {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl McpClient {
    fn spawn() -> Self {
        Self::in_workspace(None)
    }

    fn in_workspace(root: Option<&std::path::Path>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_prospector"));
        if let Some(root) = root {
            command.env("PROSPECTOR_WORKSPACES", root);
        }
        let mut child = command
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn prospector mcp");
        let stdin = child.stdin.take().expect("mcp stdin");
        let stdout = child.stdout.take().expect("mcp stdout");
        let (tx, rx) = channel::<String>();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Self { child, stdin, lines: rx }
    }

    fn send_raw(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").expect("write to mcp stdin");
        self.stdin.flush().expect("flush mcp stdin");
    }

    fn recv(&self) -> serde_json::Value {
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(15))
            .expect("timed out waiting for MCP response");
        serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("non-JSON MCP response ({e}): {line}"))
    }

    fn call(&mut self, id: u64, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.send_raw(
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
        );
        self.recv()
    }

    fn tool_call(&mut self, id: u64, name: &str, arguments: serde_json::Value) -> serde_json::Value {
        let resp = self.call(id, "tools/call", serde_json::json!({"name": name, "arguments": arguments}));
        assert_eq!(resp["jsonrpc"], "2.0", "{resp}");
        assert_eq!(resp["id"], id, "{resp}");
        resp
    }

    fn structured(&self, resp: &serde_json::Value) -> serde_json::Value {
        resp["result"]["structuredContent"].clone()
    }

    fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const HEALTHY_GRAPH: &str = r#"{
  "id": "mcp-healthy-1",
  "title": "MCP Healthy Workspace",
  "domain_id": "general",
  "vision_statement": "A tiny feasible workspace.",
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

fn graph_value() -> serde_json::Value {
    serde_json::from_str(HEALTHY_GRAPH).expect("healthy graph parses")
}

#[test]
fn mcp_lifecycle_tools_list_and_ping() {
    let mut c = McpClient::spawn();
    let init = c.call(
        1,
        "initialize",
        serde_json::json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "test-client", "version": "0.1"},
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05", "{init}");
    assert_eq!(init["result"]["serverInfo"]["name"], "prospector", "{init}");

    // Notification: must produce no response; the next recv() must be the
    // tools/list reply to ping (proving nothing was emitted), so send the
    // notification then ping and expect ping's {} result first.
    c.send_raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let ping = c.call(2, "ping", serde_json::json!({}));
    assert_eq!(ping["result"], serde_json::json!({}), "{ping}");

    let list = c.call(3, "tools/list", serde_json::json!({}));
    let tools = list["result"]["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
        "prospect_decision",
        "prospect_domains",
        "prospect_check",
        "prospect_compile",
        "prospect_session_init",
        "prospect_session_step",
        "prospect_session_finalize",
        "prospect_brain_resolve",
    ] {
        assert!(names.contains(&expected), "missing tool {expected} in {names:?}");
    }
    for tool in tools {
        assert!(tool["inputSchema"].is_object(), "tool lacks inputSchema: {tool}");
        assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
    }
    c.shutdown();
}

#[test]
fn mcp_domains_check_and_compile() {
    let mut c = McpClient::spawn();
    let _ = c.call(1, "initialize", serde_json::json!({}));

    let resp = c.tool_call(2, "prospect_domains", serde_json::json!({}));
    let structured = c.structured(&resp);
    let domains = structured["domains"].as_array().expect("domains array");
    assert!(domains.len() >= 4, "expected bundled packs: {structured}");
    let ids: Vec<&str> = domains.iter().filter_map(|d| d["id"].as_str()).collect();
    for id in ["hardware-design", "research", "presentation-decks", "personal-introspection"] {
        assert!(ids.contains(&id), "missing domain {id} in {ids:?}");
    }
    assert_eq!(resp["result"]["isError"], false, "{resp}");

    let resp = c.tool_call(3, "prospect_check", serde_json::json!({"graph": graph_value()}));
    let structured = c.structured(&resp);
    assert_eq!(structured["feasible"], true, "{structured}");
    assert_eq!(structured["workspace_id"], "mcp-healthy-1", "{structured}");
    // Bare-graph arguments (no .graph wrapper) are also accepted.
    let resp = c.tool_call(4, "prospect_check", graph_value());
    assert_eq!(c.structured(&resp)["feasible"], true, "{resp}");

    let resp = c.tool_call(
        5,
        "prospect_compile",
        serde_json::json!({"graph": graph_value(), "format": "spec"}),
    );
    let structured = c.structured(&resp);
    assert_eq!(structured["format"], "spec", "{structured}");
    let output = structured["output"].as_str().expect("output text");
    assert!(output.contains("MCP Healthy Workspace"), "{output}");
    let text = resp["result"]["content"][0]["text"].as_str().expect("content text");
    assert!(text.contains("MCP Healthy Workspace"), "{text}");

    let resp = c.tool_call(
        6,
        "prospect_compile",
        serde_json::json!({"graph": graph_value(), "format": "agent-bundle"}),
    );
    let structured = c.structured(&resp);
    assert_eq!(structured["bundle"]["workspace_id"], "mcp-healthy-1", "{structured}");
    // Text content for agent-bundle is parseable bundle JSON.
    let text = resp["result"]["content"][0]["text"].as_str().expect("content text");
    let bundle: serde_json::Value = serde_json::from_str(text).expect("bundle text parses");
    assert_eq!(bundle["workspace_id"], "mcp-healthy-1", "{bundle}");
    c.shutdown();
}

#[test]
fn mcp_session_init_step_finalize_round_trip() {
    let mut c = McpClient::spawn();
    let _ = c.call(1, "initialize", serde_json::json!({}));

    let resp = c.tool_call(
        2,
        "prospect_session_init",
        serde_json::json!({
            "goal": "cheap orchard sensor node for frost alerts",
            "domain_id": "hardware-design",
            "provider": "mock",
        }),
    );
    let structured = c.structured(&resp);
    let session_id = structured["session_id"].as_str().expect("session_id").to_string();
    assert!(!session_id.is_empty());
    assert!(structured["state"].is_object(), "state round-trip: {structured}");
    assert!(
        structured["probe"].is_object() || structured["status"] == "probe" || structured["status"] == "stop",
        "expected a probe selection: {structured}"
    );

    let resp = c.tool_call(
        3,
        "prospect_session_step",
        serde_json::json!({
            "session_id": session_id,
            "answer": "Prefer the LoRa option for the radio",
            "provider": "mock",
        }),
    );
    let structured = c.structured(&resp);
    assert_eq!(structured["session_id"], session_id, "{structured}");
    // turn_history grew beyond Turn 0.
    let turns = structured["state"]["turn_history"].as_array().expect("turn history");
    assert!(turns.len() >= 2, "expected >=2 turns after step: {structured}");

    // Finalize via session_id; also exercise the stateless state round-trip.
    let resp = c.tool_call(
        4,
        "prospect_session_finalize",
        serde_json::json!({"session_id": session_id, "format": "spec"}),
    );
    let structured = c.structured(&resp);
    assert_eq!(structured["format"], "spec", "{structured}");
    assert!(!structured["output"].as_str().expect("output").is_empty(), "{structured}");

    let state = structured["state"].clone();
    let resp = c.tool_call(
        5,
        "prospect_session_finalize",
        serde_json::json!({"state": state, "target": "agent"}),
    );
    let structured = c.structured(&resp);
    assert_eq!(structured["format"], "agent-bundle", "{structured}");
    assert!(structured["bundle"].is_object(), "{structured}");
    c.shutdown();
}

#[test]
fn mcp_brain_resolve_uses_explicit_dir_and_scope() {
    // Seed a temp brain via the CLI (same on-disk layout MCP resolves).
    let dir = std::env::temp_dir().join(format!("prospector_mcp_brain_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let out: Output = Command::new(env!("CARGO_BIN_EXE_prospector"))
        .args([
            "brain", "add",
            "--dir", dir.to_str().expect("utf8 temp dir"),
            "--scope", "life/food-dinner",
            "--text", "Prefers shatteringly spicy Sichuan for guests",
        ])
        .output()
        .expect("brain add runs");
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    let mut c = McpClient::spawn();
    let _ = c.call(1, "initialize", serde_json::json!({}));
    let resp = c.tool_call(
        2,
        "prospect_brain_resolve",
        serde_json::json!({"brain_dir": dir.to_str().expect("utf8"), "scope": "life/food-dinner"}),
    );
    let structured = c.structured(&resp);
    assert_eq!(structured["scope"], "life/food-dinner", "{structured}");
    let text = serde_json::to_string(&structured).unwrap();
    assert!(text.contains("Sichuan"), "{structured}");
    c.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_errors_are_clean_and_server_survives() {
    let mut c = McpClient::spawn();
    let _ = c.call(1, "initialize", serde_json::json!({}));

    let resp = c.call(2, "no/such/method", serde_json::json!({}));
    assert_eq!(resp["error"]["code"], -32601, "{resp}");

    let resp = c.tool_call(3, "prospect_check", serde_json::json!({}));
    assert_eq!(resp["error"]["code"], -32602, "bad params: {resp}");

    let resp = c.tool_call(4, "prospect_nope", serde_json::json!({}));
    assert!(resp["error"].is_object() || resp["result"]["isError"] == true, "{resp}");

    c.send_raw("{not json");
    let resp = c.recv();
    assert_eq!(resp["error"]["code"], -32700, "{resp}");

    // Server still alive after all of the above.
    let resp = c.call(5, "ping", serde_json::json!({}));
    assert_eq!(resp["result"], serde_json::json!({}), "{resp}");
    c.shutdown();
}

#[test]
fn mcp_session_survives_failed_step_and_finalize() {
    let mut c = McpClient::spawn();
    let _ = c.call(1, "initialize", serde_json::json!({}));
    let resp = c.tool_call(
        2,
        "prospect_session_init",
        serde_json::json!({"goal": "session survival probe", "domain_id": "general", "provider": "mock"}),
    );
    let session_id = c.structured(&resp)["session_id"].as_str().expect("session_id").to_string();

    // A bad provider must error cleanly WITHOUT destroying the session
    // (`take_session` removes it from the store; the error path restores it).
    let resp = c.tool_call(
        3,
        "prospect_session_step",
        serde_json::json!({"session_id": session_id, "answer": "try the bold option", "provider": "bogus-provider-xyz"}),
    );
    assert_eq!(resp["error"]["code"], -32602, "{resp}");

    let resp = c.tool_call(
        4,
        "prospect_session_step",
        serde_json::json!({"session_id": session_id, "answer": "try the bold option", "provider": "mock"}),
    );
    assert_eq!(c.structured(&resp)["session_id"], session_id, "{resp}");

    // A rejected finalize format (bare `custom` has no label) likewise
    // keeps the session alive for a corrected retry.
    let resp = c.tool_call(
        5,
        "prospect_session_finalize",
        serde_json::json!({"session_id": session_id, "format": "custom"}),
    );
    assert_eq!(resp["error"]["code"], -32602, "{resp}");

    let resp = c.tool_call(
        6,
        "prospect_session_finalize",
        serde_json::json!({"session_id": session_id, "format": "spec"}),
    );
    let structured = c.structured(&resp);
    assert_eq!(structured["format"], "spec", "{structured}");
    // The MCP text content must be the compiled output itself, not a JSON blob.
    let text = resp["result"]["content"][0]["text"].as_str().expect("content text");
    assert_eq!(text, structured["output"].as_str().expect("output"), "{resp}");
    c.shutdown();
}

#[test]
fn mcp_negotiates_supported_protocol_and_requires_explicit_brain_dir() {
    let mut c = McpClient::spawn();

    // P2: an arbitrary/future protocolVersion must NOT be echoed back;
    // negotiation falls back to the server's supported default.
    let resp = c.call(1, "initialize", serde_json::json!({"protocolVersion": "2099-01-01"}));
    assert_eq!(resp["result"]["protocolVersion"], "2024-11-05", "{resp}");

    // A supported version is echoed as-is.
    let resp = c.call(2, "initialize", serde_json::json!({"protocolVersion": "2025-03-26"}));
    assert_eq!(resp["result"]["protocolVersion"], "2025-03-26", "{resp}");

    // P2: prospect_brain_resolve without an explicit brain_dir must be
    // refused (never silently read the default ~/.prospector/brain).
    let resp = c.tool_call(
        3,
        "prospect_brain_resolve",
        serde_json::json!({"scope": "life/food-dinner"}),
    );
    assert_eq!(resp["result"]["isError"], true, "{resp}");
    let text = resp["result"]["content"][0]["text"].as_str().expect("content text");
    assert!(text.contains("brain_dir"), "error must name brain_dir: {text}");
    c.shutdown();
}

#[test]
fn two_hosts_reopen_a_cli_decision_and_share_only_an_approved_run() {
    use serde_json::{Value, json};
    const TOOL: &str = "prospect_decision";
    fn send(client: &mut McpClient, id: u64, request: Value) -> Value {
        let reply = client.tool_call(id, TOOL, request);
        let result = &reply["result"];
        assert_eq!(result["isError"], false, "{reply}");
        let text: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text, result["structuredContent"]);
        text
    }
    let root = std::env::temp_dir().join(format!(
        "prospector-mcp-{}-{}",
        std::process::id(),
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let binary = env!("CARGO_BIN_EXE_prospector");
    let seed = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/decisions/audio.json"
    );
    let output = Command::new(binary)
        .args(["decision", "decide", "--json", seed])
        .env("PROSPECTOR_WORKSPACES", &root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let first: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = &first["workspace_id"];
    let mut a = McpClient::in_workspace(Some(&root));
    let mut b = McpClient::in_workspace(Some(&root));
    let get = json!({"workspace_id":id,"action":"get"});
    let read = send(&mut a, 1, get.clone());
    assert_eq!(read["revision"], 1);
    assert_eq!(read["decision"], first["decision"]);
    assert_eq!(
        read["experiments"]["settings"],
        json!({"enabled":false,"require_approval":false})
    );
    assert!(read.get("versions").is_none());
    for request in [
        json!({"action":"decide","text":"Ask another provider","provider":"mock","operation_id":"nested"}),
        json!({"action":"settings","workspace_id":id,"settings":{"root":root},"revision":1,"operation_id":"grant"}),
    ] {
        assert_eq!(a.tool_call(2, TOOL, request)["result"]["isError"], true);
    }
    let policy = json!({"action":"policy","workspace_id":id,"operation_id":"enable","revision":1,
        "policy":{"enabled":true,"require_approval":true}});
    assert_eq!(send(&mut a, 3, policy.clone())["revision"], 2);
    assert_eq!(send(&mut b, 4, policy)["replayed"], true);
    let stale = b.tool_call(
        5,
        TOOL,
        json!({"action":"commit","workspace_id":id,"operation_id":"old",
        "revision":1,"patch":{"commitment":"Pause admission"}}),
    );
    assert_eq!(stale["result"]["structuredContent"]["code"], "stale");
    let pending = send(
        &mut b,
        6,
        json!({"action":"experiment","workspace_id":id,"operation_id":"queue",
        "revision":2,"experiment":{
            "purpose":"Can the queue drain during a repeated burst?","expected_cost":"Eight ticks",
            "fact_refs":["cap"],"outcomes":[
                {"label":"Drops","effect":"Pause new work"},{"label":"Fits","effect":"Measure on hardware"}],
            "input":{"backend":"numerical","spec":{"kind":"queue","arrivals":[8,8,1,1],
                "service_per_tick":4,"capacity":8,"repeats":2}}
        }}),
    );
    let job = &pending["experiments"]["jobs"][0];
    assert_eq!(job["status"], "pending");
    let preview = send(
        &mut a,
        7,
        json!({"action":"preview","workspace_id":id,"revision":3,
        "patch":{"facts":[{"id":"cap","text":"What if the limit were 32 MiB?","kind":"supplied",
            "quote":"32 MiB","source":"Owner proposal","quality":"hard_bound","value":32,"unit":"MiB"}]}}),
    );
    assert_eq!(
        preview["decision"]["results"][0]["detail"]["gap"],
        3148800.0
    );
    let active = send(&mut b, 8, get.clone());
    assert_eq!(active["experiments"], pending["experiments"]);
    assert_eq!(active["decision"], first["decision"]);
    let approval = json!({"action":"approve","workspace_id":id,"revision":3,"operation_id":"run",
        "job_id":job["id"]});
    let completed = send(&mut a, 9, approval.clone());
    let saved = &completed["experiments"]["jobs"][0];
    assert_eq!(saved["status"], "succeeded");
    assert_eq!(saved["result"]["value"]["metrics"]["dropped"], 2.0);
    assert_eq!(saved["result"]["value"]["metrics"]["served"], 32.0);
    let retry = send(&mut b, 10, approval);
    assert_eq!(retry["replayed"], true);
    assert_eq!(retry["revision"], completed["revision"]);
    assert_eq!(retry["experiments"], completed["experiments"]);
    a.shutdown();
    b.shutdown();
    let mut fresh = McpClient::in_workspace(Some(&root));
    let reopened = send(&mut fresh, 1, get);
    assert_eq!(reopened["experiments"], completed["experiments"]);
    assert_eq!(reopened["decision"], first["decision"]);
    fresh.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn focused_mcp_read_hides_other_inputs_and_undo_descriptions_on_both_channels() {
    use serde_json::{Value, json};
    let root = std::env::temp_dir().join(format!(
        "prospector-focused-{}-{}",
        std::process::id(),
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let mut client = McpClient::in_workspace(Some(&root));
    let mut send = |i: u64, body: Value| {
        let response = client.tool_call(i, "prospect_decision", body);
        let result = &response["result"];
        assert_eq!(result["isError"], false, "{response}");
        let parsed: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed, result["structuredContent"]);
        parsed
    };
    let inputs = |value: &str| {
        json!([
            {"id":"public","text":value,"quote":value,"source":"Notice"},
            {"id":"private","text":format!("INTERNALONLY {value}"),"quote":"INTERNALONLY","source":"Notes"}
        ])
    };
    let start = send(
        1,
        json!({"action":"decide","operation_id":"init","patch":{"objective":"Review both inputs","facts":inputs("Old")}}),
    );
    let id = &start["workspace_id"];
    send(
        2,
        json!({"action":"decide","workspace_id":id,"revision":1,"operation_id":"next",
        "decision_id":"notice","patch":{"objective":"Revise the notice","sources":["public"]}}),
    );
    send(
        3,
        json!({"action":"correct","workspace_id":id,"revision":2,"operation_id":"change",
        "decision_id":"main","patch":{"facts":inputs("Updated")}}),
    );
    for step in [4, 6] {
        let view = send(
            step,
            json!({"action":"get","workspace_id":id,"decision_id":"notice"}),
        );
        let encoded = view.to_string();
        assert!(
            !encoded.contains("INTERNALONLY") && !encoded.contains("\"private\""),
            "{encoded}"
        );
        assert_eq!(view["facts"].as_array().unwrap().len(), 1);
        assert_eq!(view["facts"][0]["text"], "Updated");
        if step == 4 {
            send(
                5,
                json!({"action":"commit","workspace_id":id,"revision":3,"operation_id":"choose",
                "decision_id":"main","patch":{"commitment":"INTERNALONLY"}}),
            );
        }
    }
    client.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}

struct TempRoot(std::path::PathBuf);

impl TempRoot {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "prospector-{name}-{}-{}",
            std::process::id(),
            std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl McpClient {
    /// A tool call that must succeed, with matching text and structure.
    fn ok(&mut self, name: &str, arguments: serde_json::Value) -> serde_json::Value {
        let resp = self.tool_call(7, name, arguments);
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        let text: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(text, resp["result"]["structuredContent"]);
        text
    }

    fn rejected(&mut self, name: &str, arguments: serde_json::Value) -> String {
        let resp = self.tool_call(7, name, arguments);
        assert!(
            resp["error"].is_object() || resp["result"]["isError"] == true,
            "{resp}"
        );
        resp.to_string()
    }
}

const DECISION: &str = "prospect_decision";

fn bay(cap: u64) -> serde_json::Value {
    serde_json::json!({
        "columns": format!("mass<={cap} cost=*"), "target": "cost",
        "rows": ["radio lora 3 9", "radio wifi 5 4"],
    })
}

/// Every solver with an input and the verdict it must reach.
fn solver_cases() -> Vec<(&'static str, serde_json::Value, &'static str)> {
    use serde_json::json;
    let link = |id: &str, a: &str, b: &str, lower: f64, upper: f64, kind: &str| {
        json!({"id":id,"source_event":a,"target_event":b,"lower":lower,"upper":upper,"kind":kind})
    };
    let fits = json!([link("build", "start", "done", 2.0, 4.0, "contingent"),
                      link("due", "start", "done", 0.0, 5.0, "requirement")]);
    let late = json!([link("build", "start", "done", 2.0, 9.0, "contingent"),
                      link("due", "start", "done", 0.0, 5.0, "requirement")]);
    vec![
        ("options", bay(10), "passed"),
        ("options", bay(1), "failed"),
        (
            "models",
            json!({"observations":[{"id":"o1","observable":"temp","lower":20,"upper":22}],
                "models":[{"id":"cold","predictions":{"temp":[0,5]}},{"id":"warm","predictions":{"temp":[19,23]}}]}),
            "passed",
        ),
        ("schedule", json!({"links": fits}), "passed"),
        ("schedule", late.clone(), "failed"),
        (
            "schedule",
            json!({"candidates":[{"id":"a","links":fits},{"id":"b","links":late}]}),
            "passed",
        ),
        (
            "dsm",
            json!({"nodes":["a","b"],"edges":[{"from":"a","to":"b","weight":1},{"from":"b","to":"a","weight":2}]}),
            "conditional",
        ),
        (
            "dsm",
            json!({"nodes":["a","b"],"edges":[{"from":"a","to":"b","weight":1}]}),
            "passed",
        ),
        (
            "dynamics",
            json!({"resources":[{"id":"energy","initial":1,"min":0}],
                "actions":[{"id":"work","delta":{"energy":-1}}],"horizon":3}),
            "failed",
        ),
        (
            "outranking",
            json!({"criteria":[{"id":"fit","ordinal_rank":1,"higher_is_better":true,"indifference_q":0.1,"preference_p":1}],
                "alternatives":{"x":{"fit":9},"y":{"fit":2}}}),
            "passed",
        ),
        (
            "tail_bounds",
            json!({"stages":[{"id":"a","p99":40,"max":50},{"id":"b","p99":40,"max":50}],"sla_limit":120}),
            "passed",
        ),
        (
            "tail_bounds",
            json!({"stages":[{"id":"a","p99":40},{"id":"b","p99":40}],"sla_limit":30}),
            "failed",
        ),
        ("lines", json!("margin: 90 * 2 >= 100"), "passed"),
        ("lines", json!({"lines":"margin: 90 * 2 >= 200"}), "failed"),
    ]
}

/// The output of the solver's own tool, called directly.
fn direct(c: &mut McpClient, solver: &str, input: &serde_json::Value) -> serde_json::Value {
    use serde_json::json;
    match solver {
        "options" => c.ok("prospect_options", input.clone()),
        "models" => c.ok("prospect_models", input.clone()),
        "schedule" if input.is_array() => c.ok("prospect_schedule", json!({"links": input})),
        "schedule" => c.ok("prospect_schedule", input.clone()),
        "lines" if input.is_object() => c.ok("prospect_check", input.clone()),
        key => {
            let mut args = json!({});
            args[key] = input.clone();
            c.ok("prospect_check", args)
        }
    }
}

fn saved_fact(c: &mut McpClient, ws: &serde_json::Value, id: &str) -> serde_json::Value {
    let got = c.ok(
        DECISION,
        serde_json::json!({"action":"get","workspace_id":ws}),
    );
    got["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == id)
        .unwrap_or_else(|| panic!("no fact {id} in {got}"))
        .clone()
}

#[test]
fn verify_persists_every_solver_result_exactly_as_its_tool_reports_it() {
    use serde_json::{Value, json};
    let root = TempRoot::new("verify-all");
    let mut c = McpClient::in_workspace(Some(&root.0));
    let start = c.ok(
        DECISION,
        json!({"action":"decide","operation_id":"start","patch":{"objective":"Pick a design"}}),
    );
    let ws = &start["workspace_id"];
    let mut revision = 1;
    for (i, (solver, input, verdict)) in solver_cases().into_iter().enumerate() {
        let evidence = format!("run-{i}");
        let out = c.ok(
            DECISION,
            json!({"action":"verify","workspace_id":ws,"revision":revision,"operation_id":evidence,
                "solver":solver,"input":input,"evidence_id":evidence}),
        );
        revision += 1;
        assert_eq!(out["revision"], revision, "{out}");
        let v = &out["verification"];
        assert_eq!(v["verdict"], verdict, "{solver} {input}: {v}");
        assert_eq!(v["fact_id"], evidence);
        assert_eq!(out["solver_result"], direct(&mut c, solver, &input), "{solver}");
        let fact = saved_fact(&mut c, ws, &evidence);
        assert_eq!(fact["kind"], "derived");
        assert_eq!(fact["source"], format!("prospector:verify/{solver}"));
        assert!(fact.get("value").is_none());
        let record: Value = serde_json::from_str(fact["quote"].as_str().unwrap()).unwrap();
        assert_eq!(record["request"], input);
        for key in ["verdict", "finding", "input_sha256", "output_sha256"] {
            assert_eq!(record[key], v[key], "{key}");
        }
    }

    // The record transfers: a portable export replays into a new workspace.
    let doc = c.ok(
        DECISION,
        json!({"action":"compile","workspace_id":ws,"target":"portable"}),
    );
    let imported = c.ok(
        DECISION,
        json!({"action":"import","operation_id":"copy","legacy":doc["document"]}),
    );
    assert_eq!(imported["revision"], revision, "{imported}");
    saved_fact(&mut c, &imported["workspace_id"], "run-0");
    c.shutdown();
}

#[test]
fn verify_keeps_the_wait_gates_of_every_controllable_candidate() {
    use serde_json::{Value, json};
    let root = TempRoot::new("verify-gates");
    let mut c = McpClient::in_workspace(Some(&root.0));
    let link = |id: &str, a: &str, b: &str, lower: f64, upper: f64, kind: &str| {
        json!({"id":id,"source_event":a,"target_event":b,"lower":lower,"upper":upper,"kind":kind})
    };
    // The crew may start at most 1 hour before a delivery that takes 2 to 8.
    let gated = json!([
        link("delivery", "order", "delivered", 2.0, 8.0, "contingent"),
        link("crew", "crew_start", "delivered", -20.0, 1.0, "requirement"),
        link("window", "order", "crew_start", 0.0, 20.0, "requirement"),
    ]);
    let free = json!([link("due", "order", "crew_start", 0.0, 5.0, "requirement")]);
    let late = json!([link("delivery", "order", "delivered", 2.0, 9.0, "contingent"),
                      link("due", "order", "delivered", 0.0, 5.0, "requirement")]);
    let start = c.ok(
        DECISION,
        json!({"action":"decide","operation_id":"start","patch":{"objective":"Pick a plan"}}),
    );
    let ws = &start["workspace_id"];
    let out = c.ok(
        DECISION,
        json!({"action":"verify","workspace_id":ws,"solver":"schedule","input":{"candidates":[
            {"id":"gated","links":gated},{"id":"free","links":free},{"id":"late","links":late}]}}),
    );
    let gate = "Hold 'crew_start' until EITHER contingent 'delivered' completes OR 7 time units elapse after 'order'.";
    assert_eq!(
        out["solver_result"]["candidates"]["gated"]["wait_rules"][0]["description"],
        gate
    );
    let saved = saved_fact(&mut c, ws, "verify.main.schedule");
    let record: Value = serde_json::from_str(saved["quote"].as_str().unwrap()).unwrap();
    assert_eq!(
        record["finding"],
        json!({"controllable":["free","gated"],"uncontrollable":["late"],"wait_gates":{"free":[],"gated":[gate]}})
    );
    assert_eq!(record["certificate"]["gated"]["wait_rules"], 1);
    assert_eq!(record["certificate"]["gated"]["wait_gates"], json!([gate]));
    let text = saved["text"].as_str().unwrap();
    assert!(text.contains(&format!("Required WAIT gates for gated: {gate}")), "{text}");
    assert!(!text.contains("WAIT gates for free"), "{text}");
    c.shutdown();
}

#[test]
fn verify_respects_the_owner_and_only_reopens_on_contradiction() {
    use serde_json::json;
    let root = TempRoot::new("verify-owner");
    let mut c = McpClient::in_workspace(Some(&root.0));
    let start = c.ok(
        DECISION,
        json!({"action":"decide","operation_id":"start","intent":"challenge","patch":{
            "objective":"Pick a radio","recommendation":"Use wifi",
            "facts":[{"id":"cap","text":"Mass cap","quote":"10 g","source":"Brief"}]}}),
    );
    let ws = &start["workspace_id"];
    c.ok(
        DECISION,
        json!({"action":"commit","workspace_id":ws,"intent":"challenge","patch":{"commitment":"Wifi"}}),
    );
    let run = |op: &str, revision: u64, cap: u64| {
        json!({"action":"verify","workspace_id":ws,"revision":revision,"operation_id":op,
            "solver":"options","input":bay(cap)})
    };

    // Support leaves the commitment, the advice and the intent alone.
    let out = c.ok(DECISION, run("v1", 2, 10));
    assert_eq!(out["verification"]["fact_id"], "verify.main.options");
    assert_eq!(out["verification"]["finding"]["winner"], json!(["wifi"]));
    for (key, want) in [
        ("status", "committed"),
        ("commitment", "Wifi"),
        ("recommendation", "Use wifi"),
        ("intent", "challenge"),
    ] {
        assert_eq!(out["decision"][key], want, "{out}");
    }

    // A retry saves nothing and still returns the solver output.
    let again = c.ok(DECISION, run("v1", 2, 10));
    assert_eq!(again["replayed"], true);
    assert_eq!(again["revision"], 3);
    assert_eq!(again["solver_result"], out["solver_result"]);
    assert_eq!(again["verification"]["fact_id"], "verify.main.options");
    let stale = c.rejected(DECISION, run("v2", 2, 10));
    assert!(stale.contains("stale"), "{stale}");

    // A different winner contradicts the commitment but never replaces it.
    let out = c.ok(DECISION, run("v3", 3, 4));
    assert_eq!(out["verification"]["verdict"], "passed");
    assert_eq!(out["verification"]["finding_changed"], true);
    assert_eq!(out["decision"]["status"], "needs_review", "{out}");
    assert_eq!(out["decision"]["commitment"], "Wifi");

    // New advice written after a failure survives a later pass.
    c.ok(DECISION, run("v4", 4, 1));
    c.ok(
        DECISION,
        json!({"action":"decide","workspace_id":ws,"decision_id":"b","patch":{"objective":"Second"}}),
    );
    let on_b = |cap: u64| json!({"action":"verify","workspace_id":ws,"decision_id":"b","options":bay(cap)});
    assert_eq!(c.ok(DECISION, on_b(1))["decision"]["status"], "open");
    c.ok(
        DECISION,
        json!({"action":"decide","workspace_id":ws,"decision_id":"b","patch":{"recommendation":"Raise the cap"}}),
    );
    let out = c.ok(DECISION, on_b(10));
    assert_eq!(out["decision"]["recommendation"], "Raise the cap", "{out}");
    assert_eq!(out["decision"]["stale"], false);

    // Undo treats the record like any other evidence edit.
    let undone = c.ok(DECISION, json!({"action":"undo","workspace_id":ws}));
    assert!(undone["facts"].to_string().contains("failed"), "{undone}");

    for (request, reason) in [
        (json!({"solver":"astrology","input":{}}), "Unknown solver"),
        (json!({"solver":"options"}), "needs solver and input"),
        (json!({"dsm":{},"lines":"1 <= 2"}), "one solver at a time"),
        (json!({"solver":"dsm","input":{"nodes":[]}}), "Invalid dsm input"),
        (json!({"lines":"1 <= 2","evidence_id":"cap"}), "other evidence"),
        (json!({"lines":"1 <= 2","decision_id":"nope"}), "Unknown decision"),
        (json!({"lines":"1 <= 2","patch":{"commitment":"Lora"}}), "one decision action"),
    ] {
        let mut body = json!({"action":"verify","workspace_id":ws,"decision_id":"main"});
        for (k, v) in request.as_object().unwrap() {
            body[k] = v.clone();
        }
        let error = c.rejected(DECISION, body);
        assert!(error.contains(reason), "wanted {reason}: {error}");
    }
    let last = c.ok(DECISION, json!({"action":"get","workspace_id":ws}));
    assert_eq!(last["revision"], undone["revision"]);
    c.shutdown();
}

#[test]
fn verify_runs_inside_an_atomic_batch_and_temporary_workspaces() {
    use serde_json::json;
    let root = TempRoot::new("verify-batch");
    let mut c = McpClient::in_workspace(Some(&root.0));
    let decide = json!({"action":"decide","decision_id":"radio","patch":{"objective":"Pick a radio"}});
    let out = c.ok(
        DECISION,
        json!({"action":"batch","operation_id":"b1","operations":[
            decide,
            {"action":"verify","decision_id":"radio","solver":"options","input":bay(10)},
            {"action":"verify","decision_id":"radio","lines":"margin: 3 * 3 <= 10"},
            {"action":"audit"},
        ]}),
    );
    assert_eq!(out["revision"], 3, "{out}");
    let step = &out["steps"][1];
    assert_eq!(step["action"], "verify");
    assert_eq!(step["revision"], 2);
    assert_eq!(step["solver_result"], direct(&mut c, "options", &bay(10)));
    assert_eq!(out["steps"][2]["verification"]["verdict"], "passed");
    let facts = out["audit"]["facts"].to_string();
    for id in ["verify.radio.options", "verify.radio.lines"] {
        assert!(facts.contains(id), "{facts}");
    }

    // One bad step discards the whole batch.
    let ws = &out["workspace_id"];
    for (last, reason) in [
        (json!({"action":"verify","decision_id":"radio","solver":"dsm","input":{}}), "step 1"),
        (json!({"action":"verify","decision_id":"radio","lines":"2 <= 3"}), "already recorded"),
    ] {
        let error = c.rejected(
            DECISION,
            json!({"action":"batch","workspace_id":ws,"operations":[
                {"action":"verify","decision_id":"radio","lines":"1 <= 2"}, last]}),
        );
        assert!(error.contains(reason), "{error}");
        let now = c.ok(DECISION, json!({"action":"get","workspace_id":ws}));
        assert_eq!(now["revision"], 3);
    }

    let temp = c.ok(
        DECISION,
        json!({"action":"decide","temporary":true,"patch":{"objective":"Scratch"}}),
    );
    let out = c.ok(
        DECISION,
        json!({"action":"verify","operation_id":"t","revision":temp["revision"],"inline":temp["inline"],
            "solver":"lines","input":"1 <= 2"}),
    );
    assert_eq!(out["verification"]["verdict"], "passed");
    assert!(out["inline"].to_string().contains("verify.main.lines"));
    c.shutdown();
}

#[test]
fn resources_list_and_read_domains_and_workspace_audits() {
    use serde_json::{Value, json};
    let root = TempRoot::new("resources");
    let mut c = McpClient::in_workspace(Some(&root.0));
    let init = c.call(1, "initialize", json!({}));
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["resources"], json!({"subscribe":false,"listChanged":false}));
    assert_eq!(caps["prompts"], json!({"listChanged":false}));
    assert_eq!(caps["tools"], json!({"listChanged":false}));

    let made = c.ok(
        DECISION,
        json!({"action":"decide","operation_id":"start","patch":{"objective":"Pick a radio"}}),
    );
    let id = made["workspace_id"].as_str().unwrap();
    let audit_uri = format!("prospector://workspace/{id}/audit");
    let listed = c.call(2, "resources/list", json!({}));
    let uris: Vec<&str> = listed["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            assert!(r["name"].as_str().is_some_and(|n| !n.is_empty()), "{r}");
            r["uri"].as_str().unwrap()
        })
        .collect();
    for want in [
        "prospector://domains",
        "prospector://domains/hardware-design",
        "prospector://workspaces",
        &audit_uri,
    ] {
        assert!(uris.contains(&want), "{want} missing from {uris:?}");
    }
    // Everything listed can be read.
    let mut read = |uri: &str| -> Value {
        let resp = c.call(3, "resources/read", json!({"uri":uri}));
        let item = &resp["result"]["contents"][0];
        assert_eq!(item["uri"], uri, "{resp}");
        assert_eq!(item["mimeType"], "application/json");
        serde_json::from_str(item["text"].as_str().unwrap()).unwrap()
    };
    for uri in &uris {
        read(uri);
    }
    assert_eq!(read("prospector://domains/research")["id"], "research");
    assert!(read("prospector://domains")["count"].as_u64().unwrap() >= 4);
    assert_eq!(read("prospector://workspaces")["workspaces"][0]["id"], id);
    let audit = read(&audit_uri);
    assert_eq!(
        audit,
        c.ok(DECISION, json!({"action":"audit","workspace_id":id}))
    );
    assert_eq!(audit["revision"], 1);

    let templates = c.call(4, "resources/templates/list", json!({}));
    assert_eq!(
        templates["result"]["resourceTemplates"].as_array().unwrap().len(),
        2
    );
    for uri in [
        "prospector://domains/nope".to_string(),
        format!("prospector://workspace/{}/audit", "0".repeat(32)),
        "prospector://workspace/../../secret/audit".to_string(),
    ] {
        let resp = c.call(5, "resources/read", json!({"uri":uri}));
        assert_eq!(resp["error"]["code"], -32002, "{resp}");
    }
    assert_eq!(c.call(6, "resources/read", json!({}))["error"]["code"], -32602);
    // Notifications stay silent.
    c.send_raw(r#"{"jsonrpc":"2.0","method":"resources/list"}"#);
    assert_eq!(c.call(7, "ping", json!({}))["id"], 7);
    c.shutdown();
}

#[test]
fn prompts_list_and_get_decision_workflows() {
    use serde_json::json;
    let mut c = McpClient::spawn();
    let listed = c.call(1, "prompts/list", json!({}));
    let prompts = listed["result"]["prompts"].as_array().unwrap();
    let names: Vec<_> = prompts.iter().filter_map(|p| p["name"].as_str()).collect();
    assert_eq!(names, ["decide", "challenge", "investigate", "grill-us"]);
    for p in prompts {
        let mut arguments = json!({});
        for a in p["arguments"].as_array().unwrap() {
            if a["required"] == true {
                arguments[a["name"].as_str().unwrap()] = json!("Ship on Friday?");
            }
        }
        let got = c.call(2, "prompts/get", json!({"name":p["name"],"arguments":arguments}));
        let message = &got["result"]["messages"][0];
        assert_eq!(message["role"], "user", "{got}");
        assert_eq!(message["content"]["type"], "text");
        let text = message["content"]["text"].as_str().unwrap();
        assert_eq!(
            text.contains("Ship on Friday?"),
            arguments != json!({}),
            "{text}"
        );
    }
    for bad in [json!({"name":"decide"}), json!({"name":"nope"}), json!({})] {
        assert_eq!(c.call(3, "prompts/get", bad)["error"]["code"], -32602);
    }
    c.shutdown();
}

#[test]
fn scout_reuses_its_index_until_a_file_changes() {
    use serde_json::json;
    let root = TempRoot::new("scout");
    std::fs::write(root.0.join("power.md"), "Date: 2026-01-02\nBattery cap is 80 W").unwrap();
    let mut c = McpClient::spawn();
    let mut scout = |query: &str| {
        c.ok("prospect_scout", json!({"query":query,"dir":root.0}))
    };
    let mut first = scout("battery cap");
    assert_eq!(first["cache_hit"], false);
    let mut second = scout("battery cap");
    assert_eq!(second["cache_hit"], true);
    for r in [&mut first, &mut second] {
        r.as_object_mut().unwrap().remove("cache_hit");
        assert_eq!(r["documents_indexed"], 1);
        assert_eq!(r["hits"][0]["citation"], "power.md#L1-L2");
    }
    assert_eq!(first, second);
    // The index is shared across queries.
    let other = scout("zeppelin");
    assert_eq!(other["cache_hit"], true);
    assert_eq!(other["hits"], json!([]));

    std::fs::write(root.0.join("power.md"), "Battery cap is derated to 64 W").unwrap();
    let edited = scout("battery cap");
    assert_eq!(edited["cache_hit"], false);
    assert!(edited["hits"][0]["excerpt"].as_str().unwrap().contains("64 W"));
    std::fs::write(root.0.join("new.md"), "Battery cap note").unwrap();
    let added = scout("battery cap");
    assert_eq!((&added["cache_hit"], &added["documents_indexed"]), (&json!(false), &json!(2)));
    std::fs::remove_file(root.0.join("new.md")).unwrap();
    let removed = scout("battery cap");
    assert_eq!((&removed["cache_hit"], &removed["documents_indexed"]), (&json!(false), &json!(1)));
    assert_eq!(scout("battery cap")["cache_hit"], true);
    c.shutdown();
}
