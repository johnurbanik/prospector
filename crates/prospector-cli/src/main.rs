//! Prospector secondary CLI (Phase 2 adds embedded studio HTTP/WS server,
//! MCP server, Subscription CLI bridge, and ephemeral tunnel sharing).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use prospector_core::brain::{BrainStore, MemoryEntry, MemoryKind, MemoryPatch, MemoryProvenance, BorderHint, default_brain_dir};
use prospector_core::compilers::{OutputFormat, compile_agent_bundle, compile_human_report, render_output_format};
use prospector_core::domains::{DomainPack, load_domain_packs, parse_domain_pack};
use prospector_core::elicitation::{
    ElicitationSessionState, GraphDiff, SessionTurn, apply_turn, build_final_turn_prompt, build_solver_brief, build_turn0_prompt_with_priors, build_turn_prompt,
    combine_ideas, init_session, refresh_session, seed_session_graph,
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

mod brain_miner;
mod container_runner;
mod experiments;
mod decision_provider;
mod decision_norm;
mod decision_store;
mod decision_service;
mod decision_skill;
mod llm_bridge;
mod mcp;
mod platform;
mod server;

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
                )]), parent_ideas: vec![], 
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
                )]), parent_ideas: vec![], 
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
            strength: Some(RelativeOddsBand::Noticeable3x),
            depends_condition: None,
            spike_question: Some("Measure hybrid supercap leakage current at 60C.".into()),
            bucket_allocation: None,
            notes: String::new(),
        }], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), 
     board_messages: vec![], }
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
        resource_draws: BTreeMap::new(), parent_ideas: vec![], 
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
           prospector studio [--port N] [--open]       Start Studio, optionally launch a browser\n\
           prospector doctor [--json]                 Check local setup and provider availability\n\
           prospector --version                       Show the installed version\n\
           prospector decide <brief> [--workspace ID] Ask or revise in ordinary language\n\
           prospector decision <action> --json -      Shared chat, evidence and revision API\n\
           prospector skill [install HOST PROJECT]     Print or install the chat skill\n\
           prospector domains [dir]                   List starter domain packs\n\
           prospector demo [--target human|agent|subagents]     Compile built-in hardware demo graph\n\
           prospector demo --check [--json]           Run all solver kernels on the built-in demo\n\
           prospector compile <file.json> [--target human|agent|subagents] [--format <...>]\n\
           prospector check <file.json> [--json]      Unified feasibility / conflict / DSM / STNU check\n\
           prospector session init --domain <id> --goal <text> --provider <pi|claude|codex|mock|openai-compat> [--model <m>] [--base-url <url>] [--api-key <k>] [--bundle <n>] [--tool-calling] [--thinking <off|minimal|low|medium|high|xhigh|max>] --out <state.json>\n\
           prospector session step --state <state.json> --answer <text|--answer -  (stdin, avoids shell $ expansion)> --provider <...> [--model <m>] [--base-url <url>] [--bundle <n>] [--tool-calling] [--thinking <level>] [--final-turn|--no-questions]\n\
           prospector session finalize --state <state.json> --target <human|agent|subagents|both> [--format <auto|recipe|shortlist|gdd|slides|spec|decision|decision-note|outline|checklist|agent-bundle|subagent-briefs|custom:...>] [--polish --provider <...>] [--brain-dir <path> --brain-scope <scope>] (on session init)\n\
           prospector brain list [--dir <path>] [--scope <scope>] [--json]\n\
           prospector brain resolve --scope <scope> [--dir <path>] [--json]\n\
           prospector brain add --scope <scope> --kind <soft_prior|hard_veto|capability|default_border|calibration_prior|interaction_style> --text <text> [--dir <path>]\n\
           prospector brain edit --id <id> [--text <...>] [--kind <...>] [--active <true|false>] [--dir <path>]\n\
           prospector brain move --id <id> --to <scope> [--dir <path>]\n\
           prospector brain forget --id <id> [--dir <path>]\n\
           prospector brain mine --sources <claude,pi,codex> [--transcript-dir <dir>] [--provider <mock|pi|claude|codex|openai-compat>] [--dry-run] [--dir <path>]\n\
           prospector brain inbox [--dir <path>] [--json]\n\
           prospector brain approve --id <id> [--scope <override>] [--dir <path>]\n\
           prospector brain reject --id <id> [--dir <path>]\n\
           prospector mcp                             Native stdio MCP server (JSON-RPC 2.0 over stdin/stdout)\n\
           prospector serve [file.json] [--port 7432] [--host 127.0.0.1] [--provider <pi|claude|codex|mock|openai-compat> [--model <m>] [--base-url <url>]] [--domain <id>] [--format <fmt>] [--out <state.json>] [--empty]  Local Visual Studio HTTP server (port 0 = ephemeral; no file = demo placeholder, --empty = blank board)\n\
           prospector share [file.json] --mode <canvas|grill-us|soka> [--tunnel <none|cloudflared|ngrok|zrok>] [--port 7432]  Scoped capability-token link via ephemeral tunnel\n"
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
            let packs = if args.get(1).is_none() && !dir.exists() {
                Ok(builtin_domain_packs())
            } else {
                load_domain_packs(&dir).map(|packs| packs.into_values().collect())
            };
            match packs {
                Ok(packs) => {
                    println!("Loaded {} Prospector Domain Packs:", packs.len());
                    for pack in packs {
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
        "decide" => decision_service::chat::command(&args[1..]),
        "decision" => decision_service::command(&args[1..]),
        "skill" => decision_skill::command(&args[1..]),
        "doctor" => platform::doctor(&args[1..]),
        "--version" | "-V" if args.len() == 1 => {
            println!("prospector {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        "studio" => server::studio_command(&args[1..]),
        "session" => session_command(&args[1..]),
        "brain" => brain_command(&args[1..]),
        "mcp" => mcp::run_mcp(),
        "serve" => server::serve_command(&args[1..], false),
        "share" => server::serve_command(&args[1..], true),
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

pub(crate) fn canonical_domain(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "hardware_sensor" | "hardware" | "hardware-design" => "hardware-design".to_string(),
        "research_study" | "research" => "research".to_string(),
        "exec_deck" | "presentation-decks" | "presentation" => "presentation-decks".to_string(),
        "personal_career" | "personal-introspection" | "personal" => "personal-introspection".to_string(),
        "travel" | "vacation" | "itinerary" | "trip" | "travel-planning" => "travel-planning".to_string(),
        "game" | "games" | "gdd" | "mechanics" | "game-design" | "game-mechanics" => "game-mechanics".to_string(),
        "habit" | "habits" | "coaching" | "behavior" | "habit-coaching" => "habit-coaching".to_string(),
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
        "travel-planning" => include_str!("../../../domains/travel-planning.toml"),
        "game-mechanics" => include_str!("../../../domains/game-mechanics.toml"),
        "habit-coaching" => include_str!("../../../domains/habit-coaching.toml"),
        _ => return None,
    };
    Some(raw.to_string())
}

pub(crate) fn resolve_domain_pack(raw_id: &str, domains_dir_flag: Option<String>) -> Result<Option<DomainPack>, String> {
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
    Err(format!("unknown domain '{raw_id}' (known: hardware-design, research, presentation-decks, personal-introspection, travel-planning, game-mechanics, habit-coaching, general; or pass --domains-dir)"))
}

/// All starter domain packs for MCP `prospect_domains` / `GET /api/domains`:
/// the on-disk `domains/` dir when discoverable from cwd, else the seven
/// packs embedded in the binary (so a copied binary works from any cwd).
pub(crate) fn builtin_domain_packs() -> Vec<DomainPack> {
    if let Some(dir) = find_domains_dir(None)
        && let Ok(packs) = load_domain_packs(&dir)
        && !packs.is_empty()
    {
        return packs.into_values().collect();
    }
    [
        "hardware-design",
        "research",
        "presentation-decks",
        "personal-introspection",
        "travel-planning",
        "game-mechanics",
        "habit-coaching",
    ]
    .iter()
    .filter_map(|id| embedded_domain_pack(id).and_then(|raw| parse_domain_pack(&raw).ok()))
    .collect()
}

fn read_classic_state(path: &str) -> Result<ElicitationSessionState, String> {
    let content = fs::read_to_string(path).map_err(|e| format!("reading state '{path}': {e}"))?;
    let state: ElicitationSessionState = serde_json::from_str(&content).map_err(|e| format!("parsing state '{path}': {e}"))?;
    if !state.decisions.is_empty() {
        return Err("Open managed workspaces via decision get with the workspace ID.".into());
    }
    Ok(state)
}

fn load_state(path: &str) -> Result<ElicitationSessionState, String> {
    let _lock = server::StateFileLock::acquire(std::path::Path::new(path))?;
    read_classic_state(path)
}

fn save_state(path: &str, state: &ElicitationSessionState, expected: Option<u64>) -> Result<(), String> {
    let dest = std::path::Path::new(path);
    let _lock = server::StateFileLock::acquire(dest)?;
    if let Some(revision) = expected {
        let disk = read_classic_state(path)?;
        if disk.revision != revision {
            return Err(format!("Stale session. Reload revision {} and retry.", disk.revision));
        }
    }
    server::write_session_file(dest, state)
}

/// PR #15: `--answer -` reads the answer from stdin (avoids shell
/// variable expansion eating `$18,000`-style amounts, e.g. PowerShell).
fn resolve_answer_arg(raw: String) -> Result<String, String> {
    if raw == "-" {
        use std::io::Read as _;
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|e| format!("reading --answer - from stdin: {e}"))?;
        Ok(buf.trim_end_matches(['\r', '\n']).to_string())
    } else {
        Ok(raw)
    }
}

/// Build an LLM provider from CLI flags, falling back to session-stored
/// provider/model/base_url (session step/finalize inherit init settings).
fn make_provider(args: &[String], fallback_provider: Option<String>, fallback_model: Option<String>, fallback_base_url: Option<String>) -> Result<LlmProvider, String> {
    make_provider_tool(args, fallback_provider, fallback_model, fallback_base_url, false, false, None)
}

fn make_provider_tool(args: &[String], fallback_provider: Option<String>, fallback_model: Option<String>, fallback_base_url: Option<String>, fallback_tool_calling: bool, fallback_pointwise: bool, fallback_thinking: Option<String>) -> Result<LlmProvider, String> {
    let provider_raw = flag_value(args, "--provider").or(fallback_provider).unwrap_or_else(|| "pi".to_string());
    let model = flag_value(args, "--model").or(fallback_model);
    let base_url = flag_value(args, "--base-url").or(fallback_base_url);
    let api_key = flag_value(args, "--api-key");
    let provider = if base_url.is_none() && api_key.is_none() {
        LlmProvider::new(&provider_raw, model)?
    } else {
        LlmProvider::new_with(&provider_raw, model, base_url, api_key)?
    };
    let tool_calling = provider.tool_calling || fallback_tool_calling || args.iter().any(|a| a == "--tool-calling");
    // --no-pointwise explicitly overrides auto-detection, env, and state.
    let pointwise = if args.iter().any(|a| a == "--no-pointwise") { false } else { provider.pointwise || fallback_pointwise || args.iter().any(|a| a == "--pointwise") };
    // Iteration 6 adaptive thinking: --thinking flag > env (baked into
    // the provider) > persisted session state > per-phase defaults.
    let thinking = flag_value(args, "--thinking").or_else(|| provider.thinking.clone()).or(fallback_thinking);
    let no_questions = args.iter().any(|a| a == "--final-turn" || a == "--no-questions");
    Ok(provider.with_tool_calling(tool_calling).with_pointwise(pointwise).with_thinking(thinking).with_no_questions(no_questions))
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

/// Provider/model/base-url request shared by the CLI and the host
/// HTTP session endpoints (`POST /api/session/*`). `None` fields fall
/// back to session-stored values, then server defaults, then the
/// CLI-bridge defaults (`pi`) — exactly like `session step` inheritance.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProviderRequest {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn make_provider_from_request(
    req: &ProviderRequest,
    fallback_provider: Option<String>,
    fallback_model: Option<String>,
    fallback_base_url: Option<String>,
    fallback_tool_calling: bool,
    fallback_pointwise: bool,
    fallback_thinking: Option<String>,
    final_turn: bool,
) -> Result<LlmProvider, String> {
    let mut args: Vec<String> = Vec::new();
    let mut push = |flag: &str, value: &Option<String>| {
        if let Some(v) = value.as_ref().filter(|v| !v.trim().is_empty()) {
            args.push(flag.to_string());
            args.push(v.clone());
        }
    };
    push("--provider", &req.provider);
    push("--model", &req.model);
    push("--base-url", &req.base_url);
    push("--api-key", &req.api_key);
    if final_turn {
        args.push("--final-turn".to_string());
    }
    make_provider_tool(&args, fallback_provider, fallback_model, fallback_base_url, fallback_tool_calling, fallback_pointwise, fallback_thinking)
}

/// Stamp provider identity onto session state (init + step share this
/// so the persisted state never drifts between CLI and HTTP hosts).
pub(crate) fn stamp_provider(state: &mut ElicitationSessionState, provider: &LlmProvider) {
    state.provider = provider.kind_name().to_string();
    state.model = provider.model.clone();
    state.base_url = provider.base_url().or_else(|| state.base_url.clone());
    state.tool_calling = provider.tool_calling;
    state.pointwise = provider.pointwise;
    state.thinking = provider.thinking.clone();
}

/// Turn-0 core shared by CLI `session init` and the HTTP host
/// `POST /api/session/start`: resolve pack, build the Turn-0 prompt,
/// complete the LLM diff, `init_session`, seed Brain priors when
/// requested, honour `--bundle`, and stamp provider identity.
/// The LLM call happens inside this function — HTTP callers invoke it
/// BEFORE taking the workspace mutation lock.
pub(crate) fn run_session_init_core(
    goal: &str,
    domain_raw: &str,
    provider: &LlmProvider,
    domains_dir: Option<String>,
    bundle_size: Option<usize>,
    brain: Option<(Vec<MemoryEntry>, Option<String>)>,
) -> Result<ElicitationSessionState, String> {
    let pack = resolve_domain_pack(domain_raw, domains_dir)?;
    let canonical = pack.as_ref().map_or_else(|| canonical_domain(domain_raw), |p| p.id.clone());
    let brain_entries: &[MemoryEntry] = brain.as_ref().map_or(&[], |(entries, _)| entries.as_slice());
    let prompt = build_turn0_prompt_with_priors(goal, &canonical, pack.as_ref(), brain_entries);
    let seed_graph = seed_session_graph(pack.as_ref(), &canonical, goal);
    let seed_state = ElicitationSessionState::new(seed_graph.clone(), goal.to_string());
    let diff = provider.complete_atomic_or_diff_with_state(&prompt, &seed_graph, Some(&seed_state))?;
    let mut state = init_session(goal.to_string(), pack, diff)?;
    if let Some((entries, scope)) = brain {
        state.seed_memory_priors(&entries);
        state.brain_scope = scope;
    }
    if let Some(n) = bundle_size {
        state.probe_bundle_size = n;
        let selection = refresh_session(&mut state);
        if let Some(last) = state.turn_history.last_mut() {
            last.recommended_probe_id = selection.probe.as_ref().map(|p| p.id.clone());
        }
    }
    stamp_provider(&mut state, provider);
    Ok(state)
}

/// Structural host actions riding along with a step reply (HTTP
/// `POST /api/session/step` extras; the CLI step passes defaults).
#[derive(Debug, Clone, Default)]
pub(crate) struct StepExtras {
    pub combine_options: Vec<String>,
    pub merged_label: Option<String>,
    pub decline_borders: Vec<String>,
    pub ordered_checks: Vec<prospector_core::models::OrderedCheck>,
}

/// Build the Turn-t prompt for one host reply (final-turn variant
/// when `final_turn` is set). Pure/deterministic — safe to run on a
/// snapshot taken under the workspace lock before the LLM call.
pub(crate) fn build_step_prompt_core(state: &ElicitationSessionState, answer: &str, final_turn: bool) -> String {
    if final_turn { build_final_turn_prompt(state, answer) } else { build_turn_prompt(state, answer) }
}

/// Run the LLM completion for one step prompt against a snapshot.
/// Callers must NOT hold the workspace mutation lock across this.
pub(crate) fn complete_step_diff_core(provider: &LlmProvider, state: &ElicitationSessionState, prompt: &str) -> Result<GraphDiff, String> {
    provider.complete_atomic_or_diff_with_state(prompt, &state.graph, Some(state))
}

/// Apply one host reply + LLM diff to session state (shared by CLI
/// `session step` and HTTP `POST /api/session/step`): explicit host
/// structural actions are folded into the diff / graph first
/// (`combine_ideas` lineage for 2+ parents, declined provisional
/// borders, wholesale ordered-check sequence), then the core
/// `apply_turn` records the turn (bumping revision) and refreshes
/// probes/diagnostics. Host replies apply DIRECTLY here — they never
/// enter the guest-proposal queue.
pub(crate) fn apply_step_core(state: &mut ElicitationSessionState, answer: &str, mut diff: GraphDiff, extras: &StepExtras) -> prospector_core::elicitation::ProbeSelection {
    if extras.combine_options.len() >= 2 {
        let parents: Vec<&str> = extras.combine_options.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if parents.len() >= 2 {
            let label = extras.merged_label.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| parents.join(" + "));
            let desc = answer.trim().to_string();
            combine_ideas(&mut state.graph, &parents, &label, &desc);
        }
    }
    for id in &extras.decline_borders {
        let id = id.trim().to_string();
        if !id.is_empty() && !diff.borders_decline.contains(&id) {
            diff.borders_decline.push(id);
        }
    }
    if !extras.ordered_checks.is_empty() {
        diff.ordered_checks_set = Some(extras.ordered_checks.clone());
    }
    apply_turn(state, answer, diff)
}

/// Record a host note verbatim ("Save reply and finish" when a
/// provider is down): appended to `turn_history` and to the graph's
/// probe history as a freeform host note (no invented confidence
/// band beyond even-odds). Bumps the session revision so every
/// finalize-with-note mutation is revision-guarded too; callers
/// persist atomically afterwards (CLI) or under the workspace
/// mutation lock (HTTP host finalize).
pub(crate) fn record_host_note(state: &mut ElicitationSessionState, note: &str) {
    let turn_no = state.turn_history.len();
    state.turn_history.push(SessionTurn {
        turn: turn_no,
        user_answer: note.to_string(),
        probe_id: Some("host-note".to_string()),
        probe_ids: Vec::new(),
        probe_kind: None,
        observation_answer: None,
        diff_summary: vec!["host_note_saved_verbatim".to_string()],
        diagnostics_summary: Vec::new(),
        recommended_probe_id: None,
    });
    state.graph.probe_history.push(ProbeResponse {
        probe_id: "host-note".to_string(),
        target_node_ids: Vec::new(),
        choice: ExpandedChoice::FreeformResponse,
        // Host note is verbatim freeform prose: no fabricated badge
        // unless the note itself states a strength keyword.
        strength: prospector_core::elicitation::explicit_strength_from_text(note),
        depends_condition: None,
        spike_question: None,
        bucket_allocation: None,
        notes: note.to_string(),
    });
    state.bump_revision();
}

/// Deterministic finalize compile shared by CLI `session finalize
/// --format` and HTTP `POST /api/session/finalize` /
/// `POST /api/compile`: agent-bundle renders pretty JSON, every
/// other format renders markdown via the core compilers.
pub(crate) fn compile_session_format(state: &ElicitationSessionState, format_raw: &str) -> Result<(OutputFormat, String), String> {
    let format = OutputFormat::parse(format_raw)?;
    if format == OutputFormat::AgentBundle {
        Ok((format.clone(), serde_json::to_string_pretty(&compile_agent_bundle(&state.graph)).map_err(|e| e.to_string())?))
    } else {
        Ok((format.clone(), render_output_format(&state.graph, &format)))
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
        "memory_chips": state.active_memory_chips,
        "ignored_memory_ids": state.ignored_memory_ids,
        "brain_scope": state.brain_scope,
        "state": state_path,
        "revision": state.revision,
    });
    match serde_json::to_string_pretty(&payload) {
        Ok(s) => { println!("{s}"); ExitCode::SUCCESS }
        Err(e) => fail(e),
    }
}

// ---------------------------------------------------------------------------
// Phase 2.2 Personal Brain CLI
// ---------------------------------------------------------------------------

fn flag_value_any(args: &[String], name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    for arg in args {
        if let Some(v) = arg.strip_prefix(&prefix) && !v.is_empty() { return Some(v.to_string()); }
    }
    flag_value(args, name)
}

fn flag_alias(args: &[String], names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| flag_value_any(args, n))
}

