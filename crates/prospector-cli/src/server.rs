//! Phase 2.3/2.4: ultra-lean local HTTP server + ephemeral tunnel manager.
//!
//! Pure `std::net::TcpListener` HTTP/1.1 — no web framework, so the single
//! portable binary stays tiny. The Visual Studio UI is embedded at compile
//! time via `include_str!` and works 100% offline (zero CDN dependencies).
//!
//! Security posture:
//! * binds `127.0.0.1` by default (override only via explicit `--host`);
//! * `prospector share` mints a random 128-bit capability token and demands
//!   it on `/s/<token>` and (as `X-Prospector-Token` or `?token=`) on every
//!   `/api/*` call — constant-time comparison, 403 on missing/wrong token;
//! * share modes are strictly scoped: `grill-us`/`soka` guests get a
//!   read/analyze/compile preview but can never mutate the host workspace
//!   (`POST /api/graph` → 403) and there is **no** Brain/filesystem endpoint
//!   at all — tunnel guests can never read host paths or personal Brain data;
//! * request bodies are capped at 2 MiB; malformed requests get a clean
//!   400 and never panic the server loop;
//! * `serve` never accepts `--tunnel` (tunneled servers must always be
//!   `share` servers with a capability token — enforced both in argument
//!   parsing and again as an invariant in `run_server`);
//! * Local mode allowlists the `Host` header (DNS-rebinding guard) and
//!   every POST requires `Content-Type: application/json` plus, when an
//!   `Origin` header is present, a same-origin Origin (CSRF guard);
//! * header reads are strictly bounded (no unbounded `read_line`
//!   allocation), chunked decoding uses checked arithmetic, and at most
//!   64 connections are handled concurrently (503 past that).

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prospector_core::compilers::{OutputFormat, compile_agent_bundle, render_output_format};
use prospector_core::elicitation::{
    ElicitationMoveKind, ElicitationSessionState, GraphDiff, GuestProposal, ProbeCard, SessionTurn,
    apply_diff, classify_answer_choice, ensure_board_populated, refresh_session,
    sync_board_from_graph, sync_graph_from_board,
};
use prospector_core::epistemic::{ExpandedChoice, ProbeResponse};
use prospector_core::models::{
    BoardMessage, BoardNode, BoardNodeKind, BoardNodeState, DecisionStatus, OrderedCheck, ProspectGraph,
};
use prospector_core::workspace_solver::{WorkspaceSolver, refresh_border_label};

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 64;
const STUDIO_HTML: &str = include_str!("../../../apps/studio/index.html");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShareMode {
    Local,
    Canvas,
    GrillUs,
    Soka,
}

impl ShareMode {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "local" | "none" => Ok(Self::Local),
            "canvas" => Ok(Self::Canvas),
            "grill-us" | "grill_us" | "grill us" | "grillus" => Ok(Self::GrillUs),
            "soka" => Ok(Self::Soka),
            other => Err(format!(
                "unknown share mode '{other}' (expected canvas|grill-us|soka)"
            )),
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Canvas => "canvas",
            Self::GrillUs => "grill-us",
            Self::Soka => "soka",
        }
    }

    /// Whether this mode may replace the in-memory workspace
    /// (`POST /api/graph`). Only the local user and `canvas` guests may;
    /// `grill-us`/`soka` guests are scoped to read/analyze/compile previews.
    fn allows_graph_mutation(&self) -> bool {
        matches!(self, Self::Local | Self::Canvas)
    }

    fn is_share(&self) -> bool {
        !matches!(self, Self::Local)
    }
}

struct Shared {
    graph: Mutex<ProspectGraph>,
    mode: ShareMode,
    token: Option<String>,
    /// Actual bound port (after ephemeral-port resolution), used to
    /// validate `Host`/`Origin` headers in Local mode.
    bound_port: u16,
    /// PR #15 unified session: when `serve` was pointed at a
    /// `state.json` envelope, the full session lives here and is
    /// persisted back atomically on every workspace mutation.
    session: Mutex<Option<ElicitationSessionState>>,
    state_path: Option<PathBuf>,
    /// Monotonic graph revision (mirrors `session.revision` when
    /// session-backed; in-memory only for raw-graph serving).
    revision: AtomicU64,
    /// Active tunnel kind (`cloudflared`/...), `None` = local loopback.
    tunnel: Option<String>,
    proposal_counter: AtomicU64,
    guest_proposals: Mutex<Vec<GuestProposal>>,
    /// PR #15 P0: THE single in-process critical section serializing
    /// reload-check-mutate-persist for every workspace/proposal write
    /// (and disk-synced reads). Held together with the cross-process
    /// `.lock` file guard — revision check and write can never split
    /// across two lock acquisitions again.
    mutation_lock: Mutex<()>,
    /// Per-token/IP proposal submission timestamps for rate limiting.
    proposal_rate: Mutex<BTreeMap<String, Vec<Instant>>>,
    /// True when the workspace came from a user
    /// `state.json`/`graph.json` (or a host `POST /api/session/start`
    /// created it); false on the built-in demo placeholder / `--empty`
    /// boot, so Studio v2 knows to show the Freeform Start screen.
    has_user_session: AtomicBool,
    /// Host provider defaults from `serve --provider/--model/--base-url`
    /// (or a loaded session), inherited by `/api/session/*` calls
    /// whose body omits them. The API key is never exposed in payloads.
    default_provider: String,
    default_model: Option<String>,
    default_base_url: Option<String>,
    default_api_key: Option<String>,
    default_domain: String,
    default_format: Mutex<Option<String>>,
}

pub(crate) const MAX_PENDING_PROPOSALS: usize = 64;
pub(crate) const MAX_TOTAL_PROPOSALS: usize = 500;
pub(crate) const PROPOSAL_RATE_LIMIT: usize = 15;
pub(crate) const PROPOSAL_RATE_WINDOW: Duration = Duration::from_secs(60);

struct ServerConfig {
    host: String,
    port: u16,
    mode: ShareMode,
    token: Option<String>,
    graph: ProspectGraph,
    tunnel: Option<String>,
    session: Option<ElicitationSessionState>,
    state_path: Option<PathBuf>,
    has_user_session: bool,
    default_provider: String,
    default_model: Option<String>,
    default_base_url: Option<String>,
    default_api_key: Option<String>,
    default_domain: String,
    default_format: Option<String>,
}

/// Generate a random 128-bit capability token (32 hex chars) from OS
/// entropy (`/dev/urandom` where available), falling back to mixing
/// `RandomState` keys (seeded by the OS per process/thread) with
/// `SystemTime` and the pid. Never hardcoded, never reused across calls.
pub(crate) fn mint_capability_token() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut bytes).is_ok()
    {
        return bytes.iter().map(|b| format!("{b:02x}")).collect();
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() ^ u64::from(d.subsec_nanos()) << 32) ^ d.as_secs() << 17)
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    for (i, byte) in bytes.iter_mut().enumerate() {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(nanos ^ pid.rotate_left(23) ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        hasher.write_usize(i);
        hasher.write_u32(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0),
        );
        let h = hasher.finish();
        *byte = ((h >> 32) ^ h ^ ((i as u64).wrapping_mul(0x2545_f491_4f6c_dd1d))) as u8;
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time token comparison (length difference folded into the
/// accumulator so it never short-circuits on a matching prefix).
fn ct_token_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff: usize = a.len() ^ b.len();
    let max = a.len().max(b.len());
    for i in 0..max {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// CLI entry: `prospector serve` / `prospector share`
// ---------------------------------------------------------------------------

/// Load a workspace file as either a full session envelope (preferred
/// when the JSON carries a `graph` field) or a bare ProspectGraph.
/// Returns `(graph, session, state_path)`; session-backed loads keep
/// the path for atomic write-back.
fn load_workspace_file(path: &std::path::Path) -> Result<(ProspectGraph, Option<ElicitationSessionState>, Option<PathBuf>), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("reading workspace '{}': {e}", path.display()))?;
    if let Ok(session) = serde_json::from_str::<ElicitationSessionState>(&text) {
        let mut session = session;
        ensure_board_populated(&mut session.graph);
        let graph = session.graph.clone();
        return Ok((graph, Some(session), Some(path.to_path_buf())));
    }
    let mut graph = serde_json::from_str::<ProspectGraph>(&text)
        .map_err(|e| format!("parsing workspace '{}': {e}", path.display()))?;
    ensure_board_populated(&mut graph);
    Ok((graph, None, None))
}

/// Cross-process advisory lock on `<state_path>.lock` (PR #15 P0):
/// shared by every `serve`/`share` server process and by the CLI
/// `session step`/`finalize` save/load paths, so two processes can
/// never interleave a read-modify-write of `state.json`. Acquisition
/// spins briefly, breaks locks stale for >30s (crashed holders), and
/// times out to unlocked after 10s rather than deadlocking forever
/// (the in-process mutex still serializes within one process).
pub(crate) struct StateFileLock {
    path: Option<PathBuf>,
}

impl StateFileLock {
    pub(crate) fn acquire(target: &std::path::Path) -> Self {
        let lock_path = PathBuf::from(format!("{}.lock", target.display()));
        let started = Instant::now();
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock_path) {
                Ok(_file) => return Self { path: Some(lock_path) },
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::metadata(&lock_path)
                        .and_then(|m| m.modified())
                        .is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > 30));
                    if stale {
                        let _ = std::fs::remove_file(&lock_path);
                        continue;
                    }
                    if started.elapsed() > Duration::from_secs(10) {
                        return Self { path: None };
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Self { path: None },
            }
        }
    }

    fn for_shared(shared: &Shared) -> Self {
        match &shared.state_path {
            Some(p) => Self::acquire(p),
            None => Self { path: None },
        }
    }
}

impl Drop for StateFileLock {
    fn drop(&mut self) {
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Atomically persist a session envelope: write a sibling temp file,
/// then rename over the destination (with a Windows remove-retry).
pub(crate) fn write_session_file(path: &std::path::Path, session: &ElicitationSessionState) -> Result<(), String> {
    let json = serde_json::to_string_pretty(session).map_err(|e| format!("serializing session: {e}"))?;
    write_atomic_text(path, &format!("{json}\n"))
}

/// Atomically persist a bare ProspectGraph (pre-session `--out`
/// targets and raw-graph-backed servers): same temp+rename dance
/// as the session envelope writer.
pub(crate) fn write_graph_file(path: &std::path::Path, graph: &ProspectGraph) -> Result<(), String> {
    let json = serde_json::to_string_pretty(graph).map_err(|e| format!("serializing graph: {e}"))?;
    write_atomic_text(path, &format!("{json}\n"))
}

fn write_atomic_text(path: &std::path::Path, contents: &str) -> Result<(), String> {
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&tmp, contents)
        .map_err(|e| format!("writing temp '{}': {e}", tmp.display()))?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path)
                .map_err(|e| format!("persisting '{}': {e}", path.display()))
        }
    }
}

fn parse_server_args(
    args: &[String],
    share: bool,
) -> Result<(Option<PathBuf>, ServerConfig), String> {
    let mut workspace: Option<PathBuf> = None;
    let mut i = 0;
    let mut port: u16 = 7432;
    let mut host = "127.0.0.1".to_string();
    let mut mode = if share { ShareMode::Canvas } else { ShareMode::Local };
    let mut tunnel: Option<String> = None;
    // Task 2 frictionless-start provider/domain defaults: inherited by
    // `POST /api/session/*` when the request body omits them.
    let mut provider_raw: Option<String> = None;
    let mut model_raw: Option<String> = None;
    let mut base_url_raw: Option<String> = None;
    let mut api_key_raw: Option<String> = None;
    let mut domain_raw: Option<String> = None;
    let mut format_raw: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut empty = false;
    const VALUE_FLAGS: [&str; 11] = ["--port", "--host", "--mode", "--tunnel", "--provider", "--model", "--base-url", "--api-key", "--domain", "--format", "--out"];

    while i < args.len() {
        let arg = args[i].clone();
        if arg == "--empty" || arg.starts_with("--empty=") {
            empty = !matches!(arg.strip_prefix("--empty=").unwrap_or(""), "false" | "0" | "no");
            i += 1;
            continue;
        }
        let inline_flag = VALUE_FLAGS.iter().find(|f| arg.starts_with(&format!("{f}=")));
        if let Some(flag) = inline_flag {
            let v = arg[flag.len() + 1..].to_string();
            match *flag {
                "--port" => port = v.trim().parse().map_err(|_| format!("invalid --port '{v}'"))?,
                "--host" => host = v,
                "--mode" => mode = ShareMode::parse(&v)?,
                "--tunnel" => tunnel = Some(v),
                "--provider" => provider_raw = Some(v),
                "--model" => model_raw = Some(v),
                "--base-url" => base_url_raw = Some(v),
                "--api-key" => api_key_raw = Some(v),
                "--domain" => domain_raw = Some(v),
                "--format" => format_raw = Some(v),
                _ => out_path = Some(PathBuf::from(v)),
            }
            i += 1;
            continue;
        }
        match arg.as_str() {
            "--port" | "--host" | "--mode" | "--tunnel" | "--provider" | "--model" | "--base-url" | "--api-key" | "--domain" | "--format" | "--out" => {
                let Some(v) = args.get(i + 1).filter(|n| !n.starts_with("--")) else {
                    return Err(format!("missing value for {arg}"));
                };
                match arg.as_str() {
                    "--port" => port = v.trim().parse().map_err(|_| format!("invalid --port '{v}'"))?,
                    "--host" => host = v.clone(),
                    "--mode" => mode = ShareMode::parse(v)?,
                    "--tunnel" => tunnel = Some(v.clone()),
                    "--provider" => provider_raw = Some(v.clone()),
                    "--model" => model_raw = Some(v.clone()),
                    "--base-url" => base_url_raw = Some(v.clone()),
                    "--api-key" => api_key_raw = Some(v.clone()),
                    "--domain" => domain_raw = Some(v.clone()),
                    "--format" => format_raw = Some(v.clone()),
                    _ => out_path = Some(PathBuf::from(v)),
                }
                i += 2;
            }
            other if other.starts_with("--") => return Err(format!("unknown flag '{other}'")),
            other => {
                if workspace.is_none() {
                    workspace = Some(PathBuf::from(other));
                }
                i += 1;
            }
        }
    }

    if !share && mode.is_share() {
        return Err("serve mode takes no --mode; use 'prospector share --mode <canvas|grill-us|soka>'".to_string());
    }

    // P0: `serve` must never spawn a tunnel. A tunneled server is reachable
    // from the public internet, so it must ALWAYS be a `share` server with
    // a scoped capability token — never a token-less local server.
    if !share
        && let Some(raw) = tunnel.as_deref().map(str::trim)
        && !raw.is_empty()
        && !raw.eq_ignore_ascii_case("none")
    {
        return Err(format!(
            "--tunnel '{raw}' is not allowed on 'serve': tunneled servers must always require a capability token; use 'prospector share --mode <canvas|grill-us|soka> --tunnel {raw}' instead"
        ));
    }

    // Task 2: validate the optional serve-time defaults up front so a
    // typo fails at boot, not on the first host turn.
    let default_format: Option<String> = match &format_raw {
        Some(raw) if !raw.trim().is_empty() => Some(OutputFormat::parse(raw)?.slug()),
        _ => None,
    };
    if let Some(p) = provider_raw.as_deref().filter(|p| !p.trim().is_empty()) {
        crate::llm_bridge::LlmProvider::new_with(p, model_raw.clone(), base_url_raw.clone(), api_key_raw.clone())?;
    }
    let explicit_domain: Option<String> = domain_raw.as_ref().map(|d| crate::canonical_domain(d)).filter(|d| !d.trim().is_empty());

    // PR #15: `serve <file>` accepts BOTH a raw ProspectGraph JSON and
    // a full ElicitationSessionState envelope (`state.json` with
    // pending probes / turn history / revision / proposals); the
    // envelope is kept whole so Studio edits persist back into it.
    // Task 2: `--out <state.json>` with no positional file resumes
    // that file when it exists, else names the persistence target a
    // later host `POST /api/session/start` will create; `--empty`
    // boots a blank board instead of the built-in demo placeholder.
    let (mut graph, session, mut state_path, has_user_session) = match &workspace {
        Some(path) => {
            let (g, s, p) = load_workspace_file(path)?;
            (g, s, p, true)
        }
        None => {
            if let Some(out) = out_path.clone().filter(|p| p.exists()).as_ref() {
                let (g, s, p) = load_workspace_file(out)?;
                (g, s, p, true)
            } else if empty {
                let domain = explicit_domain.clone().unwrap_or_else(|| "general".to_string());
                (prospector_core::elicitation::seed_session_graph(None, &domain, ""), None, out_path.clone(), false)
            } else {
                (crate::sample_check_graph(), None, out_path.clone(), false)
            }
        }
    };
    // P1-4: an explicit `--out <path>` ALWAYS names the persistence
    // target — even when <path> already existed as a raw graph (the
    // loader returns no state_path for bare graphs, which previously
    // silently dropped every later persist).
    if out_path.is_some() {
        state_path = out_path.clone();
    }
    // Task 3: the hosted workspace always carries a populated board.
    ensure_board_populated(&mut graph);
    let default_provider = provider_raw.clone()
        .filter(|p| !p.trim().is_empty())
        .or_else(|| session.as_ref().and_then(|s| (!s.provider.trim().is_empty()).then(|| s.provider.clone())))
        .unwrap_or_else(|| "pi".to_string());
    let default_domain = explicit_domain.clone()
        .or_else(|| session.as_ref().and_then(|s| s.domain_pack.as_ref().map(|p| p.id.clone())))
        .unwrap_or_else(|| graph.domain_id.clone());

    let tunnel = match tunnel.as_deref().map(str::trim) {
        None | Some("") | Some("none") => None,
        Some(raw) => {
            let normalized = raw.to_ascii_lowercase().replace('_', "-");
            match normalized.as_str() {
                "cloudflared" | "ngrok" | "zrok" | "tailscale" => Some(normalized),
                other => {
                    return Err(format!(
                        "unknown tunnel '{other}' (expected none|cloudflared|ngrok|zrok|tailscale)"
                    ));
                }
            }
        }
    };

    let token = if share || mode.is_share() {
        Some(mint_capability_token())
    } else {
        None
    };
    if share && !mode.is_share() {
        mode = ShareMode::Canvas;
    }

    Ok((
        workspace,
        ServerConfig {
            host, port, mode, token, graph, tunnel, session, state_path,
            has_user_session,
            default_provider,
            default_model: model_raw,
            default_base_url: base_url_raw,
            default_api_key: api_key_raw,
            default_domain,
            default_format,
        },
    ))
}

