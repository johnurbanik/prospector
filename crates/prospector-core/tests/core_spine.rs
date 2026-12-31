use std::collections::BTreeMap;
use std::path::Path;

use prospector_core::compilers::{compile_agent_bundle, compile_human_report};
use prospector_core::domains::load_domain_packs;
use prospector_core::epistemic::{CredalInterval, ExpandedChoice, ProbeResponse, RelativeOddsBand};
use prospector_core::models::{
    ArgumentNode, DecisionNode, DecisionStatus, DoorKind, Module, ProspectGraph, ResourceBorder,
    ScenarioTest, Seam, WorkspacePhase,
};
use prospector_core::morphology::{
    ConsistencyLayer, CrossConsistencyRule, MorphologicalDimension, MorphologicalField,
};
use prospector_core::solvers::min_kl::{LinearBeliefConstraint, solve_min_kl};
use prospector_core::solvers::outranking::{
    OrdinalCriterion, OutrankingTruth, evaluate_outranking,
};
use prospector_core::solvers::quickxplain::quickxplain;
use prospector_core::solvers::stnu::{LinkKind, TemporalLink, check_triangle_stnu};

#[test]
fn ritchey_feasibility_before_normativity_cca() {
    let field = MorphologicalField {
        dimensions: vec![
            MorphologicalDimension {
                id: "power".into(),
                label: "Power".into(),
                options: vec!["cr2032".into(), "lipo_500mah".into()],
            },
            MorphologicalDimension {
                id: "radio".into(),
                label: "Radio".into(),
                options: vec!["ble_beacon".into(), "wifi_stream".into()],
            },
        ],
        incompatibilities: vec![
            CrossConsistencyRule {
                dim_a: "power".into(),
                opt_a: "cr2032".into(),
                dim_b: "radio".into(),
                opt_b: "wifi_stream".into(),
                layer: ConsistencyLayer::Empirical,
                reason: "CR2032 internal resistance cannot sustain 250mA Wi-Fi TX.".into(),
            },
            CrossConsistencyRule {
                dim_a: "power".into(),
                opt_a: "cr2032".into(),
                dim_b: "radio".into(),
                opt_b: "ble_beacon".into(),
                layer: ConsistencyLayer::Normative,
                reason: "Marketing prefers rechargeable SKU.".into(),
            },
        ],
    };

    let empty = BTreeMap::new();
    let feas = field.propagate(&empty, false);
    assert_eq!(feas.total_formal_configurations, 4);
    assert_eq!(feas.surviving_count, 3);
    assert!(feas.brave_viable_options["power"].contains(&"cr2032".to_string()));

    let mut lock_wifi = BTreeMap::new();
    lock_wifi.insert("radio".into(), "wifi_stream".into());
    let driven = field.propagate(&lock_wifi, false);
    assert_eq!(driven.cautious_forced_options["power"], vec!["lipo_500mah"]);

    let norm = field.propagate(&empty, true);
    assert_eq!(norm.surviving_count, 2);
    assert_eq!(norm.cautious_forced_options["power"], vec!["lipo_500mah"]);
}

#[test]
fn junker_2004_quickxplain_station_wagon_example() {
    let costs = BTreeMap::from([
        ("rho1", 500),
        ("rho2", 500),
        ("rho3", 800),
        ("rho4", 500),
        ("rho5", 2600),
    ]);
    let ordered = vec!["rho3", "rho1", "rho2", "rho5", "rho4"];
    let conflict = quickxplain(&[], &ordered, &mut |sel| {
        sel.iter().map(|k| costs[k]).sum::<i32>() <= 3000
    })
    .unwrap();
    assert_eq!(conflict, vec!["rho3", "rho5"]);
}

#[test]
fn bisdorff_2004_ordinal_outranking_veto_incomparability() {
    let criteria = vec![
        OrdinalCriterion {
            id: "price".into(),
            ordinal_rank: 1,
            higher_is_better: false,
            indifference_q: 10.0,
            preference_p: 50.0,
            veto_v: Some(150.0),
        },
        OrdinalCriterion {
            id: "comfort".into(),
            ordinal_rank: 2,
            higher_is_better: true,
            indifference_q: 0.0,
            preference_p: 1.0,
            veto_v: Some(2.0),
        },
        OrdinalCriterion {
            id: "speed".into(),
            ordinal_rank: 3,
            higher_is_better: true,
            indifference_q: 0.0,
            preference_p: 1.0,
            veto_v: None,
        },
    ];
    let m1 = BTreeMap::from([
        ("price".into(), 300.0),
        ("comfort".into(), 3.0),
        ("speed".into(), 3.0),
    ]);
    let m7 = BTreeMap::from([
        ("price".into(), 150.0),
        ("comfort".into(), 1.0),
        ("speed".into(), 2.0),
    ]);
    assert_eq!(evaluate_outranking(&criteria, &m1, &m7), OutrankingTruth::False);
    assert_eq!(evaluate_outranking(&criteria, &m7, &m1), OutrankingTruth::False);
}

