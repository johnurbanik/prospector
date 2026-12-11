"""Unit tests verifying Prospector's literature-grounded neuro-symbolic core."""

import unittest

from prospector.compilers import compile_agent_bundle, compile_human_report
from prospector.domains import load_domain_packs
from prospector.epistemic import CredalInterval, ExpandedChoice, ProbeResponse
from prospector.models import (
    ArgumentNode,
    DecisionNode,
    DecisionStatus,
    Module,
    ProspectGraph,
    ResourceBorder,
    ScenarioTest,
    Seam,
)
from prospector.morphology import (
    ConsistencyLayer,
    CrossConsistencyRule,
    MorphologicalDimension,
    MorphologicalField,
)
from prospector.solvers.outranking import OrdinalCriterion, OutrankingTruth, evaluate_outranking
from prospector.solvers.quickxplain import quickxplain
from prospector.solvers.stnu import LinkKind, TemporalLink, check_triangle_stnu


class TestCoreSpine(unittest.TestCase):
    def test_ritchey_feasibility_before_normativity_cca(self) -> None:
        field = MorphologicalField(
            dimensions=[
                MorphologicalDimension(id="power", label="Power", options=["cr2032", "lipo_500mah"]),
                MorphologicalDimension(id="radio", label="Radio", options=["ble_beacon", "wifi_stream"]),
            ],
            incompatibilities=[
                CrossConsistencyRule(
                    dim_a="power",
                    opt_a="cr2032",
                    dim_b="radio",
                    opt_b="wifi_stream",
                    layer=ConsistencyLayer.EMPIRICAL,
                    reason="CR2032 internal resistance cannot sustain 250mA Wi-Fi TX.",
                ),
                CrossConsistencyRule(
                    dim_a="power",
                    opt_a="cr2032",
                    dim_b="radio",
                    opt_b="ble_beacon",
                    layer=ConsistencyLayer.NORMATIVE,
                    reason="Marketing prefers rechargeable SKU.",
                ),
            ],
        )
        # Stage 1 (Ritchey's Rule): Normative excluded => cr2032 + ble_beacon survives!
        feas = field.propagate(include_normative=False)
        self.assertEqual(feas.total_formal_configurations, 4)
        self.assertEqual(feas.surviving_count, 3)
        self.assertIn("cr2032", feas.brave_viable_options["power"])

        # Locking wifi_stream forces lipo_500mah cautiously
        driven = field.propagate(locked_drivers={"radio": "wifi_stream"}, include_normative=False)
        self.assertEqual(driven.cautious_forced_options["power"], ["lipo_500mah"])

        # Stage 2: Normative included => cr2032 eliminated entirely
        norm = field.propagate(include_normative=True)
        self.assertEqual(norm.surviving_count, 2)
        self.assertEqual(norm.cautious_forced_options["power"], ["lipo_500mah"])

    def test_junker_2004_quickxplain_station_wagon_example(self) -> None:
        # Exact Example 1 / Table 3 from Junker (AAAI 2004, pp. 167-168):
        # Budget <= 3000; preference order: rho3 < rho1 < rho2 < rho5 < rho4
        costs = {"rho1": 500, "rho2": 500, "rho3": 800, "rho4": 500, "rho5": 2600}
        ordered_reqs = ["rho3", "rho1", "rho2", "rho5", "rho4"]

        def within_budget(selected: list[str]) -> bool:
            return sum(costs[item] for item in selected) <= 3000

        conflict = quickxplain([], ordered_reqs, within_budget)
        # Must find preferred minimal conflict {rho3, rho5} (800 + 2600 = 3400 > 3000), NOT {rho4, rho5}
        self.assertEqual(conflict, ["rho3", "rho5"])

    def test_bisdorff_2004_ordinal_outranking_and_veto_incomparability(self) -> None:
        # From Bisdorff (2004, Table 1, pp. 3-5): Price (rank 1, lower better, q=10, p=50, v=150),
        # Comfort (rank 2, q=0, p=1, v=2), Speed (rank 3), Design (rank 3)
        criteria = [
            OrdinalCriterion(
                id="price", ordinal_rank=1, higher_is_better=False,
                indifference_q=10, preference_p=50, veto_v=150,
            ),
            OrdinalCriterion(
                id="comfort", ordinal_rank=2, higher_is_better=True,
                indifference_q=0, preference_p=1, veto_v=2,
            ),
            OrdinalCriterion(id="speed", ordinal_rank=3, indifference_q=0, preference_p=1),
            OrdinalCriterion(id="design", ordinal_rank=3, indifference_q=0, preference_p=1),
        ]
        m1 = {"price": 300, "comfort": 3, "speed": 3, "design": 3}
        m7 = {"price": 150, "comfort": 1, "speed": 2, "design": 2}
        # m1 vs m7: Price diff triggers veto against m1; Comfort diff triggers veto against m7 => incomparable!
        self.assertEqual(evaluate_outranking(criteria, m1, m7), OutrankingTruth.FALSE)
        self.assertEqual(evaluate_outranking(criteria, m7, m1), OutrankingTruth.FALSE)

    def test_morris_2001_stnu_squeezed_link_and_conditional_wait(self) -> None:
        # Contingent PCB fab spin A -> C takes [10, 24] days
        ac_fab = TemporalLink(
            id="pcb_fab", source_event="order_pcb", target_event="pcb_arrives",
            lower=10, upper=24, kind=LinkKind.CONTINGENT,
        )
        # Squeezed plan requiring B in [2, 5] and C - B in [0, 12] => max A->C = 17 < 24!
        ab_tight = TemporalLink(id="start_fw", source_event="order_pcb", target_event="bringup", lower=2, upper=5)
        bc_tight = TemporalLink(id="sync", source_event="bringup", target_event="pcb_arrives", lower=0, upper=12)
        squeezed = check_triangle_stnu(ac_fab, ab_tight, bc_tight)
        self.assertFalse(squeezed.dynamically_controllable)

        # Unordered controllable plan: A -> B in [5, 30], B -> C in [-6, 8] => wait until C or day 24 - 8 = 16
        ab_ok = TemporalLink(id="prep_jig", source_event="order_pcb", target_event="lock_jig", lower=5, upper=30)
        bc_unordered = TemporalLink(id="window", source_event="lock_jig", target_event="pcb_arrives", lower=-6, upper=8)
        ctrl = check_triangle_stnu(ac_fab, ab_ok, bc_unordered)
        self.assertTrue(ctrl.dynamically_controllable)
        self.assertIsNotNone(ctrl.wait_rule)
        self.assertIn("16", ctrl.wait_rule or "")

    def test_simonian_graph_dual_compilers_and_domain_packs(self) -> None:
        packs = load_domain_packs()
        self.assertEqual(
            set(packs.keys()),
            {"hardware-design", "personal-introspection", "presentation-decks", "research"},
        )
        self.assertTrue(packs["personal-introspection"].local_only_default)

        graph = ProspectGraph(
            id="hw-sensor-rev1",
            title="Environmental Sensor Node Rev 1",
            domain_id="hardware-design",
            vision_statement="2-year field sensor under $30 BOM.",
            non_goals=["No cellular modem in Rev 1"],
            resource_borders=[
                ResourceBorder(id="bom_usd", label="Unit BOM", ceiling=30.0, unit="USD")
            ],
            modules=[
                Module(
                    id="power_mod",
                    name="Power Subsystem",
                    purpose="Supply regulated 3.3V rail.",
                    aggregate_summary="3.3V @ 80mA peak, <= $8 BOM",
                    decisions=[
                        DecisionNode(
                            id="d_cell",
                            title="Primary Battery Chemistry",
                            status=DecisionStatus.LOCKED,
                            selected="Li-SOCl2 AA",
                        )
                    ],
                    arguments=[
                        ArgumentNode(
                            id="a1",
                            claim="Li-SOCl2 achieves 24-month life at -20C.",
                            warrant="Passivation layer voltage dip is buffered by hybrid capacitor.",
                            undercutters=["Verify capacitor leakage at +60C summer peak."],
                        )
                    ],
                    resource_draws={"bom_usd": CredalInterval(lower=6.5, upper=9.0, unit="USD")},
                ),
                Module(
                    id="rf_mod",
                    name="RF & Compute",
                    purpose="Sub-GHz telemetry.",
                    aggregate_summary="SPI + 915MHz LoRa",
                    resource_draws={"bom_usd": CredalInterval(lower=18.0, upper=24.0, unit="USD")},
                ),
            ],
            seams=[
                Seam(
                    id="s_pwr_rf",
                    source_module_id="power_mod",
                    target_module_id="rf_mod",
                    interface_contract="3.3V rail ripple <= 30mV during 120mA LoRa TX burst",
                )
            ],
            scenarios=[
                ScenarioTest(
                    id="sc_cold_tx",
                    module_id="power_mod",
                    stimulus="LoRa TX burst at -20C after 90 days idle",
                    expected_outcome="Rail stays >= 2.8V without MCU brownout reset",
                    is_veto_invariant=True,
                )
            ],
            probe_history=[
                ProbeResponse(
                    probe_id="p_cap",
                    target_node_ids=["power_mod"],
                    choice=ExpandedChoice.DEFER_TO_SPIKE,
                    spike_question="Measure hybrid supercap leakage current at 60C in datasheet.",
                )
            ],
        )

        bundle = compile_agent_bundle(graph)
        self.assertEqual(len(bundle.module_tasks), 2)
        self.assertEqual(len(bundle.research_spikes), 1)
        self.assertTrue(any("TAIL RISK" in w for w in bundle.border_warnings))

        report = compile_human_report(graph)
        self.assertIn("Li-SOCl2 achieves 24-month life", report)
        self.assertIn("TAIL RISK", report)


if __name__ == "__main__":
    unittest.main()
