//! Phase 1 cross-domain integration tests: one unified store / one oracle call
//! explains conflicts spanning Morphology, Resource Borders and Argumentation,
//! and the epistemic kernels (credal LP, minimax regret, BED-LLM EIG) agree with
//! their closed-form values on independently computed examples.

use std::collections::{BTreeMap, BTreeSet};

use prospector_core::morphology::{
    ConsistencyLayer, CrossConsistencyRule, MorphologicalDimension, MorphologicalField,
};
use prospector_core::solvers::constraint_store::{
    AcceptanceMode, ArgumentLabel, AttackKind, ConstraintDomain, ConstraintId, ConstraintKind,
    ConstraintStore, CostTerm, Literal,
};
use prospector_core::solvers::dsm::{Dsm, DsmEdge};
use prospector_core::solvers::eig::{
    CandidateQuestion, ElicitationConfig, Hypothesis, Observation, plan_next_probe,
};
use prospector_core::solvers::quickxplain::explain_cross_domain;
use prospector_core::epistemic::CredalInterval;
use prospector_core::models::{
    ArgumentNode, Module, ProspectGraph, ResourceBorder, Seam, WorkspacePhase,
};
use prospector_core::morphology::{ChoiceRef, MorphologyCommitments, OptionCost};
use prospector_core::solvers::stnu::{LinkKind, TemporalLink};
use prospector_core::workspace_solver::{BorderState, WorkspaceSolver, render_diagnostics};
use prospector_core::solvers::simplex::{
    LpConstraint, RegretAlternative, credal_envelope, event_mask, minimax_regret,
    probability_between,
};

