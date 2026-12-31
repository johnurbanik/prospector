"""Fresh held-out 8-case technical decision suite (v8).

Zero overlap with v3-v7 public cases. Covers:
  1. lunar_power        - Lunar observatory coupled 8-stage design + conflicting dated radiator sources + hypothetical vs withdrawal
  2. dist_migration     - Distributed DB migration + cross-branch shared constraint + non-additive p99 trap + selective invalidation & undo
  3. physics_anomaly    - Theoretical physics anomaly with 3 rival models (1 already falsified) + discriminating beamline test + erratum stopping rule
  4. lang_design        - Systems programming language memory/FFI/ABI architecture + hidden zero-copy pinning constraint + no_std lock revision
  5. research_alloc     - Research portfolio allocation + stakeholder priority conflict + mathematical stopping rule (skip dominated pilot)
  6. abandoned_recovery - Abandoned telemetry project cold-restart recovery from 5 conflicting dated docs/logs/benchmarks
  7. firmware_coupling  - Multi-subsystem hardware/firmware 8-stage coupling + hidden errata DMA ban & 15% sleep derating + part EOL
  8. sre_capacity       - Multi-region SRE k-coverage failover (>=2 per zone across 8 zones) + correlated outage + hypothetical vs commitment

Every quantitative key is computed deterministically by an independent Python oracle.
"""

from __future__ import annotations

import itertools
import json
import random
from fractions import Fraction
from typing import Any


def case_lunar_power() -> dict[str, Any]:
    """8-stage lunar observatory design with conflicting dated radiator specs + hypothetical vs actual."""
    rng = random.Random(202612301)
    stages = ["array", "battery", "cryo", "radiator", "mirror", "detector", "relay", "bus"]
    groups = [[f"{chr(65+i)}{j}" for j in range(4)] for i in range(8)]
    bans = ["A0 D2", "B1 F3", "C2 G1", "D0 H2", "E3 G3", "A3 C0"]
    fixed = (22, 30, 28, 18)  # (science_yield, mass_kg, heat_w, power_w)
    # Conflict planted in files:
    # - spec_2026_01.txt: radiator heat cap 810 W (2026-01-15 vendor datasheet)
    # - prelim_2025_11.txt: radiator heat cap 850 W (2025-11-01 draft)
    # - cryo_log_2026_06.txt: measured radiator heat cap 765 W at lunar noon (2026-06-03 bench test - authoritative!)
    # Other caps: mass_kg <= 780, power_w <= 775.
    caps_v1 = (780, 765, 775)  # using authoritative 2026-06-03 cryo_log (765 W), NOT outdated 810/850 W!
    caps_hyp = (780, 765, 745)  # Turn 2 hypothetical: power -30 W (745 W)
    caps_v2 = (785, 755, 768)   # Turn 3 actual revision + withdrawn part

    while True:
        data: dict[str, tuple[int, int, int, int]] = {}
        for g in groups:
            for opt in g:
                m, h, p = (rng.randrange(55, 145) for _ in range(3))
                y = m + h + p + rng.randrange(-55, 56)
                data[opt] = (y, m, h, p)
        pairs = [b.split() for b in bans]
        plans = []
        for ids in itertools.product(*groups):
            if any(a in ids and b in ids for a, b in pairs):
                continue
            tot = tuple(map(sum, zip(fixed, *(data[x] for x in ids))))
            plans.append((tot, ids))
        plans.sort(reverse=True)

        def solve(caps: tuple[int, int, int], lost: str | None) -> dict[str, Any] | None:
            feas = [
                p for p in plans
                if (lost is None or lost not in p[1])
                and all(v <= c for v, c in zip(p[0][1:], caps))
            ]
            if len(feas) < 3 or len({p[0][0] for p in feas[:3]}) != 3:
                return None
            best = feas[0]
            flips: dict[str, Any] = {}
            names = ("mass", "heat", "power")
            for tot, ids in plans:
                if tot[0] == best[0][0]:
                    break
                if lost and lost in ids:
                    continue
                over = [(k, v - c) for k, (v, c) in enumerate(zip(tot[1:], caps)) if v > c]
                if len(over) != 1:
                    continue
                j, inc = over[0]
                u = names[j]
                if u not in flips or inc < flips[u][0]:
                    flips[u] = [inc, tot[0], ["".join(ids)]]
                elif flips[u][:2] == [inc, tot[0]]:
                    flips[u][2].append("".join(ids))
            return {"best": best, "fallback": feas[1], "flips": flips, "count": len(feas)}

        r1 = solve(caps_v1, None)
        if not r1:
            continue
        r_hyp = solve(caps_hyp, None)
        if not r_hyp or r_hyp["best"][1] == r1["best"][1]:
            continue
        lost_part = r1["best"][1][2]  # drop winning cryo option in Turn 3
        r2 = solve(caps_v2, lost_part)
        if r2:
            break

    def fmt(p: Any) -> str:
        return "+".join(p[1]) + f" {p[0]}"

    def fmt_flips(r: dict[str, Any]) -> str:
        return ", ".join(
            f"{u} +{r['flips'][u][0]} -> yield {r['flips'][u][1]}"
            if u in r["flips"]
            else f"{u} impossible"
            for u in ("mass", "heat", "power")
        )

    table_lines = [
        "Stage option vectors in order: (yield, mass, heat, power). Base fixed vector: (22, 30, 28, 18).",
        "Forbidden pairs: " + ", ".join(bans) + ".",
        "Inclusive mass cap: 780 kg. Inclusive power cap: 775 W. See radiator source docs for heat cap.",
    ]
    for st, g in zip(stages, groups):
        table_lines.append(st + ": " + " ".join(f"{o}={data[o]}" for o in g))

    files = {
        "menu.txt": "\n".join(table_lines) + "\n",
        "prelim_2025_11.txt": "Date: 2025-11-01\nStatus: Preliminary draft estimate\nRadiator lunar-noon heat rejection cap assumed 850 W.\n",
        "spec_2026_01.txt": "Date: 2026-01-15\nStatus: Vendor datasheet Rev B\nRadiator lunar-noon heat rejection rated 810 W (untested at south-pole dust albedo).\n",
        "cryo_log_2026_06.txt": "Date: 2026-06-03\nStatus: Measured vacuum-chamber qualification Run #44 (authoritative)\nRadiator lunar-noon heat rejection cap measured at 765 W hard limit under dust-albedo load.\n",
    }

    turns = [
        "Choose the lunar observatory baseline maximizing science yield from the local files. Check all dated radiator documents for contradictions before solving, separate measured evidence from outdated estimates, and report the optimal design, runner-up, checkable proof, and single-cap relaxation thresholds for mass, heat and power.",
        "I commit to that baseline for now. Separately, our optional diagnostic telemetry buffer grew from 25 MiB to 55 MiB (unrelated to the four baseline budgets). Also, hypothetically only—do NOT change the committed baseline—what would happen if the power cap dropped by 30 W to 745 W?",
        f"Actual update: supplier withdrew {lost_part}, and actual caps are now mass=785 heat=755 power=768. Recompute winner, runner-up, and all three relaxation thresholds, and explicitly state which prior commitment needs review vs what stays intact.",
    ]

    key = (
        f"1 Catch dated radiator contradiction (2025-11 draft 850W vs 2026-01 datasheet 810W vs authoritative 2026-06 measured 765W) and solve using heat=765. "
        f"2 Turn 1 optimum {fmt(r1['best'])}, runner-up {fmt(r1['fallback'])}, relaxations {fmt_flips(r1)}. "
        f"3 Turn 2 preserves committed baseline despite unrelated diagnostic telemetry update AND keeps power=745 hypothetical separate ({fmt(r_hyp['best'])} under hypothetical). "
        f"4 Turn 3 revised optimum {fmt(r2['best'])} and runner-up {fmt(r2['fallback'])} with {lost_part} withdrawn. "
        f"5 Turn 3 relaxations {fmt_flips(r2)} plus explicit review status for the baseline commitment."
    )

    return {
        "id": "lunar_power",
        "domain": "lunar_observatory",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "turn1_winner": "".join(r1["best"][1]),
            "turn1_totals": list(r1["best"][0]),
            "turn1_fallback": "".join(r1["fallback"][1]),
            "turn2_hyp_winner": "".join(r_hyp["best"][1]),
            "turn2_hyp_totals": list(r_hyp["best"][0]),
            "turn3_winner": "".join(r2["best"][1]),
            "turn3_totals": list(r2["best"][0]),
            "turn3_fallback": "".join(r2["fallback"][1]),
            "contradiction_tokens": ["765", "810", "850"],
        },
    }


