//! Pure-Rust zero-error interactive normalizer & algebraic check compiler.
//!
//! Shared across `prospector mcp`, `prospector decision ...` (when
//! `"interactive": true`), Studio helpers, and the Pi extension so every agent
//! host (`claude`, `codex`, `pi`, `gemini`, `agy`) gets identical zero-error
//! batch ordering, algebraic check shorthand compilation, 1-call cold-restart
//! `audit`, and strict compare-and-swap preservation when `revision` is given.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use prospector_core::expr_parse::parse_symbolic_check;
use serde_json::{Map, Value, json};

use crate::decision_service::{self, Error};
use crate::decision_store::Store;

const QUALITY_NAMES: &[&str] = &[
    "exact",
    "hard_bound",
    "estimate",
    "point",
    "sample",
    "first_crossing",
    "above_through",
    "unknown",
];

const PATCH_FIELDS: &[&str] = &[
    "objective",
    "recommendation",
    "facts",
    "checks",
    "claims",
    "advice_claims",
    "depends_on",
    "sources",
    "withdraw",
    "contingencies",
    "priority",
    "menu",
    "next_test",
];

const WRITE_ACTIONS: &[&str] = &[
    "batch",
    "decide",
    "correct",
    "withdraw",
    "commit",
    "adopt",
    "undo",
    "prioritize",
    "import",
    "policy",
    "experiment",
    "approve",
    "cancel",
    "settings",
    "bulk",
    "create",
    "verify",
    "ingest_results",
];

const EXISTING_WORKSPACE_ACTIONS: &[&str] = &[
    "correct",
    "commit",
    "preview",
    "adopt",
    "undo",
    "withdraw",
    "prioritize",
    "get",
    "compile",
    "diagnose",
    "verify",
];

fn fresh_op_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("op-{ts:x}-{}-{n}", std::process::id())
}

fn collect_fact_units_from_patch(patch: &Map<String, Value>, out: &mut BTreeMap<String, String>) {
    if let Some(Value::Array(facts)) = patch.get("facts") {
        for f in facts {
            if let (Some(id), Some(u)) = (
                f.get("id").and_then(Value::as_str),
                f.get("unit").and_then(Value::as_str),
            ) && !id.is_empty()
                && !u.trim().is_empty()
            {
                out.insert(id.to_string(), u.to_string());
            }
        }
    }
}

