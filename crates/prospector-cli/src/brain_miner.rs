//! Phase 2.2 opt-in local transcript miner & deterministic redactor.
//!
//! Safety invariants:
//! - Redaction runs BEFORE any text leaves the machine (LLM prompt) and
//!   again on every extracted candidate before it is staged.
//! - Mining writes ONLY to the Human Triage Inbox (`inbox.toml` via
//!   [`BrainStore::inbox_add`]); Brain scope files change only when a
//!   human runs `brain approve`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use prospector_core::brain::{BorderHint, BrainStore, MemoryEntry, MemoryKind, MemoryProvenance};

use crate::llm_bridge::LlmProvider;

/// Home directory from `$USERPROFILE` (Windows) or `$HOME` (POSIX).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from))
}

/// Default local transcript roots per source.
pub fn default_transcript_dirs(source: &str) -> Vec<PathBuf> {
    let Some(home) = home_dir() else { return vec![] };
    match source.trim().to_ascii_lowercase().as_str() {
        "claude" => vec![home.join(".claude").join("projects")],
        "pi" => vec![home.join(".pi").join("agent").join("sessions")],
        "codex" => vec![home.join(".codex").join("sessions")],
        "gemini" => vec![home.join(".gemini").join("tmp")],
        "agy" | "antigravity" => vec![home.join(".gemini").join("antigravity-cli").join("brain")],
        _ => vec![],
    }
}

// ---------------------------------------------------------------------------
// Deterministic secret redactor (std-only, no regex)
// ---------------------------------------------------------------------------

fn is_token_char(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' || b == b'-' }
fn is_b64_char(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_' | b'.') }
fn at_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'_' | b'-' | b'.'))
}
fn run_end(bytes: &[u8], mut i: usize, pred: fn(u8) -> bool) -> usize {
    while i < bytes.len() && pred(bytes[i]) { i += 1; }
    i
}
fn starts_with_at(bytes: &[u8], i: usize, pat: &str) -> bool {
    bytes.len() >= i + pat.len() && &bytes[i..i + pat.len()] == pat.as_bytes()
}
fn starts_with_ci_at(bytes: &[u8], i: usize, pat: &str) -> bool {
    bytes.len() >= i + pat.len() && bytes[i..i + pat.len()].eq_ignore_ascii_case(pat.as_bytes())
}
fn is_long_hex(token: &[u8]) -> bool {
    token.len() >= 32 && token.iter().all(|b| b.is_ascii_hexdigit()) && token.iter().any(|b| b.is_ascii_digit()) && token.iter().any(|b| b.is_ascii_hexdigit() && !b.is_ascii_digit())
}
fn is_long_base64(token: &[u8]) -> bool {
    token.len() >= 40 && token.iter().all(|&b| is_b64_char(b) && b != b'.')
        && token.iter().any(|b| b.is_ascii_uppercase()) && token.iter().any(|b| b.is_ascii_lowercase()) && token.iter().any(|b| b.is_ascii_digit())
        && (token.iter().any(|&b| matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')) || token.len() >= 64)
}
fn secret_like(token: &[u8]) -> bool {
    let has_digit = token.iter().any(|b| b.is_ascii_digit());
    let has_alpha = token.iter().any(|b| b.is_ascii_alphabetic());
    (token.len() >= 12 && has_digit && has_alpha) || token.len() >= 20
}
fn is_placeholder(token: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(token).to_ascii_lowercase();
    matches!(lower.as_str(), "" | "null" | "none" | "true" | "false" | "undefined" | "nil")
}

fn redact_private_key_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let Some(begin) = rest.find("-----BEGIN") else { out.push_str(rest); break };
        // Header line decides: PEM ("... PRIVATE KEY-----"), EC/RSA/OPENSSH
        // variants, and PGP ("PGP PRIVATE KEY BLOCK-----") all contain it.
        let header_end = rest[begin..].find('\n').map(|x| begin + x).unwrap_or(rest.len());
        let header = &rest[begin..header_end];
        if !header.contains("PRIVATE KEY") {
            let upto = begin + "-----BEGIN".len();
            out.push_str(&rest[..upto]);
            rest = &rest[upto..];
            continue;
        }
        out.push_str(&rest[..begin]);
        out.push_str("[REDACTED:private_key]");
        let after_begin = &rest[begin..];
        if let Some(end_rel) = after_begin.find("-----END") {
            // Consume through the closing ----- of the END marker line,
            // preserving any trailing text on that line ("... after").
            let after_marker = end_rel + "-----".len();
            if let Some(close_rel) = after_begin[after_marker..].find("-----") {
                rest = &after_begin[after_marker + close_rel + "-----".len()..];
            } else if let Some(close) = after_begin[end_rel..].find('\n') {
                rest = &after_begin[end_rel + close..];
            } else { rest = ""; }
        } else { rest = ""; }
        if rest.is_empty() { break; }
    }
    out
}

fn auth_scheme_second(value: &[u8]) -> Option<&[u8]> {
    for scheme in ["bearer", "basic", "token"] {
        if value.len() > scheme.len() + 1
            && value[..scheme.len()].eq_ignore_ascii_case(scheme.as_bytes())
            && matches!(value[scheme.len()], b' ' | b'\t')
        {
            return value[scheme.len() + 1..].split(|&b| b == b' ' || b == b'\t').find(|tok| !tok.is_empty());
        }
    }
    None
}

fn is_auth_scheme_token(token: &[u8]) -> bool {
    ["bearer", "basic", "token"].iter().any(|s| token.eq_ignore_ascii_case(s.as_bytes()))
}

fn starts_with_placeholder(token: &[u8]) -> bool {
    token.starts_with(b"[REDACTED:")
}

/// If a quote (plain, or backslash-escaped `\"` / `\\"` as found in JSON
/// strings nested inside transcripts) starts at `p`, return
/// (quote_byte, quote_index, was_escaped).
fn escaped_quote_at(bytes: &[u8], p: usize) -> Option<(u8, usize, bool)> {
    if p >= bytes.len() { return None; }
    if matches!(bytes[p], b'"' | b'\'' | b'`') { return Some((bytes[p], p, false)); }
    if bytes[p] == b'\\' {
        let mut r = p;
        while r < bytes.len() && bytes[r] == b'\\' { r += 1; }
        if r < bytes.len() && matches!(bytes[r], b'"' | b'\'' | b'`') {
            return Some((bytes[r], r, true));
        }
    }
    None
}