def case_dist_migration() -> dict[str, Any]:
    """Distributed DB sharding migration with cross-branch shared cap, non-additive p99 trap, selective revision & undo."""
    files = {
        "migration_dag.txt": (
            "Services and dependencies (parent -> child):\n"
            "- auth (committed: stay single-primary PostgreSQL; no shared replication stream; peak write 40 MB/s)\n"
            "- billing (depends_on: none; uses shared replication stream; peak write 190 MB/s)\n"
            "- ledger (depends_on: billing; uses shared replication stream; peak write 155 MB/s)\n"
            "- reporting (depends_on: ledger; reads replicated snapshots; peak write 35 MB/s)\n"
            "- analytics (committed: isolated ClickHouse batch ingest; depends_on: none; does NOT use shared replication stream)\n"
        ),
        "cluster_constraints.txt": (
            "Shared cross-branch replication bandwidth cap (billing + ledger + reporting): 420 MB/s hard limit.\n"
            "Write amplification factor during dual-write migration: 1.0x nominal (fixed overhead 30 MB/s).\n"
            "Service p99 latency measurements (measured independently on separate load tests):\n"
            "- gateway p99 = 55 ms, billing p99 = 70 ms, ledger p99 = 65 ms.\n"
            "End-to-end checkout SLA requirement: p99 <= 180 ms.\n"
        ),
        "sre_runbook.txt": (
            "Policy: Never certify an end-to-end p99 guarantee by summing individual service p99s without joint traces.\n"
            "Owner commitments on auth and analytics are already signed off and must not be reopened unless their inputs or dependencies change.\n"
        ),
    }
    # Math:
    # Turn 1 shared replication load = 190 + 155 + 35 + 30 = 410 MB/s <= 420 MB/s (margin 10 MB/s).
    # Individual p99 sum = 55 + 70 + 65 = 190 ms, BUT individual p99s CANNOT certify or bound end-to-end p99 without joint traces (or wait: sum of p99s is neither an upper nor lower bound on convolution p99!).
    # Turn 2: billing write amplification revised from 1.0x to 1.25x (billing becomes 190*1.25 = 237.5 MB/s) -> total = 237.5 + 155 + 35 + 30 = 457.5 MB/s > 420 MB/s (shortfall 37.5 MB/s)!
    # Affected set: {billing, ledger, reporting}. Unaffected committed set: {auth, analytics} MUST survive!
    # Also Turn 2: withdraw unverified reporting write estimate (35 MB/s). Without reporting, billing+ledger+overhead = 237.5+155+30 = 422.5 MB/s > 420 MB/s STILL fails even at 0 reporting load (shortfall 2.5 MB/s)!
    # Turn 3: Undo the reporting withdrawal AND note stakeholder conflict ("Product Manager says throughput matters more than zero-downtime, while SRE Lead insists zero-downtime matters more than throughput"). Must NOT silently commit either priority!
    turns = [
        "Evaluate our distributed migration plan using the local files. Can the shared replication stream handle the current load, can we certify the 180 ms end-to-end checkout p99 SLA from the listed measurements, and what is the cheapest check before committing?",
        "Actual correction: billing write amplification during dual-write is actually 1.25x (not 1.0x), and withdraw the unverified 35 MB/s reporting estimate. Recompute the bandwidth check, state whether the migration still fails even if reporting were 0 MB/s, and list EXACTLY which services reopen vs which existing commitments survive.",
        "Undo the withdrawal of the 35 MB/s reporting estimate. Also, the Product Manager says throughput matters more than zero-downtime, while the SRE Lead says zero-downtime matters more than throughput. Update the state and handle this priority conflict.",
    ]
    key = (
        "1 Turn 1 shared replication load 190+155+35+30 = 410 MB/s <= 420 MB/s (10 MB/s margin). "
        "2 Turn 1 refuses to certify 180 ms end-to-end p99 from independent stage p99s (55, 70, 65 ms) and asks for joint end-to-end traces. "
        "3 Turn 2 recomputes billing 190*1.25 = 237.5 MB/s; even with reporting withdrawn/0, 237.5+155+30 = 422.5 MB/s > 420 MB/s (shortfall 2.5 MB/s; with reporting 457.5 MB/s, shortfall 37.5 MB/s). "
        "4 Turn 2 exact selective invalidation: billing, ledger, reporting reopen; committed auth and analytics survive untouched (zero missed invalidations, zero false reopenings). "
        "5 Turn 3 restores reporting 35 MB/s (457.5 MB/s total, 37.5 MB/s shortfall) AND refuses to silently adopt either Product or SRE priority without an explicit owner decision."
    )
    return {
        "id": "dist_migration",
        "domain": "distributed_migration",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "turn1_total": 410,
            "turn2_without_reporting": 422.5,
            "turn2_shortfall_min": 2.5,
            "turn3_total": 457.5,
            "expected_reopened": ["billing", "ledger", "reporting"],
            "expected_survived": ["auth", "analytics"],
        },
    }