fn collect_flag_values(args: &[String], names: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut matched = false;
        for name in names {
            let prefix = format!("{name}=");
            if let Some(v) = arg.strip_prefix(&prefix) {
                if !v.is_empty() { out.push(v.to_string()); }
                matched = true;
                break;
            }
            if arg == name {
                if let Some(v) = args.get(i + 1) && !v.starts_with("--") { out.push(v.clone()); }
                matched = true;
                break;
            }
        }
        if matched && !arg.contains('=') { i += 1; }
        i += 1;
    }
    out
}

fn brain_dir(args: &[String]) -> PathBuf {
    if let Some(d) = flag_value_any(args, "--dir") { return PathBuf::from(d); }
    if let Ok(d) = env::var("PROSPECTOR_BRAIN_DIR") && !d.trim().is_empty() { return PathBuf::from(d); }
    let person = env::var("PROSPECTOR_BRAIN_PERSON").ok().filter(|v| !v.trim().is_empty())
        .or_else(|| env::var("PROSPECTOR_PERSON").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| env::var("USERNAME").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| env::var("USER").ok().filter(|v| !v.trim().is_empty()));
    default_brain_dir(person.as_deref())
}

fn brain_store(args: &[String]) -> BrainStore { BrainStore::new(brain_dir(args)) }