fn ids(v: &[&str]) -> Vec<ConstraintId> {
    v.iter().map(|s| ConstraintId::from(*s)).collect()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Morphology (power/radio) + BOM border + a defeated supporting argument, all
/// in one store. Background = argument framework + option costs (hard facts);
/// prioritised assumptions = the user's locks, the empirical incompatibility,
/// the BOM cap, and the demand that the coin-cell choice be justified.
struct Fixture {
    store: ConstraintStore,
    background: Vec<ConstraintId>,
    prioritized: Vec<ConstraintId>,
}

fn fixture() -> Fixture {
    let mut s = ConstraintStore::new();
    s.add_variable("power", strings(&["cr2032", "lipo"])).unwrap();
    s.add_variable("radio", strings(&["ble", "wifi"])).unwrap();
    s.add_argument("claim_cr", "CR2032 lasts 24 months at -20C").unwrap();
    s.add_argument("undercut", "Passivation dip unverified at -20C").unwrap();

    let bg = ids(&["put_claim", "put_under", "atk_under_claim", "draw_bom"]);
    s.add_constraint("put_claim", "put claim", ConstraintKind::PutForward { argument: "claim_cr".into() }).unwrap();
    s.add_constraint("put_under", "put undercutter", ConstraintKind::PutForward { argument: "undercut".into() }).unwrap();
    s.add_constraint(
        "atk_under_claim",
        "undercutter defeats claim",
        ConstraintKind::Attack {
            attacker: "undercut".into(),
            target: "claim_cr".into(),
            kind: AttackKind::Undercut,
        },
    )
    .unwrap();
    s.add_constraint(
        "draw_bom",
        "option BOM costs",
        ConstraintKind::Draw {
            border: "bom".into(),
            terms: vec![
                CostTerm::on_choice(Literal::new("power", "cr2032"), 20.0, 20.0),
                CostTerm::on_choice(Literal::new("power", "lipo"), 5.0, 5.0),
                CostTerm::on_choice(Literal::new("radio", "wifi"), 20.0, 20.0),
                CostTerm::on_choice(Literal::new("radio", "ble"), 5.0, 5.0),
            ],
        },
    )
    .unwrap();

    // Priority order matters to Junker's preferred-conflict definition: put the
    // BOM cap and the justification demand first so the preferred minimal
    // conflict is the cross-domain one, not the pure morphology core.
    let pri = ids(&[
        "bom_cap_30",
        "justifies_cr",
        "lock_power_cr",
        "lock_radio_wifi",
        "nogood_cr_wifi",
    ]);
    s.add_constraint("lock_power_cr", "Lock coin cell", ConstraintKind::Assign {
        choice: Literal::new("power", "cr2032"),
    }).unwrap();
    s.add_constraint("lock_radio_wifi", "Lock Wi-Fi radio", ConstraintKind::Assign {
        choice: Literal::new("radio", "wifi"),
    }).unwrap();
    s.add_constraint(
        "nogood_cr_wifi",
        "CR2032 cannot source Wi-Fi TX bursts",
        ConstraintKind::Nogood {
            choices: vec![Literal::new("power", "cr2032"), Literal::new("radio", "wifi")],
        },
    )
    .unwrap();
    s.add_constraint(
        "bom_cap_30",
        "Unit BOM <= $30",
        ConstraintKind::BorderCap { border: "bom".into(), ceiling: 30.0, robust: false },
    )
    .unwrap();
    s.add_constraint(
        "justifies_cr",
        "Coin-cell choice justified by its (defeated) claim",
        ConstraintKind::Justifies {
            argument: "claim_cr".into(),
            choice: Literal::new("power", "cr2032"),
            mode: AcceptanceMode::Skeptical,
        },
    )
    .unwrap();

    Fixture { store: s, background: bg, prioritized: pri }
}

#[test]
fn one_call_explains_cross_domain_conflict_and_relaxations_restore_sat() {
    let f = fixture();
    let mut all = f.background.clone();
    all.extend(f.prioritized.iter().cloned());
    assert!(!f.store.is_consistent(&all), "fixture must start infeasible");

    let explanation = explain_cross_domain(
        &f.store,
        &f.background,
        &f.prioritized,
        Default::default(),
    )
    .unwrap()
    .expect("infeasible prioritised set must produce an explanation");

    assert!(explanation.cross_domain, "conflict must span domains: {:?}", explanation.domains);
    assert!(explanation.domains.contains(&ConstraintDomain::Morphology));
    assert!(
        explanation.domains.contains(&ConstraintDomain::ResourceBorder)
            || explanation.domains.contains(&ConstraintDomain::Argumentation),
        "conflict must touch BOM or argumentation too: {:?}",
        explanation.domains
    );

    // The reported conflict is subset-minimal against the background: dropping
    // any single member restores consistency.
    let conflict_ids: Vec<ConstraintId> =
        explanation.conflict.iter().map(|m| m.id.clone()).collect();
    assert!(!conflict_ids.is_empty());
    for dropped in &conflict_ids {
        let mut probe = f.background.clone();
        probe.extend(conflict_ids.iter().filter(|id| *id != dropped).cloned());
        assert!(
            f.store.is_consistent(&probe),
            "removing {dropped} from the conflict should restore consistency"
        );
    }

    // Every proposed relaxation (preferred + alternatives) really restores SAT
    // when dropped from the full prioritised set.
    let mut relaxations: Vec<Vec<ConstraintId>> = vec![explanation
        .preferred_relaxation
        .iter()
        .map(|m| m.id.clone())
        .collect()];
    for alt in &explanation.alternative_relaxations {
        relaxations.push(alt.iter().map(|m| m.id.clone()).collect());
    }
    assert!(!relaxations[0].is_empty(), "an infeasible set needs a non-empty relaxation");
    for relaxation in &relaxations {
        let drop: BTreeSet<&ConstraintId> = relaxation.iter().collect();
        let mut probe = f.background.clone();
        probe.extend(
            f.prioritized
                .iter()
                .filter(|id| !drop.contains(id))
                .cloned(),
        );
        assert!(
            f.store.is_consistent(&probe),
            "dropping relaxation {relaxation:?} should restore consistency"
        );
    }
}

#[test]
fn store_brave_cautious_and_labelled_argument_match_morphology_field() {
    let f = fixture();

    // Argument side: the undercutter is IN, the coin-cell claim is OUT.
    let labelling = f.store.argument_labelling(&f.background).unwrap();
    assert_eq!(labelling.statuses["undercut"].label, ArgumentLabel::In);
    assert_eq!(labelling.statuses["claim_cr"].label, ArgumentLabel::Out);
    assert!(!labelling.statuses["claim_cr"].credulously_accepted);

    // Morphology side: store consequences under the background + empirical
    // nogood must agree with the standalone Ritchey MorphologicalField.
    let field = MorphologicalField {
        dimensions: vec![
            MorphologicalDimension {
                id: "power".into(),
                label: "Power".into(),
                options: strings(&["cr2032", "lipo"]),
            },
            MorphologicalDimension {
                id: "radio".into(),
                label: "Radio".into(),
                options: strings(&["ble", "wifi"]),
            },
        ],
        incompatibilities: vec![CrossConsistencyRule {
            dim_a: "power".into(),
            opt_a: "cr2032".into(),
            dim_b: "radio".into(),
            opt_b: "wifi".into(),
            layer: ConsistencyLayer::Empirical,
            reason: "CR2032 cannot source Wi-Fi TX".into(),
        }],
    };
    let ritchey = field.propagate(&BTreeMap::new(), false);
    let mut probe = f.background.clone();
    probe.push("nogood_cr_wifi".into());
    let consequences = f.store.consequences(&probe).unwrap();
    assert!(consequences.satisfiable);
    assert_eq!(consequences.brave, ritchey.brave_viable_options);
    assert_eq!(consequences.cautious, ritchey.cautious_forced_options);
    assert_eq!(ritchey.surviving_count, 3);

    // Locking Wi-Fi forces the LiPo in both engines (SBCE cautious propagation).
    let mut locked = BTreeMap::new();
    locked.insert("radio".to_string(), "wifi".to_string());
    let driven = field.propagate(&locked, false);
    assert_eq!(driven.cautious_forced_options["power"], vec!["lipo".to_string()]);

    // Border optimum under background+nogood: lipo+ble = $10.
    let opt = f
        .store
        .min_border_usage(&probe, "bom")
        .unwrap()
        .expect("background+nogood is satisfiable");
    assert!((opt.min_lower - 10.0).abs() < 1e-9);
    assert_eq!(opt.assignment["power"], "lipo");
    assert_eq!(opt.assignment["radio"], "ble");
}

#[test]
fn credal_envelope_and_minimax_regret_match_closed_forms() {
    // Atoms {A, B, C} with P({A,B}) >= 0.8  =>  P(C) in [0, 0.2].
    let not_c = event_mask(3, &[0, 1]);
    let only_c = event_mask(3, &[2]);
    let cons = vec![LpConstraint::ge(not_c.clone(), 0.8)];
    let env = credal_envelope(3, &cons, &only_c).unwrap();
    assert!(env.lower.abs() < 1e-9, "{env:?}");
    assert!((env.upper - 0.2).abs() < 1e-9, "{env:?}");
    assert!((env.lower_witness.iter().sum::<f64>() - 1.0).abs() < 1e-9);

    // Balanced alternative C is the minimax-regret pick under w1 + w2 = 1.
    let alts = vec![
        RegretAlternative { id: "a".into(), features: vec![1.0, 0.0] },
        RegretAlternative { id: "b".into(), features: vec![0.0, 1.0] },
        RegretAlternative { id: "c".into(), features: vec![0.4, 0.4] },
    ];
    let w = vec![LpConstraint::eq(vec![1.0, 1.0], 1.0)];
    let r = minimax_regret(&alts, &w).unwrap();
    assert_eq!(r.recommended, "c");
    assert!((r.minimax_regret - 0.6).abs() < 1e-9, "{r:?}");
    let ra = r.regrets.iter().find(|x| x.id == "a").unwrap();
    assert!((ra.max_regret - 1.0).abs() < 1e-9);
    assert_eq!(ra.adversary, "b");

    // Tighter probability band narrows the envelope.
    let tight = probability_between(&not_c, 0.9, 0.95);
    let env2 = credal_envelope(3, &tight, &only_c).unwrap();
    assert!((env2.upper - 0.1).abs() < 1e-9, "{env2:?}");
}

#[test]
fn bed_llm_probe_selection_halts_when_plans_converge() {
    let model = |pairs: &[(&str, &str)]| -> BTreeMap<String, BTreeMap<String, f64>> {
        pairs
            .iter()
            .map(|(q, a)| (q.to_string(), BTreeMap::from([(a.to_string(), 1.0)])))
            .collect()
    };
    let hyp = |id: &str, plan: &str, pairs: &[(&str, &str)]| Hypothesis {
        id: id.into(),
        prior: 1.0,
        answer_model: model(pairs),
        winning_plan: plan.into(),
    };
    let hyps = vec![
        hyp("h1", "lora", &[("q_split", "yes"), ("q_irrelevant", "red")]),
        hyp("h2", "lora", &[("q_split", "yes"), ("q_irrelevant", "blue")]),
        hyp("h3", "ble", &[("q_split", "no"), ("q_irrelevant", "red")]),
        hyp("h4", "ble", &[("q_split", "no"), ("q_irrelevant", "blue")]),
    ];
    let questions = vec![
        CandidateQuestion { id: "q_irrelevant".into(), cost: 1.0 },
        CandidateQuestion { id: "q_split".into(), cost: 1.0 },
    ];
    let step = plan_next_probe(&hyps, &questions, &[], ElicitationConfig::default()).unwrap();
    assert!(!step.stopping.halt);
    assert_eq!(step.recommended.as_deref(), Some("q_split"));

    let history = vec![Observation {
        question_id: "q_split".into(),
        answer: "no".into(),
    }];
    let step = plan_next_probe(&hyps, &questions, &history, ElicitationConfig::default()).unwrap();
    assert!(step.stopping.halt, "both BLE hypotheses agree on the plan");
    assert_eq!(step.recommended, None);
    assert_eq!(step.surviving.len(), 2);
}

#[test]
fn dsm_tarjan_clusters_match_store_scenario_shapes() {
    // Same power<->rf<->compute shape as the hardware demo, expressed as a DSM:
    // a hidden cycle across three nominally separate modules, one seam out.
    let edge = |from: &str, to: &str, weight: f64| DsmEdge {
        from: from.into(),
        to: to.into(),
        weight,
        label: String::new(),
    };
    let dsm = Dsm {
        nodes: strings(&["power", "rf", "compute", "enclosure"]),
        edges: vec![
            edge("power", "rf", 2.0),
            edge("rf", "power", 2.0),
            edge("rf", "compute", 1.0),
            edge("compute", "rf", 3.0),
            edge("compute", "enclosure", 1.0),
        ],
    };
    let a = dsm.analyze();
    let cyclic: Vec<_> = a.cyclic_clusters().collect();
    assert_eq!(cyclic.len(), 1);
    let mut members = cyclic[0].members.clone();
    members.sort();
    assert_eq!(members, strings(&["compute", "power", "rf"]));
    assert!((cyclic[0].internal_weight - 8.0).abs() < 1e-9);
    assert!((cyclic[0].outbound_weight - 1.0).abs() < 1e-9);
    assert!((a.coupling.cyclic_weight - 8.0).abs() < 1e-9);
    assert!((a.coupling.acyclic_seam_weight - 1.0).abs() < 1e-9);
    assert_eq!(a.tear_sets.len(), 1);
    // The recommended sequence still lists every module exactly once.
    let mut seq = a.sequence.clone();
    seq.sort();
    assert_eq!(seq, strings(&["compute", "enclosure", "power", "rf"]));
}

// ---------------------------------------------------------------------------
// End-to-end WorkspaceSolver facade tests (public API, through ProspectGraph).
// ---------------------------------------------------------------------------

fn workspace_graph(ceiling: f64, defeated_argument: bool, cyclic_seams: bool) -> ProspectGraph {
    let dim = |id: &str, opts: &[&str]| MorphologicalDimension {
        id: id.into(),
        label: id.into(),
        options: opts.iter().map(|s| s.to_string()).collect(),
    };
    let cost = |d: &str, o: &str, c: f64| OptionCost {
        dimension: d.into(),
        option: o.into(),
        border_id: "bom".into(),
        lower: c,
        upper: c + 0.5,
    };
    let module = |id: &str, draw: f64, arguments: Vec<ArgumentNode>| Module {
        id: id.into(),
        name: id.into(),
        purpose: String::new(),
        aggregate_summary: String::new(),
        phase: WorkspacePhase::PossibilitySpace,
        decisions: vec![],
        arguments,
        resource_draws: BTreeMap::from([(
            "bom".to_string(),
            CredalInterval::new(draw, draw + 1.0, "USD").unwrap(),
        )]), parent_ideas: vec![], 
    };
    let arguments = if defeated_argument {
        // The undercutter names a known argument id, so it is a real
        // (put-forward) defeater, unlike a free-text open challenge.
        vec![
            ArgumentNode {
                id: "a_lipo".into(),
                claim: "LiPo works".into(),
                grounds: vec![],
                warrant: String::new(),
                rebutters: vec![],
                undercutters: vec!["a_lipo_challenge".into()],
                supports: vec![ChoiceRef {
                    dimension: "cell".into(),
                    option: "lipo".into(),
                }],
            },
            ArgumentNode {
                id: "a_lipo_challenge".into(),
                claim: "LiPo cannot charge below 0C".into(),
                grounds: vec![],
                warrant: String::new(),
                rebutters: vec![],
                undercutters: vec![],
                supports: vec![],
            },
        ]
    } else {
        vec![]
    };
    let mut seams = vec![Seam {
        id: "s1".into(),
        source_module_id: "power".into(),
        target_module_id: "rf".into(),
        interface_contract: String::new(),
        coupling_strength: "strong".into(),
        unresolved_tension: None,
    }];
    if cyclic_seams {
        seams.push(Seam {
            id: "s2".into(),
            source_module_id: "rf".into(),
            target_module_id: "power".into(),
            interface_contract: String::new(),
            coupling_strength: "weak".into(),
            unresolved_tension: None,
        });
    }
    ProspectGraph {
        id: "ws-e2e".into(),
        title: "Workspace e2e".into(),
        domain_id: "general".into(),
        vision_statement: String::new(),
        non_goals: vec![],
        phase: WorkspacePhase::PossibilitySpace,
        modules: vec![module("power", 10.0, arguments), module("rf", 14.0, vec![])],
        seams,
        resource_borders: vec![ResourceBorder { provisional: false,
            id: "bom".into(),
            label: "BOM".into(),
            ceiling,
            unit: "USD".into(),
            hard_limit: true,
            stretch_ceiling: None,
        }],
        morphology: Some(MorphologicalField {
            dimensions: vec![
                dim("cell", &["lisocl2", "lipo", "coin"]),
                dim("radio", &["lora", "ble"]),
            ],
            incompatibilities: vec![CrossConsistencyRule {
                dim_a: "cell".into(),
                opt_a: "coin".into(),
                dim_b: "radio".into(),
                opt_b: "lora".into(),
                layer: ConsistencyLayer::Empirical,
                reason: "coin cell cannot source LoRa TX".into(),
            }],
        }),
        morphology_commitments: MorphologyCommitments {
            locked: BTreeMap::from([("radio".to_string(), "lora".to_string())]),
            nogoods: vec![],
            option_costs: vec![
                cost("cell", "lisocl2", 2.5),
                cost("cell", "lipo", 1.0),
                cost("cell", "coin", 0.2),
                cost("radio", "lora", 4.0),
                cost("radio", "ble", 1.5),
            ],
        },
        temporal_links: vec![
            TemporalLink {
                id: "fab".into(),
                source_event: "order".into(),
                target_event: "arrive".into(),
                lower: 10.0,
                upper: 24.0,
                kind: LinkKind::Contingent,
            },
            TemporalLink {
                id: "jig".into(),
                source_event: "order".into(),
                target_event: "jig".into(),
                lower: 5.0,
                upper: 30.0,
                kind: LinkKind::Requirement,
            },
            TemporalLink {
                id: "sync".into(),
                source_event: "jig".into(),
                target_event: "arrive".into(),
                lower: -6.0,
                upper: 8.0,
                kind: LinkKind::Requirement,
            },
        ],
        scenarios: vec![],
        probe_history: vec![], ordered_checks: vec![], declined_border_ids: Default::default(), board_nodes: vec![], board_edges: vec![], board_initialized: false, board_synced_sources: Default::default(), board_synced_states: Default::default(), 
     board_messages: vec![], }
}

#[test]
fn workspace_solver_reports_cross_domain_conflict_dsm_cycle_and_wait_rule() {
    let graph = workspace_graph(30.0, true, true);
    let d = WorkspaceSolver::new().analyze(&graph);

    assert_eq!(d.workspace_id, "ws-e2e");
    assert!(!d.feasible);
    assert!(d.background_consistent);
    assert!(!d.conflicts.is_empty());
    let first = &d.conflicts[0];
    assert!(first.cross_domain, "{first:?}");
    for dom in [
        ConstraintDomain::Morphology,
        ConstraintDomain::ResourceBorder,
        ConstraintDomain::Argumentation,
    ] {
        assert!(first.domains.contains(&dom), "missing {dom:?} in {:?}", first.domains);
    }
    assert!(!d.preferred_relaxation.is_empty());

    let survival = d.morphology.as_ref().expect("morphology survival report");
    assert_eq!(survival.total_formal_configurations, 6);
    assert_eq!(survival.feasibility_surviving, 5);
    assert_eq!(survival.cautious["cell"], vec!["lipo".to_string()]);

    let defeated = d
        .arguments
        .iter()
        .find(|a| a.id == "a_lipo")
        .expect("defeated argument reported");
    assert_eq!(defeated.label, ArgumentLabel::Out);
    assert!(!defeated.defeaters.is_empty());

    assert_eq!(d.dsm.cyclic_clusters().count(), 1, "power<->rf hidden cycle");
    let temporal = d.temporal.as_ref().expect("STNU report");
    assert!(temporal.dynamically_controllable);
    assert_eq!(temporal.wait_rules.len(), 1);
    assert!((temporal.wait_rules[0].wait - 16.0).abs() < 1e-9);
    assert!(d.resource_borders[0].state != BorderState::Within);
    assert!(!d.is_healthy());

    let rendered = render_diagnostics(&d);
    assert!(rendered.contains("CROSS-DOMAIN"));
    assert!(rendered.contains("WAIT"));
}

#[test]
fn workspace_solver_healthy_workspace_has_no_conflicts() {
    let graph = workspace_graph(40.0, false, false);
    let d = WorkspaceSolver::new().analyze(&graph);
    assert!(d.feasible, "{:?}", d.conflicts);
    assert!(d.conflicts.is_empty());
    assert!(d.preferred_relaxation.is_empty());
    assert_eq!(d.resource_borders[0].state, BorderState::Within);
    assert_eq!(d.dsm.cyclic_clusters().count(), 0);
    assert!(d.is_healthy(), "{:?}", d.issues);
}

#[test]
fn workspace_solver_surfaces_squeezed_stnu_schedule() {
    let mut graph = workspace_graph(40.0, false, false);
    // Tighten the requirement window so the contingent fab link is squeezed
    // (the Morris triangular squeeze, exercised through the full facade).
    graph.temporal_links[1].lower = 2.0;
    graph.temporal_links[1].upper = 5.0;
    graph.temporal_links[2].lower = 0.0;
    graph.temporal_links[2].upper = 12.0;
    let d = WorkspaceSolver::new().analyze(&graph);
    let temporal = d.temporal.as_ref().expect("STNU report");
    assert!(!temporal.dynamically_controllable);
    assert!(
        temporal.negative_cycle.is_some() || !temporal.squeezed_contingencies.is_empty(),
        "{temporal:?}"
    );
    assert!(!d.is_healthy(), "{:?}", d.issues);
}

// ---------------------------------------------------------------------------
// Red-team regression tests (P0/P1/P2 findings from the Opus review).
// ---------------------------------------------------------------------------

fn minimal_border_graph(
    options: &[&str],
    costs: &[(&str, f64, f64)],
    ceiling: f64,
    hard_limit: bool,
    stretch_ceiling: Option<f64>,
) -> ProspectGraph {
    let mut g = workspace_graph(ceiling, false, false);
    g.modules[0].resource_draws.clear();
    g.modules[1].resource_draws.clear();
    g.morphology = Some(MorphologicalField {
        dimensions: vec![MorphologicalDimension {
            id: "opt".into(),
            label: "Option".into(),
            options: options.iter().map(|s| s.to_string()).collect(),
        }],
        incompatibilities: vec![],
    });
    g.resource_borders[0].hard_limit = hard_limit;
    g.resource_borders[0].stretch_ceiling = stretch_ceiling;
    g.morphology_commitments.locked.clear();
    g.morphology_commitments.option_costs = costs
        .iter()
        .map(|(opt, lo, hi)| OptionCost {
            dimension: "opt".into(),
            option: opt.to_string(),
            border_id: "bom".into(),
            lower: *lo,
            upper: *hi,
        })
        .collect();
    g
}

#[test]
fn ghost_references_surface_as_issues_and_mark_infeasible() {
    let mut g = workspace_graph(40.0, false, false);
    g.morphology_commitments
        .locked
        .insert("ghost_dim".into(), "x".into());
    g.morphology_commitments
        .locked
        .insert("radio".into(), "zigbee".into());
    g.morphology_commitments.option_costs.push(OptionCost {
        dimension: "radio".into(),
        option: "zigbee".into(),
        border_id: "bom".into(),
        lower: 1.0,
        upper: 1.0,
    });
    if let Some(field) = &mut g.morphology {
        field.incompatibilities.push(CrossConsistencyRule {
            dim_a: "nope".into(),
            opt_a: "a".into(),
            dim_b: "radio".into(),
            opt_b: "ble".into(),
            layer: ConsistencyLayer::Empirical,
            reason: "ghost rule".into(),
        });
    }
    g.modules[0].arguments.push(ArgumentNode {
        id: "a_ghost".into(),
        claim: "supports a ghost option".into(),
        grounds: vec![],
        warrant: String::new(),
        rebutters: vec![],
        undercutters: vec![],
        supports: vec![ChoiceRef {
            dimension: "ghost_dim".into(),
            option: "zzz".into(),
        }],
    });
    g.seams.push(Seam {
        id: "s_ghost".into(),
        source_module_id: "power".into(),
        target_module_id: "ghost_mod".into(),
        interface_contract: String::new(),
        coupling_strength: "weak".into(),
        unresolved_tension: None,
    });

    let d = WorkspaceSolver::new().analyze(&g);
    assert!(!d.feasible, "invalid model must not report feasible: {d:?}");
    assert!(!d.is_healthy());
    assert!(!d.model_warnings.is_empty());
    for needle in ["ghost_dim", "zigbee", "nope", "ghost_mod"] {
        assert!(
            d.issues.iter().any(|i| i.contains(needle)),
            "issue mentioning {needle} missing: {:?}",
            d.issues
        );
    }
}

#[test]
fn free_text_challenge_is_open_not_a_permanent_defeat() {
    let mut g = workspace_graph(40.0, false, false);
    g.modules[0].arguments.push(ArgumentNode {
        id: "a_free".into(),
        claim: "Hybrid capacitor is fine".into(),
        grounds: vec!["bench test".into()],
        warrant: String::new(),
        rebutters: vec![],
        undercutters: vec!["Verify leakage at 60C".into()],
        supports: vec![ChoiceRef {
            dimension: "cell".into(),
            option: "lipo".into(),
        }],
    });
    let d = WorkspaceSolver::new().analyze(&g);
    let a = d
        .arguments
        .iter()
        .find(|a| a.id == "a_free")
        .expect("a_free reported");
    assert_eq!(a.label, ArgumentLabel::In);
    assert_eq!(a.open_challenges, vec!["Verify leakage at 60C".to_string()]);
    assert!(!a.defeaters.iter().any(|x| x.contains('~')), "{a:?}");
    assert!(d.feasible, "open challenge alone must not prune the choice: {:?}", d.issues);
    assert!(d
        .issues
        .iter()
        .any(|i| i.contains("unverified free-text")));
}

#[test]
fn tail_risk_uses_robust_upper_feasibility_not_cheapest_lower_config() {
    // x fits optimistically (10 <= 20) but not at its upper bound (40);
    // y fits at its upper bound (12 <= 20), so the border is Within.
    let g = minimal_border_graph(&["x", "y"], &[("x", 10.0, 40.0), ("y", 11.0, 12.0)], 20.0, true, None);
    let d = WorkspaceSolver::new().analyze(&g);
    assert!(d.feasible, "{:?}", d.issues);
    assert_eq!(d.resource_borders[0].state, BorderState::Within);
    assert_eq!(d.resource_borders[0].min_feasible_upper, Some(12.0));

    // Only x available: no configuration fits at its upper bound -> TailRisk.
    let g2 = minimal_border_graph(&["x"], &[("x", 10.0, 40.0)], 20.0, true, None);
    let d2 = WorkspaceSolver::new().analyze(&g2);
    assert_eq!(d2.resource_borders[0].state, BorderState::TailRisk);
}

#[test]
fn elastic_border_enforces_stretch_ceiling_and_reports_stretch() {
    // Draw 12 > base ceiling 10 but <= stretch 15: feasible, state Stretch.
    let g = minimal_border_graph(&["x"], &[("x", 12.0, 13.0)], 10.0, false, Some(15.0));
    let d = WorkspaceSolver::new().analyze(&g);
    assert!(d.feasible, "{:?}", d.issues);
    assert_eq!(d.resource_borders[0].state, BorderState::Stretch);
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);

    // Beyond the stretch ceiling the elastic border really binds.
    let g2 = minimal_border_graph(&["x"], &[("x", 16.0, 17.0)], 10.0, false, Some(15.0));
    let d2 = WorkspaceSolver::new().analyze(&g2);
    assert!(!d2.feasible);
    assert_eq!(d2.resource_borders[0].state, BorderState::Overrun);
}