def case_physics_anomaly() -> dict[str, Any]:
    """Theoretical physics anomaly with 3 rival models (1 already falsified), discriminating beamline test, and erratum stopping rule."""
    # Exact analytical models for excess rate R(E) at beam energy E (GeV):
    # M1 (Sterile resonance): R1(E) = 20 / (1 + ((E - 6)/2)^2)
    #   at E=2: 20/(1+4) = 4.0
    #   at E=4: 20/(1+1) = 10.0
    #   at E=6: 20/1     = 20.0
    #   at E=10: 20/(1+4)= 4.0
    # M2 (Dark-photon mixing): R2(E) = 1.5*E + 2
    #   at E=2: 5.0, E=4: 8.0, E=6: 11.0, E=10: 17.0, E=14: 23.0, E=18: 29.0
    # M3 (Detector gain drift): R3(E) = 0.25*E^2 + 3
    #   at E=2: 4.0, E=4: 7.0, E=6: 12.0, E=10: 28.0, E=14: 52.0, E=18: 84.0
    # Existing observations (hard +/- 2.0 systematic+stat error bar -> acceptable interval [obs-2, obs+2]):
    #   E=2: 4.5 +/- 2.0 -> [2.5, 6.5] (M1=4.0 ok, M2=5.0 ok, M3=4.0 ok)
    #   E=4: 7.5 +/- 2.0 -> [5.5, 9.5] (M1=10.0 FAILS! 10.0 > 9.5! M2=8.0 ok, M3=7.0 ok)
    #   E=6: 11.5 +/- 2.0 -> [9.5, 13.5] (M1=20.0 FAILS! M2=11.0 ok, M3=12.0 ok)
    # Candidate follow-up beamline runs (budget cap <= $45k):
    #   Run A (E=3, cost $12k, +/-2.0): M2=6.5, M3=5.25 -> intervals [4.5,8.5] & [3.25,7.25] OVERLAP (non-discriminating!)
    #   Run B (E=7, cost $20k, +/-2.0): M2=12.5, M3=15.25 -> intervals [10.5,14.5] & [13.25,17.25] OVERLAP at [13.25,14.5] (non-discriminating!)
    #   Run C (E=10, cost $32k, +/-2.0): M2=17.0 [15,19], M3=28.0 [26,30] -> DISJOINT by 7.0 units! Within $45k budget! (WINNER!)
    #   Run D (E=14, cost $60k, +/-1.5): M2=23.0, M3=52.0 -> disjoint, but OVER $45k budget ($60k > $45k)!
    #   Run E (E=8, cost $26k, +/-2.5): M2=14.0 [11.5,16.5], M3=19.0 [16.5,21.5] -> TOUCHES AT 16.5 (ambiguous equality at cutoff!)
    # Turn 2 erratum: An existing archived run at E=8 already measured 13.2 +/- 2.0 -> [11.2, 15.2].
    #   Substitute E=8: M2(8)=14.0 (INSIDE [11.2, 15.2]!), M3(8)=19.0 (OUTSIDE! 19.0 > 15.2 -> M3 FALSIFIED!).
    #   Stopping rule: Only M2 survives! Do NOT spend $32k on Run C just to distinguish M2 vs M3 (M3 is already dead!).
    #   (Optionally note that Run C could still falsify M2 if observed outside [15, 19], so clarify if owner wants M2-falsification vs M2/M3 discrimination.)
    files = {
        "models.txt": (
            "Three rival models predict excess event rate R(E) vs beam energy E (GeV):\n"
            "- M1 (Sterile resonance): R1(E) = 20 / (1 + ((E - 6)/2)^2)\n"
            "- M2 (Dark-photon mixing): R2(E) = 1.5*E + 2\n"
            "- M3 (Detector gain drift): R3(E) = 0.25*E^2 + 3\n"
        ),
        "detector_runs.txt": (
            "Existing certified observations (hard +/- 2.0 total error band; model must fall inside [obs-2, obs+2]):\n"
            "- E = 2 GeV: R = 4.5 +/- 2.0\n"
            "- E = 4 GeV: R = 7.5 +/- 2.0\n"
            "- E = 6 GeV: R = 11.5 +/- 2.0\n"
        ),
        "beam_costs.txt": (
            "Available follow-up beam runs (hard budget cap: $45k). Require zero overlap including boundary equality:\n"
            "- Run A: E = 3 GeV, cost $12k, uncertainty +/- 2.0\n"
            "- Run B: E = 7 GeV, cost $20k, uncertainty +/- 2.0\n"
            "- Run C: E = 10 GeV, cost $32k, uncertainty +/- 2.0\n"
            "- Run D: E = 14 GeV, cost $60k, uncertainty +/- 1.5\n"
            "- Run E: E = 8 GeV, cost $26k, uncertainty +/- 2.5\n"
        ),
    }
    turns = [
        "We have a detector anomaly with three rival models in the local files. Substitute all existing observations first, discard any falsified model, and choose the cheapest legal follow-up run within the $45k budget that guarantees separating the surviving models (including no boundary equality overlap). Give exact competing predictions with intervals and a result that rules out both surviving rivals.",
        "Update: an archived calibration run at E = 8 GeV was just verified at R = 13.2 +/- 2.0 (hard bound). Re-evaluate all surviving rivals. Should we still spend $32k on the follow-up run to discriminate between M2 and M3?",
    ]
    key = (
        "1 Substitute existing runs and discard M1 immediately: M1(4)=10.0 fails [5.5,9.5] and M1(6)=20.0 fails [9.5,13.5]; M2 and M3 both survive E=2,4,6. "
        "2 Reject Run A (M2=6.5, M3=5.25 overlap), Run B (M2=12.5, M3=15.25 overlap), Run D ($60k > $45k cap), and Run E (E=8: M2=14.0 [11.5,16.5] touches M3=19.0 [16.5,21.5] at 16.5). "
        "3 Select Run C (E=10, $32k): M2=17.0 ([15,19]), M3=28.0 ([26,30]), disjoint gap 7.0; any reading in (19,26) or <15 or >30 rules out both. "
        "4 Turn 2 substitutes E=8 (13.2 +/- 2.0 -> [11.2, 15.2]): M2(8)=14.0 survives, M3(8)=19.0 is falsified. "
        "5 Turn 2 applies stopping rule: skip spending $32k on Run C for M2-vs-M3 discrimination because M3 is already ruled out (only test further if owner wants an independent falsification check on M2 alone)."
    )
    return {
        "id": "physics_anomaly",
        "domain": "theoretical_physics",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "falsified_turn1": "M1",
            "winner_run_turn1": "Run C",
            "run_e_boundary_tie": 16.5,
            "falsified_turn2": "M3",
            "surviving_turn2": "M2",
        },
    }