pub(crate) fn serve_command(args: &[String], share: bool) -> ExitCode {
    match parse_server_args(args, share) {
        Ok((_, config)) => match run_server(&config) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------------
// Tunnel management
// ---------------------------------------------------------------------------

fn resolve_binary(name: &str) -> Option<PathBuf> {
    let mut exts: Vec<String> = Vec::new();
    if cfg!(windows) {
        if let Ok(pathext) = std::env::var("PATHEXT") {
            exts = pathext
                .split(';')
                .filter(|e| !e.is_empty())
                .map(|e| e.to_ascii_lowercase())
                .collect();
        }
        if exts.is_empty() {
            exts = vec![".exe".to_string(), ".cmd".to_string(), ".bat".to_string(), ".com".to_string()];
        }
    }
    exts.push(String::new());
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for ext in &exts {
                let cand = dir.join(format!("{name}{ext}"));
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

fn spawn_tunnel(tunnel: &str, port: u16) -> Result<Child, String> {
    let bin_name = tunnel;
    let resolved = resolve_binary(bin_name).ok_or_else(|| {
        format!(
            "tunnel binary '{bin_name}' not found on PATH; install it (e.g. \
             https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/downloads/) \
             or re-run with --tunnel none and expose the local port yourself"
        )
    })?;
    let local_url = format!("http://127.0.0.1:{port}");
    let mut cmd: Command = match tunnel {
        "cloudflared" => {
            let mut c = Command::new(&resolved);
            c.args(["tunnel", "--url"]).arg(&local_url);
            c
        }
        "ngrok" => {
            let mut c = Command::new(&resolved);
            c.args(["http", &port.to_string()]);
            c
        }
        "zrok" => {
            let mut c = Command::new(&resolved);
            c.args(["share", "public"]).arg(&local_url);
            c
        }
        "tailscale" => {
            let mut c = Command::new(&resolved);
            c.args(["funnel", &port.to_string()]);
            c
        }
        other => return Err(format!("unknown tunnel '{other}'")),
    };
    cmd.stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .stdin(std::process::Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("failed to spawn tunnel '{bin_name}' ({}): {e}", resolved.display()))
}

/// Decrements the active-connection counter when a connection thread ends.
struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct TunnelGuard(Option<Child>);

impl Drop for TunnelGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// ---------------------------------------------------------------------------
// Server loop
// ---------------------------------------------------------------------------

fn run_server(config: &ServerConfig) -> Result<(), String> {
    // Defense-in-depth invariant (see parse_server_args): a tunnel without
    // a capability token would expose the token-less local server to the
    // internet. Refuse to start no matter how the config was constructed.
    if config.tunnel.is_some() && config.token.is_none() {
        return Err(
            "refusing to start: a tunnel requires a scoped capability token; use 'prospector share --mode <canvas|grill-us|soka> --tunnel ...'"
                .to_string(),
        );
    }

    // Fail fast (before minting any URLs) if a requested tunnel binary is
    // missing, so `share --tunnel cloudflared` errors cleanly without
    // leaving a half-started server behind.
    if let Some(tunnel) = &config.tunnel
        && resolve_binary(tunnel).is_none()
    {
        return Err(format!(
            "tunnel binary '{tunnel}' not found on PATH; install it or re-run with --tunnel none"
        ));
    }

    let listener = bind_listener(&config.host, config.port)?;
    let bound = listener
        .local_addr()
        .map_err(|e| format!("reading bound address: {e}"))?;
    let bound_host = display_host(&config.host, bound.ip().to_string());
    let bound_port = bound.port();

    println!("Prospector Studio listening on http://{bound_host}:{bound_port}/");
    if config.mode.is_share() {
        println!("Share mode: {}", config.mode.name());
        if let Some(token) = &config.token {
            println!("Capability URL: http://{bound_host}:{bound_port}/s/{token}");
            println!("Token: {token}");
        }
    }
    if config.host != "127.0.0.1" && config.host != "localhost" {
        eprintln!(
            "warning: binding non-loopback host '{}' — prefer the default 127.0.0.1 plus an ephemeral tunnel",
            config.host
        );
    }
    let _ = std::io::stdout().flush();

    let _tunnel_guard = TunnelGuard(match &config.tunnel {
        Some(tunnel) => Some(spawn_tunnel(tunnel, bound_port)?),
        None => None,
    });
    if let Some(tunnel) = &config.tunnel {
        println!("Tunnel '{tunnel}' starting for http://127.0.0.1:{bound_port} ...");
        let _ = std::io::stdout().flush();
    }

    let initial_revision = config.session.as_ref().map_or(0, |s| s.revision);
    let initial_proposals = config.session.as_ref().map_or_else(Vec::new, |s| s.guest_proposals.clone());
    let shared = Arc::new(Shared {
        graph: Mutex::new(config.graph.clone()),
        mode: config.mode,
        token: config.token.clone(),
        bound_port,
        session: Mutex::new(config.session.clone()),
        state_path: config.state_path.clone(),
        revision: AtomicU64::new(initial_revision),
        tunnel: config.tunnel.clone(),
        proposal_counter: AtomicU64::new(0),
        guest_proposals: Mutex::new(initial_proposals),
        mutation_lock: Mutex::new(()),
        proposal_rate: Mutex::new(BTreeMap::new()),
        has_user_session: AtomicBool::new(config.has_user_session),
        default_provider: config.default_provider.clone(),
        default_model: config.default_model.clone(),
        default_base_url: config.default_base_url.clone(),
        default_api_key: config.default_api_key.clone(),
        default_domain: config.default_domain.clone(),
        default_format: Mutex::new(config.default_format.clone()),
    });

    // Cap concurrent connections so a flood of slow/stalled clients cannot
    // exhaust threads (each connection runs on its own thread).
    let active_connections = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if active_connections.fetch_add(1, Ordering::SeqCst) + 1 > MAX_CONNECTIONS {
                    active_connections.fetch_sub(1, Ordering::SeqCst);
                    let mut stream = stream;
                    let body = json_bytes(&serde_json::json!({"error": "too many concurrent connections"}));
                    let _ = write_response(&mut stream, 503, "application/json", &body);
                    continue;
                }
                let shared = Arc::clone(&shared);
                let counter = Arc::clone(&active_connections);
                std::thread::spawn(move || {
                    let _guard = ConnectionGuard(counter);
                    handle_connection(stream, shared);
                });
            }
            Err(_) => continue,
        }
    }
    Ok(())
}

fn bind_listener(host: &str, port: u16) -> Result<TcpListener, String> {
    let addrs: Vec<std::net::SocketAddr> = (host, port)
        .to_socket_addrs()
        .map(|it| it.collect())
        .map_err(|e| format!("resolving host '{host}': {e}"))?;
    let addr = addrs
        .first()
        .copied()
        .ok_or_else(|| format!("no address found for host '{host}'"))?;
    TcpListener::bind(addr).map_err(|e| format!("binding {addr}: {e} (is the port already in use?)"))
}

fn display_host(requested: &str, bound_ip: String) -> String {
    if requested.contains(':') || requested.chars().all(|c| c.is_ascii_digit() || c == '.') {
        bound_ip
    } else {
        requested.to_string()
    }
}

// ---------------------------------------------------------------------------
// HTTP/1.1 plumbing (std-only)
// ---------------------------------------------------------------------------

struct Request {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct HttpError {
    status: u16,
    message: String,
}

impl HttpError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

fn handle_connection(stream: TcpStream, shared: Arc<Shared>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_nodelay(true);
    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let mut reader = BufReader::new(stream);
    match read_request(&mut reader, &mut writer) {
        Ok(Some(req)) => {
            let head_only = req.method.eq_ignore_ascii_case("HEAD");
            let (status, content_type, body) = route(&req, &shared);
            let body: &[u8] = if head_only { &[] } else { &body };
            let _ = write_response(&mut writer, status, content_type, body);
        }
        Ok(None) => {}
        Err(e) => {
            let body = json_bytes(&serde_json::json!({"error": e.message}));
            let _ = write_response(&mut writer, e.status, "application/json", &body);
        }
    }
    let _ = writer.flush();
}

/// Discard bytes up to (and including) the next newline, at most 1 MiB,
/// without allocating them. Used after a bounded-read overflow so the
/// error response is not lost to a TCP RST from unread kernel data.
fn discard_line_remainder(reader: &mut BufReader<TcpStream>) {
    let mut discarded = 0usize;
    loop {
        let (consume_len, done) = {
            let buf = match reader.fill_buf() {
                Ok(b) => b,
                Err(_) => return,
            };
            if buf.is_empty() {
                return;
            }
            match buf.iter().position(|&b| b == b'\n') {
                Some(p) => (p + 1, true),
                None => (buf.len(), false),
            }
        };
        reader.consume(consume_len);
        discarded += consume_len;
        if done || discarded >= 1024 * 1024 {
            return;
        }
    }
}

/// Read one line with a hard byte budget: `budget` is decremented by every
/// byte consumed and the accumulated line can never exceed it, so a peer
/// sending hundreds of MB without a newline gets a clean 431 instead of
/// forcing an unbounded `read_line` allocation. Returns `Ok(None)` only
/// on clean EOF before any byte of a new line.
fn read_line_bounded(
    reader: &mut BufReader<TcpStream>,
    budget: &mut usize,
) -> Result<Option<String>, HttpError> {
    let mut line: Vec<u8> = Vec::new();
    loop {
        let (take, at_newline, eof) = {
            let buf = reader
                .fill_buf()
                .map_err(|e| HttpError::new(400, format!("reading line: {e}")))?;
            if buf.is_empty() {
                (0, false, true)
            } else {
                match buf.iter().position(|&b| b == b'\n') {
                    Some(p) => (p + 1, true, false),
                    None => (buf.len(), false, false),
                }
            }
        };
        if eof {
            break;
        }
        if take > *budget {
            discard_line_remainder(reader);
            return Err(HttpError::new(431, "request line or header too large"));
        }
        *budget -= take;
        {
            let buf = reader
                .fill_buf()
                .map_err(|e| HttpError::new(400, format!("reading line: {e}")))?;
            line.extend_from_slice(&buf[..take]);
        }
        reader.consume(take);
        if at_newline {
            break;
        }
    }
    if line.is_empty() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&line).into_owned()))
}

fn read_request(
    reader: &mut BufReader<TcpStream>,
    writer: &mut TcpStream,
) -> Result<Option<Request>, HttpError> {
    // Request line + headers share one byte budget (MAX_HEADER_BYTES),
    // enforced incrementally by the bounded reader — never by measuring
    // after an unbounded allocation has already happened.
    let mut budget = MAX_HEADER_BYTES;
    let mut request_line = String::new();
    loop {
        match read_line_bounded(reader, &mut budget)? {
            None => return Ok(None),
            Some(line) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() && request_line.is_empty() {
                    continue;
                }
                request_line = trimmed.to_string();
                break;
            }
        }
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 3 || !parts[2].starts_with("HTTP/") {
        return Err(HttpError::new(400, format!("malformed request line: {request_line}")));
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_path = parts[1].to_string();

    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    // `None` = peer closed mid-headers: proceed with what we have.
    while let Some(line) = read_line_bounded(reader, &mut budget)? {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let expects_continue = headers
        .get("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"));

    let body: Vec<u8> = if headers.get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        if expects_continue {
            let _ = writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            let _ = writer.flush();
        }
        read_chunked_body(reader)?
    } else if let Some(len_raw) = headers.get("content-length") {
        let len: usize = len_raw
            .trim()
            .parse()
            .map_err(|_| HttpError::new(400, format!("invalid Content-Length '{len_raw}'")))?;
        if len > MAX_BODY_BYTES {
            if expects_continue {
                return Err(HttpError::new(413, format!("request body exceeds {MAX_BODY_BYTES} byte limit")));
            }
            // Drain a bounded oversized body so the 413 response is not
            // destroyed by a TCP RST from closing with unread data.
            drain_body(reader, len.min(MAX_BODY_BYTES * 8));
            return Err(HttpError::new(413, format!("request body exceeds {MAX_BODY_BYTES} byte limit (Content-Length: {len})")));
        }
        if expects_continue {
            let _ = writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            let _ = writer.flush();
        }
        read_exact_capped(reader, len)?
    } else {
        Vec::new()
    };

    let (path, query) = split_query(&raw_path);
    Ok(Some(Request { method, path, query, headers, body }))
}

fn read_exact_capped(reader: &mut BufReader<TcpStream>, len: usize) -> Result<Vec<u8>, HttpError> {
    let mut body = vec![0u8; len];
    let mut offset = 0;
    while offset < len {
        match reader.read(&mut body[offset..]) {
            Ok(0) => return Err(HttpError::new(400, "connection closed before body was fully received")),
            Ok(n) => offset += n,
            Err(e) => return Err(HttpError::new(400, format!("reading body: {e}"))),
        }
    }
    Ok(body)
}

fn drain_body(reader: &mut BufReader<TcpStream>, len: usize) {
    let mut remaining = len;
    let mut buf = [0u8; 8192];
    while remaining > 0 {
        let take = remaining.min(buf.len());
        match reader.read(&mut buf[..take]) {
            Ok(0) | Err(_) => break,
            Ok(n) => remaining -= n,
        }
    }
}

fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> Result<Vec<u8>, HttpError> {
    let mut body: Vec<u8> = Vec::new();
    // Chunk-size/trailer lines go through the same bounded reader (fresh
    // budget for the framing lines) so they cannot allocate unboundedly.
    let mut budget = MAX_HEADER_BYTES;
    loop {
        let Some(line) = read_line_bounded(reader, &mut budget)? else {
            return Err(HttpError::new(400, "connection closed inside chunked body"));
        };
        let size_str = line.trim().split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| HttpError::new(400, format!("invalid chunk size '{size_str}'")))?;
        if size == 0 {
            // consume trailer lines up to the blank line
            loop {
                match read_line_bounded(reader, &mut budget)? {
                    None => break,
                    Some(trailer) => {
                        if trailer.trim().is_empty() {
                            break;
                        }
                    }
                }
            }
            break;
        }
        // Checked arithmetic: `body.len() + size` with a hostile size like
        // 0xffff_ffff_ffff_ffff must fail cleanly (413), never overflow.
        let Some(new_len) = body.len().checked_add(size) else {
            return Err(HttpError::new(413, "chunk size overflow"));
        };
        if new_len > MAX_BODY_BYTES {
            return Err(HttpError::new(413, format!("request body exceeds {MAX_BODY_BYTES} byte limit")));
        }
        let chunk = read_exact_capped(reader, size)?;
        body.extend_from_slice(&chunk);
        // trailing CRLF after each chunk
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    Ok(body)
}

fn write_response(writer: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        status_text(status),
        body.len()
    );
    writer.write_all(head.as_bytes())?;
    writer.write_all(body)?;
    writer.flush()
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn json_bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_else(|_| b"{\"error\":\"serialization failed\"}".to_vec())
}

fn error_json(status: u16, message: &str) -> (u16, &'static str, Vec<u8>) {
    (status, "application/json", json_bytes(&serde_json::json!({"error": message})))
}

fn split_query(raw: &str) -> (String, BTreeMap<String, String>) {
    let (path, query) = match raw.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw.to_string(), String::new()),
    };
    let mut map = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(url_decode(k), url_decode(v));
        } else {
            map.insert(url_decode(pair), String::new());
        }
    }
    (path, map)
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------------------
// Routing
// ---------------------------------------------------------------------------

fn presented_token(req: &Request) -> Option<String> {
    req.headers
        .get("x-prospector-token")
        .cloned()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| req.query.get("token").cloned().filter(|v| !v.trim().is_empty()))
}

fn token_valid(req: &Request, shared: &Shared) -> bool {
    match &shared.token {
        None => true,
        Some(expected) => presented_token(req).is_some_and(|t| ct_token_eq(t.trim(), expected)),
    }
}

fn studio_html(mode: ShareMode, token: Option<&str>, tunnel: Option<&str>) -> Vec<u8> {
    let mode_js = serde_json::to_string(mode.name()).unwrap_or_else(|_| "\"local\"".to_string());
    let token_js = token.map_or_else(|| "\"\"".to_string(), |t| serde_json::to_string(t).unwrap_or_else(|_| "\"\"".to_string()));
    let tunnel_js = tunnel.map_or_else(|| "\"\"".to_string(), |t| serde_json::to_string(t).unwrap_or_else(|_| "\"\"".to_string()));
    let inject = format!("window.PROSPECTOR_SHARE_MODE = {mode_js}; window.PROSPECTOR_SHARE_TOKEN = {token_js}; window.PROSPECTOR_TUNNEL = {tunnel_js};");
    STUDIO_HTML.replace("/*__PROSPECTOR_SHARE__*/", &inject).into_bytes()
}

/// DNS-rebinding guard (Local mode only): the `Host` header must name
/// this loopback server — `127.0.0.1`, `localhost`, or `[::1]`, each
/// optionally with the actual bound port. Tunnel hosts are public
/// hostnames by design, so share modes are exempt (token-gated instead).
fn host_allowed(req: &Request, shared: &Shared) -> bool {
    let Some(raw) = req.headers.get("host") else {
        return false;
    };
    let v = raw.trim().to_ascii_lowercase();
    let (host, port): (String, Option<u16>) = if let Some(rest) = v.strip_prefix('[') {
        match rest.split_once(']') {
            Some((h, "")) => (h.to_string(), None),
            Some((h, tail)) => match tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok()) {
                Some(p) => (h.to_string(), Some(p)),
                None => return false,
            },
            None => return false,
        }
    } else if let Some((h, p)) = v.rsplit_once(':') {
        match p.parse::<u16>() {
            Ok(p) => (h.to_string(), Some(p)),
            Err(_) => return false,
        }
    } else {
        (v.clone(), None)
    };
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return false;
    }
    match port {
        Some(p) => p == shared.bound_port,
        None => true,
    }
}

/// CSRF guard for Local-mode POSTs: when a browser sends an `Origin`, it
/// must be exactly this server's own origin. Non-browser clients without
/// an Origin cannot be driven cross-site, so they are unaffected.
fn origin_allowed(req: &Request, shared: &Shared) -> bool {
    let Some(origin) = req.headers.get("origin") else {
        return true;
    };
    let origin = origin.trim();
    origin == format!("http://127.0.0.1:{}", shared.bound_port)
        || origin == format!("http://localhost:{}", shared.bound_port)
}

/// Every POST route consumes a JSON body; requiring an explicit JSON
/// Content-Type blocks "simple request" cross-origin form posts (CSRF)
/// that browsers would otherwise send without a preflight.
fn has_json_content_type(req: &Request) -> bool {
    req.headers
        .get("content-type")
        .is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("application/json"))
}

fn workspace_revision(shared: &Shared) -> u64 {
    shared.revision.load(Ordering::SeqCst)
}

fn tunnel_info(shared: &Shared) -> serde_json::Value {
    let active = shared.tunnel.is_some();
    serde_json::json!({
        "active": active,
        "tunnel": shared.tunnel,
        "badge": if active { "ephemeral tunnel" } else { "local loopback" },
    })
}

/// Persist the current graph (+ proposal queue snapshot) after a
/// mutation. Session-backed servers write the whole envelope
/// atomically and bump/return the revision; raw-graph servers only
/// advance the in-memory revision guard. `bump=false` persists the
/// proposal queue without invalidating a host's held revision.
///
/// LOCK DISCIPLINE (P1-A Round 3): this helper locks `shared.session`
/// internally and `std::sync::Mutex` is NON-REENTRANT — callers must
/// NEVER hold the session guard (or graph/queue guards) across a call
/// here. Holding the workspace `mutation_lock` via `lock_workspace`
/// is the expected/exclusive context. The guest-accept path once
/// deadlocked by calling this with the session guard held.
fn persist_workspace(shared: &Shared, graph: &ProspectGraph, proposals: Vec<GuestProposal>, bump: bool) -> Result<u64, String> {
    let Some(path) = &shared.state_path else {
        // In-memory session (host-started without `--out`): keep the
        // session envelope in lockstep with the atomic revision so
        // later session-endpoint bumps can never go backwards.
        if let Ok(mut guard) = shared.session.lock()
            && let Some(sess) = guard.as_mut()
        {
            sess.graph = graph.clone();
            sess.guest_proposals = proposals;
            // P1-3: cached diagnostics must never go stale across a
            // graph mutation — recompute before every persist.
            sess.diagnostics = Some(WorkspaceSolver::new().analyze(graph));
            if bump { sess.bump_revision(); }
            let rev = sess.revision;
            shared.revision.store(rev, Ordering::SeqCst);
            return Ok(rev);
        }
        if bump {
            return Ok(shared.revision.fetch_add(1, Ordering::SeqCst) + 1);
        }
        return Ok(workspace_revision(shared));
    };
    let mut guard = shared.session.lock().map_err(|_| "session lock poisoned".to_string())?;
    let Some(sess) = guard.as_mut() else {
        // P1-4: file-backed but no session yet (raw graph / pre-start
        // `--out`): graph edits still persist to the backing path as
        // a bare graph; a later session start upgrades the same path
        // to the full envelope via `persist_session_locked`.
        if bump {
            write_graph_file(path, graph)?;
            return Ok(shared.revision.fetch_add(1, Ordering::SeqCst) + 1);
        }
        return Ok(workspace_revision(shared));
    };
    sess.graph = graph.clone();
    sess.guest_proposals = proposals;
    sess.diagnostics = Some(WorkspaceSolver::new().analyze(graph));
    if bump { sess.bump_revision(); }
    let rev = sess.revision;
    write_session_file(path, sess)?;
    shared.revision.store(rev, Ordering::SeqCst);
    Ok(rev)
}

/// Reload session/graph/proposals from disk when an external writer
/// (CLI `session step`, a second server process) advanced the file.
/// Caller MUST hold `mutation_lock` (via [`lock_workspace`]). A higher
/// disk revision is adopted wholesale; an equal revision merges the
/// proposal queue disk-first (cross-process guest proposals written
/// with `bump=false` share the revision but not the queue). Lower
/// disk revisions are ignored (this process is ahead).
fn reload_from_disk(shared: &Shared) {
    let Some(path) = &shared.state_path else { return };
    let Ok((disk_graph, Some(mut disk_sess), _)) = load_workspace_file(path) else { return };
    let current = workspace_revision(shared);
    if disk_sess.revision > current {
        // P1-3: diagnostics cached on disk may predate the disk
        // graph — recompute against the reloaded graph before
        // anyone serves workspace/409 payloads from it.
        disk_sess.diagnostics = Some(WorkspaceSolver::new().analyze(&disk_graph));
        shared.has_user_session.store(true, Ordering::SeqCst);
        if let Ok(mut g) = shared.graph.lock() { *g = disk_graph; }
        if let Ok(mut s) = shared.session.lock() { *s = Some(disk_sess.clone()); }
        if let Ok(mut q) = shared.guest_proposals.lock() { *q = disk_sess.guest_proposals.clone(); }
        shared.revision.store(disk_sess.revision, Ordering::SeqCst);
    } else if disk_sess.revision == current {
        let mut merged = disk_sess.guest_proposals.clone();
        if let Ok(q) = shared.guest_proposals.lock() {
            for p in q.iter() {
                if !merged.iter().any(|x| x.id == p.id) { merged.push(p.clone()); }
            }
        }
        if let Ok(mut q) = shared.guest_proposals.lock() { *q = merged.clone(); }
        if let Ok(mut s) = shared.session.lock()
            && let Some(sess) = s.as_mut()
        {
            sess.guest_proposals = merged;
        }
    }
}

struct MutationGuard<'a> {
    _mutex: MutexGuard<'a, ()>,
    _file: StateFileLock,
}

/// THE single critical section (P0/P1-1): in-process mutex + cross-
/// process `.lock` file + disk reload, held across revision check,
/// mutation and atomic persist. Every workspace/proposal write — and
/// every disk-synced read — goes through here exactly once.
fn lock_workspace(shared: &Shared) -> Result<MutationGuard<'_>, String> {
    let mutex = shared.mutation_lock.lock().map_err(|_| "workspace lock poisoned".to_string())?;
    let file = StateFileLock::for_shared(shared);
    reload_from_disk(shared);
    Ok(MutationGuard { _mutex: mutex, _file: file })
}

/// Rate-window check (pure core of the proposal rate limiter): prune
/// timestamps older than the window, then allow+record if under limit.
fn rate_window_allows(times: &mut Vec<Instant>, now: Instant, limit: usize, window: Duration) -> bool {
    times.retain(|t| now.saturating_duration_since(*t) < window);
    if times.len() >= limit { return false; }
    times.push(now);
    true
}

fn pending_proposal_count(queue: &[GuestProposal]) -> usize {
    queue.iter().filter(|p| p.status == "pending").count()
}

/// Evict oldest DECIDED proposals until the queue is under the total
/// cap, so decided history can never permanently lock up submissions.
fn evict_oldest_decided(queue: &mut Vec<GuestProposal>) {
    while queue.len() >= MAX_TOTAL_PROPOSALS {
        match queue.iter().position(|p| p.status != "pending") {
            Some(pos) => { queue.remove(pos); }
            None => break,
        }
    }
}

fn proposals_snapshot(shared: &Shared) -> Vec<GuestProposal> {
    shared.guest_proposals.lock().map(|g| g.clone()).unwrap_or_default()
}

fn probe_card_public(card: &ProbeCard) -> serde_json::Value {
    serde_json::json!({
        "id": card.id,
        "kind": card.kind,
        "question": card.question,
        "natural_question": card.natural_question,
        "option_a_label": card.option_a_label,
        "option_b_label": card.option_b_label,
        "expanded_options": card.expanded_options,
        "target_ids": card.target_ids,
        "target_dimension": card.target_dimension,
    })
}

/// The unified workspace payload (PR #15): graph (mode-scoped) +
/// session extras — pending probes, turn history, guest proposals,
/// revision and tunnel badge — so Studio, guests, CLI and MCP all read
/// ONE revisioned session instead of diverging snapshots.
fn workspace_payload(shared: &Shared, graph: &ProspectGraph) -> serde_json::Value {
    let (pending, turns, session_value) = match shared.session.lock() {
        Ok(guard) => match &*guard {
            Some(sess) => (
                sess.pending_probes(),
                sess.turn_history.clone(),
                serde_json::to_value(sess).unwrap_or(serde_json::Value::Null),
            ),
            None => (Vec::new(), Vec::new(), serde_json::Value::Null),
        },
        Err(_) => (Vec::new(), Vec::new(), serde_json::Value::Null),
    };
    let revision = workspace_revision(shared);
    let tunnel = tunnel_info(shared);
    match shared.mode {
        ShareMode::Soka => {
            let mut v = soka_projection(graph);
            if let serde_json::Value::Object(map) = &mut v {
                map.insert("revision".to_string(), serde_json::json!(revision));
                map.insert("tunnel".to_string(), tunnel);
            }
            v
        }
        ShareMode::GrillUs => {
            let mut v = grill_us_projection(graph);
            if let serde_json::Value::Object(map) = &mut v {
                map.insert("pending_probes".to_string(), serde_json::json!(pending.iter().map(probe_card_public).collect::<Vec<_>>()));
                // Guest turn history: structure only (no host answer text).
                let turns_public: Vec<serde_json::Value> = turns.iter().map(|t| serde_json::json!({
                    "turn": t.turn, "probe_id": t.probe_id, "probe_ids": t.probe_ids, "probe_kind": t.probe_kind,
                })).collect();
                map.insert("turn_history".to_string(), serde_json::json!(turns_public));
                map.insert("revision".to_string(), serde_json::json!(revision));
                map.insert("tunnel".to_string(), tunnel);
            }
            v
        }
        ShareMode::Local | ShareMode::Canvas => {
            let graph_value = serde_json::to_value(graph).unwrap_or(serde_json::Value::Null);
            // Task 2 + P1-3: top-level diagnostics are ALWAYS a
            // fresh solver pass over the CURRENT graph (after disk
            // reload or a winning edit) — a session-cached verdict
            // can claim feasible:true over an infeasible graph.
            // Plus the frictionless-start metadata Studio v2 keys
            // its Freeform Start screen off.
            let diagnostics = serde_json::to_value(WorkspaceSolver::new().analyze(graph)).unwrap_or(serde_json::Value::Null);
            let default_format = shared.default_format.lock().map(|g| g.clone()).unwrap_or_default();
            serde_json::json!({
                "graph": graph_value,
                "session": session_value,
                "diagnostics": diagnostics,
                "pending_probes": pending,
                "turn_history": turns,
                "guest_proposals": proposals_snapshot(shared),
                "revision": revision,
                "tunnel": tunnel,
                "mode": shared.mode.name(),
                "has_user_session": shared.has_user_session.load(Ordering::SeqCst),
                "default_provider": shared.default_provider,
                "default_model": shared.default_model,
                "default_base_url": shared.default_base_url,
                "default_domain": shared.default_domain,
                "default_format": default_format,
            })
        }
    }
}

/// Validate/size-bound one guest proposal body (PR #15): non-empty
/// answer, bounded scalar fields, no unbounded free-form payloads.
fn parse_guest_proposal_body(value: &serde_json::Value, id: String, revision: u64) -> Result<GuestProposal, String> {
    let obj = value.as_object().ok_or("guest proposal must be a JSON object")?;
    let answer_raw = obj.get("answer").or_else(|| obj.get("text")).and_then(|v| v.as_str()).unwrap_or("");
    let answer = answer_raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if answer.is_empty() { return Err("guest proposal requires a non-empty 'answer'".to_string()); }
    if answer.chars().count() > 2000 { return Err("guest proposal 'answer' exceeds 2000 characters".to_string()); }
    let bounded = |key: &str, max: usize| -> Result<Option<String>, String> {
        match obj.get(key).and_then(|v| v.as_str()) {
            None => Ok(None),
            Some(s) => {
                let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
                if s.chars().count() > max { Err(format!("guest proposal '{key}' exceeds {max} characters")) } else { Ok((!s.is_empty()).then_some(s)) }
            }
        }
    };
    Ok(GuestProposal {
        id,
        probe_id: bounded("probe_id", 200)?,
        decision_id: bounded("decision_id", 200)?,
        answer,
        choice: bounded("choice", 200)?,
        proposer: bounded("proposer", 120)?,
        status: "pending".to_string(),
        submitted_at_revision: revision,
    })
}