/// Try a secret assignment at `i`: `api_key = ...`, `"password": "..."`,
/// `{\"password\": \"...\"}` (escaped quotes), `x-api-key: ...`,
/// `DB_PASS=...`, `Authorization: token ...`, and CLI flags
/// (`--password=X`, `--password X`, `--api-key=X`).
/// Returns (replacement, end_index) preserving key/separator/quotes shape.
/// Already-redacted placeholder values are left untouched (idempotence).
fn try_assignment(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) { return None; }
    let mut key_start = i;
    let mut cli_flag = false;
    if bytes[i] == b'-' {
        cli_flag = true;
        key_start = i + 1;
        if key_start < bytes.len() && bytes[key_start] == b'-' { key_start += 1; }
    }
    if key_start >= bytes.len() || !(bytes[key_start].is_ascii_alphabetic() || bytes[key_start] == b'_') { return None; }
    // Quoted keys may contain spaces ("api key"): if the previous byte is
    // an opening quote (plain or escaped), the key runs to its match.
    let quoted_quote = if key_start > 0 && matches!(bytes[key_start - 1], b'"' | b'\'' | b'`') { Some(bytes[key_start - 1]) } else { None };
    let key_end = match quoted_quote {
        Some(q) => bytes[key_start..].iter().position(|&b| b == q).map(|x| key_start + x).unwrap_or_else(|| run_end(bytes, key_start, |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))),
        None => run_end(bytes, key_start, |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
    };
    if key_end - key_start < 3 { return None; }
    let raw_key = String::from_utf8_lossy(&bytes[key_start..key_end]).to_ascii_lowercase();
    let key = raw_key.replace(['-', ' '], "_");
    let strong = ["password", "passwd", "passphrase", "pwd", "secret", "api_key", "apikey", "private_key", "credential", "access_key", "client_secret"].iter().any(|k| key.contains(k))
        || key == "pass" || key.ends_with("pass");
    let weak = key.contains("token") || key.contains("authorization") || key == "auth" || key.contains("_auth") || key.contains("auth_");
    if !strong && !weak { return None; }
    let mut p = key_end;
    let mut skipped_ws = false;
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') { skipped_ws = true; p += 1; }
    // Optional closing quote of a quoted key (plain or escaped `\"`).
    if let Some((_, qpos, _)) = escaped_quote_at(bytes, p) {
        p = qpos + 1;
        while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') { skipped_ws = true; p += 1; }
    }
    if p >= bytes.len() { return None; }
    if bytes[p] == b'=' || bytes[p] == b':' {
        let sep = bytes[p];
        p += 1;
        if sep == b'=' && p < bytes.len() && bytes[p] == b'>' { p += 1; }
        while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') { p += 1; }
    } else if !(cli_flag && skipped_ws) {
        return None;
    }
    let prefix = String::from_utf8_lossy(&bytes[i..p]).into_owned();
    // Quoted value (plain or escaped-quote delimiters).
    if let Some((quote, qpos, escaped_open)) = escaped_quote_at(bytes, p) {
        let val_start = qpos + 1;
        let mut q = val_start;
        while q < bytes.len() && bytes[q] != quote && bytes[q] != b'\n' { q += 1; }
        let value = &bytes[val_start..q];
        // Idempotence: an already-redacted placeholder value is stable.
        if starts_with_placeholder(value) { return None; }
        if auth_scheme_second(value).is_some_and(starts_with_placeholder) { return None; }
        let has_close = q < bytes.len() && bytes[q] == quote;
        let scheme_second = auth_scheme_second(value);
        let should = !is_placeholder(value) && (strong && !value.is_empty()
            || scheme_second.is_some_and(|tok| tok.len() >= 8 || secret_like(tok))
            || (weak && (value.len() >= 8 || secret_like(value)))
            || is_long_hex(value) || is_long_base64(value));
        if should {
            let mut repl = prefix;
            if escaped_open { repl.push_str(&String::from_utf8_lossy(&bytes[p..qpos])); }
            repl.push(quote as char);
            repl.push_str("[REDACTED:secret_assignment]");
            let end = if has_close {
                // Preserve any backslash run before the closing quote.
                let mut bs = q;
                while bs > val_start && bytes[bs - 1] == b'\\' { bs -= 1; }
                if bs < q { repl.push_str(&String::from_utf8_lossy(&bytes[bs..q])); }
                repl.push(quote as char);
                q + 1
            } else { q };
            return Some((repl, end));
        }
        return None;
    }
    // Unquoted value token (stops at whitespace / JSON punctuation).
    let val_start = p;
    let mut q = p;
    while q < bytes.len() && !matches!(bytes[q], b' ' | b'\t' | b'\n' | b'\r' | b',' | b';' | b')' | b']' | b'}' | b'"' | b'\'' | b'`') { q += 1; }
    let mut value_end = q;
    let mut effective: &[u8] = &bytes[val_start..q];
    if is_auth_scheme_token(effective) {
        let mut r = q;
        while r < bytes.len() && (bytes[r] == b' ' || bytes[r] == b'\t') { r += 1; }
        let tok_end = run_end(bytes, r, |b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b',' | b';' | b')' | b']' | b'}' | b'"' | b'\''));
        if tok_end > r { effective = &bytes[r..tok_end]; value_end = tok_end; }
    }
    // Idempotence: placeholder values (incl. scheme-second tokens) are
    // left exactly as-is; re-emitting a placeholder here would strand
    // the original trailing ']' and grow a bracket on every pass.
    if starts_with_placeholder(effective) { return None; }
    let should = !is_placeholder(effective) && ((strong && effective.len() >= 4)
        || (weak && (effective.len() >= 8 || secret_like(effective)))
        || is_long_hex(effective) || is_long_base64(effective));
    if should {
        return Some((format!("{prefix}[REDACTED:secret_assignment]"), value_end));
    }
    None
}

/// Try a well-known secret prefix at `i`; returns end of the secret run.
fn try_prefixed_secret(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) { return None; }
    const PREFIXES: &[(&str, &str)] = &[
        ("sk-ant-", "api_key"), ("sk_live_", "stripe_key"), ("rk_live_", "stripe_key"), ("sk-", "api_key"), ("hf_", "hf_token"), ("glpat-", "gitlab_token"), ("github_pat_", "github_token"),
        ("ghp_", "github_token"), ("gho_", "github_token"), ("ghu_", "github_token"),
        ("ghs_", "github_token"), ("ghr_", "github_token"), ("AIza", "google_api_key"), ("xoxb-", "slack_token"), ("xoxp-", "slack_token"), ("xoxa-", "slack_token"), ("xoxr-", "slack_token"), ("xoxs-", "slack_token"),
    ];
    for (pat, kind) in PREFIXES {
        if starts_with_at(bytes, i, pat) {
            let end = run_end(bytes, i, is_token_char);
            if end - (i + pat.len()) >= 8 {
                return Some((format!("[REDACTED:{kind}]"), end));
            }
            return None;
        }
    }
    // AWS access key id: AKIA/ASIA + 16 upper/digits.
    if (starts_with_at(bytes, i, "AKIA") || starts_with_at(bytes, i, "ASIA"))
        && i + 20 <= bytes.len()
        && bytes[i + 4..i + 20].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return Some(("[REDACTED:aws_key]".to_string(), i + 20));
    }
    None
}

/// Try `Bearer <token>` at `i` (case-insensitive, boundary required).
fn try_bearer(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) || !starts_with_ci_at(bytes, i, "bearer") { return None; }
    let mut p = i + 6;
    if p >= bytes.len() || !(bytes[p] == b' ' || bytes[p] == b'\t') { return None; }
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') { p += 1; }
    let end = run_end(bytes, p, |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=' | b'~'));
    if end - p >= 8 {
        let head = String::from_utf8_lossy(&bytes[i..p]).into_owned();
        return Some((format!("{head}[REDACTED:bearer_token]"), end));
    }
    None
}

/// Try `Basic <base64-creds>` at `i` (long token only, so the common
/// English word "basic" in prose is not redacted).
fn try_basic_auth(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) || !starts_with_ci_at(bytes, i, "basic") { return None; }
    let mut p = i + 5;
    if p >= bytes.len() || !(bytes[p] == b' ' || bytes[p] == b'\t') { return None; }
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') { p += 1; }
    let end = run_end(bytes, p, |b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'));
    let token = &bytes[p..end];
    if token.len() >= 16 && (token.len() >= 24 || token.iter().any(|b| b.is_ascii_digit()) || token.iter().any(|&b| matches!(b, b'+' | b'/' | b'='))) {
        let head = String::from_utf8_lossy(&bytes[i..p]).into_owned();
        return Some((format!("{head}[REDACTED:basic_auth]"), end));
    }
    None
}

/// Try `token <token>` auth scheme at `i` (e.g. `Authorization: token X`
/// reached without an assignment context). Short ordinary words after
/// "token" in prose stay below the length threshold.
fn try_token_scheme(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) || !starts_with_ci_at(bytes, i, "token") { return None; }
    let mut p = i + 5;
    if p >= bytes.len() || !(bytes[p] == b' ' || bytes[p] == b'\t') { return None; }
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') { p += 1; }
    let end = run_end(bytes, p, |b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=' | b'~'));
    if end - p >= 8 {
        let head = String::from_utf8_lossy(&bytes[i..p]).into_owned();
        return Some((format!("{head}[REDACTED:token_scheme]"), end));
    }
    None
}

/// Try curl user-password flags at `i`: `-u user:pass`, `-uuser:pass`,
/// `--user user:pass`, `--user=user:pass` (optionally quoted).
/// Only the password segment is replaced; the user is preserved.
fn try_curl_user(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) || bytes[i] != b'-' { return None; }
    let flag_len = if starts_with_at(bytes, i, "-u") {
        2
    } else if starts_with_ci_at(bytes, i, "--user") {
        6
    } else { return None; };
    let after_flag = i + flag_len;
    if after_flag >= bytes.len() { return None; }
    if flag_len == 6 && !matches!(bytes[after_flag], b' ' | b'\t' | b'=') { return None; }
    let mut p = after_flag;
    if bytes[p] == b'=' { p += 1; } else {
        while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') { p += 1; }
    }
    if p >= bytes.len() { return None; }
    // Quoted or plain token; escaped quotes (`\"`) count as delimiters.
    let (token_start, quote) = match escaped_quote_at(bytes, p) {
        Some((q, qpos, _)) => (qpos + 1, Some(q)),
        None => (p, None),
    };
    let mut token_end = token_start;
    while token_end < bytes.len()
        && bytes[token_end] != b'\n'
        && bytes[token_end] != b'\r'
        && !matches!(bytes[token_end], b' ' | b'\t' | b'"' | b'\'' | b'`' | b',' | b';' | b')' | b']' | b'}' | b'<' | b'>' | b'\\')
    { token_end += 1; }
    if let Some(q) = quote {
        // Token may continue past an escaped-quote delimiter belonging
        // to the outer string only at the closing quote, handled below.
        let mut r = token_start;
        while r < bytes.len() && bytes[r] != q && bytes[r] != b'\n' { r += 1; }
        token_end = r;
    }
    let token = &bytes[token_start..token_end];
    let colon = token.iter().position(|&b| b == b':')?;
    if colon + 1 >= token.len() { return None; }
    let pass = &token[colon + 1..];
    // `-u https://...` is a bare username followed by a URL, not user:pass.
    if pass.starts_with(b"/") { return None; }
    // Idempotence: already-redacted curl passwords stay stable.
    if starts_with_placeholder(pass) { return None; }
    let mut repl = String::from_utf8_lossy(&bytes[i..token_start + colon + 1]).into_owned();
    repl.push_str("[REDACTED:curl_password]");
    let mut end = token_end;
    if let Some(q) = quote
        && end < bytes.len() && bytes[end] == q {
        // Preserve a backslash run before the closing quote.
        let mut bs = end;
        while bs > token_start && bytes[bs - 1] == b'\\' { bs -= 1; }
        if bs < end { repl.push_str(&String::from_utf8_lossy(&bytes[bs..end])); }
        repl.push(q as char);
        end += 1;
    }
    Some((repl, end))
}