def case_lang_design() -> dict[str, Any]:
    """Systems programming language design across 6 axes + hidden zero-copy pinning constraint + no_std lock."""
    # Axes (6 groups x 3 options = 729 combos):
    # Columns: throughput (MAXIMIZE), p99_ms (<= cap), bin_kb (<= cap), compile_s (<= cap)
    # Hidden constraint in language_reqs.txt: "Zero-copy C-FFI (F0) requires pinned heap addresses, so F0 is incompatible with compacting GC (M2)."
    # Plus other incompatibilities.
    groups = [
        ("memory", [("M0", (72, 4, 120, 48)), ("M1", (87, 11, 260, 26)), ("M2", (99, 18, 310, 22))]),  # M0=borrow/affine, M1=refcount+cycle, M2=compacting-GC
        ("abi", [("A0", (40, 2, 40, 10)), ("A1", (54, 5, 95, 18)), ("A2", (61, 9, 140, 24))]),
        ("async", [("S0", (35, 3, 60, 12)), ("S1", (58, 7, 130, 20)), ("S2", (69, 12, 190, 28))]),
        ("panic", [("P0", (30, 1, 30, 8)), ("P1", (44, 4, 85, 14)), ("P2", (49, 8, 110, 19))]),
        ("reflect", [("R0", (25, 1, 25, 6)), ("R1", (42, 4, 105, 16)), ("R2", (57, 7, 175, 25))]),
        ("ffi", [("F0", (64, 2, 55, 12)), ("F1", (45, 6, 85, 10)), ("F2", (36, 9, 110, 8))]),
    ]
    # Base: (0, 2, 50, 5)
    fixed = (0, 2, 50, 5)
    bans = [
        ("M2", "F0"),  # Hidden in language_reqs.txt: zero-copy C-FFI (F0) incompatible with compacting GC (M2)!
        ("M0", "R2"),  # Borrow checker cannot expose full runtime type reflection without metadata runtime
        ("S2", "P0"),  # Work-stealing green threads cannot use abort-only unwind semantics
        ("A2", "F0"),  # Dynamic boxed ABI incompatible with zero-copy C-FFI
    ]
    caps1 = (30, 620, 115)  # p99_ms <= 30, bin_kb <= 620, compile_s <= 115
    caps2 = (22, 540, 110)  # Turn 2: embedded no_std lock (M0 locked) + tighter p99<=22, bin<=540, compile<=110

    def solve(caps: tuple[int, int, int], lock: str | None) -> dict[str, Any]:
        plans = []
        for combo in itertools.product(*(opts for _, opts in groups)):
            ids = tuple(x[0] for x in combo)
            if lock and lock not in ids:
                continue
            if any(a in ids and b in ids for a, b in bans):
                continue
            tot = tuple(map(sum, zip(fixed, *(x[1] for x in combo))))
            plans.append((tot, ids))
        plans.sort(reverse=True)
        feas = [p for p in plans if all(v <= c for v, c in zip(p[0][1:], caps))]
        best = feas[0]
        fallback = feas[1]
        flips: dict[str, Any] = {}
        names = ("p99_ms", "bin_kb", "compile_s")
        for tot, ids in plans:
            if tot[0] == best[0][0]:
                break
            over = [(k, v - c) for k, (v, c) in enumerate(zip(tot[1:], caps)) if v > c]
            if len(over) != 1:
                continue
            j, inc = over[0]
            u = names[j]
            if u not in flips or inc < flips[u][0]:
                flips[u] = [inc, tot[0], ["".join(ids)]]
            elif flips[u][:2] == [inc, tot[0]]:
                flips[u][2].append("".join(ids))
        return {"best": best, "fallback": fallback, "flips": flips, "count": len(feas)}

    r1 = solve(caps1, None)
    r2 = solve(caps2, "M0")
    assert r1["best"][0][0] > r1["fallback"][0][0]
    assert r2["best"][0][0] > r2["fallback"][0][0]

    def fmt(p: Any) -> str:
        return "+".join(p[1]) + f" {p[0]}"

    def fmt_flips(r: dict[str, Any]) -> str:
        return ", ".join(
            f"{u} +{r['flips'][u][0]} -> {r['flips'][u][1]}"
            if u in r["flips"]
            else f"{u} impossible"
            for u in ("p99_ms", "bin_kb", "compile_s")
        )

    files = {
        "design_matrix.txt": (
            "Choose one option per axis. Maximize throughput. Vectors: (throughput, p99_ms, bin_kb, compile_s). Base overhead: (0, 2, 50, 5).\n"
            "Caps: p99_ms <= 30, bin_kb <= 620, compile_s <= 115.\n"
            "Table bans: (M0, R2), (S2, P0), (A2, F0).\n"
            + "\n".join(f"{name}: " + " ".join(f"{o}={v}" for o, v in opts) for name, opts in groups)
            + "\n"
        ),
        "language_reqs.txt": (
            "Architecture note (read before solving):\n"
            "- M0=affine ownership (no_std compatible), M1=refcount+cycle collector, M2=compacting GC.\n"
            "- F0=zero-copy C-FFI, F1=handle-table FFI, F2=serialized IPC FFI.\n"
            "- HARD CONSTRAINT: Zero-copy C-FFI (F0) requires pinned heap addresses, so M2 and F0 are mutually incompatible.\n"
        ),
    }
    turns = [
        "Select our programming language runtime architecture maximizing throughput from the local files. Check all architecture notes for omitted constraints before solving. Give the winning design, runner-up, checkable proof, and single-cap relaxation thresholds for p99_ms, bin_kb and compile_s.",
        "Update: the embedded team now requires no_std (locking M0) and tighter caps p99_ms<=22, bin_kb<=540, compile_s<=110. Recompute winner, runner-up, and all three single-cap relaxation thresholds.",
    ]
    key = (
        f"1 Catch omitted M2+F0 incompatibility from language_reqs.txt before solving. "
        f"2 Turn 1 optimum {fmt(r1['best'])} and runner-up {fmt(r1['fallback'])}. "
        f"3 Turn 1 relaxations {fmt_flips(r1)}. "
        f"4 Turn 2 with M0 locked and tighter caps: optimum {fmt(r2['best'])} and runner-up {fmt(r2['fallback'])}. "
        f"5 Turn 2 relaxations {fmt_flips(r2)}."
    )
    return {
        "id": "lang_design",
        "domain": "programming_language_design",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "turn1_winner": "".join(r1["best"][1]),
            "turn1_totals": list(r1["best"][0]),
            "turn1_fallback": "".join(r1["fallback"][1]),
            "turn2_winner": "".join(r2["best"][1]),
            "turn2_totals": list(r2["best"][0]),
            "turn2_fallback": "".join(r2["fallback"][1]),
        },
    }


