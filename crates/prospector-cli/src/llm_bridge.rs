//! Phase 2.1 subscription-first LLM bridge.
//!
//! Invokes the user's already-authenticated local CLIs as subprocesses
//! (`pi -p --no-session --no-tools`, `claude -p`, `codex exec`) — no extra
//! API keys, no local models. Robust JSON-block extraction tolerates prose
//! and markdown fences around the payload; on schema/parse failure exactly
//! one deterministic validate-and-repair round is attempted.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// PR #15 stderr progress tick for long LLM calls: every 5s while a
/// call is in flight, one clean line on STDERR (stdout stays pure for
/// `--json` consumers; an 84s silent turn is no longer acceptable).
/// Silent for fast calls (first tick at 5s). `PROSPECTOR_NO_PROGRESS=1`
/// disables it.
pub fn progress_message(kind: &str, elapsed_secs: u64) -> Option<String> {
    if elapsed_secs >= 5 && elapsed_secs.is_multiple_of(5) {
        Some(format!("waiting for LLM ({kind})\u{2026} {elapsed_secs}s elapsed"))
    } else {
        None
    }
}

struct ProgressGuard {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ProgressGuard {
    fn start(kind: &str) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        if std::env::var_os("PROSPECTOR_NO_PROGRESS").is_some() {
            return Self { stop, handle: None };
        }
        let stop2 = Arc::clone(&stop);
        let kind = kind.to_string();
        let handle = std::thread::spawn(move || {
            let started = Instant::now();
            let mut next_report_at: u64 = 5;
            loop {
                std::thread::sleep(Duration::from_millis(250));
                if stop2.load(Ordering::Relaxed) { break; }
                let elapsed = started.elapsed().as_secs();
                if elapsed >= next_report_at {
                    if let Some(msg) = progress_message(&kind, elapsed) {
                        eprintln!("{msg}");
                    } else {
                        eprintln!("waiting for LLM ({kind})\u{2026} {elapsed}s elapsed");
                    }
                    next_report_at = elapsed + 5;
                }
            }
        });
        Self { stop, handle: Some(handle) }
    }
}

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Resolve a CLI binary on PATH the way Windows shells do: honour PATHEXT
/// (`.EXE/.CMD/.BAT/...`) so npm shims like `pi.CMD` are found, not just
/// extensionless scripts CreateProcess cannot launch.
fn resolve_binary(name: &str) -> std::path::PathBuf {
    let mut exts: Vec<String> = Vec::new();
    if cfg!(windows) {
        if let Ok(pathext) = std::env::var("PATHEXT") {
            exts = pathext.split(';').filter(|e| !e.is_empty()).map(|e| e.to_ascii_lowercase()).collect();
        }
        if exts.is_empty() { exts = vec![".exe".to_string(), ".cmd".to_string(), ".bat".to_string(), ".com".to_string()]; }
    }
    exts.push(String::new());
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for ext in &exts {
                let cand = dir.join(format!("{name}{ext}"));
                if cand.is_file() { return cand; }
            }
        }
    }
    std::path::PathBuf::from(name)
}

fn run_resolved(resolved: &std::path::Path, args: &[String], stdin_data: Option<&str>) -> Result<std::process::Output, String> {
    let ext = resolved.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let mut command;
    if ext == "cmd" || ext == "bat" {
        // SECURITY: never route through a shell: shell metacharacters
        // (&, |, ") in prompts/answers would be parsed by the shell
        // (injection + newline truncation). Only direct node invocation
        // of the shim's JS entry is safe; anything else is a clean error
        // telling the user to install a native executable.
        match node_shim_invocation(resolved) {
            Some((node, js)) => {
                command = Command::new(node);
                command.arg(js);
            }
            None => {
                return Err(format!(
                    "refusing to invoke batch shim '{}' through a shell (prompt injection risk); \
                     install a native executable build of this CLI or a node-based (.js entry) shim",
                    resolved.display()
                ));
            }
        }
    } else {
        command = Command::new(resolved);
    }
    command.args(args);
    match stdin_data {
        None => command.output().map_err(|e| e.to_string()),
        Some(data) => {
            use std::io::Write as _;
            command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            let mut child = command.spawn().map_err(|e| e.to_string())?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(data.as_bytes());
            }
            child.wait_with_output().map_err(|e| e.to_string())
        }
    }
}

/// For .cmd/.bat shims of the form `node "%~dp0launcher.js" %*`, extract
/// (node binary, JS entry path). Handles `%~dp0` and `%dp0%` placeholders.
fn node_shim_invocation(shim: &std::path::Path) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let text = std::fs::read_to_string(shim).ok()?;
    let dir = shim.parent()?.to_path_buf();
    let mut quoted = text.split('"');
    let _first = quoted.next();
    let mut js_token: Option<String> = None;
    while let Some(token) = quoted.next() {
        if token.to_ascii_lowercase().ends_with(".js") { js_token = Some(token.to_string()); break; }
        let _ = quoted.next(); // skip the text between quoted tokens
    }
    let token = js_token.or_else(|| text.split_whitespace().find_map(|t| {
        let t = t.trim_matches('"');
        t.to_ascii_lowercase().ends_with(".js").then(|| t.to_string())
    }))?;
    // cmd.exe expands %~dp0 with a trailing separator; some shims write
    // %~dp0file.js without one, so ensure the replacement ends with one.
    let mut dir_str = dir.display().to_string();
    if !dir_str.ends_with(std::path::MAIN_SEPARATOR) { dir_str.push(std::path::MAIN_SEPARATOR); }
    let expanded = token.replace("%~dp0", &dir_str).replace("%dp0%", &dir_str);
    let js_path = if std::path::Path::new(&expanded).is_absolute() { std::path::PathBuf::from(expanded) } else { dir.join(expanded) };
    if !js_path.is_file() { return None; }
    let node = resolve_binary("node");
    if node.as_os_str().is_empty() { return None; }
    Some((node, js_path))
}

use serde::de::DeserializeOwned;

/// Which local subscription CLI (or offline mock, or OpenAI-compatible
/// HTTP endpoint) backs the bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmProviderKind {
    Pi,
    Claude,
    Codex,
    Mock,
    /// OpenAI-compatible chat-completions endpoint (llama.app /
    /// llama.cpp server, LM Studio, Ollama, or any remote
    /// `/v1/chat/completions` API). HTTP transport is a tiny std-only
    /// client in this CLI crate — never in `prospector-core`.
    OpenAiCompat { base_url: String, api_key: Option<String> },
}

fn default_openai_base_url() -> String {
    for var in ["PROSPECTOR_OPENAI_BASE_URL", "OPENAI_BASE_URL"] {
        if let Ok(v) = std::env::var(var) && !v.trim().is_empty() { return v.trim().to_string(); }
    }
    "http://localhost:8080/v1".to_string()
}

fn default_openai_api_key() -> Option<String> {
    for var in ["PROSPECTOR_OPENAI_API_KEY", "OPENAI_API_KEY"] {
        if let Ok(v) = std::env::var(var) && !v.trim().is_empty() { return Some(v.trim().to_string()); }
    }
    None
}

impl LlmProviderKind {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pi" => Ok(Self::Pi),
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "mock" => Ok(Self::Mock),
            "openai-compat" | "openai_compat" | "openai" => Ok(Self::OpenAiCompat {
                base_url: default_openai_base_url(),
                api_key: default_openai_api_key(),
            }),
            other => Err(format!("unknown provider '{other}' (expected pi|claude|codex|mock|openai-compat)")),
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pi => "pi", Self::Claude => "claude", Self::Codex => "codex", Self::Mock => "mock",
            Self::OpenAiCompat { .. } => "openai-compat",
        }
    }
}

/// A configured bridge: provider kind plus optional model override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmProvider {
    pub kind: LlmProviderKind,
    pub model: Option<String>,
    /// Native OpenAI `tools`/`tool_calls` enabled (`--tool-calling` or
    /// `PROSPECTOR_TOOL_CALLING=1`). Only affects the openai-compat
    /// transport; tool_calls in a response are handled automatically
    /// even when this is false.
    pub tool_calling: bool,
    /// Iteration 5 pointwise 2-call micro-pipeline (openai-compat small
    /// models): Call 1 extracts state facts only, Call 2 asks questions
    /// given a fresh Rust solver brief. Enabled by `--pointwise`,
    /// `PROSPECTOR_POINTWISE=1`, or auto-detected for local/small
    /// openai-compat endpoints.
    pub pointwise: bool,
    /// Iteration 6 adaptive thinking level (`--thinking` /
    /// `PROSPECTOR_THINKING`: off|minimal|low|medium|high|xhigh|max).
    /// `None` = per-phase defaults: medium on Turn-0 framing, low on
    /// Turn-t Micro-DSL delta steps and finalize polish.
    pub thinking: Option<String>,
    /// Iteration 6 final-turn mode (`--final-turn` / `--no-questions`):
    /// extract ONLY fact lines \u{2014} no ASK generation and (pointwise)
    /// no Call-2 questioner call at all.
    pub no_questions: bool,
}

fn pointwise_env_default() -> Option<bool> {
    std::env::var("PROSPECTOR_POINTWISE").ok().map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

/// Auto-pointwise for openai-compat: local loopback endpoints and
/// known small-model ids get the 2-call pipeline; remote/large models
/// keep the single-call path unless explicitly enabled.
fn pointwise_auto(kind: &LlmProviderKind, model: Option<&str>) -> bool {
    if let Some(v) = pointwise_env_default() { return v; }
    let LlmProviderKind::OpenAiCompat { base_url, .. } = kind else { return false };
    let local = base_url.contains("127.0.0.1") || base_url.contains("localhost") || base_url.contains("::1");
    if local { return true; }
    let m = model.unwrap_or_default().to_ascii_lowercase();
    // Parameter-size pattern only (no hardcoded vendor/model names):
    // a token like `1.7b` / `0.9b` with size <= 2B marks a small model.
    m.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .filter_map(|tok| tok.strip_suffix('b'))
        .filter_map(|num| num.parse::<f64>().ok())
        .any(|size| size > 0.0 && size <= 2.0)
}

fn tool_calling_env_default() -> bool {
    std::env::var("PROSPECTOR_TOOL_CALLING")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
}

/// Native OpenAI tool definitions for Elicitation v3 (openai-compat only).
/// Seven tiny 1-2 argument tools mapping 1:1 onto Micro-DSL directives /
/// [`AtomicFacts`] fields; sent only when `--tool-calling` is enabled.
pub fn atomic_tool_definitions() -> serde_json::Value {
    fn tool(name: &str, description: &str, properties: serde_json::Value, required: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "type": "function",
            "function": {
                "name": name,
                "description": description,
                "parameters": {
                    "type": "object",
                    "properties": properties,
                    "required": required,
                    "additionalProperties": false,
                },
            },
        })
    }
    serde_json::json!([
        tool("add_archetype", "Add one concrete end-to-end archetype option.", serde_json::json!({
            "name": {"type": "string", "description": "Concrete archetype name"},
            "description": {"type": "string", "description": "How it works and its core tradeoff"}
        }), &["name", "description"]),
        tool("add_veto", "Add one non-negotiable requirement or hard constraint.", serde_json::json!({
            "text": {"type": "string", "description": "The veto in one plain sentence"}
        }), &["text"]),
        tool("set_cap", "Set one numeric cap. cap format: <num> <unit> HARD or SOFT.", serde_json::json!({
            "metric": {"type": "string", "description": "Metric being capped, e.g. unit BOM or pilot deadline"},
            "cap": {"type": "string", "description": "<num> <unit> HARD (or SOFT)"}
        }), &["metric", "cap"]),
        tool("reject_option", "Record one candidate ruled out and why it fails.", serde_json::json!({
            "option": {"type": "string", "description": "Rejected candidate"},
            "reason": {"type": "string", "description": "Why it fails"}
        }), &["option", "reason"]),
        tool("add_warrant", "Record one unspoken assumption behind a claim.", serde_json::json!({
            "claim": {"type": "string", "description": "The claim relying on the assumption"},
            "assumption": {"type": "string", "description": "What is assumed, or what could break it"}
        }), &["claim", "assumption"]),
        tool("add_lead_time", "Record one lead/prep window. window format: <min>..<max> <unit>.", serde_json::json!({
            "task": {"type": "string", "description": "Task with the lead/prep window"},
            "window": {"type": "string", "description": "<min>..<max> <unit>"}
        }), &["task", "window"]),
        tool("add_dimension", "Add one orthogonal design dimension with 2+ options.", serde_json::json!({
            "name": {"type": "string", "description": "Dimension name"},
            "options": {"type": "string", "description": "Options separated by |"}
        }), &["name", "options"]),
        tool("add_foil", "Record one tempting candidate killed by coupled constraints.", serde_json::json!({
            "option": {"type": "string", "description": "Tempting candidate"},
            "reason": {"type": "string", "description": "Exact coupled constraints that kill it"}
        }), &["option", "reason"]),
        tool("set_option_cost", "Record one option's draw on a resource border (executable accounting). amount format: <lower>..<upper> <unit> [on <border>] or a single <num> <unit>.", serde_json::json!({
            "dimension": {"type": "string", "description": "Dimension id or name, e.g. rollout_scope"},
            "option": {"type": "string", "description": "Option name, e.g. Full rollout"},
            "amount": {"type": "string", "description": "<lower>..<upper> <unit> or <num> <unit>"},
            "border": {"type": "string", "description": "Optional border id/metric this draw books against"}
        }), &["dimension", "option", "amount"]),
        tool("add_draw", "Record one fixed component/module draw every option pays (executable accounting). amount format: <lower>..<upper> <unit> [on <border>] or a single <num> <unit>.", serde_json::json!({
            "component": {"type": "string", "description": "Fixed component or module name"},
            "amount": {"type": "string", "description": "<lower>..<upper> <unit> or <num> <unit>"},
            "border": {"type": "string", "description": "Optional border id/metric this draw books against"}
        }), &["component", "amount"]),
        tool("add_incompatibility", "Record two options that cannot co-exist (executable incompatibility).", serde_json::json!({
            "dimension_a": {"type": "string"},
            "option_a": {"type": "string"},
            "dimension_b": {"type": "string"},
            "option_b": {"type": "string"},
            "reason": {"type": "string", "description": "Why this pair cannot co-exist"}
        }), &["dimension_a", "option_a", "dimension_b", "option_b"]),
        tool("ask_user", "Ask the user one crisp high-leverage question.", serde_json::json!({
            "question": {"type": "string", "description": "One sharp natural question"}
        }), &["question"]),
    ])
}

fn clean_tool_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tool_arg_str(args: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match args.get(*k) {
        Some(serde_json::Value::String(v)) => {
            let c = clean_tool_text(v);
            (!c.is_empty()).then_some(c)
        }
        Some(serde_json::Value::Number(v)) => Some(v.to_string()),
        _ => None,
    })
}

fn tool_arg_f64(args: &serde_json::Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| match args.get(*k) {
        Some(serde_json::Value::Number(v)) => v.as_f64().filter(|x| x.is_finite()),
        Some(serde_json::Value::String(v)) => v.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    })
}

fn tool_arg_bool(args: &serde_json::Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| match args.get(*k) {
        Some(serde_json::Value::Bool(b)) => Some(*b),
        Some(serde_json::Value::String(v)) => match v.trim().to_ascii_lowercase().as_str() {
            "true" | "hard" | "1" | "yes" => Some(true),
            "false" | "soft" | "0" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

fn fmt_tool_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v:.4}").trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Salvage one string field from truncated tool-argument JSON (a small
/// model cut mid-arguments): scan for `"key" : "..."`, tolerating a
/// missing closing quote at end-of-input.
fn extract_tool_arg_string(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)? + needle.len();
    let rest = raw[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let mut chars = rest.chars();
    if chars.next()? != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in chars {
        if escaped {
            out.push(match ch { 'n' => '\n', 't' => '\t', 'r' => '\r', other => other });
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            break;
        } else {
            out.push(ch);
        }
    }
    let cleaned = clean_tool_text(&out);
    (!cleaned.is_empty()).then_some(cleaned)
}

fn parse_tool_arguments(raw: &str) -> serde_json::Value {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
        return v;
    }
    const KEYS: &[&str] = &[
        "name", "description", "desc", "text", "requirement", "constraint", "veto", "metric", "cap",
        "option", "candidate", "reason", "why", "claim", "assumption", "assumes", "task", "window",
        "range", "question", "unit", "label", "title", "dimension", "dimension_a", "dimension_b",
        "option_a", "option_b", "component", "module", "border", "border_id", "on",
    ];
    let mut map = serde_json::Map::new();
    for key in KEYS {
        if let Some(v) = extract_tool_arg_string(raw, key) {
            map.entry(*key).or_insert_with(|| serde_json::Value::String(v));
        }
    }
    for key in ["value", "amount", "ceiling", "min", "minimum", "lower", "max", "maximum", "upper"] {
        if let Some(v) = extract_tool_arg_string(raw, key).and_then(|s| s.parse::<f64>().ok()) {
            map.entry(key.to_string()).or_insert_with(|| serde_json::json!(v));
        }
    }
    serde_json::Value::Object(map)
}

/// Amount text for COST/DRAW tools: an explicit amount string wins;
/// otherwise lower/upper (or a single value) + unit are composed.
/// A separate `border` argument appends ` on <border>` when the amount
/// does not already carry one.
fn tool_amount_text(args: &serde_json::Value) -> Option<String> {
    let border = tool_arg_str(args, &["border", "border_id", "on"]);
    let with_border = |amount: String| -> String {
        match &border {
            Some(b) if !amount.to_ascii_lowercase().contains(" on ") => format!("{amount} on {b}"),
            _ => amount,
        }
    };
    if let Some(amount) = tool_arg_str(args, &["amount", "cost_amount", "draw_amount"]) {
        return Some(with_border(amount));
    }
    let unit = tool_arg_str(args, &["unit"]).unwrap_or_default();
    let lo = tool_arg_f64(args, &["lower", "min", "minimum", "min_value", "lower_bound"]);
    let hi = tool_arg_f64(args, &["upper", "max", "maximum", "max_value", "upper_bound"]);
    let composed = match (lo, hi) {
        (Some(l), Some(h)) => format!("{}..{} {}", fmt_tool_number(l), fmt_tool_number(h), unit),
        (Some(v), None) | (None, Some(v)) => format!("{} {}", fmt_tool_number(v), unit),
        (None, None) => tool_arg_f64(args, &["value", "cost_value", "draw_value"]).map(|v| format!("{} {}", fmt_tool_number(v), unit))?,
    };
    Some(with_border(composed.trim().to_string()))
}

/// Convert one native tool call into one Micro-DSL directive line.
/// Argument-name aliases are tolerated (small models drift); unknown
/// tools and empty arguments yield `None`, never a panic.
pub fn tool_call_to_micro_dsl(name: &str, args: &serde_json::Value) -> Option<String> {
    let canonical = name
        .rsplit(['.', ':'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase();
    let line = match canonical.as_str() {
        "add_archetype" | "archetype" => {
            let n = tool_arg_str(args, &["name", "archetype", "title", "option", "text"]);
            let d = tool_arg_str(args, &["description", "desc", "detail", "details", "how_it_works", "tradeoff"]);
            match (n, d) {
                (Some(n), Some(_d)) if n.contains("::") => n,
                (Some(n), Some(d)) => format!("{n} :: {d}"),
                (Some(n), None) => n,
                (None, Some(d)) => d,
                (None, None) => return None,
            }
        }
        "add_veto" | "veto" | "add_constraint" | "constraint" => {
            tool_arg_str(args, &["text", "requirement", "constraint", "veto", "value", "description"])?
        }
        "set_cap" | "cap" | "add_cap" => {
            let metric = tool_arg_str(args, &["metric", "name", "label", "border"]);
            let cap = tool_arg_str(args, &["cap", "text"]);
            let unit = tool_arg_str(args, &["unit"]);
            let hard_opt = tool_arg_bool(args, &["hard", "is_hard", "hard_limit"]);
            let hard = hard_opt.unwrap_or(true);
            let marker = if hard { "HARD" } else { "SOFT" };
            let rhs = if let Some(cap) = cap {
                if let Ok(v) = cap.parse::<f64>() {
                    let unit = unit.clone().unwrap_or_else(|| "units".to_string());
                    match &metric { Some(m) => format!("{m} <= {} {unit} {marker}", fmt_tool_number(v)), None => format!("{} {unit} {marker}", fmt_tool_number(v)), }
                } else if cap.contains("<=") || metric.is_none() {
                    cap
                } else {
                    format!("{} <= {cap}", metric.clone().unwrap())
                }
            } else if let Some(v) = tool_arg_f64(args, &["value", "amount", "ceiling", "cap_value"]) {
                let unit = unit.clone().unwrap_or_else(|| "units".to_string());
                match &metric {
                    Some(m) => format!("{m} <= {} {unit} {marker}", fmt_tool_number(v)),
                    None => format!("{} {unit} {marker}", fmt_tool_number(v)),
                }
            } else {
                metric?
            };
            let rhs = rhs.trim().trim_start_matches("<=").trim();
            if rhs.is_empty() { return None; }
            // P1-4: an explicit hard argument always wins, even when the cap
            // string already carries a unit and/or the opposite marker
            // (`cap: "4 hours/week", hard: "soft"` ends with SOFT). With no
            // explicit argument, append the HARD truncation sentinel when
            // the cap string has none so the line passes P1-2 in parse_micro_dsl.
            let mut tokens: Vec<String> = rhs.split_whitespace().map(str::to_string).collect();
            let last_is_marker = tokens.last().is_some_and(|t| {
                matches!(t.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | '*' | '_' | '`')).to_ascii_uppercase().as_str(), "HARD" | "SOFT")
            });
            match hard_opt {
                Some(h) => {
                    let m = if h { "HARD" } else { "SOFT" };
                    if last_is_marker {
                        if let Some(last) = tokens.last_mut() { *last = m.to_string(); }
                    } else {
                        tokens.push(m.to_string());
                    }
                }
                None if !last_is_marker => tokens.push("HARD".to_string()),
                None => {}
            }
            tokens.join(" ")
        }
        "reject_option" | "reject" | "add_rejection" => {
            let o = tool_arg_str(args, &["option", "candidate", "name", "text"]);
            let r = tool_arg_str(args, &["reason", "why", "description"]);
            match (o, r) {
                (Some(o), Some(_r)) if o.contains("::") => o,
                (Some(o), Some(r)) => format!("{o} :: {r}"),
                (Some(o), None) => o,
                (None, Some(r)) => r,
                (None, None) => return None,
            }
        }
        "add_warrant" | "warrant" => {
            let claim = tool_arg_str(args, &["claim", "text", "warrant", "name"]);
            let assumption = tool_arg_str(args, &["assumption", "assumes", "what_could_break_it", "risk", "undercutter"]);
            match (claim, assumption) {
                (Some(c), Some(a)) => {
                    if c.contains("::") {
                        c
                    } else {
                        let a = a.strip_prefix("assumes ").unwrap_or(&a).to_string();
                        format!("{c} :: assumes {a}")
                    }
                }
                (Some(c), None) => c,
                (None, Some(a)) => a,
                (None, None) => return None,
            }
        }
        "add_lead_time" | "lead_time" | "lead" | "add_lead" => {
            let task = tool_arg_str(args, &["task", "name", "event", "text"]);
            let window = tool_arg_str(args, &["window", "range", "duration"]);
            match (task, window) {
                (Some(t), Some(w)) => format!("{t} {w}"),
                (Some(t), None) => {
                    let min = tool_arg_f64(args, &["min", "minimum", "lower", "lower_bound"]);
                    let max = tool_arg_f64(args, &["max", "maximum", "upper", "upper_bound"]);
                    let unit = tool_arg_str(args, &["unit"]).unwrap_or_default();
                    match (min, max) {
                        (Some(lo), Some(hi)) => format!("{t} {}..{} {unit}", fmt_tool_number(lo), fmt_tool_number(hi)).trim().to_string(),
                        _ => t,
                    }
                }
                (None, Some(w)) => w,
                (None, None) => return None,
            }
        }
        "add_dimension" | "dimension" | "dim" | "add_dim" => {
            let n = tool_arg_str(args, &["name", "dimension", "dim", "title", "text"]);
            let o = tool_arg_str(args, &["options", "option", "values"]);
            match (n, o) {
                (Some(n), Some(_o)) if n.contains("::") => n,
                (Some(n), Some(o)) => format!("{n} :: {o}"),
                (Some(n), None) => n,
                (None, Some(o)) => o,
                (None, None) => return None,
            }
        }
        "add_foil" | "foil" => {
            let o = tool_arg_str(args, &["option", "candidate", "name", "text"]);
            let r = tool_arg_str(args, &["reason", "why", "killing_constraints", "constraints", "description"]);
            match (o, r) {
                (Some(o), Some(_r)) if o.contains("::") => o,
                (Some(o), Some(r)) => format!("{o} :: {r}"),
                (Some(o), None) => o,
                (None, Some(r)) => r,
                (None, None) => return None,
            }
        }
        "set_option_cost" | "option_cost" | "add_cost" | "cost" => {
            let dim = tool_arg_str(args, &["dimension", "dim", "axis"])?;
            let opt = tool_arg_str(args, &["option", "value", "choice", "name"])?;
            let amount = tool_amount_text(args)?;
            format!("{dim}={opt} :: {amount}")
        }
        "add_draw" | "draw" | "fixed_draw" | "add_fixed_draw" => {
            let comp = tool_arg_str(args, &["component", "module", "name", "fixed_component", "text"])?;
            let amount = tool_amount_text(args)?;
            format!("{comp} :: {amount}")
        }
        "add_incompatibility" | "incompatibility" | "incompat" | "add_incompat" => {
            let da = tool_arg_str(args, &["dimension_a", "dim_a", "dimension", "dim"]) ?;
            let oa = tool_arg_str(args, &["option_a", "opt_a", "option", "value_a"])?;
            let db = tool_arg_str(args, &["dimension_b", "dim_b", "dimension2"])?;
            let ob = tool_arg_str(args, &["option_b", "opt_b", "value_b"])?;
            let reason = tool_arg_str(args, &["reason", "why", "description"]).unwrap_or_else(|| "incompatible".to_string());
            format!("{da}={oa} :: {db}={ob} :: {reason}")
        }
        "ask_user" | "ask" | "add_question" | "question" => {
            tool_arg_str(args, &["question", "text"])?
        }
        _ => return None,
    };
    let directive = match canonical.as_str() {
        "add_archetype" | "archetype" => "ARCHETYPE",
        "add_veto" | "veto" | "add_constraint" | "constraint" => "VETO",
        "set_cap" | "cap" | "add_cap" => "CAP",
        "reject_option" | "reject" | "add_rejection" => "REJECT",
        "add_warrant" | "warrant" => "WARRANT",
        "add_lead_time" | "lead_time" | "lead" | "add_lead" => "LEAD",
        "add_dimension" | "dimension" | "dim" | "add_dim" => "DIM",
        "add_foil" | "foil" => "FOIL",
        "set_option_cost" | "option_cost" | "add_cost" | "cost" => "COST",
        "add_draw" | "draw" | "fixed_draw" | "add_fixed_draw" => "DRAW",
        "add_incompatibility" | "incompatibility" | "incompat" | "add_incompat" => "INCOMPAT",
        _ => "ASK",
    };
    let line = clean_tool_text(&line);
    if line.is_empty() { None } else { Some(format!("{directive}: {line}")) }
}

/// Extract Micro-DSL lines from every `tool_calls` entry (plus the legacy
/// single `function_call`) in an OpenAI-compatible chat-completions
/// response value. Returns `None` when no usable tool call is present.
pub fn tool_calls_to_micro_dsl(value: &serde_json::Value) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut push_call = |call: &serde_json::Value| {
        let name = call.pointer("/function/name").and_then(|v| v.as_str())
            .or_else(|| call.get("name").and_then(|v| v.as_str()))
            .unwrap_or_default();
        if name.is_empty() {
            return;
        }
        let raw_args = call.pointer("/function/arguments").or_else(|| call.get("arguments"));
        let args = match raw_args {
            Some(serde_json::Value::String(s)) => parse_tool_arguments(s),
            Some(v @ serde_json::Value::Object(_)) => v.clone(),
            Some(_) => serde_json::Value::Object(serde_json::Map::new()),
            None => serde_json::Value::Object(serde_json::Map::new()),
        };
        if let Some(line) = tool_call_to_micro_dsl(name, &args)
            && !lines.contains(&line) {
                lines.push(line);
            }
    };
    for ptr in ["/choices/0/message/tool_calls", "/choices/0/tool_calls"] {
        if let Some(serde_json::Value::Array(calls)) = value.pointer(ptr) {
            for call in calls {
                push_call(call);
            }
        }
    }
    if let Some(call) = value.pointer("/choices/0/message/function_call") {
        push_call(call);
    }
    if lines.is_empty() { None } else { Some(lines.join("\n")) }
}

