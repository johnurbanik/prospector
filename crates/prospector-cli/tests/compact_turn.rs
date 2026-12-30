//! Exercise the same projection over each transport, reopening between calls.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::UNIX_EPOCH,
};

struct Store(PathBuf);
impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Store {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "prospector-turn-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            UNIX_EPOCH.elapsed().unwrap().as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str], body: Value, ok: bool) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prospector"))
            .args(args)
            .env("PROSPECTOR_WORKSPACES", &self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{body}").unwrap();
        let out = child.wait_with_output().unwrap();
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.success(), ok, "{result}");
        result
    }
    fn call(&self, action: &str, body: Value) -> Value {
        self.run(&["decision", action, "--json", "-"], body, true)
    }
    fn mcp(&self, body: Value) -> Value {
        let out = self.run(
            &["mcp"],
            json!({"jsonrpc":"2.0","method":"tools/call","id":42,
            "params":{"name":"prospect_decision","arguments":body}}),
            true,
        );
        let result = &out["result"];
        assert_eq!(result["isError"], false, "{out}");
        let text: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text, result["structuredContent"]);
        text
    }
}
fn city() -> Value {
    serde_json::from_str(include_str!("../../../examples/decisions/city.json")).unwrap()
}

#[test]
fn turn_retains_verdict_and_replays_across_formats() {
    let store = Store::new();
    let mut request = city();
    request["response_format"] = json!("turn");
    let start = store.call("decide", request);
    let id = &start["workspace_id"];
    assert_eq!(start["response_format"], "turn");
    let read = json!({"action":"get","workspace_id":id,"response_format":"turn"});
    assert_eq!(store.mcp(read.clone()), start);
    let retry = store.call("decide", city());
    assert_eq!(retry["revision"], 1);
    assert_eq!(retry["replayed"], true);
    assert_eq!(retry["answer"], start["answer"]);
    for (index, check) in start["decision"]["results"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let premises = check["assumption_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| start["decision"]["assumptions"][id.as_u64().unwrap() as usize].clone())
            .collect();
        assert_eq!(
            retry["decision"]["results"][index]["assumptions"],
            Value::Array(premises)
        );
    }
    assert_eq!(
        retry["decision"]["results"][3]["summary"],
        start["decision"]["results"][3]["summary"]
    );
    assert!(retry["facts"][0]["quote"].is_string());
    assert!(start["facts"][0].get("quote").is_none());
    assert!(start["decision"].get("checks").is_none());
    assert!(start.get("versions").is_none());
    assert!(start.get("evidence").is_none());
    let full = store.mcp(json!({"action":"get","workspace_id":id}));
    assert!(start.to_string().len() * 5 <= full.to_string().len() * 2);
    let p = store.call(
        "decide",
        json!({"workspace_id":id,"revision":1,"operation_id":"test-limit","response_format":"turn",
                                    "text":"What if we had 29 ms?","provider":"mock"}),
    );
    assert_eq!(p["decision"]["results"][3]["status"], "met");
    assert_eq!(store.mcp(read), start);
    let adopted=store.mcp(json!({"action":"adopt","workspace_id":id,"revision":1,"operation_id":"go","response_format":"turn","preview":p["preview"]}));
    assert_eq!(adopted["revision"], 2);
    assert_eq!(adopted["decision"]["results"][3]["status"], "met");
    let packet = store.call(
        "compile",
        json!({"workspace_id":id,"response_format":"turn","target":"agent"}),
    );
    assert_eq!(packet["document"]["replay"].as_array().unwrap().len(), 4);
}

#[test]
fn bad_format_fails_before_save_and_temporary_state_survives() {
    let store = Store::new();
    for format in [json!("short"), json!(null), json!(true)] {
        let mut req = city();
        req["response_format"] = format;
        let err = store.run(&["decision", "decide", "--json", "-"], req, false);
        assert_eq!(err["code"], "invalid");
    }
    let mut req = city();
    req["temporary"] = json!(true);
    req["response_format"] = json!("turn");
    let saved = store.call("decide", req);
    assert!(saved["inline"].is_object());
    let reopened = store.call(
        "get",
        json!({"inline":saved["inline"],"response_format":"full"}),
    );
    assert_eq!(reopened["answer"], saved["answer"]);
    assert_eq!(reopened["decision"]["checks"].as_array().unwrap().len(), 4);
    assert_eq!(store.call("list", json!({}))["workspaces"], json!([]));
}
