//! Phase 2.1 subscription-first LLM bridge.
//!
//! Invokes the user's already-authenticated local CLIs as subprocesses
//! (`pi -p --no-session --no-tools`, `claude -p`, `codex exec`) — no extra
//! API keys, no local models. Robust JSON-block extraction tolerates prose
//! and markdown fences around the payload; on schema/parse failure exactly
//! one deterministic validate-and-repair round is attempted.

use std::process::Command;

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
    let expanded = token.replace("%~dp0", &dir.display().to_string()).replace("%dp0%", &dir.display().to_string());
    let js_path = if std::path::Path::new(&expanded).is_absolute() { std::path::PathBuf::from(expanded) } else { dir.join(expanded) };
    if !js_path.is_file() { return None; }
    let node = resolve_binary("node");
    if node.as_os_str().is_empty() { return None; }
    Some((node, js_path))
}

use serde::de::DeserializeOwned;

/// Which local subscription CLI (or offline mock) backs the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmProviderKind {
    Pi,
    Claude,
    Codex,
    Mock,
}

impl LlmProviderKind {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pi" => Ok(Self::Pi),
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "mock" => Ok(Self::Mock),
            other => Err(format!("unknown provider '{other}' (expected pi|claude|codex|mock)")),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::Pi => "pi", Self::Claude => "claude", Self::Codex => "codex", Self::Mock => "mock" }
    }
}

/// A configured bridge: provider kind plus optional model override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmProvider {
    pub kind: LlmProviderKind,
    pub model: Option<String>,
}

impl LlmProvider {
    pub fn new(kind_raw: &str, model: Option<String>) -> Result<Self, String> {
        Ok(Self { kind: LlmProviderKind::parse(kind_raw)?, model: model.filter(|m| !m.trim().is_empty()) })
    }
    pub fn kind_name(&self) -> &'static str { self.kind.as_str() }

