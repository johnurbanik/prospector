//! Prospector secondary CLI (Phase 2 adds embedded studio HTTP/WS server,
//! MCP server, Subscription CLI bridge, and ephemeral tunnel sharing).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use prospector_core::compilers::{OutputFormat, compile_agent_bundle, compile_human_report, render_output_format};
use prospector_core::domains::{DomainPack, load_domain_packs, parse_domain_pack};
use prospector_core::elicitation::{
    ElicitationSessionState, GraphDiff, apply_turn, build_turn0_prompt, build_turn_prompt,
    init_session, refresh_session,
};
use prospector_core::morphology::{
    ChoiceRef, ConsistencyLayer, CrossConsistencyRule, MorphologicalDimension, MorphologicalField,
    OptionCost,
};
use prospector_core::solvers::stnu::{LinkKind, TemporalLink};
use prospector_core::workspace_solver::{WorkspaceSolver, render_diagnostics};
use prospector_core::epistemic::{CredalInterval, ExpandedChoice, ProbeResponse, RelativeOddsBand};
use prospector_core::models::{
    ArgumentNode, DecisionNode, DecisionStatus, DoorKind, Module, ProspectGraph, ResourceBorder,
    ScenarioTest, Seam, WorkspacePhase,
};

mod llm_bridge;

use llm_bridge::LlmProvider;

fn sample_hardware_graph() -> ProspectGraph {
    ProspectGraph {
        id: "hw-sensor-rev1".into(),
        title: "Environmental Sensor Node Rev 1".into(),
        domain_id: "hardware-design".into(),
        vision_statement: "2-year outdoor field sensor under $30 unit BOM.".into(),
        non_goals: vec!["No cellular modem in Rev 1".into()],
        phase: WorkspacePhase::PossibilitySpace,
        resource_borders: vec![ResourceBorder { provisional: false,
            id: "bom_usd".into(),
            label: "Unit BOM".into(),
            ceiling: 30.0,
            unit: "USD".into(),
            hard_limit: true,
            stretch_ceiling: None,
        }],
        modules: vec![
            Module {
                id: "power_mod".into(),
                name: "Power Subsystem".into(),
                purpose: "Supply regulated 3.3V rail.".into(),
                aggregate_summary: "3.3V @ 80mA peak, <= $8 BOM".into(),
                phase: WorkspacePhase::CommitmentSpace,
                decisions: vec![DecisionNode {
                    id: "d_cell".into(),
                    title: "Primary Battery Chemistry".into(),
                    door_kind: DoorKind::OneWay,
                    status: DecisionStatus::Locked,
                    candidates: vec!["Li-SOCl2 AA".into(), "LiPo 500mAh".into()],
                    selected: Some("Li-SOCl2 AA".into()),
                    rationale: "Operates reliably at -20C without heating.".into(),
                    volatility_rank: 2,
                    priority_rank: 1,
                    veto_condition: Some("Must operate down to -20C".into()),
                }],
                arguments: vec![ArgumentNode {
                    id: "a1".into(),
                    claim: "Li-SOCl2 achieves 24-month life at -20C.".into(),
                    grounds: vec!["Saft LS14500 datasheet".into()],
                    warrant: "Passivation dip buffered by hybrid capacitor.".into(),
                    rebutters: vec![],
                    undercutters: vec!["Verify capacitor leakage at +60C summer peak.".into()],
                    supports: vec![],
                }],
                resource_draws: BTreeMap::from([(
                    "bom_usd".into(),
                    CredalInterval::new(6.5, 9.0, "USD").unwrap(),
                )]),
            },
            Module {
                id: "rf_mod".into(),
                name: "RF & Compute".into(),
                purpose: "Sub-GHz LoRa telemetry.".into(),
                aggregate_summary: "SPI + 915MHz LoRa".into(),
                phase: WorkspacePhase::PossibilitySpace,
                decisions: vec![],
                arguments: vec![],
                resource_draws: BTreeMap::from([(
                    "bom_usd".into(),
                    CredalInterval::new(18.0, 24.0, "USD").unwrap(),
                )]),
            },
        ],
        seams: vec![Seam {
            id: "s_pwr_rf".into(),
            source_module_id: "power_mod".into(),
            target_module_id: "rf_mod".into(),
            interface_contract: "3.3V rail ripple <= 30mV during 120mA LoRa TX burst".into(),
            coupling_strength: "moderate".into(),
            unresolved_tension: None,
        }],
        morphology: None,
        morphology_commitments: Default::default(),
        temporal_links: vec![],
        scenarios: vec![ScenarioTest {
            id: "sc_cold_tx".into(),
            module_id: Some("power_mod".into()),
            stimulus: "LoRa TX burst at -20C after 90 days idle".into(),
            context: "Outdoor winter deployment".into(),
            expected_outcome: "Rail stays >= 2.8V without MCU brownout reset".into(),
            is_veto_invariant: true,
        }],
        probe_history: vec![ProbeResponse {
            probe_id: "p_cap".into(),
            target_node_ids: vec!["power_mod".into()],
            choice: ExpandedChoice::DeferToSpike,
            strength: RelativeOddsBand::Noticeable3x,
            depends_condition: None,
            spike_question: Some("Measure hybrid supercap leakage current at 60C.".into()),
            bucket_allocation: None,
            notes: String::new(),
        }],
    }
}