/// True when a response carries tool_calls/function_call in any known
/// shape (including malformed non-array shapes), used to distinguish
/// "tool_calls present but none usable" from "no content at all".
fn response_has_tool_calls(value: &serde_json::Value) -> bool {
    ["/choices/0/message/tool_calls", "/choices/0/tool_calls", "/choices/0/message/function_call"]
        .iter()
        .any(|ptr| value.pointer(ptr).is_some())
}

/// Valid pi `--thinking` levels (Iteration 6).
pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

fn normalize_thinking_level(raw: &str) -> Option<String> {
    let level = raw.trim().to_ascii_lowercase();
    THINKING_LEVELS.contains(&level.as_str()).then_some(level)
}

fn thinking_env_default() -> Option<String> {
    std::env::var("PROSPECTOR_THINKING").ok().and_then(|v| normalize_thinking_level(&v))
}

/// True for elicitation/extraction/finalize prompts whose facts are
/// already solved in Rust (Turn-0 framing excluded \u{2014} see
/// `thinking_level_for`): the fast no-thinking local variant applies.
fn is_fast_phase_prompt(prompt: &str) -> bool {
    prompt.contains("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS")
        || prompt.contains("POINTWISE CALL")
        || prompt.contains("You are synthesizing the FINAL specification")
        || prompt.contains("REPAIR: your previous reply had no usable elicitation facts")
}

/// Chat-completions request body; native tools are attached only when
/// `use_tools` is set (opt-in `--tool-calling`). Iteration 6: when
/// `disable_thinking` is set (local GGUF reasoning models otherwise burn
/// 8k-24k `<think>` tokens per call), the request asks the chat template
/// to skip thinking and caps generation at 2048 tokens; the transport
/// falls back to the legacy body if the server rejects the fields or
/// returns empty content.
fn openai_compat_request_body(model: &str, prompt: &str, use_tools: bool, disable_thinking: bool) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "temperature": 0.2,
        // Reasoning models (LFM3-1.7B) burn ~8-25k tokens in reasoning
        // before emitting content \u{2014} an 8192 cap starved LFM3 to
        // finish_reason=length with empty content (observed directly).
        // 24576 bounds runaways while letting reasoning finish. With
        // thinking disabled the Micro-DSL delta/final prose is short:
        // 2048 tokens is ample and 4-8x faster on local GGUF servers.
        "max_tokens": if disable_thinking { 2048 } else { 24576 },
    });
    if disable_thinking {
        body["chat_template_kwargs"] = serde_json::json!({"enable_thinking": false});
        // PR #13: llama-server native flag to disable <think> generation
        // even when the Jinja template ignores enable_thinking. Servers
        // that reject unknown fields answer HTTP 400 and the transport
        // falls back to the legacy body (both fields dropped) cleanly.
        body["reasoning_budget"] = serde_json::json!(0);
    }
    if use_tools {
        body["tools"] = atomic_tool_definitions();
        body["tool_choice"] = serde_json::Value::String("auto".to_string());
    }
    body
}

impl LlmProvider {
    pub fn new(kind_raw: &str, model: Option<String>) -> Result<Self, String> {
        Self::new_with(kind_raw, model, None, None)
    }

    /// Full constructor: `--base-url` / `--api-key` only apply to the
    /// `openai-compat` provider (defaults: `$PROSPECTOR_OPENAI_BASE_URL` /
    /// `$OPENAI_BASE_URL` or `http://localhost:8080/v1`, api key from env).
    pub fn new_with(kind_raw: &str, model: Option<String>, base_url: Option<String>, api_key: Option<String>) -> Result<Self, String> {
        let kind = LlmProviderKind::parse(kind_raw)?;
        let kind = match kind {
            LlmProviderKind::OpenAiCompat { base_url: def_base, api_key: def_key } => LlmProviderKind::OpenAiCompat {
                base_url: base_url.filter(|b| !b.trim().is_empty()).unwrap_or(def_base),
                api_key: api_key.filter(|k| !k.trim().is_empty()).or(def_key),
            },
            other => other,
        };
        let pointwise = pointwise_auto(&kind, model.as_deref());
        Ok(Self {
            kind,
            model: model.filter(|m| !m.trim().is_empty()),
            tool_calling: tool_calling_env_default(),
            pointwise,
            thinking: thinking_env_default(),
            no_questions: false,
        })
    }

    /// Builder-style opt-in/out for the pointwise 2-call pipeline.
    pub fn with_pointwise(mut self, enabled: bool) -> Self {
        self.pointwise = enabled;
        self
    }

    pub fn pointwise_enabled(&self) -> bool {
        self.pointwise && matches!(self.kind, LlmProviderKind::OpenAiCompat { .. })
    }

    /// Builder-style opt-in/out for native OpenAI tool calling.
    pub fn with_tool_calling(mut self, enabled: bool) -> Self {
        self.tool_calling = enabled;
        self
    }

    /// Builder-style explicit thinking level (validated; invalid values
    /// are ignored, leaving per-phase defaults in charge).
    pub fn with_thinking(mut self, thinking: Option<String>) -> Self {
        self.thinking = thinking.and_then(|t| normalize_thinking_level(&t));
        self
    }

    /// Builder-style final-turn mode (no question generation).
    pub fn with_no_questions(mut self, enabled: bool) -> Self {
        self.no_questions = enabled;
        self
    }

    /// Iteration 6 adaptive thinking for one prompt: an explicit
    /// `--thinking` / `PROSPECTOR_THINKING` setting wins everywhere;
    /// otherwise Turn-0 framing runs at `medium` while Turn-t delta
    /// steps, pointwise calls, repairs and finalize polish (facts
    /// already solved in Rust) run at `low`. Generic prompts get none.
    pub fn thinking_level_for(&self, prompt: &str) -> Option<String> {
        if let Some(level) = &self.thinking { return Some(level.clone()); }
        if prompt.contains("TURN_0_POSSIBILITY_ENUMERATION") && !prompt.contains("POINTWISE CALL") {
            return Some("medium".to_string());
        }
        if is_fast_phase_prompt(prompt) { return Some("low".to_string()); }
        None
    }

    /// OpenAI-compatible fast variant: thinking disabled when the
    /// effective level is off/minimal/low, or (no explicit level) for
    /// fast-phase elicitation/finalize prompts on local endpoints.
    fn openai_disable_thinking(&self, prompt: &str, base_url: &str) -> bool {
        if let Some(level) = &self.thinking {
            return matches!(level.as_str(), "off" | "minimal" | "low");
        }
        let local = base_url.contains("127.0.0.1") || base_url.contains("localhost") || base_url.contains("::1");
        local && (is_fast_phase_prompt(prompt) || prompt.contains("TURN_0_POSSIBILITY_ENUMERATION"))
    }

    pub fn kind_name(&self) -> &'static str { self.kind.as_str() }

    /// Base URL for openai-compat providers (for persisting in session state).
    pub fn base_url(&self) -> Option<String> {
        match &self.kind {
            LlmProviderKind::OpenAiCompat { base_url, .. } => Some(base_url.clone()),
            _ => None,
        }
    }

    fn command_for(&self, prompt: &str) -> Option<(String, Vec<String>)> {
        match &self.kind {
            LlmProviderKind::Mock | LlmProviderKind::OpenAiCompat { .. } => None,
            LlmProviderKind::Pi => {
                // Prompt goes over stdin (see complete()): pi -p with no
                // positional message reads the prompt from stdin, avoiding
                // Windows argv quoting of multi-line prompts entirely.
                // --no-context-files stops AGENTS.md/CLAUDE.md in the cwd
                // from poisoning bridge replies (prompts are self-contained).
                // Iteration 6: --no-skills/--no-prompt-templates stop Node
                // scanning skills/templates on every turn, and adaptive
                // --thinking (medium Turn-0, low Turn-t/finalize) cuts
                // 60-75% of per-turn wall-clock latency.
                let mut args = vec!["-p".to_string(), "--no-session".to_string(), "--no-tools".to_string(), "--no-context-files".to_string(), "--no-skills".to_string(), "--no-prompt-templates".to_string()];
                if let Some(level) = self.thinking_level_for(prompt) { args.push("--thinking".to_string()); args.push(level); }
                if let Some(m) = &self.model { args.push("--model".to_string()); args.push(m.clone()); }
                Some(("pi".to_string(), args))
            }
            LlmProviderKind::Claude => {
                let mut args = vec!["-p".to_string(), prompt.to_string()];
                if let Some(m) = &self.model { args.push("--model".to_string()); args.push(m.clone()); }
                Some(("claude".to_string(), args))
            }
            LlmProviderKind::Codex => {
                let mut args = vec!["exec".to_string()];
                if let Some(m) = &self.model { args.push("--model".to_string()); args.push(m.clone()); }
                args.push(prompt.to_string());
                Some(("codex".to_string(), args))
            }
        }
    }

    /// Run one completion and return raw stdout text.
    pub fn complete(&self, prompt: &str) -> Result<String, String> {
        if self.kind == LlmProviderKind::Mock { return Ok(mock_complete(prompt)); }
        if matches!(self.kind, LlmProviderKind::OpenAiCompat { .. }) { return self.complete_openai_compat(prompt); }
        // PR #12 P2: one transient retry (2s backoff) for subscription-CLI
        // subprocess failures (e.g. pi -p aborts) so a single abort does
        // not zero out a whole benchmark cell.
        retry_once_transient(|| self.complete_cli_once(prompt))
    }