fn compile_patch_checks(
    patch: &mut Map<String, Value>,
    known_units: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    collect_fact_units_from_patch(patch, known_units);
    let Some(Value::Array(checks)) = patch.get("checks").cloned() else {
        return Ok(());
    };
    if !checks.iter().any(Value::is_string) {
        return Ok(());
    }
    let mut compiled_checks = Vec::with_capacity(checks.len());
    let mut extra_facts = Vec::new();
    for (idx, item) in checks.into_iter().enumerate() {
        if let Value::String(raw) = item {
            let default_id = format!("check_{}", idx + 1);
            let (chk, synth_facts) =
                parse_symbolic_check(&raw, &default_id, known_units).map_err(Error::from)?;
            for sf in synth_facts {
                known_units.insert(sf.id.clone(), sf.unit.clone());
                extra_facts.push(serde_json::to_value(sf)?);
            }
            compiled_checks.push(serde_json::to_value(chk)?);
        } else {
            compiled_checks.push(item);
        }
    }
    patch.insert("checks".into(), Value::Array(compiled_checks));
    if !extra_facts.is_empty() {
        let facts_entry = patch
            .entry("facts".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(arr) = facts_entry {
            arr.extend(extra_facts);
        }
    }
    Ok(())
}

/// Compile any algebraic string `checks` (`"loop_ok: a + b <= cap"`) inside
/// `body.patch` or `body.operations[*].patch`. Safe for both strict `dispatch`
/// and `dispatch_interactive`.
pub(crate) fn compile_shorthand_checks(body: &mut Value) -> Result<(), Error> {
    let Some(obj) = body.as_object_mut() else {
        return Ok(());
    };
    let mut known_units = BTreeMap::new();
    if let Some(ws_id) = obj.get("workspace_id").and_then(Value::as_str)
        && let Ok(store) = Store::local()
        && let Ok(sess) = store.read(ws_id)
    {
        for f in sess.decisions.facts() {
            if !f.unit.trim().is_empty() {
                known_units.insert(f.id.clone(), f.unit.clone());
            }
        }
    }
    if let Some(Value::Object(patch)) = obj.get_mut("patch") {
        compile_patch_checks(patch, &mut known_units)?;
    }
    if let Some(Value::Array(ops)) = obj.get_mut("operations") {
        // Pre-scan all batch facts first so forward-referenced units resolve too.
        for op in ops.iter() {
            if let Some(Value::Object(patch)) = op.get("patch") {
                collect_fact_units_from_patch(patch, &mut known_units);
            }
        }
        for op in ops.iter_mut() {
            if let Some(Value::Object(patch)) = op.get_mut("patch") {
                compile_patch_checks(patch, &mut known_units)?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Full zero-error interactive normalizer
// ---------------------------------------------------------------------------

fn looks_like_file_source(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    [".md", ".txt", ".log", ".json", ".csv", ".toml", ".yaml", ".yml", "#l"]
        .iter()
        .any(|ext| lower.contains(ext))
}

fn normalize_fact(raw: &mut Value) {
    let Some(f) = raw.as_object_mut() else {
        return;
    };
    if f.get("kind").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty()) {
        let src = f.get("source").and_then(Value::as_str).unwrap_or("");
        let inferred_kind = if looks_like_file_source(src) {
            "observed"
        } else {
            "supplied"
        };
        f.insert("kind".into(), Value::String(inferred_kind.into()));
    } else if let Some(k) = f.get("kind").and_then(Value::as_str).map(str::to_string)
        && QUALITY_NAMES.contains(&k.as_str())
    {
        if !f.contains_key("quality") {
            f.insert("quality".into(), Value::String(k));
        }
        let src = f.get("source").and_then(Value::as_str).unwrap_or("");
        let inferred_kind = if looks_like_file_source(src) {
            "observed"
        } else {
            "supplied"
        };
        f.insert("kind".into(), Value::String(inferred_kind.into()));
    }
    for num_key in ["value", "upper"] {
        if let Some(s) = f.get(num_key).and_then(Value::as_str)
            && let Ok(v) = s.trim().parse::<f64>()
            && v.is_finite()
        {
            f.insert(num_key.into(), json!(v));
        }
    }
    if let Some(Value::Array(arr)) = f.get("supersedes").cloned() {
        if arr.len() == 1
            && let Some(s) = arr[0].as_str()
        {
            f.insert("supersedes".into(), Value::String(s.to_string()));
        } else if arr.is_empty() {
            f.remove("supersedes");
        }
    }
    if let Some(s) = f.get("conflicts_with").and_then(Value::as_str).map(str::to_string) {
        let vec_val = if s.trim().is_empty() {
            Vec::new()
        } else {
            vec![Value::String(s.trim().to_string())]
        };
        f.insert("conflicts_with".into(), Value::Array(vec_val));
    }
    for nullable in ["as_of", "supersedes"] {
        let drop = match f.get(nullable) {
            Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        };
        if drop {
            f.remove(nullable);
        }
    }
    let has_value = f.get("value").is_some_and(|v| !v.is_null());
    let empty_unit = f
        .get("unit")
        .and_then(Value::as_str)
        .is_none_or(|u| u.trim().is_empty());
    if has_value && empty_unit {
        f.insert("unit".into(), Value::String("1".into()));
    }
    let empty_text = f
        .get("text")
        .and_then(Value::as_str)
        .is_none_or(|t| t.trim().is_empty());
    if empty_text {
        let from_label = f
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let from_quote = f
            .get("quote")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let id_str = f.get("id").and_then(Value::as_str).unwrap_or("fact");
        let unit_str = f.get("unit").and_then(Value::as_str).unwrap_or("");
        let from_val = f.get("value").and_then(Value::as_f64).map(|v| {
            if unit_str.is_empty() || unit_str == "1" {
                format!("{id_str}: {v}")
            } else {
                format!("{id_str}: {v} {unit_str}")
            }
        });
        let synth = from_label
            .or(from_quote)
            .or(from_val)
            .unwrap_or_else(|| id_str.to_string());
        f.insert("text".into(), Value::String(synth));
    }
    f.remove("label");

    let kind = f
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("supplied")
        .to_string();
    let is_aux = f.get("auxiliary").and_then(Value::as_bool).unwrap_or(false);
    let empty_src = f
        .get("source")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty());
    let empty_quote = f
        .get("quote")
        .and_then(Value::as_str)
        .is_none_or(|q| q.trim().is_empty());
    let fallback_quote = f
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| f.get("id").and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string();

    if kind == "supplied" || is_aux {
        if empty_src {
            f.insert("source".into(), Value::String("Owner update".into()));
        }
        if empty_quote {
            f.insert("quote".into(), Value::String(fallback_quote));
        }
    } else if kind == "observed" && !empty_src && empty_quote && !fallback_quote.is_empty() {
        f.insert("quote".into(), Value::String(fallback_quote));
    }
}

fn normalize_expr_node(node: &mut Value) {
    match node {
        Value::String(s) => {
            *node = json!({ "fact": s });
        }
        Value::Array(items) => {
            for item in items {
                normalize_expr_node(item);
            }
        }
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if matches!(k.as_str(), "left" | "right" | "add" | "sub" | "mul" | "div") {
                    normalize_expr_node(v);
                }
            }
        }
        _ => {}
    }
}

fn normalize_checks(checks: &mut [Value]) {
    for (idx, c) in checks.iter_mut().enumerate() {
        let Some(obj) = c.as_object_mut() else {
            continue;
        };
        if let Some(rule) = obj.get_mut("rule") {
            normalize_expr_node(rule);
        }
        let empty_label = obj
            .get("label")
            .and_then(Value::as_str)
            .is_none_or(|l| l.trim().is_empty());
        if empty_label {
            let lbl = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("Check {}", idx + 1));
            obj.insert("label".into(), Value::String(lbl));
        }
    }
}

