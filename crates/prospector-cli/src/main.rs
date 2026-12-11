//! Prospector secondary CLI (Phase 2 adds embedded studio HTTP/WS server,
//! MCP server, Subscription CLI bridge, and ephemeral tunnel sharing).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use prospector_core::compilers::{compile_agent_bundle, compile_human_report};
use prospector_core::domains::load_domain_packs;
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

fn sample_hardware_graph() -> ProspectGraph {
    ProspectGraph {
        id: "hw-sensor-rev1".into(),
        title: "Environmental Sensor Node Rev 1".into(),
        domain_id: "hardware-design".into(),
        vision_statement: "2-year outdoor field sensor under $30 unit BOM.".into(),
        non_goals: vec!["No cellular modem in Rev 1".into()],
        phase: WorkspacePhase::PossibilitySpace,
        resource_borders: vec![ResourceBorder {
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
           prospector compile <file.json> [--target human|agent]\n\
           prospector check <file.json> [--json]      Unified feasibility / conflict / DSM / STNU check\n"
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
            emit_compiled(&graph, target)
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
                Ok(graph) => emit_compiled(&graph, target),
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("error: unknown command '{other}'");
            print_usage();
            ExitCode::FAILURE
        }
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

fn emit_compiled(graph: &ProspectGraph, target: &str) -> ExitCode {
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