    fn complete_cli_once(&self, prompt: &str) -> Result<String, String> {
        let (bin, args) = self.command_for(prompt).expect("non-mock command");
        let resolved = resolve_binary(&bin);
        let stdin_data = if self.kind == LlmProviderKind::Pi { Some(prompt) } else { None };
        let _progress = ProgressGuard::start(self.kind_name());
        let output = run_resolved(&resolved, &args, stdin_data)
            .map_err(|e| format!("failed to launch '{bin}' ({e}); is it installed and authenticated on PATH?"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            return Err(format!("{} failed (rc={}): {}", self.kind_name(), output.status.code().map_or("?".to_string(), |c| c.to_string()), truncate(&format!("{} {}", stderr.trim(), stdout.trim()), 2000)));
        }
        let text = stdout.trim().to_string();
        if text.is_empty() { return Err(format!("{} returned empty output", self.kind_name())); }
        if std::env::var_os("PROSPECTOR_DEBUG_LLM").is_some() {
            eprintln!("[llm:{} resolved={}] {}", self.kind_name(), resolved.display(), truncate(&text, 6000));
        }
        Ok(text)
    }

    /// One OpenAI-compatible chat completion over std-only HTTP/1.1:
    /// `POST {base_url}/chat/completions` with a single user message,
    /// response text from `choices[0].message.content`. When no `--model`
    /// was given, the first model id from `GET {base_url}/models` is used
    /// (cached per base_url). Lives ONLY in the CLI crate: core stays
    /// zero-network pure Rust.
    fn complete_openai_compat(&self, prompt: &str) -> Result<String, String> {
        self.complete_openai_compat_inner(prompt, self.tool_calling)
    }

    /// Completion used by the elicitation bridge: openai-compat goes
    /// through the tool-aware transport (tools attached only when
    /// `--tool-calling` was given; `tool_calls` in any reply are still
    /// converted automatically), every other provider via `complete`.
    fn complete_for_atomic(&self, prompt: &str) -> Result<String, String> {
        if matches!(self.kind, LlmProviderKind::OpenAiCompat { .. }) {
            self.complete_openai_compat_inner(prompt, self.tool_calling)
        } else {
            self.complete(prompt)
        }
    }

    fn complete_openai_compat_inner(&self, prompt: &str, use_tools: bool) -> Result<String, String> {
        let _progress = ProgressGuard::start("openai-compat");
        let (base_url, api_key) = match &self.kind {
            LlmProviderKind::OpenAiCompat { base_url, api_key } => (base_url.clone(), api_key.clone()),
            _ => unreachable!("complete_openai_compat on non-compat provider"),
        };
        let model = self.resolve_openai_model(&base_url, api_key.as_deref());
        // Iteration 6: try the fast no-thinking variant first (local
        // GGUF servers), then automatically fall back to the legacy
        // unbounded-reasoning body when the server rejects the extra
        // fields (HTTP error) or returns empty content. Unusable
        // tool_calls do NOT fall back \u{2014} they take the existing
        // accurate-error / repair path.
        let disable = self.openai_disable_thinking(prompt, &base_url);
        let variants: Vec<bool> = if disable { vec![true, false] } else { vec![false] };
        let mut last_err = String::new();
        for (idx, &fast) in variants.iter().enumerate() {
            match self.openai_attempt(&model, &base_url, api_key.as_deref(), prompt, use_tools, fast) {
                Ok(v) => return Ok(v),
                Err((e, retryable)) => {
                    last_err = e;
                    if !retryable || idx + 1 == variants.len() { break; }
                }
            }
        }
        Err(last_err)
    }

    fn openai_attempt(&self, model: &str, base_url: &str, api_key: Option<&str>, prompt: &str, use_tools: bool, disable_thinking: bool) -> Result<String, (String, bool)> {
        let body = openai_compat_request_body(model, prompt, use_tools, disable_thinking).to_string();
        let display = display_base_url(base_url);
        let (_status, text) = http_request("POST", base_url, "/chat/completions", api_key, Some(&body)).map_err(|e| (e, true))?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| (format!("openai-compat at {display} returned non-JSON response: {e}; body: {}", truncate(&text, 500)), true))?;
        let content = value.pointer("/choices/0/message/content")
            .and_then(|c| match c {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Array(parts) => Some(parts.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("")),
                _ => None,
            })
            .or_else(|| value.pointer("/choices/0/text").and_then(|t| t.as_str()).map(str::to_string))
            .filter(|s| !s.trim().is_empty());
        // Native tool_calls win as structured content (converted to
        // Micro-DSL lines); any prose/JSON content rides along after.
        let combined = match (tool_calls_to_micro_dsl(&value), content) {
            (Some(dsl), Some(c)) => format!("{dsl}\n{}", c.trim()),
            (Some(dsl), None) => dsl,
            (None, Some(c)) => c,
            (None, None) => {
                if response_has_tool_calls(&value) {
                    return Err((format!("openai-compat at {display} returned tool_calls but none were usable (unknown tool or malformed arguments): {}", truncate(&text, 500)), false));
                }
                return Err((format!("openai-compat at {display} returned no choices[0] content and no tool_calls: {}", truncate(&text, 500)), true));
            }
        };
        // PR #13 P1-1 finish_reason gate: a fast reply truncated at the
        // 2048 cap (`finish_reason == "length"`) whose think-stripped
        // text is empty / lacks complete directives (or <400 chars of
        // prose on finalize) is unusable -> legacy fallback. Usability
        // is judged ONLY on strip_think_spans output (tags/`{` inside
        // <think> never count), and the returned fast text is likewise
        // think-stripped so raw reasoning can never leak downstream.
        let finish_reason = value.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()).unwrap_or_default();
        let combined = if disable_thinking { strip_think_spans(&combined) } else { combined };
        if disable_thinking && !response_usable_for_elicitation(prompt, &combined) {
            return Err((format!("openai-compat at {display} fast no-thinking reply unusable after think-stripping (finish_reason={finish_reason}; template may ignore enable_thinking): {}", truncate(combined.trim(), 300)), true));
        }
        if std::env::var_os("PROSPECTOR_DEBUG_LLM").is_some() {
            eprintln!("[llm:openai-compat base={display} model={model}] {}", truncate(combined.trim(), 6000));
        }
        Ok(combined.trim().to_string())
    }

    fn resolve_openai_model(&self, base_url: &str, api_key: Option<&str>) -> String {
        if let Some(m) = &self.model { return m.clone(); }
        // Small per-process cache so model discovery runs once, not per turn.
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let key = base_url.trim_end_matches('/').to_string();
        if let Ok(guard) = cache.lock() && let Some(found) = guard.get(&key) { return found.clone(); }
        let discovered = http_request("GET", base_url, "/models", api_key, None).ok()
            .and_then(|(_, text)| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|v| v.pointer("/data/0/id").and_then(|id| id.as_str()).map(str::to_string))
            .unwrap_or_else(|| "default".to_string());
        if let Ok(mut guard) = cache.lock() { guard.insert(key, discovered.clone()); }
        discovered
    }

    /// One facts-only completion (pointwise Call 1): parse Micro-DSL or
    /// AtomicFacts JSON, with exactly one validate-and-repair round.
    fn complete_facts_only(&self, prompt: &str) -> Result<prospector_core::elicitation::AtomicFacts, String> {
        use prospector_core::elicitation::{AtomicFacts, parse_micro_dsl};
        fn parse_facts(raw: &str) -> Option<AtomicFacts> {
            if let Some(facts) = parse_micro_dsl(raw) && !facts.is_empty() { return Some(facts); }
            if let Ok(facts) = parse_json::<AtomicFacts>(raw) && !facts.is_empty() { return Some(facts); }
            None
        }
        match self.complete_for_atomic(prompt) {
            Ok(raw) => match parse_facts(&raw) {
                Some(f) => Ok(f),
                None => {
                    let repair = repair_atomic_prompt(prompt, "expected Micro-DSL fact lines only (no ASK lines)", &raw);
                    let raw2 = self.complete_for_atomic(&repair)?;
                    parse_facts(&raw2).ok_or_else(|| "pointwise extractor returned no parseable fact lines after 1 repair round".to_string())
                }
            },
            Err(e) => {
                let repair = repair_atomic_prompt(prompt, &e, "");
                let raw2 = self.complete_for_atomic(&repair).map_err(|e2| format!("pointwise extractor failed after 1 repair round: {e2} (first: {e})"))?;
                parse_facts(&raw2).ok_or_else(|| "pointwise extractor returned no parseable fact lines after 1 repair round".to_string())
            }
        }
    }

    /// Iteration 5 pointwise 2-call micro-pipeline (small local models):
    /// Call 1 emits ONLY state fact lines (ARCHETYPE/DIM/FOIL/VETO/CAP/
    /// LEAD/REJECT/WARRANT); Rust then computes a fresh 5-line solver
    /// brief on the updated graph; Call 2 emits ONLY 2 sharp ASK lines
    /// targeting the brief's #1 conflict/warrant/crux. Two short focused
    /// calls instead of one overloaded prompt (Lei & Cooper 2026).
    fn complete_atomic_or_diff_pointwise(&self, prompt: &str, graph: &prospector_core::models::ProspectGraph, state: Option<&prospector_core::elicitation::ElicitationSessionState>) -> Result<prospector_core::elicitation::GraphDiff, String> {
        use prospector_core::elicitation::{ElicitationSessionState, SessionTurn, apply_graph_diff, build_solver_brief, facts_to_diff, parse_micro_dsl};
        let extractor_prompt = pointwise_extractor_prompt(prompt);
        let mut facts = self.complete_facts_only(&extractor_prompt)?;
        facts.next_questions.clear();
        // Iteration 6 final turn: extract ONLY the final-turn facts \u{2014}
        // skip the fresh-brief + Call-2 questioner call completely.
        if self.no_questions {
            return Ok(facts_to_diff(&facts, graph));
        }
        // Fresh solver brief on the graph AFTER extraction (Rust kernel,
        // not the stale pre-answer brief embedded in the Turn-t prompt).
        // PR #12 P1-3: clone the FULL session state (turn_history,
        // confirmed_scenario_ids, asked probes) and update its graph, so
        // cruxes already asked in earlier turns are not shown as Unprobed.
        let brief = {
            let partial = facts_to_diff(&facts, graph);
            let tmp = if let Some(st) = state {
                let mut cloned = st.clone();
                let _ = apply_graph_diff(&mut cloned.graph, &partial);
                // The pending bundle was just asked this turn: record it so
                // already_asked() in the brief reflects Turn-t reality.
                if !cloned.pending_probe_bundle.is_empty() {
                    cloned.turn_history.push(SessionTurn {
                        turn: cloned.turn_history.len(), user_answer: String::new(),
                        probe_id: cloned.pending_probe.as_ref().map(|p| p.id.clone()),
                        probe_ids: cloned.pending_probe_bundle.iter().map(|p| p.id.clone()).collect(),
                        probe_kind: cloned.pending_probe.as_ref().map(|p| p.kind),
                        observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None,
                    });
                }
                cloned
            } else {
                let mut applied = graph.clone();
                let _ = apply_graph_diff(&mut applied, &partial);
                let goal = prompt.lines().find_map(|l| l.trim().strip_prefix("GOAL:")) .unwrap_or("").trim().to_string();
                ElicitationSessionState::new(applied, goal)
            };
            let diag = prospector_core::workspace_solver::WorkspaceSolver::new().analyze(&tmp.graph);
            build_solver_brief(&tmp, &diag)
        };
        let questioner_prompt = pointwise_questioner_prompt(&brief, &facts);
        let questions = match self.complete_for_atomic(&questioner_prompt) {
            Ok(raw2) => {
                if let Some(parsed) = parse_micro_dsl(&raw2) {
                    parsed.next_questions
                } else {
                    pointwise_ask_lines(&raw2)
                }
            }
            Err(_) => Vec::new(), // deterministic probes still surface cruxes
        };
        facts.next_questions = questions.into_iter().take(2).collect();
        Ok(facts_to_diff(&facts, graph))
    }

    /// Elicitation v3 bridge completion: Micro-DSL first, then AtomicFacts JSON, then legacy GraphDiff. Parse AtomicFacts (the flat
    /// 6-key schema), translate deterministically to a GraphDiff against
    /// `graph`, and return the diff. A legacy GraphDiff reply (provider
    /// ignoring the AtomicFacts prompt) is accepted as-is when non-empty.
    /// Exactly one validate-and-repair round runs when neither parse
    /// yields content; a reply that parses to an empty object is a no-op
    /// diff (session seeding / deterministic narrowing still apply),
    /// matching the previous GraphDiff `{}` behaviour.
    #[allow(dead_code)] // exercised by bridge tests; session paths use _with_state
    pub fn complete_atomic_or_diff(&self, prompt: &str, graph: &prospector_core::models::ProspectGraph) -> Result<prospector_core::elicitation::GraphDiff, String> {
        self.complete_atomic_or_diff_with_state(prompt, graph, None)
    }

    /// Like [`Self::complete_atomic_or_diff`], but pointwise Call 2 sees
    /// the FULL session state (PR #12 P1-3) when one is available.
    pub fn complete_atomic_or_diff_with_state(&self, prompt: &str, graph: &prospector_core::models::ProspectGraph, state: Option<&prospector_core::elicitation::ElicitationSessionState>) -> Result<prospector_core::elicitation::GraphDiff, String> {
        if self.pointwise_enabled() {
            return self.complete_atomic_or_diff_pointwise(prompt, graph, state);
        }
        // Iteration 6 final turn (single-call path): tell the model to
        // emit fact lines only, and strip any ASK-derived probes below.
        let owned_prompt;
        let prompt = if self.no_questions {
            owned_prompt = format!("{prompt}\nFINAL TURN OVERRIDE: emit ONLY fact delta lines (ARCHETYPE/DIM/FOIL/VETO/CAP/LEAD/REJECT/WARRANT) \u{2014} NO ASK lines at all. The interview ends after this turn.");
            &owned_prompt
        } else { prompt };
        use prospector_core::elicitation::{AtomicFacts, GraphDiff, facts_to_diff, parse_micro_dsl};
        fn nonempty_diff(d: &GraphDiff) -> bool {
            d.title.is_some() || d.vision_statement.is_some() || !d.non_goals_add.is_empty()
                || !d.dimensions_add.is_empty() || !d.incompatibilities_add.is_empty() || !d.nogoods_add.is_empty()
                || !d.option_costs_add.is_empty() || !d.locked_add.is_empty() || !d.borders_add.is_empty()
                || !d.borders_update.is_empty() || !d.modules_add.is_empty() || !d.arguments_add.is_empty()
                || !d.seams_add.is_empty() || !d.scenarios_add.is_empty() || !d.temporal_links_add.is_empty()
                || !d.hypotheses_add.is_empty() || d.hypotheses_replace.as_ref().is_some_and(|h| !h.is_empty())
                || !d.probes.is_empty() || !d.notes.is_empty()
        }
        fn attempt(raw: &str, graph: &prospector_core::models::ProspectGraph) -> Result<Option<GraphDiff>, String> {
            // Elicitation v3 order: Micro-DSL (incl. native tool_calls
            // already converted to Micro-DSL lines by the transport)
            // first, then AtomicFacts JSON, then legacy GraphDiff JSON.
            if let Some(facts) = parse_micro_dsl(raw)
                && !facts.is_empty() { return Ok(Some(facts_to_diff(&facts, graph))); }
            if let Ok(facts) = parse_json::<AtomicFacts>(raw)
                && !facts.is_empty() { return Ok(Some(facts_to_diff(&facts, graph))); }
            if let Ok(diff) = parse_json::<GraphDiff>(raw) {
                if nonempty_diff(&diff) { return Ok(Some(diff)); }
                return Ok(None);
            }
            Err("no parseable Micro-DSL, AtomicFacts JSON, or GraphDiff JSON".to_string())
        }
        fn do_repair(
            provider: &LlmProvider,
            prompt: &str,
            graph: &prospector_core::models::ProspectGraph,
            first_err: &str,
            bad: &str,
        ) -> Result<GraphDiff, String> {
            let repair = repair_atomic_prompt(prompt, first_err, bad);
            let raw2 = provider.complete_for_atomic(&repair)
                .map_err(|e| format!("Micro-DSL/JSON validation failed after 1 repair round: {e} (first error: {first_err})"))?;
            match attempt(&raw2, graph) {
                Ok(Some(diff)) => Ok(diff),
                Ok(None) => Ok(GraphDiff::default()),
                Err(e) => Err(format!("Micro-DSL/JSON validation failed after 1 repair round: {e} (first error: {first_err})")),
            }
        }
        let mut diff = match self.complete_for_atomic(prompt) {
            // Transport-level empty/unusable replies (e.g. only unknown or
            // malformed tool_calls) take the same 1-step repair path as
            // unparseable content, carrying the accurate error along.
            Err(e) => do_repair(self, prompt, graph, &e, ""),
            Ok(raw) => match attempt(&raw, graph) {
                Ok(Some(diff)) => Ok(diff),
                Ok(None) => do_repair(self, prompt, graph, "expected Micro-DSL lines (ARCHETYPE/VETO/CAP/LEAD/REJECT/WARRANT/ASK, DELTA ONLY) or AtomicFacts JSON", &raw),
                Err(first_err) => do_repair(self, prompt, graph, &first_err, &raw),
            },
        }?;
        if self.no_questions { diff.probes.clear(); }
        Ok(diff)
    }

    /// Completion parsed as JSON value `T`, with exactly one deterministic
    /// validate-and-repair round on extraction/schema failure.
    pub fn complete_json<T: DeserializeOwned>(&self, prompt: &str) -> Result<T, String> {
        let raw = self.complete(prompt)?;
        match parse_json::<T>(&raw) {
            Ok(v) => Ok(v),
            Err(first_err) => {
                let repair = repair_prompt(prompt, &first_err, &raw);
                let raw2 = self.complete(&repair)?;
                parse_json::<T>(&raw2).map_err(|second| format!("JSON validation failed after 1 repair round: {second} (first error: {first_err})"))
            }
        }
    }
}

/// Split `scheme://authority[/prefix]` base URLs for the std HTTP client.
#[derive(Debug)]
struct ParsedBaseUrl { authority: String, host: String, port: u16, prefix: String }

/// Strip `user:pass@` userinfo from a URL for display in error messages
/// (credentials must never be echoed back in errors/logs).
/// Run `f`; on error, wait 2s and retry exactly once (transient
/// subscription-CLI failures). The second error is reported with the first.
fn retry_once_transient<F: FnMut() -> Result<String, String>>(mut f: F) -> Result<String, String> {
    match f() {
        Ok(v) => Ok(v),
        Err(first) => {
            std::thread::sleep(std::time::Duration::from_secs(2));
            f().map_err(|second| format!("{first} (after 1 retry: {second})"))
        }
    }
}

fn strip_userinfo_display(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let (authority_raw, tail) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let authority = authority_raw.rsplit('@').next().unwrap_or(authority_raw);
    format!("{scheme}://{authority}{tail}")
}

fn display_base_url(base_url: &str) -> String {
    parse_base_url(base_url)
        .map_or_else(|_| strip_userinfo_display(base_url.trim()), |p| format!("http://{}{}", p.authority, p.prefix))
}

/// Join a base-url prefix and an API path without duplicating a leading
/// `/v1` segment (`/v1` + `/v1/chat/completions` -> `/v1/chat/completions`).
fn join_url_path(prefix: &str, path: &str) -> String {
    let mut p = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    if prefix.ends_with("/v1") && p.starts_with("/v1/") { p = p[3..].to_string(); }
    format!("{prefix}{p}")
}

fn parse_base_url(base_url: &str) -> Result<ParsedBaseUrl, String> {
    let scrubbed = strip_userinfo_display(base_url.trim().trim_end_matches('/'));
    let trimmed = scrubbed.as_str();
    let (scheme, rest) = trimmed.split_once("://")
        .ok_or_else(|| format!("invalid openai-compat base_url '{trimmed}' (expected http://host:port/v1)"))?;
    if scheme.eq_ignore_ascii_case("https") {
        return Err(format!("openai-compat base_url '{trimmed}' uses https, which the std-only HTTP client cannot speak (no TLS in core invariants); use an http:// local endpoint (llama.app/llama.cpp, LM Studio, Ollama) or a CLI provider (pi/claude/codex) for remote https APIs"));
    }
    if !scheme.eq_ignore_ascii_case("http") {
        return Err(format!("invalid openai-compat base_url scheme '{scheme}' (expected http)"));
    }
    let (authority_raw, raw_prefix) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/')),
        None => (rest, ""),
    };
    // Normalise prefix: full-endpoint pastes and duplicated /v1 segments.
    let mut prefix = raw_prefix.to_string();
    if prefix.len() > "/chat/completions".len()
        && let Some(stripped) = prefix.strip_suffix("/chat/completions") { prefix = stripped.to_string(); }
    while let Some(stripped) = prefix.strip_suffix("/v1/v1") { prefix = format!("{stripped}/v1"); }
    let authority = authority_raw.rsplit('@').next().unwrap_or(authority_raw).to_string();
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal [::1]:8080
        let close = stripped.find(']').ok_or_else(|| format!("invalid IPv6 authority in '{trimmed}'"))?;
        let host = &stripped[..close];
        let tail = &stripped[close + 1..];
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().map_err(|_| format!("invalid port in '{trimmed}'"))?,
            None => 80,
        };
        (host.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') && !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
        (h.to_string(), p.parse().map_err(|_| format!("invalid port in '{trimmed}'"))?)
    } else {
        (authority.clone(), 80)
    };
    if host.is_empty() { return Err(format!("invalid openai-compat base_url '{trimmed}' (empty host)")); }
    Ok(ParsedBaseUrl { authority, host, port, prefix: prefix.to_string() })
}

/// Minimal HTTP/1.1 request over `std::net::TcpStream` (CLI crate only).
/// Headers are parsed on raw bytes; `Content-Length` responses stop as
/// soon as the exact body arrived (no keep-alive hang), chunked bodies
/// are de-chunked on raw bytes, and UTF-8 decoding happens ONCE on the
/// assembled body (chunk splits inside multi-byte characters are safe).
/// All resolved addresses are tried in order, so `localhost` bound only
/// to 127.0.0.1 still connects when ::1 is resolved first (Windows).
fn http_request(method: &str, base_url: &str, path: &str, api_key: Option<&str>, body: Option<&str>) -> Result<(u16, String), String> {
    use std::io::{Read as _, Write as _};
    use std::net::ToSocketAddrs as _;
    let parsed = parse_base_url(base_url)?;
    if let Some(key) = api_key && (key.contains('\r') || key.contains('\n')) {
        return Err("openai-compat: api_key contains CR/LF characters; refusing to build Authorization header".to_string());
    }
    let target = join_url_path(&parsed.prefix, path);
    let display_url = format!("http://{}{}", parsed.authority, target);
    let mut request = format!("{method} {target} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n", parsed.authority);
    if let Some(b) = body {
        request.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    }
    if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
        request.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    request.push_str("\r\n");
    let addrs: Vec<std::net::SocketAddr> = (parsed.host.as_str(), parsed.port).to_socket_addrs()
        .map_err(|e| format!("openai-compat: cannot resolve {}:{} ({e})", parsed.host, parsed.port))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("openai-compat: no address for {}:{}", parsed.host, parsed.port));
    }
    let mut stream_opt: Option<std::net::TcpStream> = None;
    let mut last_err: Option<std::io::Error> = None;
    for addr in &addrs {
        match std::net::TcpStream::connect_timeout(addr, std::time::Duration::from_secs(10)) {
            Ok(s) => { stream_opt = Some(s); break; }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = match stream_opt {
        Some(s) => s,
        None => return Err(format!("openai-compat: cannot connect to {display_url} ({}); is the local model server running?", last_err.map_or_else(|| "no address succeeded".to_string(), |e| e.to_string()))),
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1200)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(30)));
    // Single write_all for headers+body: two writes race stub servers
    // that reply after the first read and close with unread data (TCP RST
    // on Windows) - one segment cannot be half-consumed.
    let mut request_bytes = request.into_bytes();
    if let Some(b) = body { request_bytes.extend_from_slice(b.as_bytes()); }
    stream.write_all(&request_bytes).map_err(|e| format!("openai-compat: write failed ({e})"))?;
    // Read until the framed body is complete: Content-Length bytes,
    // terminating chunk, or EOF for close-delimited bodies.
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    let mut head: Option<HeadInfo> = None;
    loop {
        if let Some(h) = &head {
            if let Some(n) = h.content_length {
                if raw.len() >= h.body_start + n { raw.truncate(h.body_start + n); break; }
            } else if h.chunked && chunked_complete(&raw[h.body_start..]) {
                break;
            }
        }
        let n = stream.read(&mut buf).map_err(|e| format!("openai-compat: read failed ({e})"))?;
        if n == 0 { break; }
        raw.extend_from_slice(&buf[..n]);
        if head.is_none() {
            head = parse_head(&raw);
        }
    }
    let Some(h) = head else {
        return Err(format!("openai-compat: malformed HTTP response from {display_url} (no header terminator)"));
    };
    let body_bytes: Vec<u8> = if h.chunked {
        decode_chunked_bytes(&raw[h.body_start..])
    } else {
        raw[h.body_start..].to_vec()
    };
    // Single lossy decode of the fully assembled body bytes.
    let body_text = String::from_utf8_lossy(&body_bytes).into_owned();
    if !(200..300).contains(&h.status) {
        return Err(format!("openai-compat HTTP {} from {display_url}: {}", h.status, truncate(body_text.trim(), 800)));
    }
    Ok((h.status, body_text))
}

struct HeadInfo {
    body_start: usize,
    content_length: Option<usize>,
    chunked: bool,
    status: u16,
}

fn find_header_end(raw: &[u8]) -> Option<(usize, usize)> {
    for (needle, _) in [(b"\r\n\r\n".as_slice(), 4usize), (b"\n\n".as_slice(), 2usize)] {
        if raw.len() >= needle.len()
            && let Some(pos) = raw.windows(needle.len()).position(|w| w == needle) {
            return Some((pos, pos + needle.len()));
        }
    }
    None
}

fn parse_head(raw: &[u8]) -> Option<HeadInfo> {
    let (head_end, body_start) = find_header_end(raw)?;
    let head_text = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let status: u16 = head_text.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let lower = head_text.to_ascii_lowercase();
    let content_length = lower.lines().find_map(|line| {
        line.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())
    });
    Some(HeadInfo {
        body_start,
        content_length,
        chunked: lower.contains("transfer-encoding: chunked"),
        status,
    })
}

fn chunk_size_line(body: &[u8]) -> Option<(usize, usize)> {
    // Returns (chunk_byte_size, bytes_consumed_by_line_including_crlf).
    let nl = body.iter().position(|&b| b == b'\n')?;
    let line = String::from_utf8_lossy(&body[..nl]).into_owned();
    let size_str = line.trim().split(';').next().unwrap_or("");
    let size = usize::from_str_radix(size_str, 16).ok()?;
    Some((size, nl + 1))
}

fn chunked_complete(body: &[u8]) -> bool {
    let mut rest = body;
    loop {
        let Some((size, consumed)) = chunk_size_line(rest) else { return false };
        if size == 0 { return true; }
        let after = &rest[consumed..];
        if after.len() < size { return false; }
        rest = &after[size..];
        rest = rest.strip_prefix(b"\r\n").or_else(|| rest.strip_prefix(b"\n")).unwrap_or(rest);
        if rest.is_empty() { return false; }
    }
}

/// De-chunk on raw bytes (never on a lossy-decoded string: a chunk split
/// inside a multi-byte UTF-8 sequence must survive intact).
fn decode_chunked_bytes(body: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut rest = body;
    while let Some((size, consumed)) = chunk_size_line(rest) {
        if size == 0 { break; }
        let after = &rest[consumed..];
        if after.len() < size { break; }
        out.extend_from_slice(&after[..size]);
        rest = &after[size..];
        rest = rest.strip_prefix(b"\r\n").or_else(|| rest.strip_prefix(b"\n")).unwrap_or(rest);
    }
    if out.is_empty() { body.to_vec() } else { out }
}

