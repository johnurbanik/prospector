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
        let mut child = Command::new(env!("CARGO_BIN_EXE_prospector"))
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