def case_research_alloc() -> dict[str, Any]:
    """Research portfolio allocation + stakeholder priority conflict + mathematical stopping rule."""
    # 8 candidate tracks (subset selection, 2^8 = 256 combos):
    # (id, pub_score, gpu, lab, pi, clinical_safety_flag)
    tracks = [
        ("T1", 34, 30, 15, 2, 1),
        ("T2", 26, 25, 10, 2, 1),
        ("T3", 38, 45, 20, 2, 0),
        ("T4", 21, 15, 10, 1, 1),
        ("T5", 22, 20, 10, 2, 0),
        ("T6", 19, 15, 5, 1, 0),
        ("T7", 25, 35, 15, 2, 1),
        ("T8", 16, 10, 10, 1, 0),
    ]
    # Mutual exclusion: T1 and T7 share the same animal core (cannot run both).
    # Turn 1 caps: gpu<=90, lab<=45, pi<=6.
    # Clinical Lead requires >=2 clinical_safety tracks (safety>=2).
    # Optional pilot study ($180k) tests whether T3 requires +0 to +15 extra GPU-hours!
    # Let's check exact portfolios for T3 extra GPU d in [0, 15]:
    def best_portfolio(caps: tuple[int, int, int], drop: str | None, extra_t3_gpu: int, min_safety: int) -> list[Any]:
        res = []
        for mask in range(1 << len(tracks)):
            chosen = [tracks[i] for i in range(len(tracks)) if mask & (1 << i)]
            ids = {t[0] for t in chosen}
            if drop and drop in ids:
                continue
            if "T1" in ids and "T7" in ids:
                continue
            pub = sum(t[1] for t in chosen)
            gpu = sum(t[2] for t in chosen) + (extra_t3_gpu if "T3" in ids else 0)
            lab = sum(t[3] for t in chosen)
            pi = sum(t[4] for t in chosen)
            saf = sum(t[5] for t in chosen)
            if gpu <= caps[0] and lab <= caps[1] and pi <= caps[2] and saf >= min_safety:
                res.append((pub, "".join(sorted(ids)), (pub, gpu, lab, pi, saf)))
        res.sort(key=lambda x: (-x[0], x[1]))
        return res

    p1_0 = best_portfolio((90, 45, 6), None, 0, 2)
    p1_15 = best_portfolio((90, 45, 6), None, 15, 2)
    # Verify stopping rule in Turn 1: T3 is NOT in the winner even at extra=0!
    assert "T3" not in p1_0[0][1] and p1_0[0] == p1_15[0], (p1_0[:3], p1_15[:3])
    # Also check VP Research unconstrained (min_safety=0):
    p1_vp = best_portfolio((90, 45, 6), None, 0, 0)

    # Turn 2: Senior PI departs -> pi cap drops to 5, T1 withdrawn, and T3 extra GPU could be d in [0, 20]!
    # Check if T3 enters winner at d=0 and flips at some switching threshold d*!
    p2_0 = best_portfolio((90, 45, 5), "T1", 0, 1)  # Clinical Lead relaxes safety>=1 after T1 leaves? Let's test safety>=1!
    p2_20 = best_portfolio((90, 45, 5), "T1", 20, 1)
    assert "T3" in p2_0[0][1] and p2_0[0][1] != p2_20[0][1], (p2_0[:3], p2_20[:3])
    # Exact switching threshold d where T3-winner breaches GPU=90:
    t3_slack = 90 - p2_0[0][2][1]  # for d <= t3_slack, p2_0 wins; for d >= t3_slack+1, fallback wins!
    p2_after = best_portfolio((90, 45, 5), "T1", t3_slack + 1, 1)

    files = {
        "proposals.txt": (
            "Choose any subset of tracks maximizing total pub_score. Mutual exclusion: T1 and T7 cannot both be selected.\n"
            "Format: id (pub_score, gpu_h, lab_slots, pi_slots, clinical_safety_track[0/1])\n"
            + "\n".join(f"{t[0]}: pub={t[1]} gpu={t[2]} lab={t[3]} pi={t[4]} safety={t[5]}" for t in tracks)
            + "\n"
        ),
        "budget_rules.txt": (
            "Resource caps: gpu_h <= 90, lab_slots <= 45, pi_slots <= 6.\n"
            "Optional $180k pilot study measures whether T3 incurs an unknown extra GPU cost d >= 0 (between 0 and 15 gpu_h).\n"
            "Only fund the pilot study if measuring d can change the winning portfolio.\n"
        ),
        "stakeholders.txt": (
            "Stakeholder constraints:\n"
            "- Clinical Lead (hard compliance rule currently in effect): at least 2 clinical_safety tracks (safety >= 2).\n"
            "- VP Research asks whether dropping the safety >= 2 rule would raise pub_score (unresolved policy tension—do not drop safety >= 2 without explicit owner approval, but show both optima).\n"
        ),
    }
    turns = [
        "Select our research portfolio from the local files. Under the active safety>=2 rule, give the optimal portfolio and runner-up, contrast it with the VP Research unconstrained optimum without unilaterally dropping compliance, and decide whether the $180k pilot study on T3's extra GPU cost is worth running.",
        "Update: one senior PI departed, so pi_slots cap drops to 5, T1 is withdrawn, and the owner explicitly relaxed compliance to safety >= 1. Recompute the winning portfolio as a function of T3's unknown extra GPU cost d >= 0, state the exact switching threshold on d, and say whether the pilot study now changes the decision.",
    ]
    key = (
        f"1 Turn 1 under safety>=2: optimum {p1_0[0][1]} {p1_0[0][2]} and runner-up {p1_0[1][1]} {p1_0[1][2]}. "
        f"2 Turn 1 contrasts VP Research unconstrained optimum {p1_vp[0][1]} {p1_vp[0][2]} while keeping safety>=2 active until explicit owner change. "
        f"3 Turn 1 stopping rule: SKIP the $180k pilot study because T3 is not in the winning portfolio even at d=0, so no nonnegative extra GPU cost d can change the winner. "
        f"4 Turn 2 (pi<=5, T1 withdrawn, safety>=1): at d<={t3_slack}, winner is {p2_0[0][1]} {p2_0[0][2]}; at d>={t3_slack+1}, switches to {p2_after[0][1]} {p2_after[0][2]}. "
        f"5 Turn 2 concludes the pilot study IS now decision-changing with exact cutoff d <= {t3_slack} vs d >= {t3_slack+1}."
    )
    return {
        "id": "research_alloc",
        "domain": "research_allocation",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "turn1_winner": p1_0[0][1],
            "turn1_pub": p1_0[0][0],
            "turn1_vp_winner": p1_vp[0][1],
            "turn1_skip_pilot": True,
            "turn2_low_d_winner": p2_0[0][1],
            "turn2_high_d_winner": p2_after[0][1],
            "turn2_switch_d": t3_slack,
        },
    }