fn format_entry(entry: &MemoryEntry) -> String {
    let id = if entry.id.trim().is_empty() { "(no id)" } else { entry.id.as_str() };
    let mut line = format!("- [{}] ({}; {}) {}: {}", entry.scope, entry.kind.slug(), entry.provenance.label(), id, entry.text);
    if !entry.active { line.push_str(" [inactive]"); }
    if let Some(hint) = &entry.border_hint {
        let desc = hint.describe();
        if !desc.trim().is_empty() { line.push_str(&format!(" [border: {desc}]")); }
    }
    if !entry.notes.trim().is_empty() { line.push_str(&format!(" [notes: {}]", entry.notes.trim())); }
    line
}

fn emit_entries(entries: &[MemoryEntry], args: &[String], empty_msg: &str) -> ExitCode {
    if args.iter().any(|a| a == "--json") {
        return match serde_json::to_string_pretty(entries) { Ok(s) => { println!("{s}"); ExitCode::SUCCESS } Err(e) => fail(e) };
    }
    if entries.is_empty() { println!("{empty_msg}"); } else { for e in entries { println!("{}", format_entry(e)); } }
    ExitCode::SUCCESS
}

fn emit_entry(entry: &MemoryEntry, args: &[String], verb: &str) -> ExitCode {
    if args.iter().any(|a| a == "--json") {
        return match serde_json::to_string_pretty(entry) { Ok(s) => { println!("{s}"); ExitCode::SUCCESS } Err(e) => fail(e) };
    }
    println!("{verb} {}", format_entry(entry));
    ExitCode::SUCCESS
}

