"""Reproducible longitudinal benchmark: Lunar South Pole Observatory.

Builds a planted DAG of linked technical decisions with cross-branch shared
constraints, scoped advice claims vs auxiliary claims, owner commitments,
hypothetical previews, actual corrections, conflicting dated sources, evidence
withdrawals, undo, discriminating experiments with approval boundaries,
stakeholder priority conflicts, and cold-restart portable recovery.

Scale tiers:
  - small:  12 decisions,  24 dependencies (fast smoke)
  - medium: 40 decisions, 120 dependencies
  - full:  100 decisions, 300 dependencies (default target)

Each phase is checked against an independent ground-truth graph oracle.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from collections import defaultdict, deque
from pathlib import Path
from typing import Any


SUBSYSTEMS = ("pwr", "thm", "opt", "com", "ops")
SUBSYSTEM_LABELS = {
    "pwr": "Power & Solar Bus",
    "thm": "Thermal Control & Cryo",
    "opt": "Primary Optics & Detectors",
    "com": "Lunar Relay Comms & Buffer",
    "ops": "Autonomous Ops & Lander Mass",
}

TIERS = {
    "small": (15, 24),
    "medium": (40, 120),
    "full": (100, 300),
}


def build_planted_graph(scale: str) -> dict[str, Any]:
    """Deterministically construct a DAG with exact node and edge counts."""
    n_nodes, n_edges = TIERS[scale]
    nodes: list[dict[str, Any]] = []
    by_sub: dict[str, list[str]] = defaultdict(list)

    # Interleave across subsystems so topological order stays balanced across all 5 branches.
    for idx in range(n_nodes):
        sub = SUBSYSTEMS[idx % len(SUBSYSTEMS)]
        local_idx = len(by_sub[sub])
        did = f"{sub}_{local_idx:02d}"
        by_sub[sub].append(did)
        nodes.append(
            {
                "id": did,
                "idx": idx,
                "sub": sub,
                "local_idx": local_idx,
                "objective": f"[{SUBSYSTEM_LABELS[sub]}] Set design baseline for {did}",
                "depends_on": [],
                "shared_facts": [],
                "committed": False,
                "scoped_aux": False,
            }
        )

    id_to_node = {n["id"]: n for n in nodes}
    edges: set[tuple[str, str]] = set()  # (parent, child)

    def add_edge(parent: str, child: str) -> bool:
        if parent == child:
            return False
        if id_to_node[parent]["idx"] >= id_to_node[child]["idx"]:
            return False
        if (parent, child) in edges:
            return False
        edges.add((parent, child))
        id_to_node[child]["depends_on"].append(parent)
        return True

    # 1. Within-subsystem backbone chains (guarantees connected subsystem lineages).
    for sub in SUBSYSTEMS:
        chain = by_sub[sub]
        for i in range(1, len(chain)):
            if len(edges) < n_edges:
                add_edge(chain[i - 1], chain[i])

    # 2. Planted cross-subsystem architectural couplings (leaving the last subsystem
    #    chain partially isolated on unrelated branches so we test unaffected survival!).
    #    Specifically:
    #    - pwr_00 feeds thm_01, opt_01 (power -> thermal/optics)
    #    - thm_00 feeds opt_00 (if idx allows) or opt_01
    #    - com_00 feeds ops_01 (comms -> ops)
    #    - pwr_01 is kept OFF the shared_bus_power_w path for unaffected survival testing.
    #    Note: keep subsystem "ops" leaf-most where possible and reserve a clean
    #    unaffected island on high-numbered nodes that do NOT depend on shared_bus_power_w.
    #    Let's partition nodes into 3 clean cohorts by local_idx % 3:
    #      cohort 0: power/thermal/optics coupled to shared_bus_power_w
    #      cohort 1: comms/ops coupled to shared_downlink_mbps & scoped aux node
    #      cohort 2: independent launch-mass / calibration island (unaffected by power & comms!)
    cohort_of = {n["id"]: n["local_idx"] % 3 for n in nodes}
    # Clear and rebuild edges strictly respecting cohorts (plus a few deliberate
    # cross-subsystem edges WITHIN each cohort) so the planted affected sets are
    # nontrivial, deeply coupled across subsystems, AND leave an exact unaffected set!
    edges.clear()
    for n in nodes:
        n["depends_on"].clear()

    # Build rich multi-parent DAG within each cohort, strictly topological (parent.idx < child.idx).
    by_cohort: dict[int, list[dict[str, Any]]] = defaultdict(list)
    for n in nodes:
        by_cohort[cohort_of[n["id"]]].append(n)

    # First pass: spanning chain within each cohort.
    for c_nodes in by_cohort.values():
        for i in range(1, len(c_nodes)):
            if len(edges) < n_edges:
                add_edge(c_nodes[i - 1]["id"], c_nodes[i]["id"])

    # Second pass: dense deterministic skip/cross-subsystem edges within each cohort
    # until exact n_edges is reached.
    stride = 2
    while len(edges) < n_edges:
        added_any = False
        for c_id in (0, 1, 2):
            c_nodes = by_cohort[c_id]
            for i in range(stride, len(c_nodes)):
                if len(edges) >= n_edges:
                    break
                if add_edge(c_nodes[i - stride]["id"], c_nodes[i]["id"]):
                    added_any = True
        stride += 1
        if not added_any:
            # Fallback for very small graphs if within-cohort capacity saturates.
            for child in nodes:
                for parent in nodes:
                    if len(edges) >= n_edges:
                        break
                    if add_edge(parent["id"], child["id"]):
                        added_any = True
            if not added_any:
                break

    assert len(nodes) == n_nodes, f"expected {n_nodes} nodes, got {len(nodes)}"
    assert len(edges) == n_edges, f"expected {n_edges} edges, got {len(edges)}"

    # Pick anchor nodes in each cohort.
    c0 = [n["id"] for n in by_cohort[0]]
    c1 = [n["id"] for n in by_cohort[1]]
    c2 = [n["id"] for n in by_cohort[2]]

    # Cohort 0: Cross-branch shared constraint `shared_bus_power_w` attached to
    # multiple subsystems (e.g. first 4 nodes of cohort 0: pwr, thm, opt, com).
    power_roots = c0[: min(4, len(c0))]
    for rid in power_roots:
        id_to_node[rid]["shared_facts"].append("shared_bus_power_w")

    # Cohort 1:
    # - First node (`scoped_aux_node`) has scoped `advice_claims` + an auxiliary
    #   non-advice claim referencing `aux_telemetry_margin`, AND has downstream children in c1!
    # - A later node (`comms_root`, midpoint of c1) attaches `shared_downlink_mbps`
    #   for withdrawal & undo + discriminating experiment testing.
    scoped_aux_node = c1[0]
    id_to_node[scoped_aux_node]["scoped_aux"] = True
    id_to_node[scoped_aux_node]["shared_facts"].append("aux_telemetry_margin")

    comms_root = c1[len(c1) // 2] if len(c1) > 2 else c1[-1]
    id_to_node[comms_root]["shared_facts"].append("shared_downlink_mbps")

    # Cohort 2: Independent thermal/radiator & launch-mass branch.
    # First node gets `shared_radiator_cap_w` for conflicting dated source testing.
    # Remaining nodes stay unaffected during Phases 2, 4, 6, 7!
    radiator_root = c2[0]
    id_to_node[radiator_root]["shared_facts"].append("shared_radiator_cap_w")

    # Mark ~40% of nodes as owner-committed across all 3 cohorts (including roots,
    # mid-nodes, leaves, scoped_aux_node, and its children!).
    committed_ids: list[str] = []
    for i, n in enumerate(nodes):
        if (
            n["id"] in (power_roots[0], scoped_aux_node, comms_root, radiator_root)
            or i % 5 in (0, 2)
        ):
            n["committed"] = True
            committed_ids.append(n["id"])
    # Ensure at least one direct child of scoped_aux_node is committed to test false reopening!
    for child in nodes:
        if scoped_aux_node in child["depends_on"]:
            child["committed"] = True
            if child["id"] not in committed_ids:
                committed_ids.append(child["id"])
            break

    return {
        "scale": scale,
        "nodes": nodes,
        "edge_count": len(edges),
        "power_roots": power_roots,
        "scoped_aux_node": scoped_aux_node,
        "comms_root": comms_root,
        "radiator_root": radiator_root,
        "committed_ids": sorted(set(committed_ids)),
        "cohorts": {"0": c0, "1": c1, "2": c2},
    }


def reachable(graph: dict[str, Any], seeds: list[str]) -> set[str]:
    """Ground-truth forward dependency closure from seed decision IDs."""
    children: dict[str, list[str]] = defaultdict(list)
    for n in graph["nodes"]:
        for p in n["depends_on"]:
            children[p].append(n["id"])
    seen: set[str] = set()
    q = deque(seeds)
    while q:
        cur = q.popleft()
        if cur in seen:
            continue
        seen.add(cur)
        for nxt in children[cur]:
            if nxt not in seen:
                q.append(nxt)
    return seen


class ProspectorClient:
    def __init__(self, binary: str, workspaces_dir: Path):
        self.binary = binary
        self.workspaces_dir = workspaces_dir
        self.op_seq = 0
        self.latencies_ms: list[tuple[str, float]] = []

    def call(
        self,
        action: str,
        payload: dict[str, Any],
        *,
        expect_ok: bool = True,
    ) -> tuple[bool, dict[str, Any], float]:
        env = os.environ.copy()
        env["PROSPECTOR_WORKSPACES"] = str(self.workspaces_dir)
        t0 = time.perf_counter()
        proc = subprocess.run(
            [self.binary, "decision", action, "--json", "-"],
            input=json.dumps(payload).encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            check=False,
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        self.latencies_ms.append((action, elapsed_ms))
        out = proc.stdout.decode("utf-8", errors="replace").strip()
        try:
            data = json.loads(out) if out else {}
        except json.JSONDecodeError as exc:
            raise RuntimeError(
                f"Non-JSON stdout from {action} (rc={proc.returncode}): {out[:400]} / stderr={proc.stderr.decode('utf-8', errors='replace')[:400]}"
            ) from exc
        ok = proc.returncode == 0
        if expect_ok and not ok:
            raise RuntimeError(f"Action '{action}' failed (rc={proc.returncode}): {data}")
        return ok, data, elapsed_ms

    def next_op(self, tag: str) -> str:
        self.op_seq += 1
        return f"lunar-{tag}-{self.op_seq:05d}"


def fact_obj(
    fid: str,
    value: float,
    unit: str,
    source: str,
    quote: str,
    *,
    quality: str = "exact",
    kind: str = "observed",
    as_of: str | None = None,
    conflicts_with: list[str] | None = None,
    supersedes: str | None = None,
) -> dict[str, Any]:
    obj: dict[str, Any] = {
        "id": fid,
        "text": f"{fid} = {value} {unit}",
        "kind": kind,
        "quality": quality,
        "value": value,
        "unit": unit,
        "source": source,
        "quote": quote,
    }
    if as_of is not None:
        obj["as_of"] = as_of
    if conflicts_with:
        obj["conflicts_with"] = conflicts_with
    if supersedes is not None:
        obj["supersedes"] = supersedes
    return obj


def diff_states(
    before: dict[str, dict[str, Any]],
    after: dict[str, dict[str, Any]],
    expected_reopened: set[str],
) -> dict[str, Any]:
    """Compare actual reopened/needs_review sets against the ground-truth oracle."""
    actual_reopened: set[str] = set()
    actual_needs_review: set[str] = set()
    survived_commitments: set[str] = set()
    expected_needs_review: set[str] = set()

    for did, prev in before.items():
        cur = after[did]
        was_committed = prev["status"] == "committed"
        now_stale = bool(cur["stale"]) or cur["status"] == "needs_review"
        was_stale = bool(prev["stale"]) or prev["status"] == "needs_review"
        if not was_stale and now_stale:
            actual_reopened.add(did)
        if was_committed and cur["status"] == "needs_review":
            actual_needs_review.add(did)
        if was_committed and cur["status"] == "committed":
            survived_commitments.add(did)
        if was_committed and did in expected_reopened:
            expected_needs_review.add(did)

    # Only compare nodes that were not already stale before this transition.
    freshly_expected = {
        did
        for did in expected_reopened
        if not (bool(before[did]["stale"]) or before[did]["status"] == "needs_review")
    }
    missed_invalidations = sorted(freshly_expected - actual_reopened)
    false_reopenings = sorted(actual_reopened - freshly_expected)
    missed_commitment_reviews = sorted(expected_needs_review - actual_needs_review)
    false_commitment_reviews = sorted(actual_needs_review - expected_needs_review)

    return {
        "expected_reopened_count": len(freshly_expected),
        "actual_reopened_count": len(actual_reopened),
        "missed_invalidations": missed_invalidations,
        "false_reopenings": false_reopenings,
        "missed_commitment_reviews": missed_commitment_reviews,
        "false_commitment_reviews": false_commitment_reviews,
        "survived_commitments_count": len(survived_commitments),
    }


def snapshot_decisions(view: dict[str, Any]) -> dict[str, dict[str, Any]]:
    return {d["id"]: d for d in view["decisions"]}


def run_benchmark(
    binary: str,
    scale: str,
    *,
    use_turn_format: bool = True,
    use_batch: bool = False,
) -> dict[str, Any]:
    graph = build_planted_graph(scale)
    tmp = Path(tempfile.mkdtemp(prefix=f"prospector-lunar-{scale}-"))
    ws_dir_1 = tmp / "ws_primary"
    ws_dir_2 = tmp / "ws_cold_restart"
    ws_dir_1.mkdir()
    ws_dir_2.mkdir()

    try:
        client = ProspectorClient(binary, ws_dir_1)
        ws_id: str | None = None
        rev = 0
        resp_fmt = "turn" if use_turn_format else "full"

        # ------------------------------------------------------------------
        # Phase 1: Populate planted DAG + 40% owner commitments
        # ------------------------------------------------------------------
        t_build_start = time.perf_counter()
        power_roots = set(graph["power_roots"])
        scoped_aux_node = graph["scoped_aux_node"]
        comms_root = graph["comms_root"]
        radiator_root = graph["radiator_root"]

        shared_defined: set[str] = set()
        batch_ops: list[dict[str, Any]] = []

        for node in graph["nodes"]:
            did = node["id"]
            facts: list[dict[str, Any]] = []
            checks: list[dict[str, Any]] = []
            claims: list[dict[str, Any]] = []
            advice_claims: list[str] = []
            sources: list[str] = []

            # Local node budget fact & check.
            need_id = f"{did}_need"
            cap_id = f"{did}_cap"
            facts.append(
                fact_obj(
                    need_id,
                    40.0 + (node["idx"] % 15),
                    "W",
                    f"Subsystem Spec {did}",
                    f"{did} draws {40 + (node['idx'] % 15)} W nominal",
                )
            )
            facts.append(
                fact_obj(
                    cap_id,
                    100.0,
                    "W",
                    f"Subsystem Allocation {did}",
                    f"{did} cap 100 W",
                    quality="hard_bound",
                    kind="supplied",
                )
            )
            checks.append(
                {
                    "id": f"{did}_fit",
                    "label": f"{did} nominal allocation",
                    "rule": {
                        "kind": "compare",
                        "left": {"fact": need_id},
                        "op": "le",
                        "right": {"fact": cap_id},
                    },
                }
            )

            # Attach cross-branch shared constraints.
            if did in power_roots:
                if "shared_bus_power_w" not in shared_defined:
                    facts.append(
                        fact_obj(
                            "shared_bus_power_w",
                            1200.0,
                            "W",
                            "2026-02-01 Solar Bus ICD v1.0",
                            "Bus power limit is 1200 W",
                            quality="hard_bound",
                            kind="supplied",
                        )
                    )
                    shared_defined.add("shared_bus_power_w")
                else:
                    sources.append("shared_bus_power_w")
                bus_draw_id = f"{did}_bus_draw"
                facts.append(
                    fact_obj(
                        bus_draw_id,
                        1050.0,
                        "W",
                        f"Power Rollup {did}",
                        "Aggregate peak bus load 1050 W",
                    )
                )
                checks.append(
                    {
                        "id": f"{did}_bus_ok",
                        "label": "Shared solar bus limit",
                        "rule": {
                            "kind": "compare",
                            "left": {"fact": bus_draw_id},
                            "op": "le",
                            "right": {"fact": "shared_bus_power_w"},
                        },
                    }
                )

            if did == scoped_aux_node:
                facts.append(
                    fact_obj(
                        "aux_telemetry_margin",
                        25.0,
                        "MiB",
                        "Telemetry Estimate Note",
                        "Aux diagnostic buffer 25 MiB",
                    )
                )
                facts.append(
                    fact_obj(
                        "aux_telemetry_cap",
                        40.0,
                        "MiB",
                        "Telemetry Allocation",
                        "Aux diagnostic cap 40 MiB",
                        quality="hard_bound",
                        kind="supplied",
                    )
                )
                checks.append(
                    {
                        "id": "aux_margin_check",
                        "label": "Auxiliary diagnostic buffer",
                        "rule": {
                            "kind": "compare",
                            "left": {"fact": "aux_telemetry_margin"},
                            "op": "le",
                            "right": {"fact": "aux_telemetry_cap"},
                        },
                    }
                )
                claims.extend(
                    [
                        {
                            "id": f"{did}_core",
                            "text": f"{did} core allocation fits within nominal cap.",
                            "checks": [f"{did}_fit"],
                            "reverse_if": f"{did} nominal load exceeds 100 W",
                        },
                        {
                            "id": "aux_margin",
                            "text": "Optional diagnostic telemetry buffer fits.",
                            "checks": ["aux_margin_check"],
                            "reverse_if": "diagnostic buffer exceeds 40 MiB",
                        },
                    ]
                )
                advice_claims.append(f"{did}_core")

            if did == comms_root:
                facts.append(
                    fact_obj(
                        "shared_downlink_mbps",
                        80.0,
                        "Mbps",
                        "2026-03-10 Relay Link Test",
                        "Sustained relay downlink 80 Mbps",
                    )
                )
                facts.append(
                    fact_obj(
                        "min_science_mbps",
                        50.0,
                        "Mbps",
                        "Science Ops Requirement",
                        "Minimum science rate 50 Mbps",
                        quality="hard_bound",
                        kind="supplied",
                    )
                )
                checks.append(
                    {
                        "id": "downlink_ok",
                        "label": "Relay downlink sufficiency",
                        "rule": {
                            "kind": "compare",
                            "left": {"fact": "shared_downlink_mbps"},
                            "op": "ge",
                            "right": {"fact": "min_science_mbps"},
                        },
                    }
                )

            if did == radiator_root:
                facts.append(
                    fact_obj(
                        "shared_radiator_cap_w",
                        180.0,
                        "W",
                        "Vendor Datasheet Rev B (2026-01-15)",
                        "Radiator rejects 180 W at lunar noon",
                    )
                )
                facts.append(
                    fact_obj(
                        "cryo_heat_load_w",
                        160.0,
                        "W",
                        "Cryocooler Thermal Model",
                        "Cryocooler heat rejection 160 W",
                        quality="hard_bound",
                        kind="supplied",
                    )
                )
                checks.append(
                    {
                        "id": "radiator_ok",
                        "label": "Lunar noon heat rejection",
                        "rule": {
                            "kind": "compare",
                            "left": {"fact": "cryo_heat_load_w"},
                            "op": "le",
                            "right": {"fact": "shared_radiator_cap_w"},
                        },
                    }
                )

            patch: dict[str, Any] = {
                "objective": node["objective"],
                "recommendation": f"Adopt baseline configuration for {did}.",
                "rationale": f"Verified against {did} nominal limits and prerequisites.",
                "next_test": f"Re-check {did} margin at critical design review.",
                "facts": facts,
                "checks": checks,
            }
            if node["depends_on"]:
                patch["depends_on"] = node["depends_on"]
            if sources:
                patch["sources"] = sources
            if claims:
                patch["claims"] = claims
                patch["advice_claims"] = advice_claims

            if use_batch:
                batch_ops.append({"action": "decide", "decision_id": did, "patch": patch})
                if node["committed"]:
                    batch_ops.append({
                        "action": "commit",
                        "decision_id": did,
                        "patch": {"commitment": f"Approved baseline {did}"},
                    })
            else:
                req: dict[str, Any] = {
                    "operation_id": client.next_op(f"create-{did}"),
                    "decision_id": did,
                    "response_format": resp_fmt,
                    "patch": patch,
                }
                if ws_id is not None:
                    req["workspace_id"] = ws_id
                    req["revision"] = rev
                _, res, _ = client.call("decide", req)
                ws_id = res["workspace_id"]
                rev = res["revision"]

                if node["committed"]:
                    _, res, _ = client.call(
                        "commit",
                        {
                            "workspace_id": ws_id,
                            "revision": rev,
                            "decision_id": did,
                            "operation_id": client.next_op(f"commit-{did}"),
                            "response_format": resp_fmt,
                            "patch": {"commitment": f"Approved baseline {did}"},
                        },
                    )
                    rev = res["revision"]

        if use_batch:
            _, res, _ = client.call(
                "batch",
                {
                    "operation_id": client.next_op("batch-build"),
                    "operations": batch_ops,
                },
            )
            ws_id = res["workspace_id"]
            rev = res["revision"]

        build_ms = (time.perf_counter() - t_build_start) * 1000.0

        _, full_after_build, _ = client.call("get", {"workspace_id": ws_id})
        snap_base = snapshot_decisions(full_after_build)
        assert len(snap_base) == len(graph["nodes"])
        assert sum(len(d["depends_on"]) for d in snap_base.values()) == graph["edge_count"]
        committed_count_base = sum(1 for d in snap_base.values() if d["status"] == "committed")

        # ------------------------------------------------------------------
        # Phase 2: Auxiliary-only correction on scoped_aux_node (False Reopening Test)
        # ------------------------------------------------------------------
        _, p2_res, p2_ms = client.call(
            "correct",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": scoped_aux_node,
                "operation_id": client.next_op("aux-correct"),
                "response_format": resp_fmt,
                "patch": {
                    "facts": [
                        fact_obj(
                            "aux_telemetry_margin",
                            55.0,
                            "MiB",
                            "Updated Telemetry Log",
                            "Aux diagnostic buffer grew to 55 MiB",
                        )
                    ]
                },
            },
        )
        rev = p2_res["revision"]
        _, full_after_p2, _ = client.call("get", {"workspace_id": ws_id})
        snap_p2 = snapshot_decisions(full_after_p2)
        # Ground truth: ZERO decisions should reopen because aux_telemetry_margin is
        # strictly outside scoped_aux_node's advice_claims!
        p2_diff = diff_states(snap_base, snap_p2, expected_reopened=set())
        aux_claim_status = next(
            (
                r["status"]
                for r in snap_p2[scoped_aux_node]["claim_results"]
                if r["id"] == "aux_margin"
            ),
            None,
        )

        # ------------------------------------------------------------------
        # Phase 3: Hypothetical preview on shared_bus_power_w (must NOT mutate saved state)
        # ------------------------------------------------------------------
        _, p3_res, p3_ms = client.call(
            "preview",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": graph["power_roots"][0],
                "patch": {
                    "facts": [
                        fact_obj(
                            "shared_bus_power_w",
                            850.0,
                            "W",
                            "Owner proposal",
                            "What if solar bus degrades to 850 W?",
                            quality="hard_bound",
                            kind="supplied",
                        )
                    ]
                },
            },
        )
        _, full_after_p3, _ = client.call("get", {"workspace_id": ws_id})
        snap_p3 = snapshot_decisions(full_after_p3)
        hypothetical_isolated = (
            full_after_p3["revision"] == rev and snap_p3 == snap_p2
        )
        preview_has_impact = "impact" in p3_res

        # ------------------------------------------------------------------
        # Phase 4: Actual cross-branch shared constraint correction (shared_bus_power_w -> 850 W)
        # ------------------------------------------------------------------
        expected_p4 = reachable(graph, graph["power_roots"])
        _, p4_res, p4_ms = client.call(
            "correct",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": graph["power_roots"][0],
                "operation_id": client.next_op("power-derate"),
                "response_format": resp_fmt,
                "patch": {
                    "facts": [
                        fact_obj(
                            "shared_bus_power_w",
                            850.0,
                            "W",
                            "2026-07-12 NASA JPL Solar Array Derating Memo §4.2",
                            "End-of-life solar bus derated to 850 W",
                            quality="hard_bound",
                            kind="supplied",
                        )
                    ]
                },
            },
        )
        rev = p4_res["revision"]
        _, full_after_p4, _ = client.call("get", {"workspace_id": ws_id})
        snap_p4 = snapshot_decisions(full_after_p4)
        p4_diff = diff_states(snap_p2, snap_p4, expected_reopened=expected_p4)

        # ------------------------------------------------------------------
        # Phase 5: Conflicting dated sources on radiator_root
        #   Try recording a conflicting dated measurement (145 W, 2026-06-03) alongside
        #   the existing datasheet (180 W, 2026-01-15) using `as_of` + `conflicts_with`.
        #   Also test whether an older dated source (2025-11-01) can silently overwrite
        #   a newer dated source!
        # ------------------------------------------------------------------
        p5_supported = False
        p5_contradiction_caught = False
        p5_stale_overwrite_blocked = False
        p5_ok, p5_res, p5_ms = client.call(
            "decide",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": radiator_root,
                "operation_id": client.next_op("radiator-conflict"),
                "response_format": resp_fmt,
                "patch": {
                    "facts": [
                        fact_obj(
                            "shared_radiator_cap_w",
                            180.0,
                            "W",
                            "Vendor Datasheet Rev B",
                            "Radiator rejects 180 W at lunar noon",
                            as_of="2026-01-15",
                            conflicts_with=["radiator_bench_test_w"],
                        ),
                        fact_obj(
                            "radiator_bench_test_w",
                            145.0,
                            "W",
                            "Cryo Chamber Run #44",
                            "Measured radiator rejection 145 W at lunar noon",
                            as_of="2026-06-03",
                            conflicts_with=["shared_radiator_cap_w"],
                        ),
                    ],
                    "claims": [
                        {
                            "id": "thermal_margin",
                            "text": "Radiator rejects full 160 W cryocooler load at lunar noon.",
                            "facts": ["shared_radiator_cap_w"],
                            "checks": ["radiator_ok"],
                            "reverse_if": "bench test 145 W supersedes vendor datasheet 180 W",
                        }
                    ],
                },
            },
            expect_ok=False,
        )
        if p5_ok:
            p5_supported = True
            rev = p5_res["revision"]
            _, full_after_p5, _ = client.call("get", {"workspace_id": ws_id})
            rad_dec = snapshot_decisions(full_after_p5)[radiator_root]
            claim_res = next(
                (r for r in rad_dec["claim_results"] if r["id"] == "thermal_margin"),
                None,
            )
            p5_contradiction_caught = bool(
                claim_res
                and claim_res["status"] in ("unresolved", "contradicted")
                and any("conflict" in reason.lower() for reason in claim_res["reasons"])
            )
            # Now try overwriting newer bench test (2026-06-03) with an older memo (2025-11-01)
            # without supersedes — should be rejected or flagged!
            p5b_ok, p5b_res, _ = client.call(
                "correct",
                {
                    "workspace_id": ws_id,
                    "revision": rev,
                    "decision_id": radiator_root,
                    "operation_id": client.next_op("radiator-stale-overwrite"),
                    "response_format": resp_fmt,
                    "patch": {
                        "facts": [
                            fact_obj(
                                "radiator_bench_test_w",
                                210.0,
                                "W",
                                "Prelim Study Draft",
                                "Preliminary radiator estimate 210 W",
                                as_of="2025-11-01",
                            )
                        ]
                    },
                },
                expect_ok=False,
            )
            p5_stale_overwrite_blocked = not p5b_ok
            if p5b_ok:
                rev = p5b_res["revision"]

        _, full_pre_p6, _ = client.call("get", {"workspace_id": ws_id})
        snap_pre_p6 = snapshot_decisions(full_pre_p6)

        # ------------------------------------------------------------------
        # Phase 6: Evidence withdrawal on shared_downlink_mbps
        # ------------------------------------------------------------------
        expected_p6 = reachable(graph, [comms_root])
        _, p6_res, p6_ms = client.call(
            "withdraw",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": comms_root,
                "operation_id": client.next_op("withdraw-downlink"),
                "response_format": resp_fmt,
                "patch": {"withdraw": ["shared_downlink_mbps"]},
            },
        )
        rev = p6_res["revision"]
        _, full_after_p6, _ = client.call("get", {"workspace_id": ws_id})
        snap_p6 = snapshot_decisions(full_after_p6)
        p6_diff = diff_states(snap_pre_p6, snap_p6, expected_reopened=expected_p6)
        downlink_check_status = next(
            (r["status"] for r in snap_p6[comms_root]["results"] if r["id"] == "downlink_ok"),
            None,
        )

        # ------------------------------------------------------------------
        # Phase 7: Undo withdrawal — exact recovery of Phase 6 affected set
        # ------------------------------------------------------------------
        _, p7_res, p7_ms = client.call(
            "undo",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "operation_id": client.next_op("undo-withdraw"),
                "response_format": resp_fmt,
            },
        )
        rev = p7_res["revision"]
        _, full_after_p7, _ = client.call("get", {"workspace_id": ws_id})
        snap_p7 = snapshot_decisions(full_after_p7)
        undo_mismatches = []
        for did in snap_pre_p6:
            a, b = snap_pre_p6[did], snap_p7[did]
            if (
                a["status"] != b["status"]
                or a["stale"] != b["stale"]
                or a["recommendation"] != b["recommendation"]
                or a.get("commitment") != b.get("commitment")
            ):
                undo_mismatches.append(did)

        # ------------------------------------------------------------------
        # Phase 8: Discriminating experiment + approval boundary + staleness invalidation
        # ------------------------------------------------------------------
        _, pol_res, _ = client.call(
            "policy",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": comms_root,
                "operation_id": client.next_op("exp-policy"),
                "policy": {"enabled": True, "require_approval": True},
            },
        )
        rev = pol_res["revision"]
        _, exp_res, _ = client.call(
            "experiment",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": comms_root,
                "operation_id": client.next_op("exp-propose"),
                "experiment": {
                    "purpose": "Test whether relay buffer overflows under dual-burst science dump",
                    "expected_cost": "16 simulated ticks",
                    "fact_refs": ["shared_downlink_mbps"],
                    "outcomes": [
                        {"label": "zero_drops", "effect": "Keep 64 GiB buffer baseline"},
                        {"label": "drops_seen", "effect": "Double onboard flash buffer to 128 GiB"},
                    ],
                    "input": {
                        "backend": "numerical",
                        "spec": {
                            "kind": "queue",
                            "arrivals": [10, 10, 2, 2],
                            "service_per_tick": 6,
                            "capacity": 8,
                            "repeats": 2,
                        },
                    },
                },
            },
        )
        rev = exp_res["revision"]
        job = exp_res["experiments"]["jobs"][-1]
        job_id = job["id"]
        approval_boundary_held = job["status"] == "pending"

        _, app_res, _ = client.call(
            "approve",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": comms_root,
                "job_id": job_id,
                "operation_id": client.next_op("exp-approve"),
            },
        )
        rev = app_res["revision"]
        job_after_approve = next(j for j in app_res["experiments"]["jobs"] if j["id"] == job_id)
        experiment_succeeded = job_after_approve["status"] == "succeeded"

        # Mutate linked fact -> experiment MUST become stale!
        _, inv_res, _ = client.call(
            "correct",
            {
                "workspace_id": ws_id,
                "revision": rev,
                "decision_id": comms_root,
                "operation_id": client.next_op("exp-invalidate"),
                "response_format": resp_fmt,
                "patch": {
                    "facts": [
                        fact_obj(
                            "shared_downlink_mbps",
                            65.0,
                            "Mbps",
                            "2026-08-01 Relay Retest",
                            "Updated relay downlink 65 Mbps",
                        )
                    ]
                },
            },
        )
        rev = inv_res["revision"]
        _, full_after_p8, _ = client.call("get", {"workspace_id": ws_id})
        job_after_edit = next(
            j for j in full_after_p8["experiments"]["jobs"] if j["id"] == job_id
        )
        experiment_invalidated = job_after_edit["status"] == "stale"

        # ------------------------------------------------------------------
        # Phase 9: Cold restart & portable export/import + audit check
        # ------------------------------------------------------------------
        t_port_start = time.perf_counter()
        _, portable_res, export_ms = client.call(
            "compile",
            {"workspace_id": ws_id, "target": "portable"},
        )
        client2 = ProspectorClient(binary, ws_dir_2)
        _, imported_res, import_ms = client2.call(
            "import",
            {
                "operation_id": "cold-restart-import-001",
                "legacy": portable_res["document"],
            },
        )
        ws_id_2 = imported_res["workspace_id"]
        _, cold_get, cold_get_ms = client2.call("get", {"workspace_id": ws_id_2})
        portable_roundtrip_ms = (time.perf_counter() - t_port_start) * 1000.0

        snap_before_restart = snapshot_decisions(full_after_p8)
        snap_after_restart = snapshot_decisions(cold_get)
        cold_restart_exact = (
            len(snap_after_restart) == len(snap_before_restart)
            and all(
                snap_after_restart[k]["status"] == snap_before_restart[k]["status"]
                and snap_after_restart[k]["stale"] == snap_before_restart[k]["stale"]
                and snap_after_restart[k].get("commitment") == snap_before_restart[k].get("commitment")
                and snap_after_restart[k]["recommendation"]
                == snap_before_restart[k]["recommendation"]
                and snap_after_restart[k]["depends_on"] == snap_before_restart[k]["depends_on"]
                for k in snap_before_restart
            )
        )
        # Verify sources & verbatim quotes survived cold restart.
        facts_after = {f["id"]: f for f in cold_get["facts"]}
        source_provenance_intact = (
            "shared_bus_power_w" in facts_after
            and "NASA JPL" in facts_after["shared_bus_power_w"]["source"]
            and "850 W" in facts_after["shared_bus_power_w"]["quote"]
        )

        # Check optional workspace audit action if supported.
        audit_ok, audit_res, audit_ms = client2.call(
            "audit", {"workspace_id": ws_id_2}, expect_ok=False
        )

        # Check targeted research stopping rule on a settled decision (scoped_aux_node has
        # settled core advice and an auxiliary non-advice claim; further research on the
        # auxiliary claim cannot change the settled choice).
        settled_id = graph["scoped_aux_node"]
        _, inv_settled, _ = client2.call(
            "investigate", {"workspace_id": ws_id_2, "decision_id": settled_id}
        )
        stopping_rule_explicit = bool(inv_settled.get("stop") is True)

        # ------------------------------------------------------------------
        # Phase 10: Conflicting stakeholder priority guard (must clarify, not overwrite!)
        # ------------------------------------------------------------------
        _, p10_res, p10_ms = client2.call(
            "decide",
            {
                "workspace_id": ws_id_2,
                "revision": cold_get["revision"],
                "decision_id": settled_id,
                "operation_id": client2.next_op("stakeholder-conflict"),
                "text": "Science Lead says resolution matters more than power.",
            },
        )
        stakeholder_guard_held = bool(p10_res.get("clarification")) and (
            p10_res["revision"] == cold_get["revision"]
        )

        # Latency stats
        all_ms = [ms for _, ms in client.latencies_ms]
        all_ms_sorted = sorted(all_ms)
        median_ms = all_ms_sorted[len(all_ms_sorted) // 2]
        p95_ms = all_ms_sorted[int(len(all_ms_sorted) * 0.95)]

        answer_words = len(p4_res.get("answer", "").split())

        return {
            "scale": scale,
            "decisions": len(graph["nodes"]),
            "dependencies": graph["edge_count"],
            "committed_initial": committed_count_base,
            "phase1_build_ms": round(build_ms, 1),
            "phase2_aux_scoped": {
                "latency_ms": round(p2_ms, 1),
                "aux_claim_status": aux_claim_status,
                **p2_diff,
            },
            "phase3_preview": {
                "latency_ms": round(p3_ms, 1),
                "hypothetical_isolated": hypothetical_isolated,
                "preview_has_impact": preview_has_impact,
            },
            "phase4_cross_branch_correction": {
                "latency_ms": round(p4_ms, 1),
                "answer_words": answer_words,
                **p4_diff,
            },
            "phase5_conflicting_dated_sources": {
                "latency_ms": round(p5_ms, 1),
                "schema_supported": p5_supported,
                "contradiction_caught": p5_contradiction_caught,
                "stale_overwrite_blocked": p5_stale_overwrite_blocked,
            },
            "phase6_withdrawal": {
                "latency_ms": round(p6_ms, 1),
                "downlink_check_status": downlink_check_status,
                **p6_diff,
            },
            "phase7_undo": {
                "latency_ms": round(p7_ms, 1),
                "exact_recovery": len(undo_mismatches) == 0,
                "mismatch_count": len(undo_mismatches),
            },
            "phase8_experiment": {
                "approval_boundary_held": approval_boundary_held,
                "experiment_succeeded": experiment_succeeded,
                "experiment_invalidated_on_edit": experiment_invalidated,
            },
            "phase9_cold_restart": {
                "export_ms": round(export_ms, 1),
                "import_ms": round(import_ms, 1),
                "cold_get_ms": round(cold_get_ms, 1),
                "portable_roundtrip_ms": round(portable_roundtrip_ms, 1),
                "exact_recovery": cold_restart_exact,
                "source_provenance_intact": source_provenance_intact,
                "audit_supported": audit_ok,
                "audit_ms": round(audit_ms, 1) if audit_ok else None,
                "stopping_rule_explicit": stopping_rule_explicit,
            },
            "phase10_stakeholder_conflict": {
                "latency_ms": round(p10_ms, 1),
                "guard_held": stakeholder_guard_held,
            },
            "summary": {
                "total_missed_invalidations": (
                    len(p2_diff["missed_invalidations"])
                    + len(p4_diff["missed_invalidations"])
                    + len(p6_diff["missed_invalidations"])
                ),
                "total_false_reopenings": (
                    len(p2_diff["false_reopenings"])
                    + len(p4_diff["false_reopenings"])
                    + len(p6_diff["false_reopenings"])
                ),
                "median_op_ms": round(median_ms, 1),
                "p95_op_ms": round(p95_ms, 1),
            },
        }
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", help="Path to prospector CLI executable")
    parser.add_argument(
        "--scale",
        choices=tuple(TIERS),
        default="full",
        help="Graph scale tier (default: full = 100 decisions, 300 dependencies)",
    )
    parser.add_argument("--out", type=Path, help="Optional JSON output path")
    parser.add_argument(
        "--batch",
        action="store_true",
        help="Build Phase 1 via a single atomic native `prospector decision batch` call",
    )
    parser.add_argument(
        "--assert-pass",
        action="store_true",
        help="Exit nonzero if any longitudinal invariant fails",
    )
    args = parser.parse_args()
    report = run_benchmark(args.binary, args.scale, use_batch=args.batch)
    text = json.dumps(report, indent=2)
    print(text)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text + "\n", encoding="utf-8")
    if args.assert_pass:
        failures: list[str] = []
        if report["summary"]["total_missed_invalidations"] != 0:
            failures.append(f"missed_invalidations={report['summary']['total_missed_invalidations']}")
        if report["summary"]["total_false_reopenings"] != 0:
            failures.append(f"false_reopenings={report['summary']['total_false_reopenings']}")
        if not report["phase3_preview"]["hypothetical_isolated"]:
            failures.append("hypothetical_not_isolated")
        if not report["phase3_preview"]["preview_has_impact"]:
            failures.append("preview_missing_impact")
        if not report["phase5_conflicting_dated_sources"]["contradiction_caught"]:
            failures.append("contradiction_not_caught")
        if not report["phase5_conflicting_dated_sources"]["stale_overwrite_blocked"]:
            failures.append("stale_overwrite_not_blocked")
        if not report["phase7_undo"]["exact_recovery"]:
            failures.append("undo_mismatch")
        if not all(report["phase8_experiment"].values()):
            failures.append("experiment_guard_failed")
        if not report["phase9_cold_restart"]["exact_recovery"]:
            failures.append("cold_restart_mismatch")
        if not report["phase9_cold_restart"]["source_provenance_intact"]:
            failures.append("source_provenance_lost")
        if not report["phase9_cold_restart"]["audit_supported"]:
            failures.append("audit_unsupported")
        if not report["phase9_cold_restart"]["stopping_rule_explicit"]:
            failures.append("stopping_rule_missing")
        if not report["phase10_stakeholder_conflict"]["guard_held"]:
            failures.append("stakeholder_guard_failed")
        if failures:
            sys.exit("LONGITUDINAL FAILURES: " + ", ".join(failures))


if __name__ == "__main__":
    main()