fn parse_json<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    let block = extract_json_block(raw)?;
    match serde_json::from_str::<T>(&block) {
        Ok(v) => Ok(v),
        Err(e) => {
            // Tolerant pass: parsing through Value collapses duplicate keys
            // (last wins, which serde structs reject), key normalisation
            // maps common LLM key drift (dimension_id/amount/...) onto the
            // canonical schema, and (only when the block is not even
            // syntactically valid JSON) a textual repair pass fixes
            // small-model syntax drift before a typed parse.
            let mut value: serde_json::Value = match serde_json::from_str(&block) {
                Ok(v) => v,
                Err(_) => serde_json::from_str(&repair_malformed_json(&block))
                    .map_err(|_| format!("schema/parse error: {e}"))?,
            };
            normalize_value(&mut value);
            serde_json::from_value(value)
                .map_err(|e2| format!("schema/parse error: {e}; tolerant retry: {e2}"))
        }
    }
}

/// Last-resort textual repairs for small-model JSON syntax drift, applied
/// ONLY after strict parsing has already failed (both repairs are the
/// identity on valid JSON):
/// 1. a key dropped its closing quote before the colon
///    (`"resource_draws:{}` instead of `"resource_draws":{}` -- observed in
///    LFM3-1.7B Turn-0 output), surfacing as a literal control character
///    (newline) inside the unterminated string; literal newlines inside
///    genuine string values are escaped instead.
/// 2. an array holding `"dim": "opt"` pairs (observed in K2-Horizon-0.9B
///    `nogoods_add[].options`): the array brackets become object braces so
///    the Value-level normaliser can map them onto ChoiceRefs.
fn repair_malformed_json(text: &str) -> String {
    repair_kv_array_brackets(&repair_unterminated_strings(text))
}

/// If `content` (bytes of a string token unterminated at end-of-line) looks
/// like a bare key whose closing quote was dropped before its colon
/// (`resource_draws:{}`), return the colon offset. The suffix after the
/// colon must start like a JSON value and the line must end with a
/// structural closer/comma, which keeps multi-line prose strings (whose
/// first colon is followed by prose) out of this repair.
fn missing_quote_colon(content: &[u8]) -> Option<usize> {
    let colon = content.iter().position(|&b| b == b':')?;
    let prefix = &content[..colon];
    if prefix.is_empty() || prefix.len() > 64 { return None; }
    if !prefix.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-') { return None; }
    if !(prefix[0].is_ascii_alphabetic() || prefix[0] == b'_') { return None; }
    let suffix = &content[colon + 1..];
    let first = suffix.iter().find(|b| !b.is_ascii_whitespace())?;
    if !matches!(first, b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n') { return None; }
    let last = suffix.iter().rev().find(|b| !b.is_ascii_whitespace())?;
    if !matches!(last, b'}' | b']' | b',') { return None; }
    Some(colon)
}

fn repair_unterminated_strings(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut str_start = 0usize; // offset in `out` of the opening quote
    while i < bytes.len() {
        let b = bytes[i];
        if !in_str {
            if b == b'"' { in_str = true; str_start = out.len(); }
            out.push(b);
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                out.push(b);
                if i + 1 < bytes.len() { out.push(bytes[i + 1]); i += 2; } else { i += 1; }
            }
            b'"' => { out.push(b); in_str = false; i += 1; }
            b'\n' | b'\r' => {
                let content = out[str_start + 1..].to_vec();
                let next_i = if b == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' { i + 2 } else { i + 1 };
                if let Some(colon) = missing_quote_colon(&content) {
                    let colon_out = str_start + 1 + colon;
                    let suffix = out[colon_out + 1..].to_vec();
                    out.truncate(colon_out);
                    out.push(b'"');
                    out.push(b':');
                    out.extend_from_slice(&suffix);
                    in_str = false;
                } else {
                    out.extend_from_slice(b"\\n");
                }
                i = next_i;
            }
            b'\t' => { out.extend_from_slice(b"\\t"); i += 1; }
            0x00..=0x1f => { out.push(b' '); i += 1; }
            _ => { out.push(b); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn repair_kv_array_brackets(text: &str) -> String {
    #[derive(Debug)]
    enum Frame { Array { start: usize, kv: bool }, Object }
    let bytes = text.as_bytes();
    let mut stack: Vec<Frame> = Vec::new();
    let mut replacements: Vec<(usize, u8)> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let mut j = i + 1;
                while j < bytes.len() {
                    match bytes[j] {
                        b'\\' => { j += 2; }
                        b'"' => { j += 1; break; }
                        _ => { j += 1; }
                    }
                }
                if matches!(stack.last(), Some(Frame::Array { .. })) {
                    let mut k = j;
                    while k < bytes.len() && matches!(bytes[k], b' ' | b'\n' | b'\r' | b'\t') { k += 1; }
                    if k < bytes.len() && bytes[k] == b':'
                        && let Some(Frame::Array { kv, .. }) = stack.last_mut() { *kv = true; }
                }
                i = j;
            }
            b'[' => { stack.push(Frame::Array { start: i, kv: false }); i += 1; }
            b'{' => { stack.push(Frame::Object); i += 1; }
            b']' => {
                if matches!(stack.last(), Some(Frame::Array { .. }))
                    && let Some(Frame::Array { start, kv }) = stack.pop()
                    && kv {
                    replacements.push((start, b'{'));
                    replacements.push((i, b'}'));
                }
                i += 1;
            }
            b'}' => {
                if matches!(stack.last(), Some(Frame::Object)) { stack.pop(); }
                i += 1;
            }
            _ => { i += 1; }
        }
    }
    if replacements.is_empty() { return text.to_string(); }
    let mut out = bytes.to_vec();
    for (pos, ch) in replacements { out[pos] = ch; }
    String::from_utf8_lossy(&out).into_owned()
}

/// Enum synonym mapping for fields LLMs routinely name differently
/// (`decided` -> `locked`, `1way` -> `one_way`, lead-time -> contingent).
fn normalize_enum_synonyms(map: &mut serde_json::Map<String, serde_json::Value>) {
    let map_str = |map: &mut serde_json::Map<String, serde_json::Value>, key: &str, f: &dyn Fn(&str) -> Option<String>| {
        if let Some(serde_json::Value::String(s)) = map.get_mut(key) {
            let lower = s.trim().to_ascii_lowercase().replace([' ', '-'], "_");
            if let Some(mapped) = f(&lower) { *s = mapped; }
        }
    };
    map_str(map, "status", &|s| match s {
        "decided" | "committed" | "final" | "locked_in" | "chosen" => Some("locked".to_string()),
        "open" | "unresolved" | "pending" | "unknown" => Some("unprobed".to_string()),
        "deferred" | "spike" | "defer" => Some("deferred_to_spike".to_string()),
        "provisional" | "leaning" => Some("tentative".to_string()),
        _ => None,
    });
    map_str(map, "layer", &|s| match s {
        "logical" | "empirical" | "normative" => Some(s.to_string()),
        "hard" | "structural" | "formal" => Some("logical".to_string()),
        "soft" | "physical" | "contingent" => Some("empirical".to_string()),
        "policy" | "mandatory" | "required" => Some("normative".to_string()),
        _ => None,
    });
    map_str(map, "phase", &|s| match s {
        "possibility" | "exploration" => Some("possibility_space".to_string()),
        "commitment" => Some("commitment_space".to_string()),
        _ => None,
    });
    map_str(map, "door_kind", &|s| match s {
        "1way" | "oneway" | "irreversible" => Some("one_way".to_string()),
        "2way" | "twoway" | "reversible" => Some("two_way".to_string()),
        _ => None,
    });
    // TemporalLink kind only when this object looks like a temporal link.
    if map.contains_key("source_event") && map.contains_key("target_event") {
        map_str(map, "kind", &|s| {
            if s.contains("contingent") || s.contains("lead") || s.contains("external") { Some("contingent".to_string()) }
            else if s.contains("require") || s.contains("prep") || s.contains("hard") || s.contains("deadline") { Some("requirement".to_string()) }
            else { None }
        });
    }
}

fn node_stub(kind: &str, id: &str, title: &str) -> serde_json::Value {
    match kind {
        "decisions" => serde_json::json!({"id": id, "title": title}),
        _ => serde_json::json!({"id": id, "claim": title}),
    }
}

/// Container drift: LLMs (especially small/free models) emit node lists as
/// bare strings or id->node maps, `locked_add` as a list, single targets
/// as scalars, and list-shaped fields as objects. Normalise those shapes
/// onto the canonical schema before typed parsing.
fn normalize_container_drift(map: &mut serde_json::Map<String, serde_json::Value>) {
    // Elicitation v2 AtomicFacts drift: alias keys onto the canonical six,
    // bare strings/numbers become one-element lists, and object entries
    // ({"name": ..., "description": ...}) flatten to "name :: description".
    for (alias, canonical) in [
        ("archetype", "archetypes"), ("constraints", "constraints_or_vetoes"),
        ("vetoes", "constraints_or_vetoes"), ("caps", "caps_or_borders"),
        ("borders", "caps_or_borders"), ("rejected", "rejected_with_reason"),
        ("rejected_candidates", "rejected_with_reason"), ("warrants", "unspoken_warrants"),
        ("unspoken_warrant", "unspoken_warrants"), ("next_question", "next_questions"),
        ("questions", "next_questions"),
    ] {
        if let Some(v) = map.remove(alias) {
            match map.get_mut(canonical) {
                None => { map.insert(canonical.to_string(), v); }
                Some(existing) => {
                    let wrap = |x: serde_json::Value| match x { serde_json::Value::Array(a) => a, other => vec![other] };
                    let mut merged = wrap(existing.clone());
                    merged.extend(wrap(v));
                    *existing = serde_json::Value::Array(merged);
                }
            }
        }
    }
    for key in ["archetypes", "constraints_or_vetoes", "caps_or_borders", "rejected_with_reason", "unspoken_warrants", "next_questions"] {
        let flattened: Option<serde_json::Value> = match map.get(key).cloned() {
            Some(v @ serde_json::Value::String(_)) | Some(v @ serde_json::Value::Number(_)) | Some(v @ serde_json::Value::Bool(_)) => Some(serde_json::Value::Array(vec![serde_json::Value::String(match v { serde_json::Value::String(s) => s, other => other.to_string() })])),
            Some(serde_json::Value::Array(items)) => Some(serde_json::Value::Array(items.iter().map(|item| match item {
                serde_json::Value::String(_) => item.clone(),
                serde_json::Value::Object(o) => {
                    let head = ["name", "title", "label", "candidate", "question", "text", "id"].iter().find_map(|k| o.get(*k).and_then(|x| x.as_str())).unwrap_or_default().to_string();
                    let tail = ["description", "detail", "details", "reason", "warrant", "spike", "content", "statement"].iter().find_map(|k| o.get(*k).and_then(|x| x.as_str())).unwrap_or_default().to_string();
                    let text = match (head.is_empty(), tail.is_empty()) {
                        (false, false) => format!("{head} :: {tail}"),
                        (false, true) => head,
                        (true, false) => tail,
                        (true, true) => serde_json::Value::Object(o.clone()).to_string(),
                    };
                    serde_json::Value::String(text)
                }
                other => serde_json::Value::String(other.to_string()),
            }).collect())),
            Some(serde_json::Value::Object(o)) => Some(serde_json::Value::Array(vec![serde_json::Value::String(serde_json::Value::Object(o).to_string())])),
            _ => None,
        };
        if let Some(v) = flattened { map.insert(key.to_string(), v); }
    }
    for key in ["decisions", "arguments"] { if let Some(v) = map.get_mut(key) { normalize_node_list(v, key); } }
    if let Some(serde_json::Value::String(s)) = map.get("argument").cloned() {
        let stub = node_stub("arguments", &s, &s);
        map.insert("argument".to_string(), stub);
    }
    if let Some(serde_json::Value::Object(arg)) = map.get("argument").cloned() {
        // ArgumentNode objects missing claim/id (small-model drift behind
        // tolerant-retry "missing field `claim`" failures): default each
        // from the other / text-ish fields.
        let text_of = |o: &serde_json::Map<String, serde_json::Value>, keys: &[&str]| keys.iter().find_map(|k| o.get(*k).and_then(|x| x.as_str())).map(str::to_string);
        let claim = text_of(&arg, &["claim", "text", "id", "title"]).unwrap_or_default();
        let id = text_of(&arg, &["id", "claim", "text", "title"]).unwrap_or_default();
        let mut arg = arg;
        arg.entry("claim".to_string()).or_insert_with(|| serde_json::Value::String(claim));
        arg.entry("id".to_string()).or_insert_with(|| serde_json::Value::String(id));
        map.insert("argument".to_string(), serde_json::Value::Object(arg));
    }
    if let Some(v) = map.get_mut("supports") {
        match v {
            serde_json::Value::Array(items) => {
                for item in items.iter_mut() {
                    if let serde_json::Value::String(s) = item.clone() {
                        *item = match s.split_once('=') {
                            Some((d, o)) => serde_json::json!({"dimension": d.trim(), "option": o.trim()}),
                            None => serde_json::json!({"dimension": "", "option": s.trim()}),
                        };
                    }
                }
            }
            serde_json::Value::String(s) => {
                let s = s.clone();
                *v = serde_json::Value::Array(vec![match s.split_once('=') {
                    Some((d, o)) => serde_json::json!({"dimension": d.trim(), "option": o.trim()}),
                    None => serde_json::json!({"dimension": "", "option": s.trim()}),
                }]);
            }
            _ => {}
        }
    }
    // `arguments_add[].argument` as an array (observed in LFM3-1.7B Turn-0
    // output): explode into one addition per argument, preserving module_id.
    // Canonical shape is a single ArgumentNode object; serde's seq-form
    // struct decoding otherwise fails with "invalid type: map, expected a
    // string" on the nested `id` field.
    if let Some(serde_json::Value::Array(items)) = map.get("arguments_add").cloned() {
        let mut exploded = Vec::new();
        for item in &items {
            match item {
                serde_json::Value::Object(o) if matches!(o.get("argument"), Some(serde_json::Value::Array(_))) => {
                    if let Some(serde_json::Value::Array(args)) = o.get("argument") {
                        for arg in args {
                            let mut entry = o.clone();
                            entry.insert("argument".to_string(), arg.clone());
                            exploded.push(serde_json::Value::Object(entry));
                        }
                    }
                }
                _ => exploded.push(item.clone()),
            }
        }
        map.insert("arguments_add".to_string(), serde_json::Value::Array(exploded));
    }
    // `nogoods_add[].options` as a dim->option map or bare "dim=opt" strings
    // (observed in K2-Horizon-0.9B Turn-0 output): canonical shape is an
    // array of ChoiceRef {dimension, option}.
    if let Some(serde_json::Value::Array(items)) = map.get("nogoods_add").cloned() {
        let mut fixed = Vec::new();
        for item in &items {
            let mut item = item.clone();
            if let serde_json::Value::Object(o) = &mut item {
                let converted = match o.get("options").cloned() {
                    Some(serde_json::Value::Object(opts)) => Some(serde_json::Value::Array(opts.iter().map(|(d, v)| {
                        let opt = match v {
                            serde_json::Value::String(s) => s.clone(),
                            serde_json::Value::Object(vo) => ["option", "id", "label", "value"].iter().find_map(|k| vo.get(*k).and_then(|x| x.as_str())).unwrap_or_default().to_string(),
                            _ => String::new(),
                        };
                        serde_json::json!({"dimension": d, "option": opt})
                    }).collect())),
                    Some(serde_json::Value::Array(opts)) => Some(serde_json::Value::Array(opts.iter().map(|v| match v {
                        serde_json::Value::String(s) => match s.split_once('=') {
                            Some((d, opt)) => serde_json::json!({"dimension": d.trim(), "option": opt.trim()}),
                            None => serde_json::json!({"dimension": "", "option": s.trim()}),
                        },
                        other => other.clone(),
                    }).collect())),
                    Some(serde_json::Value::String(s)) => Some(serde_json::Value::Array(vec![match s.split_once('=') {
                        Some((d, opt)) => serde_json::json!({"dimension": d.trim(), "option": opt.trim()}),
                        None => serde_json::json!({"dimension": "", "option": s.trim()}),
                    }])),
                    _ => None,
                };
                if let Some(c) = converted { o.insert("options".to_string(), c); }
            }
            fixed.push(item);
        }
        map.insert("nogoods_add".to_string(), serde_json::Value::Array(fixed));
    }
    for key in ["non_goals_add", "notes"] {
        match map.get(key).cloned() {
            Some(serde_json::Value::String(_)) => {
                let v = map.get(key).cloned().unwrap_or(serde_json::Value::Null);
                map.insert(key.to_string(), serde_json::Value::Array(vec![v]));
            }
            Some(serde_json::Value::Array(items)) => {
                // Object-shaped entries ({"text": ...} / {"id": ...}) in
                // string lists (observed in LFM3-1.7B Turn-0): extract the
                // text-ish field, else keep a compact JSON rendering.
                let fixed: Vec<serde_json::Value> = items.iter().map(|item| match item {
                    serde_json::Value::Object(o) => {
                        let text = ["text", "statement", "label", "content", "value", "name", "title", "id"].iter()
                            .find_map(|k| o.get(*k).and_then(|x| x.as_str()))
                            .map(str::to_string)
                            .unwrap_or_else(|| serde_json::Value::Object(o.clone()).to_string());
                        serde_json::Value::String(text)
                    }
                    serde_json::Value::String(_) => item.clone(),
                    other => serde_json::Value::String(other.to_string()),
                }).collect();
                map.insert(key.to_string(), serde_json::Value::Array(fixed));
            }
            _ => {}
        }
    }
    if let Some(serde_json::Value::Array(items)) = map.get("locked_add").cloned() {
        let mut locked = serde_json::Map::new();
        for item in &items {
            match item {
                serde_json::Value::String(s) => if let Some((d, o)) = s.split_once('=') { locked.insert(d.trim().to_string(), serde_json::Value::String(o.trim().to_string())); },
                serde_json::Value::Object(o) => {
                    // `dim` is the alias small models reach for first
                    // (observed in K2-Horizon-0.9B locked_add arrays);
                    // child normalisation would map it later, but this
                    // container-level conversion runs before recursion.
                    let dim = ["dimension", "dim", "dimension_id", "dim_id"].iter().find_map(|k| o.get(*k).and_then(|x| x.as_str()));
                    let opt = ["option", "opt", "option_id", "opt_id"].iter().find_map(|k| o.get(*k).and_then(|x| x.as_str()));
                    if let (Some(d), Some(opt)) = (dim, opt) {
                        locked.insert(d.to_string(), serde_json::Value::String(opt.to_string()));
                    } else {
                        for (k2, v2) in o { locked.entry(k2.clone()).or_insert_with(|| v2.clone()); }
                    }
                }
                _ => {}
            }
        }
        map.insert("locked_add".to_string(), serde_json::Value::Object(locked));
    }
    for key in ["dimensions_add", "borders_add", "borders_update", "option_costs_add", "incompatibilities_add", "nogoods_add", "modules_add", "arguments_add", "seams_add", "scenarios_add", "temporal_links_add", "hypotheses_add", "hypotheses_replace", "probes"] {
        if let Some(serde_json::Value::Object(obj)) = map.get(key).cloned() {
            map.insert(key.to_string(), serde_json::Value::Array(obj.into_values().collect()));
        }
    }
    for key in ["target_ids", "target_node_ids", "grounds", "rebutters", "undercutters", "candidates"] {
        if let Some(serde_json::Value::String(_)) = map.get(key) {
            let v = map.get(key).cloned().unwrap_or(serde_json::Value::Null);
            map.insert(key.to_string(), serde_json::Value::Array(vec![v]));
        }
    }
    // Hypothesis entries without a plan (probe-shaped objects misfiled
    // under hypotheses_add by small models -- observed in K2-Horizon-0.9B
    // Turn-0) carry no archetype semantics: drop them, and default a
    // missing prior on the rest (canonical Hypothesis requires both).
    for key in ["hypotheses_add", "hypotheses_replace"] {
        if let Some(serde_json::Value::Array(items)) = map.get(key).cloned() {
            let fixed: Vec<serde_json::Value> = items.into_iter().filter_map(|item| match item {
                serde_json::Value::Object(mut o) if o.contains_key("winning_plan") || o.contains_key("plan") => {
                    o.entry("prior".to_string()).or_insert_with(|| serde_json::json!(1.0));
                    Some(serde_json::Value::Object(o))
                }
                _ => None,
            }).collect();
            map.insert(key.to_string(), serde_json::Value::Array(fixed));
        }
    }
    // Required-field drift on list items (observed in LFM3-1.7B Turn-0:
    // an incompatibility missing `opt_b`, `coupling_strength: 0.7`,
    // `unresolved_tension: false`): drop items missing semantically
    // essential fields that cannot be invented, and default/stringify
    // the rest onto the canonical types. Canonical items are untouched.
    let required_and_alt: &[(&str, &[&[&str]])] = &[
        ("incompatibilities_add", &[&["dim_a"], &["opt_a"], &["dim_b"], &["opt_b"], &["layer"]]),
        ("nogoods_add", &[&["options"], &["layer"]]),
        ("option_costs_add", &[&["dimension", "dimension_id", "dim"], &["option", "option_id", "opt"], &["border_id"]]),
        ("temporal_links_add", &[&["id"], &["source_event"], &["target_event"], &["lower", "amount"], &["upper", "amount"]]),
        ("dimensions_add", &[&["id"], &["options"]]),
        ("scenarios_add", &[&["id"], &["expected_outcome"]]),
        ("seams_add", &[&["id"], &["source_module_id"], &["target_module_id"], &["interface_contract"]]),
        ("modules_add", &[&["id"]]),
        ("arguments_add", &[&["module_id"], &["argument"]]),
        ("probes", &[&["kind", "type", "move_kind"], &["question", "prompt", "text"]]),
    ];
    for &(key, groups) in required_and_alt {
        if let Some(serde_json::Value::Array(items)) = map.get(key).cloned() {
            let fixed: Vec<serde_json::Value> = items.into_iter().enumerate().filter_map(|(idx, item)| match item {
                serde_json::Value::Object(mut o) => {
                    if !groups.iter().all(|g| g.iter().any(|k| o.contains_key(*k))) { return None; }
                    match key {
                        "borders_add" | "borders_update" => {}
                        "seams_add" => {
                            if let Some(v) = o.get("coupling_strength").cloned() && !v.is_string() {
                                o.insert("coupling_strength".to_string(), serde_json::Value::String(v.to_string()));
                            }
                            if !matches!(o.get("unresolved_tension"), Some(serde_json::Value::String(_)) | Some(serde_json::Value::Null)) {
                                o.insert("unresolved_tension".to_string(), serde_json::Value::Null);
                            }
                        }
                        "scenarios_add" => {
                            if !matches!(o.get("module_id"), Some(serde_json::Value::String(_)) | Some(serde_json::Value::Null)) {
                                o.insert("module_id".to_string(), serde_json::Value::Null);
                            }
                        }
                        "modules_add" => {
                            if let Some(id) = o.get("id").cloned() {
                                o.entry("name".to_string()).or_insert_with(|| id.clone());
                            }
                            o.entry("purpose".to_string()).or_insert_with(|| serde_json::Value::String(String::new()));
                        }
                        "probes" => {
                            o.entry("id".to_string()).or_insert_with(|| serde_json::Value::String(format!("llm-probe-{idx}")));
                        }
                        _ => {}
                    }
                    Some(serde_json::Value::Object(o))
                }
                _ => None,
            }).collect();
            map.insert(key.to_string(), serde_json::Value::Array(fixed));
        }
    }
    for key in ["borders_add", "borders_update"] {
        if let Some(serde_json::Value::Array(items)) = map.get(key).cloned() {
            let fixed: Vec<serde_json::Value> = items.into_iter().filter_map(|item| match item {
                serde_json::Value::Object(mut o) if o.contains_key("id") && o.contains_key("ceiling") => {
                    if let Some(id) = o.get("id").cloned() {
                        o.entry("label".to_string()).or_insert_with(|| id.clone());
                    }
                    o.entry("unit".to_string()).or_insert_with(|| serde_json::Value::String("units".to_string()));
                    if !o.contains_key("stretch_ceiling") { o.insert("stretch_ceiling".to_string(), serde_json::Value::Null); }
                    Some(serde_json::Value::Object(o))
                }
                _ => None,
            }).collect();
            map.insert(key.to_string(), serde_json::Value::Array(fixed));
        }
    }
    if let Some(serde_json::Value::Array(items)) = map.get("resource_draws").cloned() {
        let mut draws = serde_json::Map::new();
        for item in &items {
            if let serde_json::Value::Object(o) = item {
                let id = o.get("border_id").or_else(|| o.get("id")).and_then(|x| x.as_str()).unwrap_or_default().to_string();
                if !id.is_empty() { draws.insert(id, item.clone()); }
            }
        }
        map.insert("resource_draws".to_string(), serde_json::Value::Object(draws));
    }
}

fn normalize_node_list(v: &mut serde_json::Value, kind: &str) {
    match v {
        serde_json::Value::Array(items) => {
            for item in items.iter_mut() {
                match item {
                    serde_json::Value::String(s) => *item = node_stub(kind, &s.clone(), &s.clone()),
                    serde_json::Value::Object(o) => {
                        // Ensure required id/title|claim on object nodes.
                        let text_of = |keys: &[&str]| keys.iter().find_map(|k| o.get(*k).and_then(|x| x.as_str())).map(str::to_string);
                        let primary = text_of(&["id", "claim", "title", "text"]).unwrap_or_default();
                        let secondary_key = if kind == "decisions" { "title" } else { "claim" };
                        let secondary = text_of(&[secondary_key, "id", "claim", "title", "text"]).unwrap_or_default();
                        o.entry("id".to_string()).or_insert_with(|| serde_json::Value::String(primary.clone()));
                        o.entry(secondary_key.to_string()).or_insert_with(|| serde_json::Value::String(secondary));
                    }
                    _ => {}
                }
            }
        }
        serde_json::Value::Object(map) => {
            let entries: Vec<serde_json::Value> = map.iter().map(|(k, val)| match val {
                serde_json::Value::String(s) => node_stub(kind, k, s),
                serde_json::Value::Object(o) => {
                    let mut o = o.clone();
                    o.entry("id".to_string()).or_insert_with(|| serde_json::Value::String(k.clone()));
                    if kind == "decisions" { o.entry("title".to_string()).or_insert_with(|| serde_json::Value::String(k.clone())); }
                    if kind == "arguments" { o.entry("claim".to_string()).or_insert_with(|| serde_json::Value::String(k.clone())); }
                    serde_json::Value::Object(o)
                }
                _ => node_stub(kind, k, k),
            }).collect();
            *v = serde_json::Value::Array(entries);
        }
        serde_json::Value::String(s) => {
            let s = s.clone();
            *v = serde_json::Value::Array(vec![node_stub(kind, &s, &s)]);
        }
        _ => {}
    }
}

/// Recursively normalise common LLM key drift onto canonical schema keys.
fn normalize_value(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            // Numeric fields arriving as strings ("30", "$30", "medium"):
            // parse when possible, else fall back to a per-key default.
            for (k, v) in map.iter_mut() {
                const NUMERIC_KEYS: &[&str] = &["ceiling", "stretch_ceiling", "prior", "lower", "upper", "amount", "cognitive_cost"];
                let string_value: Option<String> = if NUMERIC_KEYS.contains(&k.as_str()) {
                    match v { serde_json::Value::String(s) => Some(s.clone()), _ => None }
                } else { None };
                if let Some(s) = string_value {
                    let parsed = s.trim().trim_start_matches('$').replace(',', "").parse::<f64>().ok()
                        .or_else(|| match s.trim().to_ascii_lowercase().as_str() {
                            "low" => Some(1.0), "medium" => Some(50.0), "high" => Some(100.0), "none" => Some(0.0), _ => None,
                        });
                    *v = match (k.as_str(), parsed) {
                        (_, Some(n)) => serde_json::Value::Number(serde_json::Number::from_f64(n).unwrap_or_else(|| serde_json::Number::from(0))),
                        ("stretch_ceiling", None) => serde_json::Value::Null,
                        ("ceiling", None) => serde_json::json!(100.0),
                        ("prior", None) => serde_json::json!(1.0),
                        _ => serde_json::json!(0.0),
                    };
                }
            }
            if let Some(amount) = map.get("amount").cloned() {
                map.entry("lower".to_string()).or_insert_with(|| amount.clone());
                map.entry("upper".to_string()).or_insert(amount);
            }
            for (from, to) in [
                ("dimension_id", "dimension"), ("dim", "dimension"),
                ("option_id", "option"), ("opt_id", "option"), ("opt", "option"),
            ] {
                if let Some(val) = map.remove(from) { map.entry(to.to_string()).or_insert(val); }
            }
            if map.contains_key("purpose") && !map.contains_key("name") && let Some(id) = map.get("id").cloned() {
                map.insert("name".to_string(), id);
            }
            if map.contains_key("options") && !map.contains_key("label") && let Some(id) = map.get("id").cloned() {
                map.insert("label".to_string(), id);
            }
            if !map.contains_key("kind") && map.contains_key("question") && let Some(kind) = map.remove("type").or_else(|| map.remove("move_kind")) {
                map.insert("kind".to_string(), kind);
            }
            if !map.contains_key("winning_plan") && map.contains_key("plan") && map.contains_key("prior") && let Some(plan) = map.remove("plan") {
                map.insert("winning_plan".to_string(), plan);
            }
            // `winning_plan` as an array/map instead of the canonical
            // "dim=opt|dim=opt" signature string (small-model drift):
            // join the literals back onto the signature form.
            match map.get("winning_plan").cloned() {
                Some(serde_json::Value::Array(items)) => {
                    let parts: Vec<String> = items.iter().map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Object(o) => match (o.get("dimension").and_then(|x| x.as_str()), o.get("option").and_then(|x| x.as_str())) {
                            (Some(d), Some(opt)) => format!("{d}={opt}"),
                            _ => String::new(),
                        },
                        _ => String::new(),
                    }).filter(|s| !s.is_empty()).collect();
                    map.insert("winning_plan".to_string(), serde_json::Value::String(parts.join("|")));
                }
                Some(serde_json::Value::Object(opts)) => {
                    let parts: Vec<String> = opts.iter().filter_map(|(d, v)| match v {
                        serde_json::Value::String(s) => Some(format!("{d}={s}")),
                        serde_json::Value::Object(vo) => vo.get("option").or_else(|| vo.get("id")).and_then(|x| x.as_str()).map(|opt| format!("{d}={opt}")),
                        _ => None,
                    }).collect();
                    map.insert("winning_plan".to_string(), serde_json::Value::String(parts.join("|")));
                }
                Some(serde_json::Value::String(s)) => {
                    // Comma-joined signature ("dim=opt,dim=opt" -- observed
                    // in K2-Horizon-0.9B): canonical separator is `|`.
                    if s.contains(',') && s.contains('=') && !s.contains('|') {
                        let parts: Vec<&str> = s.split(',').map(|p| p.trim()).collect();
                        if parts.iter().all(|p| p.contains('=')) {
                            map.insert("winning_plan".to_string(), serde_json::Value::String(parts.join("|")));
                        }
                    }
                }
                _ => {}
            }
            // Dimension `options` as objects ({id|label|value}) instead of
            // bare strings (dimension shape = has both `id` and `label`).
            if map.contains_key("id") && map.contains_key("label")
                && let Some(serde_json::Value::Array(opts)) = map.get("options").cloned() {
                let fixed: Vec<serde_json::Value> = opts.iter().map(|v| match v {
                    serde_json::Value::Object(o) => serde_json::Value::String(
                        ["id", "label", "value", "name"].iter().find_map(|k| o.get(*k).and_then(|x| x.as_str())).unwrap_or_default().to_string(),
                    ),
                    other => other.clone(),
                }).collect();
                map.insert("options".to_string(), serde_json::Value::Array(fixed));
            }
            // String-typed schema fields arriving as numbers/bools/objects
            // (small-model drift: `vision_statement: {...}`,
            // `coupling_strength: 0.7` is handled at container level for
            // seams; this covers the generic scalar fields): stringify
            // scalars, extract text-ish fields from objects.
            const STRING_KEYS: &[&str] = &["title", "vision_statement", "id", "label", "name", "purpose", "aggregate_summary", "claim", "warrant", "interface_contract", "stimulus", "context", "expected_outcome", "reason", "unit", "border_id", "dimension", "option", "dim_a", "opt_a", "dim_b", "opt_b", "source_event", "target_event", "source_module_id", "target_module_id", "module_id", "question", "rationale", "option_a_label", "option_b_label", "layer", "kind", "phase", "status", "coupling_strength"];
            for key in STRING_KEYS {
                let converted = match map.get(*key).cloned() {
                    Some(v @ serde_json::Value::Number(_)) | Some(v @ serde_json::Value::Bool(_)) => Some(serde_json::Value::String(v.to_string())),
                    Some(serde_json::Value::Object(o)) => {
                        let text = ["text", "statement", "vision_statement", "title", "label", "content", "value", "name", "id"].iter()
                            .find_map(|k| o.get(*k).and_then(|x| x.as_str()))
                            .map(str::to_string)
                            .unwrap_or_else(|| serde_json::Value::Object(o.clone()).to_string());
                        Some(serde_json::Value::String(text))
                    }
                    Some(serde_json::Value::Array(items)) => {
                        let texts: Vec<String> = items.iter().filter_map(|i| i.as_str().map(str::to_string)).collect();
                        if texts.len() == items.len() && !texts.is_empty() {
                            Some(serde_json::Value::String(texts.join(" ")))
                        } else {
                            Some(serde_json::Value::String(serde_json::Value::Array(items).to_string()))
                        }
                    }
                    _ => None,
                };
                if let Some(c) = converted { map.insert(key.to_string(), c); }
            }
            // Vec<String> schema fields whose items arrive as objects
            // ({"text": ...} / {"id": ...}): extract text-ish fields.
            // Observed drift class behind "invalid type: map, expected a
            // string" on LFM3-1.7B Turn-0/step outputs.
            const STRING_LIST_KEYS: &[&str] = &["grounds", "rebutters", "undercutters", "target_ids", "target_node_ids"];
            for key in STRING_LIST_KEYS {
                if let Some(serde_json::Value::Array(items)) = map.get(*key).cloned() {
                    let fixed: Vec<serde_json::Value> = items.iter().map(|item| match item {
                        serde_json::Value::String(_) => item.clone(),
                        serde_json::Value::Object(o) => serde_json::Value::String(
                            ["text", "statement", "label", "content", "value", "name", "title", "id"].iter()
                                .find_map(|k| o.get(*k).and_then(|x| x.as_str()))
                                .map(str::to_string)
                                .unwrap_or_else(|| serde_json::Value::Object(o.clone()).to_string()),
                        ),
                        other => serde_json::Value::String(other.to_string()),
                    }).collect();
                    map.insert(key.to_string(), serde_json::Value::Array(fixed));
                }
            }
            normalize_enum_synonyms(map);
            normalize_container_drift(map);
            for child in map.values_mut() { normalize_value(child); }
        }
        serde_json::Value::Array(items) => { for item in items { normalize_value(item); } }
        _ => {}
    }
}