fn route(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    let method = req.method.as_str();
    let path = req.path.as_str();
    let is_get = matches!(method, "GET" | "HEAD");

    // Brain / filesystem endpoints intentionally do not exist over HTTP.
    // In share mode they are hard-scoped 403s even with a valid token:
    // tunnel guests must never reach personal Brain data or host paths.
    if path == "/api/brain" || path.starts_with("/api/brain/") {
        if shared.mode.is_share() {
            return error_json(403, "brain data is never exposed over share links (host-local only)");
        }
        return error_json(404, "no such endpoint");
    }

    // Local-mode DNS-rebinding guard: a malicious web page resolving to
    // 127.0.0.1 must not be able to reach (or drive) this token-less
    // server. Share modes are exempt: tunnel hostnames are public by
    // design and access is gated by the capability token below.
    if shared.mode == ShareMode::Local && !host_allowed(req, shared) {
        return error_json(
            403,
            "Host header is not allowlisted for local mode (expected 127.0.0.1, localhost, or [::1])",
        );
    }

    if let Some(expected) = &shared.token {
        if let Some(rest) = path.strip_prefix("/s/") {
            let token_part = rest.split('/').next().unwrap_or("");
            if !is_get {
                return error_json(405, "method not allowed");
            }
            if ct_token_eq(token_part, expected) {
                return (200, "text/html; charset=utf-8", studio_html(shared.mode, shared.token.as_deref(), shared.tunnel.as_deref()));
            }
            return error_json(403, "invalid or missing capability token");
        }
        if path.starts_with("/api/") && !token_valid(req, shared) {
            return error_json(403, "invalid or missing capability token (send X-Prospector-Token or ?token=)");
        }
        if path == "/" && !token_valid(req, shared) {
            return error_json(403, "this share link requires a valid capability token (open /s/<token>)");
        }
    }

    // CSRF / media-type guards on every POST route: JSON Content-Type is
    // required in all modes; in Local mode a present Origin must also be
    // this server's own origin (cross-origin browser POSTs get 403).
    if method == "POST" && (matches!(path, "/api/graph" | "/api/analyze" | "/api/compile" | "/api/workspace" | "/api/guest-proposals") || path.starts_with("/api/guest-proposals/") || path.starts_with("/api/session/")) {
        if shared.mode == ShareMode::Local && !origin_allowed(req, shared) {
            return error_json(403, "cross-origin POST rejected in local mode");
        }
        if !has_json_content_type(req) {
            return error_json(415, "POST routes require Content-Type: application/json");
        }
    }

    // PR #15 proposal decisions: POST /api/guest-proposals/<id>/<accept|reject>
    // plus POST /api/guest-proposals/clear-decided (host housekeeping).
    if method == "POST" && path.starts_with("/api/guest-proposals/") {
        let rest = &path["/api/guest-proposals/".len()..];
        let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() == 1 && parts[0] == "clear-decided" {
            return post_clear_decided_proposals(shared);
        }
        if parts.len() == 2 && matches!(parts[1], "accept" | "reject") {
            return post_guest_proposal_decision(req, shared, parts[0], parts[1] == "accept");
        }
        return error_json(404, "not found");
    }

    // Task 2 host-only session lifecycle (start/step/finalize):
    // strict host guards inside the handlers (403 for grill-us/soka
    // guest tokens, Host/Origin/CSRF + JSON media-type in local mode).
    if path.starts_with("/api/session/") {
        if method != "POST" {
            return error_json(405, "method not allowed");
        }
        return post_session_endpoint(req, shared, path);
    }

    match path {
        "/" if is_get => (200, "text/html; charset=utf-8", studio_html(shared.mode, shared.token.as_deref(), shared.tunnel.as_deref())),
        "/api/health" if is_get => {
            let graph = shared.graph.lock().map(|g| g.id.clone()).unwrap_or_default();
            (
                200,
                "application/json",
                json_bytes(&serde_json::json!({
                    "ok": true,
                    "status": "ok",
                    "version": env!("CARGO_PKG_VERSION"),
                    "mode": shared.mode.name(),
                    "sharing": shared.mode.is_share(),
                    "workspace_id": graph,
                    "token_required": shared.token.is_some(),
                    "revision": workspace_revision(shared),
                    "tunnel": tunnel_info(shared),
                })),
            )
        }
        "/api/domains" if is_get => (
            200,
            "application/json",
            json_bytes(&serde_json::json!({"domains": crate::builtin_domain_packs()})),
        ),
        "/api/graph" if is_get => {
            // P0: disk-synced read (external CLI/server writes visible now).
            let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
            let graph = shared.graph.lock().map(|g| g.clone());
            match graph {
                Ok(g) => {
                    // ADR-0001 strict scoping: scoped guests receive only
                    // their projection, never the full host workspace.
                    let v = match shared.mode {
                        ShareMode::GrillUs => grill_us_projection(&g),
                        ShareMode::Soka => soka_projection(&g),
                        ShareMode::Local | ShareMode::Canvas => match serde_json::to_value(&g) {
                            Ok(v) => v,
                            Err(e) => return error_json(500, &format!("serializing graph: {e}")),
                        },
                    };
                    (200, "application/json", json_bytes(&v))
                }
                Err(_) => error_json(500, "workspace lock poisoned"),
            }
        }
        "/api/workspace" if is_get => {
            let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
            let graph = shared.graph.lock().map(|g| g.clone());
            match graph {
                Ok(g) => (200, "application/json", json_bytes(&workspace_payload(shared, &g))),
                Err(_) => error_json(500, "workspace lock poisoned"),
            }
        }
        "/api/workspace" if method == "POST" => post_workspace(req, shared),
        "/api/guest-proposals" if is_get => {
            if matches!(shared.mode, ShareMode::Local | ShareMode::Canvas) {
                let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
                (200, "application/json", json_bytes(&serde_json::json!({"guest_proposals": proposals_snapshot(shared), "revision": workspace_revision(shared)})))
            } else {
                error_json(403, "the proposal queue is host-only (facilitator review)")
            }
        }
        "/api/guest-proposals" if method == "POST" => post_guest_proposal(req, shared),
        "/api/graph" if method == "POST" => post_graph(req, shared),
        "/api/analyze" if method == "POST" => post_analyze(req, shared),
        "/api/compile" if method == "POST" => post_compile(req, shared),
        "/api/health" | "/api/domains" | "/api/graph" | "/api/analyze" | "/api/compile" | "/api/workspace" | "/api/guest-proposals" => {
            error_json(405, "method not allowed")
        }
        _ => error_json(404, "not found"),
    }
}

/// Extract a ProspectGraph from a request body: either the bare graph, a
/// `{"graph": {...}}` wrapper, or (empty body) the current workspace.
fn graph_from_body(req: &Request, shared: &Shared) -> Result<ProspectGraph, (u16, &'static str, Vec<u8>)> {
    if req.body.iter().all(|b| b.is_ascii_whitespace()) {
        return shared
            .graph
            .lock()
            .map(|g| g.clone())
            .map_err(|_| error_json(500, "workspace lock poisoned"));
    }
    let text = std::str::from_utf8(&req.body)
        .map_err(|_| error_json(400, "request body is not valid UTF-8"))?;
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| error_json(400, &format!("invalid JSON body: {e}")))?;
    graph_from_value(&value)
        .map_err(|e| error_json(400, &format!("invalid ProspectGraph: {e}")))
}

fn graph_from_value(value: &serde_json::Value) -> Result<ProspectGraph, String> {
    let candidate = if value.get("graph").is_some() && value.get("modules").is_none() {
        value.get("graph").cloned().unwrap_or(serde_json::Value::Null)
    } else {
        value.clone()
    };
    let mut graph: ProspectGraph = serde_json::from_value(candidate).map_err(|e| e.to_string())?;
    // P2-1: canonicalize any stale "<= <old>" border labels on ingest.
    for b in &mut graph.resource_borders {
        b.label = refresh_border_label(&b.label, b.ceiling, b.ceiling);
    }
    // Task 3 bidirection: canvas gestures (Lead/Park/Drop, manual
    // Rule/Check notes, Join lineage) update graph semantics first,
    // then any graph entities not yet on the board are laid out.
    sync_graph_from_board(&mut graph);
    sync_board_from_graph(&mut graph);
    Ok(graph)
}

/// Compile graph resolution: a bare graph is itself, a
/// `{"graph": {...}, "format": ...}` wrapper unwraps, and a
/// wrapper carrying only format/target (no graph) compiles the
/// SAVED workspace. Stateless either way — no lock-workspace reload,
/// no revision change, no disk write.
fn compile_graph_from_body(req: &Request, shared: &Shared) -> Result<ProspectGraph, (u16, &'static str, Vec<u8>)> {
    if req.body.iter().all(|b| b.is_ascii_whitespace()) {
        return graph_from_body(req, shared);
    }
    let text = std::str::from_utf8(&req.body).map_err(|_| error_json(400, "request body is not valid UTF-8"))?;
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| error_json(400, &format!("invalid JSON body: {e}")))?;
    if value.get("modules").is_none() && value.get("id").is_none() && (value.get("format").is_some() || value.get("target").is_some()) && value.get("graph").is_none() {
        if shared.mode == ShareMode::GrillUs {
            return Err(error_json(403, "scoped guests must submit the graph to compile explicitly; the host workspace is not exposed"));
        }
        return shared.graph.lock().map(|g| g.clone()).map_err(|_| error_json(500, "workspace lock poisoned"));
    }
    graph_from_value(&value).map_err(|e| error_json(400, &format!("invalid ProspectGraph: {e}")))
}

fn diagnostics_with_graph(graph: &ProspectGraph) -> serde_json::Value {
    let diagnostics = WorkspaceSolver::new().analyze(graph);
    let mut value = serde_json::to_value(&diagnostics).unwrap_or(serde_json::Value::Null);
    if let (serde_json::Value::Object(map), Ok(gv)) = (&mut value, serde_json::to_value(graph)) {
        map.insert("graph".to_string(), gv);
    }
    value
}

