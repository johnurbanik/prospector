//! Phase 2.3: Native stdio MCP server (`prospector mcp`).
//!
//! Pure JSON-RPC 2.0 over stdin/stdout (newline-delimited), implementing the
//! MCP lifecycle (`initialize`, `notifications/initialized`, `ping`,
//! `tools/*`, `resources/*`, `prompts/*`) with no external crates beyond `serde_json`.
//! All diagnostics/compilation go through `prospector-core` / the existing
//! elicitation session machinery, so MCP, CLI, and Studio share one solver.
//!
//! Tools exposed:
//! * `prospect_decision` — resumable cross-client decisions and evidence.
//! * `prospect_domains` — starter domain packs.
//! * `prospect_check` — ProspectGraph JSON → WorkspaceDiagnostics JSON.
//! * `prospect_compile` — ProspectGraph JSON (+ optional format/target) →
//!   compiled report markdown or agent-bundle JSON.
//! * `prospect_session_init` / `_step` / `_finalize` — headless elicitation
//!   sessions (state kept in-process, keyed by `session_id`, and also
//!   returned inline so stateless clients can round-trip `state`).
//! * `prospect_brain_resolve` — ancestor-resolved Personal Brain entries for
//!   an explicit local `brain_dir` + `scope` (never any default roaming).

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};

use prospector_core::brain::{BrainStore, validate_scope};
use prospector_core::compilers::{
    OutputFormat, compile_agent_bundle, compile_human_report, render_output_format,
    synthesize_governing_rules,
};
use prospector_core::domains::effective_crux_checklist;
use prospector_core::elicitation::{
    AtomicFacts, ElicitationSessionState, GraphDiff, apply_turn, build_final_turn_prompt,
    build_turn0_prompt_with_priors, build_turn_prompt, facts_to_diff, init_session,
    seed_session_graph,
};
use prospector_core::models::ProspectGraph;
use prospector_core::workspace_solver::WorkspaceSolver;

use crate::llm_bridge::LlmProvider;

mod catalog;
mod scout_cache;
use scout_cache::{ScoutCache, ScoutKey};

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
/// MCP protocol versions this server actually implements. Negotiation
/// must never echo an arbitrary/future client version back: unsupported
/// requests fall back to `DEFAULT_PROTOCOL_VERSION`.
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

struct McpServer {
    sessions: HashMap<String, ElicitationSessionState>,
    next_session_id: u64,
    scout: ScoutCache,
}

pub(crate) fn run_mcp() -> std::process::ExitCode {
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut writer = std::io::BufWriter::new(stdout.lock());
    let mut server = McpServer { sessions: HashMap::new(), next_session_id: 1, scout: ScoutCache::default() };

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break, // EOF: client closed the pipe
            Ok(_) => {}
            Err(_) => break,
        }
        if line.trim().is_empty() {
            continue;
        }
        if line.len() > MAX_LINE_BYTES {
            let resp = error_response(Value::Null, -32600, "message exceeds 4 MiB limit");
            let _ = writeln!(writer, "{resp}");
            let _ = writer.flush();
            continue;
        }
        for response in server.handle_line(&line) {
            let _ = writeln!(writer, "{response}");
        }
        let _ = writer.flush();
    }
    std::process::ExitCode::SUCCESS
}

impl McpServer {
    fn handle_line(&mut self, line: &str) -> Vec<String> {
        let value: Value = match crate::decision_service::parse(line.as_bytes()) {
            Ok(v) => v,
            Err(_) => return vec![error_response(Value::Null, -32700, "parse error")],
        };
        // Tolerate JSON-RPC batches even though MCP clients don't send them.
        if let Value::Array(items) = value {
            let mut out = Vec::new();
            for item in items {
                out.extend(self.handle_one(&item));
            }
            return out;
        }
        self.handle_one(&value)
    }