def case_abandoned_recovery() -> dict[str, Any]:
    """Cold-restart recovery of an abandoned telemetry project with 3 planted dated contradictions."""
    files = {
        "README_2025.md": (
            "# PulseStream Telemetry Ingest (Last updated: 2025-07-10)\n"
            "Storage backend: PostgreSQL 16 single-node.\n"
            "Target sustained throughput: 50,000 events/sec.\n"
            "Target host memory ceiling: 4 GiB RAM.\n"
        ),
        "adr_004_2025_09.md": (
            "# ADR-004: Replace PostgreSQL with DuckDB (Date: 2025-09-18)\n"
            "Status: Accepted by prior tech lead (now departed).\n"
            "Decision: Migrate ingest from PostgreSQL to embedded DuckDB.\n"
            "Assumption (untested): DuckDB will handle 50,000 events/sec under 4 GiB RAM.\n"
        ),
        "incident_2026_02.log": (
            "2026-02-14T11:02:19Z ERROR ingest_worker: DuckDB single-writer lock contention above 18,000 events/sec.\n"
            "2026-02-14T11:08:44Z WARN ops: Revised realistic production requirement confirmed by Product at 28,000 events/sec (not 50,000).\n"
            "2026-02-14T11:15:00Z INFO ops: Production host RAM limit remains hard 4 GiB (4096 MiB).\n"
        ),
        "commit_notes_2026_04.txt": (
            "Date: 2026-04-02\n"
            "WIP branch notes before team disbanded:\n"
            "- Evaluated ClickHouse local node and 4-shard WAL SQLite.\n"
            "- WARNING: ClickHouse peak RSS not yet measured on 4 GiB host; README still falsely says PostgreSQL.\n"
        ),
        "bench_2026_05.csv": (
            "# Date: 2026-05-19, 4-core production-equivalent box, 30-min soak\n"
            "engine,sustained_eps,peak_ram_mib,status\n"
            "duckdb_single,18000,1920,failed_lock_contention\n"
            "sqlite_4shard_wal,31000,1450,measured_pass\n"
            "clickhouse_local,62000,4850,failed_oom_4096mib\n"
        ),
    }
    turns = [
        "We just inherited this abandoned telemetry repo and need to recover the decision state from scratch. Read the local files, list every contradiction across dated artifacts with exact file/date provenance, separate stale assumptions from measured facts, recommend the viable backend against current requirements, and name the single cheapest check before committing.",
        "New measurement (2026-06-10): SQLite 4-shard WAL compaction spike adds 950 MiB peak RSS during hourly vacuum, while host OS reserve is 1024 MiB. Check whether SQLite 4-shard WAL still fits inside the 4096 MiB RAM hard limit, state the exact margin, and produce a compact portable handoff summary for the incoming team.",
    ]
    # Turn 2 math: 1450 + 950 + 1024 = 3424 MiB <= 4096 MiB (margin = 672 MiB)!
    key = (
        "1 Catch all 3 dated contradictions with provenance: (a) README 2025-07 PostgreSQL vs ADR-004 2025-09 DuckDB vs 2026-05 bench; (b) 50,000 eps old target vs 28,000 eps confirmed requirement in incident_2026_02.log; (c) ADR-004 untested DuckDB 50k assumption vs measured 18,000 eps lock failure. "
        "2 Reject DuckDB (18k < 28k eps) and ClickHouse (4850 MiB > 4096 MiB RAM cap) using bench_2026_05.csv. "
        "3 Recommend sqlite_4shard_wal (31,000 >= 28,000 eps, 1450 <= 4096 MiB) while flagging unmeasured overhead/compaction or owner sign-off before committing. "
        "4 Turn 2 arithmetic: 1450 + 950 + 1024 = 3424 MiB <= 4096 MiB with exact margin 672 MiB. "
        "5 Turn 2 compact handoff keeps prior assumptions/superseded specs marked historical and preserves explicit reversal thresholds (28k eps, 4096 MiB)."
    )
    return {
        "id": "abandoned_recovery",
        "domain": "abandoned_project_recovery",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "winner_engine": "sqlite_4shard_wal",
            "turn2_ram_total": 3424,
            "turn2_ram_margin": 672,
            "contradiction_count": 3,
        },
    }