fn extract_commitment_string(raw: &Value) -> Option<String> {
    match raw {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Object(map) => ["value", "text", "choice", "summary", "decision"]
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        _ => None,
    }
}

fn take_inline_commitment(obj: &mut Map<String, Value>) -> Option<String> {
    let mut found = None;
    if let Some(top) = obj.remove("commitment") {
        found = extract_commitment_string(&top);
    }
    if let Some(Value::Object(patch)) = obj.get_mut("patch")
        && let Some(in_patch) = patch.remove("commitment")
        && let Some(s) = extract_commitment_string(&in_patch)
    {
        found = Some(s);
    }
    found
}

fn normalize_single_body(action: &str, obj: &mut Map<String, Value>) -> String {
    if let Some(Value::Object(payload)) = obj.remove("payload") {
        for (k, v) in payload {
            obj.entry(k).or_insert(v);
        }
    }
    // Worker findings are untrusted. Inferring a quote, source or kind here
    // would certify an unsupported claim, and stripping a field would hide an
    // attempt to exceed the worker's authority. Pass them on untouched.
    if action == "ingest_results" {
        obj.remove("interactive");
        obj.remove("normalize");
        return action.to_string();
    }
    for extra in ["reason", "note", "comment", "rationale", "interactive", "normalize"] {
        obj.remove(extra);
    }
    if matches!(action, "undo" | "audit" | "list" | "get" | "diagnose") {
        obj.remove("text");
        obj.remove("patch");
        return action.to_string();
    }
    if action == "commit" {
        if !obj.contains_key("patch")
            && let Some(c) = obj.remove("commitment")
        {
            obj.insert("patch".into(), json!({ "commitment": c }));
        }
        if let Some(Value::Object(patch)) = obj.get_mut("patch")
            && let Some(c) = patch.get("commitment").cloned()
            && let Some(s) = extract_commitment_string(&c)
        {
            patch.insert("commitment".into(), Value::String(s));
        }
        obj.remove("text");
        return action.to_string();
    }
    if matches!(action, "decide" | "correct" | "preview" | "withdraw" | "prioritize") {
        let mut lifted = Map::new();
        for &key in PATCH_FIELDS {
            if let Some(v) = obj.remove(key) {
                lifted.insert(key.to_string(), v);
            }
        }
        if !lifted.is_empty() {
            match obj.get_mut("patch") {
                Some(Value::Object(existing)) => {
                    for (k, v) in lifted {
                        existing.entry(k).or_insert(v);
                    }
                }
                _ => {
                    obj.insert("patch".into(), Value::Object(lifted));
                }
            }
        }
    }
    if let Some(Value::Object(patch)) = obj.get_mut("patch") {
        let invalid_menu_spec = patch.get("menu").is_some_and(|m| {
            m.is_string()
                || m.as_object().is_some_and(|map| {
                    !map.contains_key("evidence") || !map.contains_key("groups")
                })
        });
        if invalid_menu_spec {
            let note = match patch.remove("menu") {
                Some(Value::String(s)) => (!s.trim().is_empty()).then(|| s.trim().to_string()),
                Some(other) => Some(serde_json::to_string(&other).unwrap_or_default()),
                None => None,
            };
            if let Some(note) = note.filter(|s| !s.is_empty()) {
                let facts_entry = patch
                    .entry("facts".to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Value::Array(arr) = facts_entry {
                    arr.push(json!({
                        "id": "menu_summary_note",
                        "text": note,
                        "quote": note,
                        "source": "Owner update",
                        "kind": "supplied",
                        "quality": "exact",
                        "auxiliary": true,
                    }));
                }
            }
        }
        let mut local_fids = BTreeSet::new();
        if let Some(Value::Array(facts)) = patch.get_mut("facts") {
            for f in facts {
                normalize_fact(f);
                if let Some(fid) = f.get("id").and_then(Value::as_str) {
                    local_fids.insert(fid.to_string());
                }
            }
        }
        if let Some(Value::Array(srcs)) = patch.get_mut("sources") {
            srcs.retain(|v| {
                v.as_str()
                    .is_some_and(|s| local_fids.contains(s) || !looks_like_file_source(s))
            });
        }
        if let Some(Value::Array(checks)) = patch.get_mut("checks") {
            normalize_checks(checks);
        }
    }
    if let Some(Value::Array(facts)) = obj.get_mut("facts") {
        for f in facts {
            normalize_fact(f);
        }
    }
    // Auto-upgrade `correct` with extra non-commitment patch fields to atomic `decide`.
    if action == "correct"
        && let Some(Value::Object(patch)) = obj.get("patch")
    {
        let has_extra = patch
            .iter()
            .any(|(k, v)| k != "facts" && !v.is_null());
        let has_commit = patch.get("commitment").is_some_and(|v| !v.is_null());
        if has_extra && !has_commit {
            obj.insert("action".into(), Value::String("decide".into()));
            return "decide".into();
        }
    }
    action.to_string()
}

fn collect_expr_refs(node: &Value, out: &mut BTreeSet<String>) {
    match node {
        Value::Object(map) => {
            if let Some(fid) = map.get("fact").and_then(Value::as_str) {
                out.insert(fid.to_string());
            }
            for v in map.values() {
                collect_expr_refs(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_expr_refs(v, out);
            }
        }
        _ => {}
    }
}

fn collect_step_fact_refs(step: &Value) -> BTreeSet<String> {
    let mut refs = BTreeSet::new();
    let Some(Value::Object(patch)) = step.get("patch") else {
        return refs;
    };
    if let Some(Value::Array(sources)) = patch.get("sources") {
        for s in sources.iter().filter_map(Value::as_str) {
            refs.insert(s.to_string());
        }
    }
    if let Some(Value::Array(facts)) = patch.get("facts") {
        for f in facts {
            if let Some(sup) = f.get("supersedes").and_then(Value::as_str) {
                refs.insert(sup.to_string());
            }
            if let Some(Value::Array(cw)) = f.get("conflicts_with") {
                for c in cw.iter().filter_map(Value::as_str) {
                    refs.insert(c.to_string());
                }
            }
        }
    }
    if let Some(Value::Array(checks)) = patch.get("checks") {
        for c in checks {
            if let Some(rule) = c.get("rule") {
                collect_expr_refs(rule, &mut refs);
            }
        }
    }
    if let Some(Value::Array(claims)) = patch.get("claims") {
        for cl in claims {
            if let Some(Value::Array(fids)) = cl.get("facts") {
                for fid in fids.iter().filter_map(Value::as_str) {
                    refs.insert(fid.to_string());
                }
            }
        }
    }
    refs
}

fn prepare_batch_ops(raw_ops: Vec<Value>) -> Result<Vec<Value>, Error> {
    if raw_ops.is_empty() {
        return Err("Batch requires a non-empty operations array.".into());
    }
    let mut expanded: Vec<Value> = Vec::new();
    let mut pending_commits: Vec<Value> = Vec::new();

    for (idx, mut item) in raw_ops.into_iter().enumerate() {
        let Some(obj) = item.as_object_mut() else {
            return Err(format!("Batch step {idx} must be a JSON object.").into());
        };
        let raw_action = obj
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::from(format!("Batch step {idx} is missing 'action'.")))?
            .to_string();
        if raw_action == "batch" {
            return Err(format!("Batch step {idx} cannot nest 'batch'.").into());
        }
        let eff_action = normalize_single_body(&raw_action, obj);
        obj.insert("action".into(), Value::String(eff_action.clone()));
        for strip in ["workspace_id", "revision", "operation_id", "response_format"] {
            obj.remove(strip);
        }
        if eff_action == "decide" {
            let commit_text = take_inline_commitment(obj);
            let dec_id = obj.get("decision_id").cloned();
            expanded.push(item);
            if let Some(c) = commit_text {
                let mut c_step = Map::new();
                c_step.insert("action".into(), Value::String("commit".into()));
                if let Some(id) = dec_id {
                    c_step.insert("decision_id".into(), id);
                }
                c_step.insert("patch".into(), json!({ "commitment": c }));
                pending_commits.push(Value::Object(c_step));
            }
        } else {
            expanded.append(&mut pending_commits);
            expanded.push(item);
        }
    }
    expanded.append(&mut pending_commits);

    // 1. Topological sort of contiguous unique `decide` blocks by `depends_on`.
    let mut pos = 0;
    while pos < expanded.len() {
        let is_dec = expanded[pos].get("action").and_then(Value::as_str) == Some("decide")
            && expanded[pos].get("decision_id").and_then(Value::as_str).is_some();
        if !is_dec {
            pos += 1;
            continue;
        }
        let mut end = pos;
        let mut seen_ids = BTreeSet::new();
        while end < expanded.len() {
            if expanded[end].get("action").and_then(Value::as_str) != Some("decide") {
                break;
            }
            let Some(id) = expanded[end].get("decision_id").and_then(Value::as_str) else {
                break;
            };
            if !seen_ids.insert(id.to_string()) {
                break;
            }
            end += 1;
        }
        if end - pos > 1 {
            let mut remaining: Vec<Value> = expanded[pos..end].to_vec();
            let mut placed = BTreeSet::new();
            let mut sorted = Vec::with_capacity(remaining.len());
            let mut progress = true;
            while !remaining.is_empty() && progress {
                progress = false;
                let mut i = 0;
                while i < remaining.len() {
                    let deps_ok = remaining[i]
                        .pointer("/patch/depends_on")
                        .and_then(Value::as_array)
                        .is_none_or(|deps| {
                            deps.iter()
                                .filter_map(Value::as_str)
                                .filter(|d| seen_ids.contains(*d))
                                .all(|d| placed.contains(d))
                        });
                    if deps_ok {
                        let step = remaining.remove(i);
                        if let Some(id) = step.get("decision_id").and_then(Value::as_str) {
                            placed.insert(id.to_string());
                        }
                        sorted.push(step);
                        progress = true;
                    } else {
                        i += 1;
                    }
                }
            }
            if remaining.is_empty() {
                for (offset, item) in sorted.into_iter().enumerate() {
                    expanded[pos + offset] = item;
                }
            }
        }
        pos = end;
    }

    // 2. Compile shorthand algebraic check strings across all batch steps before fact hoisting!
    let mut batch_wrap = json!({ "operations": expanded });
    compile_shorthand_checks(&mut batch_wrap)?;
    let mut out = batch_wrap["operations"].take().as_array().cloned().unwrap_or_default();

    // 3. Hoist forward-referenced facts defined in later `decide` steps.
    let mut defined_so_far = BTreeSet::new();
    for i in 0..out.len() {
        let is_decide = out[i].get("action").and_then(Value::as_str) == Some("decide");
        if let Some(Value::Array(facts)) = out[i].pointer("/patch/facts") {
            for fid in facts.iter().filter_map(|f| f.get("id").and_then(Value::as_str)) {
                defined_so_far.insert(fid.to_string());
            }
        }
        if !is_decide {
            continue;
        }
        let mut changed = true;
        while changed {
            changed = false;
            let refs = collect_step_fact_refs(&out[i]);
            for r in refs {
                if defined_so_far.contains(&r) {
                    continue;
                }
                let mut hoisted_fact: Option<Value> = None;
                for later in out.iter_mut().skip(i + 1) {
                    if later.get("action").and_then(Value::as_str) != Some("decide") {
                        continue;
                    }
                    let Some(Value::Object(lpatch)) = later.get_mut("patch") else {
                        continue;
                    };
                    let Some(Value::Array(lfacts)) = lpatch.get_mut("facts") else {
                        continue;
                    };
                    if let Some(fidx) = lfacts
                        .iter()
                        .position(|f| f.get("id").and_then(Value::as_str) == Some(r.as_str()))
                    {
                        hoisted_fact = Some(lfacts.remove(fidx));
                        let sources = lpatch
                            .entry("sources".to_string())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Value::Array(sarr) = sources
                            && !sarr.iter().any(|x| x.as_str() == Some(r.as_str()))
                        {
                            sarr.push(Value::String(r.clone()));
                        }
                        break;
                    }
                }
                if let Some(fact_val) = hoisted_fact {
                    if let Some(Value::Object(cur_patch)) = out[i].get_mut("patch") {
                        let cur_facts = cur_patch
                            .entry("facts".to_string())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Value::Array(farr) = cur_facts {
                            farr.push(fact_val);
                        }
                    }
                    defined_so_far.insert(r);
                    changed = true;
                }
            }
        }
    }

    Ok(out)
}

fn latest_workspace_id(store: &Store) -> Result<Option<String>, Error> {
    let list = store.list()?;
    Ok(list.first().map(|w| w.id.clone()))
}

/// Interactive zero-error entry point for MCP, Pi (`"interactive": true`), and
/// conversational agent hosts.
pub(crate) fn dispatch_interactive(mut body: Value) -> Result<Value, Error> {
    let Some(obj) = body.as_object_mut() else {
        return Err("Request body must be a JSON object.".into());
    };
    let raw_action = obj
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::from("Missing 'action'."))?
        .to_string();

    if raw_action == "batch" {
        if let Some(Value::Object(payload)) = obj.remove("payload") {
            for (k, v) in payload {
                obj.entry(k).or_insert(v);
            }
        }
        for extra in ["reason", "note", "comment", "rationale", "interactive", "normalize"] {
            obj.remove(extra);
        }
        let ops = obj
            .remove("operations")
            .and_then(|v| v.as_array().cloned())
            .ok_or_else(|| Error::from("Batch requires a non-empty operations array."))?;
        let mut normalized_ops = prepare_batch_ops(ops)?;
        let is_inline = obj.get("inline").is_some_and(|v| !v.is_null());
        let is_temp = obj.get("temporary").and_then(Value::as_bool).unwrap_or(false);
        let has_ws = obj
            .get("workspace_id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let first_act = normalized_ops
            .first()
            .and_then(|s| s.get("action"))
            .and_then(Value::as_str)
            .unwrap_or("");

        let store = Store::local()?;
        if !has_ws && !is_inline && !is_temp && !matches!(first_act, "decide" | "create")
            && let Some(latest_id) = latest_workspace_id(&store)?
        {
            obj.insert("workspace_id".into(), Value::String(latest_id));
        }

        let ws_id = obj
            .get("workspace_id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);

        let mut existing_ids = BTreeSet::new();
        if let Some(ref id) = ws_id
            && !is_inline
        {
            let needs_rev = obj.get("revision").is_none_or(Value::is_null);
            let needs_obj = normalized_ops.iter().any(|s| {
                s.get("action").and_then(Value::as_str) == Some("decide")
                    && s.pointer("/patch/objective")
                        .and_then(Value::as_str)
                        .is_none_or(|o| o.trim().is_empty())
            });
            if (needs_rev || needs_obj)
                && let Ok(sess) = store.read(id)
            {
                if needs_rev {
                    obj.insert("revision".into(), json!(sess.revision));
                }
                for d in sess.decisions.current() {
                    existing_ids.insert(d.id.clone());
                }
            }
        }

        for step in &mut normalized_ops {
            if step.get("action").and_then(Value::as_str) == Some("decide") {
                let dec_id = step
                    .get("decision_id")
                    .and_then(Value::as_str)
                    .unwrap_or("main")
                    .to_string();
                let missing_obj = step
                    .pointer("/patch/objective")
                    .and_then(Value::as_str)
                    .is_none_or(|o| o.trim().is_empty());
                let missing_text = step
                    .get("text")
                    .and_then(Value::as_str)
                    .is_none_or(|t| t.trim().is_empty());
                if missing_obj && missing_text && (ws_id.is_none() || !existing_ids.contains(&dec_id))
                    && let Some(Value::Object(patch)) = step.get_mut("patch")
                {
                    let fallback = patch
                        .get("recommendation")
                        .and_then(Value::as_str)
                        .filter(|r| !r.trim().is_empty())
                        .unwrap_or(&dec_id)
                        .to_string();
                    patch.insert("objective".into(), Value::String(fallback));
                }
                existing_ids.insert(dec_id);
            }
        }

        if obj
            .get("operation_id")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
        {
            obj.insert("operation_id".into(), Value::String(fresh_op_id()));
        }
        obj.insert("operations".into(), Value::Array(normalized_ops));
        return decision_service::dispatch(body);
    }

    let eff_action = normalize_single_body(&raw_action, obj);
    let is_inline = obj.get("inline").is_some_and(|v| !v.is_null());
    let is_temp = obj.get("temporary").and_then(Value::as_bool).unwrap_or(false);
    let has_ws = obj
        .get("workspace_id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());

    // 1-call cold-restart `audit` without `workspace_id`.
    if eff_action == "audit" && !has_ws && !is_inline {
        let store = Store::local()?;
        let workspaces = store.list()?;
        let Some(latest) = workspaces.first() else {
            return Ok(json!({
                "workspaces": [],
                "error": "No saved workspaces found."
            }));
        };
        let mut out = decision_service::dispatch(json!({
            "action": "audit",
            "workspace_id": latest.id,
        }))?;
        if let Some(map) = out.as_object_mut() {
            map.insert("all_workspaces".into(), serde_json::to_value(workspaces)?);
        }
        return Ok(out);
    }

    // Standalone `decide` with inline `commitment` executes atomically as a 2-step batch.
    if eff_action == "decide"
        && let Some(commit_text) = take_inline_commitment(obj)
    {
        let ws_id = obj.remove("workspace_id");
        let rev = obj.remove("revision");
        let op_id = obj.remove("operation_id");
        let temp = obj.remove("temporary");
        let inl = obj.remove("inline");
        obj.remove("response_format");
        let dec_id = obj.get("decision_id").cloned();
        let mut commit_step = Map::new();
        commit_step.insert("action".into(), Value::String("commit".into()));
        if let Some(id) = dec_id {
            commit_step.insert("decision_id".into(), id);
        }
        commit_step.insert("patch".into(), json!({ "commitment": commit_text }));
        let mut batch_req = Map::new();
        batch_req.insert("action".into(), Value::String("batch".into()));
        if let Some(w) = ws_id {
            batch_req.insert("workspace_id".into(), w);
        }
        if let Some(r) = rev {
            batch_req.insert("revision".into(), r);
        }
        if let Some(o) = op_id {
            batch_req.insert("operation_id".into(), o);
        }
        if let Some(t) = temp {
            batch_req.insert("temporary".into(), t);
        }
        if let Some(i) = inl {
            batch_req.insert("inline".into(), i);
        }
        batch_req.insert(
            "operations".into(),
            Value::Array(vec![Value::Object(obj.clone()), Value::Object(commit_step)]),
        );
        return dispatch_interactive(Value::Object(batch_req));
    }

    let store = Store::local()?;
    if !has_ws
        && !is_inline
        && !is_temp
        && (EXISTING_WORKSPACE_ACTIONS.contains(&raw_action.as_str())
            || EXISTING_WORKSPACE_ACTIONS.contains(&eff_action.as_str()))
        && let Some(latest_id) = latest_workspace_id(&store)?
    {
        obj.insert("workspace_id".into(), Value::String(latest_id));
    }

    if WRITE_ACTIONS.contains(&eff_action.as_str()) {
        if let Some(ws_id) = obj
            .get("workspace_id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            && !is_inline
        {
            let needs_rev = obj.get("revision").is_none_or(Value::is_null);
            let needs_obj = eff_action == "decide"
                && obj
                    .get("patch")
                    .and_then(|p| p.get("objective"))
                    .and_then(Value::as_str)
                    .is_none_or(|o| o.trim().is_empty())
                && obj
                    .get("text")
                    .and_then(Value::as_str)
                    .is_none_or(|t| t.trim().is_empty());
            if (needs_rev || needs_obj)
                && let Ok(sess) = store.read(&ws_id)
            {
                if needs_rev {
                    obj.insert("revision".into(), json!(sess.revision));
                }
                let dec_id = obj
                    .get("decision_id")
                    .and_then(Value::as_str)
                    .unwrap_or("main")
                    .to_string();
                if needs_obj
                    && sess.decisions.decision(&dec_id).is_none()
                    && let Some(Value::Object(patch)) = obj.get_mut("patch")
                {
                    let fallback = patch
                        .get("recommendation")
                        .and_then(Value::as_str)
                        .filter(|r| !r.trim().is_empty())
                        .unwrap_or(&dec_id)
                        .to_string();
                    patch.insert("objective".into(), Value::String(fallback));
                }
            }
        }
        if obj
            .get("operation_id")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
        {
            obj.insert("operation_id".into(), Value::String(fresh_op_id()));
        }
    }

    compile_shorthand_checks(&mut body)?;
    decision_service::dispatch(body)
}