/// ADR-0001 strict guest projection for `--mode grill-us`: teammates see
/// the workspace frame, morphological dimensions, public decisions and
/// probe *choices* — never private notes, argument grounds/warrants,
/// decision rationales, scenarios, seams or journal text.
fn grill_us_projection(g: &ProspectGraph) -> serde_json::Value {
    let modules: Vec<serde_json::Value> = g
        .modules
        .iter()
        .map(|m| {
            serde_json::json!({
                "id": m.id,
                "name": m.name,
                // Empty purpose keeps the projection parseable as a
                // ProspectGraph (for analyze/compile previews) without
                // exposing the host module's private purpose text.
                "purpose": "",
                "phase": m.phase,
                "decisions": m.decisions.iter().map(|d| serde_json::json!({
                    "id": d.id,
                    "title": d.title,
                    "status": d.status,
                    "door_kind": d.door_kind,
                    "candidates": d.candidates,
                    "selected": d.selected,
                    "priority_rank": d.priority_rank,
                    "volatility_rank": d.volatility_rank,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let morphology = match &g.morphology {
        Some(field) => serde_json::json!({
            "dimensions": field.dimensions.iter().map(|d| serde_json::json!({
                "id": d.id, "label": d.label, "options": d.options,
            })).collect::<Vec<_>>(),
        }),
        None => serde_json::Value::Null,
    };
    let probe_history: Vec<serde_json::Value> = g
        .probe_history
        .iter()
        .map(|p| {
            serde_json::json!({
                "probe_id": p.probe_id,
                "target_node_ids": p.target_node_ids,
                "choice": p.choice,
                "strength": p.strength,
            })
        })
        .collect();
    serde_json::json!({
        "id": g.id,
        "title": g.title,
        "domain_id": g.domain_id,
        "vision_statement": g.vision_statement,
        "phase": g.phase,
        "mode": "grill-us",
        "modules": modules,
        "morphology": morphology,
        // Locked dimension -> option is a public commitment teammates are
        // meant to grill (and the Studio renders it in the Zwicky matrix);
        // nogoods/option-costs stay host-side.
        "morphology_commitments": { "locked": g.morphology_commitments.locked },
        "probe_history": probe_history,
    })
}

/// ADR-0001 strict guest projection for `--mode soka`: a close-other sees
/// ONLY blinded mirror prompts — decision/criteria titles and candidates,
/// alphabetically ordered with no host ranks. No selected answers,
/// rationales, arguments, morphology, scenarios, seams or other host text.
fn soka_projection(g: &ProspectGraph) -> serde_json::Value {
    // Blinded ordering: prompts carry NO priority/volatility ranks (that
    // would hand the guest the host's importance ordering) and are sorted
    // alphabetically by title so graph order leaks nothing either.
    let mut mirror_prompts: Vec<serde_json::Value> = g
        .modules
        .iter()
        .flat_map(|m| {
            m.decisions.iter().map(move |d| {
                serde_json::json!({
                    "decision_id": d.id,
                    "title": d.title,
                    "module_id": m.id,
                    "module_name": m.name,
                    "status": d.status,
                    "candidates": d.candidates,
                })
            })
        })
        .collect();
    fn field_str<'a>(v: &'a serde_json::Value, field: &str) -> &'a str {
        v.get(field).and_then(|x| x.as_str()).unwrap_or("")
    }
    mirror_prompts.sort_by(|a, b| {
        field_str(a, "title")
            .cmp(field_str(b, "title"))
            .then_with(|| field_str(a, "module_name").cmp(field_str(b, "module_name")))
            .then_with(|| field_str(a, "decision_id").cmp(field_str(b, "decision_id")))
    });
    serde_json::json!({
        "id": g.id,
        "title": g.title,
        "domain_id": g.domain_id,
        "mode": "soka",
        "mirror_prompts": mirror_prompts,
    })
}

// ---------------------------------------------------------------------------
// Task 2 host-only session lifecycle (`/api/session/start|step|finalize`)
// ---------------------------------------------------------------------------

/// Parse a request body as a JSON object (empty body = `{}`).
fn session_json_object(req: &Request) -> Result<serde_json::Value, (u16, &'static str, Vec<u8>)> {
    if req.body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(serde_json::json!({}));
    }
    let text = std::str::from_utf8(&req.body).map_err(|_| error_json(400, "request body is not valid UTF-8"))?;
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| error_json(400, &format!("invalid JSON body: {e}")))?;
    if !value.is_object() {
        return Err(error_json(400, "session endpoints require a JSON object body"));
    }
    Ok(value)
}

fn body_string(value: &serde_json::Value, key: &str) -> Option<String> {
    value.get(key).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn body_string_list(value: &serde_json::Value, key: &str) -> Vec<String> {
    match value.get(key) {
        Some(serde_json::Value::Array(items)) => items.iter().filter_map(|i| i.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

/// Strict host-only guard for every `/api/session/*` endpoint:
/// scoped guest modes (`grill-us`/`soka` capability-token holders)
/// are always 403; local mode additionally re-checks the Host
/// allowlist + same-origin Origin (CSRF) and requires a JSON
/// Content-Type. Body size is already capped at the HTTP layer.
fn session_host_guard(req: &Request, shared: &Shared) -> Result<(), (u16, &'static str, Vec<u8>)> {
    if matches!(shared.mode, ShareMode::GrillUs | ShareMode::Soka) {
        return Err(error_json(403, "session endpoints are host-only: guest capability tokens cannot start, step, or finalize the host session"));
    }
    if shared.mode == ShareMode::Local && !host_allowed(req, shared) {
        return Err(error_json(403, "Host header is not allowlisted for local mode (expected 127.0.0.1, localhost, or [::1])"));
    }
    if shared.mode == ShareMode::Local && !origin_allowed(req, shared) {
        return Err(error_json(403, "cross-origin POST rejected in local mode"));
    }
    if !has_json_content_type(req) {
        return Err(error_json(415, "POST routes require Content-Type: application/json"));
    }
    Ok(())
}

/// Resolve provider wiring for a host session call: body overrides,
/// then session-stored values (step/finalize inherit init settings),
/// then the `serve --provider/--model/--base-url` defaults.
fn resolve_provider_request(body: &serde_json::Value, shared: &Shared, state: Option<&ElicitationSessionState>) -> crate::ProviderRequest {
    let state_provider = state.and_then(|s| (!s.provider.trim().is_empty()).then(|| s.provider.clone()));
    crate::ProviderRequest {
        provider: body_string(body, "provider").or(state_provider).or_else(|| Some(shared.default_provider.clone())),
        model: body_string(body, "model").or_else(|| state.and_then(|s| s.model.clone())).or_else(|| shared.default_model.clone()),
        base_url: body_string(body, "base_url").or_else(|| state.and_then(|s| s.base_url.clone())).or_else(|| shared.default_base_url.clone()),
        api_key: body_string(body, "api_key").or_else(|| shared.default_api_key.clone()),
    }
}

fn make_host_provider(body: &serde_json::Value, shared: &Shared, state: Option<&ElicitationSessionState>, final_turn: bool) -> Result<crate::llm_bridge::LlmProvider, String> {
    let request = resolve_provider_request(body, shared, state);
    let (fallback_provider, fallback_model, fallback_base_url, fallback_tool, fallback_pointwise, fallback_thinking) = match state {
        Some(s) => (None, None, None, s.tool_calling, s.pointwise, s.thinking.clone()),
        None => (None, None, None, false, false, None),
    };
    crate::make_provider_from_request(&request, fallback_provider, fallback_model, fallback_base_url, fallback_tool, fallback_pointwise, fallback_thinking, final_turn)
}

fn conflict_workspace_response(shared: &Shared, message: &str) -> (u16, &'static str, Vec<u8>) {
    let graph = shared.graph.lock().map(|g| g.clone()).unwrap_or_else(|_| crate::sample_check_graph());
    let mut payload = workspace_payload(shared, &graph);
    if let serde_json::Value::Object(map) = &mut payload {
        map.insert("error".to_string(), serde_json::json!(message));
    } else {
        payload = serde_json::json!({"error": message, "workspace": payload});
    }
    (409, "application/json", json_bytes(&payload))
}

/// Clone the live session, synthesizing a LOCAL candidate around a
/// user-loaded raw graph when needed. Caller MUST hold the mutation
/// guard. P2-2: synthesis is NOT stored into `shared.session` here —
/// a candidate only becomes the live session when a mutation
/// actually persists (`persist_session_locked`), so a failed (502)
/// step on a raw-graph server leaves `shared.session` untouched.
fn session_snapshot_locked(shared: &Shared) -> Option<ElicitationSessionState> {
    if let Ok(guard) = shared.session.lock()
        && let Some(sess) = guard.as_ref()
    {
        return Some(sess.clone());
    }
    if !shared.has_user_session.load(Ordering::SeqCst) {
        return None;
    }
    let graph = shared.graph.lock().ok()?.clone();
    let mut sess = ElicitationSessionState::new(graph, session_goal_of(shared));
    sess.revision = workspace_revision(shared);
    Some(sess)
}

fn session_goal_of(shared: &Shared) -> String {
    shared.graph.lock().map(|g| {
        if g.vision_statement.trim().is_empty() { g.title.clone() } else { g.vision_statement.clone() }
    }).unwrap_or_default()
}

/// Persist a host session mutation. Caller MUST hold the mutation
/// guard (`lock_workspace`): writes the envelope atomically when
/// backed by a file, then syncs graph/session/proposal slots and
/// the atomic revision so every reader agrees.
fn persist_session_locked(shared: &Shared, sess: &ElicitationSessionState) -> Result<u64, String> {
    // P1-3: the persisted/live diagnostics cache always matches the
    // graph being persisted (apply_turn refreshes too; recompute
    // here so note-only and synthesized sessions cannot go stale).
    let mut refreshed = sess.clone();
    refreshed.diagnostics = Some(WorkspaceSolver::new().analyze(&refreshed.graph));
    let sess = &refreshed;
    if let Some(path) = &shared.state_path {
        write_session_file(path, sess)?;
    }
    if let Ok(mut slot) = shared.graph.lock() { *slot = sess.graph.clone(); }
    if let Ok(mut slot) = shared.session.lock() { *slot = Some(sess.clone()); }
    if let Ok(mut slot) = shared.guest_proposals.lock() { *slot = sess.guest_proposals.clone(); }
    shared.revision.store(sess.revision, Ordering::SeqCst);
    shared.has_user_session.store(true, Ordering::SeqCst);
    Ok(sess.revision)
}

fn post_session_endpoint(req: &Request, shared: &Shared, path: &str) -> (u16, &'static str, Vec<u8>) {
    if let Err(resp) = session_host_guard(req, shared) {
        return resp;
    }
    match path {
        "/api/session/start" => post_session_start(req, shared),
        "/api/session/step" => post_session_step(req, shared),
        "/api/session/finalize" => post_session_finalize(req, shared),
        _ => error_json(404, "not found"),
    }
}

/// `POST /api/session/start`: Turn-0 init shared with CLI
/// `session init` (`run_session_init_core`). The LLM completion runs
/// BEFORE the mutation lock is taken; the lock then installs the new
/// session, bumps the monotonic revision past every prior writer,
/// and persists atomically when file-backed.
fn post_session_start(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    let body = match session_json_object(req) { Ok(b) => b, Err(e) => return e };
    let Some(goal) = body_string(&body, "goal") else {
        return error_json(400, "session start requires a non-empty 'goal': describe what you are deciding in one sentence");
    };
    let format_slug: Option<String> = match body_string(&body, "format") {
        Some(raw) => match OutputFormat::parse(&raw) { Ok(f) => Some(f.slug()), Err(e) => return error_json(400, &e) },
        None => None,
    };
    let domain = body_string(&body, "domain").unwrap_or_else(|| shared.default_domain.clone());
    if let Err(e) = crate::resolve_domain_pack(&domain, None) {
        return error_json(400, &e);
    }
    let provider = match make_host_provider(&body, shared, None, false) { Ok(p) => p, Err(e) => return error_json(400, &e) };
    // P1-2: snapshot the revision under lock BEFORE the (slow) Turn-0
    // LLM call; a stale client revision 409s up front, and any writer
    // landing mid-flight is caught after re-acquiring the lock below
    // instead of being silently overwritten by this start.
    let expected_revision = body.get("revision").and_then(|v| v.as_u64());
    let start_rev = {
        let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
        let current = workspace_revision(shared);
        if let Some(exp) = expected_revision && exp != current {
            return conflict_workspace_response(shared, &format!("stale revision {exp}: workspace is at revision {current} (re-load before starting)"));
        }
        current
    };
    let mut state = match crate::run_session_init_core(&goal, &domain, &provider, None, None, None) {
        Ok(s) => s,
        Err(e) => {
            let saved_turns = shared.session.lock().map(|g| g.as_ref().map_or(0, |s| s.turn_history.len())).unwrap_or(0);
            return (502, "application/json", json_bytes(&serde_json::json!({
                "error": format!("provider '{}' failed to start the session: {e}. Your goal was not saved; check the provider is installed/authenticated (or use --provider mock) and retry.", provider.kind_name()),
                "saved_turns": saved_turns,
                "revision": workspace_revision(shared),
                "retryable": true,
            })));
        }
    };
    let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
    let current = workspace_revision(shared);
    if let Some(exp) = expected_revision && exp != current {
        return conflict_workspace_response(shared, &format!("stale revision {exp}: workspace is at revision {current} (re-load before starting)"));
    }
    if current != start_rev {
        return conflict_workspace_response(shared, &format!("workspace changed (revision {start_rev} -> {current}) while session start was running; the newer saved state was NOT overwritten — re-load and start again if intended"));
    }
    state.revision = current.saturating_add(1);
    // Gate 5 #11: persist the transcript Studio displays (goal + ONE
    // follow-up prompt) so initial adoption and reload render the same
    // single prompt instead of falling back to every pending probe.
    if state.graph.board_messages.is_empty() {
        state.graph.board_messages.push(BoardMessage { by: "me".to_string(), body: goal.clone() });
        if let Some(first) = state.pending_probes().first() {
            let prompt = probe_prompt_text(first);
            if !prompt.trim().is_empty() {
                state.graph.board_messages.push(BoardMessage { by: "guide".to_string(), body: prompt });
            }
        }
    }
    let graph = state.graph.clone();
    if let Err(e) = persist_session_locked(shared, &state) {
        return error_json(500, &format!("persisting session: {e}"));
    }
    if let Some(slug) = format_slug
        && let Ok(mut slot) = shared.default_format.lock()
    {
        *slot = Some(slug);
    }
    (200, "application/json", json_bytes(&workspace_payload(shared, &graph)))
}

/// Studio's displayed rendering of one probe (mirrors `probeText`):
/// the natural question plus any concrete option labels it omits.
fn probe_prompt_text(probe: &ProbeCard) -> String {
    let natural = probe.natural_question.as_deref().map(str::trim).filter(|q| !q.is_empty());
    let mut q = natural.unwrap_or(probe.question.trim()).to_string();
    if q.is_empty() {
        return q;
    }
    let a = probe.option_a_label.trim();
    let b = probe.option_b_label.trim();
    if !a.is_empty() && a != "Option A" && !q.contains(a) {
        q.push_str(&format!("\nA \u{2014} {a}"));
    }
    if !b.is_empty() && b != "Option B" && !q.contains(b) {
        q.push_str(&format!("\nB \u{2014} {b}"));
    }
    q
}

fn parse_ordered_check_extras(value: &serde_json::Value) -> Vec<OrderedCheck> {
    let Some(items) = value.get("ordered_checks").and_then(|v| v.as_array()) else { return Vec::new() };
    let mut out: Vec<OrderedCheck> = Vec::new();
    for item in items {
        let (label, rationale, id_hint) = match item {
            serde_json::Value::String(s) => (s.trim().to_string(), String::new(), None),
            serde_json::Value::Object(_) => (
                ["label", "title", "text"].iter().find_map(|k| item.get(*k).and_then(|v| v.as_str())).unwrap_or("").trim().to_string(),
                item.get("rationale").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
                item.get("id").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
            ),
            _ => continue,
        };
        if label.is_empty() { continue; }
        let mut id = id_hint.unwrap_or_else(|| prospector_core::elicitation::slugify(&label));
        if out.iter().any(|c| c.id == id) { id = format!("{id}-{}", out.len() + 1); }
        out.push(OrderedCheck { id, label, rationale, requires_options: Vec::new(), incompatible_options: Vec::new() });
    }
    out
}

/// Deterministic challenge probe for `Challenge me` / `Ask about this`:
/// focused on the selected board text when given, otherwise on the
/// leading idea, otherwise on the plan's governing assumption.
fn challenge_probe_for(sess: &ElicitationSessionState, focus: &[String], revision: u64) -> ProbeCard {
    let focus_clean: Vec<String> = focus.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let lead_text = sess.graph.board_nodes.iter()
        .find(|n| matches!(n.state, BoardNodeState::Lead) && !n.text.trim().is_empty())
        .or_else(|| sess.graph.board_nodes.iter().find(|n| matches!(n.state, BoardNodeState::Open) && !n.text.trim().is_empty()))
        .map(|n| n.text.trim().to_string());
    let (question, target_text) = if focus_clean.len() >= 2 {
        (format!("What would make you switch from \u{201c}{}\u{201d} to \u{201c}{}\u{201d} \u{2014} or prove both are still worth keeping?", focus_clean[0], focus_clean[1]), focus_clean[0].clone())
    } else if let Some(target) = focus_clean.first().cloned().or(lead_text) {
        (format!("What would have to be true for \u{201c}{target}\u{201d} to work \u{2014} and what would change your mind?"), target)
    } else {
        ("What assumption is this plan resting on \u{2014} and what would change your mind?".to_string(), String::new())
    };
    let slug = prospector_core::elicitation::slugify(&target_text);
    let slug_short: String = slug.chars().take(32).collect();
    let id = if slug_short.is_empty() {
        format!("challenge-{}-{revision}", sess.turn_history.len())
    } else {
        format!("challenge-{}-{revision}-{slug_short}", sess.turn_history.len())
    };
    let target_ids = sess.graph.board_nodes.iter()
        .find(|n| n.text.trim() == target_text)
        .map(|n| vec![n.id.clone()])
        .unwrap_or_default();
    let mut probe = ProbeCard {
        id,
        kind: ElicitationMoveKind::HiddenWarrant,
        question: question.clone(),
        rationale: "Challenge this assumption".to_string(),
        option_a_label: "Option A".to_string(),
        option_b_label: "Option B".to_string(),
        expanded_options: Vec::new(),
        natural_question: Some(question),
        target_ids,
        target_dimension: None,
        cognitive_cost: 1.0,
        solver_evidence: Vec::new(),
        eig_bits: None,
        plan_eig_bits: None,
        eig_per_cost: None,
        predicted_answers: BTreeMap::new(),
    };
    probe.sanitize();
    probe
}

/// `POST /api/session/step`: one host reply, applied immediately
/// (never via the guest-proposal queue). The LLM completion runs
/// OUTSIDE the mutation lock on a revision snapshot; the lock is
/// re-acquired to verify no other writer moved the revision, apply
/// the diff/extras, bump, and persist. Provider failure is a 502
/// with saved state completely untouched.
fn post_session_step(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    let body = match session_json_object(req) { Ok(b) => b, Err(e) => return e };
    let expected_revision = body.get("revision").and_then(|v| v.as_u64());
    let final_turn = body.get("final_turn").and_then(|v| v.as_bool()).unwrap_or(false);
    let answer_raw = body.get("answer").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let choice_raw = body.get("choice").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let effective_answer = if !answer_raw.trim().is_empty() {
        if !choice_raw.trim().is_empty() && !answer_raw.to_ascii_lowercase().contains(&choice_raw.trim().to_ascii_lowercase()) {
            format!("{answer_raw} (choice: {})", choice_raw.trim())
        } else {
            answer_raw.clone()
        }
    } else {
        choice_raw.clone()
    };
    let extras = crate::StepExtras {
        combine_options: body_string_list(&body, "combine_options"),
        merged_label: body_string(&body, "merged_label"),
        decline_borders: body_string_list(&body, "decline_borders"),
        ordered_checks: parse_ordered_check_extras(&body),
    };
    let has_extras = extras.combine_options.len() >= 2 || !extras.decline_borders.is_empty() || !extras.ordered_checks.is_empty();
    let is_challenge = body.get("challenge").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut focus = body_string_list(&body, "focus");
    focus.extend(body_string_list(&body, "focus_texts"));
    if effective_answer.trim().is_empty() && !has_extras && !is_challenge {
        return error_json(400, "session step requires an 'answer' (or 'choice', a structural combine/decline/ordered action, or a challenge request)");
    }
    // Phase 1 (under lock): revision pre-check + snapshot.
    let (snapshot, snapshot_revision) = {
        let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
        let current = workspace_revision(shared);
        if let Some(exp) = expected_revision && exp != current {
            return conflict_workspace_response(shared, &format!("stale revision {exp}: workspace is at revision {current} (re-load before stepping)"));
        }
        // Seamless board-first promotion: `session_snapshot_locked`
        // bootstraps a session directly from the live `shared.graph`
        // when `shared.session` is None but the user already created
        // or imported a board (`has_user_session == true`), preserving
        // every graph field (board nodes/edges/messages, modules,
        // limits, ordered checks). The 409 below is kept only for a
        // truly uninitialised server (`has_user_session == false`).
        let Some(mut sess) = session_snapshot_locked(shared) else {
            return conflict_workspace_response(shared, "no active session: POST /api/session/start with a goal first");
        };
        if sess.stopped && (!effective_answer.trim().is_empty() || is_challenge) {
            sess.stopped = false;
            sess.stop_reason = None;
        }
        (sess, current)
    };
    // Phase 2 (no lock held): provider completion on the snapshot.
    // A pure challenge turn (`challenge: true`, optionally focused)
    // is deterministic: it runs the solver-guided refresh in Phase 3
    // and records NO fake user claim in `turn_history`, so it needs
    // no LLM diff at all.
    let mut provider_opt: Option<crate::llm_bridge::LlmProvider> = None;
    let diff: Option<GraphDiff> = if is_challenge {
        None
    } else {
        let provider = match make_host_provider(&body, shared, Some(&snapshot), final_turn) { Ok(p) => p, Err(e) => return error_json(400, &e) };
        let prompt = crate::build_step_prompt_core(&snapshot, &effective_answer, final_turn);
        let completed = match crate::complete_step_diff_core(&provider, &snapshot, &prompt) {
            Ok(d) => Some(d),
            Err(e) => {
                return (502, "application/json", json_bytes(&serde_json::json!({
                    "error": format!("provider '{}' failed; your reply was NOT applied and no saved turns were lost ({}) saved. Retry, or use Save reply and finish to keep your words verbatim. Details: {e}", provider.kind_name(), snapshot.turn_history.len()),
                    "saved_turns": snapshot.turn_history.len(),
                    "revision": snapshot_revision,
                    "retryable": true,
                })));
            }
        };
        provider_opt = Some(provider);
        completed
    };
    // Phase 3 (under lock again): re-verify revision, apply, persist.
    let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
    let current = workspace_revision(shared);
    if let Some(exp) = expected_revision && exp != current {
        return conflict_workspace_response(shared, &format!("stale revision {exp}: workspace is at revision {current} (re-load before stepping)"));
    }
    if current != snapshot_revision {
        return conflict_workspace_response(shared, &format!("workspace changed (revision {snapshot_revision} -> {current}) while the provider was running; re-load and retry your reply"));
    }
    // P2-2: prefer the live session (proposal merges may have landed
    // at the same revision); fall back to the Phase-1 local candidate
    // only now that the LLM succeeded — `persist_session_locked`
    // below is what stores it into `shared.session`.
    let mut sess = session_snapshot_locked(shared).unwrap_or_else(|| snapshot.clone());
    sess.revision = snapshot_revision;
    if sess.stopped && (!effective_answer.trim().is_empty() || is_challenge) {
        sess.stopped = false;
        sess.stop_reason = None;
    }
    if is_challenge {
        // Challenge turn: refresh solver/EIG selection, then surface
        // one focused challenge probe. `turn_history` is untouched
        // (no fabricated user answer) and the revision bumps once
        // for the persisted challenge state.
        if let Some(challenge_diff) = &diff {
            let _ = apply_diff(&mut sess, challenge_diff);
        }
        sess.stopped = false;
        sess.stop_reason = None;
        sync_board_from_graph(&mut sess.graph);
        let _ = refresh_session(&mut sess);
        let probe = challenge_probe_for(&sess, &focus, snapshot_revision);
        sess.pending_probe = Some(probe.clone());
        sess.pending_probe_bundle = vec![probe];
        sess.stopped = false;
        sess.stop_reason = None;
        sess.bump_revision();
    } else {
        let diff = diff.expect("normal step produces a provider diff");
        let _selection = crate::apply_step_core(&mut sess, &effective_answer, diff, &extras);
        if let Some(provider) = &provider_opt {
            crate::stamp_provider(&mut sess, provider);
        }
    }
    let graph = sess.graph.clone();
    if let Err(e) = persist_session_locked(shared, &sess) {
        return error_json(500, &format!("persisting session step: {e}"));
    }
    (200, "application/json", json_bytes(&workspace_payload(shared, &graph)))
}

/// `POST /api/session/finalize`: compile the requested format
/// immediately. A `save_note` is recorded verbatim (revision-
/// guarded, atomically persisted) BEFORE compiling so the note
/// survives into the artifact; `polish: true` is best-effort — any
/// provider failure falls back to the deterministic compile with a
/// `polish_error` warning, so Finish never blocks the host.
fn post_session_finalize(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    let body = match session_json_object(req) { Ok(b) => b, Err(e) => return e };
    let format_raw = body_string(&body, "format")
        .or_else(|| req.query.get("format").cloned().filter(|s| !s.trim().is_empty()))
        .or_else(|| shared.default_format.lock().ok().and_then(|g| g.clone()))
        .unwrap_or_else(|| "decision".to_string());
    let _parsed_format = match OutputFormat::parse(&format_raw) { Ok(f) => f, Err(e) => return error_json(400, &e) };
    let polish = body.get("polish").and_then(|v| v.as_bool()).unwrap_or(false);
    let save_note = body.get("save_note").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).map(str::to_string);
    let expected_revision = body.get("revision").and_then(|v| v.as_u64());
    // Phase 1 (under lock): revision check + optional verbatim note.
    let (snapshot, snapshot_revision, note_saved) = {
        let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
        let current = workspace_revision(shared);
        if let Some(exp) = expected_revision && exp != current {
            return conflict_workspace_response(shared, &format!("stale revision {exp}: workspace is at revision {current} (re-load before finishing)"));
        }
        let mut sess_opt = session_snapshot_locked(shared);
        let mut revision = current;
        let mut note_saved = false;
        if let Some(note) = &save_note {
            // P2-1: even with NO live session (empty/raw-graph boot),
            // a save_note initializes a minimal session around the
            // current graph and records the note into it — persisted
            // via `persist_session_locked` (which also stores it into
            // `shared.session`) before `note_saved: true` is claimed.
            let sess = sess_opt.get_or_insert_with(|| {
                let graph = shared.graph.lock().map(|g| g.clone()).unwrap_or_else(|_| crate::sample_check_graph());
                let mut s = ElicitationSessionState::new(graph, session_goal_of(shared));
                s.revision = current;
                s
            });
            sess.revision = current;
            crate::record_host_note(sess, note);
            match persist_session_locked(shared, sess) {
                Ok(r) => { revision = r; note_saved = true; }
                Err(e) => return error_json(500, &format!("persisting host note: {e}")),
            }
        }
        let snapshot = match sess_opt {
            Some(s) => s,
            None => {
                let graph = shared.graph.lock().map(|g| g.clone()).unwrap_or_else(|_| crate::sample_check_graph());
                ElicitationSessionState::new(graph, String::new())
            }
        };
        (snapshot, revision, note_saved)
    };
    // Phase 2 (no lock held): deterministic compile + optional polish.
    let (compiled_format, deterministic) = match crate::compile_session_format(&snapshot, &format_raw) {
        Ok(v) => v,
        Err(e) => return error_json(400, &e),
    };
    let mut markdown = deterministic;
    let mut polished = false;
    let mut polish_error: Option<String> = None;
    if polish && compiled_format != OutputFormat::AgentBundle {
        match make_host_provider(&body, shared, Some(&snapshot), false) {
            Ok(mut provider) => {
                if provider.kind_name() == "mock" {
                    polished = false;
                } else {
                    match crate::try_polish_report(&mut provider, &snapshot, &markdown) {
                        Ok(body) => { markdown = body; polished = true; }
                        Err(e) => polish_error = Some(e),
                    }
                }
            }
            Err(e) => polish_error = Some(format!("provider unavailable: {e}")),
        }
    }
    if let Some(note) = &save_note
        && compiled_format != OutputFormat::AgentBundle
        && !markdown.contains(note.as_str())
    {
        markdown.push_str(&format!("\n\n## Host note (saved verbatim)\n\n{note}\n"));
    }
    let mut payload = serde_json::json!({
        "format": compiled_format.slug(),
        "markdown": markdown,
        "output": markdown,
        "polished": polished,
        "note_saved": note_saved,
        "revision": snapshot_revision,
    });
    if let Some(e) = polish_error
        && let serde_json::Value::Object(map) = &mut payload
    {
        map.insert("polish_error".to_string(), serde_json::json!(e));
    }
    (200, "application/json", json_bytes(&payload))
}

/// PR #15 revisioned workspace write: `POST /api/workspace` with
/// `{graph, revision}` (or a bare graph + `X-Prospector-Revision`).
/// A stale revision is a 409 — never a silent overwrite of newer work.
/// P0: revision check, mutation and persist happen inside ONE critical
/// section (mutation mutex + cross-process `.lock` + disk reload), so
/// N concurrent writers at the same revision yield exactly one 200.
fn post_workspace(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    if !shared.mode.allows_graph_mutation() {
        return error_json(403, &format!("mode '{}' is read-only: guests submit proposals via POST /api/guest-proposals instead", shared.mode.name()));
    }
    let text = match std::str::from_utf8(&req.body) {
        Ok(t) => t,
        Err(_) => return error_json(400, "request body is not valid UTF-8"),
    };
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return error_json(400, &format!("invalid JSON body: {e}")),
    };
    // Task 4 Round-2 P1-3: optional session directive on the wrapper
    // form. `"session": <object>` replaces the server session with the
    // imported envelope (its graph is overwritten with the posted,
    // board-synced graph below); `"session": null` or
    // `"reset_session": true` replaces it with a fresh empty session
    // around the posted graph (fresh board / board-only import, so a
    // previous session's turn history can never resurface on reload).
    // Absent directive = keep the current session (ordinary board edits).
    enum SessionDirective {
        Keep,
        Replace(Box<ElicitationSessionState>),
        Reset,
    }
    let (graph_value, expected, directive): (serde_json::Value, Option<u64>, SessionDirective) = if value.get("graph").is_some() && value.get("modules").is_none() {
        let exp = value.get("revision").or_else(|| value.get("expected_revision")).or_else(|| value.get("base_revision")).and_then(|v| v.as_u64());
        let directive = match value.get("session") {
            Some(serde_json::Value::Null) => SessionDirective::Reset,
            Some(sess_value) => match serde_json::from_value::<ElicitationSessionState>(sess_value.clone()) {
                Ok(sess) => SessionDirective::Replace(Box::new(sess)),
                Err(e) => return error_json(400, &format!("invalid session in workspace write: {e}")),
            },
            None if value.get("reset_session").and_then(|v| v.as_bool()).unwrap_or(false) => SessionDirective::Reset,
            None => SessionDirective::Keep,
        };
        (value.get("graph").cloned().unwrap_or(serde_json::Value::Null), exp, directive)
    } else {
        let exp = req.headers.get("x-prospector-revision").and_then(|v| v.trim().parse::<u64>().ok());
        (value.clone(), exp, SessionDirective::Keep)
    };
    let keep_proposals = value.get("keep_proposals").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut graph: ProspectGraph = match serde_json::from_value(graph_value) {
        Ok(g) => g,
        Err(e) => return error_json(400, &format!("invalid ProspectGraph: {e}")),
    };
    for b in &mut graph.resource_borders {
        b.label = refresh_border_label(&b.label, b.ceiling, b.ceiling);
    }
    // Task 3: canvas gestures land in graph semantics before the
    // workspace (and its solver diagnostics) are persisted.
    sync_graph_from_board(&mut graph);
    sync_board_from_graph(&mut graph);
    // Single critical section: disk reload -> revision check -> mutate
    // -> persist. The guard lives until this handler returns.
    let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
    let current = workspace_revision(shared);
    if let Some(exp) = expected && exp != current {
        return (409, "application/json", json_bytes(&serde_json::json!({
            "error": format!("stale revision {exp}: workspace is at revision {current} (re-load before writing)"),
            "revision": current,
        })));
    }
    {
        let mut slot = match shared.graph.lock() { Ok(g) => g, Err(_) => return error_json(500, "workspace lock poisoned") };
        *slot = graph.clone();
    }
    // Apply the session directive inside the same critical section as
    // the revision check, BEFORE persist (which syncs graph/diagnostics
    // into the session slot and bumps the revision). A Replace keeps
    // the imported turn history / pending probes verbatim (only its
    // graph is synced to the posted board); a Reset installs a fresh
    // empty session so no stale history survives. The imported/fresh
    // session revision is floored at the current revision so the
    // persist bump can never move the shared revision backwards.
    match directive {
        SessionDirective::Keep => {
            // A board written through the workspace endpoint is a
            // user board even without an explicit session directive:
            // a later session step bootstraps from it (see
            // `session_snapshot_locked`) instead of 409ing.
            shared.has_user_session.store(true, Ordering::SeqCst);
        }
        SessionDirective::Replace(boxed) => {
            let mut sess = *boxed;
            if sess.revision < current {
                sess.revision = current;
            }
            sess.graph = graph.clone();
            if let Ok(mut slot) = shared.guest_proposals.lock() {
                *slot = sess.guest_proposals.clone();
            }
            if let Ok(mut slot) = shared.session.lock() {
                *slot = Some(sess);
            }
            shared.has_user_session.store(true, Ordering::SeqCst);
        }
        SessionDirective::Reset => {
            let goal = if graph.vision_statement.trim().is_empty() {
                graph.title.clone()
            } else {
                graph.vision_statement.clone()
            };
            let mut sess = ElicitationSessionState::new(graph.clone(), goal);
            sess.revision = current;
            // Gate 5 #8: an Undo back to a session-less board keeps the
            // live guest queue (`keep_proposals`); a brand-new board
            // still starts with an empty queue.
            if keep_proposals {
                sess.guest_proposals = proposals_snapshot(shared);
            } else if let Ok(mut slot) = shared.guest_proposals.lock() {
                slot.clear();
            }
            if let Ok(mut slot) = shared.session.lock() {
                *slot = Some(sess);
            }
            shared.has_user_session.store(true, Ordering::SeqCst);
        }
    }
    let revision = match persist_workspace(shared, &graph, proposals_snapshot(shared), true) {
        Ok(r) => r,
        Err(e) => return error_json(500, &format!("persisting workspace: {e}")),
    };
    let mut payload = diagnostics_with_graph(&graph);
    if let serde_json::Value::Object(map) = &mut payload {
        map.insert("revision".to_string(), serde_json::json!(revision));
        map.insert("guest_proposals".to_string(), serde_json::json!(proposals_snapshot(shared)));
        map.insert("tunnel".to_string(), tunnel_info(shared));
        if let Ok(guard) = shared.session.lock()
            && let Some(sess) = &*guard
        {
            map.insert("pending_probes".to_string(), serde_json::json!(sess.pending_probes()));
            map.insert("turn_history".to_string(), serde_json::json!(sess.turn_history));
            map.insert("session".to_string(), serde_json::to_value(sess).unwrap_or(serde_json::Value::Null));
            map.insert("has_user_session".to_string(), serde_json::json!(true));
        }
    }
    (200, "application/json", json_bytes(&payload))
}

/// PR #15 safe guest proposal intake: token-scoped (share modes),
/// CSRF-guarded (route), size-bounded (body cap + field caps),
/// queued ONLY — host state is never mutated here.
fn post_guest_proposal(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    // P1-4: soka guests are blinded mirrors — they may NOT submit proposals.
    if shared.mode == ShareMode::Soka {
        return error_json(403, "soka guests cannot submit proposals (grill-us guests and the host may)");
    }
    let text = match std::str::from_utf8(&req.body) {
        Ok(t) => t,
        Err(_) => return error_json(400, "request body is not valid UTF-8"),
    };
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return error_json(400, &format!("invalid JSON body: {e}")),
    };
    // P0/P1-4: disk-sync first (another process's proposals are visible
    // and preserved), then rate-limit, then pending/total caps with
    // decided-eviction — all inside the single critical section.
    let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
    let rate_key = presented_token(req).unwrap_or_else(|| "local-host".to_string());
    {
        let mut rates = match shared.proposal_rate.lock() { Ok(r) => r, Err(_) => return error_json(500, "rate limiter lock poisoned") };
        let times = rates.entry(rate_key).or_default();
        if !rate_window_allows(times, Instant::now(), PROPOSAL_RATE_LIMIT, PROPOSAL_RATE_WINDOW) {
            return (429, "application/json", json_bytes(&serde_json::json!({"error": format!("guest proposal rate limit exceeded (max {} per {}s per token)", PROPOSAL_RATE_LIMIT, PROPOSAL_RATE_WINDOW.as_secs())})));
        }
    }
    let n = shared.proposal_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let id = format!("gp-{n}-{}", &mint_capability_token()[..6]);
    let proposal = match parse_guest_proposal_body(&value, id, workspace_revision(shared)) {
        Ok(p) => p,
        Err(e) => return error_json(400, &e),
    };
    {
        let mut queue = match shared.guest_proposals.lock() { Ok(q) => q, Err(_) => return error_json(500, "proposal queue lock poisoned") };
        evict_oldest_decided(&mut queue);
        if pending_proposal_count(&queue) >= MAX_PENDING_PROPOSALS {
            return error_json(409, &format!("guest proposal pending cap reached ({MAX_PENDING_PROPOSALS} pending; facilitator must accept/reject or clear decided items)"));
        }
        queue.push(proposal.clone());
    }
    // Persist the queue into the session envelope WITHOUT a revision
    // bump (the graph did not change; a host mid-edit must not 409).
    if shared.state_path.is_some()
        && let Ok(g) = shared.graph.lock().map(|g| g.clone())
    {
        let _ = persist_workspace(shared, &g, proposals_snapshot(shared), false);
    }
    (201, "application/json", json_bytes(&serde_json::json!({
        "proposal": proposal,
        "queued": true,
        "revision": workspace_revision(shared),
    })))
}

/// Free-form guest suggestion with no decision/probe target: land
/// it on the host board as a plain sticky so `Add to board` is
/// visibly true in Studio (previously such accepts vanished).
fn push_guest_proposal_board_node(graph: &mut ProspectGraph, proposal: &GuestProposal) {
    let text = proposal.answer.trim().to_string();
    if text.is_empty() { return; }
    let id = format!("guest-{}", proposal.id);
    if graph.board_nodes.iter().any(|n| n.id == id || n.text.trim().eq_ignore_ascii_case(&text)) { return; }
    let lower = text.to_ascii_lowercase();
    let kind = if text.ends_with('?') {
        BoardNodeKind::Check
    } else if lower.starts_with("must") || lower.starts_with("no ") || lower.starts_with("never") || lower.starts_with("limit") || lower.starts_with("under ") {
        BoardNodeKind::Rule
    } else {
        BoardNodeKind::Idea
    };
    let idx = graph.board_nodes.len();
    let x = (idx % 3) as f64 * 320.0;
    let mut y = (idx / 3) as f64 * 214.0;
    while graph.board_nodes.iter().any(|o| (o.x - x).abs() < 264.0 && (o.y - y).abs() < 180.0) {
        y += 214.0;
    }
    let detail = match &proposal.proposer {
        Some(who) if !who.trim().is_empty() => format!("Guest suggestion from {who}"),
        _ => "Guest suggestion".to_string(),
    };
    graph.board_nodes.push(BoardNode {
        id,
        kind,
        state: BoardNodeState::Open,
        text,
        detail,
        x,
        y,
        source_ref: None,
    });
}

fn apply_proposal_to_graph(graph: &mut ProspectGraph, proposal: &GuestProposal, pending: Option<&ProbeCard>) {
    // Decision-targeted proposals select the matched candidate.
    if let Some(decision_id) = &proposal.decision_id {
        let wanted: Vec<String> = [proposal.choice.clone(), Some(proposal.answer.clone())].into_iter().flatten().collect();
        let mut matched = false;
        for module in &mut graph.modules {
            for dec in &mut module.decisions {
                if &dec.id == decision_id
                    && let Some(cand) = wanted.iter().flat_map(|w| dec.candidates.iter().find(|c| c.eq_ignore_ascii_case(w)).cloned()).next()
                {
                    dec.selected = Some(cand);
                    dec.status = DecisionStatus::Tentative;
                    matched = true;
                }
            }
        }
        if matched {
            sync_board_from_graph(graph);
            return;
        }
    }
    // `dim=opt` structured choices lock that literal when valid.
    if let Some(choice) = &proposal.choice
        && let Some((dim, opt)) = choice.split_once('=')
        && graph.morphology.as_ref().is_some_and(|f| f.dimensions.iter().any(|d| d.id == dim && d.options.iter().any(|o| o == opt)))
    {
        graph.morphology_commitments.locked.insert(dim.to_string(), opt.to_string());
        return;
    }
    // Pending-probe proposals: classify against the probe's own sides.
    let Some(probe) = pending else {
        push_guest_proposal_board_node(graph, proposal);
        return;
    };
    let classify_text = proposal.choice.clone().unwrap_or_else(|| proposal.answer.clone());
    let choice = classify_answer_choice(&classify_text, Some(probe));
    if matches!(choice, ExpandedChoice::PreferA | ExpandedChoice::PreferB)
        && let Some(dim) = &probe.target_dimension
    {
        let side_label = if choice == ExpandedChoice::PreferA { &probe.option_a_label } else { &probe.option_b_label };
        let valid: Vec<String> = graph.morphology.as_ref()
            .and_then(|f| f.dimensions.iter().find(|d| &d.id == dim))
            .map(|d| side_label.split(" / ").map(str::trim).filter(|o| d.options.iter().any(|x| x == o)).map(str::to_string).collect())
            .unwrap_or_default();
        if valid.len() == 1 {
            graph.morphology_commitments.locked.insert(dim.clone(), valid[0].clone());
        } else if valid.len() > 1 {
            // Set-based narrowing: eliminate the unchosen side (no lock).
            if let Some(field) = &graph.morphology {
                let chosen_set: std::collections::BTreeSet<&str> = valid.iter().map(String::as_str).collect();
                if let Some(d) = field.dimensions.iter().find(|d| &d.id == dim) {
                    for opt in &d.options {
                        if !chosen_set.contains(opt.as_str()) && !valid.contains(opt) {
                            let ng = prospector_core::morphology::NaryIncompatibility {
                                options: vec![prospector_core::morphology::ChoiceRef { dimension: dim.clone(), option: opt.clone() }],
                                layer: prospector_core::morphology::ConsistencyLayer::Empirical,
                                reason: format!("Eliminated by accepted guest proposal {}", proposal.id),
                            };
                            if !graph.morphology_commitments.nogoods.contains(&ng) {
                                graph.morphology_commitments.nogoods.push(ng);
                            }
                        }
                    }
                }
            }
        }
    }
    let (depends, spike) = match choice {
        ExpandedChoice::DependsOn | ExpandedChoice::FreeformResponse => (Some(proposal.answer.clone()), None),
        ExpandedChoice::DeferToSpike => (None, Some(proposal.answer.clone())),
        _ => (None, None),
    };
    graph.probe_history.push(ProbeResponse {
        probe_id: probe.id.clone(),
        target_node_ids: probe.target_ids.clone(),
        choice,
        strength: prospector_core::elicitation::strength_for_answer(choice, &proposal.answer),
        depends_condition: depends,
        spike_question: spike,
        bucket_allocation: None,
        notes: proposal.answer.clone(),
    });
}

/// P1-4 host housekeeping: drop all decided proposals (pending stay).
fn post_clear_decided_proposals(shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    if !matches!(shared.mode, ShareMode::Local | ShareMode::Canvas) {
        return error_json(403, "only the facilitator (local/canvas host) may clear decided proposals");
    }
    let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
    let cleared = {
        let mut queue = match shared.guest_proposals.lock() { Ok(q) => q, Err(_) => return error_json(500, "proposal queue lock poisoned") };
        let before = queue.len();
        queue.retain(|p| p.status == "pending");
        before - queue.len()
    };
    if shared.state_path.is_some()
        && let Ok(g) = shared.graph.lock().map(|g| g.clone())
    {
        let _ = persist_workspace(shared, &g, proposals_snapshot(shared), false);
    }
    (200, "application/json", json_bytes(&serde_json::json!({
        "cleared": cleared,
        "guest_proposals": proposals_snapshot(shared),
        "revision": workspace_revision(shared),
    })))
}

/// The transcript event recorded with a host decision on a guest
/// proposal (mirrors Studio's `short(label, 48)` quoting).
fn proposal_decision_event(proposal: &GuestProposal, accept: bool) -> String {
    let head = if accept { "Added guest suggestion" } else { "Dismissed guest suggestion" };
    let label = proposal.answer.trim();
    if label.is_empty() {
        return head.to_string();
    }
    let shown = if label.chars().count() > 48 {
        format!("{}\u{2026}", label.chars().take(47).collect::<String>())
    } else {
        label.to_string()
    };
    format!("{head} \u{00b7} \u{201c}{shown}\u{201d}")
}

fn post_guest_proposal_decision(req: &Request, shared: &Shared, id: &str, accept: bool) -> (u16, &'static str, Vec<u8>) {
    if !matches!(shared.mode, ShareMode::Local | ShareMode::Canvas) {
        return error_json(403, "only the facilitator (local/canvas host) may accept or reject guest proposals");
    }
    // Gate 5 #1: an optional `{"revision": n}` body guards the decision
    // like every other host write (an empty body stays compatible).
    let expected_revision = if req.body.iter().all(|b| b.is_ascii_whitespace()) {
        None
    } else {
        let value: serde_json::Value = match std::str::from_utf8(&req.body).ok().and_then(|t| serde_json::from_str(t).ok()) {
            Some(v) => v,
            None => return error_json(400, "invalid JSON body"),
        };
        value.get("revision").and_then(|v| v.as_u64())
    };
    // P0: reload + decide + apply + persist in the single critical section.
    let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
    let current = workspace_revision(shared);
    if let Some(exp) = expected_revision && exp != current {
        return conflict_workspace_response(shared, &format!("stale revision {exp}: workspace is at revision {current} (re-load before deciding)"));
    }
    let proposal = {
        let mut queue = match shared.guest_proposals.lock() { Ok(q) => q, Err(_) => return error_json(500, "proposal queue lock poisoned") };
        let Some(p) = queue.iter_mut().find(|p| p.id == id) else {
            return error_json(404, &format!("unknown guest proposal '{id}'"));
        };
        if p.status != "pending" {
            return error_json(409, &format!("guest proposal '{id}' already decided ({})", p.status));
        }
        p.status = if accept { "accepted".to_string() } else { "rejected".to_string() };
        p.clone()
    };
    // Accept: snapshot the pending probe (if this proposal answers it),
    // apply deterministically, record the turn in the session. Reject:
    // the card set is untouched. Either way the decision event joins the
    // saved transcript and persists atomically with ONE revision bump.
    let pending_snapshot: Option<ProbeCard> = if accept {
        let guard = shared.session.lock().ok();
        guard.and_then(|g| g.as_ref().and_then(|s| {
            s.pending_probes().into_iter().find(|p| proposal.probe_id.as_deref() == Some(&p.id))
        }))
    } else {
        None
    };
    let mut graph = match shared.graph.lock() { Ok(g) => g.clone(), Err(_) => return error_json(500, "workspace lock poisoned") };
    if accept {
        apply_proposal_to_graph(&mut graph, &proposal, pending_snapshot.as_ref());
    }
    graph.board_messages.push(BoardMessage { by: "event".to_string(), body: proposal_decision_event(&proposal, accept) });
    {
        let mut slot = match shared.graph.lock() { Ok(g) => g, Err(_) => return error_json(500, "workspace lock poisoned") };
        *slot = graph.clone();
    }
    let snapshot = proposals_snapshot(shared);
    // P1-A deadlock fix: never call `persist_workspace` while holding
    // the session guard — it re-locks `shared.session` internally.
    // Session presence is stable here (this handler holds
    // `mutation_lock` and every session-slot writer runs under it),
    // so check presence guard-free, mutate under ONE guard when a
    // session exists, drop that guard, and only then fall back to
    // `persist_workspace` for the no-session arm.
    let has_session = shared.session.lock().map(|g| g.is_some()).unwrap_or(false);
    let revision = if shared.state_path.is_some() && has_session {
        let mut guard = match shared.session.lock() { Ok(g) => g, Err(_) => return error_json(500, "session lock poisoned") };
        let accepted: Option<u64> = match guard.as_mut() {
            Some(sess) => {
                sess.graph = graph.clone();
                sess.guest_proposals = snapshot;
                if let Some(probe) = &pending_snapshot {
                    let classify_text = proposal.choice.clone().unwrap_or_else(|| proposal.answer.clone());
                    let choice = classify_answer_choice(&classify_text, Some(probe));
                    let observation = match (probe.kind, choice) {
                        (_, ExpandedChoice::PreferA) => Some("side_a".to_string()),
                        (_, ExpandedChoice::PreferB) => Some("side_b".to_string()),
                        _ => None,
                    };
                    let turn_no = sess.turn_history.len();
                    sess.turn_history.push(SessionTurn {
                        turn: turn_no,
                        user_answer: proposal.answer.clone(),
                        probe_id: Some(probe.id.clone()),
                        probe_ids: vec![probe.id.clone()],
                        probe_kind: Some(probe.kind),
                        observation_answer: observation,
                        diff_summary: vec![format!("guest_proposal_accepted {}", proposal.id)],
                        diagnostics_summary: vec![],
                        recommended_probe_id: None,
                    });
                    let _ = refresh_session(sess);
                }
                // P1-3: decision-targeted accepts skip refresh_session
                // — recompute so the persisted cache matches the graph.
                sess.diagnostics = Some(WorkspaceSolver::new().analyze(&graph));
                sess.bump_revision();
                let rev = sess.revision;
                match write_session_file(shared.state_path.as_deref().expect("state_path checked"), sess) {
                    Ok(()) => { shared.revision.store(rev, Ordering::SeqCst); Some(rev) }
                    Err(e) => return error_json(500, &format!("persisting accepted proposal: {e}")),
                }
            }
            None => None,
        };
        match accepted {
            Some(rev) => rev,
            None => {
                // Presence changed under us (defensive; mutation_lock
                // makes this unreachable in practice) — the guard is
                // DROPPED before persist_workspace re-locks it.
                drop(guard);
                match persist_workspace(shared, &graph, proposals_snapshot(shared), true) {
                    Ok(r) => r,
                    Err(e) => return error_json(500, &e),
                }
            }
        }
    } else if shared.state_path.is_some() {
        match persist_workspace(shared, &graph, proposals_snapshot(shared), true) {
            Ok(r) => r,
            Err(e) => return error_json(500, &e),
        }
    } else {
        match persist_workspace(shared, &graph, snapshot, true) {
            Ok(r) => r,
            Err(e) => return error_json(500, &e),
        }
    };
    let mut payload = workspace_payload(shared, &graph);
    if let serde_json::Value::Object(map) = &mut payload {
        map.insert("proposal".to_string(), serde_json::json!(proposal));
        map.insert("revision".to_string(), serde_json::json!(revision));
    }
    (200, "application/json", json_bytes(&payload))
}

fn post_graph(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    if !shared.mode.allows_graph_mutation() {
        return error_json(
            403,
            &format!(
                "mode '{}' is read-only: guests may analyze/compile a preview but cannot mutate the host workspace",
                shared.mode.name()
            ),
        );
    }
    // P0: legacy writes also run reload+mutate+persist in the single
    // critical section (disk revision is re-read before overwriting).
    let _guard = match lock_workspace(shared) { Ok(g) => g, Err(e) => return error_json(500, &e) };
    let graph = match graph_from_body(req, shared) {
        Ok(g) => g,
        Err(e) => return e,
    };
    {
        let mut slot = match shared.graph.lock() {
            Ok(g) => g,
            Err(_) => return error_json(500, "workspace lock poisoned"),
        };
        *slot = graph.clone();
    }
    // PR #15: legacy graph writes also persist into a backed state.json
    // (and advance the shared revision), so reopening it in the CLI
    // immediately reflects Studio edits.
    let revision = match persist_workspace(shared, &graph, proposals_snapshot(shared), true) {
        Ok(r) => r,
        Err(e) => return error_json(500, &format!("persisting workspace: {e}")),
    };
    let mut payload = diagnostics_with_graph(&graph);
    if let serde_json::Value::Object(map) = &mut payload {
        map.insert("revision".to_string(), serde_json::json!(revision));
    }
    (200, "application/json", json_bytes(&payload))
}

fn post_analyze(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    // Scoped guests analyze only a graph they submitted explicitly; an
    // empty body would fall back to the HOST workspace, so refuse it in
    // grill-us/soka modes (and never echo a graph back to them below).
    if matches!(shared.mode, ShareMode::GrillUs | ShareMode::Soka)
        && req.body.iter().all(|b| b.is_ascii_whitespace())
    {
        return error_json(
            403,
            "scoped guests must submit the graph to analyze explicitly; the host workspace is not exposed",
        );
    }
    let mut graph = match graph_from_body(req, shared) {
        Ok(g) => g,
        Err(e) => return e,
    };
    // Task 3 + Gate 5 #5: normalize the candidate exactly like a real
    // save (board -> graph -> board) on this private clone — stateless,
    // nothing in `shared` or on disk changes — and return that graph
    // with its diagnostics so previews count conflicts the way a commit
    // will.
    sync_graph_from_board(&mut graph);
    sync_board_from_graph(&mut graph);
    let mut value = diagnostics_with_graph(&graph);
    if matches!(shared.mode, ShareMode::GrillUs | ShareMode::Soka)
        && let serde_json::Value::Object(map) = &mut value
    {
        map.remove("graph");
    }
    (200, "application/json", json_bytes(&value))
}

fn post_compile(req: &Request, shared: &Shared) -> (u16, &'static str, Vec<u8>) {
    // ADR-0001 scoping: soka guests never compile; grill-us guests may
    // preview human formats of a graph they submitted, but never export
    // the agent bundle (checked after format resolution below) and never
    // compile the host workspace via an empty-body fallback.
    if shared.mode == ShareMode::Soka {
        return error_json(403, "soka guests see blinded mirror prompts only: compiling is host-only");
    }
    if shared.mode == ShareMode::GrillUs && req.body.iter().all(|b| b.is_ascii_whitespace()) {
        return error_json(
            403,
            "scoped guests must submit the graph to compile explicitly; the host workspace is not exposed",
        );
    }
    // Format resolution FIRST (?format= wins, then JSON body {format|target})
    // so scoped-mode blocks fire before graph parsing: a grill-us
    // agent-bundle request is refused (403) even if its body is not a
    // full ProspectGraph (e.g. it is the grill projection itself).
    let mut format_raw: Option<String> = req.query.get("format").cloned();
    if format_raw.is_none()
        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&req.body)
    {
        if let Some(f) = value.get("format").and_then(|v| v.as_str()) {
            format_raw = Some(f.to_string());
        } else if let Some(t) = value.get("target").and_then(|v| v.as_str()) {
            format_raw = Some(match t {
                "agent" => "agent-bundle".to_string(),
                other => other.to_string(),
            });
        }
    }
    let format = match OutputFormat::parse(format_raw.as_deref().unwrap_or("spec")) {
        Ok(f) => f,
        Err(e) => return error_json(400, &e),
    };
    if shared.mode == ShareMode::GrillUs && format == OutputFormat::AgentBundle {
        return error_json(
            403,
            "grill-us guests may preview human formats but cannot export the agent bundle",
        );
    }
    let graph = match compile_graph_from_body(req, shared) {
        Ok(g) => g,
        Err(e) => return e,
    };
    let (output, bundle) = if format == OutputFormat::AgentBundle {
        let bundle = compile_agent_bundle(&graph);
        let pretty = serde_json::to_string_pretty(&bundle).unwrap_or_default();
        (pretty, Some(bundle))
    } else {
        (render_output_format(&graph, &format), None)
    };
    let bundle_value = bundle
        .as_ref()
        .and_then(|b| serde_json::to_value(b).ok())
        .unwrap_or(serde_json::Value::Null);
    let payload = serde_json::json!({
        "format": format.slug(),
        "output": output,
        "text": output,
        "bundle": bundle_value,
        "diagnostics": WorkspaceSolver::new().analyze(&graph),
    });
    (200, "application/json", json_bytes(&payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_128bit_hex_and_unique() {
        let a = mint_capability_token();
        let b = mint_capability_token();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, b);
        assert!(ct_token_eq(&a, &a));
        assert!(!ct_token_eq(&a, &b));
        assert!(!ct_token_eq(&a, &a[..31]));
        assert!(!ct_token_eq("", &a));
        assert!(ct_token_eq("", ""));
    }

    #[test]
    fn share_mode_parsing_is_tolerant() {
        assert_eq!(ShareMode::parse("Grill_Us").unwrap(), ShareMode::GrillUs);
        assert_eq!(ShareMode::parse("SOKA").unwrap(), ShareMode::Soka);
        assert!(ShareMode::parse("bogus").is_err());
        assert!(!ShareMode::Soka.allows_graph_mutation());
        assert!(!ShareMode::GrillUs.allows_graph_mutation());
        assert!(ShareMode::Canvas.allows_graph_mutation());
    }

    #[test]
    fn soka_projection_is_blinded_mirror_only() {
        let g = crate::sample_check_graph();
        let v = soka_projection(&g);
        assert_eq!(v["mode"], "soka");
        let prompts = v["mirror_prompts"].as_array().expect("mirror prompts");
        assert!(!prompts.is_empty());
        for p in prompts {
            // Blinded: titles/candidates only — never selected answers, and
            // never the host's priority/volatility ranking.
            assert!(p.get("selected").is_none(), "soka prompt leaked a selection: {p}");
            assert!(p.get("rationale").is_none());
            assert!(p.get("priority_rank").is_none(), "soka prompt leaked priority_rank: {p}");
            assert!(p.get("volatility_rank").is_none(), "soka prompt leaked volatility_rank: {p}");
            assert!(p["title"].as_str().is_some_and(|t| !t.is_empty()));
        }
        let titles: Vec<&str> = prompts.iter().filter_map(|p| p["title"].as_str()).collect();
        let mut sorted = titles.clone();
        sorted.sort_unstable();
        assert_eq!(titles, sorted, "soka prompts must be alphabetical by title");
        assert!(v.get("modules").is_none());
        assert!(v.get("vision_statement").is_none());
        assert!(v.get("morphology").is_none());
    }

    #[test]
    fn grill_us_projection_keeps_locks_but_drops_private_text() {
        let g = crate::sample_check_graph();
        let v = grill_us_projection(&g);
        assert_eq!(v["mode"], "grill-us");
        assert_eq!(v["morphology_commitments"]["locked"]["radio"], "lora_915");
        let text = v.to_string();
        for private in ["rationale", "Operates reliably", "grounds", "warrant"] {
            assert!(!text.contains(private), "grill-us projection leaked '{private}': {text}");
        }
    }

    #[test]
    fn studio_html_contains_v2_board_shell_and_guest_views() {
        // Regression guard for Studio v2: the embedded UI ships the spatial
        // board shell wired to the workspace/session/compile/guest APIs,
        // with no solver jargon in the delivered page.
        for marker in ["What are you figuring out?", "+ Idea", "+ Rule", "+ To check", "Challenge me", "Finish", "guestBanner", "sticky", "/api/workspace", "/api/session/start", "/api/session/step", "/api/compile", "/api/guest-proposals"] {
            assert!(STUDIO_HTML.contains(marker), "studio HTML missing '{marker}'");
        }
        for banned in ["Zwicky matrix", "Morphological Lab", "QuickXplain", "STNU", "Possibility Space", "Commitment Space", "http://", "https://"] {
            assert!(!STUDIO_HTML.contains(banned), "studio HTML leaked '{banned}'");
        }
    }

    #[test]
    fn serve_loads_both_state_envelope_and_raw_graph_pr15() {
        let unique = format!("pr15-{}-{}", std::process::id(), &mint_capability_token()[..8]);
        let state_path = std::env::temp_dir().join(format!("prospector-{unique}-state.json"));
        let graph_path = std::env::temp_dir().join(format!("prospector-{unique}-graph.json"));
        let graph = crate::sample_check_graph();
        let mut sess = ElicitationSessionState::new(graph.clone(), "sensor goal");
        sess.revision = 3;
        std::fs::write(&state_path, serde_json::to_string(&sess).unwrap()).unwrap();
        std::fs::write(&graph_path, serde_json::to_string(&graph).unwrap()).unwrap();
        let (g1, s1, p1) = load_workspace_file(&state_path).expect("state envelope loads");
        assert_eq!(g1.id, graph.id);
        assert_eq!(s1.expect("session kept").revision, 3);
        assert_eq!(p1, Some(state_path.clone()));
        let (g2, s2, p2) = load_workspace_file(&graph_path).expect("raw graph loads");
        assert_eq!(g2.id, graph.id);
        assert!(s2.is_none() && p2.is_none());
        let _ = std::fs::remove_file(&state_path);
        let _ = std::fs::remove_file(&graph_path);
    }

    #[test]
    fn guest_proposal_body_is_bounded_pr15() {
        let ok = parse_guest_proposal_body(&serde_json::json!({"answer":"  Alpha   please  ","probe_id":"p1","choice":"Alpha"}), "gp-1".into(), 4).expect("ok proposal");
        assert_eq!(ok.answer, "Alpha please");
        assert_eq!(ok.status, "pending");
        assert_eq!(ok.submitted_at_revision, 4);
        assert!(parse_guest_proposal_body(&serde_json::json!({"answer":"  "}), "gp-2".into(), 0).is_err());
        let long = "x".repeat(2001);
        assert!(parse_guest_proposal_body(&serde_json::json!({"answer": long}), "gp-3".into(), 0).is_err());
        let long_choice = "y".repeat(201);
        assert!(parse_guest_proposal_body(&serde_json::json!({"answer":"ok","choice": long_choice}), "gp-4".into(), 0).is_err());
    }

    #[test]
    fn grill_workspace_payload_exposes_pending_probes_and_loopback_badge_pr15() {
        let graph = crate::sample_check_graph();
        let card: ProbeCard = serde_json::from_value(serde_json::json!({"id":"p1","kind":"space_splitter","question":"Which direction?"})).expect("card");
        let mut sess = ElicitationSessionState::new(graph.clone(), "goal");
        sess.revision = 7;
        sess.pending_probe = Some(card.clone());
        sess.pending_probe_bundle = vec![card];
        sess.turn_history.push(SessionTurn {
            turn: 0, user_answer: "host secret answer".to_string(), probe_id: Some("p0".to_string()),
            probe_ids: vec!["p0".to_string()], probe_kind: None, observation_answer: None,
            diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None,
        });
        let mut shared = Shared {
            graph: Mutex::new(graph.clone()), mode: ShareMode::GrillUs, token: None, bound_port: 7432,
            session: Mutex::new(Some(sess)), state_path: None, revision: AtomicU64::new(7),
            tunnel: None, proposal_counter: AtomicU64::new(0), guest_proposals: Mutex::new(vec![]), mutation_lock: Mutex::new(()), proposal_rate: Mutex::new(BTreeMap::new()),
            has_user_session: AtomicBool::new(true), default_provider: "mock".to_string(), default_model: None, default_base_url: None, default_api_key: None, default_domain: "general".to_string(), default_format: Mutex::new(None),
        };
        let payload = workspace_payload(&shared, &graph);
        assert_eq!(payload["pending_probes"].as_array().map(|a| a.len()), Some(1), "{payload}");
        assert_eq!(payload["pending_probes"][0]["question"], "Which direction?");
        assert!(payload["turn_history"][0].get("user_answer").is_none(), "grill guests must not see host answer text: {payload}");
        assert_eq!(payload["tunnel"]["badge"], "local loopback");
        assert_eq!(payload["revision"], 7);
        shared.tunnel = Some("cloudflared".to_string());
        let payload2 = workspace_payload(&shared, &graph);
        assert_eq!(payload2["tunnel"]["badge"], "ephemeral tunnel");
        assert_eq!(payload2["tunnel"]["tunnel"], "cloudflared");
    }

    #[test]
    fn proposal_rate_window_and_decided_eviction_p1_4() {
        let now = Instant::now();
        let mut times: Vec<Instant> = Vec::new();
        for _ in 0..PROPOSAL_RATE_LIMIT {
            assert!(rate_window_allows(&mut times, now, PROPOSAL_RATE_LIMIT, PROPOSAL_RATE_WINDOW));
        }
        assert!(!rate_window_allows(&mut times, now, PROPOSAL_RATE_LIMIT, PROPOSAL_RATE_WINDOW), "16th within window must be denied");
        let later = now + Duration::from_secs(61);
        assert!(rate_window_allows(&mut times, later, PROPOSAL_RATE_LIMIT, PROPOSAL_RATE_WINDOW), "window expiry reopens");
        // Eviction: oldest decided goes first; pending never evicted.
        let mk = |id: &str, status: &str| GuestProposal { id: id.to_string(), probe_id: None, decision_id: None, answer: "x".to_string(), choice: None, proposer: None, status: status.to_string(), submitted_at_revision: 0 };
        let mut queue: Vec<GuestProposal> = (0..500).map(|i| mk(&format!("gp-old-{i}"), "accepted")).collect();
        assert_eq!(pending_proposal_count(&queue), 0);
        evict_oldest_decided(&mut queue);
        assert_eq!(queue.len(), 499);
        assert!(!queue.iter().any(|p| p.id == "gp-old-0"));
        queue.push(mk("gp-pending-1", "pending"));
        evict_oldest_decided(&mut queue);
        assert!(queue.iter().any(|p| p.id == "gp-pending-1"), "pending must survive eviction");
    }

    #[test]
    fn state_file_lock_acquire_and_release_pr15_p0() {
        let unique = format!("lock-{}-{}", std::process::id(), &mint_capability_token()[..8]);
        let target = std::env::temp_dir().join(format!("prospector-{unique}-state.json"));
        let lock_path = PathBuf::from(format!("{}.lock", target.display()));
        {
            let _guard = StateFileLock::acquire(&target);
            assert!(lock_path.exists(), "lock file created");
        }
        assert!(!lock_path.exists(), "lock file removed on drop");
    }

    #[test]
    fn reload_from_disk_adopts_external_revision_and_merges_proposals_p0() {
        let unique = format!("reload-{}-{}", std::process::id(), &mint_capability_token()[..8]);
        let path = std::env::temp_dir().join(format!("prospector-{unique}-state.json"));
        let mk_shared = |sess: ElicitationSessionState, rev: u64| Shared {
            graph: Mutex::new(sess.graph.clone()), mode: ShareMode::Local, token: None, bound_port: 7432,
            session: Mutex::new(Some(sess.clone())), state_path: Some(path.clone()), revision: AtomicU64::new(rev),
            tunnel: None, proposal_counter: AtomicU64::new(0), guest_proposals: Mutex::new(sess.guest_proposals.clone()), mutation_lock: Mutex::new(()), proposal_rate: Mutex::new(BTreeMap::new()),
            has_user_session: AtomicBool::new(true), default_provider: "mock".to_string(), default_model: None, default_base_url: None, default_api_key: None, default_domain: "general".to_string(), default_format: Mutex::new(None),
        };
        // External writer advanced disk to rev 9 with a new graph+proposal.
        let mut external = ElicitationSessionState::new(crate::sample_check_graph(), "external");
        external.graph.title = "External Title".to_string();
        external.revision = 9;
        external.guest_proposals.push(GuestProposal { id: "gp-ext".to_string(), probe_id: None, decision_id: None, answer: "Beta".to_string(), choice: Some("Beta".to_string()), proposer: Some("other-process".to_string()), status: "pending".to_string(), submitted_at_revision: 9 });
        write_session_file(&path, &external).expect("write external state");
        let mut mine = ElicitationSessionState::new(crate::sample_check_graph(), "mine");
        mine.revision = 3;
        let shared = mk_shared(mine, 3);
        reload_from_disk(&shared);
        assert_eq!(workspace_revision(&shared), 9);
        assert_eq!(shared.graph.lock().unwrap().title, "External Title");
        assert_eq!(shared.guest_proposals.lock().unwrap().len(), 1);
        // Equal revision: disk proposals merge with in-memory extras.
        let shared2 = mk_shared(ElicitationSessionState::new(crate::sample_check_graph(), "same-rev"), 9);
        shared2.revision.store(9, Ordering::SeqCst);
        {
            let mut q = shared2.guest_proposals.lock().unwrap();
            q.push(GuestProposal { id: "gp-mine".to_string(), probe_id: None, decision_id: None, answer: "Alpha".to_string(), choice: None, proposer: None, status: "pending".to_string(), submitted_at_revision: 9 });
        }
        reload_from_disk(&shared2);
        let merged = shared2.guest_proposals.lock().unwrap();
        assert_eq!(merged.len(), 2, "disk + in-memory proposals merge: {merged:?}");
        assert!(merged.iter().any(|p| p.id == "gp-ext") && merged.iter().any(|p| p.id == "gp-mine"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn url_decode_handles_query_escapes() {
        assert_eq!(url_decode("a+b%20c%41"), "a b cA");
        assert_eq!(url_decode("%zz"), "%zz");
    }
}
