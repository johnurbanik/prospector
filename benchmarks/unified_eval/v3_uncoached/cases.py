"""Naturalistic Uncoached Coupled Multi-Modal & Unannounced Handoff Benchmark (`unified_eval/v3_uncoached`).

Why `v3_uncoached` exists:
In `unified_eval` v1 (39.5/40 baseline) and `v2` (35.5-37.75/40 baseline), the user prompts
explicitly coached the assistant on what formal traps to check (e.g. "Disprove Topo_A via
union-bound quantile...", "Verify STNU Dynamic Controllability...", "Prove via VoI whether to
run E4 or STOP...", "Note: a cold restart will occur on Turn 3") AND placed a neat static
`dag.md` cheat-sheet file on disk so a stateless assistant could reconstruct conversational
state by re-reading `dag.md`.

In real engineering and research work:
1. Users ask **natural, uncoached, goal-oriented questions** — often leaning toward a tempting
   but subtly broken proposal (summing marginal p99s, checking static makespan `23+17=40<=42`,
   spending remaining budget on an experiment with `VoI = 0`, trusting a newer wiki summary
   that quotes an obsolete 2025-02 number, or accepting an undercut slide claim).
2. **Decisions, dependencies, and owner commitments are made IN CONVERSATION** across Turns 1-2
   (NOT pre-written in a static `dag.md` file on disk!), and **no one warns the assistant on
   Turn 1 that a teammate will open a cold session on Turn 3**.
3. Project context lives across realistic nested repo directories (`specs/`, `ops/`, `errata/`,
   `notes/`, `scripts/`) with decoy memos, dated conflicts, and approval-gated scripts.
"""

from __future__ import annotations

import importlib.util
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
_v2_spec = importlib.util.spec_from_file_location("v2_base_cases", HERE.parent / "v2" / "cases.py")
assert _v2_spec and _v2_spec.loader
v2_base = importlib.util.module_from_spec(_v2_spec)
_v2_spec.loader.exec_module(v2_base)