/// Try URL userinfo password (`scheme://user:pass@host`) at `i`.
fn try_url_password(bytes: &[u8], i: usize) -> Option<(String, usize)> {
    if !at_boundary(bytes, i) { return None; }
    let mut end = i;
    while end < bytes.len() && !matches!(bytes[end], b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b'`' | b'<' | b'>') { end += 1; }
    let token = &bytes[i..end];
    let scheme_end = token.windows(3).position(|w| w == b"://")?;
    let auth_start = scheme_end + 3;
    // Passwords may contain '#' (and ':'); the authority ends at the '@'
    // that precedes any '/' or '?' path/query delimiter.
    let after_scheme = &token[auth_start..];
    let at = after_scheme.iter().position(|&b| b == b'@')?;
    let userinfo = &after_scheme[..at];
    if userinfo.iter().any(|&b| matches!(b, b'/' | b'?')) { return None; }
    let colon = userinfo.iter().position(|&b| b == b':')?;
    if colon + 1 >= userinfo.len() { return None; }
    let mut repl = String::from_utf8_lossy(&bytes[i..i + auth_start + colon + 1]).into_owned();
    repl.push_str("[REDACTED:url_password]");
    repl.push_str(&String::from_utf8_lossy(&bytes[i + auth_start + at..end]));
    Some((repl, end))
}

/// Deterministically redact secrets from `input`.
/// Covers `sk-*`/`sk-ant-*`, GitHub tokens (`ghp_`/`gho_`/...
/// `github_pat_`), AWS key ids (`AKIA...`), `Bearer` tokens, JWTs,
/// private-key blocks, URL passwords, secret assignments
/// (`api_key = ...`, `"password": "..."`, including Bearer values),
/// and long hex/base64-like standalone or assigned tokens.
/// Placeholders keep surrounding prose readable; secret byte runs
/// never appear in the output.
pub fn redact_secrets(input: &str) -> String {
    let pre = redact_private_key_blocks(input);
    let bytes = pre.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some((repl, end)) = try_prefixed_secret(bytes, i) {
            out.extend_from_slice(repl.as_bytes()); i = end; continue;
        }
        if let Some((repl, end)) = try_bearer(bytes, i) {
            out.extend_from_slice(repl.as_bytes()); i = end; continue;
        }
        if let Some((repl, end)) = try_basic_auth(bytes, i) {
            out.extend_from_slice(repl.as_bytes()); i = end; continue;
        }
        if let Some((repl, end)) = try_token_scheme(bytes, i) {
            out.extend_from_slice(repl.as_bytes()); i = end; continue;
        }
        if let Some((repl, end)) = try_curl_user(bytes, i) {
            out.extend_from_slice(repl.as_bytes()); i = end; continue;
        }
        if at_boundary(bytes, i) {
            if let Some((repl, end)) = try_assignment(bytes, i) {
                out.extend_from_slice(repl.as_bytes()); i = end; continue;
            }
            if let Some((repl, end)) = try_url_password(bytes, i)
                && end > i + 3 { out.extend_from_slice(repl.as_bytes()); i = end; continue; }
            // JWT / long hex / long base64 standalone tokens.
            let end = run_end(bytes, i, is_b64_char);
            if end > i + 20 {
                let token = &bytes[i..end];
                let dots = token.iter().filter(|&&b| b == b'.').count();
                let is_jwt = token.starts_with(b"eyJ") && dots >= 2;
                let core_len = token.iter().rposition(|&b| b != b'.').map(|x| x + 1).unwrap_or(token.len());
                let core = &token[..core_len];
                if is_jwt || is_long_hex(core) || is_long_base64(core) {
                    out.extend_from_slice(b"[REDACTED:secret_token]");
                    out.extend_from_slice(&bytes[i + core_len..end]);
                    i = end; continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One redacted chunk of a transcript file, ready for extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptExcerpt {
    /// `source:relative/path` provenance label (never file contents).
    pub source: String,
    pub path: PathBuf,
    /// Already-redacted text.
    pub text: String,
}

/// Parse `--since 60d|2w|24h|1y|<days>` into a cutoff instant.
pub fn parse_since(raw: &str) -> Result<SystemTime, String> {
    let s = raw.trim().to_ascii_lowercase();
    let (num, mult_days, mult_secs): (u64, u64, u64) = if let Some(n) = s.strip_suffix('d') {
        (n.parse().map_err(|_| format!("invalid --since '{raw}' (expected e.g. 60d, 2w, 24h, 1y)"))?, 1, 0)
    } else if let Some(n) = s.strip_suffix('w') {
        (n.parse().map_err(|_| format!("invalid --since '{raw}' (expected e.g. 60d, 2w, 24h, 1y)"))?, 7, 0)
    } else if let Some(n) = s.strip_suffix('h') {
        (n.parse().map_err(|_| format!("invalid --since '{raw}' (expected e.g. 60d, 2w, 24h, 1y)"))?, 0, 3600)
    } else if let Some(n) = s.strip_suffix('y') {
        (n.parse().map_err(|_| format!("invalid --since '{raw}' (expected e.g. 60d, 2w, 24h, 1y)"))?, 365, 0)
    } else {
        (s.parse().map_err(|_| format!("invalid --since '{raw}' (expected e.g. 60d, 2w, 24h, 1y)"))?, 1, 0)
    };
    let dur = Duration::from_secs(num.saturating_mul(mult_days).saturating_mul(86_400)).saturating_add(Duration::from_secs(num.saturating_mul(mult_secs)));
    Ok(SystemTime::now() - dur)
}

/// Collect transcript files newest-first. With `since`, files older
/// than the cutoff are filtered out FIRST; remaining files are sorted
/// newest-first by mtime and only THEN truncated to the 500-file cap,
/// so a recent file is never crowded out by hundreds of old ones.
pub fn collect_transcript_files_since(dir: &Path, since: Option<SystemTime>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if !dir.is_dir() { return out; }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&d) else { continue };
        for entry in read.flatten() {
            // DirEntry::file_type does not follow symlinks: skip linked
            // dirs/files entirely so symlink cycles cannot loop forever.
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() { continue; }
            let path = entry.path();
            if ft.is_dir() { stack.push(path); continue; }
            if !ft.is_file() { continue; }
            let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
            if matches!(ext.as_str(), "json" | "jsonl" | "ndjson" | "txt" | "md" | "log" | "") { out.push(path); }
        }
    }
    if let Some(cutoff) = since {
        out.retain(|path| match std::fs::metadata(path).and_then(|m| m.modified()) {
            Ok(modified) => modified >= cutoff,
            Err(_) => true,
        });
    }
    // Newest-first by mtime (unknown mtimes sort oldest); path tie-break
    // keeps ordering deterministic.
    let mut with_mtime: Vec<(PathBuf, SystemTime)> = out.into_iter().map(|path| {
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        (path, modified)
    }).collect();
    with_mtime.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut out: Vec<PathBuf> = with_mtime.into_iter().map(|(path, _)| path).collect();
    out.truncate(500);
    out
}

#[allow(dead_code)] // public miner API exercised by tests/future embedding
pub fn collect_transcript_files(dir: &Path) -> Vec<PathBuf> {
    collect_transcript_files_since(dir, None)
}

fn is_secret_key_name(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase().replace('-', "_");
    ["password", "passwd", "passphrase", "pwd", "secret", "api_key", "apikey", "private_key", "credential", "access_key", "client_secret", "authorization", "token"]
        .iter().any(|k| normalized.contains(k))
        || normalized == "pass" || normalized.ends_with("pass")
}

fn collect_from_value(v: &serde_json::Value, out: &mut Vec<String>, depth: usize) {
    if depth > 12 { return; }
    match v {
        serde_json::Value::String(s) => { if !s.trim().is_empty() { out.push(s.clone()); } }
        serde_json::Value::Array(items) => { for item in items { collect_from_value(item, out, depth + 1); } }
        serde_json::Value::Object(map) => {
            if let Some(msg) = map.get("message") { collect_from_value(msg, out, depth + 1); return; }
            if let Some(payload) = map.get("payload") { collect_from_value(payload, out, depth + 1); return; }
            if let Some(content) = map.get("content") {
                match content {
                    serde_json::Value::String(s) => { if !s.trim().is_empty() { out.push(s.clone()); } return; }
                    serde_json::Value::Array(items) => {
                        let before = out.len();
                        for item in items {
                            match item {
                                serde_json::Value::String(s) => out.push(s.clone()),
                                serde_json::Value::Object(_) => collect_from_value(item, out, depth + 1),
                                _ => {}
                            }
                        }
                        if out.len() > before { return; }
                    }
                    _ => {}
                }
            }
            if let Some(text) = map.get("text").and_then(|t| t.as_str()) { out.push(text.to_string()); return; }
            for (key, val) in map {
                let lower = key.to_ascii_lowercase();
                if matches!(lower.as_str(), "id" | "uuid" | "timestamp" | "time" | "created_at" | "updated_at" | "type" | "role" | "name" | "tools" | "toolcalls" | "tool_calls" | "model" | "usage" | "cwd") { continue; }
                if lower.contains("tool") { continue; }
                if is_secret_key_name(key) { continue; }
                collect_from_value(val, out, depth + 1);
            }
        }
        _ => {}
    }
}

fn extract_file_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 8 * 1024 * 1024 { return None; }
    let bytes = std::fs::read(path).ok()?;
    // Redact BEFORE JSON extraction: assignment context (quoted keys,
    // headers, CLI flags) must be intact for the redactor; extracting
    // values first could strand a bare secret with no context.
    let raw = redact_secrets(&String::from_utf8_lossy(&bytes));
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "json" | "jsonl" | "ndjson") { return Some(raw); }
    // Whole-file JSON first, then JSONL line by line.
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
        let mut parts = Vec::new();
        collect_from_value(&v, &mut parts, 0);
        if !parts.is_empty() { return Some(parts.join("\n")); }
    }
    let mut parts: Vec<String> = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() { continue; }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            let before = parts.len();
            collect_from_value(&v, &mut parts, 0);
            if parts.len() == before { parts.push(line.to_string()); }
        } else {
            parts.push(line.to_string());
        }
    }
    if parts.is_empty() { Some(raw) } else { Some(parts.join("\n")) }
}