/// The hardware demo enriched with a morphological field, option costs, defeasible arguments,
/// a hidden firmware<->power cycle and an STNU schedule so `demo --check` exercises every kernel.
fn sample_check_graph() -> ProspectGraph {
    let mut g = sample_hardware_graph();
    let dim = |id: &str, opts: &[&str]| MorphologicalDimension {
        id: id.into(),
        label: id.into(),
        options: opts.iter().map(|s| s.to_string()).collect(),
    };
    g.morphology = Some(MorphologicalField {
        dimensions: vec![
            dim("cell", &["li_socl2_aa", "lipo_500mah", "cr2032"]),
            dim("radio", &["lora_915", "ble", "wifi"]),
            dim("enclosure", &["ip67_abs", "ip65_pc"]),
        ],
        incompatibilities: vec![
            CrossConsistencyRule {
                dim_a: "cell".into(),
                opt_a: "cr2032".into(),
                dim_b: "radio".into(),
                opt_b: "lora_915".into(),
                layer: ConsistencyLayer::Empirical,
                reason: "CR2032 internal resistance cannot source a 120mA LoRa TX burst".into(),
            },
            CrossConsistencyRule {
                dim_a: "cell".into(),
                opt_a: "cr2032".into(),
                dim_b: "radio".into(),
                opt_b: "wifi".into(),
                layer: ConsistencyLayer::Logical,
                reason: "Wi-Fi TX peak exceeds coin-cell rating".into(),
            },
            CrossConsistencyRule {
                dim_a: "enclosure".into(),
                opt_a: "ip65_pc".into(),
                dim_b: "radio".into(),
                opt_b: "ble".into(),
                layer: ConsistencyLayer::Normative,
                reason: "Marketing prefers the rugged SKU for BLE".into(),
            },
        ],
    });
    let cost = |d: &str, o: &str, lo: f64, hi: f64| OptionCost {
        dimension: d.into(),
        option: o.into(),
        border_id: "bom_usd".into(),
        lower: lo,
        upper: hi,
    };
    g.morphology_commitments.locked.insert("radio".into(), "lora_915".into());
    g.morphology_commitments.option_costs = vec![
        cost("cell", "li_socl2_aa", 1.5, 2.0),
        cost("cell", "lipo_500mah", 0.5, 0.8),
        cost("cell", "cr2032", 0.2, 0.3),
        cost("radio", "lora_915", 4.0, 4.5),
        cost("radio", "ble", 1.5, 1.8),
        cost("radio", "wifi", 2.0, 2.4),
        cost("enclosure", "ip67_abs", 1.0, 1.2),
        cost("enclosure", "ip65_pc", 0.5, 0.6),
    ];

    let power = &mut g.modules[0];
    power.arguments[0].undercutters = vec!["u_leak".into()];
    power.arguments[0].supports = vec![ChoiceRef {
        dimension: "cell".into(),
        option: "li_socl2_aa".into(),
    }];
    power.arguments.push(ArgumentNode {
        id: "u_leak".into(),
        claim: "Hybrid capacitor leakage at +60C may drain the cell early.".into(),
        grounds: vec![],
        warrant: String::new(),
        rebutters: vec![],
        undercutters: vec!["m_leak".into()],
        supports: vec![],
    });
    power.arguments.push(ArgumentNode {
        id: "m_leak".into(),
        claim: "Bench test: 2uA leakage at +60C over 72h.".into(),
        grounds: vec!["Lab notebook p.14".into()],
        warrant: String::new(),
        rebutters: vec![],
        undercutters: vec![],
        supports: vec![],
    });
    power.arguments.push(ArgumentNode {
        id: "a_lipo_charge_ban".into(),
        claim: "LiPo charging is prohibited below 0C.".into(),
        grounds: vec!["Cell datasheet charge window".into()],
        warrant: String::new(),
        rebutters: vec![],
        undercutters: vec![],
        supports: vec![],
    });
    power.arguments.push(ArgumentNode {
        id: "a_lipo".into(),
        claim: "LiPo survives -20C winters.".into(),
        grounds: vec![],
        warrant: "Self-heating during TX keeps the pack warm.".into(),
        rebutters: vec![],
        undercutters: vec!["a_lipo_charge_ban".into()],
        supports: vec![ChoiceRef {
            dimension: "cell".into(),
            option: "lipo_500mah".into(),
        }],
    });

    g.modules.push(Module {
        id: "fw_mod".into(),
        name: "Firmware".into(),
        purpose: "Duty-cycled sensing and power gating.".into(),
        aggregate_summary: "Sleep current <= 5uA".into(),
        phase: WorkspacePhase::PossibilitySpace,
        decisions: vec![],
        arguments: vec![],
        resource_draws: BTreeMap::new(),
    });
    let seam = |id: &str, a: &str, b: &str, strength: &str, contract: &str| Seam {
        id: id.into(),
        source_module_id: a.into(),
        target_module_id: b.into(),
        interface_contract: contract.into(),
        coupling_strength: strength.into(),
        unresolved_tension: None,
    };
    g.seams.push(seam("s_rf_fw", "rf_mod", "fw_mod", "strong", "SPI radio driver + TX timing"));
    g.seams.push(seam("s_fw_pwr", "fw_mod", "power_mod", "weak", "Power-gating GPIO sequence"));

    let link = |id: &str, a: &str, b: &str, lo: f64, hi: f64, kind: LinkKind| TemporalLink {
        id: id.into(),
        source_event: a.into(),
        target_event: b.into(),
        lower: lo,
        upper: hi,
        kind,
    };
    g.temporal_links = vec![
        link("pcb_fab", "order_pcb", "pcb_arrives", 10.0, 24.0, LinkKind::Contingent),
        link("prep_jig", "order_pcb", "lock_jig", 5.0, 30.0, LinkKind::Requirement),
        link("jig_window", "lock_jig", "pcb_arrives", -6.0, 8.0, LinkKind::Requirement),
        link("bringup", "pcb_arrives", "bringup_done", 1.0, 3.0, LinkKind::Requirement),
        link("field_test", "bringup_done", "field_test_done", 2.0, 5.0, LinkKind::Contingent),
        link("deadline", "order_pcb", "field_test_done", 0.0, 40.0, LinkKind::Requirement),
    ];
    g
}

