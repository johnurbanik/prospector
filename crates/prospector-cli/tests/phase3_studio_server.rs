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
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to server");
    stream.set_read_timeout(Some(Duration::from_secs(15))).ok();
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

    // Studio HTML delivery: embedded Canvas2D UI, fully offline.
    let (status, head, body) = http(port, "GET", "/", &[], None);
    assert_eq!(status, 200, "{head}\n{body}");
    assert!(head.to_ascii_lowercase().contains("text/html"), "{head}");
    for needle in [
        "Prospector Studio",
        "spatialCanvas",
        "Morphological Lab",
        "QuickXplain",
        "STNU",
        "Live Blueprint",
        "Possibility Space",
        "Commitment Space",
        "agent-bundle",
        "guestBanner",
    ] {
        assert!(body.contains(needle), "studio HTML missing '{needle}'");
    }
    assert!(!body.contains("http://") && !body.contains("https://cdn"), "no external CDN deps");
    assert!(body.to_ascii_lowercase().contains("canvas"), "Canvas2D surface present");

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
    let statuses: Vec<u16> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..16).map(|i| {
            let graph = graph_json.replace("PR15 Workspace", &format!("PR15 Writer {i}"));
            scope.spawn(move || {
                let body = format!(r#"{{"graph":{graph},"revision":3}}"#);
                http(port, "POST", "/api/workspace", &[], Some(body.as_bytes())).0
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