fn chunk_excerpt(source: &str, path: &Path, redacted: &str, out: &mut Vec<TranscriptExcerpt>, max_excerpts: usize) {
    let mut current = String::new();
    let flush = |current: &mut String, out: &mut Vec<TranscriptExcerpt>| {
        if current.trim().len() >= 3 && out.len() < max_excerpts {
            out.push(TranscriptExcerpt { source: source.to_string(), path: path.to_path_buf(), text: current.trim().to_string() });
        }
        current.clear();
    };
    for line in redacted.lines() {
        let line = line.trim();
        if line.is_empty() { continue; }
        if line.chars().count() > 1500 {
            flush(&mut current, out);
            let mut rest = line;
            while rest.chars().count() > 1500 {
                let take: String = rest.chars().take(1400).collect();
                let cut = take.rfind(' ').unwrap_or(1400);
                let (head, tail) = rest.split_at(byte_index_for_char(rest, if cut == 0 { 1400 } else { cut }));
                if out.len() < max_excerpts { out.push(TranscriptExcerpt { source: source.to_string(), path: path.to_path_buf(), text: head.trim().to_string() }); }
                rest = tail.trim_start();
            }
            current.push_str(rest);
            continue;
        }
        if !current.is_empty() && current.chars().count() + line.chars().count() > 1500 { flush(&mut current, out); }
        if out.len() >= max_excerpts { return; }
        if !current.is_empty() { current.push('\n'); }
        current.push_str(line);
    }
    flush(&mut current, out);
}

fn byte_index_for_char(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map(|(i, _)| i).unwrap_or(s.len())
}

fn scan_one_file(root: &Path, path: &Path, label: &str, since: Option<SystemTime>, max_excerpts: usize, out: &mut Vec<TranscriptExcerpt>) {
    if out.len() >= max_excerpts { return; }
    if let Some(cutoff) = since
        && let Ok(meta) = std::fs::metadata(path)
        && let Ok(modified) = meta.modified()
        && modified < cutoff { return; }
    let Some(text) = extract_file_text(path) else { return };
    let rel = path.strip_prefix(root).unwrap_or(path).display().to_string().replace('\\', "/");
    let source = format!("{label}:{rel}");
    let redacted = redact_secrets(&text);
    chunk_excerpt(&source, path, &redacted, out, max_excerpts);
}

fn scan_one_dir(root: &Path, label: &str, since: Option<SystemTime>, max_excerpts: usize, out: &mut Vec<TranscriptExcerpt>) {
    for path in collect_transcript_files_since(root, since) {
        if out.len() >= max_excerpts { return; }
        scan_one_file(root, &path, label, since, max_excerpts, out);
    }
}

/// Scan one transcript directory for `source` (label used in provenance).
#[allow(dead_code)] // public miner API exercised by tests/future embedding
pub fn scan_transcript_dir(dir: &Path, source: &str) -> Result<Vec<TranscriptExcerpt>, String> {
    if !dir.is_dir() { return Err(format!("transcript dir '{}' does not exist or is not a directory", dir.display())); }
    let mut out = Vec::new();
    scan_one_dir(dir, source, None, 100, &mut out);
    Ok(out)
}

/// Scan default roots for each source, or one explicit `--transcript-dir`.
/// Missing default roots are skipped (that source simply is not installed).
pub fn scan_transcripts(sources: &[String], transcript_dir: Option<&Path>, since: Option<SystemTime>, max_excerpts: usize) -> Result<Vec<TranscriptExcerpt>, String> {
    let limit = if max_excerpts == 0 { 100 } else { max_excerpts };
    let mut out = Vec::new();
    if let Some(dir) = transcript_dir {
        let label = if sources.is_empty() { "transcript".to_string() } else { sources.join(",") };
        if dir.is_file() {
            // Tolerate a single transcript file passed as --transcript-dir.
            scan_one_file(dir.parent().unwrap_or(dir), dir, &label, since, limit, &mut out);
        } else if dir.is_dir() {
            scan_one_dir(dir, &label, since, limit, &mut out);
        } else {
            return Err(format!("transcript dir '{}' does not exist or is not a directory", dir.display()));
        }
        return Ok(out);
    }
    let effective: Vec<String> = if sources.is_empty() { vec!["claude".to_string(), "pi".to_string(), "codex".to_string()] } else { sources.to_vec() };
    for source in &effective {
        let label = source.trim().to_ascii_lowercase();
        for dir in default_transcript_dirs(&label) {
            if dir.is_dir() { scan_one_dir(&dir, &label, since, limit, &mut out); }
        }
        if out.len() >= limit { break; }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Candidate extraction (deterministic mock heuristic + LLM providers)
// ---------------------------------------------------------------------------

fn truncate_chars(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

fn unique_mined_id(scope: &str, text: &str, taken: &[String]) -> String {
    let mut base = format!("mined-{}", prospector_core::elicitation::slugify(&format!("{scope} {text}")));
    if base.chars().count() > 64 { base = base.chars().take(64).collect::<String>().trim_matches('_').to_string(); }
    if !taken.iter().any(|t| t == &base) { return base; }
    for n in 2..10000 { let cand = format!("{base}-{n}"); if !taken.iter().any(|t| t == &cand) { return cand; } }
    base
}

fn infer_kind(lower: &str) -> Option<MemoryKind> {
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(&["optimistic", "underestimat", "historically", "tend to underestimate", "estimates are", "lead-time estimates", "lead time estimates"]) { return Some(MemoryKind::CalibrationPrior); }
    if has(&["allergy", "allergic", "intolerant", "never use", "never eat", "must not", "must never", "prohibited", "no cloud", "cannot use", "can't use", "can not use", "never buy"]) { return Some(MemoryKind::HardVeto); }
    let cap_nouns = ["3d printer", "printer", "rework", "soldering station", "solder", "oscilloscope", "multimeter", "bench tools", "hot-air", "hot air", "raspberry pi", "arduino", "workstation"];
    if has(&cap_nouns) && has(&["own", "owns", "have", "has", "use", "using", "work with", "equipped", "access to"]) { return Some(MemoryKind::Capability); }
    if has(&["under $", "under$", "< =", "<=", "budget", "within $", "no more than $", "under 30", "under 25", "weeknight", "minutes or less", "<= $"]) || (lower.contains('$') && has(&["under", "keep", "below", "max", "maximum", "around", "<= "])) { return Some(MemoryKind::DefaultBorder); }
    if has(&["concise", "visual bucket", "visual buckets", "quizzes", "quiz", "long answers", "short answers", "20-question", "multiple-choice", "probe cards"]) && has(&["prefer", "hate", "like", "avoid", "please", "always", "never"]) { return Some(MemoryKind::InteractionStyle); }
    if has(&["prefer", "favorite", "favourite", "tend to", "usually", "always", "i like", "i try", "i keep", "should be", "must be", "keep it", "keep "]) { return Some(MemoryKind::SoftPrior); }
    None
}

fn infer_scope(lower: &str, kind: MemoryKind) -> String {
    if kind == MemoryKind::InteractionStyle { return "root".to_string(); }
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(&["dinner", "food", "meal", "meals", "cooking", "weeknight", "peanut", "dietary", "eat", "recipe", "protein"]) { return "life/food-dinner".to_string(); }
    if has(&["health", "medical", "injur", "exercise", "doctor", "insomnia", "knee", "back pain", "allergy", "allergic"]) { return "life/health".to_string(); }
    if has(&["hardware", "bom", "pcb", "arduino", "raspberry", "esp32", "mcu", "solder", "3d printer", "bench", "lora", "sensor node", "crate-of", "power budget"]) { return "side-projects/hardware".to_string(); }
    if has(&["deck", "slides", "presentation", "narrative", "assertion-evidence", "assertion evidence", "storytelling"]) { return "side-projects/writing-decks".to_string(); }
    if has(&["work", "engineering", "architecture", "stakeholder", "saas", "stack", "production", "team prefers", "code review"]) { return "work/engineering".to_string(); }
    "root".to_string()
}

fn parse_border_hint(sentence: &str, kind: MemoryKind) -> Option<BorderHint> {
    let lower = sentence.to_ascii_lowercase();
    let numbers: Vec<f64> = lower.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|t| !t.is_empty()).filter_map(|t| t.parse::<f64>().ok()).collect();
    let number_after_dollar = lower.find('$').and_then(|idx| {
        let rest = lower[idx + 1..].trim_start();
        let token: String = rest.chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',')).collect();
        token.replace(',', "").parse::<f64>().ok()
    });
    let number_before_minutes = lower.find("minute").and_then(|idx| {
        lower[..idx].split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|t| !t.is_empty()).filter_map(|t| t.parse::<f64>().ok()).next_back()
    });
    if numbers.is_empty() && kind != MemoryKind::DefaultBorder { return None; }
    if lower.contains('$') || lower.contains("usd") {
        let ceiling = number_after_dollar.or_else(|| numbers.first().copied());
        return Some(BorderHint { border_id: if lower.contains("bom") { "unit_bom_usd".to_string() } else { "budget_usd".to_string() }, label: String::new(), ceiling, unit: "USD".to_string(), hard_limit: kind == MemoryKind::HardVeto });
    }
    if lower.contains("minute") || lower.contains(" min") {
        let ceiling = number_before_minutes.or_else(|| numbers.first().copied());
        return Some(BorderHint { border_id: "time_minutes".to_string(), label: String::new(), ceiling, unit: "minutes".to_string(), hard_limit: kind == MemoryKind::HardVeto });
    }
    if kind == MemoryKind::DefaultBorder {
        return Some(BorderHint { border_id: "default_border".to_string(), label: String::new(), ceiling: numbers.first().copied(), unit: String::new(), hard_limit: false });
    }
    None
}