    fn handle_one(&mut self, req: &Value) -> Vec<String> {
        let Some(obj) = req.as_object() else {
            return vec![error_response(Value::Null, -32600, "invalid request: expected a JSON-RPC object")];
        };
        let id = obj.get("id").cloned().unwrap_or(Value::Null);
        let is_notification = !obj.contains_key("id");
        let Some(method) = obj.get("method").and_then(|m| m.as_str()) else {
            if is_notification {
                return Vec::new();
            }
            return vec![error_response(id, -32600, "invalid request: missing method")];
        };
        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => vec![result_response(id, self.initialize_result(&params))],
            "ping" => vec![result_response(id, json!({}))],
            "notifications/initialized" | "notifications/cancelled" | "notifications/progress" => {
                Vec::new() // notifications never get a response
            }
            "tools/list" => vec![result_response(id, json!({"tools": tool_definitions()}))],
            "tools/call" => match self.call_tool(&params) {
                Ok(result) => vec![result_response(id, result)],
                Err((code, message)) => vec![error_response(id, code, &message)],
            },
            // A notification never gets a response, even a misdirected one.
            "resources/list" | "resources/templates/list" | "resources/read" | "prompts/list" | "prompts/get"
                if !is_notification =>
            {
                let result = match method {
                    "resources/list" => Ok(catalog::list_resources()),
                    "resources/templates/list" => Ok(catalog::list_resource_templates()),
                    "resources/read" => catalog::read_resource(&params),
                    "prompts/list" => Ok(catalog::list_prompts()),
                    _ => catalog::get_prompt(&params),
                };
                match result {
                    Ok(result) => vec![result_response(id, result)],
                    Err((code, message)) => vec![error_response(id, code, &message)],
                }
            }
            _ => {
                if is_notification {
                    Vec::new()
                } else {
                    vec![error_response(id, -32601, &format!("method not found: {method}"))]
                }
            }
        }
    }

    fn initialize_result(&self, params: &Value) -> Value {
        let requested = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(DEFAULT_PROTOCOL_VERSION);
        let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            DEFAULT_PROTOCOL_VERSION
        };
        json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": {"listChanged": false},
                "resources": {"subscribe": false, "listChanged": false},
                "prompts": {"listChanged": false},
            },
            "serverInfo": {
                "name": "prospector",
                "title": "Prospector neuro-symbolic sensemaking workbench",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": "Drive the Prospector solver core: check ProspectGraph JSON for diagnostics, compile specs/bundles, run elicitation sessions, record solver results on a decision with prospect_decision verify, and resolve Personal Brain priors from an explicit local brain_dir.",
        })
    }

    fn call_tool(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| (-32602, "missing tool name in tools/call params".to_string()))?;
        let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        if !args.is_object() && !args.is_null() {
            return Err((-32602, "tools/call arguments must be a JSON object".to_string()));
        }
        let mut args = if args.is_null() { json!({}) } else { args };
        unstringify_json_fields(&mut args);
        match name {
            "prospect_decision" => {
                if args["action"] == "settings" {
                    return Self::tool_error("Set local workspace permissions directly in Studio or the CLI.");
                }
                if args["action"] == "decide" && !args["patch"].is_object() {
                    let has_lifted = [
                        "objective",
                        "recommendation",
                        "facts",
                        "checks",
                        "claims",
                        "depends_on",
                        "sources",
                    ]
                    .iter()
                    .any(|k| args.get(*k).is_some_and(|v| !v.is_null()));
                    if !has_lifted {
                        return Self::tool_error(
                            "Use this conversation to supply patch. No nested provider is required.",
                        );
                    }
                }
                match crate::decision_norm::dispatch_interactive(args) {
                    Ok(mut v) => {
                        if v.get("response_format").is_none() {
                            crate::decision_service::compact(&mut v);
                        }
                        let text = v.to_string();
                        Self::tool_ok_with_text(v, text)
                    }
                    Err(e) => Ok(tool_result(e.0, true)),
                }
            }
            "prospect_options" => self.tool_options(&args),
            "prospect_models" => self.tool_models(&args),
            "prospect_schedule" => self.tool_schedule(&args),
            "prospect_scout" => self.tool_scout(&args),
            "prospect_domains" => self.tool_domains(&args),
            "prospect_check" => self.tool_check(&args),
            "prospect_compile" => self.tool_compile(&args),
            "prospect_session_init" => self.tool_session_init(&args),
            "prospect_session_step" => self.tool_session_step(&args),
            "prospect_session_finalize" => self.tool_session_finalize(&args),
            "prospect_brain_resolve" => self.tool_brain_resolve(&args),
            other => Err((-32602, format!("unknown tool '{other}'"))),
        }
    }

    // -- tool result helpers -------------------------------------------------

    /// MCP tool result carrying both text content (the pretty JSON / report)
    /// and structured content for clients that negotiate it.
    fn tool_ok(structured: Value) -> Result<Value, (i64, String)> {
        Ok(tool_result(structured, false))
    }

    fn tool_ok_with_text(structured: Value, text: String) -> Result<Value, (i64, String)> {
        Ok(json!({
            "content": [{"type": "text", "text": text}],
            "structuredContent": structured,
            "isError": false,
        }))
    }

    fn tool_error(message: &str) -> Result<Value, (i64, String)> {
        Ok(tool_result(json!({"error": message}), true))
    }

    // -- tools ---------------------------------------------------------------

    fn tool_domains(&self, args: &Value) -> Result<Value, (i64, String)> {
        let explicit_dir = str_arg(args, &["domains_dir", "dir", "domainsDir"]);
        let packs = match explicit_dir {
            Some(dir) => {
                let loaded = prospector_core::domains::load_domain_packs(&PathBuf::from(&dir))
                    .map_err(|e| (-32602, e))?;
                if loaded.is_empty() {
                    return Err((-32602, format!("no domain packs found in '{dir}'")));
                }
                loaded.into_values().collect::<Vec<_>>()
            }
            None => crate::builtin_domain_packs(),
        };
        Self::tool_ok(json!({
            "domains": packs,
            "count": packs.len(),
        }))
    }

    fn tool_options(&self, args: &Value) -> Result<Value, (i64, String)> {
        let input: prospector_core::menu::MenuTableInput =
            serde_json::from_value(args.clone()).map_err(|e| (-32602, format!("invalid prospect_options input: {e}")))?;
        match prospector_core::menu::analyze_table(&input) {
            Ok(out) => Self::tool_ok(serde_json::to_value(out).map_err(|e| (-32603, e.to_string()))?),
            Err(msg) => Self::tool_error(&msg),
        }
    }

    fn tool_models(&self, args: &Value) -> Result<Value, (i64, String)> {
        let req: prospector_core::models_disc::ModelDiscriminationRequest =
            serde_json::from_value(args.clone()).map_err(|e| (-32602, format!("invalid prospect_models input: {e}")))?;
        match prospector_core::models_disc::discriminate_models(&req) {
            Ok(out) => Self::tool_ok(serde_json::to_value(out).map_err(|e| (-32603, e.to_string()))?),
            Err(msg) => Self::tool_error(&msg),
        }
    }

    fn tool_schedule(&self, args: &Value) -> Result<Value, (i64, String)> {
        if let Some(cands_val) = args.get("candidates") {
            let cands: Vec<prospector_core::solvers::stnu::StnuCandidate> =
                serde_json::from_value(cands_val.clone())
                    .map_err(|e| (-32602, format!("invalid STNU candidates: {e}")))?;
            return match prospector_core::solvers::stnu::check_schedule_candidates(&cands) {
                Ok(out) => Self::tool_ok(json!({ "candidates": out })),
                Err(msg) => Self::tool_error(&msg),
            };
        }
        let links_val = args
            .get("links")
            .or_else(|| args.get("temporal_links"))
            .cloned()
            .ok_or_else(|| (-32602, "prospect_schedule requires 'links' or 'candidates'".to_string()))?;
        let links: Vec<prospector_core::solvers::stnu::TemporalLink> =
            serde_json::from_value(links_val).map_err(|e| (-32602, format!("invalid STNU links: {e}")))?;
        match prospector_core::solvers::stnu::check_dynamic_controllability(&links) {
            Ok(out) => Self::tool_ok(serde_json::to_value(out).map_err(|e| (-32603, e.to_string()))?),
            Err(msg) => Self::tool_error(&msg),
        }
    }

    fn tool_scout(&mut self, args: &Value) -> Result<Value, (i64, String)> {
        match scout_with(&mut self.scout, args) {
            Ok((mut out, cache_hit)) => {
                out["cache_hit"] = json!(cache_hit);
                Self::tool_ok(out)
            }
            Err(msg) => Err((-32602, msg)),
        }
    }

    fn tool_check(&self, args: &Value) -> Result<Value, (i64, String)> {
        if let Some(lines) = args.get("lines").and_then(Value::as_str) {
            match crate::decision_service::dispatch(json!({"action": "compare", "lines": lines})) {
                Ok(out) => return Self::tool_ok(out),
                Err(e) => return Ok(tool_result(e.0, true)),
            }
        }
        if let Some(tb) = args.get("tail_bounds") {
            let req: prospector_core::tail_bounds::TailBoundRequest =
                serde_json::from_value(tb.clone()).map_err(|e| (-32602, format!("invalid tail_bounds: {e}")))?;
            match prospector_core::tail_bounds::analyze_tail_bounds(&req) {
                Ok(out) => return Self::tool_ok(serde_json::to_value(out).map_err(|e| (-32603, e.to_string()))?),
                Err(msg) => return Self::tool_error(&msg),
            }
        }
        if let Some(soka) = args.get("soka_align") {
            match crate::decision_service::dispatch(json!({"action": "compare", "soka_align": soka})) {
                Ok(out) => return Self::tool_ok(out.get("result").cloned().unwrap_or(out)),
                Err(e) => return Ok(tool_result(e.0, true)),
            }
        }
        if let Some(dsm_val) = args.get("dsm") {
            let dsm: prospector_core::solvers::dsm::Dsm = serde_json::from_value(dsm_val.clone())
                .map_err(|e| (-32602, format!("invalid dsm: {e}")))?;
            let out = dsm.analyze();
            return Self::tool_ok(serde_json::to_value(out).map_err(|e| (-32603, e.to_string()))?);
        }
        if let Some(dyn_val) = args.get("dynamics") {
            let req: prospector_core::dynamics::DynamicsRequest =
                serde_json::from_value(dyn_val.clone())
                    .map_err(|e| (-32602, format!("invalid dynamics: {e}")))?;
            return match prospector_core::dynamics::analyze_dynamics(&req) {
                Ok(out) => Self::tool_ok(serde_json::to_value(out).map_err(|e| (-32603, e.to_string()))?),
                Err(msg) => Self::tool_error(&msg),
            };
        }
        if let Some(out_val) = args.get("outranking") {
            let req: prospector_core::outranking::OutrankingMatrixRequest =
                serde_json::from_value(out_val.clone())
                    .map_err(|e| (-32602, format!("invalid outranking: {e}")))?;
            return match prospector_core::outranking::analyze_outranking_matrix(&req) {
                Ok(out) => Self::tool_ok(serde_json::to_value(out).map_err(|e| (-32603, e.to_string()))?),
                Err(msg) => Self::tool_error(&msg),
            };
        }
        let graph = match graph_arg(args) {
            Ok(g) => g,
            Err(e) => return Err((-32602, e)),
        };
        let mut solver_opts = prospector_core::workspace_solver::WorkspaceSolverOptions {
            max_relaxation_size: 6,
            max_alternative_relaxations: 8,
            max_conflicts: 8,
        };
        if let Some(n) = args.get("max_relaxation_size").and_then(Value::as_u64) {
            solver_opts.max_relaxation_size = (n as usize).clamp(1, 16);
        }
        if let Some(n) = args.get("max_alternative_relaxations").and_then(Value::as_u64) {
            solver_opts.max_alternative_relaxations = (n as usize).clamp(1, 32);
        }
        if let Some(n) = args.get("max_conflicts").and_then(Value::as_u64) {
            solver_opts.max_conflicts = (n as usize).clamp(1, 32);
        }
        let diagnostics = WorkspaceSolver::with_options(solver_opts).analyze(&graph);
        let mut value = serde_json::to_value(&diagnostics).map_err(|e| (-32603, e.to_string()))?;
        if let Value::Object(map) = &mut value {
            map.insert("graph".to_string(), serde_json::to_value(&graph).unwrap_or(Value::Null));
        }
        Self::tool_ok(value)
    }

    fn tool_compile(&self, args: &Value) -> Result<Value, (i64, String)> {
        if let Some(soka) = args.get("soka_align") {
            match crate::decision_service::dispatch(json!({"action": "compare", "soka_align": soka})) {
                Ok(out) => return Self::tool_ok(out.get("result").cloned().unwrap_or(out)),
                Err(e) => return Ok(tool_result(e.0, true)),
            }
        }
        let graph = match graph_arg(args) {
            Ok(g) => g,
            Err(e) => return Err((-32602, e)),
        };
        compile_graph_result(&graph, args)
    }

    fn tool_session_init(&mut self, args: &Value) -> Result<Value, (i64, String)> {
        let goal = str_arg(args, &["goal"])
            .ok_or_else(|| (-32602, "prospect_session_init requires 'goal'".to_string()))?;
        let domain_raw = str_arg(args, &["domain_id", "domain", "domainId"])
            .unwrap_or_else(|| "general".to_string());
        let domains_dir = str_arg(args, &["domains_dir", "domainsDir"]);
        let pack = crate::resolve_domain_pack(&domain_raw, domains_dir)
            .map_err(|e| (-32602, e))?;
        let canonical = pack
            .as_ref()
            .map_or_else(|| crate::canonical_domain(&domain_raw), |p| p.id.clone());

        // Optional Personal Brain priors (explicit local dir + scope only).
        let brain_dir_raw = str_arg(args, &["brain_dir", "brainDir", "dir"]);
        let brain_scope_raw = str_arg(args, &["brain_scope", "scope"]);
        let brain_requested = brain_dir_raw.is_some() || brain_scope_raw.is_some();
        let mut brain_entries = Vec::new();
        let mut brain_scope: Option<String> = None;
        if brain_requested {
            let dir = brain_dir_raw.clone().map(PathBuf::from).unwrap_or_else(|| crate::brain_dir(&[]));
            let scope = brain_scope_raw.clone().unwrap_or_else(|| "root".to_string());
            let normalized = validate_scope(&scope).map_err(|e| (-32602, e))?;
            let entries = BrainStore::new(dir)
                .resolve_ancestors(&normalized)
                .map_err(|e| (-32602, e))?;
            brain_scope = Some(normalized);
            brain_entries = entries;
        }

        let seed_graph = seed_session_graph(pack.as_ref(), &canonical, &goal);
        let cruxes = effective_crux_checklist(pack.as_ref());
        let (diff, prov_name, prov_model, prov_base, prov_tc, prov_pw, prov_think) =
            if let Some(facts_val) = args.get("facts").or_else(|| args.get("atomic_facts")) {
                let af: AtomicFacts = serde_json::from_value(facts_val.clone())
                    .map_err(|e| (-32602, format!("invalid 'facts' (AtomicFacts): {e}")))?;
                (facts_to_diff(&af, &seed_graph), "host".to_string(), None, None, false, false, None)
            } else if let Some(diff_val) = args.get("diff") {
                let gd: GraphDiff = serde_json::from_value(diff_val.clone())
                    .map_err(|e| (-32602, format!("invalid 'diff' (GraphDiff): {e}")))?;
                (gd, "host".to_string(), None, None, false, false, None)
            } else {
                let provider = make_mcp_provider(args, None, false, false, None).map_err(|e| (-32602, e))?;
                let model = provider.model.clone();
                let prompt = build_turn0_prompt_with_priors(&goal, &canonical, pack.as_ref(), &brain_entries);
                let seed_state = prospector_core::elicitation::ElicitationSessionState::new(seed_graph.clone(), goal.clone());
                let d = provider
                    .complete_atomic_or_diff_with_state(&prompt, &seed_graph, Some(&seed_state))
                    .map_err(|e| (-32603, format!("LLM bridge failed: {e}")))?;
                (
                    d,
                    provider.kind_name().to_string(),
                    model,
                    provider.base_url(),
                    provider.tool_calling,
                    provider.pointwise,
                    provider.thinking.clone(),
                )
            };
        let mut state = init_session(goal, pack, diff).map_err(|e| (-32603, e))?;
        if brain_requested {
            state.seed_memory_priors(&brain_entries);
            state.brain_scope = brain_scope;
        }
        if let Some(n) = parse_bundle_size_arg(args)? {
            state.probe_bundle_size = n;
            let _ = crate::refresh_session(&mut state);
        }
        state.provider = prov_name;
        state.model = prov_model;
        state.base_url = prov_base;
        state.tool_calling = prov_tc;
        state.pointwise = prov_pw;
        state.thinking = prov_think;

        let session_id = format!("sess-{}", self.next_session_id);
        self.next_session_id += 1;
        let mut payload = session_payload(session_id.clone(), &state);
        if let Value::Object(ref mut map) = payload {
            map.insert("crux_checklist".to_string(), json!(cruxes));
        }
        self.sessions.insert(session_id, state);
        Self::tool_ok(payload)
    }

    fn tool_session_step(&mut self, args: &Value) -> Result<Value, (i64, String)> {
        let answer = str_arg(args, &["answer", "text"])
            .ok_or_else(|| (-32602, "prospect_session_step requires 'answer'".to_string()))?;
        let (mut state, session_id) = self.take_session(args)?;
        // Already stopped: step is a no-op (mirrors the CLI) unless the
        // caller insists on a fresh answer-less state round-trip.
        if state.stopped {
            let payload = session_payload(session_id.clone(), &state);
            self.sessions.insert(session_id, state);
            return Self::tool_ok(payload);
        }
        let bundle_size = match parse_bundle_size_arg(args) {
            Ok(n) => n,
            Err(e) => {
                self.sessions.insert(session_id, state);
                return Err(e);
            }
        };
        if let Some(n) = bundle_size {
            state.probe_bundle_size = n;
        }
        if let Some(facts_val) = args.get("facts").or_else(|| args.get("atomic_facts")) {
            let af: AtomicFacts = match serde_json::from_value(facts_val.clone()) {
                Ok(f) => f,
                Err(e) => {
                    self.sessions.insert(session_id, state);
                    return Err((-32602, format!("invalid 'facts' (AtomicFacts): {e}")));
                }
            };
            let diff = facts_to_diff(&af, &state.graph);
            let _ = apply_turn(&mut state, &answer, diff);
            if state.provider.is_empty() {
                state.provider = "host".to_string();
            }
        } else if let Some(diff_val) = args.get("diff") {
            let diff: GraphDiff = match serde_json::from_value(diff_val.clone()) {
                Ok(d) => d,
                Err(e) => {
                    self.sessions.insert(session_id, state);
                    return Err((-32602, format!("invalid 'diff' (GraphDiff): {e}")));
                }
            };
            let _ = apply_turn(&mut state, &answer, diff);
            if state.provider.is_empty() {
                state.provider = "host".to_string();
            }
        } else {
            let fallback = if state.provider.is_empty() || state.provider == "host" {
                None
            } else {
                Some(state.provider.clone())
            };
            let provider = match make_mcp_provider(args, fallback.as_deref(), state.tool_calling, state.pointwise, state.thinking.clone()) {
                Ok(p) => p,
                Err(e) => {
                    self.sessions.insert(session_id, state);
                    return Err((-32602, e));
                }
            };
            let model = provider.model.clone();
            let final_turn = args.get("final_turn").or_else(|| args.get("no_questions")).and_then(|v| v.as_bool()).unwrap_or(false)
                || args.get("finalTurn").and_then(|v| v.as_bool()).unwrap_or(false);
            let provider = provider.with_no_questions(final_turn);
            let prompt = if final_turn { build_final_turn_prompt(&state, &answer) } else { build_turn_prompt(&state, &answer) };
            let diff = match provider.complete_atomic_or_diff_with_state(&prompt, &state.graph, Some(&state)) {
                Ok(d) => d,
                Err(e) => {
                    self.sessions.insert(session_id, state);
                    return Err((-32603, format!("LLM bridge failed: {e}")));
                }
            };
            let _ = apply_turn(&mut state, &answer, diff);
            state.provider = provider.kind_name().to_string();
            state.model = model;
            state.base_url = provider.base_url().or_else(|| state.base_url.clone());
            state.tool_calling = provider.tool_calling;
            state.pointwise = provider.pointwise;
            state.thinking = provider.thinking.clone();
        }
        let payload = session_payload(session_id.clone(), &state);
        self.sessions.insert(session_id, state);
        Self::tool_ok(payload)
    }

    fn tool_session_finalize(&mut self, args: &Value) -> Result<Value, (i64, String)> {
        let (state, session_id) = match self.take_session(args) {
            Ok((state, id)) => (state, Some(id)),
            Err(e) => return Err(e),
        };
        let result = match compile_graph_result(&state.graph, args) {
            Ok(r) => r,
            Err(e) => {
                // Keep the session alive across a bad format/target so the
                // client can retry finalize instead of losing the session.
                if let Some(id) = &session_id {
                    self.sessions.insert(id.clone(), state);
                }
                return Err(e);
            }
        };
        // Capture the compiled output before unwrapping the tool envelope
        // below (after unwrapping, `structuredContent` no longer exists).
        let output_text = result
            .get("structuredContent")
            .and_then(|sc| sc.get("output"))
            .and_then(|o| o.as_str())
            .map(ToString::to_string);
        let mut result = match result {
            Value::Object(mut map) => {
                // Unwrap the standard tool envelope so finalize callers see
                // format/output/bundle at the top level of structuredContent.
                if let Some(sc) = map.get("structuredContent").cloned()
                    && let Value::Object(sc_map) = sc
                {
                    map = sc_map;
                }
                Value::Object(map)
            }
            other => other,
        };
        if let Value::Object(map) = &mut result {
            map.insert(
                "session_id".to_string(),
                session_id.clone().map_or(Value::Null, |id| json!(id)),
            );
            map.insert(
                "state".to_string(),
                serde_json::to_value(&state).map_err(|e| (-32603, e.to_string()))?,
            );
            map.insert(
                "graph".to_string(),
                serde_json::to_value(&state.graph).map_err(|e| (-32603, e.to_string()))?,
            );
        }
        if let Some(id) = session_id {
            self.sessions.insert(id, state);
        }
        match output_text {
            Some(text) => Self::tool_ok_with_text(result, text),
            None => Self::tool_ok(result),
        }
    }

    fn tool_brain_resolve(&self, args: &Value) -> Result<Value, (i64, String)> {
        let Some(scope_raw) = str_arg(args, &["scope", "brain_scope", "brainScope"]) else {
            return Self::tool_error("prospect_brain_resolve requires an explicit 'scope'");
        };
        let scope = validate_scope(&scope_raw).map_err(|e| (-32602, e))?;
        // Privacy invariant: never silently read the default brain
        // directory over MCP — the caller must name the exact local
        // brain_dir whose (personal) entries may be resolved.
        let Some(dir_raw) = str_arg(args, &["brain_dir", "brainDir", "dir"]) else {
            return Self::tool_error(
                "prospect_brain_resolve requires an explicit 'brain_dir' (no default brain directory is ever read implicitly)",
            );
        };
        let dir = PathBuf::from(dir_raw);
        let entries = BrainStore::new(&dir)
            .resolve_ancestors(&scope)
            .map_err(|e| (-32602, e))?;
        Self::tool_ok(json!({
            "scope": scope,
            "brain_dir": dir.display().to_string(),
            "entries": entries,
            "count": entries.len(),
        }))
    }

    /// Resolve the target session for step/finalize: `session_id` (in-process
    /// store) wins, then an inline `state` object round-tripped by the
    /// client (possibly nested under `state` or as the whole arguments).
    fn take_session(
        &mut self,
        args: &Value,
    ) -> Result<(ElicitationSessionState, String), (i64, String)> {
        if let Some(id) = str_arg(args, &["session_id", "sessionId"]) {
            if let Some(state) = self.sessions.remove(&id) {
                return Ok((state, id));
            }
            // Unknown id but an inline state was also provided: use the state
            // under the caller-supplied id.
            if let Ok(state) = state_arg(args) {
                return Ok((state, id));
            }
            return Err((-32602, format!("unknown session_id '{id}' (session may have expired with the MCP process)")));
        }
        if let Ok(state) = state_arg(args) {
            let id = format!("sess-{}", self.next_session_id);
            self.next_session_id += 1;
            return Ok((state, id));
        }
        Err((-32602, "requires 'session_id' from prospect_session_init or an inline 'state'".to_string()))
    }
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn str_arg(args: &Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| {
        args.get(*n)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string)
    })
}