fn print_usage() {
    println!(
        "prospector 0.2.0 — Small, portable neuro-symbolic sensemaking & spec compiler\n\n\
         USAGE:\n\
           prospector domains [dir]                   List starter domain packs\n\
           prospector demo [--target human|agent]     Compile built-in hardware demo graph\n\
           prospector demo --check [--json]           Run all solver kernels on the built-in demo\n\
           prospector compile <file.json> [--target human|agent] [--format <...>]\n\
           prospector check <file.json> [--json]      Unified feasibility / conflict / DSM / STNU check\n\
           prospector session init --domain <id> --goal <text> --provider <pi|claude|codex|mock|openai-compat> [--model <m>] [--base-url <url>] [--api-key <k>] [--bundle <n>] --out <state.json>\n\
           prospector session step --state <state.json> --answer <text> --provider <...> [--model <m>] [--base-url <url>] [--bundle <n>]\n\
           prospector session finalize --state <state.json> --target <human|agent|both> [--format <auto|recipe|shortlist|gdd|slides|spec|decision|agent-bundle|custom:...>] [--polish --provider <...>]\n"
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    match args[0].as_str() {
        "domains" => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("domains"));
            match load_domain_packs(&dir) {
                Ok(packs) => {
                    println!("Loaded {} Prospector Domain Packs:", packs.len());
                    for pack in packs.values() {
                        let priv_tag = if pack.local_only_default {
                            " [local-only vault default]"
                        } else {
                            ""
                        };
                        println!("  - {}: {}{priv_tag}\n      {}", pack.id, pack.name, pack.summary);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "demo" if args.iter().any(|a| a == "--check") => {
            emit_check(&sample_check_graph(), args.iter().any(|a| a == "--json"))
        }
        "check" => {
            // --json may appear before or after the path.
            let Some(path) = args.iter().skip(1).find(|p| !p.starts_with("--")) else {
                eprintln!("error: missing path to .prospect.json workspace");
                return ExitCode::FAILURE;
            };
            match fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<ProspectGraph>(&s).map_err(|e| e.to_string()))
            {
                Ok(graph) => emit_check(&graph, args.iter().any(|a| a == "--json")),
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "demo" => {
            let target = args
                .windows(2)
                .find(|w| w[0] == "--target")
                .map(|w| w[1].as_str())
                .unwrap_or("human");
            let graph = sample_hardware_graph();
            emit_compiled(&graph, target, flag_value(&args, "--format"))
        }
        "compile" => {
            let Some(path) = args.get(1) else {
                eprintln!("error: missing path to .prospect.json workspace");
                return ExitCode::FAILURE;
            };
            let target = args
                .windows(2)
                .find(|w| w[0] == "--target")
                .map(|w| w[1].as_str())
                .unwrap_or("human");
            match fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<ProspectGraph>(&s).map_err(|e| e.to_string()))
            {
                Ok(graph) => emit_compiled(&graph, target, flag_value(&args, "--format")),
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "session" => session_command(&args[1..]),
        other => {
            eprintln!("error: unknown command '{other}'");
            print_usage();
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------------
// Phase 2.1 headless elicitation session CLI
// ---------------------------------------------------------------------------

fn flag_value(args: &[String], name: &str) -> Option<String> {
    // A following `--flag` token means the value is missing (e.g.
    // `--goal --provider`): fail cleanly instead of swallowing the flag.
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
        .filter(|v| !v.starts_with("--"))
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("error: {msg}");
    ExitCode::FAILURE
}

fn canonical_domain(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "hardware_sensor" | "hardware" | "hardware-design" => "hardware-design".to_string(),
        "research_study" | "research" => "research".to_string(),
        "exec_deck" | "presentation-decks" | "presentation" => "presentation-decks".to_string(),
        "personal_career" | "personal-introspection" | "personal" => "personal-introspection".to_string(),
        other => other.to_string(),
    }
}

fn find_domains_dir(explicit: Option<String>) -> Option<PathBuf> {
    if let Some(d) = explicit { return Some(PathBuf::from(d)); }
    if let Ok(d) = env::var("PROSPECTOR_DOMAINS_DIR") && !d.is_empty() { return Some(PathBuf::from(d)); }
    let cwd = env::current_dir().ok()?;
    for anc in cwd.ancestors() {
        let candidate = anc.join("domains");
        if candidate.join("hardware-design.toml").exists() { return Some(candidate); }
    }
    None
}

fn embedded_domain_pack(canonical_id: &str) -> Option<String> {
    // Embedded at compile time so the single binary works from any cwd.
    let raw = match canonical_id {
        "hardware-design" => include_str!("../../../domains/hardware-design.toml"),
        "research" => include_str!("../../../domains/research.toml"),
        "presentation-decks" => include_str!("../../../domains/presentation-decks.toml"),
        "personal-introspection" => include_str!("../../../domains/personal-introspection.toml"),
        _ => return None,
    };
    Some(raw.to_string())
}

fn resolve_domain_pack(raw_id: &str, domains_dir_flag: Option<String>) -> Result<Option<DomainPack>, String> {
    let canonical = canonical_domain(raw_id);
    if canonical == "general" { return Ok(None); }
    if let Some(dir) = find_domains_dir(domains_dir_flag)
        && let Ok(packs) = load_domain_packs(&dir)
        && let Some(pack) = packs.get(&canonical)
    {
        return Ok(Some(pack.clone()));
    }
    if let Some(raw) = embedded_domain_pack(&canonical) {
        return parse_domain_pack(&raw).map(Some);
    }
    Err(format!("unknown domain '{raw_id}' (known: hardware-design, research, presentation-decks, personal-introspection, general; or pass --domains-dir)"))
}

fn load_state(path: &str) -> Result<ElicitationSessionState, String> {
    let content = fs::read_to_string(path).map_err(|e| format!("reading state '{path}': {e}"))?;
    serde_json::from_str::<ElicitationSessionState>(&content).map_err(|e| format!("parsing state '{path}': {e}"))
}

fn save_state(path: &str, state: &ElicitationSessionState) -> Result<(), String> {
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    fs::write(path, format!("{json}\n")).map_err(|e| format!("writing state '{path}': {e}"))
}

/// Build an LLM provider from CLI flags, falling back to session-stored
/// provider/model/base_url (session step/finalize inherit init settings).
fn make_provider(args: &[String], fallback_provider: Option<String>, fallback_model: Option<String>, fallback_base_url: Option<String>) -> Result<LlmProvider, String> {
    let provider_raw = flag_value(args, "--provider").or(fallback_provider).unwrap_or_else(|| "pi".to_string());
    let model = flag_value(args, "--model").or(fallback_model);
    let base_url = flag_value(args, "--base-url").or(fallback_base_url);
    let api_key = flag_value(args, "--api-key");
    if base_url.is_none() && api_key.is_none() {
        LlmProvider::new(&provider_raw, model)
    } else {
        LlmProvider::new_with(&provider_raw, model, base_url, api_key)
    }
}

/// Parse `--bundle <n>` (orthogonal probes per turn, default 3, clamped 1..=5).
fn parse_bundle_size(args: &[String]) -> Result<Option<usize>, String> {
    match flag_value(args, "--bundle") {
        None => Ok(None),
        Some(raw) => {
            let n: usize = raw.parse().map_err(|_| format!("invalid --bundle '{raw}' (expected 1-5)"))?;
            if !(1..=5).contains(&n) { return Err(format!("invalid --bundle {n} (expected 1-5)")); }
            Ok(Some(n))
        }
    }
}

fn emit_selection(state: &ElicitationSessionState, turn: usize, state_path: &str) -> ExitCode {
    let issues: Vec<String> = state.diagnostics.as_ref().map(|d| d.issues.clone()).unwrap_or_default();
    let payload = serde_json::json!({
        "status": if state.stopped { "stop" } else { "probe" },
        "turn": turn,
        "probe": state.pending_probe,
        "probe_bundle": state.pending_probe_bundle,
        "bundle_size": state.probe_bundle_size,
        "stop_reason": state.stop_reason,
        "divergence": state.divergence,
        "diagnostics_issues": issues,
        "feasible": state.diagnostics.as_ref().map(|d| d.feasible),
        "state": state_path,
    });
    match serde_json::to_string_pretty(&payload) {
        Ok(s) => { println!("{s}"); ExitCode::SUCCESS }
        Err(e) => fail(e),
    }
}

fn session_command(rest: &[String]) -> ExitCode {
    match rest.first().map(|s| s.as_str()) {
        Some("init") => session_init(rest),
        Some("step") => session_step(rest),
        Some("finalize") => session_finalize(rest),
        _ => {
            eprintln!("error: expected 'session init|step|finalize'");
            print_usage();
            ExitCode::FAILURE
        }
    }
}

fn session_init(args: &[String]) -> ExitCode {
    let domain_raw = flag_value(args, "--domain").unwrap_or_else(|| "general".to_string());
    let Some(goal) = flag_value(args, "--goal") else { return fail("missing --goal <text>"); };
    let out = flag_value(args, "--out").unwrap_or_else(|| "prospector-session.json".to_string());
    let bundle_size = match parse_bundle_size(args) { Ok(b) => b, Err(e) => return fail(e) };
    let pack = match resolve_domain_pack(&domain_raw, flag_value(args, "--domains-dir")) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let canonical = pack.as_ref().map_or_else(|| canonical_domain(&domain_raw), |p| p.id.clone());
    let provider = match make_provider(args, None, None, None) { Ok(p) => p, Err(e) => return fail(e) };
    let model = provider.model.clone();
    let prompt = build_turn0_prompt(&goal, &canonical, pack.as_ref());
    let diff: GraphDiff = match provider.complete_json(&prompt) { Ok(d) => d, Err(e) => return fail(e) };
    let mut state = match init_session(goal, pack, diff) { Ok(s) => s, Err(e) => return fail(e) };
    state.provider = provider.kind_name().to_string();
    state.model = model;
    state.base_url = provider.base_url();
    if let Some(n) = bundle_size {
        state.probe_bundle_size = n;
        // Re-select the first turn bundle at the requested size.
        let selection = refresh_session(&mut state);
        if let Some(last) = state.turn_history.last_mut() {
            last.recommended_probe_id = selection.probe.as_ref().map(|p| p.id.clone());
        }
    }
    if let Err(e) = save_state(&out, &state) { return fail(e); }
    emit_selection(&state, 0, &out)
}

fn session_step(args: &[String]) -> ExitCode {
    let Some(state_path) = flag_value(args, "--state") else { return fail("missing --state <state.json>"); };
    let Some(answer) = flag_value(args, "--answer") else { return fail("missing --answer <text>"); };
    let mut state = match load_state(&state_path) { Ok(s) => s, Err(e) => return fail(e) };
    // Already stopped: step is a no-op (no LLM call, no appended turns).
    if state.stopped {
        let out_path = flag_value(args, "--out").unwrap_or_else(|| state_path.clone());
        if out_path != state_path && let Err(e) = save_state(&out_path, &state) { return fail(e); }
        let turn = state.turn_history.last().map(|t| t.turn).unwrap_or(0);
        return emit_selection(&state, turn, &out_path);
    }
    let fallback_provider = if state.provider.is_empty() { None } else { Some(state.provider.clone()) };
    let provider = match make_provider(args, fallback_provider, state.model.clone(), state.base_url.clone()) { Ok(p) => p, Err(e) => return fail(e) };
    let model = provider.model.clone();
    match parse_bundle_size(args) { Ok(Some(n)) => state.probe_bundle_size = n, Ok(None) => {}, Err(e) => return fail(e) }
    let prompt = build_turn_prompt(&state, &answer);
    let diff: GraphDiff = match provider.complete_json(&prompt) { Ok(d) => d, Err(e) => return fail(e) };
    let _selection = apply_turn(&mut state, &answer, diff);
    state.provider = provider.kind_name().to_string();
    state.model = model;
    state.base_url = provider.base_url().or_else(|| state.base_url.clone());
    let out_path = flag_value(args, "--out").unwrap_or_else(|| state_path.clone());
    if let Err(e) = save_state(&out_path, &state) { return fail(e); }
    let turn = state.turn_history.last().map(|t| t.turn).unwrap_or(0);
    emit_selection(&state, turn, &out_path)
}

/// Optional LLM-assisted polish for human-facing finalize output. Only
/// runs when `--polish` or an explicit `--provider`/`--base-url` is given
/// on finalize and the provider is live (never mock); any failure falls
/// back to the deterministic report with a stderr warning.
fn maybe_polish(args: &[String], state: &ElicitationSessionState, report: String) -> String {
    let requested = args.iter().any(|a| a == "--polish")
        || flag_value(args, "--provider").is_some()
        || flag_value(args, "--base-url").is_some();
    if !requested { return report; }
    let fallback_provider = if state.provider.is_empty() { None } else { Some(state.provider.clone()) };
    let provider = match make_provider(args, fallback_provider, state.model.clone(), state.base_url.clone()) {
        Ok(p) => p,
        Err(e) => { eprintln!("warning: finalize polish skipped ({e}); using deterministic report"); return report; }
    };
    if provider.kind_name() == "mock" { return report; }
    let prompt = format!("Polish the following Prospector report into a crisp, well-structured document. Preserve EVERY fact, name, number, locked decision, ruled-out option, gate and spike exactly; reorganise and tighten prose only. Return ONLY the polished markdown, no preamble.\n\n{report}");
    match provider.complete(&prompt) {
        Ok(polished) if !polished.trim().is_empty() => format!("{}\n", polished.trim()),
        Ok(_) => report,
        Err(e) => { eprintln!("warning: finalize polish failed ({e}); using deterministic report"); report }
    }
}

fn session_finalize(args: &[String]) -> ExitCode {
    let Some(state_path) = flag_value(args, "--state") else { return fail("missing --state <state.json>"); };
    let target = flag_value(args, "--target").unwrap_or_else(|| "human".to_string());
    let state = match load_state(&state_path) { Ok(s) => s, Err(e) => return fail(e) };
    let graph = &state.graph;
    // `--format` (Phase 2.1b): flexible open output formats take precedence
    // over --target; agent-bundle prints the JSON bundle; auto resolves via
    // compilers::detect_output_format (recipe/gdd/slides/spec/decision).
    if let Some(format_raw) = flag_value(args, "--format") {
        let format = match OutputFormat::parse(&format_raw) { Ok(f) => f, Err(e) => return fail(e) };
        match format {
            OutputFormat::AgentBundle => match serde_json::to_string_pretty(&compile_agent_bundle(graph)) {
                Ok(s) => { println!("{s}"); return ExitCode::SUCCESS; }
                Err(e) => return fail(e),
            },
            other => {
                print!("{}", maybe_polish(args, &state, render_output_format(graph, &other)));
                return ExitCode::SUCCESS;
            }
        }
    }
    match target.as_str() {
        "human" => { print!("{}", maybe_polish(args, &state, compile_human_report(graph))); ExitCode::SUCCESS }
        "agent" => match serde_json::to_string_pretty(&compile_agent_bundle(graph)) {
            Ok(s) => { println!("{s}"); ExitCode::SUCCESS }
            Err(e) => fail(e),
        },
        "both" => {
            let payload = serde_json::json!({"human_report": compile_human_report(graph), "agent_bundle": compile_agent_bundle(graph)});
            match serde_json::to_string_pretty(&payload) {
                Ok(s) => { println!("{s}"); ExitCode::SUCCESS }
                Err(e) => fail(e),
            }
        }
        other => fail(format!("unknown target '{other}' (expected human|agent|both)")),
    }
}

fn emit_check(graph: &ProspectGraph, json: bool) -> ExitCode {
    let started = std::time::Instant::now();
    let diagnostics = WorkspaceSolver::new().analyze(graph);
    let elapsed = started.elapsed();
    if json {
        match serde_json::to_string_pretty(&diagnostics) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!("{}", render_diagnostics(&diagnostics));
        println!("\n(analyzed in {:.2} ms)", elapsed.as_secs_f64() * 1e3);
    }
    ExitCode::SUCCESS
}

fn emit_compiled(graph: &ProspectGraph, target: &str, format_raw: Option<String>) -> ExitCode {
    if let Some(raw) = format_raw {
        match OutputFormat::parse(&raw) {
            Ok(OutputFormat::AgentBundle) => {
                return match serde_json::to_string_pretty(&compile_agent_bundle(graph)) {
                    Ok(json) => { println!("{json}"); ExitCode::SUCCESS }
                    Err(e) => fail(e),
                };
            }
            Ok(other) => { print!("{}", render_output_format(graph, &other)); return ExitCode::SUCCESS; }
            Err(e) => return fail(e),
        }
    }
    match target {
        "human" => {
            print!("{}", compile_human_report(graph));
            ExitCode::SUCCESS
        }
        "agent" => {
            let bundle = compile_agent_bundle(graph);
            match serde_json::to_string_pretty(&bundle) {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("error: unknown target '{other}' (expected 'human' or 'agent')");
            ExitCode::FAILURE
        }
    }
}