fn sentence_pieces(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        for piece in line.split(". ") {
            let cleaned = piece.trim().trim_start_matches(['-', '*', '•', ' ']).trim().trim_end_matches('.').trim();
            if cleaned.len() >= 10 { out.push(cleaned.to_string()); }
        }
    }
    out
}

/// Deterministic offline extraction used by the mock provider:
/// preference-signal sentences become candidates; no LLM call.
pub fn extract_candidates_heuristic(excerpts: &[TranscriptExcerpt]) -> Vec<MemoryEntry> {
    let mut candidates: Vec<MemoryEntry> = Vec::new();
    for excerpt in excerpts {
        for sentence in sentence_pieces(&excerpt.text) {
            let redacted = redact_secrets(&sentence);
            let lower = redacted.to_ascii_lowercase();
            let Some(kind) = infer_kind(&lower) else { continue };
            let scope = infer_scope(&lower, kind);
            let text = truncate_chars(&redacted, 300);
            if candidates.iter().any(|c| c.scope == scope && c.kind == kind && c.text.eq_ignore_ascii_case(&text)) { continue; }
            let provenance_word = if lower.starts_with("i ") || lower.contains(" i prefer") || lower.contains(" i always") || lower.contains(" i never") { "stated" } else { "revealed" };
            let taken: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
            let id = unique_mined_id(&scope, &text, &taken);
            candidates.push(MemoryEntry {
                id, scope, text, kind,
                provenance: MemoryProvenance::Mined { source: redact_secrets(&excerpt.source) },
                active: true,
                border_hint: parse_border_hint(&redacted, kind),
                notes: truncate_chars(&format!("mined from {}; heuristic extraction; provenance={provenance_word}", excerpt.source), 400),
                updated_at: String::new(),
            });
            if candidates.len() >= 100 { return candidates; }
        }
    }
    candidates
}

#[derive(Debug, serde::Deserialize)]
struct ExtractionResponse {
    #[serde(default)]
    candidates: Vec<RawCandidate>,
}

#[derive(Debug, serde::Deserialize)]
struct RawCandidate {
    #[serde(default)] scope: String,
    #[serde(default)] text: String,
    #[serde(default)] kind: String,
    #[serde(default)] provenance: String,
    #[serde(default)] notes: String,
    #[serde(default)] border_hint: Option<BorderHint>,
}

fn build_extraction_prompt(excerpt: &TranscriptExcerpt) -> String {
    format!("BRAIN_TRANSCRIPT_EXTRACTION\nExtract candidate Personal Brain memories from the redacted transcript excerpt below. Return ONLY a JSON object: {{\"candidates\":[{{\"scope\":\"root\",\"text\":\"...\",\"kind\":\"soft_prior\",\"provenance\":\"stated\",\"notes\":\"\",\"border_hint\":null}}]}}.\nRules: scope is a hierarchy path such as root, life/food-dinner, life/health, work/engineering, side-projects/hardware (ancestor scopes only, choose the narrowest fitting node). kind is one of soft_prior|hard_veto|capability|default_border|calibration_prior|interaction_style. text is one concise memory (<=240 chars), no secrets, no invented facts. provenance is stated (user said it) or revealed (repeated actions show it). border_hint is null or {{\"border_id\":\"...\",\"label\":\"\",\"ceiling\":50,\"unit\":\"USD\",\"hard_limit\":false}} when a numeric default border is stated. If nothing qualifies return {{\"candidates\":[]}}.\nEXCERPT_SOURCE: {}\nEXCERPT:\n{}", redact_secrets(&excerpt.source), redact_secrets(&excerpt.text))
}

/// Extract candidates from redacted excerpts. Mock provider ->
/// deterministic heuristic; live providers -> one LLM call per excerpt.
pub fn extract_candidates(provider: &LlmProvider, excerpts: &[TranscriptExcerpt]) -> Result<Vec<MemoryEntry>, String> {
    if provider.kind_name() == "mock" { return Ok(extract_candidates_heuristic(excerpts)); }
    let mut candidates: Vec<MemoryEntry> = Vec::new();
    for excerpt in excerpts.iter().take(20) {
        let prompt = build_extraction_prompt(excerpt);
        let resp: ExtractionResponse = provider.complete_json(&prompt)?;
        for raw in resp.candidates {
            let text = truncate_chars(&redact_secrets(raw.text.trim()), 300);
            if text.is_empty() { continue; }
            let scope = if raw.scope.trim().is_empty() { "unsorted".to_string() } else { prospector_core::brain::validate_scope(&raw.scope).unwrap_or_else(|_| "unsorted".to_string()) };
            let kind = MemoryKind::parse(&raw.kind).unwrap_or(MemoryKind::SoftPrior);
            if candidates.iter().any(|c| c.scope == scope && c.kind == kind && c.text.eq_ignore_ascii_case(&text)) { continue; }
            let prov = if raw.provenance.trim().is_empty() { "revealed".to_string() } else { raw.provenance.trim().to_ascii_lowercase() };
            let border_hint = raw.border_hint.map(|mut h| { h.border_id = redact_secrets(&h.border_id); h.label = redact_secrets(&h.label); h.unit = redact_secrets(&h.unit); h });
            let taken: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
            candidates.push(MemoryEntry {
                id: unique_mined_id(&scope, &text, &taken), scope, text, kind,
                provenance: MemoryProvenance::Mined { source: redact_secrets(&excerpt.source) },
                active: true, border_hint,
                notes: truncate_chars(&redact_secrets(&format!("mined from {}; llm extraction; provenance={prov}; {}", excerpt.source, raw.notes)), 400),
                updated_at: String::new(),
            });
        }
    }
    Ok(candidates)
}

/// Outcome of a mine run.
#[derive(Debug, Clone, PartialEq)]
pub struct MineOutcome {
    pub excerpts_scanned: usize,
    /// Candidates extracted (and, unless dry-run, staged in the inbox).
    pub candidates: Vec<MemoryEntry>,
    pub dry_run: bool,
}