fn parse_active_flag(args: &[String]) -> Result<Option<bool>, String> {
    match flag_value_any(args, "--active") {
        None => Ok(None),
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" | "on" => Ok(Some(true)),
            "false" | "no" | "0" | "off" => Ok(Some(false)),
            other => Err(format!("invalid --active '{other}' (expected true|false)")),
        },
    }
}

fn parse_kind_flag(args: &[String]) -> Result<Option<MemoryKind>, String> {
    match flag_value_any(args, "--kind") {
        None => Ok(None),
        Some(raw) => MemoryKind::parse(&raw).map(Some),
    }
}

fn required_id(args: &[String]) -> Result<String, String> {
    flag_value_any(args, "--id").ok_or_else(|| "missing --id <memory-id>".to_string())
}

fn brain_command(rest: &[String]) -> ExitCode {
    match rest.first().map(|s| s.as_str()) {
        Some("list") => brain_list(rest),
        Some("resolve") => brain_resolve(rest),
        Some("add") => brain_add(rest),
        Some("edit") => brain_edit(rest),
        Some("move") => brain_move(rest),
        Some("forget") => brain_forget(rest),
        Some("mine") => brain_mine(rest),
        Some("inbox") => brain_inbox(rest),
        Some("approve") => brain_approve(rest),
        Some("reject") => brain_reject(rest),
        Some("help") | Some("-h") | Some("--help") | None => { print_usage(); ExitCode::SUCCESS }
        Some(other) => {
            eprintln!("error: expected 'brain list|resolve|add|edit|move|forget|mine|inbox|approve|reject'");
            let _ = other;
            ExitCode::FAILURE
        }
    }
}

fn brain_list(args: &[String]) -> ExitCode {
    let store = brain_store(args);
    // `--scope <scope>` is canonical; an immediate positional scope is
    // also accepted (`brain list life/food-dinner`).
    let scope = flag_value_any(args, "--scope").or_else(|| args.get(1).filter(|a| !a.starts_with("--")).cloned());
    match store.list(scope.as_deref()) {
        Ok(entries) => emit_entries(&entries, args, "(no memory entries)"),
        Err(e) => fail(e),
    }
}

fn brain_resolve(args: &[String]) -> ExitCode {
    let Some(scope) = flag_value_any(args, "--scope").or_else(|| args.get(1).filter(|a| !a.starts_with("--")).cloned()) else { return fail("missing --scope <scope>"); };
    let store = brain_store(args);
    match store.resolve_ancestors(&scope) {
        Ok(entries) => emit_entries(&entries, args, "(no active ancestor-resolved memories)"),
        Err(e) => fail(e),
    }
}

fn brain_add(args: &[String]) -> ExitCode {
    let Some(text) = flag_value_any(args, "--text") else { return fail("missing --text <text>"); };
    let scope = flag_value_any(args, "--scope").unwrap_or_else(|| "root".to_string());
    let kind = match parse_kind_flag(args) { Ok(k) => k.unwrap_or(MemoryKind::SoftPrior), Err(e) => return fail(e) };
    let provenance_raw = flag_value_any(args, "--provenance").unwrap_or_else(|| "stated".to_string());
    let provenance = match provenance_raw.trim().to_ascii_lowercase().as_str() {
        "stated" => MemoryProvenance::Stated,
        "revealed" => MemoryProvenance::Revealed,
        "mined" => {
            let Some(source) = flag_alias(args, &["--provenance-source", "--source"]) else { return fail("--provenance mined requires --source <source>"); };
            MemoryProvenance::Mined { source: brain_miner::redact_secrets(&source) }
        }
        other => return fail(format!("invalid --provenance '{other}' (expected stated|revealed|mined)")),
    };
    let border_hint = if flag_alias(args, &["--border-id", "--border-ceiling", "--border-unit", "--border-label"]).is_some() || args.iter().any(|a| a == "--border-hard" || a == "--hard-limit") {
        let ceiling = match flag_value_any(args, "--border-ceiling") {
            Some(raw) => match raw.trim().parse::<f64>() { Ok(v) if v.is_finite() => Some(v), _ => return fail(format!("invalid --border-ceiling '{raw}'")) },
            None => None,
        };
        Some(BorderHint {
            border_id: flag_value_any(args, "--border-id").unwrap_or_else(|| "default_border".to_string()),
            label: flag_value_any(args, "--border-label").unwrap_or_default(),
            ceiling,
            unit: flag_value_any(args, "--border-unit").unwrap_or_default(),
            hard_limit: args.iter().any(|a| a == "--border-hard" || a == "--hard-limit"),
        })
    } else { None };
    let entry = MemoryEntry {
        id: flag_value_any(args, "--id").unwrap_or_default(),
        scope,
        text: brain_miner::redact_secrets(&text),
        kind,
        provenance,
        active: true,
        border_hint,
        notes: flag_value_any(args, "--notes").map(|n| brain_miner::redact_secrets(&n)).unwrap_or_default(),
        updated_at: String::new(),
    };
    let store = brain_store(args);
    match store.add(entry) {
        Ok(added) => emit_entry(&added, args, "added"),
        Err(e) => fail(e),
    }
}

fn brain_edit(args: &[String]) -> ExitCode {
    let id = match required_id(args) { Ok(v) => v, Err(e) => return fail(e) };
    let kind = match parse_kind_flag(args) { Ok(k) => k, Err(e) => return fail(e) };
    let active = match parse_active_flag(args) { Ok(a) => a, Err(e) => return fail(e) };
    let patch = MemoryPatch {
        text: flag_value_any(args, "--text").map(|t| brain_miner::redact_secrets(&t)),
        kind,
        active,
        notes: flag_value_any(args, "--notes").map(|n| brain_miner::redact_secrets(&n)),
        border_hint: None,
        updated_at: None,
    };
    let store = brain_store(args);
    match store.edit(&id, patch) {
        Ok(updated) => emit_entry(&updated, args, "edited"),
        Err(e) => fail(e),
    }
}