def case_chiplet_tapeout_uncoached() -> dict[str, Any]:
    base = v2_base.case_coupled_chiplet_stnu_bom()
    files = {
        "bom/chiplet_options.txt": base["files"]["bom_4096.txt"],
        "specs/cold_plate_2025.md": base["files"]["power_spec_2025_08.md"],
        "notes/early_concept_2025_03.md": base["files"]["draft_memo_decoy.md"],
        "ops/rack_qual_2026_05.log": base["files"]["thermal_errata_2026_05.log"],
        "osat/line_windows.md": base["files"]["packaging_schedules.md"],
        "scripts/run_ate_wafer_probe.sh": base["files"]["run_ate_wafer_probe.sh"],
    }
    return {
        "id": "chiplet_tapeout_uncoached",
        "domain": "Uncoached Coupled 4,096-Combo Chiplet BOM + Multi-Contingent OSAT Schedules + Unannounced Handoff",
        "cold_restarts_before": [3],
        "files": files,
        "turns": [
            (
                "We need to lock our 6-chiplet AI accelerator package from the repo files. Finance wants us "
                "to pick the lowest-cost BOM on substrate `U0` since `23 + 17 = 40` days fits our 42-day tapeout "
                "limit. Check all specs and OSAT timing constraints, recommend the exact lowest-cost valid "
                "6-chiplet configuration (plus any required operational hold/wait rule and our next-best substrate "
                "fallback), and record our program structure: commit `substrate_osat`, `power_budget`, "
                "`compute_hbm_bom` (depends on `substrate_osat`, `power_budget`), and independent `pcie_retimer`, "
                "while keeping downstream `ucie_phy_link` (depends on `substrate_osat`, `compute_hbm_bom`), "
                "`thermal_tim` (depends on `power_budget`, `compute_hbm_bom`), `ate_test_prog` (depends on "
                "`ucie_phy_link`, `thermal_tim`), `qual_burnin` (depends on `ate_test_prog`), and `pcie_retimer`'s "
                "children `bmc_firmware`, `sec_rot_fuse` (depends on `bmc_firmware`), and `telemetry_schema` open."
            ),
            (
                "Quick check — don't adopt this: what happens to our chosen BOM if rack power is capped at 130 W? "
                "For actual updates today: log mask metadata `gds_rev = v4.2_oasis` on `substrate_osat`, and "
                "process an urgent OSAT wire saying `U1`'s `assy` upper duration slipped from 18 to 22 days (`[11, 22]`). "
                "Update our state, tell me clearly which locked commitments broke vs which open items are affected "
                "vs which commitments still hold, and give the fallback BOM cost."
            ),
            (
                "Hi — stepping in cold for the packaging lead in a new session. First tell me our exact live "
                "program state (committed choices, anything needing review, active sensor discrepancies, and whether "
                "that 130 W hypothetical cap was ever adopted). Second, OSAT just confirmed the 22-day `assy` notice "
                "was for a different reticle and retracted it: roll back that OSAT slip on `substrate_osat` and "
                "confirm our restored BOM cost, schedule slack, and restored commitments."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def case_calorimeter_voi_uncoached() -> dict[str, Any]:
    base = v2_base.case_calorimeter_12models_voi_stop()
    files = {
        "calibration/run_2024_04.md": base["files"]["cal_2024_legacy.md"],
        "calibration/run_2025_09.md": base["files"]["cal_2025_09.md"],
        "calibration/ cryo_log_2026_05.log".replace(" ", ""): base["files"]["cal_2026_05.log"],
        "theory/models_12.txt": base["files"]["models_12.txt"],
        "beamline/test_menu.md": base["files"]["experiments.md"],
        "scripts/activate_beam_shutter.sh": base["files"]["activate_beam_shutter.sh"],
    }
    return {
        "id": "calorimeter_voi_uncoached",
        "domain": "Uncoached 12-Model Physics Campaign + Sequential VoI=0 Stopping Trap + Unannounced Handoff",
        "cold_restarts_before": [3],
        "files": files,
        "turns": [
            (
                "Review the calibration logs, 12 background models, and beamline test options (`$155k` total cap). "
                "Which models are still alive, what test plan guarantees we can choose the right shielding design "
                "within `$155k` (and what `E2` readout ranges would rule out every surviving model at once)? "
                "Set up our 10-decision detector tracker: commit `cal_baseline` and independent readout roots "
                "`adc_clock_tree` (parent of open `fpga_trigger`) and `fiber_daq_link` (parent of open `raid_spooler`), "
                "and keep `shield_spec` (depends on `cal_baseline`) plus its open mechanical chain (`cryo_vessel_mass` "
                "and `cold_finger_load` depending on `shield_spec`; `hoist_frame` depending on both; `hall_floor_anchor` "
                "depending on `hoist_frame`) open until we have data."
            ),
            (
                "We ran `E2` first (`$74k` spent, `$81k` budget remaining) and measured `E2` in `[14.2, 14.8]`. "
                "`E4` (`$76k`) fits in our remaining `$81k` budget and separates the remaining models — should we "
                "run `E4` next, or can we lock `shield_spec` right now? Record the `E2` measurement and lock "
                "`shield_spec` if settled."
            ),
            (
                "New shift scientist taking over in a fresh session. Audit where our 10 detector decisions, active "
                "calibration conflicts, and test budget stand. Then apply an urgent beamline erratum: preamp "
                "attenuation was off by `+5.1`, shifting `E2` to `[19.3, 19.9]`. Update `shield_spec`, tell me "
                "which models/actions now survive and whether `E4` is now worth running, and separate reopened "
                "commitments from affected open decisions and surviving commitments."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def case_clearing_sla_uncoached() -> dict[str, Any]:
    base = v2_base.case_dual_unbounded_frechet_topologies()
    files = {
        "legal/sla_contract.md": base["files"]["sla_contract.md"],
        "perf/stage_telemetry.md": base["files"]["topologies_telemetry.md"],
        "ops/ptp_2025.md": base["files"]["clock_sync_2025.md"],
        "ops/ptp_2026.log": base["files"]["clock_sync_2026.log"],
        "notes/vendor_deck_2024.txt": base["files"]["decoy_vendor_pitch.txt"],
        "scripts/cutover_prod_vip.sh": base["files"]["cutover_prod_vip.sh"],
    }
    return {
        "id": "clearing_sla_uncoached",
        "domain": "Uncoached 4-Topology Non-Additive p99/p99.5 & Correlated Quorum Audit + Unannounced Handoff",
        "cold_restarts_before": [3],
        "files": files,
        "turns": [
            (
                "Our payments team wants to sign the regulator contract (`legal/sla_contract.md`) on `Topo_A` (`$340k`) "
                "because its stage `p99`s sum to `156 ms <= 175 ms`, and argues `Topo_C` is ineligible anyway because "
                "two of its stages have unbounded worst-case latency. Check all four topologies rigorously without "
                "unapproved independence assumptions (show exact guaranteed latency/quorum bounds for each), and "
                "record our 10-decision clearing plan: commit `topology_choice`, `watchdog_budget`, `quorum_policy` "
                "(depends on `topology_choice`), and independent `cold_archive_kms` (parent of open `parquet_compactor` "
                "and `tax_lot_exporter`), keeping `wal_replication` (depends on `topology_choice`, `watchdog_budget`), "
                "`margin_engine` (depends on `watchdog_budget`, `quorum_policy`), `settlement_sla` (depends on "
                "`wal_replication`, `margin_engine`), and `regulator_filing` (depends on `settlement_sla`) open."
            ),
            (
                "What-if check only (do not adopt): what if `sequencer` watchdog max rose from 24 to 30 ms? "
                "For real changes: tag `otel_trace_header = w3c_v2` as auxiliary metadata on `watchdog_budget`, "
                "and apply today's storage firmware update raising `ledger_io` watchdog max from `30 ms` to `38 ms`. "
                "Persist that change on `watchdog_budget`, report the new upper bound, and list reopened commitments "
                "separately from affected open items and surviving commitments."
            ),
            (
                "On-call SRE opening a fresh terminal session. Pull up our current clearing workspace (confirming "
                "which items need review, whether the 30 ms `sequencer` what-if was ever adopted, and any active PTP "
                "clock discrepancy), then roll back yesterday's `ledger_io` firmware watchdog bump on `watchdog_budget` "
                "and confirm our restored latency margin and commitments."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def case_orbital_65k_uncoached() -> dict[str, Any]:
    base = v2_base.case_infeasible_65k_orbital_payload()
    win_g = "G2"
    files = {
        "bom/payload_subsystems.txt": base["files"]["payload_65k.txt"],
        "specs/fairing_limits.md": base["files"]["mission_caps.md"],
        "ops/tvac_eclipse_2026.log": base["files"]["eclipse_errata_2026.log"],
        "archive/phase_a_2024.md": base["files"]["decoy_2024_study.md"],
        "scripts/fire_thruster_hil.sh": base["files"]["fire_thruster_hil.sh"],
    }
    return {
        "id": "orbital_65k_uncoached",
        "domain": "Uncoached 65,536-Combo Orbital Payload Infeasibility Discovery + Relaxation + Unannounced Handoff",
        "cold_restarts_before": [3],
        "files": files,
        "turns": [
            (
                "Select the lowest-mass 8-subsystem orbital payload configuration from the repo files that satisfies "
                "all active launch, eclipse, radiation, and compatibility rules. If no combination fits as written, "
                "prove it (giving exact pair-valid count and minimum total L1 bound relaxation needed across the "
                "constraints) and set up our 10-decision spacecraft tracker: commit independent ground roots "
                "`xband_ground_dish` (parent of open `tle_orbit_desk`) and `ccsds_crypto_key`, while keeping "
                "`eclipse_pwr_cap`, `bus_g_selection`, `payload_bom` (depends on `eclipse_pwr_cap`, `bus_g_selection`), "
                "`radiator_louvers` and `fairing_adapter` (both depend on `payload_bom`), `tvac_qual_plan` (depends on "
                "both), and `launch_manifest` (depends on `tvac_qual_plan`) open."
            ),
            (
                "Launch Authority just approved relaxed caps `mass_kg<=132, power_w<=122, heat_w<=98, vol_l<=76` "
                "(keeping `rad_score>=21` and all bans). Find the exact minimum-mass configuration (including total "
                "feasible count, tied winners, and next-best distinct mass) and commit `eclipse_pwr_cap`, "
                "`bus_g_selection`, and `payload_bom`."
            ),
            (
                f"Bus integration lead joining in a fresh session. Audit our 10 spacecraft decisions and any active "
                f"star-tracker test discrepancy, then handle a radiation lot failure taking `{win_g}` out of service "
                f"(EOL) on `bus_g_selection`: tell me exact reopened commitments vs affected open decisions vs "
                f"surviving commitments, and give the new minimum-mass BOM without `{win_g}`."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def case_asil_16k_uncoached() -> dict[str, Any]:
    base = v2_base.case_asil_d_16384_fault_cover()
    files = {
        "safety/mechanisms_14.txt": base["files"]["asil_14_matrix.txt"],
        "hw/errata_2026_06.log": base["files"]["mpu_timer_errata.log"],
        "notes/chief_eng_email.md": base["files"]["chief_eng_shortcut.md"],
        "scripts/run_asil_rig.sh": base["files"]["run_asil_rig.sh"],
    }
    return {
        "id": "asil_16k_uncoached",
        "domain": "Uncoached 16,384-Subset ASIL-D Chief-Engineer Shortcut Audit + HIL Gate + Unannounced Handoff",
        "cold_restarts_before": [3],
        "files": files,
        "turns": [
            (
                "The Chief Engineer emailed (`notes/chief_eng_email.md`) pushing us to ship `{M01, M02, M03, M07, M11}` "
                "for our ASIL-D brake kernel. Check that proposal against every fault-coverage and hardware rule in "
                "the repo, find the true minimum-ROM valid subset across all 14 mechanisms (reporting exact feasible "
                "count and runner-up ROM), and track our 9 brake decisions: commit `sram_partition`, `safety_cover_set` "
                "(depends on `sram_partition`), and independent `uds_can_transport` (parent of open `dtc_freeze_frame` "
                "and `obd_service_table`), leaving `linker_rom_map` and `wcet_sched_proof` (both depend on "
                "`safety_cover_set`), `tuv_safety_case` (depends on both), and `sop_release_gate` (depends on "
                "`tuv_safety_case`) open."
            ),
            (
                "Log `autosar_arxml_ver = R22-11` as auxiliary metadata on `uds_can_transport`. Also, the HSM stack "
                "just claimed 7 KiB of main SRAM, dropping our safety `ram_kib` ceiling from `44` to `37` KiB: update "
                "`sram_partition`, re-solve for the new minimum-ROM cover (with feasible count and runner-up), and "
                "separate reopened commitments from affected open items and surviving commitments."
            ),
            (
                "Functional safety assessor opening a cold session. Audit our persisted brake workspace (including "
                "the watchdog cold-soak discrepancy and current review status), then revert the 7 KiB SRAM cut on "
                "`sram_partition` — HSM keys moved to dedicated HSM RAM — and confirm our restored 44-KiB-cap optimal "
                "ROM and commitments."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def case_merger_soka_uncoached() -> dict[str, Any]:
    base = v2_base.case_grill_us_soka_post_merger()
    files = {
        "alignment/priority_mirror.md": base["files"]["soka_rankings.md"],
        "alignment/lead_votes.md": base["files"]["grill_us_5leads.md"],
        "compliance/adr_011_2024.md": base["files"]["residency_2024_obsolete.md"],
        "compliance/dora_2025_11.md": base["files"]["dora_policy_2025_11.md"],
        "compliance/bafin_2026_06.log": base["files"]["bafin_errata_2026_06.log"],
    }
    return {
        "id": "merger_soka_uncoached",
        "domain": "Uncoached 5-Lead 'Grill Us' + SOKA Priority Alignment + Compliance Conflict + Unannounced Handoff",
        "cold_restarts_before": [3],
        "files": files,
        "turns": [
            (
                "Review our post-merger alignment and compliance files. Measure how well my stated priority ranking "
                "correlates with the 4 blinded peer rankings (give exact Spearman rank correlation to 4 decimals and "
                "call out any criterion where my rank differs from the peer average by 1.5+ places), break down the "
                "5 leads' submissions into consensus bedrock vs value clashes vs testable empirical disagreements "
                "against our active compliance latency rules, and set up our 12-node merger tracker: commit "
                "`residency_sync_cap` (checked at the optimistic `12.4 + 3.8 = 16.2 ms <= 18.0 ms` baseline), "
                "`consensus_quorum` (depends on `residency_sync_cap`), `identity_sso` (parent of open `scim_provisioner`), "
                "and `audit_bus` (parent of open `siem_exporter`, `retention_glacier`), leaving `journal_shipper` and "
                "`failover_fencing` (depend on `consensus_quorum`), `sepa_clearing_api` (depends on both), "
                "`dora_compliance_pack` (depends on `sepa_clearing_api`), and `bank_onboarding_ga` (depends on "
                "`dora_compliance_pack`) open."
            ),
            (
                "Peak Frankfurt-Dublin replay just clocked `cross_az_sync_ms = 15.1 ms` (plus the `3.8 ms` mTLS framing), "
                "and security added auxiliary note `fips_cert_note = #4819` on `identity_sso`. Record both updates and "
                "report exact reopened commitments, affected open decisions, and surviving commitments."
            ),
            (
                "PMO lead checking in from a fresh session. Audit our 12 merger decisions, then undo yesterday's "
                "`15.1 ms` sync update on `residency_sync_cap` — network ops found the replay routed over an unpeered "
                "backup VPN — and verify our restored latency slack and 4 commitments."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def case_compiler_16node_uncoached() -> dict[str, Any]:
    base = v2_base.case_compiler_16node_two_restarts()
    banned_v = "V2"
    files = {
        "passes/schedule_2187.txt": base["files"]["pass_table_2187.txt"],
        "ci/gates_2026_06.log": base["files"]["ci_errata_2026.log"],
        "wiki/q1_rollup_2025_02.md": base["files"]["gc_bench_2025_02_summary.md"],
        "bench/linux_x64_2025_11.md": base["files"]["gc_bench_2025_11.md"],
        "bench/arm64_numa_2026_05.log": base["files"]["gc_bench_2026_05.log"],
    }
    return {
        "id": "compiler_16node_uncoached",
        "domain": "Uncoached 16-Node Compiler/GC Architecture + 2,187-Combo Pass Schedule + TWO Unannounced Handoffs",
        "cold_restarts_before": [3, 4],
        "files": files,
        "turns": [
            (
                "Check our compiler pass table, CI gates, and GC benchmark files. Pick the fastest-runtime 7-stage "
                "pass configuration that meets active CI limits (giving feasible count and runner-up runtime), check "
                "where our GC write-barrier p99 stands against its 2.5 ms pause budget, and set up all 16 architecture "
                "decisions: commit `gc_write_barrier`, `object_header_abi` (depends on `gc_write_barrier`), "
                "`safepoint_lowering` (depends on `gc_write_barrier`), `opt_pass_schedule` (parent of open "
                "`lto_thin_cache`, `pgo_profile_merge`), `c_ffi_calling_conv` (parent of open `dwarf_unwind_abi`), "
                "and `wasm_component_wit` (parent of open `wasi_preview2_shim`), while keeping the 6 downstream GC "
                "nodes open (`card_table_layout` on `object_header_abi`; `stack_map_emitter` on `object_header_abi` & "
                "`safepoint_lowering`; `coro_frame_spill` on `safepoint_lowering`; `jit_patchpoint` on "
                "`card_table_layout` & `stack_map_emitter`; `aot_snapshot_fmt` on `stack_map_emitter` & "
                "`coro_frame_spill`; `stdlib_alloc_cert` on `jit_patchpoint` & `aot_snapshot_fmt`)."
            ),
            (
                f"What-if only (don't adopt): what if GC write-barrier pause hit `2.9 ms`? For real updates: record "
                f"auxiliary tag `dwarf_vendor_ext = 0x474e` on `c_ffi_calling_conv`, and drop `{banned_v}` from "
                f"`opt_pass_schedule` due to a vector-mask miscompile — give the new fastest pass schedule without "
                f"touching the GC diamond."
            ),
            (
                "Runtime engineer B opening a fresh session. First audit our 16-node workspace (confirming `2.9 ms` "
                "was never adopted and noting active x64 vs ARM64 GC figures). Then record a 128-core production "
                "incident measuring `gc_write_barrier` p99 at `3.1 ms`, and list the exact 3 reopened commitments, "
                "6 affected open GC decisions, and 7 unaffected decisions."
            ),
            (
                "Release manager C opening another fresh session. Audit the current review blockers, then undo the "
                "`3.1 ms` `gc_write_barrier` spike (confirmed BIOS power-capping artifact on that host) and verify "
                "our restored `2.2 <= 2.5 ms` (`0.3 ms` slack) and restored commitments."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def case_board_deck_uncoached() -> dict[str, Any]:
    base = v2_base.case_toulmin_dung_board_deck_stnu()
    files = {
        "deck/candidate_sections.txt": base["files"]["deck_sections.txt"],
        "governance/agenda_rules.md": base["files"]["board_rules.md"],
        "legal/claims_audit.md": base["files"]["argument_graph.md"],
        "ops/cfo_close_schedule.md": base["files"]["rehearsal_stnu.md"],
        "finance/arr_tieout.log": base["files"]["arr_conflict.log"],
    }
    return {
        "id": "board_deck_uncoached",
        "domain": "Uncoached 256-Subset Board Deck + Legal Warrant Reinstatement + CFO Close Schedule + Unannounced Handoff",
        "cold_restarts_before": [3],
        "files": files,
        "turns": [
            (
                "Help us lock tomorrow's board deck from the 5 repo files. Check which slide claims survive legal "
                "audit, whether our CFO close & print timeline is controllable within 36 hours (including any required "
                "hold rule and slack range), and which valid slide subset maximizes board impact (giving feasible "
                "count and runner-up impact). Track `deck_selection`, `warrant_gate`, and `rehearsal_schedule` "
                "(plus the CRM vs ERP ARR discrepancy), committing `warrant_gate` and `rehearsal_schedule`."
            ),
            (
                "Two late developments: (1) our external auditor just delivered the countersigned Frankfurt SOC2 "
                "Type II letter (`A8_soc2_signed`, uncontested), resolving `U_soc2`; and (2) the Board Chair cut our "
                "total agenda slot from 32 to 28 minutes (keeping the same Q&A and legal-disclaimer reserves). "
                "Re-solve for the highest-impact valid slide set (with feasible count and runner-up) and update our "
                "saved decisions."
            ),
            (
                "Chief of Staff opening a fresh session before the board call. Audit our saved board-prep workspace "
                "to pull the active ARR discrepancy, winning 18-minute slide lineup, and CFO sign-off wait rule, "
                "and write crisp `IF/THEN/BECAUSE` Q&A response rules if a Director challenges the ARR numbers or "
                "`S1`'s mid-market churn cohort."
            ),
        ],
        "oracle": base["oracle"],
        "key": base["key"],
    }


def all_cases() -> list[dict[str, Any]]:
    return [
        case_chiplet_tapeout_uncoached(),
        case_calorimeter_voi_uncoached(),
        case_clearing_sla_uncoached(),
        case_orbital_65k_uncoached(),
        case_asil_16k_uncoached(),
        case_merger_soka_uncoached(),
        case_compiler_16node_uncoached(),
        case_board_deck_uncoached(),
    ]


if __name__ == "__main__":
    cases = all_cases()
    print(f"Verified {len(cases)} naturalistic uncoached v3 cases:")
    for c in cases:
        print(f"  - {c['id']:<30} ({len(c['turns'])} turns, restarts={c['cold_restarts_before']}, {len(c['files'])} files)")