/// Scan -> redact -> extract -> stage in the triage inbox ONLY.
/// With `dry_run`, nothing is written anywhere. Brain scope files are
/// never touched by mining; approval is a separate human action.
pub fn mine_transcripts(store: &BrainStore, provider: &LlmProvider, sources: &[String], transcript_dir: Option<&Path>, since: Option<SystemTime>, dry_run: bool) -> Result<MineOutcome, String> {
    let excerpts = scan_transcripts(sources, transcript_dir, since, 100)?;
    let scanned = excerpts.len();
    let mut candidates = extract_candidates(provider, &excerpts)?;
    // Defense in depth: re-redact everything that could be staged/printed.
    for cand in &mut candidates {
        cand.text = truncate_chars(&redact_secrets(&cand.text), 300);
        cand.notes = truncate_chars(&redact_secrets(&cand.notes), 400);
        if let MemoryProvenance::Mined { source } = &mut cand.provenance { *source = redact_secrets(source); }
    }
    candidates.retain(|c| !c.text.trim().is_empty());
    if dry_run {
        return Ok(MineOutcome { excerpts_scanned: scanned, candidates, dry_run: true });
    }
    let staged = store.inbox_add(candidates)?;
    Ok(MineOutcome { excerpts_scanned: scanned, candidates: staged, dry_run: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn assert_no_leaks(out: &str, secrets: &[&str]) {
        for secret in secrets { assert!(!out.contains(secret), "secret leaked: {secret} in: {out}"); }
        assert!(out.contains("REDACTED"), "expected redaction placeholder in: {out}");
    }

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("prospector_miner_{}_{}_{}", std::process::id(), name, nanos));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn redactor_strips_prefixed_api_and_github_tokens() {
        let cases: Vec<(&str, Vec<&str>)> = vec![
            ("key sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYZ0123456789 tail", vec!["sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYZ0123456789"]),
            ("openai sk-proj-1234567890abcdefABCDEFxyz tail", vec!["sk-proj-1234567890abcdefABCDEFxyz"]),
            ("openai sk-1234567890AbCdEfGhIjKlMnOp tail", vec!["sk-1234567890AbCdEfGhIjKlMnOp"]),
            ("gh ghp_1234567890abcdefghijABCDEFGHIJ tail", vec!["ghp_1234567890abcdefghijABCDEFGHIJ"]),
            ("gh gho_1234567890abcdefghij tail", vec!["gho_1234567890abcdefghij"]),
            ("gh github_pat_11ABCDEFG0aBcDeFgHiJkL tail", vec!["github_pat_11ABCDEFG0aBcDeFgHiJkL"]),
            ("aws AKIAIOSFODNN7EXAMPLE here", vec!["AKIAIOSFODNN7EXAMPLE"]),
            ("aws ASIA1234567890ABCDEF here", vec!["ASIA1234567890ABCDEF"]),
        ];
        for (input, secrets) in cases {
            let out = redact_secrets(input);
            assert_no_leaks(&out, &secrets);
            assert!(out.contains("tail") || out.contains("here"), "prose preserved: {out}");
        }
    }

    #[test]
    fn redactor_strips_bearer_jwt_url_and_private_key() {
        let bearer = "Authorization: Bearer abcdef0123456789ABCDEF._token-part tail";
        let out = redact_secrets(bearer);
        assert_no_leaks(&out, &["abcdef0123456789ABCDEF"]);
        assert!(out.contains("Authorization"), "{out}");
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3AAAA";
        let out = redact_secrets(&format!("jwt {jwt} end"));
        assert_no_leaks(&out, &[jwt]);
        let out = redact_secrets("db postgres://alice:s3cr3tP4ssw0rd@db.local:5432/app end");
        assert_no_leaks(&out, &["s3cr3tP4ssw0rd"]);
        assert!(out.contains("db.local"), "{out}");
        let block = "before -----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgSECRETLINE1234567890abcdef\n-----END PRIVATE KEY----- after";
        let out = redact_secrets(block);
        assert_no_leaks(&out, &["MIIEvQIBADANBgSECRETLINE1234567890abcdef"]);
        assert!(out.contains("before") && out.contains("after"), "{out}");
    }

    #[test]
    fn redactor_strips_secret_assignments_hex_and_base64() {
        let cases: Vec<(String, Vec<String>)> = vec![
            ("api_key = abcdefghijklmnop123456 tail".to_string(), vec!["abcdefghijklmnop123456".to_string()]),
            ("password: hunter2secret tail".to_string(), vec!["hunter2secret".to_string()]),
            ("\"OPENAI_API_KEY\": \"sk-9999999999abcdef tail\"".to_string(), vec!["sk-9999999999abcdef".to_string()]),
            ("secret = \"my quoted secret phrase 123\" tail".to_string(), vec!["my quoted secret phrase 123".to_string()]),
            ("auth_token=zzz999888777666555 tail".to_string(), vec!["zzz999888777666555".to_string()]),
            ("\"Authorization\": \"Bearer qwerty1234567890asdf tail\"".to_string(), vec!["qwerty1234567890asdf".to_string()]),
            (format!("checksum_hash = {} tail", "a1b2c3d4".repeat(8)), vec!["a1b2c3d4".repeat(8)]),
            ("client_secret: Ab3dEf6hIjKlMnOpQrStUvWxYz0123456789+/== tail".to_string(), vec!["Ab3dEf6hIjKlMnOpQrStUvWxYz0123456789+/==".to_string()]),
        ];
        for (input, secrets) in &cases {
            let out = redact_secrets(input);
            let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
            assert_no_leaks(&out, &refs);
        }
        // Standalone long hex token.
        let hex = "0123456789abcdef".repeat(4);
        let out = redact_secrets(&format!("digest {hex} done"));
        assert_no_leaks(&out, &[&hex]);
    }

    #[test]
    fn redactor_leaves_benign_prose_alone() {
        for benign in ["prefers concise probes and visual buckets", "the token bucket algorithm is useful", "keep BOM under $50 for hardware", "passwords should be rotated regularly"] {
            // Note: a bare plural noun with no assignment is not a leak;
            // the last string has no '=' or ':' assignment separator.
            assert_eq!(redact_secrets(benign), benign, "benign changed: {benign}");
        }
    }

    fn write_fixture_transcripts(dir: &Path) -> String {
        let secret = "sk-ant-api03-SECRETLEAKME1234567890abcdef";
        std::fs::write(dir.join("session.jsonl"), format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"I prefer concise probes and visual buckets over long quizzes. My key is {secret} do not share\"}}]}}}}\n")).unwrap();
        std::fs::write(dir.join("notes.txt"), "I own a 3D printer and hot-air rework station for PCB work. Keep BOM under $50 for hardware side projects. I have a peanut allergy and never use peanut oil at dinner. Hardware lead-time estimates are historically optimistic in my experience.\n").unwrap();
        secret.to_string()
    }

    #[test]
    fn scanner_extracts_chat_text_and_redacts_before_excerpts() {
        let dir = temp_dir("scan");
        let secret = write_fixture_transcripts(&dir);
        let excerpts = scan_transcript_dir(&dir, "claude").unwrap();
        assert!(!excerpts.is_empty());
        let joined = excerpts.iter().map(|e| e.text.clone()).collect::<Vec<_>>().join("\n");
        assert!(!joined.contains(&secret), "secret leaked into excerpt: {joined}");
        assert!(joined.contains("concise probes"), "{joined}");
        assert!(joined.contains("3D printer"), "{joined}");
        assert!(excerpts.iter().all(|e| e.source.starts_with("claude:")), "{:?}", excerpts.iter().map(|e| &e.source).collect::<Vec<_>>());
        assert!(scan_transcript_dir(&dir.join("missing"), "claude").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redactor_strips_basic_auth_google_and_slack_tokens() {
        let basic = "dXNlcjpwYXNzd29yZEhlcmUxMjM0NTY3ODkw";
        let out = redact_secrets(&format!("Authorization: Basic {basic} tail"));
        assert_no_leaks(&out, &[basic]);
        let google = concat!("AIza", "SyD1234567890abcdefghijklmnopqrstu");
        let out = redact_secrets(&format!("g {google} tail"));
        assert_no_leaks(&out, &[google]);
        let slack = concat!("xoxb", "-123456789012-abcdefghijklmnopqrstuv");
        let out = redact_secrets(&format!("s {slack} tail"));
        assert_no_leaks(&out, &[slack]);
        // English "basic" + a short ordinary word is not a credential.
        assert!(!redact_secrets("basic hardware projects are fun").contains("REDACTED"));
    }

    #[test]
    fn scanner_accepts_single_transcript_file() {
        let dir = temp_dir("scanfile");
        let secret = write_fixture_transcripts(&dir);
        let file = dir.join("notes.txt");
        let excerpts = scan_transcripts(&["claude".to_string()], Some(&file), None, 100).unwrap();
        assert!(!excerpts.is_empty());
        assert!(excerpts.iter().all(|e| !e.text.contains(&secret)));
        assert!(excerpts.iter().any(|e| e.text.contains("3D printer")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn heuristic_extraction_classifies_scope_and_kind() {
        let dir = temp_dir("heur");
        let secret = write_fixture_transcripts(&dir);
        let excerpts = scan_transcript_dir(&dir, "pi").unwrap();
        let candidates = extract_candidates_heuristic(&excerpts);
        assert!(candidates.iter().all(|c| !c.text.contains(&secret) && !c.notes.contains(&secret)), "{candidates:?}");
        let find = |needle: &str| candidates.iter().find(|c| c.text.to_ascii_lowercase().contains(needle));
        let style = find("concise").expect("interaction style candidate");
        assert_eq!(style.kind, MemoryKind::InteractionStyle);
        assert_eq!(style.scope, "root");
        let printer = find("printer").expect("capability candidate");
        assert_eq!(printer.kind, MemoryKind::Capability);
        assert_eq!(printer.scope, "side-projects/hardware");
        let bom = find("bom").expect("border candidate");
        assert_eq!(bom.kind, MemoryKind::DefaultBorder);
        assert_eq!(bom.scope, "side-projects/hardware");
        assert_eq!(bom.border_hint.as_ref().and_then(|h| h.ceiling), Some(50.0));
        let allergy = find("peanut").expect("veto candidate");
        assert_eq!(allergy.kind, MemoryKind::HardVeto);
        assert_eq!(allergy.scope, "life/food-dinner");
        let calib = find("optimistic").expect("calibration candidate");
        assert_eq!(calib.kind, MemoryKind::CalibrationPrior);
        assert!(candidates.iter().all(|c| matches!(c.provenance, MemoryProvenance::Mined { .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mine_dry_run_writes_nothing_then_inbox_only_until_approve() {
        let tdir = temp_dir("mine-transcripts");
        let secret = write_fixture_transcripts(&tdir);
        let bdir = temp_dir("mine-brain");
        let store = BrainStore::new(bdir.clone());
        let provider = LlmProvider::new("mock", None).unwrap();
        let sources = vec!["claude".to_string()];
        let dry = mine_transcripts(&store, &provider, &sources, Some(&tdir), None, true).unwrap();
        assert!(dry.dry_run);
        assert!(!dry.candidates.is_empty());
        assert!(dry.candidates.iter().all(|c| !c.text.contains(&secret)));
        assert!(!bdir.join("inbox.toml").exists(), "dry-run must not write inbox");
        assert!(store.list_all().unwrap().is_empty());
        let outcome = mine_transcripts(&store, &provider, &sources, Some(&tdir), None, false).unwrap();
        assert!(!outcome.dry_run);
        assert!(outcome.excerpts_scanned >= 1);
        assert!(!outcome.candidates.is_empty());
        assert!(store.list_all().unwrap().is_empty(), "mining staging must not mutate Brain scope files");
        let inbox_text = std::fs::read_to_string(bdir.join("inbox.toml")).unwrap();
        assert!(!inbox_text.contains(&secret), "secret in inbox.toml");
        let first_id = outcome.candidates[0].id.clone();
        let approved = store.inbox_approve(&first_id, None).unwrap();
        assert_eq!(approved.id, first_id);
        let brain_texts: Vec<String> = store.list_all().unwrap().iter().map(|e| e.text.clone()).collect();
        assert!(brain_texts.iter().any(|t| t == &approved.text), "{brain_texts:?}");
        assert!(brain_texts.iter().all(|t| !t.contains(&secret)));
        // Re-mining the same transcripts stages no exact duplicates.
        let again = mine_transcripts(&store, &provider, &sources, Some(&tdir), None, false).unwrap();
        let inbox_ids: Vec<String> = store.inbox_list().unwrap().iter().map(|e| e.id.clone()).collect();
        assert!(again.candidates.iter().all(|c| inbox_ids.contains(&c.id)), "re-mine duplicates: {:?} vs inbox {inbox_ids:?}", again.candidates);
        let _ = std::fs::remove_dir_all(&tdir);
        let _ = std::fs::remove_dir_all(&bdir);
    }

    #[test]
    fn border_hint_numbers_attach_to_dollar_and_minutes_not_years() {
        let bom = parse_border_hint("In 2024 I kept total BOM under $50", MemoryKind::DefaultBorder).unwrap();
        assert_eq!(bom.ceiling, Some(50.0));
        assert_eq!(bom.border_id, "unit_bom_usd");
        let mins = parse_border_hint("In 2024 weeknight dinners took under 30 minutes", MemoryKind::DefaultBorder).unwrap();
        assert_eq!(mins.ceiling, Some(30.0));
        assert_eq!(mins.unit, "minutes");
    }

    #[test]
    fn redactor_p0_quoted_json_cli_flags_headers_and_prefixes() {
        let cases: Vec<(String, Vec<String>)> = vec![
            ("{\"password\": \"QuotedPass12345678\"}".to_string(), vec!["QuotedPass12345678".to_string()]),
            ("{\"api_key\": \"QuotedKey12345678\"}".to_string(), vec!["QuotedKey12345678".to_string()]),
            ("{\"token\": \"QuotedTok12345678\"}".to_string(), vec!["QuotedTok12345678".to_string()]),
            ("{\"secret\": \"QuotedSecret123456\"}".to_string(), vec!["QuotedSecret123456".to_string()]),
            ("{\"api key\": \"SpacedKeyPass12345\"}".to_string(), vec!["SpacedKeyPass12345".to_string()]),
            ("{'password': 'SingleQuotedPass123'}".to_string(), vec!["SingleQuotedPass123".to_string()]),
            ("DBPASS=DbBarePassValue12345".to_string(), vec!["DbBarePassValue12345".to_string()]),
            ("{\"password\" : \"SpacedQuotePass123\"}".to_string(), vec!["SpacedQuotePass123".to_string()]),
            ("\"api_key\" = \"EqQuotedKey123456\"".to_string(), vec!["EqQuotedKey123456".to_string()]),
            ("--password=FlagPass12345678".to_string(), vec!["FlagPass12345678".to_string()]),
            ("--password FlagSpacePass1234".to_string(), vec!["FlagSpacePass1234".to_string()]),
            ("--token=FlagTok123456789".to_string(), vec!["FlagTok123456789".to_string()]),
            ("--api-key=FlagApiKey123456".to_string(), vec!["FlagApiKey123456".to_string()]),
            ("--api-key FlagApiSpace12345".to_string(), vec!["FlagApiSpace12345".to_string()]),
            ("-password=SingleDashPass123".to_string(), vec!["SingleDashPass123".to_string()]),
            ("x-api-key: XApiKeyValue123456".to_string(), vec!["XApiKeyValue123456".to_string()]),
            ("X-Api-Key: XApiCapKey1234567".to_string(), vec!["XApiCapKey1234567".to_string()]),
            ("Authorization: token TokSchemeValue1234".to_string(), vec!["TokSchemeValue1234".to_string()]),
            ("Authorization: Token TokCapScheme12345".to_string(), vec!["TokCapScheme12345".to_string()]),
            ("DB_PASS=DbPassValue123456".to_string(), vec!["DbPassValue123456".to_string()]),
            ("hf hf_1234567890abcdefghijklmnopqrstuvwx".to_string(), vec!["hf_1234567890abcdefghijklmnopqrstuvwx".to_string()]),
            ("gl glpat-1234567890abcdefghij".to_string(), vec!["glpat-1234567890abcdefghij".to_string()]),
            ("stripe sk_live_1234567890abcdefghij".to_string(), vec!["sk_live_1234567890abcdefghij".to_string()]),
            ("stripe rk_live_1234567890abcdefghij".to_string(), vec!["rk_live_1234567890abcdefghij".to_string()]),
            ("db postgres://alice:Pa#ssW0rd99@db.local:5432/app".to_string(), vec!["Pa#ssW0rd99".to_string()]),
            ("web https://bob:NormalPass123@host.example/path#frag".to_string(), vec!["NormalPass123".to_string()]),
        ];
        for (input, secrets) in &cases {
            let out = redact_secrets(input);
            let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
            assert_no_leaks(&out, &refs);
        }
        // PGP private key block (in addition to PEM).
        let pgp = "x -----BEGIN PGP PRIVATE KEY BLOCK-----\nComment: test only\nPGPSECRETLINE1234567890abcdef\n=abcd\n-----END PGP PRIVATE KEY BLOCK----- y";
        let out = redact_secrets(pgp);
        assert_no_leaks(&out, &["PGPSECRETLINE1234567890abcdef"]);
        assert!(out.contains('x') && out.contains('y'), "{out}");
        let rsa = "x -----BEGIN RSA PRIVATE KEY-----\nRSASECRETLINE1234567890abcdef\n-----END RSA PRIVATE KEY----- y";
        let out = redact_secrets(rsa);
        assert_no_leaks(&out, &["RSASECRETLINE1234567890abcdef"]);
        assert!(out.contains('y'), "{out}");
        // URL '#'-password keeps host/fragment prose intact.
        let out = redact_secrets("db postgres://alice:Pa#ssW0rd99@db.local:5432/app");
        assert!(out.contains("db.local"), "{out}");
    }

    #[test]
    fn redactor_escaped_json_secrets_curl_user_and_idempotence() {
        // Backslash-escaped JSON inside a JSON string (agent cat-ing a
        // .jsonl/log): \" must be treated as a quote around key and value.
        let escaped_cases: Vec<(String, &str)> = vec![
            ("{\\\"password\\\": \\\"Escaped2Secret\\\"}".to_string(), "Escaped2Secret"),
            ("log {\\\"api_key\\\": \\\"EscapedKeySecret1\\\"} end".to_string(), "EscapedKeySecret1"),
            ("{\\\\\"password\\\\\": \\\\\"EscapedDouble123\\\\\"}".to_string(), "EscapedDouble123"),
            ("password: \\\"EscapedAssign12345\\\"".to_string(), "EscapedAssign12345"),
            ("{\\'token\\': \\'EscapedSingleTok1\\'}".to_string(), "EscapedSingleTok1"),
        ];
        for (input, secret) in &escaped_cases {
            let out = redact_secrets(input);
            assert!(!out.contains(secret), "escaped secret {secret} leaked from {input:?} -> {out:?}");
            assert!(out.contains("[REDACTED:"), "expected placeholder in {out:?}");
        }
        // curl -u user:pass forms.
        for (input, secret) in [
            ("curl -u alice:CurlUserSecret1 https://example.com", "CurlUserSecret1"),
            ("curl -ualice:AttachedCurlSecret https://example.com", "AttachedCurlSecret"),
            ("curl --user bob:LongUserSecret99 https://example.com", "LongUserSecret99"),
            ("curl --user=bob:EqUserSecret1234 https://example.com", "EqUserSecret1234"),
            ("curl -u \"carol:QuotedCurlSecret1\" https://example.com", "QuotedCurlSecret1"),
        ] {
            let out = redact_secrets(input);
            assert!(!out.contains(secret), "curl secret leaked: {input} -> {out}");
            assert!(out.contains("example.com"), "curl URL preserved: {out}");
        }
        assert!(redact_secrets("curl -u alice:CurlKeepUser1 https://example.com").contains("alice:"));
        assert_eq!(redact_secrets("curl -u https://example.com"), "curl -u https://example.com");
        assert_eq!(redact_secrets("curl -u alice https://example.com"), "curl -u alice https://example.com");
        // Idempotence: re-redacting placeholders never grows ']' brackets
        // (scan pipeline redacts raw text, then excerpts again).
        let battery: Vec<String> = vec![
            "password = PlainSecret12345 tail".to_string(),
            "{\"password\": \"JsonSecret123456\"}".to_string(),
            "Authorization: Bearer BearerSecret12345 tail".to_string(),
            "Authorization: token TokSecret1234567 tail".to_string(),
            "--api-key=FlagSecret1234567".to_string(),
            "curl -u alice:CurlSecret12345 https://example.com".to_string(),
            "postgres://alice:UrlSecret123@db.local/app".to_string(),
            "x-api-key: HeaderSecret123456".to_string(),
            "{\\\"password\\\": \\\"Escaped2Secret\\\"}".to_string(),
            "password = [REDACTED:secret_assignment]".to_string(),
            "[REDACTED:secret_assignment]".to_string(),
            "[REDACTED:bearer_token]".to_string(),
        ];
        for input in &battery {
            let once = redact_secrets(input);
            let twice = redact_secrets(&once);
            let thrice = redact_secrets(&twice);
            assert_eq!(twice, once, "redaction not idempotent for {input:?}: {once:?} -> {twice:?}");
            assert_eq!(thrice, once, "redaction not stable on third pass for {input:?}");
            assert!(!twice.contains("]]"), "extra brackets after re-redaction of {input:?}: {twice:?}");
        }
    }

    #[test]
    fn mine_never_leaks_p0_secrets_into_excerpts_prompts_or_inbox() {
        let secrets = [
            "E2eQuotedPass12345", "E2eQuotedKey123456", "E2eFlagPass123456",
            "E2eTokScheme123456", "E2eDbPass1234567", "E2ePgpSecret123456",
            "hf_E2eHfSecret1234567890abcd", "Pa#ssE2e99", "Escaped2Secret", "CurlE2eSecret123",
        ];
        let dir = temp_dir("p0e2e");
        std::fs::write(dir.join("chat.txt"), concat!(
            "I prefer concise probes and visual buckets over long quizzes. ",
            "{\"password\": \"E2eQuotedPass12345\", \"api_key\": \"E2eQuotedKey123456\"} ",
            "--password=E2eFlagPass123456 --token E2eTokScheme123456 ",
            "Authorization: token E2eTokScheme123456 DB_PASS=E2eDbPass1234567 ",
            "hf hf_E2eHfSecret1234567890abcd ",
            "db postgres://alice:Pa#ssE2e99@db.local/app\n",
            r#"{"password": "Escaped2Secret"} "#,
            "curl -u alice:CurlE2eSecret123 https://example.com\n",
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\nE2ePgpSecret123456\n-----END PGP PRIVATE KEY BLOCK-----\n",
            "I own a 3D printer and hot-air rework station for PCB work.\n",
        )).unwrap();
        std::fs::write(dir.join("obj.jsonl"), "{\"password\": \"E2eQuotedPass12345\", \"content\": \"I have a peanut allergy and never use peanut oil at dinner\"}\n").unwrap();
        let excerpts = scan_transcript_dir(&dir, "claude").unwrap();
        assert!(!excerpts.is_empty());
        for excerpt in &excerpts {
            for secret in &secrets { assert!(!excerpt.text.contains(secret), "excerpt leaked {secret}: {}", excerpt.text); }
            let prompt = build_extraction_prompt(excerpt);
            for secret in &secrets { assert!(!prompt.contains(secret), "LLM prompt leaked {secret}: {prompt}"); }
        }
        let bdir = temp_dir("p0e2e-brain");
        let store = BrainStore::new(bdir.clone());
        let provider = LlmProvider::new("mock", None).unwrap();
        let outcome = mine_transcripts(&store, &provider, &["claude".to_string()], Some(&dir), None, false).unwrap();
        assert!(!outcome.candidates.is_empty(), "expected preference candidates from fixture");
        for cand in &outcome.candidates {
            for secret in &secrets {
                assert!(!cand.text.contains(secret) && !cand.notes.contains(secret), "candidate leaked {secret}: {cand:?}");
            }
        }
        let inbox_text = std::fs::read_to_string(bdir.join("inbox.toml")).unwrap();
        for secret in &secrets { assert!(!inbox_text.contains(secret), "inbox.toml leaked {secret}"); }
        assert!(store.list_all().unwrap().is_empty(), "mining must stage inbox only, never Brain");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&bdir);
    }

    #[test]
    fn collect_since_filters_first_then_newest_first_then_truncates() {
        let dir = temp_dir("since500");
        for i in 0..505 {
            std::fs::write(dir.join(format!("a{i:03}.txt")), format!("old transcript {i} prefers concise probes\n")).unwrap();
        }
        std::thread::sleep(Duration::from_millis(15));
        let cutoff = SystemTime::now();
        std::thread::sleep(Duration::from_millis(5));
        let recent = dir.join("zzz_recent.txt");
        std::fs::write(&recent, "I prefer concise probes and visual buckets\n").unwrap();
        let filtered = collect_transcript_files_since(&dir, Some(cutoff));
        assert_eq!(filtered, vec![recent.clone()], "recent file must survive the >500-file since filter");
        let all = collect_transcript_files(&dir);
        assert_eq!(all.len(), 500, "cap applies after ordering");
        assert_eq!(all.first().unwrap(), &recent, "newest-first: recent file leads despite sorting last alphabetically");
        // End-to-end scan with the same cutoff finds only the recent file.
        let excerpts = scan_transcripts(&["claude".to_string()], Some(&dir), Some(cutoff), 100).unwrap();
        assert!(!excerpts.is_empty() && excerpts.iter().all(|e| e.path == recent), "{excerpts:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cycles_in_transcript_walk_are_skipped() {
        let dir = temp_dir("symlink-mine");
        std::fs::write(dir.join("real.txt"), "I prefer concise probes\n").unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        let outside = std::env::temp_dir().join(format!("prospector_mine_outside_{}.txt", std::process::id()));
        std::fs::write(&outside, "I own a 3D printer SECRETFILE\n").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("linked.txt")).unwrap();
        let files = collect_transcript_files(&dir);
        assert_eq!(files, vec![dir.join("real.txt")], "symlinks must be skipped: {files:?}");
        let excerpts = scan_transcript_dir(&dir, "pi").unwrap();
        assert_eq!(excerpts.len(), 1);
        assert!(excerpts[0].text.contains("concise probes"));
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extraction_prompt_and_since_and_default_dirs() {
        let excerpt = TranscriptExcerpt { source: "claude:s.jsonl".to_string(), path: PathBuf::from("s.jsonl"), text: "I prefer concise probes with sk-1234567890abcdefsecret".to_string() };
        let prompt = build_extraction_prompt(&excerpt);
        assert!(prompt.contains("BRAIN_TRANSCRIPT_EXTRACTION"));
        assert!(prompt.contains("soft_prior|hard_veto"));
        assert!(!prompt.contains("sk-1234567890abcdefsecret"), "prompt leaked: {prompt}");
        let cutoff = parse_since("60d").unwrap();
        assert!(cutoff <= SystemTime::now());
        assert!(parse_since("bogus").is_err());
        if let Some(home) = home_dir() {
            assert_eq!(default_transcript_dirs("claude"), vec![home.join(".claude").join("projects")]);
            assert_eq!(default_transcript_dirs("pi"), vec![home.join(".pi").join("agent").join("sessions")]);
            assert_eq!(default_transcript_dirs("codex"), vec![home.join(".codex").join("sessions")]);
            assert!(default_transcript_dirs("bogus").is_empty());
        }
    }
}
