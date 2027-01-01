//! End-to-end tests for the local HTTP server + ephemeral share links
//! (`prospector serve` / `prospector share`): boots the compiled binary on
//! an ephemeral 127.0.0.1 port and drives it with raw HTTP/1.1.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

struct Server {
    child: Child,
    port: u16,
    lines: Vec<String>,
    #[allow(dead_code)]
    rx: Receiver<String>,
}

impl Server {
    fn spawn(args: &[&str], extra_env: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_prospector"));
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn prospector server");
        let stdout = child.stdout.take().expect("server stdout");
        let (tx, rx) = channel::<String>();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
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
        // Collect startup lines until we know the bound port.
        let mut lines = Vec::new();
        let mut port: Option<u16> = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while port.is_none() && std::time::Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(line) => {
                    if let Some(p) = parse_port(&line) {
                        port = Some(p);
                    }
                    lines.push(line);
                }
                Err(_) => break,
            }
        }
        let port = port.unwrap_or_else(|| {
            let _ = child.kill();
            panic!("server did not report a bound port; lines so far: {lines:?}");
        });
        Self { child, port, lines, rx }
    }

    fn token(&self) -> String {
        // Keep reading startup lines until the capability token appears.
        let mut all = self.lines.join("\n");
        let mut tries = 0;
        while !all.contains("/s/") && tries < 20 {
            match self.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(line) => all.push_str(&line),
                Err(_) => break,
            }
            tries += 1;
        }
        extract_token(&all).expect("capability token in startup output")
    }

    fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_port(line: &str) -> Option<u16> {
    if !line.contains("listening on") {
        return None;
    }
    let after_colon = line.rsplit(':').next()?;
    let digits: String = after_colon.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn extract_token(text: &str) -> Option<String> {
    let idx = text.find("/s/")?;
    let rest = &text[idx + 3..];
    let token: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    (token.len() >= 16).then_some(token)
}

/// Minimal HTTP/1.1 client over a raw socket. Returns (status, headers, body).
fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> (u16, String, String) {
    http_with_timeout(port, method, path, headers, body, 15)
}

fn http_with_timeout(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>, timeout_secs: u64) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to server");
    stream.set_read_timeout(Some(Duration::from_secs(timeout_secs))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(15))).ok();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    // POST routes require a JSON Content-Type (415 otherwise); default to
    // it unless the caller explicitly supplied a Content-Type header.
    let has_content_type = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    if body.is_some() && !has_content_type {
        req.push_str("Content-Type: application/json\r\n");
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).expect("write request head");
    if let Some(b) = body {
        stream.write_all(b).expect("write request body");
    }
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response");
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status: u16 = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let (head, body_text) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h.to_string(), b.to_string()),
        None => (text.clone(), String::new()),
    };
    (status, head, body_text)
}

#[test]
fn serve_delivers_studio_health_graph_analyze_and_compile() {
    let mut server = Server::spawn(&["serve", "--port", "0"], &[]);
    let port = server.port;

    // Studio v2 HTML delivery: spatial board shell, fully offline.
    let (status, head, body) = http(port, "GET", "/", &[], None);
    assert_eq!(status, 200, "{head}\n{body}");
    assert!(head.to_ascii_lowercase().contains("text/html"), "{head}");
    for needle in [
        "What are you figuring out?",
        "+ Idea",
        "+ Rule",
        "+ To check",
        "Challenge me",
        "Finish",
        "guestBanner",
    ] {
        assert!(body.contains(needle), "studio HTML missing '{needle}'");
    }
    assert!(!body.contains("http://") && !body.contains("https://"), "no external CDN deps");
    assert!(!body.contains("Zwicky matrix"), "solver jargon leaked into Studio v2");
    assert!(!body.contains("Morphological Lab"), "solver jargon leaked into Studio v2");
    assert!(!body.contains("QuickXplain"), "solver jargon leaked into Studio v2");
    assert!(!body.contains("STNU"), "solver jargon leaked into Studio v2");
    assert!(!body.contains("Possibility Space"), "solver jargon leaked into Studio v2");
    assert!(!body.contains("Commitment Space"), "solver jargon leaked into Studio v2");
    assert!(!body.contains("prospector_session.html"), "broken mock-only link leaked into Studio v2");
    assert!(!body.contains("prospector_examples.html"), "broken mock-only link leaked into Studio v2");
    assert!(body.contains("sticky"), "spatial board cards present");
    assert!(body.to_ascii_lowercase().contains("canvas"), "board canvas surface present");

    // Health + domains + default rich demo graph.
    let (status, _, body) = http(port, "GET", "/api/health", &[], None);
    assert_eq!(status, 200);
    assert!(body.contains("\"ok\":true"), "{body}");
    assert!(body.contains("hw-sensor-rev1"), "{body}");

    let (status, _, body) = http(port, "GET", "/api/domains", &[], None);
    assert_eq!(status, 200);
    assert!(body.contains("hardware-design"), "{body}");

    let (status, _, graph) = http(port, "GET", "/api/graph", &[], None);
    assert_eq!(status, 200);
    assert!(graph.contains("hw-sensor-rev1"), "{graph}");
    assert!(graph.contains("morphology"), "rich demo carries morphology: {graph}");

    // Analyze the posted graph (demo is intentionally cross-domain infeasible).
    let (status, _, body) = http(port, "POST", "/api/analyze", &[], Some(graph.as_bytes()));
    assert_eq!(status, 200);
    assert!(body.contains("\"feasible\":false"), "{body}");
    assert!(body.contains("\"cross_domain\":true"), "{body}");
    assert!(body.contains("\"wait_rules\""), "{body}");

    // Compile, human format + agent bundle.
    let (status, _, body) = http(port, "POST", "/api/compile?format=spec", &[], Some(graph.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Environmental Sensor Node"), "{body}");

    let (status, _, body) = http(port, "POST", "/api/compile?format=agent-bundle", &[], Some(graph.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"workspace_id\":\"hw-sensor-rev1\"") || body.contains("\"workspace_id\": \"hw-sensor-rev1\""), "{body}");

    // POST /api/graph updates the in-memory workspace and returns fresh diagnostics.
    let updated = graph.replace("Environmental Sensor Node Rev 1", "Studio Updated Title XYZ");
    let (status, _, body) = http(port, "POST", "/api/graph", &[], Some(updated.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"feasible\""), "fresh analyze returned: {body}");
    let (status, _, body) = http(port, "GET", "/api/graph", &[], None);
    assert_eq!(status, 200);
    assert!(body.contains("Studio Updated Title XYZ"), "{body}");

    // Unknown route is a clean JSON 404; wrong method is 405.
    let (status, _, body) = http(port, "GET", "/api/nope", &[], None);
    assert_eq!(status, 404, "{body}");
    let (status, _, _) = http(port, "DELETE", "/api/graph", &[], None);
    assert_eq!(status, 405);
    server.shutdown();
}

#[test]
fn compile_serves_three_task3_board_export_layouts() {
    let mut server = Server::spawn(&["serve", "--port", "0"], &[]);
    let port = server.port;
    let graph = r#"{
        "id":"board-http","title":"HTTP Board","domain_id":"general",
        "modules":[],"resource_borders":[],"seams":[],"temporal_links":[],
        "scenarios":[],"probe_history":[],"morphology":null,
        "ordered_checks":[{"id":"step1","label":"First HTTP check","rationale":"do it first"},{"id":"step2","label":"Second HTTP check","rationale":""}],
        "board_nodes":[
            {"id":"a","kind":"idea","state":"lead","text":"Alpha http path","detail":"chosen","x":640,"y":10},
            {"id":"b","kind":"idea","state":"open","text":"Beta http path","detail":"","x":0,"y":100},
            {"id":"c","kind":"rule","state":"open","text":"No peanuts","detail":"","x":320,"y":214},
            {"id":"d","kind":"check","state":"open","text":"Verify HTTP archives","detail":"ask librarian","x":640,"y":214}
        ],
        "board_edges":[{"a":"a","b":"c","kind":"link"}]
    }"#;
    // decision-note (canonical slug + alias)
    for (path, slug) in [("/api/compile?format=decision-note", "decision-note"), ("/api/compile?format=notes", "decision-note")] {
        let (status, _, body) = http(port, "POST", path, &[], Some(graph.as_bytes()));
        assert_eq!(status, 200, "{body}");
        assert!(body.contains(&format!("\"format\":\"{slug}\"")), "{body}");
        assert!(body.contains("HTTP Board"), "{body}");
        assert!(body.contains("## Chosen") && body.contains("Alpha http path"), "{body}");
        assert!(body.contains("## Rules") && body.contains("No peanuts"), "{body}");
        assert!(body.contains("## To check") && body.contains("Verify HTTP archives"), "{body}");
        assert!(body.contains("1. First HTTP check"), "{body}");
        assert!(!body.contains("QuickXplain"), "{body}");
    }
    // outline respects spatial (y, x) drag order: Alpha (row 0) before Beta (row 1)
    let (status, _, body) = http(port, "POST", "/api/compile?format=outline", &[], Some(graph.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"format\":\"outline\""), "{body}");
    let alpha = body.find("1. Alpha http path").expect(&body);
    let beta = body.find("2. Beta http path").expect(&body);
    assert!(alpha < beta, "{body}");
    // checklist emits unchecked boxes (canonical slug + alias)
    for path in ["/api/compile?format=checklist", "/api/compile?format=tasks"] {
        let (status, _, body) = http(port, "POST", path, &[], Some(graph.as_bytes()));
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("## Work to verify"), "{body}");
        assert!(body.contains("- [ ] First HTTP check"), "{body}");
        assert!(body.contains("- [ ] Verify HTTP archives"), "{body}");
    }
    server.shutdown();
}

#[test]
fn serve_rejects_oversized_and_malformed_requests_without_dying() {
    let mut server = Server::spawn(&["serve", "--port", "0"], &[]);
    let port = server.port;

    // Body over the 2 MiB cap -> 413.
    let big = vec![b'a'; 2 * 1024 * 1024 + 1];
    let (status, _, body) = http(port, "POST", "/api/analyze", &[], Some(&big));
    assert_eq!(status, 413, "oversized body: {status} {body}");

    // Garbage request line -> clean 400, no panic.
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    stream.write_all(b"GARBAGE\r\n\r\n").expect("write garbage");
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    assert!(raw.contains("400"), "malformed request response: {raw}");

    // Server is still healthy afterwards.
    let (status, _, body) = http(port, "GET", "/api/health", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"ok\":true"), "{body}");
    server.shutdown();
}

#[test]
fn share_requires_capability_token_and_scopes_guest_modes() {
    let mut server = Server::spawn(&["share", "--mode", "soka", "--port", "0"], &[]);
    let port = server.port;
    let token = server.token();
    assert_eq!(token.len(), 32, "128-bit hex token: {token}");
    assert!(token.chars().all(|c| c.is_ascii_hexdigit()));

    // Missing token -> 403; wrong token -> 403; valid header -> 200; ?token= -> 200.
    let (status, _, _) = http(port, "GET", "/api/graph", &[], None);
    assert_eq!(status, 403, "missing token must be rejected");
    let (status, _, _) = http(port, "GET", "/api/graph", &[("X-Prospector-Token", "deadbeefdeadbeefdeadbeefdeadbeef")], None);
    assert_eq!(status, 403, "wrong token must be rejected");
    let (status, _, body) = http(port, "GET", "/api/graph", &[("X-Prospector-Token", &token)], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hw-sensor-rev1"), "{body}");
    let qpath = format!("/api/graph?token={token}");
    let (status, _, _) = http(port, "GET", &qpath, &[], None);
    assert_eq!(status, 200, "?token= must be accepted");

    // Capability URL serves the studio with the scoped guest banner mode injected.
    let spath = format!("/s/{token}");
    let (status, _, body) = http(port, "GET", &spath, &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("guestBanner"), "guest banner markup present");
    assert!(body.contains("\"soka\""), "injected share mode soka: {}", &body[..body.len().min(2000)]);
    let (status, _, _) = http(port, "GET", "/s/00000000000000000000000000000000", &[], None);
    assert_eq!(status, 403, "wrong capability token must be rejected");

    // Mode scoping: soka guests cannot mutate the host workspace, and there
    // is no Brain endpoint for guests at all (403 even with a valid token).
    let (_, _, graph) = http(port, "GET", "/api/graph", &[("X-Prospector-Token", &token)], None);
    let (status, _, body) = http(
        port,
        "POST",
        "/api/graph",
        &[("X-Prospector-Token", &token)],
        Some(graph.as_bytes()),
    );
    assert_eq!(status, 403, "soka must not mutate host workspace: {body}");
    let bpath = format!("/api/brain?token={token}");
    let (status, _, _) = http(port, "GET", &bpath, &[], None);
    assert_eq!(status, 403, "brain endpoints are host-local only");

    // Analyze/compile previews still work for scoped guests.
    let (status, _, body) = http(port, "POST", "/api/analyze", &[("X-Prospector-Token", &token)], Some(graph.as_bytes()));
    assert_eq!(status, 200, "{body}");
    server.shutdown();
}

#[test]
fn share_with_missing_tunnel_binary_errors_cleanly() {
    let empty_dir = std::env::temp_dir().join(format!("prospector_no_path_{}", std::process::id()));
    std::fs::create_dir_all(&empty_dir).expect("create empty PATH dir");
    let out: Output = Command::new(env!("CARGO_BIN_EXE_prospector"))
        .args(["share", "--tunnel", "cloudflared", "--port", "0"])
        .env("PATH", &empty_dir)
        .stdin(Stdio::null())
        .output()
        .expect("run share with missing tunnel");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(!out.status.success(), "missing tunnel must fail: stdout={stdout} stderr={stderr}");
    let combined = format!("{stdout}{stderr}");
    assert!(combined.contains("cloudflared"), "error names the binary: {combined}");
    assert!(
        combined.to_ascii_lowercase().contains("not found"),
        "error explains the fix: {combined}"
    );
    let _ = std::fs::remove_dir_all(&empty_dir);
}

/// Send raw bytes and read the whole response (half-close our write side
/// first so the server can finish promptly on malformed input).
fn raw_http(port: u16, raw: &[u8]) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to server");
    stream.set_read_timeout(Some(Duration::from_secs(15))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(15))).ok();
    let _ = stream.write_all(raw);
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut text = String::new();
    let _ = stream.read_to_string(&mut text);
    text
}