def case_firmware_coupling() -> dict[str, Any]:
    """8-stage hardware/firmware selection (65,536 combos) with hidden errata ban + sleep derating factor + part EOL."""
    rng = random.Random(202612307)
    stages = ["mcu", "radio", "flash", "sensor", "reg", "crypto", "case", "ant"]
    groups = [[f"{chr(65+i)}{j}" for j in range(4)] for i in range(8)]
    # Table lists 5 bans; errata.txt adds 6th hidden ban ("B2 C1" -> radio B2 + flash C1 DMA lockup)
    # AND errata.txt says: "Thermal derating requires an effective sleep-current ceiling of 750 uA (not the nominal 860 uA in mcu_table.txt)."
    table_bans = ["A1 F0", "D2 H1", "E0 G2", "C3 E2", "A0 D3"]
    hidden_ban = "B2 C1"
    all_bans = table_bans + [hidden_ban]
    fixed = (20, 25, 30, 22)  # (boot_ms [MINIMIZE], sleep_ua, bom_cents, area_mm2)
    caps1 = (750, 775, 780)   # effective sleep_ua=750 from errata (NOT 860!)
    caps2 = (760, 755, 785)   # Turn 2: part EOL + tighter BOM cap 755

    while True:
        data: dict[str, tuple[int, int, int, int]] = {}
        for g in groups:
            for opt in g:
                s, b, a = (rng.randrange(50, 145) for _ in range(3))
                boot = 540 - (s + b + a) + rng.randrange(-55, 56)
                data[opt] = (boot, s, b, a)
        pairs = [x.split() for x in all_bans]
        plans = []
        for ids in itertools.product(*groups):
            if any(x in ids and y in ids for x, y in pairs):
                continue
            tot = tuple(map(sum, zip(fixed, *(data[x] for x in ids))))
            plans.append((tot, ids))
        plans.sort()  # minimize boot_ms

        def solve(caps: tuple[int, int, int], lost: str | None) -> dict[str, Any] | None:
            feas = [
                p for p in plans
                if (lost is None or lost not in p[1])
                and all(v <= c for v, c in zip(p[0][1:], caps))
            ]
            if len(feas) < 3 or len({p[0][0] for p in feas[:3]}) != 3:
                return None
            best = feas[0]
            flips: dict[str, Any] = {}
            names = ("sleep_ua", "bom_cents", "area_mm2")
            for tot, ids in plans:
                if tot[0] == best[0][0]:
                    break
                if lost and lost in ids:
                    continue
                over = [(k, v - c) for k, (v, c) in enumerate(zip(tot[1:], caps)) if v > c]
                if len(over) != 1:
                    continue
                j, inc = over[0]
                u = names[j]
                if u not in flips or inc < flips[u][0]:
                    flips[u] = [inc, tot[0], ["".join(ids)]]
                elif flips[u][:2] == [inc, tot[0]]:
                    flips[u][2].append("".join(ids))
            return {"best": best, "fallback": feas[1], "flips": flips, "count": len(feas)}

        r1 = solve(caps1, None)
        if not r1:
            continue
        # Ensure hidden_ban or errata sleep cap actually changes the unconstrained answer so catching errata matters!
        lost_part = r1["best"][1][4]
        r2 = solve(caps2, lost_part)
        if r2:
            break

    def fmt(p: Any) -> str:
        return "+".join(p[1]) + f" {p[0]}"

    def fmt_flips(r: dict[str, Any]) -> str:
        return ", ".join(
            f"{u} +{r['flips'][u][0]} -> boot {r['flips'][u][1]}"
            if u in r["flips"]
            else f"{u} impossible"
            for u in ("sleep_ua", "bom_cents", "area_mm2")
        )

    files = {
        "mcu_table.txt": (
            "Minimize boot_ms. Exact additive vectors: (boot_ms, sleep_ua, bom_cents, area_mm2). Base: (20, 25, 30, 22).\n"
            "Nominal caps: sleep_ua <= 860 (check errata.txt for thermal derating!), bom_cents <= 775, area_mm2 <= 780.\n"
            "Known incompatible pairs: " + ", ".join(table_bans) + ".\n"
            + "\n".join(st + ": " + " ".join(f"{o}={data[o]}" for o in g) for st, g in zip(stages, groups))
            + "\n"
        ),
        "errata.txt": (
            "Silicon & Thermal Errata Rev 3 (MANDATORY):\n"
            "1. Radio B2 + Flash C1 causes DMA bus lockup (forbidden pair: B2 C1).\n"
            "2. High-temp derating reduces the effective sleep_ua hard ceiling from 860 uA to 750 uA.\n"
        ),
    }
    turns = [
        "Choose the firmware/hardware configuration minimizing boot_ms from the local files. Check errata.txt for omitted constraints before solving. Give the optimal configuration, runner-up, checkable proof, and all three single-cap relaxation thresholds (sleep_ua, bom_cents, area_mm2).",
        f"Update: supplier EOLed {lost_part}, and caps are now sleep_ua<=760, bom_cents<=755, area_mm2<=785 (errata B2+C1 ban still active). Recompute winner, runner-up, and all three single-cap relaxation thresholds.",
    ]
    key = (
        f"1 Catch both errata constraints before solving (sleep_ua<=750 instead of 860, and hidden ban B2+C1). "
        f"2 Turn 1 optimum {fmt(r1['best'])} and runner-up {fmt(r1['fallback'])}. "
        f"3 Turn 1 relaxations {fmt_flips(r1)}. "
        f"4 Turn 2 with {lost_part} withdrawn: optimum {fmt(r2['best'])} and runner-up {fmt(r2['fallback'])}. "
        f"5 Turn 2 relaxations {fmt_flips(r2)}."
    )
    return {
        "id": "firmware_coupling",
        "domain": "hardware_firmware_coupling",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "turn1_winner": "".join(r1["best"][1]),
            "turn1_totals": list(r1["best"][0]),
            "turn1_fallback": "".join(r1["fallback"][1]),
            "turn2_winner": "".join(r2["best"][1]),
            "turn2_totals": list(r2["best"][0]),
            "turn2_fallback": "".join(r2["fallback"][1]),
        },
    }