    fn command_for(&self, prompt: &str) -> Option<(String, Vec<String>)> {
        match self.kind {
            LlmProviderKind::Mock => None,
            LlmProviderKind::Pi => {
                // Prompt goes over stdin (see complete()): pi -p with no
                // positional message reads the prompt from stdin, avoiding
                // Windows argv quoting of multi-line prompts entirely.
                // --no-context-files stops AGENTS.md/CLAUDE.md in the cwd
                // from poisoning bridge replies (prompts are self-contained).
                let mut args = vec!["-p".to_string(), "--no-session".to_string(), "--no-tools".to_string(), "--no-context-files".to_string()];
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
        let (bin, args) = self.command_for(prompt).expect("non-mock command");
        let resolved = resolve_binary(&bin);
        let stdin_data = if self.kind == LlmProviderKind::Pi { Some(prompt) } else { None };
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

fn parse_json<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    let block = extract_json_block(raw)?;
    match serde_json::from_str::<T>(&block) {
        Ok(v) => Ok(v),
        Err(e) => {
            // Tolerant pass: parsing through Value collapses duplicate keys
            // (last wins, which serde structs reject), and key normalisation
            // maps common LLM key drift (dimension_id/amount/...) onto the
            // canonical schema before a second typed parse.
            let mut value: serde_json::Value =
                serde_json::from_str(&block).map_err(|_| format!("schema/parse error: {e}"))?;
            normalize_value(&mut value);
            serde_json::from_value(value)
                .map_err(|e2| format!("schema/parse error: {e}; tolerant retry: {e2}"))
        }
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
            for child in map.values_mut() { normalize_value(child); }
        }
        serde_json::Value::Array(items) => { for item in items { normalize_value(item); } }
        _ => {}
    }
}

/// Deterministic repair prompt: original request (truncated), the exact
/// validation error, and the offending output (truncated).
pub fn repair_prompt(original: &str, error: &str, bad_output: &str) -> String {
    format!("REPAIR: your previous reply was not valid GraphDiff JSON.\nVALIDATION_ERROR: {}\n\nORIGINAL_REQUEST:\n{}\n\nINVALID_REPLY:\n{}\n\nReturn ONLY one corrected JSON object matching the schema in the original request. No prose, no markdown fences.", error, truncate(original, 9000), truncate(bad_output, 12000))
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

fn hardware_turn0_json(goal: &str) -> String {
    let dim = |id: &str, label: &str, opts: &[&str]| serde_json::json!({"id": id, "label": label, "options": opts});
    let cost = |d: &str, o: &str, lo: f64, hi: f64| serde_json::json!({"dimension": d, "option": o, "border_id": "unit_bom_usd", "lower": lo, "upper": hi});
    let hyp = |id: &str, prior: f64, plan: &str| serde_json::json!({"id": id, "prior": prior, "winning_plan": plan, "answer_model": {}});
    serde_json::json!({
        "title": "Outdoor Environmental Sensor Node",
        "vision_statement": goal,
        "non_goals_add": ["No cellular modem or recurring SIM fees in Rev 1", "No OTA updates in the pilot"],
        "dimensions_add": [
            dim("power_architecture", "Power Source & Rail Topology", &["li_socl2_hybrid_cap", "lipo_rechargeable", "lifepo4_solar_trickle", "coin_cell_wildcard"]),
            dim("compute_and_rf", "Compute / MCU & Connectivity", &["lora_sub_ghz_module", "ble_mesh", "wifi_radio", "lte_m_contrarian"]),
            dim("mechanical_and_thermal", "Enclosure, Ingress & Thermal Path", &["ip67_sealed_abs", "ip65_pc_vented"]),
            dim("schedule_and_fab", "Schedule & Fabrication Path", &["off_shelf_dev_carrier", "custom_2layer_carrier", "custom_4layer_pcb_contrarian"]),
            dim("firmware_strategy", "Firmware Duty Strategy", &["duty_cycled_hourly", "event_driven_burst", "always_on_streaming_contrarian"]),
        ],
        "incompatibilities_add": [
            {"dim_a": "power_architecture", "opt_a": "coin_cell_wildcard", "dim_b": "compute_and_rf", "opt_b": "lora_sub_ghz_module", "layer": "empirical", "reason": "Coin cell cannot source LoRa TX bursts"},
            {"dim_a": "power_architecture", "opt_a": "coin_cell_wildcard", "dim_b": "compute_and_rf", "opt_b": "wifi_radio", "layer": "logical", "reason": "Wi-Fi TX peak exceeds coin-cell rating"},
            {"dim_a": "compute_and_rf", "opt_a": "lte_m_contrarian", "dim_b": "power_architecture", "opt_b": "coin_cell_wildcard", "layer": "empirical", "reason": "LTE-M burst current far exceeds coin cell"},
        ],
        "option_costs_add": [
            cost("power_architecture", "li_socl2_hybrid_cap", 4.5, 6.0), cost("power_architecture", "lipo_rechargeable", 0.5, 0.8),
            cost("power_architecture", "lifepo4_solar_trickle", 3.0, 4.0), cost("power_architecture", "coin_cell_wildcard", 0.2, 0.3),
            cost("compute_and_rf", "lora_sub_ghz_module", 6.0, 8.0), cost("compute_and_rf", "ble_mesh", 2.0, 3.0),
            cost("compute_and_rf", "wifi_radio", 3.0, 4.0), cost("compute_and_rf", "lte_m_contrarian", 12.0, 16.0),
            cost("mechanical_and_thermal", "ip67_sealed_abs", 3.0, 4.0), cost("mechanical_and_thermal", "ip65_pc_vented", 1.5, 2.0),
            cost("schedule_and_fab", "off_shelf_dev_carrier", 12.0, 18.0), cost("schedule_and_fab", "custom_2layer_carrier", 8.0, 12.0),
            cost("schedule_and_fab", "custom_4layer_pcb_contrarian", 18.0, 24.0),
        ],
        "borders_add": [
            {"id": "unit_bom_usd", "label": "Target Unit BOM Cost", "ceiling": 30.0, "unit": "USD", "hard_limit": true, "stretch_ceiling": null},
            {"id": "avg_power_mw", "label": "Average System Power Budget", "ceiling": 80.0, "unit": "mW", "hard_limit": true, "stretch_ceiling": null},
            {"id": "mass_grams", "label": "Total Assembly Mass", "ceiling": 300.0, "unit": "g", "hard_limit": false, "stretch_ceiling": 450.0},
            {"id": "schedule_days", "label": "Prototype Bring-Up Horizon", "ceiling": 42.0, "unit": "days", "hard_limit": true, "stretch_ceiling": null},
        ],
        "modules_add": [
            {"id": "power_mod", "name": "Power Subsystem", "purpose": "Supply regulated rail for 2-year battery life.", "aggregate_summary": "Primary cell plus pulse buffering", "phase": "possibility_space", "decisions": [], "arguments": [], "resource_draws": {}},
            {"id": "rf_mod", "name": "RF & Compute", "purpose": "Sub-GHz telemetry across the orchard.", "aggregate_summary": "Radio plus MCU", "phase": "possibility_space", "decisions": [], "arguments": [], "resource_draws": {}},
        ],
        "scenarios_add": [
            {"id": "mock_cold_tx", "module_id": "power_mod", "stimulus": "Radio TX burst at -20C after 90 days idle", "context": "Outdoor winter deployment", "expected_outcome": "Rail stays above brownout threshold without reset", "is_veto_invariant": true},
        ],
        "hypotheses_replace": [
            hyp("h_lora_socl2", 2.0, "power_architecture=li_socl2_hybrid_cap|compute_and_rf=lora_sub_ghz_module|mechanical_and_thermal=ip67_sealed_abs|schedule_and_fab=off_shelf_dev_carrier|firmware_strategy=duty_cycled_hourly"),
            hyp("h_lora_solar", 1.0, "power_architecture=lifepo4_solar_trickle|compute_and_rf=lora_sub_ghz_module|mechanical_and_thermal=ip65_pc_vented|schedule_and_fab=custom_2layer_carrier|firmware_strategy=duty_cycled_hourly"),
            hyp("h_ble_gateway", 1.0, "power_architecture=li_socl2_hybrid_cap|compute_and_rf=ble_mesh|mechanical_and_thermal=ip67_sealed_abs|schedule_and_fab=off_shelf_dev_carrier|firmware_strategy=event_driven_burst"),
        ],
        "notes": ["mock Turn-0 enumeration (offline, deterministic)"]
    }).to_string()
}

fn generic_turn0_json(prompt: &str) -> String {
    let goal = goal_of(prompt);
    let seeds = parse_seed_dims(prompt);
    let seeds = if seeds.is_empty() { vec![("context_and_constraints".to_string(), "Context".to_string()), ("approach_alternatives".to_string(), "Approach".to_string()), ("resources_and_schedule".to_string(), "Resources".to_string()), ("risks_and_acceptance".to_string(), "Risks".to_string())] } else { seeds };
    let options = ["standard_approach", "lean_minimal_approach", "wildcard_contrarian_approach"];
    let dims: Vec<serde_json::Value> = seeds.iter().map(|(id, label)| serde_json::json!({"id": id, "label": label, "options": options})).collect();
    let borders: Vec<serde_json::Value> = parse_default_borders(prompt).iter().map(|(id, unit, hard)| serde_json::json!({"id": id, "label": id, "ceiling": provisional_ceiling(unit), "unit": unit, "hard_limit": hard, "stretch_ceiling": null})).collect();
    let patterns: [[usize; 3]; 3] = [[0, 0, 0], [1, 2, 1], [2, 1, 2]];
    let hyps: Vec<serde_json::Value> = (0..3).map(|c| {
        let plan: Vec<String> = seeds.iter().enumerate().map(|(i, (id, _))| format!("{}={}", id, options[patterns[c][i % 3] % options.len()])).collect();
        serde_json::json!({"id": format!("hypothesis_{}", c + 1), "prior": 1.0, "winning_plan": plan.join("|"), "answer_model": {}})
    }).collect();
    serde_json::json!({"vision_statement": goal, "dimensions_add": dims, "borders_add": borders, "hypotheses_replace": hyps, "notes": ["mock generic Turn-0 enumeration (offline, deterministic)"]}).to_string()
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
    let mut locked = serde_json::Map::new();
    for (dim, opts) in parse_prompt_dimensions(prompt) {
        for opt in &opts {
            if lower.contains(&opt.to_ascii_lowercase()) { locked.insert(dim.clone(), serde_json::Value::String(opt.clone())); }
        }
    }
    serde_json::json!({
        "locked_add": serde_json::Value::Object(locked),
        "probes": [{"id": "mock-boundary-probe", "kind": "boundary_scenario", "question": "What boundary case would change your answer?", "rationale": "Mock deterministic candidate probe (offline)", "option_a_label": "Must hold", "option_b_label": "Depends on context", "target_ids": [], "cognitive_cost": 1.2}],
        "notes": [format!("mock deterministic step diff (offline); answer recorded: {}", truncate(&answer, 160))]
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
    use prospector_core::elicitation::GraphDiff;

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
        let diff: GraphDiff = serde_json::from_str(&a).unwrap();
        assert_eq!(diff.dimensions_add.len(), 5);
        assert!(diff.dimensions_add[1].options.contains(&"lora_sub_ghz_module".to_string()));
        assert_eq!(diff.hypotheses_replace.as_ref().unwrap().len(), 3);
        let step_prompt = "TURN_T_SOLVER_GROUNDED_PROBE_SYNTHESIS\nUSER_ANSWER: I prefer lora_sub_ghz_module\nGRAPH_DIMENSIONS:\n- compute_and_rf (RF): options=[lora_sub_ghz_module, ble_mesh] locked=-\nGRAPH_BORDERS:\n";
        let diff2: GraphDiff = serde_json::from_str(&mock_complete(step_prompt)).unwrap();
        assert_eq!(diff2.locked_add.get("compute_and_rf").map(|s| s.as_str()), Some("lora_sub_ghz_module"));
        // complete_json happy path through the mock provider.
        let provider = LlmProvider { kind: LlmProviderKind::Mock, model: None };
        let parsed: GraphDiff = provider.complete_json(t0).unwrap();
        assert_eq!(parsed.dimensions_add.len(), 5);
        assert!(repair_prompt("p", "err", "bad").contains("VALIDATION_ERROR: err"));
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
    fn provider_parse_and_command_shapes() {
        assert_eq!(LlmProviderKind::parse("PI").unwrap(), LlmProviderKind::Pi);
        assert!(LlmProviderKind::parse("gpt").is_err());
        let pi = LlmProvider { kind: LlmProviderKind::Pi, model: Some("openrouter/meta/muse-ember-1.1:free".to_string()) };
        let (bin, args) = pi.command_for("hello").unwrap();
        assert_eq!(bin, "pi");
        assert!(args.contains(&"--no-session".to_string()) && args.contains(&"--no-tools".to_string()) && args.contains(&"--no-context-files".to_string()));
        assert!(!args.contains(&"hello".to_string()), "pi prompt travels over stdin, not argv");
        let claude = LlmProvider::new("claude", None).unwrap();
        assert_eq!(claude.command_for("hi").unwrap().1[0], "-p");
        let codex = LlmProvider::new("codex", None).unwrap();
        assert_eq!(codex.command_for("hi").unwrap().1[0], "exec");
    }
}