#[test]
fn inverted_or_non_finite_draws_are_flagged_never_within() {
    let mut g = workspace_graph(40.0, false, false);
    // Deliberately inverted interval, bypassing CredalInterval::new.
    g.modules[0].resource_draws.insert(
        "bom".into(),
        CredalInterval {
            lower: 50.0,
            upper: 5.0,
            median: None,
            unit: "USD".into(),
            provenance: "redteam".into(),
        },
    );
    g.morphology_commitments.option_costs.push(OptionCost {
        dimension: "cell".into(),
        option: "lipo".into(),
        border_id: "bom".into(),
        lower: f64::NAN,
        upper: 1.0,
    });
    let d = WorkspaceSolver::new().analyze(&g);
    assert!(!d.feasible);
    assert!(d.issues.iter().any(|i| i.contains("Invalid draw on border")), "{:?}", d.issues);
    assert!(d.issues.iter().any(|i| i.contains("Invalid option cost")), "{:?}", d.issues);
    assert_eq!(d.resource_borders[0].state, BorderState::Undetermined);
}

#[test]
fn duplicate_and_empty_model_ids_are_flagged() {
    let mut g = workspace_graph(40.0, false, false);
    let dup_module = g.modules[0].clone();
    g.modules.push(dup_module);
    if let Some(field) = &mut g.morphology {
        field.dimensions.push(MorphologicalDimension {
            id: "cell".into(),
            label: "duplicate".into(),
            options: vec!["lisocl2".into()],
        });
        field.dimensions.push(MorphologicalDimension {
            id: "empty_dim".into(),
            label: "empty".into(),
            options: vec![],
        });
    }
    let d = WorkspaceSolver::new().analyze(&g);
    assert!(!d.feasible);
    assert!(d.issues.iter().any(|i| i.contains("Duplicate module")), "{:?}", d.issues);
    assert!(d.model_warnings.iter().any(|w| w.contains("cell")), "{:?}", d.model_warnings);
}

