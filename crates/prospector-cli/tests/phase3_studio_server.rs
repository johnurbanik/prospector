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