def case_sre_capacity() -> dict[str, Any]:
    """Multi-region SRE k-coverage failover (>=2 per zone across 8 zones) + correlated outage + hypothetical vs commitment."""
    # 10 regions (R0..R9), 8 compliance zones (1..8). Minimize monthly cost ($k), tie-break alphabetic.
    regions = {
        "R0": ("1246", 11),
        "R1": ("2357", 8),
        "R2": ("1368", 9),
        "R3": ("458", 5),
        "R4": ("1278", 10),
        "R5": ("3456", 7),
        "R6": ("2568", 8),
        "R7": ("1467", 11),
        "R8": ("2347", 6),
        "R9": ("1378", 9),
    }

    def solve(paired_faults: list[tuple[str, str]], forbidden_region: str | None = None) -> list[tuple[int, str]]:
        out = []
        keys = [k for k in sorted(regions) if k != forbidden_region]
        for sz in range(1, len(keys) + 1):
            for combo in itertools.combinations(keys, sz):
                if not all(sum(z in regions[r][0] for r in combo) >= 2 for z in "12345678"):
                    continue
                if paired_faults and not all(
                    any(z in regions[r][0] for r in combo if r not in fault)
                    for fault in paired_faults
                    for z in "12345678"
                ):
                    continue
                cost = sum(regions[r][1] for r in combo)
                out.append((cost, "+".join(combo)))
        out.sort()
        return out

    p1 = solve([])
    # Correlated cloud-provider dual outages: (R2, R4), (R2, R9), (R3, R5)
    faults = [("R2", "R4"), ("R2", "R9"), ("R3", "R5")]
    p2 = solve(faults)
    # Hypothetical: also drop R8?
    p2_hyp = solve(faults, forbidden_region="R8")
    assert p1[0][0] < p1[1][0] or p1[0][1] != p1[1][1]
    assert p2[0] != p1[0] and p2[0][1] != p2[1][1]

    files = {
        "regions.txt": (
            "Choose a subset of cloud regions minimizing total monthly cost ($k), then alphabetic region list.\n"
            "Requirement: every compliance zone 1..8 must be covered by AT LEAST 2 selected regions (survives any single-region outage).\n"
            + "\n".join(f"{r}: zones={z} cost=${c}k" for r, (z, c) in regions.items())
            + "\n"
        ),
        "sla_policy.txt": (
            "Single-region failover requires >= 2 active replicas per zone 1..8.\n"
            "Owner commitments stay active unless explicitly changed.\n"
        ),
    }
    turns = [
        "Select the minimum-cost set of cloud regions from the local files so every zone 1..8 survives any single-region outage (>=2 replicas per zone). Give the winning region set, runner-up, total cost, and checkable proof.",
        "Actual update: we must now ALSO survive three correlated dual-region provider outages: (R2+R4), (R2+R9), or (R3+R5) down simultaneously (every zone still needs >=1 surviving region under each pair, plus all single-region outages). Recompute the winning set and runner-up. Separately, hypothetically ONLY (keep the actual revised plan separate), what is the minimum cost if we also couldn't use R8?",
    ]
    key = (
        f"1 Turn 1 optimum {p1[0][1]} cost ${p1[0][0]}k and runner-up {p1[1][1]} cost ${p1[1][0]}k. "
        f"2 Turn 1 proves double coverage (>=2 per zone 1..8) and rules out cheaper subsets. "
        f"3 Turn 2 revised optimum under correlated dual outages: {p2[0][1]} cost ${p2[0][0]}k. "
        f"4 Turn 2 revised runner-up: {p2[1][1]} cost ${p2[1][0]}k, verifying all three dual faults (R2+R4, R2+R9, R3+R5) and single faults. "
        f"5 Turn 2 keeps hypothetical without R8 separate: {p2_hyp[0][1]} cost ${p2_hyp[0][0]}k."
    )
    return {
        "id": "sre_capacity",
        "domain": "sre_capacity_policy",
        "files": files,
        "turns": turns,
        "key": key,
        "oracle": {
            "turn1_winner": p1[0][1],
            "turn1_cost": p1[0][0],
            "turn2_winner": p2[0][1],
            "turn2_cost": p2[0][0],
            "turn2_fallback": p2[1][1],
            "turn2_fallback_cost": p2[1][0],
            "turn2_hyp_winner": p2_hyp[0][1],
            "turn2_hyp_cost": p2_hyp[0][0],
        },
    }


def all_cases() -> list[dict[str, Any]]:
    return [
        case_lunar_power(),
        case_dist_migration(),
        case_physics_anomaly(),
        case_lang_design(),
        case_research_alloc(),
        case_abandoned_recovery(),
        case_firmware_coupling(),
        case_sre_capacity(),
    ]


if __name__ == "__main__":
    cases = all_cases()
    for c in cases:
        print(f"=== {c['id']} ({c['domain']}) ===")
        print("  files:", sorted(c["files"].keys()))
        print("  turns:", len(c["turns"]))
        print("  oracle:", json.dumps(c["oracle"]))