#[test]
fn non_finite_temporal_link_is_rejected_and_marks_infeasible() {
    let mut g = workspace_graph(40.0, false, false);
    g.temporal_links[0].upper = f64::INFINITY;
    let d = WorkspaceSolver::new().analyze(&g);
    assert!(!d.feasible);
    assert!(d.issues.iter().any(|i| i.contains("non-finite")), "{:?}", d.issues);
}

#[test]
fn large_morphology_fields_analyze_in_milliseconds() {
    use std::time::Instant;

    // 25 dimensions x 3 options, no rules: 3^25 formal configurations.
    let mut g = workspace_graph(30.0, false, false);
    g.modules.clear();
    g.seams.clear();
    g.resource_borders.clear();
    g.temporal_links.clear();
    g.morphology = Some(MorphologicalField {
        dimensions: (0..25)
            .map(|i| MorphologicalDimension {
                id: format!("d{i}"),
                label: format!("D{i}"),
                options: strings(&["a", "b", "c"]),
            })
            .collect(),
        incompatibilities: vec![],
    });
    g.morphology_commitments = MorphologyCommitments::default();
    let started = Instant::now();
    let d = WorkspaceSolver::new().analyze(&g);
    let elapsed = started.elapsed();
    assert!(elapsed.as_millis() < 50, "25x3 analyze took {elapsed:?}");
    let m = d.morphology.expect("morphology report");
    assert_eq!(m.total_formal_configurations, 3usize.pow(25));
    assert_eq!(m.feasibility_surviving, 3usize.pow(25));
    assert!(!m.feasibility_count_capped);
    assert_eq!(m.brave["d0"].len(), 3);

    // 40 binary dimensions, all locked to "a".
    let mut g2 = workspace_graph(30.0, false, false);
    g2.modules.clear();
    g2.seams.clear();
    g2.resource_borders.clear();
    g2.temporal_links.clear();
    g2.morphology = Some(MorphologicalField {
        dimensions: (0..40)
            .map(|i| MorphologicalDimension {
                id: format!("d{i}"),
                label: format!("D{i}"),
                options: strings(&["a", "b"]),
            })
            .collect(),
        incompatibilities: vec![],
    });
    g2.morphology_commitments = MorphologyCommitments {
        locked: (0..40).map(|i| (format!("d{i}"), "a".to_string())).collect(),
        nogoods: vec![],
        option_costs: vec![],
    };
    let started = Instant::now();
    let d2 = WorkspaceSolver::new().analyze(&g2);
    let elapsed = started.elapsed();
    assert!(elapsed.as_millis() < 50, "40x2 locked analyze took {elapsed:?}");
    let m2 = d2.morphology.expect("morphology report");
    // Feasibility census is the unlocked Ritchey count (exact via components);
    // the locks bite through the store brave/cautious sets instead.
    assert_eq!(m2.feasibility_surviving, 2usize.pow(40));
    assert_eq!(m2.cautious["d39"], vec!["a".to_string()]);
    assert_eq!(m2.brave["d0"], vec!["a".to_string()]);
}