fn parse_bundle_size_arg(args: &Value) -> Result<Option<usize>, (i64, String)> {
    match args.get("bundle").or_else(|| args.get("bundle_size")) {
        None => Ok(None),
        Some(v) => {
            let n = v
                .as_u64()
                .ok_or_else(|| (-32602, "invalid 'bundle' (expected integer 1-5)".to_string()))?;
            if !(1..=5).contains(&n) {
                return Err((-32602, format!("invalid bundle {n} (expected 1-5)")));
            }
            Ok(Some(n as usize))
        }
    }
}

fn normalize_graph_shorthand(mut v: Value) -> Value {
    if let Value::Object(ref mut map) = v {
        if !map.contains_key("id") {
            map.insert("id".into(), json!("check-graph"));
        }
        if !map.contains_key("title") {
            map.insert("title".into(), json!("Check Graph"));
        }
        if !map.contains_key("morphology") {
            map.insert("morphology".into(), Value::Null);
        }
        if let Some(Value::Object(morph)) = map.get_mut("morphology") {
            if !morph.contains_key("id") {
                morph.insert("id".into(), json!("morph-1"));
            }
            if !morph.contains_key("name") {
                morph.insert("name".into(), json!("Morphology"));
            }
        }
        if let Some(Value::Array(top_args)) = map.remove("arguments") {
            let mut normalized_args = Vec::with_capacity(top_args.len());
            for mut a in top_args {
                if let Value::Object(ref mut amap) = a {
                    let fallback_claim = amap
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("claim")
                        .to_string();
                    if !amap.contains_key("claim") {
                        amap.insert("claim".into(), json!(fallback_claim));
                    }
                    if let Some(Value::Array(atks)) = amap.remove("attacks") {
                        let entry = amap
                            .entry("rebutters")
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Value::Array(rebs) = entry {
                            rebs.extend(atks);
                        }
                    }
                }
                normalized_args.push(a);
            }
            let modules = map
                .entry("modules")
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(marr) = modules {
                marr.push(json!({
                    "id": "__arguments__",
                    "name": "Arguments",
                    "purpose": "Top-level argumentation framework",
                    "arguments": normalized_args,
                }));
            }
        }
        if let Some(Value::Array(marr)) = map.get_mut("modules") {
            for m in marr.iter_mut() {
                if let Value::Object(mmap) = m {
                    let mid = mmap
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("module")
                        .to_string();
                    if !mmap.contains_key("name") {
                        mmap.insert("name".into(), json!(mid));
                    }
                    if !mmap.contains_key("purpose") {
                        mmap.insert("purpose".into(), json!("Module"));
                    }
                    if let Some(Value::Array(aarr)) = mmap.get_mut("arguments") {
                        for a in aarr.iter_mut() {
                            if let Value::Object(amap) = a {
                                let aid = amap
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .unwrap_or("arg")
                                    .to_string();
                                if !amap.contains_key("claim") {
                                    amap.insert("claim".into(), json!(aid));
                                }
                                if let Some(Value::Array(atks)) = amap.remove("attacks") {
                                    let entry = amap
                                        .entry("rebutters")
                                        .or_insert_with(|| Value::Array(Vec::new()));
                                    if let Value::Array(rebs) = entry {
                                        rebs.extend(atks);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    v
}

/// Extract a ProspectGraph from arguments: `graph`/`workspace`/
/// `prospect_graph`/`input` object, a `graph_json` string, or the arguments
/// themselves when they look like a graph (have `modules`, `morphology`, or `arguments`).
fn graph_arg(args: &Value) -> Result<ProspectGraph, String> {
    for key in ["graph", "workspace", "prospect_graph", "prospectGraph", "input"] {
        if let Some(v) = args.get(key) {
            return serde_json::from_value::<ProspectGraph>(normalize_graph_shorthand(v.clone()))
                .map_err(|e| format!("invalid '{key}': {e}"));
        }
    }
    if let Some(raw) = str_arg(args, &["graph_json", "graphJson"]) {
        let parsed: Value =
            serde_json::from_str(&raw).map_err(|e| format!("invalid 'graph_json': {e}"))?;
        return serde_json::from_value::<ProspectGraph>(normalize_graph_shorthand(parsed))
            .map_err(|e| format!("invalid 'graph_json': {e}"));
    }
    if args.get("modules").is_some()
        || args.get("morphology").is_some()
        || args.get("arguments").is_some()
        || args.get("resource_borders").is_some()
    {
        return serde_json::from_value::<ProspectGraph>(normalize_graph_shorthand(args.clone()))
            .map_err(|e| format!("invalid ProspectGraph arguments: {e}"));
    }
    Err("missing ProspectGraph: pass arguments.graph (a ProspectGraph JSON object)".to_string())
}

/// Extract an ElicitationSessionState from `state` (direct or nested).
fn state_arg(args: &Value) -> Result<ElicitationSessionState, (i64, String)> {
    for candidate in [args.get("state"), Some(args)] {
        if let Some(v) = candidate
            && let Ok(state) = serde_json::from_value::<ElicitationSessionState>(v.clone())
        {
            return Ok(state);
        }
    }
    Err((-32602, "invalid or missing 'state' (expected ElicitationSessionState JSON)".to_string()))
}

fn make_mcp_provider(args: &Value, fallback_provider: Option<&str>, fallback_tool_calling: bool, fallback_pointwise: bool, fallback_thinking: Option<String>) -> Result<LlmProvider, String> {
    // MCP defaults to the offline `mock` provider so a bare tools/call never
    // hangs waiting on an external subscription CLI; pass provider="pi" etc.
    // to drive a real subscription, mirroring the session CLI flags.
    let provider_raw = str_arg(args, &["provider", "llm_provider", "llmProvider"])
        .or_else(|| fallback_provider.map(ToString::to_string))
        .unwrap_or_else(|| "mock".to_string());
    let model = str_arg(args, &["model"]);
    let base_url = str_arg(args, &["base_url", "baseUrl"]);
    let api_key = str_arg(args, &["api_key", "apiKey"]);
    let tool_calling = args.get("tool_calling").or_else(|| args.get("toolCalling"))
        .and_then(|v| v.as_bool().or_else(|| v.as_str().map(|sv| matches!(sv.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on"))))
        .unwrap_or(fallback_tool_calling);
    let mut provider = if base_url.is_none() && api_key.is_none() {
        LlmProvider::new(&provider_raw, model)?
    } else {
        LlmProvider::new_with(&provider_raw, model, base_url, api_key)?
    };
    provider.tool_calling = provider.tool_calling || tool_calling;
    // Explicit MCP `thinking` overrides env/state; invalid values are
    // ignored by the bridge (per-phase defaults then apply).
    let thinking_arg = str_arg(args, &["thinking"]);
    let thinking = thinking_arg.or_else(|| provider.thinking.clone()).or(fallback_thinking);
    provider = provider.with_thinking(thinking);
    // Explicit MCP `pointwise` (including false) overrides auto-detection.
    provider.pointwise = match args.get("pointwise") {
        Some(v) => v.as_bool().or_else(|| v.as_str().map(|sv| matches!(sv.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on"))).unwrap_or(false),
        None => provider.pointwise || fallback_pointwise,
    };
    Ok(provider)
}

fn compile_graph_result(graph: &ProspectGraph, args: &Value) -> Result<Value, (i64, String)> {
    let format_raw = str_arg(args, &["format"]);
    let target_raw = str_arg(args, &["target"]).unwrap_or_else(|| "human".to_string());
    let effective_raw = format_raw.unwrap_or_else(|| match target_raw.as_str() {
        "agent" => "agent-bundle".to_string(),
        other => other.to_string(),
    });
    let format = OutputFormat::parse(&effective_raw).map_err(|e| (-32602, e))?;
    let (output, bundle_value): (String, Value) = if format == OutputFormat::AgentBundle {
        let bundle = compile_agent_bundle(graph);
        let pretty = serde_json::to_string_pretty(&bundle).map_err(|e| (-32603, e.to_string()))?;
        let value = serde_json::to_value(&bundle).map_err(|e| (-32603, e.to_string()))?;
        (pretty, value)
    } else if effective_raw.eq_ignore_ascii_case("human") {
        (compile_human_report(graph), Value::Null)
    } else {
        (render_output_format(graph, &format), Value::Null)
    };
    McpServer::tool_ok_with_text(
        json!({
            "format": format.slug(),
            "target": target_raw,
            "output": output,
            "text": output,
            "bundle": bundle_value,
            "workspace_id": graph.id,
        }),
        output,
    )
}

fn session_payload(session_id: String, state: &ElicitationSessionState) -> Value {
    let issues: Vec<String> = state
        .diagnostics
        .as_ref()
        .map(|d| d.issues.clone())
        .unwrap_or_default();
    let governing_rules = synthesize_governing_rules(&state.graph, state.diagnostics.as_ref());
    json!({
        "session_id": session_id,
        "status": if state.stopped { "stop" } else { "probe" },
        "turn": state.turn_history.last().map(|t| t.turn).unwrap_or(0),
        "probe": state.pending_probe,
        "probe_bundle": state.pending_probe_bundle,
        "bundle_size": state.probe_bundle_size,
        "stop_reason": state.stop_reason,
        "divergence": state.divergence,
        "diagnostics_issues": issues,
        "governing_rules": governing_rules,
        "feasible": state.diagnostics.as_ref().map(|d| d.feasible),
        "diagnostics": state.diagnostics,
        "revision": state.revision,
        "guest_proposals": state.guest_proposals,
        "memory_chips": state.active_memory_chips,
        "ignored_memory_ids": state.ignored_memory_ids,
        "brain_scope": state.brain_scope,
        "graph": state.graph,
        "state": state,
    })
}

// ---------------------------------------------------------------------------
// Shared Scout helper (used by MCP `prospect_scout` & CLI `compare { scout }`)
// ---------------------------------------------------------------------------

/// One-off search for callers without a server to hold the cache.
pub(crate) fn run_scout_search(args: &Value) -> Result<Value, String> {
    scout_with(&mut ScoutCache::default(), args).map(|(out, _)| out)
}

fn scout_with(cache: &mut ScoutCache, args: &Value) -> Result<(Value, bool), String> {
    let query = str_arg(args, &["query", "q"])
        .ok_or_else(|| "prospect_scout requires 'query'".to_string())?;
    let dir_raw = str_arg(args, &["dir", "root", "directory"])
        .ok_or_else(|| "prospect_scout requires an explicit 'dir' root".to_string())?;
    let root = PathBuf::from(&dir_raw)
        .canonicalize()
        .map_err(|e| format!("invalid scout 'dir': {e}"))?;
    if !root.is_dir() {
        return Err("prospect_scout 'dir' must be a directory".to_string());
    }
    let top_k = args
        .get("top_k")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 200))
        .unwrap_or(8);
    let max_files = args
        .get("max_files")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 10_000))
        .unwrap_or(500);
    let files: Option<Vec<String>> = args
        .get("files")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect());

    let (report, hit) = cache.search(ScoutKey { root, files, max_files }, &query, top_k)?;
    Ok((serde_json::to_value(report).map_err(|e| e.to_string())?, hit))
}

// ---------------------------------------------------------------------------
// JSON-RPC / MCP envelopes
// ---------------------------------------------------------------------------

fn result_response(id: Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn error_response(id: Value, code: i64, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message},
    })
    .to_string()
}

pub(crate) fn unstringify_json_fields(val: &mut Value) {
    const JSON_CONTAINER_KEYS: &[&str] = &[
        "operations",
        "patch",
        "candidates",
        "links",
        "temporal_links",
        "models",
        "observations",
        "experiments",
        "tail_bounds",
        "soka_align",
        "facts",
        "checks",
        "rows",
        "banned",
        "locked",
        "inspectSets",
        "depends_on",
        "sources",
        "claims",
        "contingencies",
        "graph",
        "dsm",
        "arguments",
        "dynamics",
        "outranking",
        "resources",
        "actions",
        "shocks",
        "criteria",
        "alternatives",
        "stakeholder_ranks",
        "atomic_facts",
        "findings",
        "diff",
        "input",
        "options",
        "table",
        "models_disc",
        "schedule",
        "schedules",
    ];
    match val {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if JSON_CONTAINER_KEYS.contains(&k.as_str())
                    && let Value::String(s) = v
                {
                    let t = s.trim();
                    if ((t.starts_with('[') && t.ends_with(']'))
                        || (t.starts_with('{') && t.ends_with('}')))
                        && let Ok(parsed) = serde_json::from_str::<Value>(t)
                    {
                        *v = parsed;
                    }
                }
                unstringify_json_fields(v);
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                unstringify_json_fields(item);
            }
        }
        _ => {}
    }
}

fn tool_result(structured: Value, is_error: bool) -> Value {
    let text = match &structured {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    };
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": structured,
        "isError": is_error,
    })
}

fn tool_definitions() -> Vec<Value> {
    let ids = |description: &str| json!({"type": "array", "items": {"type": "string"}, "description": description});
    let amounts = |description: &str| json!({"type": "object", "additionalProperties": {"type": "number"}, "description": description});
    let quantile = || json!({"type": ["number", "null"]});
    let stages = json!({"type": "array", "items": {
        "type": "object",
        "required": ["id", "p99"],
        "properties": {
            "id": {"type": "string"},
            "min": {"type": "number"},
            "p50": quantile(), "p90": quantile(), "p95": quantile(),
            "p99": {"type": "number"},
            "p995": quantile(), "p999": quantile(),
            "max": quantile(),
            "extra_quantiles": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}, "description": "[[level, value], ...]"},
        },
    }});
    // `p` and `prob` are accepted aliases, so only the ID is required.
    let events = json!({"type": "array", "items": {
        "type": "object",
        "required": ["id"],
        "properties": {"id": {"type": "string"}, "probability": {"type": "number", "minimum": 0, "maximum": 1}},
    }});
    let graph_schema = json!({
        "type": "object",
        "description": "ProspectGraph JSON (id/title/modules/seams/resource_borders/morphology/...).",
    });
    vec![
        crate::decision_service::tool(),
        json!({
            "name": "prospect_options",
            "description": "Exact branch-and-bound combinatorial menu & set-cover optimizer (scales smoothly to billions+ of combinations in pure Rust). Supports upper caps (mass<=760), minimum coverage bounds (z1>=2), uncapped columns (cost=*), banned pairs, locked options, and inspectSets. Returns winner, runnerUp, all optimalTies, filter funnel (examined -> lockValid -> pairValid -> feasible), winnerMargins, inspectedSets, infeasibleDiagnosis, single-bound sensitivity flips, and translationAudit.enteredBounds.",
            "inputSchema": {
                "type": "object",
                "required": ["columns", "target", "rows"],
                "properties": {
                    "columns": {"type": "string", "description": "Space-separated column bounds: name<=cap, name=cap, name>=min, or name=*."},
                    "target": {"type": "string", "description": "Objective column name."},
                    "rows": {"type": "array", "items": {"type": "string"}, "description": "Each row: '<group> <unique_option_id> <col1> <col2> ...' (nonnegative integers)."},
                    "fixed": {"type": "string", "description": "Optional base amounts in column order."},
                    "banned": {"type": "array", "items": {"type": "string"}, "description": "Incompatible option pairs '<optA> <optB>'."},
                    "locked": {"type": "array", "items": {"type": "string"}, "description": "Required option IDs."},
                    "maximize": {"type": "boolean", "description": "Maximize target instead of minimizing."},
                    "inspectSets": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}, "description": "Optional candidate option sets to evaluate for exact totals, feasibility, and per-constraint margins."},
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "prospect_models",
            "description": "Strong-Inference rival scientific/engineering model discriminator & experiment VoI selector. Flags dated observation conflicts, falsifies inconsistent models, ranks in-budget experiments by pairwise separation & EIG bits, identifies all-models-falsified windows, and emits an explicit stopping_rule certificate.",
            "inputSchema": {
                "type": "object",
                "required": ["models"],
                "properties": {
                    "observations": {"type": "array", "items": {"type": "object"}, "description": "[{id, observable, lower, upper, as_of?, supersedes?, source?}]"},
                    "models": {"type": "array", "items": {"type": "object"}, "description": "[{id, name?, predictions: {observable: [low, high]}}]"},
                    "experiments": {"type": "array", "items": {"type": "object"}, "description": "[{id, observable, cost, label?}]"},
                    "budget": {"type": "number", "description": "Optional maximum experiment cost."},
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_schedule",
            "description": "Verify Morris/Cairo Simple Temporal Network with Uncertainty (STNU) Dynamic Controllability (single 'links' array OR batch 'candidates':[{id,links}]). Distinguishes agent-controlled Requirement links from Nature/vendor Contingent intervals [lower, upper], returning dynamically_controllable, conditional WAIT gates, squeezed contingencies, and deadline_slacks [worst_case_slack, best_case_slack].",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "links": {"type": "array", "items": {"type": "object"}, "description": "[{id, source_event, target_event, lower, upper, kind: 'requirement'|'contingent'}]"},
                    "candidates": {"type": "array", "items": {"type": "object"}, "description": "Optional batch [{id, links: [...]}] to verify multiple candidate schedules in one call."},
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_scout",
            "description": "Zero-dependency BM25 local file & research corpus scout. Indexes authorized markdown/text/log/config files under an explicit local 'dir' (and optional relative 'files'), returning top-ranked passages with exact path#Lstart-Lend citations, YYYY-MM-DD as_of_hint dates, and dated_conflict_candidates. Repeated queries reuse the index until a file changes (cache_hit).",
            "inputSchema": {
                "type": "object",
                "required": ["query", "dir"],
                "properties": {
                    "query": {"type": "string", "description": "Search terms or claim to ground."},
                    "dir": {"type": "string", "description": "Explicit authorized local directory root."},
                    "files": {"type": "array", "items": {"type": "string"}, "description": "Optional explicit relative file list under dir."},
                    "top_k": {"type": "integer", "minimum": 1, "maximum": 200},
                    "max_files": {"type": "integer", "minimum": 1, "maximum": 10000},
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "prospect_domains",
            "description": "List the starter Prospector domain packs (hardware-design, research, presentation-decks, personal-introspection, travel-planning, game-mechanics, habit-coaching).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "domains_dir": {"type": "string", "description": "Optional explicit domains directory; defaults to the packs embedded in the binary."},
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_check",
            "description": "Multi-mode local verifier: (1) lines='margin: (90-4)*220 >= 9600+78*120; ...' for batched exact arithmetic; (2) tail_bounds={stages:[...], candidates?:[...], target_quantile:0.99, sla_limit:180, events?:[...]} for non-additive p99/p99.5 & Frechet bounds; (3) soka_align={self_ranking:[...], peer_rankings:[[...]]} for tie-averaged Spearman rho & blind spots; (4) dsm={nodes:[...], edges:[{from,to,weight,label?}]} for Tarjan SCCs, exact minimum-weight feedback tearing & cycle-packing LP dual certificates; (5) dynamics={resources:[{id,initial,min?,max?,clamp_max?,passive_per_step?}], actions:[{id,requires_min?,requires_max?,delta,cooldown?,max_uses?,tags?}], shocks?:[{step,id,delta?,lockout_tags?}], objective_resource?, maximize?, horizon?, allow_pass?} for game-mechanic arbitrage/exploit loops, dominant-strategy & dead-mechanic checks, vacation fatigue/delay trajectories, and habit relapse-shock falsification; (6) outranking={criteria:[{id,ordinal_rank,higher_is_better,indifference_q,preference_p,veto_v?}], alternatives:{id:{crit:score}}, stakeholder_ranks?:{person:{crit:rank}}} for Bisdorff ELECTRE ordinal outranking, hard vetoes, incomparable Pareto kernels & multi-person consensus without fake weights; or (7) graph={...} (or shorthand arguments=[...]) for WorkspaceSolver (grounded Dung semantics, QuickXplain MCS, borders, morphology, DSM, STNU).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph": graph_schema,
                    "arguments": {
                        "type": "array",
                        "description": "Mode 7 shorthand: Dung/Pollock argument graph without a full ProspectGraph.",
                        "items": {
                            "type": "object",
                            "required": ["id"],
                            "properties": {
                                "id": {"type": "string"},
                                "claim": {"type": "string", "description": "Defaults to id."},
                                "rebutters": ids("IDs of arguments that rebut this one."),
                                "undercutters": ids("IDs of arguments that undercut this one."),
                                "attacks": ids("Accepted alias, merged into rebutters."),
                                "supports": {"type": "array", "items": {"type": "object", "properties": {"dimension": {"type": "string"}, "option": {"type": "string"}}}},
                            },
                        },
                    },
                    "dsm": {
                        "type": "object",
                        "description": "Mode 4: exact cyclic SCC minimum-weight tearing with a cycle-packing dual lower bound.",
                        "required": ["nodes", "edges"],
                        "properties": {
                            "nodes": ids("Module IDs."),
                            "edges": {"type": "array", "items": {
                                "type": "object",
                                "required": ["from", "to", "weight"],
                                "properties": {
                                    "from": {"type": "string"},
                                    "to": {"type": "string"},
                                    "weight": {"type": "number", "description": "Cost of tearing this dependency."},
                                    "label": {"type": "string"},
                                },
                            }},
                        },
                    },
                    "dynamics": {
                        "type": "object",
                        "description": "Mode 5: bounded resource transitions, shock survival and exploit loops.",
                        "required": ["resources", "actions"],
                        "properties": {
                            "resources": {"type": "array", "items": {
                                "type": "object",
                                "required": ["id"],
                                "properties": {
                                    "id": {"type": "string"},
                                    "initial": {"type": "number"},
                                    "min": {"type": ["number", "null"], "description": "Hard floor."},
                                    "max": {"type": ["number", "null"], "description": "Hard ceiling unless clamp_max."},
                                    "clamp_max": {"type": "boolean"},
                                    "passive_per_step": {"type": "number"},
                                },
                            }},
                            "actions": {"type": "array", "items": {
                                "type": "object",
                                "required": ["id"],
                                "properties": {
                                    "id": {"type": "string"},
                                    "label": {"type": "string"},
                                    "requires_min": amounts("Levels needed before the action, by resource."),
                                    "requires_max": amounts("Highest levels allowed before the action, by resource."),
                                    "delta": amounts("Net change, by resource."),
                                    "cooldown": {"type": "integer", "minimum": 0},
                                    "max_uses": {"type": ["integer", "null"], "minimum": 0},
                                    "tags": ids("Tags a shock can lock out."),
                                },
                            }},
                            "shocks": {"type": "array", "items": {
                                "type": "object",
                                "required": ["step", "id"],
                                "properties": {
                                    "step": {"type": "integer", "minimum": 0, "description": "Zero-based arrival step."},
                                    "id": {"type": "string"},
                                    "description": {"type": "string"},
                                    "delta": amounts("Immediate change, by resource."),
                                    "lockout_tags": ids("Action tags disabled on this step."),
                                },
                            }},
                            "objective_resource": {"type": ["string", "null"], "description": "Defaults to the first resource."},
                            "maximize": {"type": "boolean", "description": "Default true."},
                            "horizon": {"type": "integer", "description": "Steps, 1 to 24. Default 8."},
                            "allow_pass": {"type": "boolean", "description": "Allow waiting. Default false."},
                        },
                    },
                    "outranking": {
                        "type": "object",
                        "description": "Mode 6: ordinal outranking with vetoes and multi-stakeholder consensus.",
                        "required": ["criteria", "alternatives"],
                        "properties": {
                            "criteria": {"type": "array", "items": {
                                "type": "object",
                                "required": ["id", "ordinal_rank", "higher_is_better", "indifference_q", "preference_p"],
                                "properties": {
                                    "id": {"type": "string"},
                                    "ordinal_rank": {"type": "integer", "minimum": 0, "description": "1 is the most important. Ties are allowed."},
                                    "higher_is_better": {"type": "boolean"},
                                    "indifference_q": {"type": "number"},
                                    "preference_p": {"type": "number"},
                                    "veto_v": {"type": ["number", "null"]},
                                },
                            }},
                            "alternatives": {"type": "object", "additionalProperties": {"type": "object", "additionalProperties": {"type": "number"}}, "description": "{alternative: {criterion: score}}"},
                            "stakeholder_ranks": {"type": "object", "additionalProperties": {"type": "object", "additionalProperties": {"type": "integer", "minimum": 0}}, "description": "{person: {criterion: ordinal_rank}}"},
                        },
                    },
                    "max_relaxation_size": {"type": "integer", "minimum": 1, "maximum": 16, "description": "Graph mode only."},
                    "max_alternative_relaxations": {"type": "integer", "minimum": 1, "maximum": 32, "description": "Graph mode only."},
                    "max_conflicts": {"type": "integer", "minimum": 1, "maximum": 32, "description": "Graph mode only."},
                    "lines": {"type": "string", "description": "Mode 1: semicolon- or newline-separated numeric comparisons with optional 'label:' prefix."},
                    "tail_bounds": {
                        "type": "object",
                        "description": "Mode 2: joint quantile bounds from stages, event probabilities, or a batch of candidates.",
                        "properties": {
                            "stages": stages,
                            "events": events,
                            "candidates": {"type": "array", "items": {
                                "type": "object",
                                "required": ["id"],
                                "properties": {"id": {"type": "string"}, "stages": stages, "events": events},
                            }},
                            "target_quantile": {"type": "number", "description": "Between 0 and 1. Default 0.99."},
                            "sla_limit": {"type": ["number", "null"], "description": "Limit to certify, in the stage unit."},
                            "unit": {"type": "string"},
                        },
                    },
                    "soka_align": {
                        "type": "object",
                        "description": "Mode 3: tie-averaged Spearman rank correlation and blind spots.",
                        "required": ["self_ranking", "peer_rankings"],
                        "properties": {
                            "self_ranking": ids("Items, most important first."),
                            "peer_rankings": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}, "description": "One ranking per peer."},
                        },
                    },
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_compile",
            "description": "Compile a ProspectGraph into a human report (spec/recipe/shortlist/gdd/itinerary/habit-protocol/slides/decision/custom) or an agent-bundle JSON via format=agent-bundle or target=agent.",
            "inputSchema": {
                "type": "object",
                "required": ["graph"],
                "properties": {
                    "graph": graph_schema,
                    "format": {"type": "string", "description": "auto|spec|recipe|shortlist|gdd|itinerary|habit-protocol|slides|decision|decision-note|outline|checklist|agent-bundle|subagent-briefs|custom:<label> (default: spec via target=human)"},
                    "target": {"type": "string", "enum": ["human", "agent"], "description": "human (default) or agent for the modular execution bundle."},
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_session_init",
            "description": "Start an active elicitation session for an ambiguous or open-ended goal (Turn-0 possibility enumeration + BED-LLM Plan-EIG probe ranking). In MCP host conversations, pass `facts` (AtomicFacts: {dimensions, archetypes, constraints_or_vetoes, caps_or_borders, unspoken_warrants, costs, incompatibilities, foils, next_questions}) directly from your own reasoning for instant <2ms pure-Rust graph seeding & probe ranking with ZERO nested LLM subprocess! Returns session_id, ranked probe_bundle (with 5-exit Mind-the-Gap choices), diagnostics, crux_checklist, and governing_rules.",
            "inputSchema": {
                "type": "object",
                "required": ["goal"],
                "properties": {
                    "goal": {"type": "string"},
                    "domain_id": {"type": "string", "description": "hardware-design|research|presentation-decks|personal-introspection|travel-planning|game-mechanics|habit-coaching|general (aliases accepted)."},
                    "facts": {"type": "object", "description": "Direct host-LLM AtomicFacts ({dimensions, archetypes, constraints_or_vetoes, caps_or_borders, unspoken_warrants, costs, draws, incompatibilities, foils, next_questions}) — runs in <2ms pure Rust with zero nested provider!"},
                    "provider": {"type": "string", "description": "mock (default when facts omitted)|pi|claude|codex|openai-compat"},
                    "model": {"type": "string"},
                    "base_url": {"type": "string"},
                    "api_key": {"type": "string"},
                    "bundle": {"type": "integer", "minimum": 1, "maximum": 5},
                    "brain_dir": {"type": "string", "description": "Explicit local Personal Brain directory."},
                    "brain_scope": {"type": "string", "description": "Brain scope to ancestor-resolve (default root)."},
                    "domains_dir": {"type": "string"},
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_session_step",
            "description": "Record the user's answer in an elicitation session and update BED-LLM Plan-EIG probes, QuickXplain conflicts, and governing_rules. Pass `facts` (AtomicFacts extracted from the user's answer) directly for <2ms pure-Rust execution without launching a nested provider. Identify the session by session_id OR inline state.",
            "inputSchema": {
                "type": "object",
                "required": ["answer"],
                "anyOf": [{"required": ["session_id"]}, {"required": ["state"]}],
                "properties": {
                    "session_id": {"type": "string", "description": "session_id from prospect_session_init. Provide session_id OR state (exactly one identification path is required)."},
                    "state": {"type": "object", "description": "ElicitationSessionState returned by init/step (for stateless clients). Provide state OR session_id."},
                    "answer": {"type": "string"},
                    "facts": {"type": "object", "description": "Direct host-LLM AtomicFacts extracted from `answer` (runs in <2ms pure Rust with zero nested provider)."},
                    "provider": {"type": "string"},
                    "model": {"type": "string"},
                    "base_url": {"type": "string"},
                    "api_key": {"type": "string"},
                    "bundle": {"type": "integer", "minimum": 1, "maximum": 5},
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_session_finalize",
            "description": "Finalize an elicitation session: compile its graph to a human report (optionally --format spec|recipe|shortlist|gdd|slides|decision|decision-note|outline|checklist|custom:...) or the agent-bundle JSON.",
            "inputSchema": {
                "type": "object",
                "anyOf": [{"required": ["session_id"]}, {"required": ["state"]}],
                "properties": {
                    "session_id": {"type": "string", "description": "session_id from prospect_session_init/step. Provide session_id OR state."},
                    "state": {"type": "object", "description": "ElicitationSessionState returned by init/step. Provide state OR session_id."},
                    "target": {"type": "string", "enum": ["human", "agent"]},
                    "format": {"type": "string"},
                },
                "additionalProperties": true,
            },
        }),
        json!({
            "name": "prospect_brain_resolve",
            "description": "Ancestor-resolve active Personal Brain entries for an explicit local brain_dir and scope (root -> ... -> scope; sibling branches never load).",
            "inputSchema": {
                "type": "object",
                "required": ["scope", "brain_dir"],
                "properties": {
                    "scope": {"type": "string", "description": "Brain scope, e.g. life/food-dinner."},
                    "brain_dir": {"type": "string", "description": "Explicit local Personal Brain directory (required; no default is ever read implicitly)."},
                },
                "additionalProperties": true,
            },
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_list_covers_slice3_surface() {
        let defs = tool_definitions();
        let names: Vec<&str> = defs
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
            .collect();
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
    }

    #[test]
    fn session_step_schema_documents_session_id_or_state_anyof_pr15() {
        let defs = tool_definitions();
        let step = defs.iter().find(|t| t["name"] == "prospect_session_step").expect("step tool");
        let schema = &step["inputSchema"];
        let anyof = schema.get("anyOf").and_then(|v| v.as_array()).expect("anyOf session_id|state required");
        assert!(anyof.iter().any(|a| a.get("required").and_then(|r| r.as_array()).is_some_and(|r| r.len() == 1 && r[0] == "session_id")), "{schema}");
        assert!(anyof.iter().any(|a| a.get("required").and_then(|r| r.as_array()).is_some_and(|r| r.len() == 1 && r[0] == "state")), "{schema}");
        assert!(schema["properties"]["session_id"]["description"].as_str().is_some_and(|d| d.contains("session_id OR state")));
        assert!(schema["properties"]["state"]["description"].as_str().is_some_and(|d| d.contains("state OR session_id")));
        let fin = defs.iter().find(|t| t["name"] == "prospect_session_finalize").expect("finalize tool");
        assert!(fin["inputSchema"].get("anyOf").is_some(), "finalize schema: {}", fin["inputSchema"]);
    }

    #[test]
    fn check_schema_describes_each_mode_without_closing_the_tool() {
        let defs = tool_definitions();
        let check = defs.iter().find(|t| t["name"] == "prospect_check").expect("check tool");
        let schema = &check["inputSchema"];
        assert_eq!(schema["additionalProperties"], true);
        assert!(schema.get("required").is_none());
        for (mode, field) in [
            ("dsm", "edges"),
            ("dynamics", "actions"),
            ("outranking", "criteria"),
            ("tail_bounds", "stages"),
            ("soka_align", "self_ranking"),
        ] {
            assert!(schema["properties"][mode]["properties"][field].is_object(), "{mode}.{field}");
        }
    }

    #[test]
    fn graph_arg_accepts_nested_and_bare_shapes() {
        let bare = json!({"id":"g1","title":"T","modules":[],"seams":[],"resource_borders":[],"morphology":null});
        let wrapped = json!({"graph": bare.clone()});
        assert_eq!(graph_arg(&bare).unwrap().id, "g1");
        assert_eq!(graph_arg(&wrapped).unwrap().id, "g1");
        assert!(graph_arg(&json!({"nope": 1})).is_err());
    }
}
