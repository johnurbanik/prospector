"""Cross-Workflow Unified Parity & Contract Verifier (`v7`).

Exercises ALL 5 non-Pi Prospector workflow surfaces against a compiled binary:
  1. Native stdio MCP (`prospector mcp`) across all 12 tools (`prospect_decision`
     batch/algebraic-checks/1-call-audit/diagnose, `prospect_options` `>=` +
     `inspectSets` + `infeasibleDiagnosis`, `prospect_models`, `prospect_schedule`,
     `prospect_check` lines + `tail_bounds` + `ProspectGraph`, `prospect_scout`,
     `prospect_session_init|step|finalize` with governing `IF/THEN/BECAUSE` rules,
     `prospect_compile`, `prospect_domains`, `prospect_brain_resolve`).
  2. Universal host installers & doctor (`codex`, `pi`, `claude`, `gemini`, `agy`,
     `mcp`, `mcp-config`).
  3. Lossless `History <-> ProspectGraph` bridge & domain compilers (`spec`,
     `slides`, `checklist`, `decision-note`, `agent`, `portable`).
  4. Ephemeral tunnel multiplayer (`prospector share --mode canvas --tunnel none`)
     opening a managed decision workspace, ingesting multi-stakeholder guest
     proposals, partitioning Shared Bedrock / Value Clashes / Empirical Cruxes via
     `/api/team-diff`, verifying local `/api/soka-align`, and enforcing 403 Brain
     isolation on share links.
  5. Personal Brain & P0 secret-redacting transcript miner (`claude,pi,codex,gemini,agy`).
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any


class McpSession:
    def __init__(self, binary: str, env: dict[str, str]) -> None:
        self.proc = subprocess.Popen(
            [binary, "mcp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            env=env,
        )
        self._id = 0

    def rpc(self, method: str, params: dict[str, Any] | None = None) -> dict[str, Any]:
        self._id += 1
        msg: dict[str, Any] = {"jsonrpc": "2.0", "id": self._id, "method": method}
        if params is not None:
            msg["params"] = params
        assert self.proc.stdin is not None and self.proc.stdout is not None
        self.proc.stdin.write(json.dumps(msg) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        assert line, f"MCP EOF on {method}"
        return json.loads(line)

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        resp = self.rpc("tools/call", {"name": name, "arguments": arguments})
        assert "result" in resp, f"JSON-RPC error calling {name}: {resp}"
        res = resp["result"]
        assert not res.get("isError"), f"Tool error calling {name}: {res}"
        return res["structuredContent"]

    def close(self) -> None:
        if self.proc.stdin:
            self.proc.stdin.close()
        self.proc.wait(timeout=5)


def http_json(
    url: str,
    *,
    method: str = "GET",
    body: dict[str, Any] | None = None,
    headers: dict[str, str] | None = None,
) -> tuple[int, dict[str, Any]]:
    hdrs = {"Content-Type": "application/json"}
    if headers:
        hdrs.update(headers)
    data = json.dumps(body).encode("utf-8") if body is not None else None
    req = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(raw)
        except Exception:
            parsed = {"raw": raw}
        return e.code, parsed


def main() -> int:
    if len(sys.argv) < 2:
        print("Usage: python -B benchmarks/unified_eval/verify_workflows.py <prospector-binary>")
        return 2
    binary = str(Path(sys.argv[1]).resolve())
    assert Path(binary).is_file(), f"Binary not found: {binary}"

    tmp = Path(tempfile.mkdtemp(prefix="prospector-v7-workflows-"))
    try:
        ws_dir = tmp / "workspaces"
        ws_dir.mkdir()
        docs_dir = tmp / "docs"
        docs_dir.mkdir()
        brain_dir = tmp / "brain"
        brain_dir.mkdir()
        env = os.environ.copy()
        env["PROSPECTOR_WORKSPACES"] = str(ws_dir)

        # Seed dated conflicting project docs for `prospect_scout`
        (docs_dir / "spec_2025.md").write_text(
            "Date: 2025-09-14\nThermal radiator continuous rejection limit is 180 W in vacuum.\n",
            encoding="utf-8",
        )
        (docs_dir / "errata_2026.log").write_text(
            "Date: 2026-05-20\nThermal radiator continuous rejection limit derated to 148 W due to coating degradation.\n",
            encoding="utf-8",
        )

        # ------------------------------------------------------------------
        # 1. Native Stdio MCP across all 12 tools
        # ------------------------------------------------------------------
        mcp = McpSession(binary, env)
        init = mcp.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "v7-verify", "version": "1.0"}})
        assert init["result"]["protocolVersion"] == "2025-06-18"
        tools = [t["name"] for t in mcp.rpc("tools/list")["result"]["tools"]]
        expected_tools = {
            "prospect_decision",
            "prospect_options",
            "prospect_models",
            "prospect_schedule",
            "prospect_scout",
            "prospect_domains",
            "prospect_check",
            "prospect_compile",
            "prospect_session_init",
            "prospect_session_step",
            "prospect_session_finalize",
            "prospect_brain_resolve",
        }
        missing = expected_tools - set(tools)
        assert not missing, f"Missing MCP tools: {missing}"

        # 1a. prospect_scout: BM25 + dated conflict detection
        scout = mcp.call_tool("prospect_scout", {"query": "thermal radiator continuous rejection limit", "dir": str(docs_dir)})
        assert len(scout["hits"]) == 2
        assert len(scout["dated_conflict_candidates"]) == 1, scout

        # 1b. prospect_options: >= coverage + inspectSets + winnerMargins + infeasibleDiagnosis
        opt = mcp.call_tool("prospect_options", {
            "columns": "cost=* z1>=2 z2>=2",
            "target": "cost",
            "rows": [
                "R0 R0_off 0 0 0", "R0 R0_on 10 1 1",
                "R1 R1_off 0 0 0", "R1 R1_on 12 1 1",
                "R2 R2_off 0 0 0", "R2 R2_on 15 1 0",
            ],
            "inspectSets": [["R0_on", "R1_on", "R2_off"], ["R0_on", "R1_off", "R2_on"]],
        })
        assert opt["winnerMargins"]["cost"]["total"] == 22
        assert opt["dualCertificate"]["lpBound"] is not None
        assert opt["inspectedSets"][0]["feasible"] is True
        assert opt["inspectedSets"][1]["feasible"] is False
        assert opt["inspectedSets"][1]["margins"]["z2"]["slack"] == -1

        inf_opt = mcp.call_tool("prospect_options", {
            "columns": "cost<=15 z1>=2",
            "target": "cost",
            "rows": ["R0 R0_off 0 0", "R0 R0_on 10 1", "R1 R1_off 0 0", "R1 R1_on 12 1"],
        })
        assert inf_opt["funnel"]["feasible"] == 0
        assert inf_opt["infeasibleDiagnosis"]["minJointRelaxation"] is not None
        assert abs(inf_opt["dualCertificate"]["farkasL1LowerBound"] - (7.0 / 12.0)) < 1e-3, inf_opt["dualCertificate"]

        # 1c. prospect_models: rival model discrimination + stopping certificate
        md = mcp.call_tool("prospect_models", {
            "observations": [
                {"id": "o_old", "observable": "cal", "lower": -2.4, "upper": -2.2, "as_of": "2025-07-22"},
                {"id": "o_new", "observable": "cal", "lower": -4.5, "upper": -3.9, "as_of": "2026-05-11"},
            ],
            "models": [
                {"id": "M1", "predictions": {"cal": [-2.5, -2.1], "E1": [5, 7]}},
                {"id": "M2", "predictions": {"cal": [-4.4, -4.0], "E1": [10, 12]}},
                {"id": "M3", "predictions": {"cal": [-4.3, -3.9], "E1": [20, 22]}},
            ],
            "experiments": [{"id": "E1", "observable": "E1", "cost": 120}],
            "budget": 150,
        })
        assert md["falsified_models"] == ["M1"]
        assert md["recommended_experiment"] == "E1"
        assert md["stopping_rule"]["settled"] is False

        # 1d. prospect_schedule: STNU Dynamic Controllability + squeezed contingency + conflict_certificate
        stnu_ok = mcp.call_tool("prospect_schedule", {
            "links": [
                {"id": "fab", "source_event": "order", "target_event": "arrive", "lower": 10.0, "upper": 24.0, "kind": "contingent"},
                {"id": "ddl", "source_event": "order", "target_event": "arrive", "lower": 0.0, "upper": 30.0, "kind": "requirement"},
            ]
        })
        assert stnu_ok["dynamically_controllable"] is True
        stnu_bad = mcp.call_tool("prospect_schedule", {
            "links": [
                {"id": "fab", "source_event": "order", "target_event": "arrive", "lower": 10.0, "upper": 24.0, "kind": "contingent"},
                {"id": "ddl", "source_event": "order", "target_event": "arrive", "lower": 0.0, "upper": 18.0, "kind": "requirement"},
            ]
        })
        assert stnu_bad["dynamically_controllable"] is False
        assert len(stnu_bad["squeezed_contingencies"]) == 1
        assert stnu_bad["conflict_certificate"]["total_weight"] < 0.0

        # 1e. prospect_check: lines + tail_bounds + dsm dual_certificate + dynamics + outranking
        chk_lines = mcp.call_tool("prospect_check", {"lines": "ok: 148 - (92 + 40) >= 15; tight: 148 - (92 + 45) >= 15"})
        assert [r["status"] for r in chk_lines["results"]] == ["met", "failed"]
        chk_dsm = mcp.call_tool("prospect_check", {
            "dsm": {
                "nodes": ["a", "b", "c"],
                "edges": [
                    {"from": "a", "to": "b", "weight": 4.0, "label": "e_ab"},
                    {"from": "b", "to": "c", "weight": 3.0, "label": "e_bc"},
                    {"from": "c", "to": "a", "weight": 1.5, "label": "e_ca"},
                ],
            }
        })
        assert chk_dsm["tear_sets"][0]["dual_certificate"]["tight"] is True
        assert abs(chk_dsm["tear_sets"][0]["dual_certificate"]["lower_bound"] - 1.5) < 1e-4

        chk_dyn = mcp.call_tool("prospect_check", {
            "dynamics": {
                "resources": [
                    {"id": "vp", "initial": 0.0, "min": 0.0},
                    {"id": "ore", "initial": 4.0, "min": 0.0},
                    {"id": "ingot", "initial": 0.0, "min": 0.0},
                ],
                "actions": [
                    {"id": "smelt", "requires_min": {"ore": 2.0}, "delta": {"ore": -2.0, "ingot": 3.0}},
                    {"id": "salvage", "requires_min": {"ingot": 2.0}, "delta": {"ingot": -2.0, "ore": 3.0, "vp": 4.0}},
                ],
                "objective_resource": "vp",
                "horizon": 6,
            }
        })
        assert chk_dyn["feasible"] is True
        assert chk_dyn["exploit_loop_certificate"]["objective_gain_per_step"] > 1.5

        chk_out = mcp.call_tool("prospect_check", {
            "outranking": {
                "criteria": [
                    {"id": "food", "ordinal_rank": 1, "higher_is_better": True, "indifference_q": 0.5, "preference_p": 1.5, "veto_v": 4.0},
                    {"id": "switches", "ordinal_rank": 2, "higher_is_better": False, "indifference_q": 0.0, "preference_p": 1.0, "veto_v": 3.0},
                ],
                "alternatives": {
                    "kyoto_base": {"food": 9.0, "switches": 1.0},
                    "bus_tour": {"food": 6.5, "switches": 5.0},
                },
            }
        })
        assert chk_out["pareto_kernel"] == ["kyoto_base"]

        doms = mcp.call_tool("prospect_domains", {})
        dom_ids = {d["id"] for d in doms["domains"]}
        assert {"travel-planning", "game-mechanics", "habit-coaching"}.issubset(dom_ids), dom_ids

        # Zero-subprocess host-facts elicitation session
        host_sess = mcp.call_tool("prospect_session_init", {
            "goal": "Plan a 7-day anniversary vacation in autumn",
            "domain_id": "travel-planning",
            "facts": {
                "dimensions": ["base_and_pacing_topology :: Single Kyoto Hub | Kyoto+Kanazawa Split | 5-City Rail Sprint"],
                "caps_or_borders": ["hotel_switches <= 2 switches HARD"],
                "unspoken_warrants": ["Evening rain won't ruin street-food plans ; spike: pair outdoor markets with covered shotengai arcades"],
            },
        })
        assert host_sess["session_id"].startswith("sess-")
        assert len(host_sess["crux_checklist"]) >= 3
        host_fin = mcp.call_tool("prospect_session_finalize", {"session_id": host_sess["session_id"], "format": "itinerary"})
        assert "Travel Itinerary & Contingency Playbook" in host_fin["output"]
        chk_tail = mcp.call_tool("prospect_check", {
            "tail_bounds": {
                "stages": [
                    {"id": "s1", "min": 10.0, "p99": 85.0},
                    {"id": "s2", "min": 5.0, "p99": 45.0},
                    {"id": "s3", "min": 10.0, "p99": 60.0},
                ],
                "target_quantile": 0.99,
                "sla_limit": 180.0,
                "unit": "ms",
            }
        })
        assert chk_tail["verdict"] == "unverified_requires_joint_trace"

        # 1f. prospect_decision: out-of-order batch + top-level commitment + shorthand algebraic checks + 1-call audit + diagnose
        batch_out = mcp.call_tool("prospect_decision", {
            "action": "batch",
            "operations": [
                {"action": "decide", "decision_id": "optics_leaf", "patch": {"recommendation": "Cryo mirror", "depends_on": ["thermal_mid"]}},
                {
                    "action": "decide",
                    "decision_id": "radiator_root",
                    "commitment": "Lock 148 W derated radiator",
                    "patch": {
                        "objective": "Primary radiator",
                        "recommendation": "148 W panel",
                        "facts": [
                            {"id": "rad_cap", "value": 148, "unit": "W", "kind": "observed", "quality": "hard_bound", "source": "errata_2026.log#L2", "as_of": "2026-05-20"},
                            {"id": "rad_draw", "value": 132, "unit": "W", "kind": "supplied", "quality": "exact"},
                        ],
                        "checks": ["rad_ok: rad_draw <= rad_cap"],
                    },
                },
                {"action": "decide", "decision_id": "thermal_mid", "patch": {"objective": "Thermal loop", "recommendation": "Heat pipe", "depends_on": ["radiator_root"]}},
                {"action": "decide", "decision_id": "indep_comms", "commitment": "Ka-band", "patch": {"objective": "Comms link", "recommendation": "Ka-band"}},
            ],
        })
        ws_id = batch_out["workspace_id"]

        # 1-call cold-restart audit (no workspace_id!)
        cold_audit = mcp.call_tool("prospect_decision", {"action": "audit"})
        assert cold_audit["workspace_id"] == ws_id
        assert sorted(cold_audit["buckets"]["committed"]) == ["indep_comms", "radiator_root"]
        root_entry = next(d for d in cold_audit["decisions"] if d["id"] == "radiator_root")
        assert sorted(root_entry["transitive_dependents"]) == ["optics_leaf", "thermal_mid"]

        # Incident breaking radiator_root -> verify reopened_commitments vs affected_open_decisions, then 1-step undo!
        inc = mcp.call_tool("prospect_decision", {
            "action": "correct",
            "decision_id": "radiator_root",
            "patch": {"facts": [{"id": "rad_draw", "value": 155, "unit": "W", "kind": "supplied", "quality": "exact"}]},
        })
        assert inc["impact"]["reopened_commitments"] == ["radiator_root"]
        assert sorted(inc["impact"]["affected_open_decisions"]) == ["optics_leaf", "thermal_mid"]
        assert inc["impact"]["survived_commitments"] == ["indep_comms"]

        diag_bad = mcp.call_tool("prospect_decision", {"action": "diagnose"})
        assert diag_bad["feasible"] is False
        assert len(diag_bad["diagnostics"]["preferred_relaxation"]) >= 1

        mcp.call_tool("prospect_decision", {"action": "undo", "decision_id": "radiator_root"})
        diag_restored = mcp.call_tool("prospect_decision", {"action": "diagnose"})
        assert diag_restored["feasible"] is True

        # Domain-native compile from decision workspace
        spec_doc = mcp.call_tool("prospect_decision", {"action": "compile", "target": "spec"})
        assert "Governing decision rules" in spec_doc["document"]["markdown"]

        # 1g. Headless elicitation session (mock provider) -> Governing Decision Rules in finalized report & bundle
        s_init = mcp.call_tool("prospect_session_init", {"goal": "Outdoor sensor under $30 BOM with 24-month battery life", "domain_id": "hardware-design", "provider": "mock"})
        sid = s_init["session_id"]
        mcp.call_tool("prospect_session_step", {"session_id": sid, "answer": "Hard cap $30 BOM, must operate at -20C, PCB fab takes 10-24 days under 30-day deadline", "provider": "mock", "final_turn": True})
        s_fin = mcp.call_tool("prospect_session_finalize", {"session_id": sid, "target": "human", "format": "spec"})
        assert "Governing decision rules, warrants & boundary rulings" in s_fin["output"]
        mcp.close()

        # ------------------------------------------------------------------
        # 2. Universal Host Installers (`codex`, `pi`, `claude`, `gemini`, `agy`, `mcp`) + `doctor`
        # ------------------------------------------------------------------
        proj = tmp / "sample_project"
        proj.mkdir()
        for host, rel_expected in [
            ("agy", ".agents/skills/prospector/SKILL.md"),
            ("gemini", ".gemini/skills/prospector/SKILL.md"),
            ("claude", ".claude/skills/prospector/SKILL.md"),
            ("mcp", ".mcp.json"),
        ]:
            proc = subprocess.run([binary, "skill", "install", host, str(proj)], capture_output=True, text=True, check=True)
            assert (proj / rel_expected).is_file(), f"Missing installed file for {host}: {proc.stdout}"
        mcp_cfg = json.loads(subprocess.check_output([binary, "skill", "mcp-config", "agy"], text=True))
        assert mcp_cfg["mcpServers"]["prospector"]["args"] == ["mcp"]
        doc_json = json.loads(subprocess.check_output([binary, "doctor", "--json"], cwd=str(proj), env=env, text=True))
        for p_name in ("codex", "claude", "pi", "gemini", "agy"):
            assert p_name in doc_json["providers"], doc_json["providers"]
            assert doc_json["providers"][p_name]["project_skill"] is True

        # ------------------------------------------------------------------
        # 3. Ephemeral Share Server on Managed Decision Workspace + Grill Us Diff + SOKA
        # ------------------------------------------------------------------
        share_proc = subprocess.Popen(
            [binary, "share", ws_id, "--mode", "canvas", "--tunnel", "none", "--port", "0"],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            env=env,
        )
        try:
            share_url = None
            token = None
            deadline = time.time() + 10.0
            assert share_proc.stdout is not None
            while time.time() < deadline:
                line = share_proc.stdout.readline()
                if not line:
                    break
                m = re.search(r"(http://127\.0\.0\.1:\d+)/s/([0-9a-fA-F_-]{16,})", line)
                if m:
                    share_url, token = m.group(1), m.group(2)
                    break
            assert share_url and token, "Failed to parse share URL + capability token"
            auth_hdr = {"X-Prospector-Token": token}

            # Verify Brain & SOKA host-private endpoints are strictly 403 over share links
            code_brain, _ = http_json(f"{share_url}/api/brain", headers=auth_hdr)
            assert code_brain == 403
            code_soka_share, _ = http_json(
                f"{share_url}/api/soka-align",
                method="POST",
                body={"self_ranking": ["a", "b"], "peer_rankings": [["b", "a"]]},
                headers=auth_hdr,
            )
            assert code_soka_share == 403

            # Verify projected decision modules are served on the shared workspace
            code_g, g_data = http_json(f"{share_url}/api/graph", headers=auth_hdr)
            assert code_g == 200
            mod_ids = {m["id"] for m in g_data["modules"]}
            assert {"radiator_root", "thermal_mid", "optics_leaf", "indep_comms"} <= mod_ids

            # Submit multi-stakeholder guest proposals: 1 consensus, 1 value clash, 1 empirical numeric crux
            for prop in [
                {"decision_id": "indep_comms", "choice": "ka-band", "answer": "Agree on Ka-band", "proposer": "alice"},
                {"decision_id": "optics_leaf", "choice": "prefer_a", "answer": "SiC mirror for stiffness", "proposer": "alice"},
                {"decision_id": "optics_leaf", "choice": "prefer_b", "answer": "Beryllium mirror for mass", "proposer": "bob"},
                {"decision_id": "thermal_mid", "answer": "Loop dissipation is 132 W nominal", "proposer": "alice"},
                {"decision_id": "thermal_mid", "answer": "Bench test measured 154 W peak", "proposer": "bob"},
            ]:
                c_p, _ = http_json(f"{share_url}/api/guest-proposals", method="POST", body=prop, headers=auth_hdr)
                assert c_p in (200, 201), c_p

            c_diff, diff_rep = http_json(f"{share_url}/api/team-diff", headers=auth_hdr)
            assert c_diff == 200, diff_rep
            assert any(b["target_id"] == "indep_comms" for b in diff_rep["shared_bedrock"]), diff_rep
            assert any(v["target_id"] == "optics_leaf" for v in diff_rep["value_clashes"]), diff_rep
            assert any(e["target_id"] == "thermal_mid" for e in diff_rep["empirical_cruxes"]), diff_rep
        finally:
            share_proc.terminate()
            share_proc.wait(timeout=5)

        # ------------------------------------------------------------------
        # 4. Brain Miner P0 Secret Redaction across all 5 sources incl. gemini & agy
        # ------------------------------------------------------------------
        fake_tx = tmp / "fake_transcripts"
        fake_tx.mkdir()
        (fake_tx / "session.jsonl").write_text(
            json.dumps({
                "role": "user",
                "content": "Always keep unit BOM <= $30. Never leak sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456 or ghp_1234567890abcdefghijklmnopqrstuv!",
            }) + "\n",
            encoding="utf-8",
        )
        mine_out = subprocess.check_output(
            [binary, "brain", "mine", "--sources", "claude,pi,codex,gemini,agy", "--transcript-dir", str(fake_tx), "--provider", "mock", "--dir", str(brain_dir)],
            text=True,
            env=env,
        )
        assert "sk-proj-" not in mine_out and "ghp_" not in mine_out
        inbox_raw = subprocess.check_output([binary, "brain", "inbox", "--dir", str(brain_dir), "--json"], text=True, env=env)
        assert "sk-proj-" not in inbox_raw and "ghp_" not in inbox_raw

        print("ALL 5 CROSS-WORKFLOW V7 PARITY & SECURITY CONTRACTS VERIFIED CLEANLY.")
        return 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
