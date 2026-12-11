//! Prospector secondary CLI (Phase 2 adds embedded studio HTTP/WS server,
//! MCP server, Subscription CLI bridge, and ephemeral tunnel sharing).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use prospector_core::compilers::{compile_agent_bundle, compile_human_report};
use prospector_core::domains::load_domain_packs;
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

fn print_usage() {
    println!(
        "prospector 0.2.0 — Small, portable neuro-symbolic sensemaking & spec compiler\n\n\
         USAGE:\n\
           prospector domains [dir]                   List starter domain packs\n\
           prospector demo [--target human|agent]     Compile built-in hardware demo graph\n\
           prospector compile <file.json> [--target human|agent]\n"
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