#[test]
fn serve_with_tunnel_is_rejected_token_required() {
    // P0: `serve --tunnel ...` must fail fast with a clear error pointing
    // at `share`, so a tunneled server can never run token-less.
    let out: Output = Command::new(env!("CARGO_BIN_EXE_prospector"))
        .args(["serve", "--tunnel", "cloudflared", "--port", "0"])
        .stdin(Stdio::null())
        .output()
        .expect("run serve --tunnel");
    assert!(!out.status.success(), "serve --tunnel must be rejected");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(combined.contains("prospector share"), "error must point at share: {combined}");
    assert!(combined.to_ascii_lowercase().contains("token"), "error must mention the token: {combined}");
}

#[test]
fn local_mode_host_allowlist_and_post_guards() {
    let mut server = Server::spawn(&["serve", "--port", "0"], &[]);
    let port = server.port;

    // DNS-rebinding guard: a foreign Host header is rejected in Local mode.
    // (The helper's default Host line comes first; the server keeps the
    // last Host value, which is the evil one here.)
    let (status, _, body) = http(port, "GET", "/api/health", &[("Host", "evil.example")], None);
    assert_eq!(status, 403, "evil Host must be rejected: {body}");

    // Loopback Host with the bound port is allowed.
    let host_with_port = format!("127.0.0.1:{port}");
    let (status, _, body) = http(port, "GET", "/api/health", &[("Host", &host_with_port)], None);
    assert_eq!(status, 200, "loopback Host with bound port: {body}");

    let (_, _, graph) = http(port, "GET", "/api/graph", &[], None);

    // POST without a JSON Content-Type -> 415.
    let (status, _, body) = http(
        port,
        "POST",
        "/api/analyze",
        &[("Content-Type", "text/plain")],
        Some(graph.as_bytes()),
    );
    assert_eq!(status, 415, "text/plain POST must be 415: {body}");

    // Cross-origin JSON POST in Local mode -> 403 (CSRF guard).
    let (status, _, body) = http(
        port,
        "POST",
        "/api/analyze",
        &[("Origin", "https://evil.example"), ("Content-Type", "application/json")],
        Some(graph.as_bytes()),
    );
    assert_eq!(status, 403, "cross-origin POST must be 403: {body}");

    // Same-origin JSON POST still works.
    let origin = format!("http://127.0.0.1:{port}");
    let (status, _, body) = http(
        port,
        "POST",
        "/api/analyze",
        &[("Origin", &origin), ("Content-Type", "application/json")],
        Some(graph.as_bytes()),
    );
    assert_eq!(status, 200, "same-origin POST: {body}");
    server.shutdown();
}