#[test]
fn prospect_graph_schema_covers_phase1_fields() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/prospect-graph.schema.json");
    let text = std::fs::read_to_string(&path).expect("schema file readable");
    for needle in [
        "morphology_commitments",
        "supports",
        "option_costs",
        "nogoods",
        "MorphologyCommitments",
        "OptionCost",
        "ChoiceRef",
        "NaryIncompatibility",
    ] {
        assert!(text.contains(needle), "schema missing {needle}");
    }
}

#[test]
fn mutual_and_duplicate_rebutters_do_not_declare_attacks_twice() {
    fn arg(id: &str, rebutters: &[&str]) -> ArgumentNode {
        ArgumentNode {
            id: id.into(),
            claim: format!("claim {id}"),
            grounds: vec![],
            warrant: String::new(),
            rebutters: rebutters.iter().map(|s| s.to_string()).collect(),
            undercutters: vec![],
            supports: vec![],
        }
    }

    // Normal authoring: x lists y as a rebutter AND y lists x. Rebuttal is
    // compiled symmetrically, so each directed attack would be declared
    // twice without edge deduplication.
    let mut g = workspace_graph(40.0, false, false);
    g.modules[0].arguments = vec![arg("x", &["y"]), arg("y", &["x"])];
    let d = WorkspaceSolver::new().analyze(&g);
    assert!(d.model_warnings.is_empty(), "{:?}", d.model_warnings);
    assert!(d.feasible, "{:?}", d.issues);
    assert!(d.issues.is_empty(), "{:?}", d.issues);
    for id in ["x", "y"] {
        let a = d.arguments.iter().find(|a| a.id == id).expect("arg reported");
        assert_eq!(a.label, ArgumentLabel::Undec, "{a:?}");
        assert!(a.credulously_accepted, "{a:?}");
    }

    // Duplicate entries: ["y", "y"] must compile to one rebuttal edge pair.
    let mut g2 = workspace_graph(40.0, false, false);
    g2.modules[0].arguments = vec![arg("x", &["y", "y"]), arg("y", &[])];
    let d2 = WorkspaceSolver::new().analyze(&g2);
    assert!(d2.model_warnings.is_empty(), "{:?}", d2.model_warnings);
    assert!(d2.feasible, "{:?}", d2.issues);
    assert!(d2.issues.is_empty(), "{:?}", d2.issues);
    assert!(
        !d2.issues
            .iter()
            .any(|i| i.contains("already declared")),
        "{:?}",
        d2.issues
    );
}