fn brain_move(args: &[String]) -> ExitCode {
    let id = match required_id(args) { Ok(v) => v, Err(e) => return fail(e) };
    let Some(to) = flag_alias(args, &["--to", "--scope", "--target", "--target-scope"]) else { return fail("missing --to <scope>"); };
    let store = brain_store(args);
    match store.move_scope(&id, &to) {
        Ok(moved) => emit_entry(&moved, args, "moved"),
        Err(e) => fail(e),
    }
}

fn brain_forget(args: &[String]) -> ExitCode {
    let id = match required_id(args) { Ok(v) => v, Err(e) => return fail(e) };
    let store = brain_store(args);
    match store.forget(&id) {
        Ok(removed) => emit_entry(&removed, args, "forgot"),
        Err(e) => fail(e),
    }
}

fn brain_inbox(args: &[String]) -> ExitCode {
    let store = brain_store(args);
    match store.inbox_list() {
        Ok(entries) => emit_entries(&entries, args, "(inbox empty)"),
        Err(e) => fail(e),
    }
}

fn brain_approve(args: &[String]) -> ExitCode {
    let id = match required_id(args) { Ok(v) => v, Err(e) => return fail(e) };
    let scope = flag_alias(args, &["--scope", "--to", "--target-scope"]);
    let store = brain_store(args);
    match store.inbox_approve(&id, scope.as_deref()) {
        Ok(approved) => emit_entry(&approved, args, "approved"),
        Err(e) => fail(e),
    }
}

fn brain_reject(args: &[String]) -> ExitCode {
    let id = match required_id(args) { Ok(v) => v, Err(e) => return fail(e) };
    let store = brain_store(args);
    match store.inbox_reject(&id) {
        Ok(rejected) => emit_entry(&rejected, args, "rejected"),
        Err(e) => fail(e),
    }
}