#[test]
fn oversized_header_and_chunk_overflow_are_rejected_cleanly() {
    let mut server = Server::spawn(&["serve", "--port", "0"], &[]);
    let port = server.port;

    // A single header line far beyond the bounded reader's budget, with
    // no newline until the very end: must answer 431 promptly (not try
    // to allocate the whole line).
    let mut raw = Vec::new();
    raw.extend_from_slice(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pad: ");
    raw.extend(std::iter::repeat_n(b'a', 200_000));
    raw.extend_from_slice(b"\r\n\r\n");
    let resp = raw_http(port, &raw);
    assert!(resp.contains("431"), "oversized header line must be 431: {resp:.200}");

    // Chunked body with a maximally hostile chunk size (usize::MAX):
    // checked arithmetic must turn this into a clean 413, never overflow.
    let resp = raw_http(
        port,
        b"POST /api/analyze HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nabc",
    );
    assert!(resp.contains("413"), "overflow chunk size must be 413: {resp:.200}");

    // And a chunk size that overflows usize parsing entirely -> 400.
    let resp = raw_http(
        port,
        b"POST /api/analyze HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\nfffffffffffffffff\r\nabc",
    );
    assert!(resp.contains("400"), "unparseable chunk size must be 400: {resp:.200}");

    // Server is still healthy after all of the above.
    let (status, _, body) = http(port, "GET", "/api/health", &[], None);
    assert_eq!(status, 200, "server must survive: {body}");
    assert!(body.contains("\"ok\":true"), "{body}");
    server.shutdown();
}

#[test]
fn scoped_guest_projections_strip_private_data() {
    // Private markers present in the built-in demo graph that must NEVER
    // reach scoped guests (rationales, argument text, probe questions,
    // scenario stimuli, seam contracts, incompatibility reasons).
    let private_markers = [
        "without heating",
        "24-month life",
        "Passivation dip",
        "hybrid supercap leakage",
        "90 days idle",
        "CR2032 internal resistance",
        "3.3V rail ripple",
    ];

    // --- SOKA: blinded mirror prompts only; compile fully blocked. ---
    let mut soka = Server::spawn(&["share", "--mode", "soka", "--port", "0"], &[]);
    let token = soka.token();
    let (status, _, body) = http(soka.port, "GET", "/api/graph", &[("X-Prospector-Token", &token)], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hw-sensor-rev1"), "id present: {body}");
    assert!(body.contains("Primary Battery Chemistry"), "decision title is the mirror prompt: {body}");
    assert!(body.contains("mirror_prompts"), "soka projection shape: {body}");
    for marker in private_markers {
        assert!(!body.contains(marker), "soka projection leaked '{marker}': {body}");
    }
    assert!(!body.contains("lora_915"), "soka must not expose morphology: {body}");
    assert!(!body.contains("outdoor field sensor"), "soka must not expose vision statement: {body}");

    let (status, _, body) = http(
        soka.port,
        "POST",
        "/api/compile",
        &[("X-Prospector-Token", &token)],
        Some(body.as_bytes()),
    );
    assert_eq!(status, 403, "soka compile must be blocked: {body}");
    soka.shutdown();

    // --- GRILL-US: dimensions + public decisions + probe choices only;
    // graph mutation and agent-bundle export blocked, human preview OK. ---
    let mut grill = Server::spawn(&["share", "--mode", "grill-us", "--port", "0"], &[]);
    let token = grill.token();
    let (status, _, body) = http(grill.port, "GET", "/api/graph", &[("X-Prospector-Token", &token)], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Primary Battery Chemistry"), "public decision: {body}");
    assert!(body.contains("lora_915"), "morphological dimensions included: {body}");
    assert!(body.contains("defer_to_spike"), "probe choices included: {body}");
    assert!(body.contains("outdoor field sensor"), "vision statement included: {body}");
    for marker in private_markers {
        assert!(!body.contains(marker), "grill-us projection leaked '{marker}': {body}");
    }
    let projection = body.clone();

    let (status, _, body) = http(
        grill.port,
        "POST",
        "/api/graph",
        &[("X-Prospector-Token", &token)],
        Some(projection.as_bytes()),
    );
    assert_eq!(status, 403, "grill-us graph mutation must be blocked: {body}");

    let (status, _, body) = http(
        grill.port,
        "POST",
        "/api/compile?format=agent-bundle",
        &[("X-Prospector-Token", &token)],
        Some(projection.as_bytes()),
    );
    assert_eq!(status, 403, "grill-us agent-bundle export must be blocked: {body}");
    for query in ["format=subagents", "format=subagent-briefs"] {
        let path = format!("/api/compile?{query}");
        let (status, _, body) = http(grill.port, "POST", &path, &[("X-Prospector-Token", &token)], Some(projection.as_bytes()));
        assert_eq!(status, 403, "grill-us {query} export must be blocked: {body}");
    }

    let (status, _, body) = http(
        grill.port,
        "POST",
        "/api/compile?format=spec",
        &[("X-Prospector-Token", &token)],
        Some(projection.as_bytes()),
    );
    assert_eq!(status, 200, "grill-us human-format preview allowed: {body}");
    grill.shutdown();
}

fn pr15_state_fixture(proposals_json: &str) -> (std::path::PathBuf, String) {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let uniq = format!("{}-{}-{n}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0));
    let state_path = std::env::temp_dir().join(format!("prospector-pr15-{uniq}-state.json"));
    let graph_json = r#"{"id":"pr15-ws","title":"PR15 Workspace","domain_id":"general","vision_statement":"","non_goals":[],"phase":"possibility_space","modules":[{"id":"core_mod","name":"Core","purpose":"core purpose","aggregate_summary":"","phase":"possibility_space","decisions":[{"id":"d1","title":"Pick direction","door_kind":"one_way","status":"unprobed","candidates":["Alpha","Beta"],"selected":null,"rationale":"","volatility_rank":1,"priority_rank":1,"veto_condition":null}],"arguments":[],"resource_draws":{}}],"seams":[],"resource_borders":[{"id":"budget_usd","label":"Budget","ceiling":1000,"unit":"USD","hard_limit":true,"stretch_ceiling":null,"provisional":false}],"morphology":null,"temporal_links":[],"scenarios":[],"probe_history":[]}"#;
    let envelope = format!(r#"{{"graph":{graph_json},"hypotheses":[],"turn_history":[{{"turn":0,"user_answer":"goal answer","probe_id":"p1","probe_ids":["p1"],"probe_kind":"space_splitter","observation_answer":null,"diff_summary":[],"diagnostics_summary":[],"recommended_probe_id":null}}],"diagnostics":null,"domain_pack":null,"goal":"test goal","provider":"","model":null,"base_url":null,"pending_probe":{{"id":"p1","kind":"space_splitter","question":"Alpha or Beta?","rationale":"r","option_a_label":"Alpha","option_b_label":"Beta","expanded_options":[],"target_ids":["d1"],"target_dimension":null,"cognitive_cost":1,"solver_evidence":[]}},"pending_probe_bundle":[],"probe_bundle_size":3,"candidate_probes":[],"stopped":false,"confirmed_scenario_ids":[],"stop_reason":null,"active_memory_chips":[],"ignored_memory_ids":[],"revision":3,"guest_proposals":[{proposals_json}]}}"#);
    std::fs::write(&state_path, &envelope).expect("write state fixture");
    (state_path, graph_json.to_string())
}

#[test]
fn serve_state_json_roundtrip_guest_proposal_and_loopback_badge_pr15() {
    // PR #15: `serve state.json` loads the full session envelope (not a
    // bare graph), persists Studio edits back atomically behind a
    // revision guard, queues guest proposals for facilitator accept,
    // and badges local loopback (no tunnel).
    let (state_path, graph_json) = pr15_state_fixture("");
    let path_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", &path_str, "--port", "0", "--tunnel", "none"], &[]);
    let port = server.port;

    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"pending_probes\""), "pending probes exposed: {body}");
    assert!(body.contains("Alpha or Beta?"), "pending probe question: {body}");
    assert!(body.contains("\"revision\":3"), "revision 3: {body}");
    assert!(body.contains("local loopback"), "tunnel-none badge: {body}");
    assert!(!body.contains("ephemeral tunnel"), "no tunnel active: {body}");

    // Stale revision -> 409; current revision -> persisted bump to 4.
    let updated_graph = graph_json.replace("PR15 Workspace", "PR15 Updated");
    let stale = format!(r#"{{"graph":{updated_graph},"revision":2}}"#);
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(stale.as_bytes()));
    assert_eq!(status, 409, "stale revision must conflict: {body}");
    let fresh = format!(r#"{{"graph":{updated_graph},"revision":3}}"#);
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(fresh.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"revision\":4"), "bumped revision: {body}");
    let on_disk = std::fs::read_to_string(&state_path).expect("state file persisted");
    assert!(on_disk.contains("PR15 Updated"), "Studio edit persisted to state.json: {on_disk}");
    assert!(on_disk.contains("\"revision\": 4"), "revision persisted: {on_disk}");

    // Guest proposal queues (no direct mutation), facilitator accepts.
    let (status, _, body) = http(port, "POST", "/api/guest-proposals", &[], Some(br#"{"probe_id":"p1","decision_id":"d1","choice":"Alpha","answer":"Alpha"}"#));
    assert_eq!(status, 201, "{body}");
    let gp_id = body.split("\"id\":\"").nth(1).and_then(|s| s.split('"').next()).expect("proposal id");
    assert!(gp_id.starts_with("gp-"), "proposal id: {body}");
    let (status, _, body) = http(port, "GET", "/api/graph", &[], None);
    assert_eq!(status, 200);
    assert!(!body.contains("\"selected\":\"Alpha\""), "guest proposal must NOT mutate directly: {body}");
    let accept_path = format!("/api/guest-proposals/{gp_id}/accept");
    let (status, _, body) = http(port, "POST", &accept_path, &[], Some(b"{}"));
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = http(port, "GET", "/api/graph", &[], None);
    assert_eq!(status, 200);
    assert!(body.contains("\"selected\":\"Alpha\""), "accepted proposal applied: {body}");
    let on_disk = std::fs::read_to_string(&state_path).expect("state file after accept");
    assert!(on_disk.contains("\"status\": \"accepted\""), "proposal decision persisted: {on_disk}");

    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn serve_concurrent_workspace_posts_exactly_one_wins_p0() {
    // P0/P1-1 regression: 16 concurrent writers at the same revision
    // inside ONE critical section -> exactly 1x200 + 15x409.
    let (state_path, graph_json) = pr15_state_fixture("");
    let path_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", &path_str, "--port", "0", "--tunnel", "none"], &[]);
    let port = server.port;
    let writers = std::sync::Barrier::new(16);
    let statuses: Vec<u16> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..16).map(|i| {
            let writers = &writers;
            let graph = graph_json.replace("PR15 Workspace", &format!("PR15 Writer {i}"));
            scope.spawn(move || {
                let body = format!(r#"{{"graph":{graph},"revision":3}}"#);
                writers.wait();
                let (status, _, response) = http(port, "POST", "/api/workspace", &[], Some(body.as_bytes()));
                assert!(matches!(status, 200 | 409), "writer {i} got {status}: {response}");
                status
            })
        }).collect();
        handles.into_iter().map(|h| h.join().expect("writer thread")).collect()
    });
    let wins = statuses.iter().filter(|s| **s == 200).count();
    let conflicts = statuses.iter().filter(|s| **s == 409).count();
    assert_eq!(wins, 1, "exactly one writer may win: {statuses:?}");
    assert_eq!(conflicts, 15, "all others must 409: {statuses:?}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200);
    assert!(body.contains("\"revision\":4"), "single bump to 4: {body}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn serve_external_disk_update_visible_and_blocks_stale_post_p0() {
    // P0 regression: an external writer (CLI session step / second
    // process) advances state.json on disk while the server runs;
    // host GETs must reflect it immediately and stale POSTs must 409
    // instead of overwriting the external turn/proposal.
    let (state_path, graph_json) = pr15_state_fixture("");
    let path_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", &path_str, "--port", "0", "--tunnel", "none"], &[]);
    let port = server.port;
    let (status, _, _) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200);
    // Simulate the external process: rewrite the file at rev 4 with a
    // new title + a guest proposal from the other process.
    let mut on_disk = std::fs::read_to_string(&state_path).expect("read fixture");
    on_disk = on_disk.replace("PR15 Workspace", "External Title");
    on_disk = on_disk.replace("\"revision\":3", "\"revision\":4");
    on_disk = on_disk.replace("\"guest_proposals\":[]", "\"guest_proposals\":[{\"id\":\"gp-ext-1\",\"probe_id\":\"p1\",\"decision_id\":\"d1\",\"answer\":\"Beta\",\"choice\":\"Beta\",\"proposer\":\"other-process\",\"status\":\"pending\",\"submitted_at_revision\":3}]");
    std::fs::write(&state_path, &on_disk).expect("external write");
    // Host GETs see it immediately (graph + workspace + proposals).
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("External Title"), "external graph visible: {body}");
    assert!(body.contains("gp-ext-1"), "external proposal visible: {body}");
    assert!(body.contains("\"revision\":4"), "external revision visible: {body}");
    let (status, _, body) = http(port, "GET", "/api/guest-proposals", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("gp-ext-1"), "proposal queue synced: {body}");
    // Stale Studio POST (rev 3) must 409 and NOT overwrite the file.
    let stale_body = format!(r#"{{"graph":{graph_json},"revision":3}}"#);
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(stale_body.as_bytes()));
    assert_eq!(status, 409, "stale writer must conflict: {body}");
    let after = std::fs::read_to_string(&state_path).expect("reread");
    assert!(after.contains("External Title"), "external write preserved: {after}");
    assert!(after.contains("gp-ext-1"), "external proposal preserved: {after}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn proposal_role_rate_limit_and_decided_eviction_p1_4() {
    // Soka tokens may NOT submit proposals.
    let mut soka = Server::spawn(&["share", "--mode", "soka", "--port", "0"], &[]);
    let token = soka.token();
    let (status, _, body) = http(soka.port, "POST", "/api/guest-proposals", &[("X-Prospector-Token", &token)], Some(br#"{"answer":"Alpha"}"#));
    assert_eq!(status, 403, "soka proposal must be forbidden: {body}");
    soka.shutdown();

    // Rate limit: 15 per 60s per token/host -> 16th is 429.
    let (state_path, _graph) = pr15_state_fixture("");
    let path_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", &path_str, "--port", "0", "--tunnel", "none"], &[]);
    let port = server.port;
    for i in 0..15 {
        let body = format!(r#"{{"answer":"proposal {i}"}}"#);
        let (status, _, resp) = http(port, "POST", "/api/guest-proposals", &[], Some(body.as_bytes()));
        assert_eq!(status, 201, "proposal {i}: {resp}");
    }
    let (status, _, body) = http(port, "POST", "/api/guest-proposals", &[], Some(br#"{"answer":"one too many"}"#));
    assert_eq!(status, 429, "16th proposal in window must rate-limit: {body}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);

    // Decided-eviction liveness + host clear-decided: 500 decided
    // proposals on disk must not lock the queue forever.
    let decided: Vec<String> = (0..500).map(|i| format!(r#"{{"id":"gp-old-{i}","answer":"old {i}","status":"accepted"}}"#)).collect();
    let (state_path, _graph) = pr15_state_fixture(&decided.join(","));
    let path_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", &path_str, "--port", "0", "--tunnel", "none"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/guest-proposals", &[], Some(br#"{"answer":"fresh proposal"}"#));
    assert_eq!(status, 201, "decided history must not lock the queue: {body}");
    let (status, _, body) = http(port, "GET", "/api/guest-proposals", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains("gp-old-0"), "oldest decided evicted: {body}");
    assert_eq!(body.matches("\"id\":").count(), 500, "queue stays capped at 500: {body}");
    let (status, _, body) = http(port, "POST", "/api/guest-proposals/clear-decided", &[], Some(b"{}"));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"cleared\":499"), "clear-decided count: {body}");
    let (status, _, body) = http(port, "GET", "/api/guest-proposals", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("fresh proposal"), "pending survives clear: {body}");
    assert!(!body.contains("gp-old-1"), "decided cleared: {body}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

fn task2_json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).expect("response body is JSON")
}

fn task2_unique_state_path(tag: &str) -> std::path::PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let uniq = format!("{}-{}-{n}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0));
    std::env::temp_dir().join(format!("prospector-task2-{tag}-{uniq}-state.json"))
}

fn task2_closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let port = listener.local_addr().expect("local addr").port();
    drop(listener);
    port
}

#[test]
fn serve_empty_and_legacy_demo_report_start_metadata_task2() {
    // `--empty` boots a blank board (no user session); legacy bare
    // `serve` keeps the built-in demo placeholder. Both advertise
    // frictionless-start metadata so Studio v2 can show Freeform
    // Start instead of the demo.
    let mut empty = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty"], &[]);
    let (status, _, body) = http(empty.port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["has_user_session"], false, "{ws}");
    assert_eq!(ws["default_provider"], "mock", "{ws}");
    assert_eq!(ws["default_domain"], "general", "{ws}");
    assert_eq!(ws["revision"], 0, "{ws}");
    assert_eq!(ws["graph"]["modules"].as_array().map(|m| m.len()), Some(0), "blank board: {ws}");
    // In-memory session (no `--out`): revision stays monotonic across
    // a legacy workspace write and a host session step.
    let empty_port = empty.port;
    let (status, _, body) = http(empty_port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Plan a study"}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    assert_eq!(started["revision"], 1, "{started}");
    let ws_body = serde_json::json!({"graph": started["graph"], "revision": 1}).to_string();
    let (status, _, body) = http(empty_port, "POST", "/api/workspace", &[], Some(ws_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["revision"], 2, "{body}");
    let (status, _, body) = http(empty_port, "POST", "/api/session/step", &[], Some(br#"{"answer":"A lab study","revision":2}"#));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["revision"], 3, "step must advance past the workspace write: {body}");
    empty.shutdown();

    let mut demo = Server::spawn(&["serve", "--port", "0"], &[]);
    let (status, _, body) = http(demo.port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["has_user_session"], false, "demo placeholder is not a user session: {ws}");
    assert_eq!(ws["default_provider"], "pi", "{ws}");
    assert_eq!(ws["default_domain"], "hardware-design", "{ws}");
    assert_eq!(ws["graph"]["id"], "hw-sensor-rev1", "{ws}");
    demo.shutdown();
}

#[test]
fn workspace_session_directive_replace_and_reset_task4() {
    // Task 4 Round-2 P1-3: POST /api/workspace accepts an optional
    // session directive -- `"session": <envelope>` replaces the
    // server session (imported session.json keeps its turn history +
    // pending probes after reload) and `"reset_session": true`
    // installs a fresh empty session (fresh board / board-only import
    // clears any previous session). Regression: previously a graph-only
    // write left the stale shared.session in place, so reload showed
    // the OLD session's history over an imported board.
    let state_path = task2_unique_state_path("task4-directive");
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Original session goal"}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    assert_eq!(started["revision"], 1, "{started}");
    assert_eq!(started["has_user_session"], true, "{started}");

    // (a) Import a different session envelope over the live one.
    let mut imported_graph = started["graph"].clone();
    imported_graph["title"] = serde_json::json!("Imported Session Board");
    imported_graph["vision_statement"] = serde_json::json!("Imported session goal");
    // Gate 5 #11: a started session now persists its displayed
    // transcript; an imported envelope brings its own (none here).
    imported_graph["board_messages"] = serde_json::json!([]);
    let mut imported_session = started["session"].clone();
    imported_session["goal"] = serde_json::json!("Imported session goal");
    imported_session["turn_history"] = serde_json::json!([
        {"turn": 0, "user_answer": "Imported answer alpha"},
        {"turn": 1, "user_answer": "Imported answer beta"},
    ]);
    let imported_probe = serde_json::json!({"id": "imp-1", "kind": "hidden_warrant", "question": "Imported pending question?", "natural_question": "Imported pending question?"});
    imported_session["pending_probe"] = imported_probe.clone();
    imported_session["pending_probe_bundle"] = serde_json::json!([imported_probe]);
    imported_session["graph"] = imported_graph.clone();
    let payload = serde_json::json!({"graph": imported_graph, "revision": 1, "session": imported_session}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["revision"], 2, "{body}");
    // Reload: imported history/probes/graph win, originals are gone.
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["title"], "Imported Session Board", "{ws}");
    assert_eq!(ws["session"]["goal"], "Imported session goal", "{ws}");
    let answers: Vec<&str> = ws["turn_history"].as_array().expect("turns").iter().filter_map(|t| t["user_answer"].as_str()).collect();
    assert_eq!(answers, vec!["Imported answer alpha", "Imported answer beta"], "{ws}");
    assert_eq!(ws["pending_probes"].as_array().map(|a| a.len()), Some(1), "{ws}");
    assert_eq!(ws["pending_probes"][0]["question"], "Imported pending question?", "{ws}");
    assert!(!body.contains("Original session goal"), "stale session goal leaked: {body}");

    // (b) Board-only write with reset_session clears imported history.
    let mut fresh_graph = ws["graph"].clone();
    fresh_graph["title"] = serde_json::json!("Fresh Board XYZ");
    fresh_graph["vision_statement"] = serde_json::json!("Fresh board vision");
    let payload = serde_json::json!({"graph": fresh_graph, "revision": 2, "reset_session": true}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["revision"], 3, "{body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["title"], "Fresh Board XYZ", "{ws}");
    assert_eq!(ws["turn_history"].as_array().map(|a| a.len()), Some(0), "reset must clear turn history: {ws}");
    assert_eq!(ws["pending_probes"].as_array().map(|a| a.len()), Some(0), "reset must clear pending probes: {ws}");
    assert_eq!(ws["session"]["goal"], "Fresh board vision", "{ws}");
    assert!(!body.contains("Imported answer alpha"), "stale imported history leaked: {ws}");

    // (c) Board-notes session (what Studio sends for an imported
    // prospector-board-1 file): notes survive as turn history + a
    // pending probe after reload.
    let mut picnic_graph = ws["graph"].clone();
    picnic_graph["title"] = serde_json::json!("Picnic Board");
    let picnic_session = serde_json::json!({
        "graph": picnic_graph.clone(),
        "goal": "Picnic Board",
        "turn_history": [{"turn": 0, "user_answer": "Picnic note kept"}],
        "pending_probe": {"id": "note-0", "kind": "hidden_warrant", "question": "Bring blankets?", "natural_question": "Bring blankets?"},
        "pending_probe_bundle": [{"id": "note-0", "kind": "hidden_warrant", "question": "Bring blankets?", "natural_question": "Bring blankets?"}],
    });
    let payload = serde_json::json!({"graph": picnic_graph, "revision": 3, "session": picnic_session}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["title"], "Picnic Board", "{ws}");
    assert!(body.contains("Picnic note kept"), "board note lost on reload: {ws}");
    assert!(body.contains("Bring blankets?"), "board probe lost on reload: {ws}");

    // The file-backed envelope on disk agrees (no stale session file).
    let on_disk = std::fs::read_to_string(&state_path).expect("state file persisted");
    assert!(on_disk.contains("Picnic Board"), "disk envelope stale: {on_disk}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn workspace_board_messages_preserved_exactly_task4() {
    // Task 4 final P1-3: graph.board_messages persists the board thread
    // verbatim (exact order, duplicate replies kept, no synthetic
    // probes invented from messages), while a session.json-style write
    // with empty board_messages keeps its turn_history/pending that way.
    let state_path = task2_unique_state_path("task4-board-messages");
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let mut graph = task2_json(&body)["graph"].clone();
    graph["title"] = serde_json::json!("Messages Board");
    let exact = serde_json::json!([
        {"by": "me", "body": "Yes"},
        {"by": "guide", "body": "First follow-up?"},
        {"by": "event", "body": "Added something"},
        {"by": "me", "body": "Yes"},
        {"by": "guide", "body": "Second follow-up?"},
    ]);
    graph["board_messages"] = exact.clone();
    let payload = serde_json::json!({"graph": graph, "revision": 0, "reset_session": true}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["board_messages"], exact, "board messages must round-trip 1:1 (order + duplicates): {ws}");
    assert_eq!(ws["turn_history"].as_array().map(|a| a.len()), Some(0), "board messages must not become session turns: {ws}");
    assert_eq!(ws["pending_probes"].as_array().map(|a| a.len()), Some(0), "board messages must not invent probes: {ws}");
    assert!(!body.contains("\"option_a_label\":\"Option A\""), "dummy probe options invented: {body}");

    // Session-style write with EMPTY board_messages: server invents
    // nothing; turn history + pending probes ride the session slot.
    let mut graph2 = ws["graph"].clone();
    graph2["board_messages"] = serde_json::json!([]);
    let sess = serde_json::json!({
        "graph": graph2.clone(),
        "goal": "Session messages goal",
        "turn_history": [{"turn": 0, "user_answer": "Session turn answer"}],
        "pending_probe": {"id": "sp-1", "kind": "hidden_warrant", "question": "Session pending q?"},
        "pending_probe_bundle": [{"id": "sp-1", "kind": "hidden_warrant", "question": "Session pending q?"}],
    });
    let payload = serde_json::json!({"graph": graph2, "revision": 1, "session": sess}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["board_messages"].as_array().map(|a| a.len()), Some(0), "empty board_messages stays empty: {ws}");
    assert!(body.contains("Session turn answer"), "session turn lost: {ws}");
    assert!(body.contains("Session pending q?"), "session pending lost: {ws}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn host_session_mock_e2e_start_analyze_step_fail_finalize_task2() {
    // (a) start, (b) stateless analyze/compile previews, (c) host step
    // with combine/decline/ordered extras + stale-revision 409,
    // (d) failing-provider 502 then save-note finalize — all over
    // raw HTTP against `serve --provider mock --empty --out`.
    let state_path = task2_unique_state_path("e2e");
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;

    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["has_user_session"], false);

    // Cross-origin session POST is CSRF-blocked in local mode.
    let (status, _, body) = http(port, "POST", "/api/session/start", &[("Origin", "https://evil.example")], Some(br#"{"goal":"x"}"#));
    assert_eq!(status, 403, "cross-origin start must be 403: {body}");

    // Empty/whitespace goal -> 400.
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"   "}"#));
    assert_eq!(status, 400, "empty goal must be 400: {body}");

    // (a) Start creates a live Turn-0 session.
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Design a traybake dinner for six under $40"}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    assert_eq!(started["has_user_session"], true, "{started}");
    assert_eq!(started["revision"], 1, "{started}");
    assert!(!started["pending_probes"].as_array().expect("probes").is_empty(), "Turn-0 probes present: {started}");
    assert_eq!(started["turn_history"].as_array().expect("turns").len(), 1, "{started}");
    assert_eq!(started["turn_history"][0]["turn"], 0, "{started}");
    assert!(started.get("diagnostics").is_some_and(|d| d.is_object()), "diagnostics exposed: {started}");
    let saved_title = started["graph"]["title"].as_str().expect("title").to_string();
    let archetypes: Vec<String> = started["graph"]["morphology"]["dimensions"].as_array().expect("dims").iter()
        .find(|d| d["id"] == "archetype").expect("archetype dim")["options"].as_array().expect("options")
        .iter().filter_map(|o| o.as_str().map(str::to_string)).collect();
    assert!(archetypes.len() >= 2, "archetypes seeded: {archetypes:?}");
    let first_border = started["graph"]["resource_borders"][0]["id"].as_str().expect("border id").to_string();
    let on_disk = std::fs::read_to_string(&state_path).expect("--out state persisted at start");
    assert!(on_disk.contains("traybake dinner"), "goal persisted: {on_disk}");

    // (b) Stateless previews: an infeasible candidate (locked option
    // also nogood-eliminated) analyzes infeasible and compiles,
    // without mutating the saved workspace or its revision.
    let mut candidate = started["graph"].clone();
    candidate["title"] = serde_json::json!("Preview Title XYZ");
    candidate["morphology_commitments"]["locked"] = serde_json::json!({"archetype": archetypes[0]});
    candidate["morphology_commitments"]["nogoods"] = serde_json::json!([{ "options": [{ "dimension": "archetype", "option": archetypes[0] }], "layer": "empirical", "reason": "preview-only elimination" }]);
    let analyze_body = serde_json::json!({"graph": candidate}).to_string();
    let (status, _, body) = http(port, "POST", "/api/analyze", &[], Some(analyze_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["feasible"], false, "infeasible preview: {body}");
    let compile_body = serde_json::json!({"graph": candidate, "format": "shortlist"}).to_string();
    let (status, _, body) = http(port, "POST", "/api/compile", &[], Some(compile_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let compiled = task2_json(&body);
    assert_eq!(compiled["format"], "shortlist", "{compiled}");
    assert!(compiled["output"].as_str().expect("output").contains("Preview Title XYZ"), "preview graph compiled: {compiled}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["revision"], 1, "previews must not bump revision: {ws}");
    assert_eq!(ws["graph"]["title"].as_str().expect("title"), saved_title, "previews must not mutate saved graph: {ws}");
    // Compile with format-only body falls back to the SAVED graph.
    let (status, _, body) = http(port, "POST", "/api/compile?format=decision", &[], Some(br#"{"format":"decision"}"#));
    assert_eq!(status, 200, "{body}");
    assert!(task2_json(&body)["output"].as_str().expect("output").contains(&saved_title), "saved-graph compile: {body}");

    // (c) Host step applies immediately (never guest-proposals),
    // with combine lineage, declined border, and ordered checks.
    let step_body = serde_json::json!({
        "answer": format!("I lean toward {}", archetypes[0]),
        "combine_options": [archetypes[0], archetypes[1]],
        "merged_label": "Combined Standard Lean",
        "decline_borders": [first_border],
        "ordered_checks": ["Scramble joins first", "Shuffle time within each colony second"],
        "revision": 1,
    }).to_string();
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(step_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let stepped = task2_json(&body);
    assert_eq!(stepped["revision"], 2, "{stepped}");
    assert_eq!(stepped["turn_history"].as_array().expect("turns").len(), 2, "{stepped}");
    assert!(stepped["turn_history"][1]["user_answer"].as_str().expect("answer").contains("I lean toward"), "host reply recorded: {stepped}");
    assert_eq!(stepped["guest_proposals"].as_array().expect("proposals").len(), 0, "host replies never queue as guest proposals: {stepped}");
    let modules = stepped["graph"]["modules"].as_array().expect("modules");
    let merged = modules.iter().find(|m| m["name"] == "Combined Standard Lean").expect("merged module on the board");
    let parents: Vec<&str> = merged["parent_ideas"].as_array().expect("parents").iter().filter_map(|p| p.as_str()).collect();
    assert!(parents.contains(&archetypes[0].as_str()) && parents.contains(&archetypes[1].as_str()), "visible combine lineage: {parents:?}");
    let declined: Vec<&str> = stepped["graph"]["declined_border_ids"].as_array().expect("declined").iter().filter_map(|d| d.as_str()).collect();
    assert!(declined.contains(&first_border.as_str()), "declined border recorded: {declined:?}");
    assert!(!stepped["graph"]["resource_borders"].as_array().expect("borders").iter().any(|b| b["id"] == first_border), "declined border removed from active borders");
    let check_labels: Vec<&str> = stepped["graph"]["ordered_checks"].as_array().expect("ordered").iter().filter_map(|c| c["label"].as_str()).collect();
    assert_eq!(check_labels, ["Scramble joins first", "Shuffle time within each colony second"], "ordered sequence preserved verbatim");

    // Stale revision -> 409 with fresh workspace, no mutation.
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"answer":"stale reply","revision":1}"#));
    assert_eq!(status, 409, "stale step must conflict: {body}");
    let stale = task2_json(&body);
    assert_eq!(stale["revision"], 2, "{stale}");
    let (_status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(task2_json(&body)["turn_history"].as_array().expect("turns").len(), 2, "stale step must not append turns: {body}");

    // (d) Failing provider -> 502, saved turns + revision untouched;
    // then finalize with save_note preserves the reply verbatim.
    let precious = "PRECIOUS REPLY that must survive verbatim 12345";
    let closed = task2_closed_port();
    let fail_body = serde_json::json!({"answer": precious, "provider": "openai-compat", "base_url": format!("http://127.0.0.1:{closed}/v1"), "model": "stub-model", "revision": 2}).to_string();
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(fail_body.as_bytes()));
    assert_eq!(status, 502, "failing provider must be 502: {body}");
    let failed = task2_json(&body);
    assert_eq!(failed["retryable"], true, "{failed}");
    assert_eq!(failed["saved_turns"], 2, "{failed}");
    assert_eq!(failed["revision"], 2, "{failed}");
    assert!(!failed["error"].as_str().expect("error").is_empty(), "{failed}");
    let (_status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    let ws = task2_json(&body);
    assert_eq!(ws["revision"], 2, "failed step must not bump revision: {ws}");
    assert_eq!(ws["turn_history"].as_array().expect("turns").len(), 2, "failed step must not append turns: {ws}");
    assert!(!body.contains(precious), "unapplied reply not in saved history yet: {body}");

    let note_body = serde_json::json!({"format": "decision", "save_note": precious, "revision": 2}).to_string();
    let (status, _, body) = http(port, "POST", "/api/session/finalize", &[], Some(note_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let finished = task2_json(&body);
    assert_eq!(finished["format"], "decision", "{finished}");
    assert_eq!(finished["polished"], false, "{finished}");
    assert_eq!(finished["revision"], 3, "save_note bumps revision: {finished}");
    assert_eq!(finished["note_saved"], true, "{finished}");
    assert!(finished["markdown"].as_str().expect("markdown").contains(precious), "note verbatim in Decision Note: {finished}");
    let (_status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    let ws = task2_json(&body);
    assert_eq!(ws["turn_history"].as_array().expect("turns").len(), 3, "{ws}");
    assert_eq!(ws["turn_history"][2]["user_answer"], precious, "note recorded verbatim in turn_history: {ws}");
    server.shutdown();
    let on_disk = std::fs::read_to_string(&state_path).expect("state persisted after finalize");
    assert!(on_disk.contains(precious), "note persisted verbatim to --out state: {on_disk}");

    // Reopening the --out state resumes the user session.
    let mut resumed = Server::spawn(&["serve", &state_str, "--port", "0", "--provider", "mock"], &[]);
    let (status, _, body) = http(resumed.port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["has_user_session"], true, "{ws}");
    assert_eq!(ws["revision"], 3, "{ws}");
    assert!(body.contains(precious), "resumed session keeps the note: {body}");
    resumed.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn guest_tokens_are_forbidden_on_host_session_endpoints_task2() {
    // (e) grill-us/soka capability tokens can preview but can NEVER
    // drive the host session lifecycle.
    for mode in ["grill-us", "soka"] {
        let mut server = Server::spawn(&["share", "--mode", mode, "--port", "0"], &[]);
        let token = server.token();
        for (path, body) in [
            ("/api/session/start", br#"{"goal":"guest takeover"}"#.as_slice()),
            ("/api/session/step", br#"{"answer":"guest reply"}"#.as_slice()),
            ("/api/session/finalize", br#"{"format":"decision"}"#.as_slice()),
        ] {
            let (status, _, resp) = http(server.port, "POST", path, &[("X-Prospector-Token", &token)], Some(body));
            assert_eq!(status, 403, "{mode} token must be forbidden on {path}: {resp}");
        }
        server.shutdown();
    }
}

fn task2_raw_graph_fixture(tag: &str) -> (std::path::PathBuf, String) {
    let graph_json = r#"{"id":"raw-ws","title":"Raw Out Title","domain_id":"general","vision_statement":"raw goal","non_goals":[],"phase":"possibility_space","modules":[{"id":"core_mod","name":"Core","purpose":"core purpose","aggregate_summary":"","phase":"possibility_space","decisions":[{"id":"d1","title":"Pick direction","door_kind":"one_way","status":"unprobed","candidates":["Alpha","Beta"],"selected":null,"rationale":"","volatility_rank":1,"priority_rank":1,"veto_condition":null}],"arguments":[],"resource_draws":{}}],"seams":[],"resource_borders":[{"id":"budget_usd","label":"Budget","ceiling":1000,"unit":"USD","hard_limit":true,"stretch_ceiling":null,"provisional":false}],"morphology":null,"temporal_links":[],"scenarios":[],"probe_history":[]}"#.to_string();
    let path = task2_unique_state_path(tag);
    std::fs::write(&path, &graph_json).expect("write raw graph fixture");
    (path, graph_json)
}

#[test]
fn freeform_step_stores_no_fabricated_strength_task2r2() {
    // P1-1: plain freeform prose carries NO strength band (never a
    // fabricated noticeable 3x); an explicit keyword is recorded;
    // legacy serialized strength still round-trips.
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Plan the week"}"#));
    assert_eq!(status, 200, "{body}");
    let rev = task2_json(&body)["revision"].as_u64().expect("revision");
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"answer":"the flux capacitor gleams amberly at dawn","revision":1}"#));
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    let last = ws["graph"]["probe_history"].as_array().expect("probe history").last().expect("response").clone();
    assert_eq!(last["choice"], "freeform_response", "{last}");
    assert!(last.get("strength").is_none() || last["strength"].is_null(), "freeform prose must not fabricate 3x strength: {last}");
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"answer":"I strongly feel the mornings matter most","revision":2}"#));
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    let last = ws["graph"]["probe_history"].as_array().expect("probe history").last().expect("response").clone();
    assert_eq!(last["choice"], "freeform_response", "{last}");
    assert_eq!(last["strength"], "strong10x", "explicit keyword recorded: {last}");
    assert_eq!(ws["revision"], rev + 2, "{ws}");
    // Legacy graph carrying an explicit strength field round-trips.
    let mut legacy_graph = ws["graph"].clone();
    legacy_graph["probe_history"] = serde_json::json!([{ "probe_id": "legacy", "target_node_ids": [], "choice": "prefer_a", "strength": "noticeable3x", "depends_condition": null, "spike_question": null, "bucket_allocation": null, "notes": "old" }]);
    let legacy_body = legacy_graph.to_string();
    let (status, _, body) = http(port, "POST", "/api/graph", &[], Some(legacy_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = http(port, "GET", "/api/graph", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"strength\":\"noticeable3x\""), "legacy strength preserved: {body}");
    server.shutdown();
}

#[test]
fn workspace_diagnostics_never_stale_after_edit_or_disk_reload_task2r2() {
    // P1-3: after a winning infeasible edit (or a newer disk reload),
    // GET / 409 payloads must report the CURRENT graph's verdict.
    let state_path = task2_unique_state_path("diag");
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Design a traybake dinner"}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    assert_eq!(started["diagnostics"]["feasible"], true, "{started}");
    let arch0 = started["graph"]["morphology"]["dimensions"].as_array().expect("dims").iter().find(|d| d["id"] == "archetype").expect("archetype")["options"][0].as_str().expect("arch0").to_string();
    let mut candidate = started["graph"].clone();
    candidate["morphology_commitments"]["locked"] = serde_json::json!({"archetype": arch0});
    candidate["morphology_commitments"]["nogoods"] = serde_json::json!([{ "options": [{ "dimension": "archetype", "option": arch0 }], "layer": "empirical", "reason": "preview elimination" }]);
    let post_body = serde_json::json!({"graph": candidate, "revision": 1}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(post_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["feasible"], false, "winning edit verdict: {body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["diagnostics"]["feasible"], false, "GET must not serve stale feasible:true: {ws}");
    assert_eq!(ws["session"]["diagnostics"]["feasible"], false, "cached session diagnostics refreshed: {ws}");
    // 409 payloads carry the fresh verdict too.
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"answer":"stale","revision":1}"#));
    assert_eq!(status, 409, "{body}");
    assert_eq!(task2_json(&body)["diagnostics"]["feasible"], false, "409 must not serve stale feasible:true: {body}");
    // External disk writer reloads a feasible graph at a newer
    // revision (its on-disk diagnostics cache still says false).
    let mut envelope: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&state_path).expect("state file")).expect("envelope");
    envelope["graph"]["title"] = serde_json::json!("Disk Reloaded Title");
    envelope["graph"]["morphology_commitments"]["locked"] = serde_json::json!({});
    envelope["graph"]["morphology_commitments"]["nogoods"] = serde_json::json!([]);
    envelope["revision"] = serde_json::json!(3);
    std::fs::write(&state_path, serde_json::to_string_pretty(&envelope).expect("serialize")).expect("external rewrite");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["title"], "Disk Reloaded Title", "{ws}");
    assert_eq!(ws["revision"], 3, "{ws}");
    assert_eq!(ws["diagnostics"]["feasible"], true, "reloaded graph verdict: {ws}");
    assert_eq!(ws["session"]["diagnostics"]["feasible"], true, "reload refreshed cached diagnostics: {ws}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn out_existing_raw_graph_persists_edits_and_upgrades_task2r2() {
    // P1-4: `--out <existing raw graph>` must persist graph edits to
    // that path pre-start, and upgrade it to a full session envelope
    // once a host session starts/steps.
    let (path, _graph) = task2_raw_graph_fixture("outraw");
    let path_str = path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--out", &path_str], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["has_user_session"], true, "loaded raw --out: {ws}");
    assert!(ws["session"].is_null(), "raw graph has no session yet: {ws}");
    let mut edited = ws["graph"].clone();
    edited["title"] = serde_json::json!("Raw Edited Title");
    let post_body = serde_json::json!({"graph": edited, "revision": 0}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(post_body.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["revision"], 1, "{body}");
    let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("raw out persisted")).expect("bare graph on disk");
    assert_eq!(on_disk["title"], "Raw Edited Title", "graph edit persisted pre-start: {on_disk}");
    assert!(on_disk.get("turn_history").is_none(), "still a bare graph pre-start: {on_disk}");
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Upgrade me to a session"}"#));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["revision"], 2, "{body}");
    let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("envelope persisted")).expect("envelope on disk");
    assert!(on_disk.get("turn_history").is_some() && on_disk.get("pending_probe").is_some(), "upgraded to full session envelope: {on_disk}");
    assert_eq!(on_disk["goal"], "Upgrade me to a session", "{on_disk}");
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"answer":"step lands in the same file","revision":2}"#));
    assert_eq!(status, 200, "{body}");
    let on_disk = std::fs::read_to_string(&path).expect("state after step");
    assert!(on_disk.contains("step lands in the same file"), "step persisted to --out: {on_disk}");
    server.shutdown();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn finalize_save_note_without_session_records_note_task2r2() {
    // P2-1: save_note on a session-less (empty) server initializes a
    // minimal session, records the note into graph+session, persists
    // it, and reports note_saved: true.
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(task2_json(&body)["session"].is_null(), "no session before finalize");
    let (status, _, body) = http(port, "POST", "/api/session/finalize", &[], Some(br#"{"format":"shortlist","save_note":"ORPHAN NOTE 777","revision":0}"#));
    assert_eq!(status, 200, "{body}");
    let finished = task2_json(&body);
    assert_eq!(finished["note_saved"], true, "{finished}");
    assert_eq!(finished["revision"], 1, "{finished}");
    assert!(finished["markdown"].as_str().expect("markdown").contains("ORPHAN NOTE 777"), "{finished}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["has_user_session"], true, "{ws}");
    assert!(!ws["session"].is_null(), "minimal session now live: {ws}");
    assert_eq!(ws["turn_history"].as_array().expect("turns").last().expect("note turn")["user_answer"], "ORPHAN NOTE 777", "{ws}");
    let last_probe = ws["graph"]["probe_history"].as_array().expect("probe history").last().expect("host note probe").clone();
    assert_eq!(last_probe["notes"], "ORPHAN NOTE 777", "note recorded in graph: {last_probe}");
    server.shutdown();
}

#[test]
fn raw_graph_failed_step_leaves_session_none_task2r2() {
    // P2-2: a synthesized candidate for a raw-graph server is stored
    // into shared.session ONLY after the LLM step succeeds.
    let (path, _graph) = task2_raw_graph_fixture("rawstep");
    let path_str = path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", &path_str, "--port", "0", "--provider", "mock"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    assert!(task2_json(&body)["session"].is_null(), "raw graph: no session");
    let closed = task2_closed_port();
    let fail_body = serde_json::json!({"answer": "must not stick", "provider": "openai-compat", "base_url": format!("http://127.0.0.1:{closed}/v1"), "model": "stub-model"}).to_string();
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(fail_body.as_bytes()));
    assert_eq!(status, 502, "{body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert!(ws["session"].is_null(), "failed step must leave shared.session untouched (None): {ws}");
    assert!(!body.contains("must not stick"), "{body}");
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"answer":"Alpha"}"#));
    assert_eq!(status, 200, "{body}");
    let (_status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    let ws = task2_json(&body);
    assert!(!ws["session"].is_null(), "successful step stores the synthesized session: {ws}");
    assert_eq!(ws["turn_history"].as_array().expect("turns").len(), 1, "{ws}");
    server.shutdown();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn slow_start_does_not_overwrite_winning_note_task2r2() {
    // P1-2: a start whose Turn-0 LLM call is still in flight must 409
    // (fresh workspace) when a note was saved meanwhile — never
    // overwrite the newer state. The stub provider is gated: its
    // first response is held until the test releases it.
    use std::sync::{Condvar, Mutex};
    let released = std::sync::Arc::new((Mutex::new(false), Condvar::new()));
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("stub bind");
    let stub_port = listener.local_addr().expect("stub addr").port();
    {
        let released = std::sync::Arc::clone(&released);
        let seen = std::sync::Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let released = std::sync::Arc::clone(&released);
                let seen = std::sync::Arc::clone(&seen);
                std::thread::spawn(move || {
                    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
                    // Read one full HTTP request (headers + Content-Length body).
                    let mut raw: Vec<u8> = Vec::new();
                    let mut buf = [0u8; 4096];
                    let complete = loop {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break false,
                            Ok(n) => {
                                raw.extend_from_slice(&buf[..n]);
                                if let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                                    let len: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                                    if raw.len() >= head_end + 4 + len { break true; }
                                }
                            }
                        }
                    };
                    if !complete { return; }
                    seen.store(true, std::sync::atomic::Ordering::SeqCst);
                    {
                        let (lock, cv) = &*released;
                        let mut flag = lock.lock().expect("gate lock");
                        while !*flag {
                            let (g, _) = cv.wait_timeout(flag, Duration::from_secs(15)).expect("gate wait");
                            flag = g;
                            if !*flag { break; }
                        }
                    }
                    let content = "ARCHETYPE: Stub Alpha :: gated stub works :: balanced\nARCHETYPE: Stub Beta :: gated stub other :: risky\nVETO: Stub must not fail\nASK: Which stub?";
                    let resp_body = serde_json::json!({"choices": [{"message": {"role": "assistant", "content": content}}]}).to_string();
                    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}", resp_body.len()).as_bytes());
                    let _ = stream.flush();
                });
            }
        });
    }
    let state_path = task2_unique_state_path("slowstart");
    let state_str = state_path.to_string_lossy().into_owned();
    let base_url = format!("http://127.0.0.1:{stub_port}/v1");
    let mut server = Server::spawn(
        &["serve", "--port", "0", "--empty", "--out", &state_str, "--provider", "openai-compat", "--base-url", &base_url, "--model", "stub-model"],
        &[("PROSPECTOR_POINTWISE", "0")],
    );
    let port = server.port;
    let start_result = std::thread::scope(|scope| {
        let handle = scope.spawn(|| http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Slow stub goal","revision":0}"#)));
        // Wait until the gated provider call is actually in flight.
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while !seen.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "stub never saw the start request");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Winning writer: save a note while start is in flight.
        let (status, _, body) = http(port, "POST", "/api/session/finalize", &[], Some(br#"{"format":"decision","save_note":"WINNING NOTE","revision":0}"#));
        assert_eq!(status, 200, "{body}");
        assert_eq!(task2_json(&body)["note_saved"], true, "{body}");
        {
            let (lock, cv) = &*released;
            *lock.lock().expect("gate lock") = true;
            cv.notify_all();
        }
        handle.join().expect("start thread")
    });
    let (status, _, body) = start_result;
    assert_eq!(status, 409, "slow start must conflict, not overwrite: {body}");
    let conflict = task2_json(&body);
    assert_eq!(conflict["revision"], 1, "{conflict}");
    assert!(body.contains("WINNING NOTE"), "409 carries the newer workspace: {body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["revision"], 1, "{ws}");
    assert_eq!(ws["turn_history"].as_array().expect("turns").last().expect("note turn")["user_answer"], "WINNING NOTE", "{ws}");
    assert!(ws["pending_probes"].as_array().expect("probes").is_empty(), "start must not have installed its session: {ws}");
    server.shutdown();
    let on_disk = std::fs::read_to_string(&state_path).expect("state file");
    assert!(on_disk.contains("WINNING NOTE"), "{on_disk}");
    assert!(!on_disk.contains("Slow stub goal"), "losing start must not overwrite disk: {on_disk}");
    let _ = std::fs::remove_file(&state_path);
}

#[test]
fn raw_out_guest_proposal_accept_does_not_deadlock_task2r3() {
    // P1-A (Round 3): serving a RAW graph with `--out` (file-backed,
    // session == None) and accepting a guest proposal must not
    // re-lock the session mutex it already holds — tight 5s client
    // timeouts turn any deadlock into a fast, loud failure instead
    // of a hung suite, and the follow-up GET proves the server (and
    // its mutation lock) is still alive.
    let (raw_path, _graph) = task2_raw_graph_fixture("deadlock");
    let raw_str = raw_path.to_string_lossy().into_owned();
    let out_path = task2_unique_state_path("deadlock-out");
    let out_str = out_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", &raw_str, "--port", "0", "--provider", "mock", "--out", &out_str], &[]);
    let port = server.port;
    let (status, _, body) = http_with_timeout(port, "GET", "/api/workspace", &[], None, 5);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert!(ws["session"].is_null(), "raw graph boot: no session: {ws}");
    assert_eq!(ws["has_user_session"], true, "{ws}");
    // Queue a decision-targeted guest proposal, then accept as host.
    let (status, _, body) = http_with_timeout(port, "POST", "/api/guest-proposals", &[], Some(br#"{"decision_id":"d1","choice":"Alpha","answer":"Alpha"}"#), 5);
    assert_eq!(status, 201, "{body}");
    let proposal_id = task2_json(&body)["proposal"]["id"].as_str().expect("proposal id").to_string();
    let accept_path = format!("/api/guest-proposals/{proposal_id}/accept");
    let (status, _, body) = http_with_timeout(port, "POST", &accept_path, &[], Some(b"{}"), 5);
    assert_eq!(status, 200, "accept must not deadlock on the session re-lock: {body}");
    // The server (and its mutation lock) must still answer promptly.
    let (status, _, body) = http_with_timeout(port, "GET", "/api/workspace", &[], None, 5);
    assert_eq!(status, 200, "workspace GET after accept must return 200 within timeout: {body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["modules"][0]["decisions"][0]["selected"], "Alpha", "accepted proposal applied: {ws}");
    assert_eq!(ws["guest_proposals"].as_array().expect("proposals").iter().filter(|p| p["status"] == "accepted").count(), 1, "{ws}");
    // --out received the persisted bare graph (no session envelope yet).
    let on_disk = std::fs::read_to_string(&out_path).expect("--out persisted on accept");
    assert!(on_disk.contains("\"selected\": \"Alpha\""), "accepted selection persisted to --out: {on_disk}");
    server.shutdown();
    let _ = std::fs::remove_file(&raw_path);
    let _ = std::fs::remove_file(&out_path);
}

#[test]
fn messy_board_workspace_then_step_bootstraps_preserving_board_task5() {
    // Task 5 (2a): a messy-list / blank board saved with
    // `reset_session: true` promotes seamlessly into a live
    // conversation: the following step bootstraps from the posted
    // board (no 409 "no active session") and preserves the user's
    // stickies at their exact coordinates.
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let mut graph = task2_json(&body)["graph"].clone();
    graph["title"] = serde_json::json!("Messy board task5");
    graph["vision_statement"] = serde_json::json!("Messy planning list");
    graph["board_nodes"] = serde_json::json!([
        {"id": "messy-alpha", "kind": "idea", "state": "open", "text": "Alpha riverside workshop", "detail": "", "x": 111, "y": 222},
        {"id": "messy-beta", "kind": "idea", "state": "lead", "text": "Beta studio build", "detail": "", "x": 444, "y": 222},
        {"id": "messy-check", "kind": "check", "state": "open", "text": "Verify river access", "detail": "", "x": 777, "y": 222},
    ]);
    // A fresh Studio board (`emptyGraph`) is not yet board-synced.
    graph["board_initialized"] = serde_json::json!(false);
    graph["board_edges"] = serde_json::json!([{"a": "messy-alpha", "b": "messy-check", "kind": "link"}]);
    graph["board_messages"] = serde_json::json!([{"by": "me", "body": "Messy list"}]);
    let payload = serde_json::json!({"graph": graph, "revision": 0, "reset_session": true}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "messy board save: {body}");
    assert_eq!(task2_json(&body)["revision"], 1, "{body}");
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"answer":"I prefer the riverside workshop","revision":1}"#));
    assert_eq!(status, 200, "board-first step must not 409: {body}");
    let stepped = task2_json(&body);
    assert!(!stepped["session"].is_null(), "step bootstraps a live session: {stepped}");
    assert_eq!(stepped["has_user_session"], true, "{stepped}");
    assert_eq!(stepped["turn_history"].as_array().expect("turns").len(), 1, "{stepped}");
    assert!(body.contains("Messy list"), "board messages preserved through the step: {body}");
    let nodes = stepped["graph"]["board_nodes"].as_array().expect("board nodes").clone();
    // Shut the server down BEFORE asserting on collected values: a
    // panicking assert would otherwise orphan the child holding
    // cargo's pipe open.
    server.shutdown();
    for (id, text, x, y) in [
        ("messy-alpha", "Alpha riverside workshop", 111.0f64, 222.0f64),
        ("messy-beta", "Beta studio build", 444.0, 222.0),
        ("messy-check", "Verify river access", 777.0, 222.0),
    ] {
        let node = nodes.iter().find(|n| n["id"] == id).unwrap_or_else(|| panic!("sticky {id} lost in step: {stepped}"));
        assert_eq!(node["text"], text, "{node}");
        assert_eq!(node["x"].as_f64(), Some(x), "coordinates must survive the step: {node}");
        assert_eq!(node["y"].as_f64(), Some(y), "coordinates must survive the step: {node}");
    }
}

#[test]
fn challenge_step_after_stopped_returns_probe_without_fake_turn_task5() {
    // Task 5 (2b): `Challenge me` / `Ask about this` after the
    // elicitation previously stopped still returns a real,
    // focus-targeted challenge probe — without recording a fake
    // user turn for the click itself.
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Plan a riverside workshop"}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    assert_eq!(started["revision"], 1, "{started}");
    // Force the stopped state (as EIG convergence would leave it).
    let mut stopped_session = started["session"].clone();
    stopped_session["stopped"] = serde_json::json!(true);
    stopped_session["pending_probe"] = serde_json::Value::Null;
    stopped_session["pending_probe_bundle"] = serde_json::json!([]);
    stopped_session["stop_reason"] = serde_json::json!("settled for now");
    let payload = serde_json::json!({"graph": started["graph"], "revision": 1, "session": stopped_session}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["revision"], 2, "{body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let turns_before = task2_json(&body)["turn_history"].as_array().expect("turns").len();
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(br#"{"challenge":true,"focus":["Alpha riverside workshop"],"revision":2}"#));
    assert_eq!(status, 200, "challenge after stopped must step, not stall: {body}");
    let challenged = task2_json(&body);
    assert_eq!(challenged["session"]["stopped"], false, "challenge un-stops the session: {challenged}");
    let pending = challenged["pending_probes"].as_array().expect("pending probes");
    assert!(!pending.is_empty(), "challenge returns a probe: {challenged}");
    let first = &pending[0];
    let probe_text = format!("{}{}", first["question"].as_str().unwrap_or(""), first["natural_question"].as_str().unwrap_or(""));
    assert!(probe_text.contains("Alpha riverside workshop"), "challenge probe targets the focus: {first}");
    assert_eq!(challenged["turn_history"].as_array().expect("turns").len(), turns_before, "challenge clicks record no fake turn: {challenged}");
    // A real reply to the challenge probe lands normally afterwards.
    let rev = challenged["revision"].as_u64().expect("revision");
    let answer_body = serde_json::json!({"answer": "A riverside venue would change my mind", "revision": rev}).to_string();
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(answer_body.as_bytes()));
    assert_eq!(status, 200, "reply after challenge: {body}");
    let final_turns = task2_json(&body)["turn_history"].as_array().expect("turns").len();
    server.shutdown();
    assert_eq!(final_turns, turns_before + 1);
}

#[test]
fn accepted_freeform_guest_proposal_lands_on_board_task5() {
    // Task 5 (4): a free-form Studio guest suggestion accepted by
    // the host appears as a sticky on the host board.
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/guest-proposals", &[], Some(br#"{"answer":"Riverside backup venue suggestion"}"#));
    assert_eq!(status, 201, "{body}");
    let proposal_id = task2_json(&body)["proposal"]["id"].as_str().expect("proposal id").to_string();
    let accept_path = format!("/api/guest-proposals/{proposal_id}/accept");
    let (status, _, body) = http(port, "POST", &accept_path, &[], Some(b"{}"));
    assert_eq!(status, 200, "accept: {body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    let texts: Vec<String> = ws["graph"]["board_nodes"].as_array().expect("board nodes").iter().filter_map(|n| n["text"].as_str().map(str::to_string)).collect();
    server.shutdown();
    assert!(texts.iter().any(|t| t == "Riverside backup venue suggestion"), "accepted guest suggestion on the board: {texts:?}");
}

#[test]
fn guest_decisions_are_revision_guarded_bump_and_record_events_gate5() {
    // Gate 5 #1/#12: a decision carrying a stale `revision` 409s with the
    // winning workspace (graph + revision together); accept AND reject
    // each advance the revision once, append a persisted transcript event
    // and return the full workspace payload. Gate 5 #11: a started
    // session persists its displayed transcript (goal + ONE prompt).
    let out_path = task2_unique_state_path("gate5-decisions");
    let out_str = out_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &out_str], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Choose a workshop venue"}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    let bm = started["graph"]["board_messages"].as_array().expect("start transcript persisted").clone();
    assert_eq!(bm.len(), 2, "goal + exactly one prompt: {bm:?}");
    assert_eq!(bm[0]["by"], "me");
    assert_eq!(bm[1]["by"], "guide");
    let rev0 = started["revision"].as_u64().expect("revision");
    let mut ids = Vec::new();
    for answer in ["Garden terrace as a backup", "Bring extra lanterns"] {
        let body = format!(r#"{{"answer":"{answer}"}}"#);
        let (status, _, resp) = http(port, "POST", "/api/guest-proposals", &[], Some(body.as_bytes()));
        assert_eq!(status, 201, "{resp}");
        ids.push(task2_json(&resp)["proposal"]["id"].as_str().expect("id").to_string());
    }
    // Stale decision: 409 with the current workspace, nothing decided.
    let stale = format!(r#"{{"revision":{}}}"#, rev0 + 7);
    let (status, _, body) = http(port, "POST", &format!("/api/guest-proposals/{}/reject", ids[1]), &[], Some(stale.as_bytes()));
    assert_eq!(status, 409, "{body}");
    let conflict = task2_json(&body);
    assert_eq!(conflict["revision"].as_u64(), Some(rev0), "{conflict}");
    assert!(conflict["graph"].is_object(), "conflict carries the winning graph: {conflict}");
    assert!(conflict["guest_proposals"].as_array().expect("queue").iter().all(|p| p["status"] == "pending"), "{conflict}");
    // Accept at the current revision.
    let cur = format!(r#"{{"revision":{rev0}}}"#);
    let (status, _, body) = http(port, "POST", &format!("/api/guest-proposals/{}/accept", ids[0]), &[], Some(cur.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let accepted = task2_json(&body);
    assert_eq!(accepted["revision"].as_u64(), Some(rev0 + 1), "{accepted}");
    assert!(accepted["diagnostics"].is_object() && accepted["guest_proposals"].is_array(), "full workspace payload: {accepted}");
    let cards = accepted["graph"]["board_nodes"].as_array().expect("nodes").len();
    // Reject (empty body stays compatible) still bumps once, adds no card.
    let (status, _, body) = http(port, "POST", &format!("/api/guest-proposals/{}/reject", ids[1]), &[], Some(b"{}"));
    assert_eq!(status, 200, "{body}");
    let rejected = task2_json(&body);
    assert_eq!(rejected["revision"].as_u64(), Some(rev0 + 2), "reject advances the revision: {rejected}");
    assert_eq!(rejected["graph"]["board_nodes"].as_array().expect("nodes").len(), cards, "reject adds no card");
    // Both decision events survive a reload from disk.
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    let events: Vec<String> = ws["graph"]["board_messages"].as_array().expect("messages").iter().filter(|m| m["by"] == "event").map(|m| m["body"].as_str().unwrap_or("").to_string()).collect();
    assert!(events.iter().any(|e| e.starts_with("Added guest suggestion")), "{events:?}");
    assert!(events.iter().any(|e| e.starts_with("Dismissed guest suggestion")), "{events:?}");
    let disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&out_path).expect("state file")).expect("json");
    assert_eq!(disk["revision"].as_u64(), Some(rev0 + 2), "disk revision matches");
    server.shutdown();
    let _ = std::fs::remove_file(&out_path);
}

fn boards_dir_of(state_path: &std::path::Path) -> std::path::PathBuf {
    let stem = state_path.file_stem().and_then(|s| s.to_str()).unwrap_or("state");
    state_path.parent().unwrap_or(std::path::Path::new("")).join(format!("{stem}.boards"))
}

fn get_boards(port: u16) -> serde_json::Value {
    let (status, _, body) = http(port, "GET", "/api/boards", &[], None);
    assert_eq!(status, 200, "{body}");
    task2_json(&body)
}

fn board_entry<'a>(boards: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    boards["boards"]
        .as_array()
        .expect("boards array")
        .iter()
        .find(|b| b["id"] == id)
        .unwrap_or_else(|| panic!("board {id} missing from list: {boards}"))
}

#[test]
fn boards_archive_on_reset_list_open_save_as_new_and_restart_task6() {
    // Task 6 #1/#3: starting/resetting to a new board archives the
    // previous board (graph + turns) to `<stem>.boards/<id>.json`;
    // GET /api/boards lists it with its turn count; POST
    // /api/boards/open swaps it back in (archiving the board it
    // replaces) under a monotonic revision, 409s on a stale revision
    // without swapping, and everything survives a server restart.
    // A stale Save-as-new (save_as_new_board) succeeds by archiving
    // the newer live board instead of 409ing forever.
    let state_path = task2_unique_state_path("task6-boards");
    let boards_dir = boards_dir_of(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;

    // Board A: start + two turns.
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Start a neighborhood seed library","revision":0}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    let board_a = started["graph"]["id"].as_str().expect("board A id").to_string();
    let mut rev = started["revision"].as_u64().expect("revision");
    for answer in ["Run a trial for one month", "Ask the librarian to keep a daily count"] {
        let payload = serde_json::json!({"answer": answer, "revision": rev}).to_string();
        let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(payload.as_bytes()));
        assert_eq!(status, 200, "{body}");
        rev = task2_json(&body)["revision"].as_u64().expect("revision");
    }
    let listed = get_boards(port);
    assert_eq!(listed["boards"].as_array().map(|a| a.len()), Some(1), "{listed}");
    let entry = board_entry(&listed, &board_a);
    assert_eq!(entry["turns"], 3, "init turn + two steps: {listed}");
    assert_eq!(entry["current"], true, "{listed}");
    assert!(entry["title"].as_str().is_some_and(|t| !t.is_empty()), "{listed}");
    assert!(entry["updated"].as_u64().is_some_and(|u| u > 0), "{listed}");

    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let mut graph_b = task2_json(&body)["graph"].clone();
    graph_b["id"] = serde_json::json!("board-b-task6");
    graph_b["title"] = serde_json::json!("Tool lending board");
    graph_b["vision_statement"] = serde_json::json!("Tool lending board");
    graph_b["board_nodes"] = serde_json::json!([]);
    graph_b["board_messages"] = serde_json::json!([{"by": "me", "body": "How can we lend garden tools?"}]);
    let payload = serde_json::json!({"graph": graph_b, "revision": rev, "reset_session": true}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    rev = task2_json(&body)["revision"].as_u64().expect("revision");

    // Archive-on-reset: board A's full session is on disk, turns intact.
    let archived_files: Vec<std::path::PathBuf> = std::fs::read_dir(&boards_dir)
        .expect("boards dir created")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    assert_eq!(archived_files.len(), 1, "{archived_files:?}");
    let archived_text = std::fs::read_to_string(&archived_files[0]).expect("archive readable");
    assert!(archived_text.contains("Ask the librarian to keep a daily count"), "archived turns lost: {archived_text}");
    assert!(archived_text.contains(&board_a), "archive keyed by board id: {archived_text}");

    let listed = get_boards(port);
    assert_eq!(listed["boards"].as_array().map(|a| a.len()), Some(2), "{listed}");
    assert_eq!(board_entry(&listed, &board_a)["turns"], 3, "{listed}");
    assert_eq!(board_entry(&listed, &board_a)["current"], false, "{listed}");
    assert_eq!(board_entry(&listed, "board-b-task6")["current"], true, "{listed}");

    // Stale open: 409, live board untouched.
    let payload = serde_json::json!({"id": board_a, "revision": rev - 1}).to_string();
    let (status, _, body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
    assert_eq!(status, 409, "{body}");
    assert_eq!(task2_json(&body)["revision"].as_u64(), Some(rev), "{body}");
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(task2_json(&body)["graph"]["id"], "board-b-task6", "stale open must not swap: {body}");

    // Unknown board: clean 404.
    let payload = serde_json::json!({"id": "no-such-board", "revision": rev}).to_string();
    let (status, _, body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
    assert_eq!(status, 404, "{body}");

    // Open A at the live revision: A (with both turns) is live again.
    let payload = serde_json::json!({"id": board_a, "revision": rev}).to_string();
    let (status, _, body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let opened = task2_json(&body);
    assert_eq!(opened["graph"]["id"], board_a, "{opened}");
    assert_eq!(opened["turn_history"].as_array().map(|a| a.len()), Some(3), "{opened}");
    rev = opened["revision"].as_u64().expect("revision");
    assert!(rev > 0);

    // Edit the reopened board: a third turn lands.
    let payload = serde_json::json!({"answer": "Only stock donated seeds", "revision": rev}).to_string();
    let (status, _, body) = http(port, "POST", "/api/session/step", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    rev = task2_json(&body)["revision"].as_u64().expect("revision");

    // Save-as-new from a stale revision: the draft becomes a new
    // board and board A (now 3 turns) is archived, not destroyed.
    let mut graph_c = opened["graph"].clone();
    graph_c["id"] = serde_json::json!("board-c-task6");
    graph_c["title"] = serde_json::json!("Garden tool draft");
    graph_c["vision_statement"] = serde_json::json!("Garden tool draft");
    let payload = serde_json::json!({"graph": graph_c, "revision": 1, "reset_session": true, "save_as_new_board": true}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "stale save-as-new must succeed: {body}");
    let saved_c = task2_json(&body);
    assert_eq!(saved_c["graph"]["id"], "board-c-task6", "{saved_c}");
    assert!(saved_c["revision"].as_u64().expect("revision") > rev, "save-as-new revision must advance: {saved_c}");
    let listed = get_boards(port);
    assert_eq!(board_entry(&listed, &board_a)["turns"], 4, "A preserved with its new turn: {listed}");
    assert_eq!(board_entry(&listed, "board-b-task6")["turns"], 0, "{listed}");
    assert_eq!(board_entry(&listed, "board-c-task6")["current"], true, "{listed}");

    // Save-as-new reusing the live board id mints a fresh id instead
    // of clobbering the live board's archive identity.
    let mut graph_d = saved_c["graph"].clone();
    graph_d["title"] = serde_json::json!("Garden tool draft copy");
    let payload = serde_json::json!({"graph": graph_d, "revision": 1, "reset_session": true, "save_as_new_board": true}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let saved_d = task2_json(&body);
    let board_d = saved_d["graph"]["id"].as_str().expect("minted id").to_string();
    assert_ne!(board_d, "board-c-task6", "{saved_d}");
    assert!(saved_d["revision"].as_u64().expect("revision") > rev, "{saved_d}");
    server.shutdown();

    // Restart persistence: the slot and every archived board survive.
    let mut server = Server::spawn(&["serve", &state_str, "--port", "0", "--provider", "mock"], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "GET", "/api/workspace", &[], None);
    assert_eq!(status, 200, "{body}");
    let ws = task2_json(&body);
    assert_eq!(ws["graph"]["id"], board_d, "restart loads the last live board: {ws}");
    rev = ws["revision"].as_u64().expect("revision");
    let listed = get_boards(port);
    for id in [&board_a, "board-b-task6", "board-c-task6", &board_d] {
        assert!(listed["boards"].as_array().is_some_and(|a| a.iter().any(|b| b["id"] == *id)), "{id} missing after restart: {listed}");
    }
    assert_eq!(board_entry(&listed, &board_a)["turns"], 4, "{listed}");
    // And board A still opens after the restart with all 3 turns.
    let payload = serde_json::json!({"id": board_a, "revision": rev}).to_string();
    let (status, _, body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let opened = task2_json(&body);
    assert_eq!(opened["turn_history"].as_array().map(|a| a.len()), Some(4), "{opened}");
    server.shutdown();
    let _ = std::fs::remove_file(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
}

fn task6_add_marker(graph: &mut serde_json::Value, node_id: &str, marker: &str) {
    let nodes = graph["board_nodes"].as_array_mut().expect("board nodes array");
    nodes.push(serde_json::json!({
        "id": node_id, "kind": "idea", "state": "open",
        "text": marker, "detail": "", "x": 0, "y": 0,
    }));
}

fn task6_archive_texts(state_path: &std::path::Path, boards_dir: &std::path::Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(state_path) {
        out.push(("state".to_string(), text));
    }
    if let Ok(read) = std::fs::read_dir(boards_dir) {
        for entry in read.flatten() {
            let path = entry.path();
            if let Ok(text) = std::fs::read_to_string(&path) {
                out.push((path.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string(), text));
            }
        }
    }
    out
}

#[test]
fn three_same_domain_single_line_starts_survive_restart_task6_n1() {
    // P0 regression: three ordinary single-line starts in the same
    // domain must mint three distinct durable board ids (never the
    // shared core session id), and every board + its marker must
    // survive across the live file, the archives and a restart.
    let state_path = task2_unique_state_path("task6-n1");
    let boards_dir = boards_dir_of(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;
    let mut ids: Vec<String> = Vec::new();
    let mut rev: u64 = 0;
    let mut statuses: Vec<u16> = Vec::new();
    for (i, goal) in ["Plan orchard planting", "Plan garden fencing", "Plan kitchen shelves"].iter().enumerate() {
        let payload = serde_json::json!({"goal": goal, "revision": rev}).to_string();
        let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(payload.as_bytes()));
        statuses.push(status);
        let started = task2_json(&body);
        let mut graph = started["graph"].clone();
        ids.push(graph["id"].as_str().expect("board id").to_string());
        rev = started["revision"].as_u64().expect("revision");
        task6_add_marker(&mut graph, &format!("marker-{i}"), &format!("UNIQUE {i} marker"));
        let payload = serde_json::json!({"graph": graph, "revision": rev}).to_string();
        let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
        statuses.push(status);
        rev = task2_json(&body)["revision"].as_u64().expect("revision");
    }
    server.shutdown();
    assert_eq!(statuses, vec![200; 6], "starts and marker saves: {statuses:?}");
    assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 3, "board ids must be distinct: {ids:?}");
    assert!(ids.iter().all(|id| id != "session-general"), "core session id reused as board key: {ids:?}");
    let texts = task6_archive_texts(&state_path, &boards_dir);
    for i in 0..3 {
        assert!(texts.iter().any(|(_, t)| t.contains(&format!("UNIQUE {i} marker"))), "UNIQUE {i} marker lost: {texts:?}");
    }

    // Restart: all three boards listed, each opens with its marker.
    let mut server = Server::spawn(&["serve", &state_str, "--port", "0", "--provider", "mock"], &[]);
    let port = server.port;
    let listed = get_boards(port);
    let mut rev = listed["revision"].as_u64().expect("revision");
    let mut opened_markers: Vec<bool> = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let payload = serde_json::json!({"id": id, "revision": rev}).to_string();
        let (status, _, body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
        assert_eq!(status, 200, "reopen {id}: {body}");
        let opened = task2_json(&body);
        rev = opened["revision"].as_u64().expect("revision");
        let nodes_text = opened["graph"]["board_nodes"].to_string();
        opened_markers.push(nodes_text.contains(&format!("UNIQUE {i} marker")));
    }
    let listed_after = get_boards(port);
    server.shutdown();
    assert_eq!(listed["boards"].as_array().map(|a| a.len()), Some(3), "three boards after restart: {listed}");
    assert_eq!(opened_markers, vec![true; 3], "every marker survives reopen");
    assert_eq!(listed_after["boards"].as_array().map(|a| a.len()), Some(3), "{listed_after}");
    let _ = std::fs::remove_file(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
}

#[test]
fn ordinary_save_other_board_rejected_and_import_collision_mints_task6_n2_n3() {
    // N2: an ordinary workspace save for a different board id than
    // the live board 409s and overwrites nothing. N3: importing a
    // board whose id is owned by a different archived board mints a
    // fresh id (the archived edit survives); only an explicit
    // replace_board write may reuse the archived board's id.
    let state_path = task2_unique_state_path("task6-n2n3");
    let boards_dir = boards_dir_of(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;

    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Alpha board goal","revision":0}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    let board_a = started["graph"]["id"].as_str().unwrap().to_string();
    let graph_a0 = started["graph"].clone();
    let mut rev = started["revision"].as_u64().unwrap();
    let mut graph_a = graph_a0.clone();
    task6_add_marker(&mut graph_a, "alpha-edit", "ALPHA-EDIT marker");
    let payload = serde_json::json!({"graph": graph_a, "revision": rev}).to_string();
    let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    rev = task2_json(&body)["revision"].as_u64().unwrap();

    let payload = serde_json::json!({"goal": "Bravo board goal", "revision": rev}).to_string();
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(payload.as_bytes()));
    assert_eq!(status, 200, "{body}");
    let started_b = task2_json(&body);
    let board_b = started_b["graph"]["id"].as_str().unwrap().to_string();
    rev = started_b["revision"].as_u64().unwrap();
    assert_ne!(board_a, board_b);

    // N2: ordinary Keep save carrying board A's graph while B is live.
    let mut evil = graph_a.clone();
    task6_add_marker(&mut evil, "evil", "EVIL-OVERWRITE marker");
    let payload = serde_json::json!({"graph": evil, "revision": rev}).to_string();
    let (status, _, conflict_body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    let (live_status, _, live_body) = http(port, "GET", "/api/workspace", &[], None);
    let listed = get_boards(port);

    // N3: re-import the pre-edit copy of A while B is live.
    let payload = serde_json::json!({"graph": graph_a0, "revision": rev, "reset_session": true}).to_string();
    let (import_status, _, import_body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    let imported = task2_json(&import_body);
    let minted_id = imported["graph"]["id"].as_str().unwrap_or("").to_string();
    rev = imported["revision"].as_u64().unwrap_or(rev);

    // The archived edited A still opens with its edit intact.
    let payload = serde_json::json!({"id": board_a, "revision": rev}).to_string();
    let (open_status, _, open_body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
    let opened = task2_json(&open_body);
    rev = opened["revision"].as_u64().unwrap_or(rev);
    let opened_nodes = opened["graph"]["board_nodes"].to_string();

    // Explicit replacement may reuse A's id over the archived board.
    let payload = serde_json::json!({"id": board_b, "revision": rev}).to_string();
    let (_s, _, body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
    rev = task2_json(&body)["revision"].as_u64().unwrap_or(rev);
    let payload = serde_json::json!({"graph": graph_a0, "revision": rev, "reset_session": true, "replace_board": true}).to_string();
    let (replace_status, _, replace_body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
    let replaced_id = task2_json(&replace_body)["graph"]["id"].as_str().unwrap_or("").to_string();
    server.shutdown();

    assert_eq!(status, 409, "ordinary other-board save must conflict: {conflict_body}");
    assert!(conflict_body.contains("different board"), "{conflict_body}");
    assert_eq!(live_status, 200);
    assert!(live_body.contains(&board_b), "live board changed by rejected save: {live_body}");
    assert!(!live_body.contains("EVIL-OVERWRITE"), "{live_body}");
    assert_eq!(listed["boards"].as_array().map(|a| a.len()), Some(2), "{listed}");
    assert_eq!(import_status, 200, "{import_body}");
    assert_ne!(minted_id, board_a, "import on collision must mint a fresh id: {import_body}");
    assert_eq!(open_status, 200, "{open_body}");
    assert!(opened_nodes.contains("ALPHA-EDIT marker"), "archived edit overwritten by import: {opened_nodes}");
    assert!(!opened_nodes.contains("EVIL-OVERWRITE"), "{opened_nodes}");
    assert_eq!(replace_status, 200, "{replace_body}");
    assert_eq!(replaced_id, board_a, "explicit replacement keeps the board id: {replace_body}");
    let texts = task6_archive_texts(&state_path, &boards_dir);
    assert!(texts.iter().all(|(_, t)| !t.contains("EVIL-OVERWRITE")), "rejected save reached disk: {texts:?}");
    let _ = std::fs::remove_file(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
}

#[test]
fn case_distinct_boards_survive_task6_n3() {
    // N3: `MapWest` and `mapwest` are distinct boards; their
    // archives must not overwrite each other on a case-insensitive
    // filesystem (hashed lowercase filenames).
    let state_path = task2_unique_state_path("task6-case");
    let boards_dir = boards_dir_of(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
    let state_str = state_path.to_string_lossy().into_owned();
    let mut server = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let port = server.port;
    let (status, _, body) = http(port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Case board base","revision":0}"#));
    assert_eq!(status, 200, "{body}");
    let template = task2_json(&body)["graph"].clone();
    let mut rev = task2_json(&body)["revision"].as_u64().unwrap();
    let post_named = |port: u16, id: &str, title: &str, marker: &str, rev: &mut u64| {
        let mut graph = template.clone();
        graph["id"] = serde_json::json!(id);
        graph["title"] = serde_json::json!(title);
        graph["vision_statement"] = serde_json::json!(title);
        graph["board_nodes"] = serde_json::json!([]);
        graph["board_messages"] = serde_json::json!([{"by": "me", "body": title}]);
        task6_add_marker(&mut graph, &format!("marker-{id}"), marker);
        let payload = serde_json::json!({"graph": graph, "revision": *rev, "reset_session": true}).to_string();
        let (status, _, body) = http(port, "POST", "/api/workspace", &[], Some(payload.as_bytes()));
        assert_eq!(status, 200, "post {id}: {body}");
        *rev = task2_json(&body)["revision"].as_u64().unwrap();
    };
    post_named(port, "MapWest", "Map West Upper", "WEST-UPPER-MARKER", &mut rev);
    post_named(port, "mapwest", "Map West Lower", "west-lower-marker", &mut rev);
    post_named(port, "case-third", "Third Board", "THIRD-MARKER", &mut rev);
    let listed = get_boards(port);
    let mut opened: Vec<String> = Vec::new();
    for id in ["MapWest", "mapwest"] {
        let payload = serde_json::json!({"id": id, "revision": rev}).to_string();
        let (status, _, body) = http(port, "POST", "/api/boards/open", &[], Some(payload.as_bytes()));
        assert_eq!(status, 200, "open {id}: {body}");
        rev = task2_json(&body)["revision"].as_u64().unwrap();
        opened.push(task2_json(&body)["graph"]["board_nodes"].to_string());
    }
    server.shutdown();
    let ids: Vec<&str> = listed["boards"].as_array().expect("boards").iter().filter_map(|b| b["id"].as_str()).collect();
    assert!(ids.contains(&"MapWest") && ids.contains(&"mapwest"), "case-distinct boards listed: {listed}");
    assert!(opened[0].contains("WEST-UPPER-MARKER") && !opened[0].contains("west-lower-marker"), "MapWest content: {}", opened[0]);
    assert!(opened[1].contains("west-lower-marker") && !opened[1].contains("WEST-UPPER-MARKER"), "mapwest content: {}", opened[1]);
    let texts = task6_archive_texts(&state_path, &boards_dir);
    assert!(texts.iter().any(|(_, t)| t.contains("WEST-UPPER-MARKER")), "upper marker lost: {texts:?}");
    assert!(texts.iter().any(|(_, t)| t.contains("west-lower-marker")), "lower marker lost: {texts:?}");
    let _ = std::fs::remove_file(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
}

#[test]
fn guest_link_suspended_after_host_switch_task6_n4() {
    // N4: a grill-us link bound to the board live when the share
    // server started is suspended after the host (a separate local
    // server on the same state file) switches boards: guest reads
    // 403 with a plain message, and a stale guest submission made
    // without reloading never lands on the new board.
    let state_path = task2_unique_state_path("task6-guest");
    let boards_dir = boards_dir_of(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
    let state_str = state_path.to_string_lossy().into_owned();
    let mut host = Server::spawn(&["serve", "--port", "0", "--provider", "mock", "--empty", "--out", &state_str], &[]);
    let host_port = host.port;
    let (status, _, body) = http(host_port, "POST", "/api/session/start", &[], Some(br#"{"goal":"Public garden","revision":0}"#));
    assert_eq!(status, 200, "{body}");
    let started = task2_json(&body);
    let garden_id = started["graph"]["id"].as_str().unwrap().to_string();
    let rev = started["revision"].as_u64().unwrap();

    let mut guest_server = Server::spawn(&["share", &state_str, "--mode", "grill-us", "--tunnel", "none", "--port", "0", "--provider", "mock"], &[]);
    let guest_port = guest_server.port;
    let token = guest_server.token();
    let auth = [("X-Prospector-Token", token.as_str())];
    let (before_status, _, before_body) = http(guest_port, "GET", "/api/workspace", &auth, None);
    let (proposal_status, _, _) = http(guest_port, "POST", "/api/guest-proposals", &auth, Some(br#"{"answer":"Use our public garden"}"#));

    // Host switches to a different board on the local server.
    let payload = serde_json::json!({"goal": "Orchard private", "revision": rev}).to_string();
    let (switch_status, _, switch_body) = http(host_port, "POST", "/api/session/start", &[], Some(payload.as_bytes()));
    let orchard_id = task2_json(&switch_body)["graph"]["id"].as_str().unwrap_or("").to_string();

    // Stale guest tab: reads + a submission attempt without reload.
    let (read_status, _, read_body) = http(guest_port, "GET", "/api/workspace", &auth, None);
    let (graph_status, _, graph_body) = http(guest_port, "GET", "/api/graph", &auth, None);
    let (stale_status, _, stale_body) = http(guest_port, "POST", "/api/guest-proposals", &auth, Some(br#"{"answer":"Stale guest sentence"}"#));
    let (host_status, _, host_body) = http(host_port, "GET", "/api/workspace", &[], None);
    guest_server.shutdown();
    host.shutdown();

    assert_eq!(before_status, 200, "guest read before switch: {before_body}");
    assert_eq!(proposal_status, 201, "guest proposal before switch must queue");
    assert_eq!(switch_status, 200, "{switch_body}");
    assert_ne!(garden_id, orchard_id);
    assert_eq!(read_status, 403, "guest read after switch: {read_body}");
    assert!(read_body.contains("no longer the open board"), "{read_body}");
    assert!(!read_body.contains("Orchard private"), "guest must not read the new board: {read_body}");
    assert_eq!(graph_status, 403, "{graph_body}");
    assert_eq!(stale_status, 403, "stale submission must be rejected: {stale_body}");
    assert!(stale_body.contains("no longer the open board"), "{stale_body}");
    assert_eq!(host_status, 200, "{host_body}");
    assert!(!host_body.contains("Stale guest sentence"), "stale submission landed on the new board: {host_body}");
    let _ = std::fs::remove_file(&state_path);
    let _ = std::fs::remove_dir_all(&boards_dir);
}

#[test]
fn private_decision_follows_studio_mcp_and_cli_with_one_revision_guard() {
    use serde_json::json;
    let root = task2_unique_state_path("decisions").with_extension("workspaces");
    let env = [("PROSPECTOR_WORKSPACES", root.to_str().unwrap())];
    let mut server = Server::spawn(&["studio", "--port", "0"], &env);
    let port = server.port;
    for (path, needle) in [("/", "What are you trying to figure out?"), ("/decision.js", "/api/decision"),
        ("/decision.css", "#board"), ("/decision-canvas.js", "/api/decision"), ("/classic", "What are you figuring out?")] {
        let (status,_,body) = http(port, "GET",path,&[],None);
        assert_eq!(status, 200);
        assert!(body.contains(needle), "Missing {needle} at {path}");
    }
    for (key, value, status) in [("Origin", "https://example.org", 403),
        ("Sec-Fetch-Site","cross-site",403), ("Content-Type","text/plain",415)] {
        assert_eq!(http(port,"POST","/api/decision",&[(key,value)],Some(br#"{"action":"list"}"#)).0,status);
    }
    let mut first = task2_json(include_str!("../../../examples/decisions/audio.json"));
    first["operation_id"] = json!("studio-start");
    first["action"] = json!("decide");
    let (code,_,raw) = http(port, "POST", "/api/decision", &[], Some(first.to_string().as_bytes()));
    assert_eq!(code,200,"{raw}");
    let view = task2_json(&raw);
    let id = &view["workspace_id"];
    assert_eq!(view["revision"], 1);

    let client = |args:&[&str], body:serde_json::Value| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prospector"))
            .args(args).envs(env).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        writeln!(child.stdin.take().unwrap(), "{body}").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{:?}", output.stdout);
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let correction = json!({"action":"correct","workspace_id":id,"revision":1,
        "operation_id":"mcp-correction","patch":{"facts":[{"id":"cap","text":"32 MiB cap",
        "quote":"32 MiB","source":"Owner","value":32,"unit":"MiB","quality":"hard_bound"}]}});
    let rpc = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"prospect_decision","arguments":correction}});
    let updated = client(&["mcp"],rpc.clone());
    let checked = &updated["result"]["structuredContent"];
    assert_eq!(checked["decision"]["results"][0]["detail"]["gap"],3148800.0,"{updated}");
    assert_eq!(client(&["mcp"],rpc)["result"]["structuredContent"]["replayed"],true);
    let stale = json!({"action":"commit","workspace_id":id,"operation_id":"old-tab",
        "revision":1,"patch":{"commitment":"Obsolete"}});
    let (code,_,raw) = http(port,"POST","/api/decision",&[],Some(stale.to_string().as_bytes()));
    assert_eq!(code,409,"{raw}");
    assert_eq!(task2_json(&raw)["current_revision"],2);
    server.shutdown();

    let reopened = client(&["decision","get","--json","-"],json!({"workspace_id":id}));
    for field in ["decision","facts","answer","revision","focus"] {
        assert_eq!(checked[field],reopened[field],"{field}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn shares_and_classic_servers_cannot_read_or_enable_private_decisions() {
    for mode in ["canvas","grill-us","soka","classic"] {
        let mut server=if mode=="classic" {Server::spawn(&["serve","--port","0"],&[])}
            else{Server::spawn(&["share","--mode",mode,"--port","0"],&[])};
        let token=if mode=="classic" {String::new()} else {server.token()};
        for action in ["list","get","inspect","settings","experiment","approve","compile"] {
            let request=serde_json::json!({"action":action}).to_string();
            let (status,_,_)=http(server.port,"POST","/api/decision",
                &[("X-Prospector-Token",&token)],Some(request.as_bytes()));
            assert_eq!(status,403,"{mode} {action}");
        }
        server.shutdown();
    }
}