#[test]
fn dual_newton_min_kl_exact_quantile_and_mean_fit() {
    // 10-bin uniform prior over support x = 1..=10
    let prior = vec![1.0; 10];
    let x_vals: Vec<f64> = (1..=10).map(|i| i as f64).collect();
    let lower_half: Vec<f64> = (1..=10).map(|i| if i <= 5 { 1.0 } else { 0.0 }).collect();

    let sol = solve_min_kl(
        &prior,
        &[
            LinearBeliefConstraint {
                label: "E[X] = 7.0".into(),
                feature: x_vals.clone(),
                target: 7.0,
            },
            LinearBeliefConstraint {
                label: "P(X <= 5) = 0.25".into(),
                feature: lower_half.clone(),
                target: 0.25,
            },
        ],
        50,
        1e-10,
    )
    .unwrap();

    assert!(sol.converged);
    assert!(sol.max_residual < 1e-9);
    let mean: f64 = sol.posterior.iter().zip(&x_vals).map(|(p, x)| p * x).sum();
    let p_low: f64 = sol.posterior.iter().zip(&lower_half).map(|(p, f)| p * f).sum();
    assert!((mean - 7.0).abs() < 1e-8);
    assert!((p_low - 0.25).abs() < 1e-8);
    assert!(sol.kl_divergence_nats > 0.0);
}

#[test]
fn morris_2001_stnu_squeeze_and_conditional_wait() {
    let ac_fab = TemporalLink {
        id: "pcb_fab".into(),
        source_event: "order_pcb".into(),
        target_event: "pcb_arrives".into(),
        lower: 10.0,
        upper: 24.0,
        kind: LinkKind::Contingent,
    };
    let ab_tight = TemporalLink {
        id: "start_fw".into(),
        source_event: "order_pcb".into(),
        target_event: "bringup".into(),
        lower: 2.0,
        upper: 5.0,
        kind: LinkKind::Requirement,
    };
    let bc_tight = TemporalLink {
        id: "sync".into(),
        source_event: "bringup".into(),
        target_event: "pcb_arrives".into(),
        lower: 0.0,
        upper: 12.0,
        kind: LinkKind::Requirement,
    };
    assert!(!check_triangle_stnu(&ac_fab, &ab_tight, &bc_tight).dynamically_controllable);

    let ab_ok = TemporalLink {
        id: "prep_jig".into(),
        source_event: "order_pcb".into(),
        target_event: "lock_jig".into(),
        lower: 5.0,
        upper: 30.0,
        kind: LinkKind::Requirement,
    };
    let bc_unordered = TemporalLink {
        id: "window".into(),
        source_event: "lock_jig".into(),
        target_event: "pcb_arrives".into(),
        lower: -6.0,
        upper: 8.0,
        kind: LinkKind::Requirement,
    };
    let ctrl = check_triangle_stnu(&ac_fab, &ab_ok, &bc_unordered);
    assert!(ctrl.dynamically_controllable);
    assert!(ctrl.wait_rule.as_deref().unwrap_or("").contains("16"));
}

#[test]
fn simonian_graph_dual_compilers_and_domain_packs() {
    let domains_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../domains");
    let packs = load_domain_packs(&domains_dir).unwrap();
    assert_eq!(packs.len(), 7);
    assert!(packs["personal-introspection"].local_only_default);
    assert!(packs["habit-coaching"].local_only_default);
    assert!(packs.contains_key("travel-planning"));
    assert!(packs.contains_key("game-mechanics"));

    let graph = ProspectGraph {
        id: "hw-sensor-rev1".into(),
        title: "Environmental Sensor Node Rev 1".into(),
        domain_id: "hardware-design".into(),
        vision_statement: "2-year field sensor under $30 BOM.".into(),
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
                    rationale: "Wide temperature range".into(),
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
                purpose: "Sub-GHz telemetry.".into(),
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
     board_messages: vec![], };

    let bundle = compile_agent_bundle(&graph);
    assert_eq!(bundle.module_tasks.len(), 2);
    assert_eq!(bundle.research_spikes.len(), 1);
    assert!(bundle.border_warnings.iter().any(|w| w.contains("TAIL RISK")));

    let report = compile_human_report(&graph);
    assert!(report.contains("Li-SOCl2 achieves 24-month life"));
    assert!(report.contains("TAIL RISK"));
}