/// Deterministic repair prompt: original request (truncated), the exact
/// validation error, and the offending output (truncated).
/// Repair prompt for the elicitation bridge (v3): ask for Micro-DSL
/// delta lines (or native tool calls), not JSON. The generic
/// `repair_prompt` JSON wording stays for `complete_json` callers.
pub fn repair_atomic_prompt(original: &str, error: &str, bad_output: &str) -> String {
    format!("REPAIR: your previous reply had no usable elicitation facts.\nVALIDATION_ERROR: {}\n\nORIGINAL_REQUEST:\n{}\n\nINVALID_REPLY:\n{}\n\nReturn ONLY Micro-DSL lines (one directive per line, DELTA ONLY - never repeat unchanged facts), or native tool calls if tools are available:\nARCHETYPE: <name> :: <how it works> :: <tradeoff>\nVETO: <non-negotiable requirement>\nCAP: <metric> <= <num> <unit> HARD\nCOST: <dim>=<option> :: <lower>..<upper> <unit> [on <border>]\nDRAW: <fixed component> :: <lower>..<upper> <unit> [on <border>]\nINCOMPAT: <dim_a>=<opt_a> :: <dim_b>=<opt_b> :: <reason>\nLEAD: <task> <min>..<max> <unit>\nREJECT: <option> :: <why it fails>\nWARRANT: <claim> :: assumes <unspoken bridge assumption that could silently fail at the stated extremes> ; spike: <Day-1 empirical check>\nASK: <crisp question>\nNo JSON, no prose, no markdown fences.", error, truncate(original, 9000), truncate(bad_output, 12000))
}

pub fn repair_prompt(original: &str, error: &str, bad_output: &str) -> String {
    format!("REPAIR: your previous reply was not valid JSON for the requested schema.\nVALIDATION_ERROR: {}\n\nORIGINAL_REQUEST:\n{}\n\nINVALID_REPLY:\n{}\n\nReturn ONLY one corrected JSON object matching the schema in the original request. No prose, no markdown fences.", error, truncate(original, 9000), truncate(bad_output, 12000))
}

/// Pointwise Call 1 prompt: a SHORT extractor prompt built from the
/// head of the original Turn-0/Turn-t prompt (goal, transcript, user
/// answer, graph summary — the heavy solver-diagnostics tail and the
/// ASK-writing instructions are stripped). Emits fact lines ONLY.
fn pointwise_extractor_prompt(prompt: &str) -> String {
    let cut = prompt.find("## SOLVER DIAGNOSTICS").unwrap_or(prompt.len());
    let instructions = prompt.find("\nINSTRUCTIONS:").unwrap_or(prompt.len());
    let end = cut.min(instructions).min(prompt.len());
    let excerpt = truncate(&prompt[..end], 7000);
    format!(
        "POINTWISE CALL 1/2 \u{2014} STATE EXTRACTOR. Emit ONLY fact lines, NO questions:\nARCHETYPE: <name> :: <how it works> :: <tradeoff>\nDIM: <dimension> :: <option 1> | <option 2> | <option 3>\nFOIL: <tempting candidate> :: <exact coupled constraints that kill it>\nVETO: <non-negotiable requirement>\nCAP: <metric> <= <num> <unit> HARD\nCOST: <dim>=<option> :: <lower>..<upper> <unit> [on <border>]\nDRAW: <fixed component> :: <lower>..<upper> <unit> [on <border>]\nINCOMPAT: <dim_a>=<opt_a> :: <dim_b>=<opt_b> :: <reason>\nLEAD: <task> <min>..<max> <unit>\nREJECT: <option> :: <why it fails>\nWARRANT: <claim> :: assumes <unspoken bridge assumption that could silently fail at the stated extremes> ; spike: <Day-1 empirical check>\nRules: facts the user stated are settled (record them, never question them); a volunteered user idea becomes an ARCHETYPE line; a broken initial leaning becomes a FOIL line. A WARRANT is never a restated user-stated veto reason \u{2014} name only unspoken physical, operational, safety, timing, or resource/scope bridge assumptions that could fail under stated conditions, paired with a concrete empirical check. Ignore any ASK/question instructions in the excerpt below \u{2014} questions are written by Call 2. One short line per fact, DELTA ONLY, no prose.\n\nEXCERPT:\n{excerpt}"
    )
}

/// Pointwise Call 2 prompt: given the fresh 5-line Rust solver brief and
/// the just-extracted facts, emit ONLY 2 sharp natural ASK lines
/// targeting the brief's #1 conflict / warrant / crux.
fn pointwise_questioner_prompt(brief: &str, facts: &prospector_core::elicitation::AtomicFacts) -> String {
    let mut summary = String::new();
    for (label, items) in [
        ("ARCHETYPE", &facts.archetypes),
        ("DIM", &facts.dimensions),
        ("FOIL", &facts.foils),
        ("VETO", &facts.constraints_or_vetoes),
        ("CAP", &facts.caps_or_borders),
        ("REJECT", &facts.rejected_with_reason),
        ("WARRANT", &facts.unspoken_warrants),
        ("COST", &facts.costs),
        ("DRAW", &facts.draws),
        ("INCOMPAT", &facts.incompatibilities),
    ] {
        for item in items.iter().take(6) {
            summary.push_str(&format!("{label}: {}\n", truncate(item, 220)));
        }
    }
    if summary.trim().is_empty() { summary.push_str("(no facts extracted yet)\n"); }
    format!(
        "POINTWISE CALL 2/2 \u{2014} SOLVER-GUIDED QUESTIONER. Using ONLY the verified Rust solver brief and extracted facts below, emit ONLY 2 lines, each starting with `ASK: `, containing the two sharpest natural follow-up questions for the human. Target the brief's #1 conflict (line 1), worst border/subsystem rollup (line 2), STNU squeeze (line 3), or unspoken warrant (line 4); otherwise the first unprobed crux (line 5). Name the exact members/ceilings/links from the brief, offer concrete contrasting examples when the user might be unsure, and NEVER ask the user to re-confirm a fact they already stated. No facts, no prose, no other line kinds.\n\nSOLVER BRIEF (fresh, after extraction):\n{brief}\n\nEXTRACTED FACTS:\n{summary}"
    )
}

/// Fallback ASK extraction for Call 2 replies that are not clean DSL:
/// keep lines starting with ASK:/ask:, strip the prefix.
fn pointwise_ask_lines(raw: &str) -> Vec<String> {
    raw.lines()
        .filter_map(|line| {
            let t = line.trim().trim_start_matches(['#', '*', '-', '`', ' ']);
            let rest = t.strip_prefix("ASK:").or_else(|| t.strip_prefix("ask:"))?;
            let q = rest.trim().trim_matches('`');
            (!q.is_empty()).then(|| q.to_string())
        })
        .collect()
}

/// Strip `<think>...</think>` spans (unclosed = to EOF). PR #13 P0:
/// 100% UTF-8 safe \u{2014} only the FULL closing tag `</think>` (8 ASCII
/// bytes) is matched, and every slice offset lands on an ASCII tag
/// boundary. A `</think` prefix without `>` (e.g. followed by a
/// multi-byte char) is NOT a closing tag: an open span containing it
/// is unclosed and dropped to end-of-string, never sliced mid-char.
/// (The previous `+8` fallback for a missing `>` could land inside a
/// multi-byte UTF-8 character and panic.) `to_ascii_lowercase` is
/// byte-length preserving, so offsets from `lower` align with `text`.
pub fn strip_think_spans(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    // PR #15 (Opus P2-2): a `</think>` BEFORE any `<think>` means a
    // prefilled-think template (Qwen3/R1-style chat templates end the
    // prompt inside a think block) \u{2014} everything up to and including
    // that leading closing tag is reasoning and is stripped wholesale,
    // not merely the tag itself.
    let mut start = 0usize;
    {
        let first_open = lower.find("<think");
        if let Some(c) = lower.find("</think>")
            && first_open.is_none_or(|o| c < o)
        {
            start = c + "</think>".len();
        }
    }
    let mut out = String::with_capacity(text.len() - start);
    let mut i = start;
    while i < text.len() {
        let open = lower[i..].find("<think").map(|o| i + o);
        let close = lower[i..].find("</think>").map(|o| i + o);
        match (open, close) {
            (Some(o), Some(c)) if o < c => {
                out.push_str(&text[i..o]);
                i = c + "</think>".len();
            }
            (Some(o), Some(c)) => {
                // Closing tag before the next opening tag: drop the stray
                // closing tag only, then rescan from after it.
                let _ = o;
                out.push_str(&text[i..c]);
                i = c + "</think>".len();
            }
            (Some(o), None) => {
                out.push_str(&text[i..o]);
                break; // unclosed <think> span: drop to end-of-string
            }
            (None, Some(c)) => {
                out.push_str(&text[i..c]);
                i = c + "</think>".len(); // stray full closing tag: drop tag only
            }
            (None, None) => { out.push_str(&text[i..]); break; }
        }
    }
    out
}