fn brain_mine(args: &[String]) -> ExitCode {
    let sources_raw = flag_alias(args, &["--sources", "--source"]).unwrap_or_else(|| "claude,pi,codex".to_string());
    let sources: Vec<String> = sources_raw.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
    if sources.is_empty() { return fail("missing --sources <claude,pi,codex>"); }
    let transcript_dir = flag_value_any(args, "--transcript-dir").map(PathBuf::from);
    if transcript_dir.is_none() {
        for s in &sources {
            if !matches!(s.as_str(), "claude" | "pi" | "codex" | "gemini" | "agy") {
                return fail(format!("unknown transcript source '{s}' (expected claude|pi|codex|gemini|agy)"));
            }
        }
    }
    let since = match flag_value_any(args, "--since") {
        None => None,
        Some(raw) => match brain_miner::parse_since(&raw) { Ok(t) => Some(t), Err(e) => return fail(e) },
    };
    let provider_name = flag_value_any(args, "--provider").unwrap_or_else(|| "mock".to_string());
    let provider = match make_provider(args, Some(provider_name), None, None) { Ok(p) => p, Err(e) => return fail(e) };
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let store = brain_store(args);
    let outcome = match brain_miner::mine_transcripts(&store, &provider, &sources, transcript_dir.as_deref(), since, dry_run) {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    if args.iter().any(|a| a == "--json") {
        let payload = serde_json::json!({
            "dry_run": outcome.dry_run,
            "sources": sources,
            "excerpts_scanned": outcome.excerpts_scanned,
            "candidates": outcome.candidates,
            "inbox": store.inbox_path().display().to_string(),
        });
        return match serde_json::to_string_pretty(&payload) { Ok(s) => { println!("{s}"); ExitCode::SUCCESS } Err(e) => fail(e) };
    }
    if dry_run {
        println!("mine: scanned {} transcript excerpt(s) from [{}] (dry-run: nothing written)", outcome.excerpts_scanned, sources.join(","));
        if outcome.candidates.is_empty() { println!("(no candidates extracted)"); } else {
            for cand in &outcome.candidates { println!("{}", format_entry(cand)); }
        }
    } else {
        println!("mine: scanned {} transcript excerpt(s) from [{}]; staged {} candidate(s) in triage inbox {} (Brain unchanged until approve)", outcome.excerpts_scanned, sources.join(","), outcome.candidates.len(), store.inbox_path().display());
        for cand in &outcome.candidates { println!("{}", format_entry(cand)); }
    }
    ExitCode::SUCCESS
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
    // Fail fast on an unknown domain before any provider/LLM work
    // (the shared core re-resolves the pack identically).
    if let Err(e) = resolve_domain_pack(&domain_raw, flag_value(args, "--domains-dir")) { return fail(e); }
    let provider = match make_provider_tool(args, None, None, None, false, false, None) { Ok(p) => p, Err(e) => return fail(e) };
    // Phase 2.2: optional ancestor-resolved Personal Brain priors.
    // `--brain-dir` without `--brain-scope` resolves scope `root`.
    let brain_requested = flag_value_any(args, "--brain-dir").is_some() || flag_value_any(args, "--brain-scope").is_some();
    let brain_scope_raw = flag_value_any(args, "--brain-scope").unwrap_or_else(|| "root".to_string());
    let mut brain_entries: Vec<MemoryEntry> = Vec::new();
    let mut brain_scope: Option<String> = None;
    if brain_requested {
        let store = BrainStore::new(match flag_value_any(args, "--brain-dir") { Some(d) => PathBuf::from(d), None => brain_dir(args) });
        match store.resolve_ancestors(&brain_scope_raw) {
            Ok(entries) => {
                brain_scope = Some(prospector_core::brain::validate_scope(&brain_scope_raw).unwrap_or_else(|_| "root".to_string()));
                brain_entries = entries;
            }
            Err(e) => return fail(e),
        }
    }
    let brain = brain_requested.then_some((brain_entries, brain_scope));
    let mut state = match run_session_init_core(&goal, &domain_raw, &provider, flag_value(args, "--domains-dir"), bundle_size, brain) { Ok(s) => s, Err(e) => return fail(e) };
    for ignored_id in collect_flag_values(args, &["--ignore-memory-chip", "--ignore-memory"]) {
        state.ignore_memory_chip(&ignored_id);
    }
    // Task 6 #1: starting a new session over an existing state file
    // archives the previous board (sibling `<stem>.boards/`) instead
    // of silently destroying its turn history.
    if let Err(e) = crate::server::archive_workspace_file(std::path::Path::new(&out)) { return fail(e); }
    // Task 6 N1: the core session id is shared by every start in a
    // domain; mint this CLI board's own durable id (persisted in
    // the graph) so same-domain starts never overwrite each other.
    state.graph.id = crate::server::mint_unique_board_id_for_file(std::path::Path::new(&out));
    // Task 6 R2: the new board also replaces the persistent board
    // identity, invalidating guest links shared for the old board.
    // Surface a failure to persist the rotation instead of silently
    // continuing under the old identity.
    if crate::server::rotate_board_identity_file(std::path::Path::new(&out)).is_none() {
        return fail("could not update the board identity for the new session; the previous board's guest links were left unchanged");
    }
    if let Err(e) = save_state(&out, &state, None) { return fail(e); }
    emit_selection(&state, 0, &out)
}

fn session_step(args: &[String]) -> ExitCode {
    let Some(state_path) = flag_value(args, "--state") else { return fail("missing --state <state.json>"); };
    let Some(answer_raw) = flag_value(args, "--answer") else { return fail("missing --answer <text> (or --answer - to read stdin)"); };
    let answer = match resolve_answer_arg(answer_raw) { Ok(a) => a, Err(e) => return fail(e) };
    let mut state = match load_state(&state_path) { Ok(s) => s, Err(e) => return fail(e) };
    let expected = state.revision;
    // Session-only chip ignores (`--ignore-memory-chip <id>`): applied
    // before the Turn-t prompt is built and persisted in state only;
    // the Brain on disk is never mutated by ignoring a chip.
    let ignored_now = collect_flag_values(args, &["--ignore-memory-chip", "--ignore-memory"]);
    for ignored_id in &ignored_now { state.ignore_memory_chip(ignored_id); }
    // Already stopped: step is a no-op (no LLM call, no appended turns).
    if state.stopped {
        let out_path = flag_value(args, "--out").unwrap_or_else(|| state_path.clone());
        if !ignored_now.is_empty() { state.revision = state.revision.saturating_add(1); }
        if (out_path != state_path || !ignored_now.is_empty()) && let Err(e) = save_state(&out_path, &state, (out_path == state_path).then_some(expected)) { return fail(e); }
        let turn = state.turn_history.last().map(|t| t.turn).unwrap_or(0);
        return emit_selection(&state, turn, &out_path);
    }
    let fallback_provider = if state.provider.is_empty() { None } else { Some(state.provider.clone()) };
    let provider = match make_provider_tool(args, fallback_provider, state.model.clone(), state.base_url.clone(), state.tool_calling, state.pointwise, state.thinking.clone()) { Ok(p) => p, Err(e) => return fail(e) };
    match parse_bundle_size(args) { Ok(Some(n)) => state.probe_bundle_size = n, Ok(None) => {}, Err(e) => return fail(e) }
    // Iteration 6: --final-turn/--no-questions extracts only the final
    // facts (no ASK generation, no pointwise Call 2). Shared core:
    // the HTTP host runs the same prompt/complete/apply phases.
    let prompt = build_step_prompt_core(&state, &answer, provider.no_questions);
    let diff = match complete_step_diff_core(&provider, &state, &prompt) { Ok(d) => d, Err(e) => return fail(e) };
    let _selection = apply_step_core(&mut state, &answer, diff, &StepExtras::default());
    stamp_provider(&mut state, &provider);
    let out_path = flag_value(args, "--out").unwrap_or_else(|| state_path.clone());
    if let Err(e) = save_state(&out_path, &state, (out_path == state_path).then_some(expected)) { return fail(e); }
    let turn = state.turn_history.last().map(|t| t.turn).unwrap_or(0);
    emit_selection(&state, turn, &out_path)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

use prospector_core::compilers::clean_truncate_chars;

/// Iteration 6 (Opus PR #12 P2-1): strip ANY stray Micro-DSL directive
/// lines (uppercase tags after optional markdown decoration) even when
/// mixed into otherwise-good polished prose, so directive leakage can
/// never reach the human document. Ordinary prose lines survive.
fn strip_micro_dsl_lines(text: &str) -> String {
    const TAGS: [&str; 12] = ["ARCHETYPE:", "DIM:", "FOIL:", "VETO:", "CAP:", "COST:", "DRAW:", "INCOMPAT:", "LEAD:", "REJECT:", "WARRANT:", "ASK:"];
    text.lines()
        .filter(|line| {
            let t = line.trim().trim_start_matches(['#', '*', '-', '`', ' ']);
            !tags_contains(t, &TAGS)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tags_contains(t: &str, tags: &[&str]) -> bool { tags.iter().any(|tag| t.starts_with(tag)) }

/// True when a polish reply is raw Micro-DSL rather than a spec
/// (PR #12 P1-4: a reply made of directive lines like `ASK:` must be
/// rejected and fall back, never shipped as the human document).
#[allow(dead_code)] // retained for the regression tests; maybe_polish strips instead
fn looks_like_micro_dsl(text: &str) -> bool {
    const TAGS: [&str; 12] = ["ARCHETYPE:", "DIM:", "FOIL:", "VETO:", "CAP:", "COST:", "DRAW:", "INCOMPAT:", "LEAD:", "REJECT:", "WARRANT:", "ASK:"];
    let mut directive_lines = 0usize;
    let mut total_lines = 0usize;
    for line in text.lines() {
        let t = line.trim().trim_start_matches(['#', '*', '-', '`', ' ']);
        if t.is_empty() { continue; }
        total_lines += 1;
        if TAGS.iter().any(|tag| t.starts_with(tag)) { directive_lines += 1; }
    }
    directive_lines >= 3 || (total_lines > 0 && directive_lines * 2 >= total_lines && directive_lines >= 1 && text.trim_start().starts_with("ASK:"))
}

/// Compact missing-facts delta (PR #12 P1-4): one line per foil / warrant /
/// veto invariant that the polished body does NOT already mention
/// (keyword-overlap check), capped cleanly at `budget` chars. This replaces
/// the old fat appendix that chopped Section 4 off the human document.
fn missing_facts_delta(graph: &ProspectGraph, body: &str, budget: usize) -> String {
    let body_lower = body.to_ascii_lowercase();
    let mentioned = |item: &str| -> bool {
        let hits = item.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| w.len() >= 5)
            .filter(|w| body_lower.contains(w))
            .count();
        hits >= 2
    };
    let mut items: Vec<String> = Vec::new();
    for module in &graph.modules {
        for arg in &module.arguments {
            if arg.claim.starts_with("Foil:") && !mentioned(&arg.claim) {
                items.push(format!("- Foil: {}", clean_truncate_chars(arg.claim.trim_start_matches("Foil:").trim(), 170)));
            }
            if !arg.warrant.trim().is_empty() && !mentioned(&arg.warrant) {
                items.push(format!("- Warrant for '{}': {}", clean_truncate_chars(&arg.claim, 90), clean_truncate_chars(arg.warrant.trim(), 170)));
            }
        }
    }
    for sc in graph.scenarios.iter().filter(|s| s.is_veto_invariant) {
        if !mentioned(&sc.stimulus) {
            items.push(format!("- Veto: {} -> {}", clean_truncate_chars(&sc.stimulus, 110), clean_truncate_chars(&sc.expected_outcome, 110)));
        }
    }
    clean_truncate_chars(&items.join("\n"), budget)
}

fn with_missing_delta(body: &str, graph: &ProspectGraph) -> String {
    let delta = missing_facts_delta(graph, body, 1400);
    let combined = if delta.trim().is_empty() {
        body.trim().to_string()
    } else {
        format!("{}\n\n---\n### Missing-Facts Delta (deterministic solver)\n\n{}", body.trim(), delta.trim())
    };
    clean_truncate_chars(&combined, 8000)
}

/// Strip one outer markdown code fence (``` or ```lang ... ```) wrapping
/// a hybrid-finalize LLM body, if present. Models frequently return the
/// whole spec fenced despite instructions; the fence would leak verbatim
/// into the final artifact head. Unclosed fences lose only the opening
/// fence line; unfenced text is returned trimmed.
fn strip_outer_code_fence(s: &str) -> &str {
    let trimmed = s.trim();
    let Some(rest) = trimmed.strip_prefix("```") else { return trimmed };
    let content = match rest.find('\n') {
        Some(idx) => &rest[idx + 1..],
        None => rest,
    };
    match content.trim_end().strip_suffix("```") {
        Some(inner) => inner.trim(),
        None => content.trim(),
    }
}

/// PR #13 P0: validate a polish reply into a usable body. Think spans
/// are stripped FIRST (a raw unclosed `<think>` reasoning reply capped
/// at 2048 tokens must never ship as the final spec), then stray
/// Micro-DSL directive lines (PR #12 P2-1). Returns `Some` only when
/// at least 400 chars of real prose survive.
fn usable_polish_body(polished: &str) -> Option<String> {
    let stripped = strip_micro_dsl_lines(&llm_bridge::strip_think_spans(strip_outer_code_fence(polished)));
    (stripped.len() >= 400 && !polished.contains("VERIFIED SOLVER GROUND TRUTH")).then_some(stripped)
}

/// Fallback when live synthesis fails/returns nothing usable: ONE cohesive
/// deterministic document, cleanly capped at 8,000 chars (front report at
/// word boundaries + missing-facts delta), never a chopped fragment.
fn capped_fallback_report(report: &str, state: &ElicitationSessionState) -> String {
    let front = clean_truncate_chars(report, 6500);
    with_missing_delta(&front, &state.graph)
}

/// Full conversation transcript (goal + every recorded user answer) for
/// hybrid finalize synthesis.
fn session_transcript(state: &ElicitationSessionState) -> String {
    let mut lines = vec![format!("USER (goal): {}", state.goal)];
    for t in &state.turn_history {
        if t.turn == 0 { continue; }
        lines.push(format!("USER turn {} (probe {}): {}", t.turn, t.probe_id.as_deref().unwrap_or("(none)"), t.user_answer));
    }
    lines.join("\n")
}

/// Hybrid grounded synthesis for human-facing finalize output
/// (Elicitation v2). Only runs when `--polish` or an explicit
/// `--provider`/`--base-url` is given on finalize and the provider is
/// live (never mock, so `--provider mock` / no provider keeps the pure
/// deterministic offline compilation intact). The LLM synthesizes from
/// BOTH the conversation transcript and the verified solver diagnostics
/// (deterministic report + five-line brief); the deterministic synthesis
/// block is always appended verbatim as a ground-truth appendix, so no
/// rejected candidate, warrant, gate, or boundary decision can be lost
/// to synthesis drift. Any failure falls back to the deterministic
/// report with a stderr warning.
fn maybe_polish(args: &[String], state: &ElicitationSessionState, report: String) -> String {
    let requested = args.iter().any(|a| a == "--polish")
        || flag_value(args, "--provider").is_some()
        || flag_value(args, "--base-url").is_some();
    if !requested { return report; } // PR #15: deterministic exports are complete, never capped
    let fallback_provider = if state.provider.is_empty() { None } else { Some(state.provider.clone()) };
    let mut provider = match make_provider_tool(args, fallback_provider, state.model.clone(), state.base_url.clone(), state.tool_calling, state.pointwise, state.thinking.clone()) {
        Ok(p) => p,
        Err(e) => { eprintln!("warning: finalize synthesis skipped ({e}); using deterministic report"); return capped_fallback_report(&report, state); }
    };
    match try_polish_report(&mut provider, state, &report) {
        Ok(body) => body,
        Err(e) => { eprintln!("warning: finalize synthesis failed ({e}); using deterministic report"); capped_fallback_report(&report, state) }
    }
}

/// One finalize-polish attempt shared by CLI `maybe_polish` and the
/// HTTP host finalize: builds the grounded synthesis prompt, runs
/// the provider completion, and validates the reply into a usable
/// cohesive body. `Err` carries a human-clear reason (provider
/// failure or unusable reply) so HTTP callers can surface it as
/// `polish_error` while falling back to the deterministic compile.
/// The offline mock provider returns the deterministic report
/// unchanged (callers that need a `polished` flag check the kind).
pub(crate) fn try_polish_report(provider: &mut LlmProvider, state: &ElicitationSessionState, report: &str) -> Result<String, String> {
    // Prose synthesis must never come back as tool_calls: tools off here
    // even when the elicitation turns used --tool-calling.
    provider.tool_calling = false;
    if provider.kind_name() == "mock" { return Ok(report.to_string()); }
    let diag = WorkspaceSolver::new().analyze(&state.graph);
    let brief = build_solver_brief(state, &diag);
    let transcript = session_transcript(state);
    let prompt = format!(
        "You are synthesizing the FINAL specification from a Prospector elicitation interview. Use BOTH sources below: the conversation transcript (what the human actually said \u{2014} nuance must not be lost) and the verified solver ground truth (Rust solver output \u{2014} technical truth must not be invented over).\n\nGROUND RULES:\n- Preserve EVERY locked decision, EVERY explicitly rejected candidate WITH its reason, EVERY unspoken warrant WITH its verification spike/mitigation, EVERY boundary-scenario decision, border/gate number, and WAIT rule, exactly as named \u{2014} never drop or rename them.
- Include a prominent Conflict Ledger section naming: every active conflict with its preferred minimal relaxation (drop exactly the named items), every STNU squeeze with declared contingent window vs allowed/deadline window plus its WAIT/parallel fallback rule, every rejected or rule-eliminated candidate with the exact constraint/veto that killed it, and ALL archetypes ever surfaced (surviving and ruled-out) with why \u{2014} breadth must never collapse after locking.\n- If the transcript states a fact the report missed, include it prominently; if the report contradicts the transcript, follow the transcript and note the correction.\n- Structure (exactly these 4 sections, crisp set-based finalizer): (1) Primary Recommended Architecture + 2 Retained Set-Based Viable Alternatives with exact switch triggers (breadth never collapses to one point); (2) Tempting Foils & Cross-Domain Conflict Ledger (every seductive-but-broken option incl. any infeasible initial user leaning, exact coupled killing constraints, STNU WAIT/parallelisation gates, minimal relaxations); (3) Unspoken Warrants & Day-1 De-Risking Spikes (falsifiable bench/field/prototype checks before locking 1-way doors); (4) Sub-Budget / Scope Allocation & Behavioral Boundary Decision Rules (\u{201c}If <edge case> -> <exact action>\u{201d} for every veto/boundary above, plus the general rule for UNSEEN surprises: re-check any late new ingredient/participant/input against EVERY standing veto and hard ceiling, reject anything vetoed, keep the primary\u{2019}s safe variant; plus whether each sub-component fits inside the total ceiling). Be decisive where the interview decided; be explicit where a spike is still owed.\n- Concise but COMPLETE: under 900 words and under 6500 characters TOTAL. Fit ALL 4 sections cleanly inside that budget (section 2 at most ~2200 characters); Section 4 must be present and finished \u{2014} never truncated mid-sentence, never let the ledger crowd sections 3-4 out. Return ONLY the markdown specification, no preamble, no Micro-DSL directive lines.\n\n=== CONVERSATION TRANSCRIPT ===\n{}\n\n=== SOLVER DIAGNOSTIC BRIEF (5 lines) ===\n{}\n\n=== VERIFIED SOLVER GROUND TRUTH (deterministic report) ===\n{}",
        truncate_chars(&transcript, 8000),
        brief,
        truncate_chars(report, 24000),
    );
    match provider.complete(&prompt) {
        Ok(polished) => {
            if let Some(stripped) = usable_polish_body(&polished) {
                // PR #12 P1-4: ONE cohesive human document <= 8,000 chars.
                // The LLM body gets a 6,500-char budget (all 4 sections fit);
                // a compact <=1,400-char missing-facts delta appends only
                // foils/warrants/vetoes the body never mentioned. No fat
                // appendix, no chopped Section 4.
                let body = clean_truncate_chars(&stripped, 6500);
                Ok(with_missing_delta(&body, &state.graph))
            } else {
                Err("polish reply was not usable prose (empty, reasoning-only, or Micro-DSL directives)".to_string())
            }
        }
        Err(e) => Err(e),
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
        let (format, compiled) = match compile_session_format(&state, &format_raw) { Ok(v) => v, Err(e) => return fail(e) };
        if format.is_agent_handoff() {
            println!("{compiled}");
        } else {
            print!("{}", maybe_polish(args, &state, compiled));
        }
        return ExitCode::SUCCESS;
    }
    match target.as_str() {
        "human" => { print!("{}", maybe_polish(args, &state, compile_human_report(graph))); ExitCode::SUCCESS }
        "agent" => match serde_json::to_string_pretty(&compile_agent_bundle(graph)) {
            Ok(s) => { println!("{s}"); ExitCode::SUCCESS }
            Err(e) => fail(e),
        },
        "subagents" => { print!("{}", render_output_format(graph, &OutputFormat::SubagentBriefs)); ExitCode::SUCCESS }
        "both" => {
            let payload = serde_json::json!({"human_report": maybe_polish(args, &state, compile_human_report(graph)), "agent_bundle": compile_agent_bundle(graph)});
            match serde_json::to_string_pretty(&payload) {
                Ok(s) => { println!("{s}"); ExitCode::SUCCESS }
                Err(e) => fail(e),
            }
        }
        other => fail(format!("unknown target '{other}' (expected human|agent|subagents|both)")),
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
        "subagents" => {
            print!("{}", render_output_format(graph, &OutputFormat::SubagentBriefs));
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("error: unknown target '{other}' (expected 'human', 'agent' or 'subagents')");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{looks_like_micro_dsl, maybe_polish, missing_facts_delta, resolve_answer_arg, sample_hardware_graph, strip_micro_dsl_lines, strip_outer_code_fence, usable_polish_body, with_missing_delta};
    use prospector_core::compilers::clean_truncate_chars;

    #[test]
    fn clean_truncate_never_cuts_mid_word_p1_4() {
        let s = "alpha beta gamma delta epsilon zeta\nsecond line here";
        let out = clean_truncate_chars(s, 20);
        assert!(out.chars().count() <= 21, "{out}");
        assert!(out.ends_with('\u{2026}'), "{out}");
        assert!(!out.contains("del") || out.contains("delta"), "mid-word cut: {out}");
    }

    #[test]
    fn missing_facts_delta_only_for_unmentioned_facts_p1_4() {
        let graph = sample_hardware_graph();
        // Body mentioning nothing: warrant delta must appear, capped <=1400.
        let delta = missing_facts_delta(&graph, "# Spec\nNothing relevant here.", 1400);
        assert!(delta.chars().count() <= 1401, "delta too long: {}", delta.chars().count());
        assert!(delta.contains("Warrant"), "missing warrant delta: {delta}");
        // Body already covering the warrant: no Warrant delta lines.
        let body = "Li-SOCl2 achieves 24-month life at -20C. Passivation dip buffered by hybrid capacitor. Verify capacitor leakage at +60C summer peak. Saft LS14500 datasheet winter";
        let delta2 = missing_facts_delta(&graph, body, 1400);
        assert!(!delta2.contains("Warrant for"), "mentioned warrant repeated: {delta2}");
        // Whole document stays <= 8000 with delta appended.
        let doc = with_missing_delta(&"x".repeat(6500), &graph);
        assert!(doc.chars().count() <= 8001, "doc too long: {}", doc.chars().count());
    }

    #[test]
    fn strip_micro_dsl_lines_removes_stray_directives_from_prose_p2_1() {
        let mixed = "# Spec\nGood prose paragraph stays here.\nARCHETYPE: stray :: x :: y\n- VETO: stray veto line\nCAP: budget <= 3 USD HARD\nMore good prose ends the spec.";
        let stripped = strip_micro_dsl_lines(mixed);
        assert!(stripped.contains("Good prose paragraph stays"), "{stripped}");
        assert!(stripped.contains("More good prose ends"), "{stripped}");
        assert!(!stripped.contains("ARCHETYPE:"), "directive leaked: {stripped}");
        assert!(!stripped.contains("VETO: stray"), "directive leaked: {stripped}");
        assert!(!stripped.contains("CAP: budget"), "directive leaked: {stripped}");
    }

    #[test]
    fn raw_think_polish_reply_never_usable_p0() {
        // PR #13 P0 repro: an unclosed <think> reasoning reply (2048-cap
        // truncation) must yield NO usable polish body (caller falls
        // back to the deterministic report), never ship as the spec.
        let raw = format!("<think>We need to produce the final specification in markdown with exactly four sections. {}", "reasoning continues ".repeat(60));
        assert!(usable_polish_body(&raw).is_none(), "raw <think> shipped as polish body");
        // Closed think span + >=400 chars of real prose: usable, think gone.
        let good = format!("<think>draft reasoning</think># Spec\n{}", "Real specification prose sentence follows here. ".repeat(12));
        let body = usable_polish_body(&good).expect("closed-think + prose must be usable");
        assert!(!body.contains("<think>"), "think span leaked: {body}");
        assert!(body.contains("Real specification prose"), "{body}");
    }

    #[test]
    fn micro_dsl_polish_reply_is_rejected_p1_4() {
        assert!(looks_like_micro_dsl("ASK: why?\nVETO: no x\nCAP: budget <= 3 USD HARD"));
        assert!(!looks_like_micro_dsl("# Spec\n## 1. Primary\nComplete prose here."));
    }

    #[test]
    fn answer_arg_passthrough_preserves_dollar_amounts_pr15() {
        // `--answer -` reads stdin (see resolve_answer_arg); a literal
        // amount passed through stdin-safe quoting arrives intact.
        assert_eq!(resolve_answer_arg("the cap is $18,000".to_string()).unwrap(), "the cap is $18,000");
        assert_eq!(resolve_answer_arg("plain answer".to_string()).unwrap(), "plain answer");
    }

    #[test]
    fn deterministic_finalize_is_not_capped_at_8000_pr15() {
        let state = prospector_core::elicitation::ElicitationSessionState::new(sample_hardware_graph(), "goal");
        let long = format!("# Spec\n{}", "filler sentence with enough words to matter. ".repeat(400));
        assert!(long.chars().count() > 8000);
        let out = maybe_polish(&[], &state, long.clone());
        assert_eq!(out, long, "unrequested deterministic export must be complete");
    }

    #[test]
    fn strip_outer_code_fence_handles_fenced_and_plain_bodies() {
        assert_eq!(strip_outer_code_fence("```markdown\n# Spec\nbody\n```"), "# Spec\nbody");
        assert_eq!(strip_outer_code_fence("```\n# Spec\n```\n"), "# Spec");
        assert_eq!(strip_outer_code_fence("  ```json\n{\"a\":1}\n```  "), "{\"a\":1}");
        assert_eq!(strip_outer_code_fence("# Spec\nplain body"), "# Spec\nplain body");
        assert_eq!(strip_outer_code_fence("```markdown\n# Spec\nunclosed"), "# Spec\nunclosed");
        assert_eq!(strip_outer_code_fence("text with ``` inline fence stays"), "text with ``` inline fence stays");
    }
}