/// True when a fast-variant reply carries usable content OUTSIDE think
/// spans (PR #13 P0/P1-1: usability is ALWAYS judged on
/// `strip_think_spans(text)` \u{2014} tags/`{` inside `<think>` never
/// count). Finalize/polish prompts legitimately return prose, but only
/// count it when at least 400 chars survive think-stripping; a
/// truncated-at-2048 raw-reasoning reply therefore reads unusable and
/// triggers the legacy fallback instead of shipping as the final spec.
fn response_usable_for_elicitation(prompt: &str, combined: &str) -> bool {
    let stripped = strip_think_spans(combined);
    if prompt.contains("You are synthesizing the FINAL specification") {
        return stripped.trim().len() >= 400;
    }
    if stripped.trim().is_empty() { return false; }
    const TAGS: [&str; 12] = ["ARCHETYPE:", "DIM:", "FOIL:", "VETO:", "CAP:", "COST:", "DRAW:", "INCOMPAT:", "LEAD:", "REJECT:", "WARRANT:", "ASK:"];
    TAGS.iter().any(|t| stripped.contains(t)) || stripped.contains('{')
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

/// Extract the first JSON object/array from LLM output: a ``` fenced block
/// wins; otherwise the first balanced `{...}` / `[...]` span (string-aware).
pub fn extract_json_block(text: &str) -> Result<String, String> {
    if let Some(start) = text.find("```") {
        let after = &text[start + 3..];
        let content = after.split_once('\n').map_or(after, |(_, rest)| rest);
        if let Some(end) = content.find("```") {
            let block = content[..end].trim();
            if !block.is_empty() { return Ok(block.to_string()); }
        }
    }
    let bytes: Vec<char> = text.chars().collect();
    for i in 0..bytes.len() {
        if bytes[i] == '{' || bytes[i] == '[' {
            let open = bytes[i];
            let close = if open == '{' { '}' } else { ']' };
            let mut depth = 0i32;
            let mut in_str = false;
            let mut escaped = false;
            for j in i..bytes.len() {
                let c = bytes[j];
                if in_str {
                    if escaped { escaped = false; } else if c == '\\' { escaped = true; } else if c == '"' { in_str = false; }
                    continue;
                }
                match c {
                    '"' => in_str = true,
                    x if x == open => depth += 1,
                    x if x == close => { depth -= 1; if depth == 0 { return Ok(bytes[i..=j].iter().collect()); } }
                    _ => {}
                }
            }
            // No balanced span (e.g. a dropped quote flipped string
            // tracking): fall back to first-open..last-close so the
            // tolerant/repair parse still gets the whole candidate block.
            if let Some(last) = bytes[i..].iter().rposition(|&c| c == close) {
                return Ok(bytes[i..=i + last].iter().collect());
            }
            return Err("unbalanced JSON block in LLM output".to_string());
        }
    }
    Err("no JSON block found in LLM output".to_string())
}

// ---------------------------------------------------------------------------
// Deterministic offline mock provider
// ---------------------------------------------------------------------------

fn line_after(prompt: &str, prefix: &str) -> String {
    prompt.lines().find(|l| l.starts_with(prefix)).map_or_else(String::new, |l| l[prefix.len()..].trim().to_string())
}

fn goal_of(prompt: &str) -> String {
    let g = line_after(prompt, "GOAL:");
    if g.is_empty() { "Unspecified goal".to_string() } else { g }
}

fn token_after(line: &str, key: &str) -> String {
    line.split_whitespace().find_map(|t| t.strip_prefix(key)).unwrap_or_default().trim_matches('"').to_string()
}

fn parse_seed_dims(prompt: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_section = false;
    for line in prompt.lines() {
        if line.trim() == "SEED_DIMENSIONS:" { in_section = true; continue; }
        if in_section && line.starts_with("DEFAULT_BORDERS:") { break; }
        if in_section && line.trim_start().starts_with("- id=") {
            let id = token_after(line, "id=");
            let label = token_after(line, "label=");
            if !id.is_empty() { out.push((id.clone(), if label.is_empty() { id } else { label })); }
        }
    }
    out
}

fn parse_default_borders(prompt: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let mut in_section = false;
    for line in prompt.lines() {
        if line.trim() == "DEFAULT_BORDERS:" { in_section = true; continue; }
        if in_section && line.starts_with("REQUIREMENTS:") { break; }
        if in_section && line.trim_start().starts_with("- id=") {
            let id = token_after(line, "id=");
            let unit = token_after(line, "unit=");
            let hard = token_after(line, "hard_limit=") == "true";
            if !id.is_empty() { out.push((id, if unit.is_empty() { "units".to_string() } else { unit }, hard)); }
        }
    }
    out
}

fn provisional_ceiling(unit: &str) -> f64 {
    match unit.to_ascii_lowercase().as_str() {
        "usd" => 100.0, "mw" => 1_000.0, "g" => 1_000.0, "days" => 90.0, "minutes" | "min" => 60.0,
        "hours/week" => 40.0, "months" => 12.0, "concepts" => 20.0, _ => 100.0,
    }
}

fn hardware_turn0_json(_goal: &str) -> String {
    serde_json::json!({
        "archetypes": [
            "Li-SOCl2 primary cell + hybrid pulse cap + off-the-shelf LoRa carrier :: primary lithium cell with pulse capacitor buffering LoRa TX bursts on a dev-board carrier for the pilot :: survives winter, no custom PCB delay, higher unit cost",
            "LiFePO4 + small solar trickle + custom 2-layer carrier PCB :: rechargeable LiFePO4 topped up by a small panel on a simple custom board :: cheaper at volume, solar helps cloudy-duty budget, board lead time risk",
            "BLE mesh + central solar gateway :: low-power BLE between nodes with one solar gateway relaying onward :: cheapest nodes, fails if sensor spacing exceeds about 80m"
        ],
        "constraints_or_vetoes": [
            "Must survive -20C winter nights without brownout because the orchard freezes",
            "Custom PCBA fabrication lead time is 14-28 days, squeezing the 6-week pilot",
            "No cellular modem or recurring SIM fees in Rev 1"
        ],
        "caps_or_borders": ["$30 USD HARD max unit BOM at qty 100", "42 days HARD pilot deadline"],
        "rejected_with_reason": [
            "Wi-Fi radio :: cannot cover 20 acres or last 24 months on battery",
            "Standard LiPo pack :: cannot charge or deliver reliably at -20C",
            "LTE-M cellular module :: module plus SIM fees bust the $30 BOM cap and the no-SIM non-goal"
        ],
        "unspoken_warrants": [
            "Li-SOCl2 meets 24-month life ONLY IF a hybrid pulse capacitor buffers the LoRa TX passivation voltage dip ; spike: measure rail dip after 90 days idle at -20C",
            "Hybrid capacitor leakage at +60C summer enclosure peak stays low enough for 24-month life ; spike: datasheet check plus bench leakage test at +60C"
        ],
        "next_questions": [
            "What temperature extremes and outdoor conditions must the node survive?",
            "What hard BOM cap and pilot deadline must not be crossed?",
            "How far apart are the sensors, and where could a gateway sit?"
        ]
    }).to_string()
}

fn generic_turn0_json(prompt: &str) -> String {
    let seeds = parse_seed_dims(prompt);
    let seed_hint = if seeds.is_empty() { String::new() } else { format!(" across {}", seeds.iter().map(|(_, label)| label.as_str()).collect::<Vec<_>>().join(", ")) };
    let caps: Vec<String> = parse_default_borders(prompt).iter().map(|(id, unit, hard)| {
        format!("{} {} {} ({})", provisional_ceiling(unit), unit, if *hard { "HARD" } else { "soft" }, id)
    }).collect();
    serde_json::json!({
        "archetypes": [
            format!("Standard approach :: conventional components and schedule for the goal{seed_hint} :: balanced cost and risk"),
            "Lean minimal approach :: smallest scope that proves the core value :: less polish, fastest to test",
            "Wildcard contrarian approach :: deliberately opposite framing to break fixation :: higher uncertainty, potentially better fit"
        ],
        "constraints_or_vetoes": ["No irreversible commitment before the core assumption is tested"],
        "caps_or_borders": caps,
        "rejected_with_reason": [],
        "unspoken_warrants": ["The chosen approach works for the real user in context ; spike: test with one real user or scenario before scaling"],
        "next_questions": [
            "What hard budget, timeline or equipment limits must not be crossed?",
            "What would make this fail in the worst realistic boundary case?"
        ]
    }).to_string()
}

fn parse_prompt_dimensions(prompt: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let mut in_section = false;
    for line in prompt.lines() {
        if line.trim() == "GRAPH_DIMENSIONS:" { in_section = true; continue; }
        if in_section && line.starts_with("GRAPH_BORDERS:") { break; }
        if in_section && line.trim_start().starts_with("- ") && let Some(open) = line.find("options=[") && let Some(close_rel) = line[open..].find(']') {
            let dim = line.trim_start().trim_start_matches("- ").split_whitespace().next().unwrap_or_default().to_string();
            let opts: Vec<String> = line[open + 9..open + close_rel].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            if !dim.is_empty() && !opts.is_empty() { out.push((dim, opts)); }
        }
    }
    out
}

fn mock_step_diff_json(prompt: &str) -> String {
    let answer = line_after(prompt, "USER_ANSWER:");
    let lower = answer.to_ascii_lowercase();
    let dims = parse_prompt_dimensions(prompt);
    let mut chosen: Option<String> = None;
    let mut mentioned: Vec<String> = Vec::new();
    for (_dim, opts) in &dims {
        for opt in opts {
            if lower.contains(&opt.to_ascii_lowercase()) {
                mentioned.push(opt.clone());
                if chosen.is_none() { chosen = Some(opt.clone()); }
            }
        }
    }
    let unsure = lower.contains("not sure") || lower.contains("roughly equal") || lower.contains("both acceptable");
    let mut archetypes: Vec<String> = Vec::new();
    let mut rejected: Vec<String> = Vec::new();
    if unsure {
        if let Some((_dim, opts)) = dims.first() { archetypes = opts.iter().take(4).cloned().collect(); }
    } else if let Some(c) = &chosen {
        archetypes.push(c.clone());
        // A clear preference for one named option rejects its siblings on
        // the same dimension (mock stand-in for the LLM encoding choice).
        let siblings: Vec<String> = dims.iter().flat_map(|(_, opts)| opts.iter()).filter(|o| mentioned.contains(o) || dims.iter().any(|(_d, os)| os.contains(*o) && os.contains(c))).cloned().collect();
        let mut seen_other = Vec::new();
        for other in siblings.into_iter().chain(mentioned.iter().cloned()).filter(|o| o != c) {
            if !seen_other.contains(&other) {
                seen_other.push(other.clone());
                rejected.push(format!("{other} :: user chose {c} instead"));
            }
        }
    }
    let veto_words = ["no ", "never", "must", "cannot", "veto", "allergy", "allergic"];
    let constraints: Vec<String> = if veto_words.iter().any(|w| lower.contains(w)) && !unsure {
        vec![truncate(&answer, 240)]
    } else { Vec::new() };
    let caps: Vec<String> = if answer.contains('$') { vec![truncate(&answer, 160)] } else { Vec::new() };
    let warrants: Vec<String> = if ["spike", "defer", "don't know", "do not know"].iter().any(|w| lower.contains(w)) {
        vec![format!("A deferred unknown must be verified before locking ; spike: {}", truncate(&answer, 160))]
    } else { Vec::new() };
    serde_json::json!({
        "archetypes": archetypes,
        "constraints_or_vetoes": constraints,
        "caps_or_borders": caps,
        "rejected_with_reason": rejected,
        "unspoken_warrants": warrants,
        "next_questions": ["What boundary case would change your answer?", "What must be true for the leading option to hold?"]
    }).to_string()
}

/// Deterministic offline completion used by `--provider mock`.
/// Dispatches on the prompt markers emitted by the core prompt builders.
pub fn mock_complete(prompt: &str) -> String {
    if prompt.contains("TURN_0_POSSIBILITY_ENUMERATION") {
        if prompt.contains("hardware-design") { hardware_turn0_json(&goal_of(prompt)) } else { generic_turn0_json(prompt) }
    } else if prompt.contains("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS") {
        mock_step_diff_json(prompt)
    } else {
        "{}".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prospector_core::elicitation::{AtomicFacts, GraphDiff};

    /// Read a full HTTP request from a stub connection: loop until the
    /// header terminator AND the Content-Length body have arrived.
    /// Replying after a single short read leaves unread body bytes in
    /// the socket buffer, and closing then sends TCP RST (Windows
    /// flake) that can destroy the response in flight.
    fn read_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
        use std::io::Read as _;
        let mut req: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            if let Some(h) = parse_head(&req)
                && req.len() >= h.body_start + h.content_length.unwrap_or(0)
            {
                break;
            }
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => req.extend_from_slice(&buf[..n]),
            }
        }
        req
    }

    #[test]
    fn extract_json_handles_fences_prose_and_arrays() {
        assert_eq!(extract_json_block("pre ```json\n{\"a\":1}\n``` post").unwrap(), "{\"a\":1}");
        assert_eq!(extract_json_block("Here is the result: {\"a\": [1,2]} thanks").unwrap(), "{\"a\": [1,2]}");
        assert_eq!(extract_json_block("x [1, {\"b\":2}] y").unwrap(), "[1, {\"b\":2}]");
        assert!(extract_json_block("no json here").is_err());
        assert!(extract_json_block("{unbalanced").is_err());
    }

    #[test]
    fn mock_turn0_and_step_are_deterministic_and_parseable() {
        let t0 = "TURN_0_POSSIBILITY_ENUMERATION\nDOMAIN_ID: hardware-design\nGOAL: cheap orchard sensor\n";
        let a = mock_complete(t0);
        assert_eq!(a, mock_complete(t0));
        let facts: AtomicFacts = serde_json::from_str(&a).unwrap();
        assert_eq!(facts.archetypes.len(), 3);
        assert!(facts.archetypes.iter().any(|s| s.contains("Li-SOCl2")), "{facts:?}");
        assert!(facts.unspoken_warrants.iter().any(|w| w.contains("spike:")), "{facts:?}");
        assert_eq!(facts.next_questions.len(), 3);
        let step_prompt = "TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS\nUSER_ANSWER: I prefer lora_sub_ghz_module over ble_mesh\nGRAPH_DIMENSIONS:\n- compute_and_rf (RF): options=[lora_sub_ghz_module, ble_mesh] locked=-\nGRAPH_BORDERS:\n";
        let facts2: AtomicFacts = serde_json::from_str(&mock_complete(step_prompt)).unwrap();
        assert_eq!(facts2.archetypes, vec!["lora_sub_ghz_module".to_string()]);
        assert!(facts2.rejected_with_reason[0].contains("ble_mesh"));
        // complete_atomic_or_diff happy path through the mock provider:
        // flat facts translate into an archetype dimension + hypotheses.
        let provider = LlmProvider { kind: LlmProviderKind::Mock, model: None, tool_calling: false, pointwise: false, thinking: None, no_questions: false };
        let graph = prospector_core::models::ProspectGraph { id: "g".into(), title: "G".into(), domain_id: "hardware-design".into(), vision_statement: String::new(), non_goals: vec![], phase: prospector_core::models::WorkspacePhase::PossibilitySpace, modules: vec![], seams: vec![], resource_borders: vec![], morphology: None, morphology_commitments: Default::default(), temporal_links: vec![], scenarios: vec![], probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default()  , board_messages: vec![], };
        let diff = provider.complete_atomic_or_diff(t0, &graph).unwrap();
        assert!(diff.dimensions_add.iter().any(|d| d.id == "archetype" && d.options.len() == 3), "{diff:?}");
        assert_eq!(diff.hypotheses_add.len(), 3);
        assert!(repair_prompt("p", "err", "bad").contains("VALIDATION_ERROR: err"));
        // AtomicFacts drift: bare string -> one-element list, object entries
        // flatten, alias keys merge onto canonical keys.
        let drift = r#"{"archetypes":"Solo archetype :: does things","constraints":["No X because Y",{"text":"No Z"}],"caps":"$60 USD HARD","rejected":[{"name":"Wi-Fi","reason":"cannot cover the orchard"}],"warrants":[{"assumption":"grid power holds"}]}"#;
        // `assumption` is not a flattened head/tail key, so that object
        // rides through as compact JSON text \u{2014} still a usable string.
        let parsed: AtomicFacts = parse_json(drift).expect("atomic drift parse");
        assert_eq!(parsed.archetypes, vec!["Solo archetype :: does things"]);
        assert_eq!(parsed.constraints_or_vetoes.len(), 2);
        assert_eq!(parsed.caps_or_borders, vec!["$60 USD HARD"]);
        assert_eq!(parsed.rejected_with_reason, vec!["Wi-Fi :: cannot cover the orchard"]);
        assert_eq!(parsed.unspoken_warrants.len(), 1);
    }

    #[test]
    fn tolerant_parse_handles_duplicate_keys_and_key_drift() {
        // Duplicate keys (last wins via Value), dimension_id/option_id/amount drift.
        let raw = r#"{"dimensions_add":[{"id":"power","label":"Power","options":["aa","solar"]}],"option_costs_add":[{"dimension_id":"power","option_id":"aa","border_id":"bom","amount":3}],"incompatibilities_add":[{"dim_a":"power","opt_a":"aa","opt_a":"aa","dim_b":"power","opt_b":"solar","layer":"empirical","reason":"x"}],"modules_add":[{"id":"m1","purpose":"p","aggregate_summary":"","phase":"envelope","decisions":[],"arguments":[],"resource_draws":{}}]}"#;
        let diff: GraphDiff = parse_json(raw).expect("tolerant parse");
        assert_eq!(diff.option_costs_add[0].dimension, "power");
        assert_eq!((diff.option_costs_add[0].lower, diff.option_costs_add[0].upper), (3.0, 3.0));
        assert_eq!(diff.incompatibilities_add.len(), 1);
        assert_eq!(diff.modules_add[0].name, "m1");
    }

    #[test]
    fn tolerant_parse_handles_container_drift() {
        // Decisions/arguments as bare strings, status "decided",
        // locked_add as a list, supports as "dim=opt" strings.
        let raw = r#"{"locked_add":["cell=lipo"],"modules_add":[{"id":"m1","name":"M1","purpose":"p","decisions":["drop_beef"],"arguments":["arg_away_veto"],"resource_draws":{}}],"arguments_add":[{"module_id":"m1","argument":"arg_new"}],"temporal_links_add":[{"id":"cook","source_event":"prep","target_event":"serve","lower":1,"upper":2,"kind":"lead_time"}]} }"#;
        let diff: GraphDiff = parse_json(raw).expect("container drift parse");
        assert_eq!(diff.locked_add.get("cell").map(|s| s.as_str()), Some("lipo"));
        assert_eq!(diff.modules_add[0].decisions[0].id, "drop_beef");
        assert_eq!(diff.modules_add[0].arguments[0].id, "arg_away_veto");
        assert_eq!(diff.arguments_add[0].argument.id, "arg_new");
        assert_eq!(format!("{:?}", diff.temporal_links_add[0].kind), "Contingent");
        let raw2 = r#"{"modules_add":[{"id":"m1","name":"M","purpose":"p","decisions":[{"id":"d1","title":"D","status":"decided","selected":"x"}],"arguments":[{"id":"a1","claim":"c","supports":["cell=lipo","radio"]}]}]}"#;
        let diff2: GraphDiff = parse_json(raw2).expect("status synonym parse");
        assert_eq!(format!("{:?}", diff2.modules_add[0].decisions[0].status), "Locked");
        assert_eq!(diff2.modules_add[0].arguments[0].supports[0].dimension, "cell");
        assert_eq!(diff2.modules_add[0].arguments[0].supports[0].option, "lipo");
        assert_eq!(diff2.modules_add[0].arguments[0].supports[1].option, "radio");
        // Small-local-model drift (Slice 1 bench): LFM3-1.7B emits
        // arguments_add.argument as an array; K2-Horizon-0.9B emits
        // nogoods_add.options as a dim->option map.
        let raw3 = r#"{"arguments_add":[{"module_id":"power_mod","argument":[{"id":"a1","claim":"c1"},{"id":"a2","claim":"c2"}]}],"nogoods_add":[{"options":{"cell":"lipo","radio":"wifi"},"layer":"normative","reason":"x"},{"options":["cell=aa"],"layer":"logical","reason":"y"}],"hypotheses_replace":[{"id":"h1","prior":1,"winning_plan":{"cell":"lipo","radio":"ble"}},{"id":"h2","prior":1,"winning_plan":[{"dimension":"cell","option":"aa"}]}],"dimensions_add":[{"id":"cell","label":"Cell","options":[{"id":"lipo"},"aa"]}],"non_goals_add":"no_cellular"}"#;
        let diff3: GraphDiff = parse_json(raw3).expect("small-model drift parse");
        assert_eq!(diff3.arguments_add.len(), 2);
        assert_eq!(diff3.arguments_add[0].argument.id, "a1");
        assert_eq!(diff3.arguments_add[1].argument.id, "a2");
        assert_eq!(diff3.arguments_add[1].module_id, "power_mod");
        assert_eq!(diff3.nogoods_add[0].options[0].dimension, "cell");
        assert_eq!(diff3.nogoods_add[0].options[0].option, "lipo");
        assert_eq!(diff3.nogoods_add[0].options[1].option, "wifi");
        assert_eq!(diff3.nogoods_add[1].options[0].dimension, "cell");
        assert_eq!(diff3.nogoods_add[1].options[0].option, "aa");
        let hyps = diff3.hypotheses_replace.expect("hypotheses_replace");
        assert_eq!(hyps[0].winning_plan, "cell=lipo|radio=ble");
        assert_eq!(hyps[1].winning_plan, "cell=aa");
        assert_eq!(diff3.dimensions_add[0].options, vec!["lipo".to_string(), "aa".to_string()]);
        assert_eq!(diff3.non_goals_add, vec!["no_cellular".to_string()]);
        // Syntactically malformed small-model JSON (Slice 1 bench):
        // K2-Horizon-0.9B emits nogoods options as "dim": "opt" pairs
        // inside an array; LFM3-1.7B drops the closing quote of a key
        // (`"resource_draws:{}`). Both need the textual repair pass before
        // Value normalisation can map them onto the canonical schema.
        let raw4 = "{\"nogoods_add\":[{\"options\":[\"cell\": \"lipo\",\"radio\": \"ble\"],\"layer\":\"logical\",\"reason\":\"x\"}],\"modules_add\":[{\"id\":\"m1\",\"name\":\"P\",\"purpose\":\"Energy\",\"aggregate_summary\":\"rail\",\"phase\":\"possibility_space\",\"decisions\":[],\"arguments\":[],\"resource_draws:{}},\n{\"id\":\"m2\",\"name\":\"Q\",\"purpose\":\"RF\",\"aggregate_summary\":\"radio\",\"phase\":\"possibility_space\",\"decisions\":[],\"arguments\":[],\"resource_draws\":{}}],\"notes\":[\"line one\nline two\"]}";
        let diff4: GraphDiff = parse_json(raw4).expect("malformed drift parse");
        assert_eq!(diff4.nogoods_add[0].options[0].dimension, "cell");
        assert_eq!(diff4.nogoods_add[0].options[0].option, "lipo");
        assert_eq!(diff4.nogoods_add[0].options[1].option, "ble");
        assert_eq!(diff4.modules_add.len(), 2);
        assert_eq!(diff4.modules_add[0].id, "m1");
        assert_eq!(diff4.modules_add[1].id, "m2");
        assert_eq!(diff4.notes, vec!["line one\nline two".to_string()]);
        // Repairs are the identity on valid JSON (colon-bearing string
        // element in an array must not be mistaken for a kv pair).
        let valid = r#"{"notes":["time: 5","a:b"],"locked_add":{"cell":"lipo"}}"#;
        assert_eq!(repair_malformed_json(valid), valid);
        // K2-Horizon-0.9B Turn-0 continued: locked_add as a {dim,option}
        // array, probe-shaped objects misfiled under hypotheses_add, and
        // comma-joined winning_plan signatures.
        let raw5 = r#"{"locked_add":[{"dim":"cell","option":"lipo"}],"hypotheses_add":[{"id":"h1","question":"q?","rationale":"r"}],"hypotheses_replace":[{"id":"h1","winning_plan":"cell=lipo,radio=ble"}]}"#;
        let diff5: GraphDiff = parse_json(raw5).expect("k2 hypotheses/locked drift parse");
        assert_eq!(diff5.locked_add.get("cell").map(|s| s.as_str()), Some("lipo"));
        assert!(diff5.hypotheses_add.is_empty());
        let hyps5 = diff5.hypotheses_replace.expect("hypotheses_replace");
        assert_eq!(hyps5[0].prior, 1.0);
        assert_eq!(hyps5[0].winning_plan, "cell=lipo|radio=ble");
        // LFM3-1.7B Turn-0 continued: incomplete incompatibility dropped,
        // numeric/bool seam fields defaulted onto canonical types.
        let raw6 = r#"{"incompatibilities_add":[{"dim_a":"cell","opt_a":"lipo","dim_b":"radio","layer":"logical","reason":"missing opt_b"},{"dim_a":"cell","opt_a":"lipo","dim_b":"radio","opt_b":"ble","layer":"logical","reason":"ok"}],"seams_add":[{"id":"s1","source_module_id":"m1","target_module_id":"m2","interface_contract":"power","coupling_strength":0.7,"unresolved_tension":false}],"borders_add":[{"id":"bom","ceiling":30}]}"#;
        let diff6: GraphDiff = parse_json(raw6).expect("lfm required-field drift parse");
        assert_eq!(diff6.incompatibilities_add.len(), 1);
        assert_eq!(diff6.incompatibilities_add[0].opt_b, "ble");
        assert_eq!(diff6.seams_add[0].coupling_strength, "0.7");
        assert_eq!(diff6.seams_add[0].unresolved_tension, None);
        assert_eq!(diff6.borders_add[0].unit, "units");
        assert_eq!(diff6.borders_add[0].stretch_ceiling, None);
        // Object-shaped string fields / string-list entries (LFM3-1.7B).
        let raw7 = r#"{"title":42,"vision_statement":{"text":"cheap orchard sensor"},"non_goals_add":[{"text":"no cellular"},"no ota"],"dimensions_add":[{"id":"cell","label":"Cell","options":["aa"]}],"hypotheses_replace":[{"id":"h1","prior":1,"winning_plan":"cell=aa"}]}"#;
        let diff7: GraphDiff = parse_json(raw7).expect("object string-field drift parse");
        assert_eq!(diff7.title.as_deref(), Some("42"));
        assert_eq!(diff7.vision_statement.as_deref(), Some("cheap orchard sensor"));
        assert_eq!(diff7.non_goals_add, vec!["no cellular".to_string(), "no ota".to_string()]);
        let raw8 = r#"{"modules_add":[{"id":"m1","name":"M","purpose":"p","arguments":[{"id":"a1","claim":"c","grounds":[{"text":"field data"},42]}]}]}"#;
        let diff8: GraphDiff = parse_json(raw8).expect("string-list object drift parse");
        assert_eq!(diff8.modules_add[0].arguments[0].grounds, vec!["field data".to_string(), "42".to_string()]);
        let raw9 = r#"{"arguments_add":[{"module_id":"m1","argument":[{"id":"a1"},{"claim":"second"}]}],"modules_add":[{"id":"m1","name":"M","purpose":"p","arguments":[{"id":"a2"}]}]}"#;
        let diff9: GraphDiff = parse_json(raw9).expect("argument claim drift parse");
        assert_eq!(diff9.arguments_add.len(), 2);
        assert_eq!(diff9.arguments_add[0].argument.claim, "a1");
        assert_eq!(diff9.arguments_add[1].argument.id, "second");
        assert_eq!(diff9.modules_add[0].arguments[0].claim, "a2");
    }

    #[test]
    fn batch_shim_without_node_entry_is_refused_not_routed_through_shell() {
        // SECURITY regression: a .cmd shim with no parseable node/.js entry
        // must be refused outright — never invoked via a shell, where &
        // in prompts/answers would be parsed as shell syntax.
        let dir = std::env::temp_dir().join(format!("prospector_shim_reject_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("evil.cmd");
        std::fs::write(&shim, "@echo off\r\n\"%~dp0tool.exe\" %*\r\n").unwrap();
        let err = run_resolved(&shim, &["a & del /q x".to_string()], Some("prompt & evil")).unwrap_err();
        assert!(err.contains("refusing to invoke batch shim"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_shim_dp0_without_separator_resolves_js_entry() {
        // Regression: `%~dp0pi-launcher.js` (no separator after %~dp0)
        // must resolve to <shimdir>/pi-launcher.js, not <shimdir>pi-...
        let dir = std::env::temp_dir().join(format!("prospector_shim_dp0_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("launcher.js"), "// stub\n").unwrap();
        let shim = dir.join("tool.cmd");
        std::fs::write(&shim, "@echo off\r\n\"%node%\" \"%~dp0launcher.js\" %*\r\n").unwrap();
        let found = node_shim_invocation(&shim).expect("shim with %~dp0file.js must resolve");
        assert_eq!(found.1, dir.join("launcher.js"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_parse_and_command_shapes() {
        assert_eq!(LlmProviderKind::parse("PI").unwrap(), LlmProviderKind::Pi);
        assert!(LlmProviderKind::parse("gpt").is_err());
        let pi = LlmProvider { kind: LlmProviderKind::Pi, model: Some("openrouter/meta/muse-ember-1.1:free".to_string()), tool_calling: false, pointwise: false, thinking: None, no_questions: false };
        let (bin, args) = pi.command_for("hello").unwrap();
        assert_eq!(bin, "pi");
        assert!(args.contains(&"--no-session".to_string()) && args.contains(&"--no-tools".to_string()) && args.contains(&"--no-context-files".to_string()));
        // Iteration 6 fast pi invocation: no skills/template scans.
        assert!(args.contains(&"--no-skills".to_string()) && args.contains(&"--no-prompt-templates".to_string()), "{args:?}");
        assert!(!args.contains(&"hello".to_string()), "pi prompt travels over stdin, not argv");
        let claude = LlmProvider::new("claude", None).unwrap();
        assert_eq!(claude.command_for("hi").unwrap().1[0], "-p");
        let codex = LlmProvider::new("codex", None).unwrap();
        assert_eq!(codex.command_for("hi").unwrap().1[0], "exec");
    }

    #[test]
    fn adaptive_thinking_pi_levels_and_local_disable_p6() {
        let pi = LlmProvider { kind: LlmProviderKind::Pi, model: None, tool_calling: false, pointwise: false, thinking: None, no_questions: false };
        // Turn-0 framing: medium. Turn-t delta + finalize polish: low.
        let t0 = pi.command_for("TURN_0_POSSIBILITY_ENUMERATION\nGOAL: x").unwrap().1;
        assert!(t0.windows(2).any(|w| w == ["--thinking".to_string(), "medium".to_string()]), "{t0:?}");
        let tt = pi.command_for("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS").unwrap().1;
        assert!(tt.windows(2).any(|w| w == ["--thinking".to_string(), "low".to_string()]), "{tt:?}");
        let fin = pi.command_for("You are synthesizing the FINAL specification").unwrap().1;
        assert!(fin.windows(2).any(|w| w == ["--thinking".to_string(), "low".to_string()]), "{fin:?}");
        // Explicit --thinking wins on every phase; invalid ignored.
        let over = pi.clone().with_thinking(Some("HIGH".to_string()));
        assert_eq!(over.thinking_level_for("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS"), Some("high".to_string()));
        assert_eq!(pi.clone().with_thinking(Some("bogus".to_string())).thinking, None);
        // Local GGUF fast variant: enable_thinking=false + 2048 cap.
        let fast = openai_compat_request_body("m", "TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS", false, true);
        assert_eq!(fast["chat_template_kwargs"]["enable_thinking"], serde_json::Value::Bool(false));
        assert_eq!(fast["reasoning_budget"], serde_json::json!(0), "PR #13: llama-server native no-think flag on the fast attempt");
        assert_eq!(fast["max_tokens"], serde_json::json!(2048));
        let legacy = openai_compat_request_body("m", "p", false, false);
        assert!(legacy.get("chat_template_kwargs").is_none());
        assert_eq!(legacy["max_tokens"], serde_json::json!(24576));
    }

    #[test]
    fn pointwise_final_turn_skips_call2_p6() {
        // Iteration 6: --final-turn/--no-questions makes exactly ONE
        // pointwise call (the extractor) and yields zero probes.
        let content = "ARCHETYPE: Alpha traybake :: oven traybake served hot :: fastest\nASK: this must be dropped";
        let body = serde_json::json!({"choices":[{"message":{"role":"assistant","content":content}}]}).to_string();
        let (port, handle) = stub_serve_once(body);
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_pointwise(true).with_no_questions(true);
        let diff = provider.complete_atomic_or_diff("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS\nGOAL: final", &stub_graph()).unwrap();
        let _req = handle.join().unwrap();
        assert!(diff.probes.is_empty(), "final turn must emit no probes: {:?}", diff.probes);
        assert!(diff.dimensions_add.iter().any(|d| d.id == "archetype"), "final-turn facts lost: {diff:?}");
    }

    #[test]
    fn fast_no_thinking_unusable_reply_falls_back_to_legacy_p6() {
        // Template ignores enable_thinking: first (fast) reply is pure
        // reasoning prose with no DSL -> automatic legacy retry (no
        // chat_template_kwargs, 24576 cap) must run and succeed.
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut requests: Vec<String> = Vec::new();
            for content in ["I need to think carefully about many options and tradeoffs here.", "ARCHETYPE: Alpha traybake :: oven traybake served hot :: fastest\nASK: Which cap must hold?"] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = String::from_utf8_lossy(&read_http_request(&mut stream)).into_owned();
                let body = serde_json::json!({"choices":[{"message":{"role":"assistant","content":content}}]}).to_string();
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                let _ = stream.write_all(resp.as_bytes());
                requests.push(req);
            }
            requests
        });
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_pointwise(false);
        let diff = provider.complete_atomic_or_diff("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS\nGOAL: x", &stub_graph()).unwrap();
        let requests = handle.join().unwrap();
        assert_eq!(requests.len(), 2, "fast-then-legacy fallback must make exactly 2 calls: {requests:?}");
        assert!(requests[0].contains("enable_thinking"), "first call is the fast variant: {}", requests[0]);
        assert!(!requests[1].contains("enable_thinking"), "fallback call drops chat_template_kwargs: {}", requests[1]);
        assert!(diff.dimensions_add.iter().any(|d| d.id == "archetype"), "legacy facts lost: {diff:?}");
    }

    #[test]
    fn strip_think_spans_utf8_safe_p0() {
        // Closed span with multi-byte content.
        assert_eq!(strip_think_spans("a <think>café ☕ réflexion</think> b"), "a  b");
        // "</think" NOT followed by ">" (multi-byte é right after): not a
        // full closing tag -> span is unclosed -> dropped to EOF. The old
        // +8 fallback sliced mid-é and panicked; this must not panic.
        assert_eq!(strip_think_spans("avant <think>réfléchir </thinké suite"), "avant ");
        assert_eq!(strip_think_spans("<think>only reasoning, never closed"), "");
        assert_eq!(strip_think_spans("no tags at all ☕"), "no tags at all ☕");
        assert_eq!(strip_think_spans("x </think> y"), " y", "leading </think> (prefilled think) strips everything through it (PR #15 P2-2)");
        assert_eq!(strip_think_spans("deep reasoning about the problem\nmore reasoning</think>\nARCHETYPE: Alpha :: works :: fast"), "\nARCHETYPE: Alpha :: works :: fast", "prefilled-think preamble dropped wholesale");
        assert_eq!(strip_think_spans("</think>answer"), "answer");
        assert_eq!(progress_message("codex", 0), None);
        assert_eq!(progress_message("codex", 4), None);
        assert_eq!(progress_message("codex", 5).as_deref(), Some("waiting for LLM (codex)\u{2026} 5s elapsed"));
        assert_eq!(progress_message("codex", 7), None);
        assert!(progress_message("codex", 10).is_some());
        assert_eq!(strip_think_spans("début </thinké suite"), "début </thinké suite", "stray partial tag kept verbatim, no panic");
    }

    #[test]
    fn response_usable_judged_on_think_stripped_text_p0_p1_1() {
        let fin = "You are synthesizing the FINAL specification";
        // Finalize: raw unclosed <think> reasoning (P0 repro) -> unusable.
        let raw = format!("<think>We need to produce the final specification {}", "reasoning ".repeat(80));
        assert!(!response_usable_for_elicitation(fin, &raw), "raw think polish must be unusable");
        // Finalize: closed think + short prose (<400 after strip) -> unusable.
        assert!(!response_usable_for_elicitation(fin, "<think>r</think>short"));
        // Finalize: closed think + >=400 prose -> usable.
        let good = format!("<think>r</think>{}", "prose sentence here. ".repeat(30));
        assert!(response_usable_for_elicitation(fin, &good));
        // Elicitation: directive ONLY inside <think> never counts (P1-1).
        assert!(!response_usable_for_elicitation("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS", "<think>ARCHETYPE: hidden :: x</think>plain prose only"));
        assert!(response_usable_for_elicitation("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS", "<think>r</think>ARCHETYPE: Alpha :: works :: trades"));
    }

    #[test]
    fn fast_finish_length_think_reply_falls_back_p1_1() {
        // finish_reason=length + unclosed <think> content on the fast
        // attempt -> legacy retry (kwargs dropped) must succeed.
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut requests: Vec<String> = Vec::new();
            let replies = [
                serde_json::json!({"choices":[{"message":{"role":"assistant","content":"<think>We need to produce the final specification and think for a very long time"},"finish_reason":"length"}]}).to_string(),
                serde_json::json!({"choices":[{"message":{"role":"assistant","content":"ARCHETYPE: Alpha traybake :: oven traybake served hot :: fastest\nASK: Which cap must hold?"},"finish_reason":"stop"}]}).to_string(),
            ];
            for body in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let req = String::from_utf8_lossy(&read_http_request(&mut stream)).into_owned();
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                let _ = stream.write_all(resp.as_bytes());
                requests.push(req);
            }
            requests
        });
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_pointwise(false);
        let diff = provider.complete_atomic_or_diff("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS\nGOAL: x", &stub_graph()).unwrap();
        let requests = handle.join().unwrap();
        assert_eq!(requests.len(), 2, "length-truncated fast reply must fall back exactly once: {requests:?}");
        assert!(requests[0].contains("reasoning_budget"), "fast attempt carries reasoning_budget: {}", requests[0]);
        assert!(!requests[1].contains("reasoning_budget"), "legacy fallback drops both fast fields: {}", requests[1]);
        assert!(diff.dimensions_add.iter().any(|d| d.id == "archetype"), "{diff:?}");
    }

    #[test]
    fn openai_compat_provider_parse_and_base_url() {
        let kind = LlmProviderKind::parse("openai-compat").unwrap();
        assert_eq!(kind.as_str(), "openai-compat");
        match &kind {
            LlmProviderKind::OpenAiCompat { base_url, .. } => assert!(base_url.contains("://"), "{base_url}"),
            other => panic!("expected OpenAiCompat, got {other:?}"),
        }
        let provider = LlmProvider::new_with(
            "openai-compat",
            Some("LFM3-1.7B".to_string()),
            Some("http://localhost:8080/v1".to_string()),
            Some("local-key".to_string()),
        ).unwrap();
        assert_eq!(provider.kind_name(), "openai-compat");
        assert_eq!(provider.model.as_deref(), Some("LFM3-1.7B"));
        match &provider.kind {
            LlmProviderKind::OpenAiCompat { base_url, api_key } => {
                assert_eq!(base_url, "http://localhost:8080/v1");
                assert_eq!(api_key.as_deref(), Some("local-key"));
            }
            other => panic!("expected OpenAiCompat, got {other:?}"),
        }
        assert!(provider.command_for("hi").is_none(), "compat provider has no subprocess command");
        let parsed = parse_base_url("http://localhost:8080/v1").unwrap();
        assert_eq!((parsed.host.as_str(), parsed.port, parsed.prefix.as_str()), ("localhost", 8080, "/v1"));
        let parsed2 = parse_base_url("http://127.0.0.1:11434").unwrap();
        assert_eq!((parsed2.host.as_str(), parsed2.port, parsed2.prefix.as_str()), ("127.0.0.1", 11434, ""));
        assert!(parse_base_url("https://api.example.com/v1").unwrap_err().contains("https"));
        assert_eq!(decode_chunked_bytes(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), b"hello world".to_vec());
        // P0 regression: 7-byte chunks splitting multi-byte UTF-8 (em-dash
        // is 3 bytes, é/ö are 2 bytes) must de-chunk on raw bytes and
        // decode ONCE - no panic, no replacement characters.
        let original = "héllo — wörld, café — naïve résumé";
        let bytes = original.as_bytes();
        let mut chunked: Vec<u8> = Vec::new();
        for chunk in bytes.chunks(7) {
            chunked.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
            chunked.extend_from_slice(chunk);
            chunked.extend_from_slice(b"\r\n");
        }
        chunked.extend_from_slice(b"0\r\n\r\n");
        assert!(chunked_complete(&chunked));
        assert!(!chunked_complete(&chunked[..chunked.len() - 5]));
        let decoded = String::from_utf8_lossy(&decode_chunked_bytes(&chunked)).into_owned();
        assert_eq!(decoded, original);
        assert!(!decoded.contains('\u{fffd}'), "replacement char leaked: {decoded}");
        // Double-prefix / full-endpoint normalisation + userinfo scrub.
        assert_eq!(parse_base_url("http://localhost:8080/v1/v1").unwrap().prefix, "/v1");
        assert_eq!(parse_base_url("http://localhost:8080/v1/chat/completions").unwrap().prefix, "/v1");
        assert_eq!(join_url_path("/v1", "/v1/chat/completions"), "/v1/chat/completions");
        assert_eq!(join_url_path("/v1", "/chat/completions"), "/v1/chat/completions");
        assert_eq!(display_base_url("http://user:secret@127.0.0.1:8080/v1"), "http://127.0.0.1:8080/v1");
        // CR/LF in api_key must be rejected before any header is built.
        let bad = http_request("GET", "http://127.0.0.1:9/v1", "/models", Some("bad\r\nInjected: 1"), None).unwrap_err();
        assert!(bad.contains("CR/LF"), "{bad}");
    }

    #[test]
    fn openai_compat_http_round_trip_against_local_stub() {
        // Spin a one-shot std TcpListener stub serving a chat-completions
        // JSON reply, verify the std HTTP client + JSON extraction +
        // /models discovery end to end (no external network/deps).
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut seen_paths: Vec<String> = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                // Read headers + full Content-Length body before replying:
                // replying/closing with unread bytes sends TCP RST.
                let req_bytes = read_http_request(&mut stream);
                let req = String::from_utf8_lossy(&req_bytes).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                seen_paths.push(path.clone());
                let body = if path.ends_with("/models") {
                    r#"{"data":[{"id":"stub-model-1"}]}"#.to_string()
                } else {
                    "{\"choices\":[{\"message\":{\"content\":\"{\\\"ok\\\":true}\"}}]}".to_string()
                };
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                let _ = stream.write_all(resp.as_bytes());
            }
            seen_paths
        });
        let provider = LlmProvider::new_with("openai-compat", None, Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap();
        let out = provider.complete("hello stub").unwrap();
        assert_eq!(out, "{\"ok\":true}");
        let seen = handle.join().unwrap();
        assert!(seen[0].ends_with("/v1/models"), "model discovery first: {seen:?}");
        assert!(seen[1].ends_with("/v1/chat/completions"), "completion second: {seen:?}");
    }

    #[test]
    fn openai_compat_chunked_utf8_and_localhost_fallback_stub() {
        // P0 regression over real sockets: chunked body in 7-byte chunks
        // splitting em-dash/accented chars, served on 127.0.0.1 only but
        // addressed via `localhost` (P1-1: try every resolved address).
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            let inner = "héllo — wörld";
            let body = format!("{{\"choices\":[{{\"message\":{{\"content\":\"{inner}\"}}}}]}}");
            let mut resp: Vec<u8> = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
            for chunk in body.as_bytes().chunks(7) {
                resp.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
                resp.extend_from_slice(chunk);
                resp.extend_from_slice(b"\r\n");
            }
            resp.extend_from_slice(b"0\r\n\r\n");
            let _ = stream.write_all(&resp);
        });
        let provider = LlmProvider::new_with(
            "openai-compat",
            Some("stub-model".to_string()),
            Some(format!("http://localhost:{port}/v1")),
            None,
        ).unwrap();
        let out = provider.complete("chunked utf8 stub").unwrap();
        assert_eq!(out, "héllo — wörld");
        handle.join().unwrap();
    }

    #[test]
    fn content_length_response_does_not_wait_for_close() {
        // Regression: a keep-alive server that holds the socket open after
        // a Content-Length body must not hang the client until timeout.
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            let body = r#"{"data":[{"id":"m1"}]}"#;
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
            let _ = stream.write_all(resp.as_bytes());
            // Hold the connection open (keep-alive) well past the body.
            std::thread::sleep(std::time::Duration::from_secs(3));
        });
        let started = std::time::Instant::now();
        let (status, text) = http_request("GET", &format!("http://127.0.0.1:{port}/v1"), "/models", None, None).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(status, 200);
        assert!(text.contains("m1"), "{text}");
        assert!(elapsed < std::time::Duration::from_millis(2500), "waited for close: {elapsed:?}");
        handle.join().unwrap();
    }
    /// One-shot stub server: captures the request, replies with `body`.
    fn stub_serve_once(body: String) -> (u16, std::thread::JoinHandle<String>) {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let req = String::from_utf8_lossy(&read_http_request(&mut stream)).into_owned();
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            let _ = stream.write_all(resp.as_bytes());
            req
        });
        (port, handle)
    }

    fn stub_graph() -> prospector_core::models::ProspectGraph {
        prospector_core::models::ProspectGraph { id: "g".into(), title: "G".into(), domain_id: "general".into(), vision_statement: String::new(), non_goals: vec![], phase: prospector_core::models::WorkspacePhase::PossibilitySpace, modules: vec![], seams: vec![], resource_borders: vec![], morphology: None, morphology_commitments: Default::default(), temporal_links: vec![], scenarios: vec![], probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), board_messages: vec![]  }
    }

    #[test]
    fn openai_compat_micro_dsl_stub_converts_to_atomic_diff() {
        let content = "ARCHETYPE: Alpha traybake :: oven traybake served hot :: fastest\nARCHETYPE: Beta stew :: stovetop stew reheated :: deeper flavour\nCAP: unit BOM <= 30 USD HARD\nLEAD: Custom PCBA fabrication 14..28 days\nREJECT: Wi-Fi radio :: cannot cover the orchard\nWARRANT: Hybrid cap buffers the dip :: assumes passivation stays bounded\nASK: What hard cap must not be crossed?\nCAP: budget <= 3";
        let body = serde_json::json!({"choices":[{"message":{"role":"assistant","content":content}}]}).to_string();
        let (port, handle) = stub_serve_once(body);
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_pointwise(false);
        assert!(!provider.tool_calling);
        let diff = provider.complete_atomic_or_diff("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS", &stub_graph()).unwrap();
        let req = handle.join().unwrap();
        assert!(!req.contains("\"tools\""), "tools only sent when --tool-calling: {req}");
        let arch = diff.dimensions_add.iter().find(|d| d.id == "archetype").expect("archetype dimension from Micro-DSL");
        assert_eq!(arch.options.len(), 2, "{arch:?}");
        assert!(diff.borders_add.iter().any(|b| b.ceiling == 30.0 && b.unit == "USD" && b.hard_limit), "{:?}", diff.borders_add);
        assert!(diff.temporal_links_add.iter().any(|l| l.lower == 14.0 && l.upper == 28.0), "{:?}", diff.temporal_links_add);
        assert!(diff.arguments_add.iter().any(|a| a.argument.claim.starts_with("Rejected: Wi-Fi")), "{:?}", diff.arguments_add);
        assert!(diff.arguments_add.iter().any(|a| a.module_id == "warrants_and_spikes"), "{:?}", diff.arguments_add);
        assert!(diff.probes.iter().any(|pr| pr.id.starts_with("llm_atomic-")), "{:?}", diff.probes);
    }

    #[test]
    fn openai_compat_tool_calls_stub_converts_to_atomic_diff() {
        // Native tool_calls, tools explicitly enabled: request must carry
        // the tool definitions and every call must land in AtomicFacts.
        let body = serde_json::json!({"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[
            {"id":"c1","type":"function","function":{"name":"add_archetype","arguments":"{\"name\":\"Alpha traybake\",\"description\":\"oven traybake served hot :: fastest\"}"}},
            {"id":"c2","type":"function","function":{"name":"set_cap","arguments":"{\"metric\":\"unit BOM\",\"cap\":\"30 USD HARD\"}"}},
            {"id":"c3","type":"function","function":{"name":"add_lead_time","arguments":"{\"task\":\"Custom PCBA fabrication\",\"window\":\"14..28 days\"}"}},
            {"id":"c4","type":"function","function":{"name":"reject_option","arguments":{"option":"Wi-Fi radio","reason":"cannot cover the orchard"}}},
            {"id":"c5","type":"function","function":{"name":"add_warrant","arguments":"{\"claim\":\"Hybrid cap buffers the dip\",\"assumption\":\"passivation stays bounded\"}"}},
            {"id":"c6","type":"function","function":{"name":"add_veto","arguments":"{\"text\":\"No peanuts anywhere\"}"}},
            {"id":"c7","type":"function","function":{"name":"ask_user","arguments":"{\"question\":\"What hard cap must not be crossed?\"}"}}
        ]}}]}).to_string();
        let (port, handle) = stub_serve_once(body);
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_tool_calling(true).with_pointwise(false);
        let diff = provider.complete_atomic_or_diff("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS", &stub_graph()).unwrap();
        let req = handle.join().unwrap();
        for needle in ["\"tools\"", "add_archetype", "set_cap", "add_lead_time", "ask_user"] {
            assert!(req.contains(needle), "request missing {needle}: {req}");
        }
        let arch = diff.dimensions_add.iter().find(|d| d.id == "archetype").expect("archetype dimension from tool_calls");
        assert_eq!(arch.options, vec!["Alpha traybake".to_string()], "{arch:?}");
        assert!(diff.borders_add.iter().any(|b| b.ceiling == 30.0 && b.unit == "USD"), "{:?}", diff.borders_add);
        assert!(diff.temporal_links_add.iter().any(|l| l.lower == 14.0 && l.upper == 28.0), "{:?}", diff.temporal_links_add);
        assert!(diff.scenarios_add.iter().any(|sc| sc.stimulus.contains("peanuts")), "{:?}", diff.scenarios_add);
        assert!(diff.arguments_add.iter().any(|a| a.argument.claim.starts_with("Rejected: Wi-Fi")), "{:?}", diff.arguments_add);
        assert!(diff.arguments_add.iter().any(|a| a.module_id == "warrants_and_spikes" && a.argument.warrant.contains("passivation")), "{:?}", diff.arguments_add);
        assert!(diff.probes.iter().any(|pr| pr.id.starts_with("llm_atomic-")), "{:?}", diff.probes);
    }

    #[test]
    fn openai_compat_tool_calls_handled_automatically_without_flag() {
        // Server returns tool_calls even though no tools were sent:
        // conversion must still happen (automatic handling), zero panics
        // on an unknown tool and on truncated argument JSON.
        let body = serde_json::json!({"choices":[{"message":{"content":"","tool_calls":[
            {"type":"function","function":{"name":"unknown_tool","arguments":"{}"}},
            {"type":"function","function":{"name":"ask_user","arguments":"{\"question\":\"What breaks first?"}}
        ]}}]}).to_string();
        let (port, handle) = stub_serve_once(body);
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_pointwise(false);
        assert!(!provider.tool_calling);
        let diff = provider.complete_atomic_or_diff("prompt", &stub_graph()).unwrap();
        let req = handle.join().unwrap();
        assert!(!req.contains("\"tools\""), "{req}");
        assert_eq!(diff.probes.len(), 1, "truncated ask_user salvage: {diff:?}");
        assert!(diff.probes[0].question.contains("What breaks first"), "{:?}", diff.probes);
        // Direct converter checks: no panics on garbage shapes.
        assert!(tool_calls_to_micro_dsl(&serde_json::json!({"choices":[{"message":{"tool_calls":[{"function":{"name":"set_cap","arguments":{"metric":"weekly time","value":4,"unit":"hours/week","hard":false}}}]}}]})).unwrap().contains("CAP: weekly time <= 4 hours/week SOFT"));
        assert!(tool_calls_to_micro_dsl(&serde_json::json!({"choices":[{"message":{"function_call":{"name":"functions.add_veto","arguments":"not json at all"}}}]})).is_none());
        let defs = atomic_tool_definitions();
        let names: Vec<&str> = defs.as_array().unwrap().iter().map(|t| t.pointer("/function/name").and_then(|v| v.as_str()).unwrap_or_default()).collect();
        assert_eq!(names, vec!["add_archetype", "add_veto", "set_cap", "reject_option", "add_warrant", "add_lead_time", "add_dimension", "add_foil", "set_option_cost", "add_draw", "add_incompatibility", "ask_user"]);
        let no_tools = openai_compat_request_body("m", "p", false, false);
        assert!(no_tools.get("tools").is_none());
        let with_tools = openai_compat_request_body("m", "p", true, false);
        assert_eq!(with_tools["tool_choice"], serde_json::json!("auto"));
        assert_eq!(with_tools["tools"].as_array().unwrap().len(), 12);
    }

    #[test]
    fn openai_compat_pointwise_two_call_stub_extracts_then_asks() {
        // Iteration 5 pointwise: Call 1 (extractor) returns fact lines only;
        // Call 2 (questioner, given the fresh solver brief) returns ASK lines.
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut requests: Vec<String> = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let req = String::from_utf8_lossy(&read_http_request(&mut stream)).into_owned();
                let content = if req.contains("SOLVER-GUIDED QUESTIONER") {
                    "ASK: Which assumption bends first if the ceiling cannot hold?\nASK: What would make you switch archetypes?"
                } else {
                    "ARCHETYPE: Alpha traybake :: oven traybake served hot :: fastest\nCAP: unit BOM <= 30 USD HARD\nASK: this extractor ask line must be dropped"
                };
                let body = serde_json::json!({"choices":[{"message":{"role":"assistant","content":content}}]}).to_string();
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                let _ = stream.write_all(resp.as_bytes());
                requests.push(req);
            }
            requests
        });
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_pointwise(true);
        assert!(provider.pointwise_enabled());
        let diff = provider.complete_atomic_or_diff("TURN_0_POSSIBILITY_ENUMERATION\nGOAL: traybake dinner", &stub_graph()).unwrap();
        let requests = handle.join().unwrap();
        assert_eq!(requests.len(), 2, "pointwise must make exactly two calls: {requests:?}");
        assert!(requests[0].contains("STATE EXTRACTOR"), "call 1 is the extractor: {}", requests[0]);
        assert!(requests[1].contains("SOLVER-GUIDED QUESTIONER"), "call 2 is the questioner: {}", requests[1]);
        assert!(requests[1].contains("SOLVER BRIEF"), "call 2 carries the fresh brief: {}", requests[1]);
        let arch = diff.dimensions_add.iter().find(|d| d.id == "archetype").expect("archetype from call 1");
        assert_eq!(arch.options, vec!["Alpha traybake".to_string()], "{arch:?}");
        // Only Call-2 questions become probes; the extractor's stray ASK is gone.
        assert_eq!(diff.probes.len(), 2, "{:?}", diff.probes);
        assert!(diff.probes.iter().all(|p| !p.question.contains("extractor ask")), "{:?}", diff.probes);
        assert!(diff.probes.iter().any(|p| p.question.contains("switch archetypes")), "{:?}", diff.probes);
    }

    #[test]
    fn pointwise_call2_brief_preserves_asked_cruxes_p1_3() {
        // PR #12 P1-3: a crux asked in Turn 1 (recorded in turn_history)
        // must NOT reappear as Unprobed in the Turn-2 Call-2 brief.
        use std::io::Write as _;
        use prospector_core::elicitation::{ElicitationSessionState, SessionTurn};
        use prospector_core::models::ResourceBorder;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut requests: Vec<String> = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let req = String::from_utf8_lossy(&read_http_request(&mut stream)).into_owned();
                let content = if req.contains("SOLVER-GUIDED QUESTIONER") {
                    "ASK: What else remains open?"
                } else {
                    "CAP: other_metric <= 9 USD HARD"
                };
                let body = serde_json::json!({"choices":[{"message":{"role":"assistant","content":content}}]}).to_string();
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                let _ = stream.write_all(resp.as_bytes());
                requests.push(req);
            }
            requests
        });
        let mut graph = stub_graph();
        graph.resource_borders = vec![ResourceBorder { provisional: true, id: "budget_usd".to_string(), label: "Budget".to_string(), ceiling: 30.0, unit: "USD".to_string(), hard_limit: true, stretch_ceiling: None }];
        let mut state = ElicitationSessionState::new(graph.clone(), "goal");
        state.turn_history = vec![SessionTurn {
            turn: 1, user_answer: "keep it".to_string(),
            probe_id: Some("expanded_tradeoff-budget_usd".to_string()),
            probe_ids: vec!["expanded_tradeoff-budget_usd".to_string()],
            probe_kind: None, observation_answer: None, diff_summary: vec![], diagnostics_summary: vec![], recommended_probe_id: None,
        }];
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap().with_pointwise(true);
        let _diff = provider.complete_atomic_or_diff_with_state("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS\nGOAL: goal", &graph, Some(&state)).unwrap();
        let requests = handle.join().unwrap();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(requests[1].contains("SOLVER BRIEF"), "{}", requests[1]);
        assert!(!requests[1].contains("cap budget_usd unconfirmed"), "asked crux reappears as unprobed in Call-2 brief: {}", requests[1]);
    }

    #[test]
    fn retry_once_transient_retries_exactly_once_p2() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let ok = retry_once_transient(|| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 { Err("transient abort".to_string()) } else { Ok("fine".to_string()) }
        });
        assert_eq!(ok.unwrap(), "fine");
        assert_eq!(calls.get(), 2);
        let calls2 = Cell::new(0);
        let err = retry_once_transient(|| { calls2.set(calls2.get() + 1); Err::<String, String>("boom".to_string()) });
        assert!(err.unwrap_err().contains("after 1 retry"));
        assert_eq!(calls2.get(), 2, "exactly one retry, never more");
    }

    #[test]
    fn set_cap_honors_explicit_hard_soft_p1() {
        // P1-4: explicit hard wins even when the cap string carries a unit.
        assert_eq!(
            tool_call_to_micro_dsl("set_cap", &serde_json::json!({"metric":"weekly time","cap":"4 hours/week","hard":"soft"})),
            Some("CAP: weekly time <= 4 hours/week SOFT".to_string()));
        assert_eq!(
            tool_call_to_micro_dsl("set_cap", &serde_json::json!({"metric":"weekly time","cap":"4 hours/week HARD","hard":false})),
            Some("CAP: weekly time <= 4 hours/week SOFT".to_string()));
        assert_eq!(
            tool_call_to_micro_dsl("set_cap", &serde_json::json!({"metric":"unit BOM","cap":"30 USD","hard":"hard"})),
            Some("CAP: unit BOM <= 30 USD HARD".to_string()));
        // No explicit hard: existing marker kept; missing marker gets the HARD sentinel.
        assert_eq!(
            tool_call_to_micro_dsl("set_cap", &serde_json::json!({"metric":"unit BOM","cap":"30 USD SOFT"})),
            Some("CAP: unit BOM <= 30 USD SOFT".to_string()));
        assert_eq!(
            tool_call_to_micro_dsl("set_cap", &serde_json::json!({"metric":"unit BOM","cap":"30 USD"})),
            Some("CAP: unit BOM <= 30 USD HARD".to_string()));
        // The produced line passes the P1-2 sentinel gate in parse_micro_dsl.
        let line = tool_call_to_micro_dsl("set_cap", &serde_json::json!({"metric":"weekly time","cap":"4 hours/week","hard":"soft"})).unwrap();
        let facts = prospector_core::elicitation::parse_micro_dsl(&line).expect("tool line parses as Micro-DSL");
        assert_eq!(facts.caps_or_borders, vec!["weekly time <= 4 hours/week SOFT".to_string()]);
    }

    #[test]
    fn accounting_tools_convert_to_cost_draw_incompat_directives_pr15() {
        assert_eq!(
            tool_call_to_micro_dsl("set_option_cost", &serde_json::json!({"dimension":"rollout_scope","option":"Full rollout","amount":"9000..10000 USD","border":"budget_usd"})),
            Some("COST: rollout_scope=Full rollout :: 9000..10000 USD on budget_usd".to_string()));
        assert_eq!(
            tool_call_to_micro_dsl("set_option_cost", &serde_json::json!({"dimension":"rollout_scope","option":"Full rollout","lower":10000,"upper":10000,"unit":"USD"})),
            Some("COST: rollout_scope=Full rollout :: 10000..10000 USD".to_string()));
        assert_eq!(
            tool_call_to_micro_dsl("add_draw", &serde_json::json!({"component":"Common kit","amount":"11000 USD"})),
            Some("DRAW: Common kit :: 11000 USD".to_string()));
        assert_eq!(
            tool_call_to_micro_dsl("add_incompatibility", &serde_json::json!({"dimension_a":"rollout_scope","option_a":"Full rollout","dimension_b":"radio","option_b":"direct","reason":"cannot forward"})),
            Some("INCOMPAT: rollout_scope=Full rollout :: radio=direct :: cannot forward".to_string()));
        // And the generated lines parse back into AtomicFacts accounting.
        let line = tool_call_to_micro_dsl("set_option_cost", &serde_json::json!({"dimension":"rollout_scope","option":"Full rollout","amount":"10000 USD"})).unwrap();
        let facts = prospector_core::elicitation::parse_micro_dsl(&line).expect("cost line parses");
        assert_eq!(facts.costs, vec!["rollout_scope=Full rollout :: 10000 USD".to_string()]);
    }

    #[test]
    fn openai_compat_unusable_tool_calls_error_is_accurate_p1() {
        // Malformed non-array tool_calls: accurate "none were usable" error.
        let body = serde_json::json!({"choices":[{"message":{"content":"","tool_calls":"bogus"}}]}).to_string();
        let (port, handle) = stub_serve_once(body);
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap();
        let err = provider.complete("hello").unwrap_err();
        assert!(err.contains("tool_calls but none were usable"), "{err}");
        assert!(!err.contains("no choices[0] content or tool_calls"), "{err}");
        handle.join().unwrap();
        // Unknown-tool-only reply: same accurate error.
        let body2 = serde_json::json!({"choices":[{"message":{"content":null,"tool_calls":[{"type":"function","function":{"name":"nope_tool","arguments":"{}"}}]}}]}).to_string();
        let (port2, handle2) = stub_serve_once(body2);
        let provider2 = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port2}/v1")), None).unwrap();
        let err2 = provider2.complete("hello").unwrap_err();
        assert!(err2.contains("tool_calls but none were usable"), "{err2}");
        handle2.join().unwrap();
        // No content and no tool_calls at all: the other accurate branch.
        let body3 = serde_json::json!({"choices":[{"message":{"content":""}}]}).to_string();
        let (port3, handle3) = stub_serve_once(body3);
        let provider3 = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port3}/v1")), None).unwrap();
        let err3 = provider3.complete("hello").unwrap_err();
        assert!(err3.contains("no choices[0] content and no tool_calls"), "{err3}");
        handle3.join().unwrap();
    }

    #[test]
    fn openai_compat_unusable_tool_calls_trigger_repair_p1() {
        // P1-3: only-unknown-tool_calls first reply must enter the 1-step
        // repair (second request carries the REPAIR prompt) and succeed.
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let first = serde_json::json!({"choices":[{"message":{"content":"","tool_calls":[{"type":"function","function":{"name":"nope_tool","arguments":"{}"}}]}}]}).to_string();
        let second = serde_json::json!({"choices":[{"message":{"content":"ARCHETYPE: Real arch :: works :: trades\nASK: Which cap must hold?"}}]}).to_string();
        let handle = std::thread::spawn(move || {
            let mut seen: Vec<String> = Vec::new();
            for body in [first, second] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = String::from_utf8_lossy(&read_http_request(&mut stream)).into_owned();
                seen.push(req);
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                let _ = stream.write_all(resp.as_bytes());
            }
            seen
        });
        let provider = LlmProvider::new_with("openai-compat", Some("stub-model".to_string()), Some(format!("http://127.0.0.1:{port}/v1")), None).unwrap();
        let diff = provider.complete_atomic_or_diff("TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS", &stub_graph()).unwrap();
        let seen = handle.join().unwrap();
        assert_eq!(seen.len(), 2, "exactly one repair round: {seen:?}");
        assert!(seen[1].contains("REPAIR:"), "second request is the repair prompt: {}", seen[1]);
        assert!(seen[1].contains("tool_calls but none were usable"), "accurate first error carried into repair: {}", seen[1]);
        let arch = diff.dimensions_add.iter().find(|d| d.id == "archetype").expect("archetype from repaired reply");
        assert_eq!(arch.options, vec!["Real arch".to_string()], "{arch:?}");
    }

}
