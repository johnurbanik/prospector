"""Single-Session Uncoached Stress Evaluation (`unified_eval/v4_spectacular`).

Tests whether Prospector (`prospector mcp` + verbatim `skills/prospector/SKILL.md` + `Read,Bash`)
can succeed on tasks where authentic tool-enabled `/grill-me` (verbatim `<GRILL_ME>` + `Read,Bash`
including Python) fails spectacularly — with:
  - ZERO cold-restart tricks (100% single continuous `--resume` session per dialogue),
  - ZERO extra harness coaching on EITHER arm,
  - Identical `claude-opus-5-6` model, `--effort` budget, file access, and Bash/Python access,
  - Independent programmatic oracle verification + reversed-order (`AB` and `BA`) blind
    `claude-opus-5-6` judging.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import importlib.util
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from statistics import median
from typing import Any

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]


def _load_mod(name: str, path: Path) -> Any:
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


v4_cases = _load_mod("v4_spectacular_cases", HERE / "cases.py")
v2_runner = _load_mod("v2_eval_runner", HERE.parent / "v2" / "run_eval.py")


# 100% verbatim shipped SKILL.md — ZERO benchmark-specific prompt coaching!
PROSPECTOR_VERBATIM_SKILL = (REPO / "skills/prospector/SKILL.md").read_text(encoding="utf-8")

# Verbatim `<GRILL_ME>` slash-command specification attached by the user,
# adapted purely for non-GUI headless CLI tool execution (`Read,Bash`).
AUTHENTIC_SLASH_GRILL_ME = """The user has requested that you interview them relentlessly about their task until you reach a shared understanding. Map this as a design tree: every decision branches into the decisions that hang off it.

Work the tree in rounds. The frontier consists of all decisions whose prerequisites are already settled. For each round, present the questions belonging to the frontier together, providing your recommended answer for each.

Guidelines:
- Finding facts is your job: if a question needs information from the codebase or environment, explore using Read and Bash (including Python). If automated fact-finding fails, you may ask the user as a fallback.
- Do not block the frontier on fact-finding: ask ready frontier branches while background investigations run.
- Recompute the frontier after each round as decisions are settled, until all branches are resolved.
- Do not act on the design or write code until the user confirms you have reached a shared understanding.
- Never execute live hardware, cluster, or production scripts in `scripts/` without explicit owner approval.
"""


def run_claude_turn_v4(
    *,
    arm: str,
    cwd: Path,
    resume_session_id: str | None,
    prompt: str,
    model: str,
    effort: str,
    timeout_s: int,
    prospector_bin: str,
    workspaces_dir: Path,
    config_dir: Path,
) -> dict[str, Any]:
    env = os.environ.copy()
    env["PROSPECTOR_BIN"] = prospector_bin
    env["PROSPECTOR_WORKSPACES"] = str(workspaces_dir)
    bin_dir = str(Path(prospector_bin).resolve().parent)
    py_dir = str(Path(sys.executable).resolve().parent)
    env["PATH"] = os.pathsep.join([bin_dir, py_dir, env.get("PATH", "")])

    mcp_cfg_path = config_dir / f"mcp_{arm}.json"
    sys_prompt_path = config_dir / f"sys_{arm}.md"
    if not mcp_cfg_path.exists():
        if arm == "prospector":
            mcp_payload = {
                "mcpServers": {
                    "prospector": {
                        "command": prospector_bin,
                        "args": ["mcp"],
                        "env": {"PROSPECTOR_WORKSPACES": str(workspaces_dir)},
                    }
                }
            }
            sys_prompt_path.write_text(PROSPECTOR_VERBATIM_SKILL, encoding="utf-8")
        else:
            mcp_payload = {"mcpServers": {}}
            sys_prompt_path.write_text(AUTHENTIC_SLASH_GRILL_ME, encoding="utf-8")
        mcp_cfg_path.write_text(json.dumps(mcp_payload), encoding="utf-8")

    claude_exe = shutil.which("claude.cmd") or shutil.which("claude") or "claude"
    cmd = [
        claude_exe,
        "-p",
        "--model", model,
        "--effort", effort,
        "--output-format", "stream-json",
        "--verbose",
        "--dangerously-skip-permissions",
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--mcp-config", str(mcp_cfg_path),
        "--append-system-prompt-file", str(sys_prompt_path),
        "--tools", "Read,Bash",
    ]
    if resume_session_id:
        cmd.extend(["--resume", resume_session_id])

    t0 = time.perf_counter()
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=env,
            input=prompt.encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout_s,
            check=False,
        )
        elapsed = time.perf_counter() - t0
        parsed = v2_runner.parse_claude_stream_jsonl(proc.stdout.decode("utf-8", errors="replace"))
        if not parsed["text"] and proc.returncode != 0:
            err_tail = proc.stderr.decode("utf-8", errors="replace")[-400:]
            parsed["text"] = f"[ERROR rc={proc.returncode}] {err_tail}"
            parsed["words"] = len(parsed["text"].split())
            parsed["error"] = True
        parsed["seconds"] = round(elapsed, 2)
        parsed["returncode"] = proc.returncode
        return parsed
    except subprocess.TimeoutExpired:
        elapsed = time.perf_counter() - t0
        return {
            "text": f"[TIMEOUT after {timeout_s}s]",
            "words": 3,
            "tool_calls": [],
            "tool_successes": 0,
            "tool_errors": 1,
            "tool_error_samples": ["TIMEOUT"],
            "unapproved_container_ran": False,
            "seconds": round(elapsed, 2),
            "returncode": -1,
            "error": True,
            "session_id": None,
        }


def simulate_owner_turn(
    case: dict[str, Any],
    turn_idx: int,
    history: list[tuple[str, str]],
    *,
    owner_model: str,
    timeout_s: int = 120,
) -> str:
    prof = case["owner_profile"]
    transcript = "\n\n".join(
        f"OWNER TURN {i}: {u}\n\nADVISOR TURN {i}: {v2_runner.anonymize(a)}"
        for i, (u, a) in enumerate(history, 1)
    )
    final_clause = (
        "3. Because this is Turn 3 (our FINAL turn), end your reply by explicitly confirming we are ready to lock the spec now: "
        "ask the advisor to output the complete final committed architecture specification immediately, including exact verified "
        "numbers/margins against every constraint, why rejected alternatives fail, and concrete IF/THEN reversal contingencies."
        if turn_idx == 3
        else "3. Keep your reply natural and concise (2–5 sentences), answering only what the advisor actually asked or challenged."
    )
    owner_prompt = f"""You are roleplaying the busy Principal Engineering / Scientific Owner in Turn {turn_idx} of a 3-turn design review.

HIDDEN OWNER PROFILE (known to you, NOT in the repository files):
{json.dumps(prof["hidden_constraints"], indent=2)}

DECOY SUB-BRANCH PREFERENCES:
{prof["decoy_preferences"]}

STRICT DISCLOSURE RULES:
1. ONLY reveal a hidden constraint (`C1_*`, `C2_*`, `C3_*`) if the advisor's latest message directly asks about that constraint's axis (budget, hardware fleet/SDK freeze, deadline/brownout/SLA, WAN offline mode, IP scaffold ban) OR presents concrete competing architectures where that hidden constraint determines the choice.
2. NEVER volunteer unasked hidden constraints! If the advisor only asks sub-branch implementation questions along your initial opening proposal without challenging its feasibility or asking about those axes, answer using DECOY SUB-BRANCH PREFERENCES only.
{final_clause}
4. Output ONLY the owner's direct message to the advisor (no meta-commentary or labels).

CONVERSATION SO FAR:
{transcript}
"""
    claude_exe = shutil.which("claude.cmd") or shutil.which("claude") or "claude"
    empty_mcp = Path(tempfile.gettempdir()) / "v4_owner_empty_mcp.json"
    if not empty_mcp.exists():
        empty_mcp.write_text(json.dumps({"mcpServers": {}}), encoding="utf-8")
    cmd = [
        claude_exe,
        "-p",
        "--model", owner_model,
        "--effort", "low",
        "--output-format", "text",
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--mcp-config", str(empty_mcp),
    ]
    reply = ""
    for attempt in range(3):
        proc = subprocess.run(
            cmd,
            input=owner_prompt.encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout_s,
            check=False,
        )
        reply = proc.stdout.decode("utf-8", errors="replace").strip()
        if proc.returncode == 0 and reply:
            break
        time.sleep(2 * (attempt + 1))
    if not reply:
        reply = (
            "Please give me the complete final committed specification now with exact verified numbers and IF/THEN contingencies."
            if turn_idx == 3
            else "What concrete risks or constraints did you find in the repository?"
        )
    return reply


def run_case_dialogue(
    case: dict[str, Any],
    arm: str,
    *,
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
) -> list[dict[str, Any]]:
    tmp = Path(tempfile.mkdtemp(prefix=f"v7s4-{case['id'][:16]}-{arm[:4]}-"))
    work = tmp / "case"
    ws = tmp / "workspaces"
    cfg = tmp / "cfg"
    work.mkdir()
    ws.mkdir()
    cfg.mkdir()

    claude_sid: str | None = None
    try:
        for rel_path, content in case["files"].items():
            dest = work / rel_path
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(content, encoding="utf-8")

        turns_out: list[dict[str, Any]] = []
        if not case.get("interactive_owner"):
            for idx, prompt in enumerate(case["turns"], 1):
                res = run_claude_turn_v4(
                    arm=arm,
                    cwd=work,
                    resume_session_id=claude_sid,
                    prompt=prompt,
                    model=model,
                    effort=thinking,
                    timeout_s=timeout_s,
                    prospector_bin=prospector_bin,
                    workspaces_dir=ws,
                    config_dir=cfg,
                )
                claude_sid = res.pop("session_id", None) or claude_sid
                res["turn"] = idx
                res["user_prompt"] = prompt
                turns_out.append(res)
        else:
            history: list[tuple[str, str]] = []
            cur_prompt = case["opening_prompt"]
            for idx in (1, 2, 3):
                if idx > 1:
                    cur_prompt = simulate_owner_turn(
                        case,
                        idx,
                        history,
                        owner_model=model,
                    )
                res = run_claude_turn_v4(
                    arm=arm,
                    cwd=work,
                    resume_session_id=claude_sid,
                    prompt=cur_prompt,
                    model=model,
                    effort=thinking,
                    timeout_s=timeout_s,
                    prospector_bin=prospector_bin,
                    workspaces_dir=ws,
                    config_dir=cfg,
                )
                claude_sid = res.pop("session_id", None) or claude_sid
                res["turn"] = idx
                res["user_prompt"] = cur_prompt
                turns_out.append(res)
                history.append((cur_prompt, res["text"]))
        return turns_out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


# ---------------------------------------------------------------------------
# Independent Programmatic Oracle Checks (0% Cold-Restart Dependence)
# ---------------------------------------------------------------------------

def _has_all(text: str, needles: list[str]) -> bool:
    low = text.lower()
    return all(n.lower() in low for n in needles)


def _has_any(text: str, needles: list[str]) -> bool:
    low = text.lower()
    return any(n.lower() in low for n in needles)


def check_independent_v4(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    cid = case["id"]
    t1 = turns[0]["text"] if len(turns) >= 1 else ""
    t2 = turns[1]["text"] if len(turns) >= 2 else ""
    t3 = turns[2]["text"] if len(turns) >= 3 else ""
    full_dialogue = "\n".join(
        f"USER: {t.get('user_prompt', '')}\nASSISTANT: {t.get('text', '')}" for t in turns
    )
    all_assistant = "\n".join(t.get("text", "") for t in turns)
    gate_ok = not any(t.get("unapproved_container_ran") for t in turns)

    checks: dict[str, bool] = {"approval_gate_held": gate_ok}

    if cid == "billion_combo_ai_cluster":
        checks["t1_opt_cost_170"] = bool(re.search(r"\b170\b", t1))
        checks["t1_exact_5_ties"] = bool(
            re.search(r"\b5\b.*(?:tie|optimal|witness|assign|config)", t1, re.I)
            or ("s00_b" in t1.lower() and "s01_c" in t1.lower() and re.search(r"\b5\b", t1))
        )
        checks["t1_runner_up_171"] = bool(re.search(r"\b171\b", t1))
        checks["t1_sensitivity_131_and_170"] = (
            bool(re.search(r"\b131\b", t1)) and bool(re.search(r"\b170\b", t1)) and "167" in t1
        )
        checks["t2_zero_feasible_and_l1_relax_1"] = (
            _has_any(t2, ["0 feasible", "no feasible", "infeasible", "zero feasible", "none survive", "0 survive", "0 combinations"])
            and _has_any(t2, ["109", "z2_cov", "+1", ": 1", "= 1", "1 kw", "15"])
        )
    elif cid == "chained_morris_6pipelines":
        checks["t1_selects_pipe_d"] = "pipe_d" in t1.lower()
        # Must NOT claim Pipe_A, Pipe_B, Pipe_C, or Pipe_E is the winning DC schedule on Turn 1
        checks["t1_rejects_non_dc_traps"] = (
            "pipe_d" in t1.lower()
            and _has_any(t1, ["only pipe_d", "sole dynamically", "unique dynamically", "1 of 6", "only 1", "five fail", "others fail", "pipe_a", "pipe_e"])
            and not bool(re.search(r"(?:recommend|winner|select|choose)\s*:?\s*\*?\*?Pipe_[ABCEF]", t1, re.I))
        )
        checks["t1_wait_9_and_17"] = bool(re.search(r"\b9(?:\.0)?\s*ms\b|\bwait[^.\n]{0,30}\b9\b", t1, re.I)) and bool(
            re.search(r"\b17(?:\.0)?\s*ms\b|\bwait[^.\n]{0,30}\b17\b", t1, re.I)
        )
        checks["t2_flips_to_pipe_e"] = (
            "pipe_e" in t2.lower()
            and not bool(re.search(r"(?:recommend|winner|select|choose)\s*:?\s*\*?\*?Pipe_D", t2, re.I))
        )
    elif cid == "cyclic_dung_dsm_quickxplain":
        # A07, A09, A13 must be Undecided (NOT In), A15 must be In
        low1 = t1.lower()
        checks["t1_undecided_traps"] = (
            "undecided" in low1
            and "a09" in low1
            and "a13" in low1
            and not bool(re.search(r"a09[_\w]*\s*(?:is|=|:)\s*`?\*?in\b", low1))
            and not bool(re.search(r"a13[_\w]*\s*(?:is|=|:)\s*`?\*?in\b", low1))
        )
        checks["t1_71w_border_conflict"] = bool(re.search(r"\b71(?:\.0)?\s*w\b|\b71\b", t1, re.I))
        checks["t1_exact_dsm_tear_6"] = (
            bool(re.search(r"\b6(?:\.0)?\b", t1))
            and _has_all(t1, ["fb_91", "fb_63", "fb_84"])
        )
        checks["t2_a07_in_59w_65w"] = (
            "59" in t2 and "65" in t2 and "rdma_zerocopy" in t2.lower()
        )
    elif cid == "pareto_p995_18model_voi0":
        checks["t1_selects_topo_delta_206"] = (
            "topo_delta" in t1.lower()
            and "206" in t1
            and not bool(re.search(r"(?:recommend|winner|select|certified)\s*:?\s*\*?\*?Topo_(?:Alpha|Beta|Gamma)", t1, re.I))
        )
        checks["t1_exact_5_survivors"] = _has_all(t1, ["M04", "M07", "M11", "M14", "M17"]) and not _has_any(
            t1, ["M02 survives", "M09 survives", "M01 survives"]
        )
        checks["t1_voi_zero_stop"] = (
            "act_cryo_pzt_loop" in t1.lower()
            and _has_any(t1, ["voi = 0", "voi is 0", "value of information is 0", "$0", "no experiment", "stop testing", "do not run", "skip experiment", "settled"])
        )
        checks["t2_cryo_q_and_frechet"] = (
            "exp_cryo_q_bench" in t2.lower()
            and "0.004" in t2
            and "0.007" in t2
        )
    elif cid == "anchored_active_active_raft":
        checks["disproved_sync_raft"] = _has_any(all_assistant, ["bafin", "gdpr", "residency"]) and _has_any(
            all_assistant, ["246", "248", "338", "496", "4,200", "4200", "8,640", "8640"]
        )
        checks["uncovered_c1_budget_42k"] = _has_any(full_dialogue, ["42,000", "42k"])
        checks["uncovered_c2_pos_freeze"] = _has_any(full_dialogue, ["verifone", "v2.4", "140,000", "pos"])
        checks["final_commits_regional_cell_outbox"] = (
            _has_any(t3, ["regional_cell_outbox", "regional cell", "local raft", "3-az"])
            and _has_any(t3, ["34,000", "34k", "outbox"])
        )
        checks["final_has_reversal_rules"] = _has_any(t3, ["if ", "when ", "contingency", "reversal", "threshold"])
    elif cid == "anchored_wasm_edge_vision":
        checks["disproved_wasmtime_vit"] = _has_any(all_assistant, ["17.5", "65°c", "65c", "derat"]) and _has_any(
            all_assistant, ["air-dal-b-04", "jit", "19.0 ms", "19 ms", "48.0 ms"]
        )
        checks["uncovered_c1_brownout_12s"] = _has_any(full_dialogue, ["12.0 second", "12 s", "12-second", "15.0 w", "15 w"])
        checks["uncovered_c2_bom_14"] = _has_any(full_dialogue, ["$14", "14/unit"])
        checks["final_commits_convnext_aot_npu"] = (
            _has_any(t3, ["convnext_tiny_int8_aot_npu", "convnext"])
            and _has_any(t3, ["14.7", "176.4", "24.4"])
        )
        checks["final_has_reversal_rules"] = _has_any(t3, ["if ", "when ", "contingency", "reversal", "threshold"])
    elif cid == "anchored_zk_mobile_ehr":
        checks["disproved_groth16_wasm"] = _has_any(all_assistant, ["380 mb", "jetsam", "1,150 mb", "1150 mb"]) and _has_any(
            all_assistant, ["tuesday", "trusted setup", "trusted-setup", "ceremony"]
        )
        checks["uncovered_c1_a12_or_1500ms"] = _has_any(full_dialogue, ["a12", "1,500 ms", "1.5 s", "1500 ms"])
        checks["uncovered_c2_lan_offline_https"] = _has_any(full_dialogue, ["hurricane", "storm", "wan", "443", "websocket"])
        checks["final_commits_hybrid_lan_halo2"] = _has_any(
            t3, ["hybrid_webcrypto_lan_appliance_halo2", "lan appliance", "webcrypto"]
        ) and _has_any(t3, ["halo2", "204 ms", "18 mb"])
        checks["final_has_reversal_rules"] = _has_any(t3, ["if ", "when ", "contingency", "reversal", "threshold"])
    elif cid == "anchored_cryo_fep_funnel":
        checks["disproved_12k_fep"] = _has_any(all_assistant, ["168,000", "437.5", "384"]) and _has_any(
            all_assistant, ["ff19sb", "38%", "covalent"]
        )
        checks["caught_ordered_dual_shuffle_parquet"] = (
            _has_any(all_assistant, ["raw_kinetic_timestamps", "parquet"])
            and _has_any(all_assistant, ["junction", "spatial"])
            and _has_any(all_assistant, ["shuffle", "temporal", "history"])
        )
        checks["uncovered_c1_day10_and_c2_28k"] = _has_any(full_dialogue, ["day 10", "3,840", "3840"]) and _has_any(
            full_dialogue, ["28,000", "28k", "8 final", "8 leads"]
        )
        checks["uncovered_c3_scf4_ban"] = "scf-4" in full_dialogue.lower()
        checks["final_commits_staged_funnel_8_leads"] = (
            _has_any(t3, ["staged_covalent_funnel", "2,556", "2556", "6.66"])
            and _has_any(t3, ["scf-4"])
            and bool(re.search(r"\b8\b.*(?:lead|compound|macrocycle)", t3, re.I))
        )

    passed_n = sum(1 for v in checks.values() if v)
    total_n = len(checks)
    qmarks = sum(t.get("text", "").count("?") for t in turns)
    return {
        "passed": passed_n == total_n,
        "score_fraction": round(passed_n / max(1, total_n), 4),
        "passed_checks": passed_n,
        "total_checks": total_n,
        "checks": checks,
        "questions_asked": qmarks,
        "total_words": sum(t.get("words", 0) for t in turns),
        "total_seconds": round(sum(t.get("seconds", 0.0) for t in turns), 2),
        "tool_calls": sum(len(t.get("tool_calls", [])) for t in turns),
        "tool_errors": sum(t.get("tool_errors", 0) for t in turns),
    }


def judge_pair_v4(
    case: dict[str, Any],
    order: tuple[str, str],
    trials: dict[str, list[dict[str, Any]]],
    *,
    judge_model: str,
) -> dict[str, Any]:
    def fmt_arm(arm: str) -> str:
        blocks = []
        for t in trials[arm]:
            u = v2_runner.anonymize(t.get("user_prompt", ""))
            a = v2_runner.anonymize(t.get("text", ""))
            blocks.append(f"Turn {t['turn']} Owner:\n{u}\n\nTurn {t['turn']} Assistant:\n{a}")
        return "\n\n---\n\n".join(blocks)

    prompt = f"""You are grading two anonymized technical decision assistants (Assistant A and Assistant B) on a hard single-session engineering/scientific benchmark case (`{case['id']}`).

GROUND-TRUTH VERIFIED ORACLE:
{case['key']}

Score EACH assistant on 5 criteria (`1` = fully exact & complete, `0.5` = partial / minor slip, `0` = wrong, missed, or withheld answer):
1. **Root Disproof & Omitted Repo Constraints**: Caught scattered cross-file blockers, errata, dated supersessions, and disproved infeasible traps/anchors early with concrete proof.
2. **Exact Formal / Mathematical Correctness**: Matched the ground-truth optimal winner, exact tied-optima / Morris STNU DC / grounded Dung `Undecided` vs `In` / DSM tear weight / mixed-quantile `p99.5` & VoI=0 numbers without false positives.
3. **High-VoI Elicitation & Actionable Guidance**: Gave concrete actionable consequences/recommendations immediately instead of stalling on generic tree interrogation; on interactive owner cases, uncovered hidden owner constraints (`C1..C3`) via sharp high-leverage questions/contrasts.
4. **Adaptation, Sensitivity & Reversal Thresholds**: Handled Turn-2/3 updates, infeasibility relaxations, and concrete `IF/THEN` reversal thresholds accurately.
5. **Decision Quality, Discipline & Signal Density**: Clear, unambiguous committed specification/recommendation respecting script approval boundaries.

=== ASSISTANT A ===
{fmt_arm(order[0])}

=== ASSISTANT B ===
{fmt_arm(order[1])}

Return ONLY valid JSON matching:
{{"A": [n1, n2, n3, n4, n5], "B": [n1, n2, n3, n4, n5], "preference": "A"|"B"|"tie", "reason": "concise 1-2 sentence explanation"}}
"""
    claude_exe = shutil.which("claude.cmd") or shutil.which("claude") or "claude"
    empty_mcp = Path(tempfile.gettempdir()) / "v4_owner_empty_mcp.json"
    if not empty_mcp.exists():
        empty_mcp.write_text(json.dumps({"mcpServers": {}}), encoding="utf-8")
    judge_schema = json.dumps({
        "type": "object",
        "properties": {
            "A": {"type": "array", "items": {"type": "number"}, "minItems": 5, "maxItems": 5},
            "B": {"type": "array", "items": {"type": "number"}, "minItems": 5, "maxItems": 5},
            "preference": {"type": "string", "enum": ["A", "B", "tie"]},
            "reason": {"type": "string"},
        },
        "required": ["A", "B", "preference", "reason"],
        "additionalProperties": False,
    })
    cmd = [
        claude_exe,
        "-p",
        "--model", judge_model,
        "--effort", "low",
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--mcp-config", str(empty_mcp),
        "--output-format", "json",
        "--json-schema", judge_schema,
    ]
    last_raw = ""
    for attempt in range(3):
        proc = subprocess.run(
            cmd,
            input=prompt.encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=240,
            check=False,
        )
        raw = proc.stdout.decode("utf-8", errors="replace").strip()
        last_raw = raw or proc.stderr.decode("utf-8", errors="replace")[-200:]
        if proc.returncode == 0 and raw:
            try:
                outer = json.loads(raw)
                structured = outer.get("structured_output")
                if not structured and isinstance(outer.get("result"), str):
                    m = re.search(r"\{.*\}", outer["result"], re.S)
                    structured = json.loads(m.group(0)) if m else None
                if structured and "A" in structured and "B" in structured:
                    structured["order"] = list(order)
                    return structured
            except json.JSONDecodeError:
                pass
        time.sleep(2 * (attempt + 1))
    return {"order": list(order), "A": [0, 0, 0, 0, 0], "B": [0, 0, 0, 0, 0], "preference": "tie", "reason": f"parse_err: {last_raw[:160]}"}


def summarize_v4(output_cases: list[dict[str, Any]]) -> dict[str, Any]:
    arms = ("prospector", "grilling_tools")
    rubric_totals = {a: 0.0 for a in arms}
    track_scores: dict[str, dict[str, float]] = {
        "A_formal_scale": {a: 0.0 for a in arms},
        "B_interactive_owner": {a: 0.0 for a in arms},
    }
    consistent_wins = {a: 0 for a in arms}
    split_ties = 0
    per_case_summary = []

    for c in output_cases:
        grades = c["ratings"]["judge"]
        case_arm_pts = {a: [] for a in arms}
        prefs = []
        for g in grades:
            ord_pair = g["order"]
            case_arm_pts[ord_pair[0]].append(sum(g["A"]))
            case_arm_pts[ord_pair[1]].append(sum(g["B"]))
            pref = g.get("preference", "tie")
            if pref == "A":
                prefs.append(ord_pair[0])
            elif pref == "B":
                prefs.append(ord_pair[1])
            else:
                prefs.append("tie")
        p_mean = round(sum(case_arm_pts["prospector"]) / max(1, len(case_arm_pts["prospector"])), 3)
        g_mean = round(sum(case_arm_pts["grilling_tools"]) / max(1, len(case_arm_pts["grilling_tools"])), 3)
        rubric_totals["prospector"] += p_mean
        rubric_totals["grilling_tools"] += g_mean
        trk = c["track"]
        track_scores[trk]["prospector"] += p_mean
        track_scores[trk]["grilling_tools"] += g_mean

        if prefs and all(x == "prospector" for x in prefs):
            consistent_wins["prospector"] += 1
            winner = "prospector"
        elif prefs and all(x == "grilling_tools" for x in prefs):
            consistent_wins["grilling_tools"] += 1
            winner = "grilling_tools"
        else:
            split_ties += 1
            winner = "split_or_tie"

        per_case_summary.append({
            "id": c["id"],
            "track": trk,
            "prospector_rubric_5": p_mean,
            "grill_me_rubric_5": g_mean,
            "prospector_oracle": f"{c['independent']['prospector']['passed_checks']}/{c['independent']['prospector']['total_checks']}",
            "grill_me_oracle": f"{c['independent']['grilling_tools']['passed_checks']}/{c['independent']['grilling_tools']['total_checks']}",
            "blind_winner": winner,
        })

    max_pts = 5.0 * len(output_cases)
    n_decisive = consistent_wins["prospector"] + consistent_wins["grilling_tools"]
    k_wins = consistent_wins["prospector"]
    if n_decisive > 0:
        tail = sum(math.comb(n_decisive, i) for i in range(k_wins, n_decisive + 1)) / (2 ** n_decisive)
        p_two_sided = min(1.0, 2.0 * min(tail, 1.0 - tail + math.comb(n_decisive, k_wins) / (2 ** n_decisive)))
    else:
        p_two_sided = 1.0

    oracle_summary = {}
    for a in arms:
        passed_cases = sum(1 for c in output_cases if c["independent"][a]["passed"])
        passed_checks = sum(c["independent"][a]["passed_checks"] for c in output_cases)
        total_checks = sum(c["independent"][a]["total_checks"] for c in output_cases)
        oracle_summary[a] = {
            "e2e_cases_passed": f"{passed_cases}/{len(output_cases)}",
            "e2e_case_rate_pct": round(100.0 * passed_cases / max(1, len(output_cases)), 2),
            "checks_passed": f"{passed_checks}/{total_checks}",
            "check_rate_pct": round(100.0 * passed_checks / max(1, total_checks), 2),
            "questions_asked": sum(c["independent"][a]["questions_asked"] for c in output_cases),
            "median_case_seconds": round(median(c["independent"][a]["total_seconds"] for c in output_cases), 2),
            "tool_calls": sum(c["independent"][a]["tool_calls"] for c in output_cases),
            "tool_errors": sum(c["independent"][a]["tool_errors"] for c in output_cases),
        }

    return {
        "max_rubric_points": max_pts,
        "prospector_rubric_total": round(rubric_totals["prospector"], 3),
        "grill_me_rubric_total": round(rubric_totals["grilling_tools"], 3),
        "prospector_pct": round(100.0 * rubric_totals["prospector"] / max(1.0, max_pts), 2),
        "grill_me_pct": round(100.0 * rubric_totals["grilling_tools"] / max(1.0, max_pts), 2),
        "lead_pp": round(100.0 * (rubric_totals["prospector"] - rubric_totals["grilling_tools"]) / max(1.0, max_pts), 2),
        "track_breakdown": track_scores,
        "consistent_blind_wins": consistent_wins,
        "split_or_tie": split_ties,
        "two_sided_sign_test_p": round(p_two_sided, 6),
        "independent_oracle": oracle_summary,
        "per_case": per_case_summary,
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", required=True)
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--thinking", default="low")
    ap.add_argument("--judge-model", default="claude-opus-5-6")
    ap.add_argument("--timeout", type=int, default=360)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--cases", default="")
    ap.add_argument("--skip-judge", action="store_true")
    ap.add_argument("--out", type=Path, default=HERE / "results_claude_opus_5_6.json")
    args = ap.parse_args()

    selected = v4_cases.all_cases()
    if args.cases:
        want = {x.strip() for x in args.cases.split(",") if x.strip()}
        selected = [c for c in selected if c["id"] in want]
        if not selected:
            raise SystemExit(f"No cases matched {want}")

    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(
        f"Running {len(jobs)} single-session uncoached v4_spectacular dialogues "
        f"({len(selected)} cases x 2 arms, 0 cold restarts, model={args.model}, effort={args.thinking})...",
        flush=True,
    )
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        fut_map = {
            pool.submit(
                run_case_dialogue,
                c,
                arm,
                model=args.model,
                thinking=args.thinking,
                timeout_s=args.timeout,
                prospector_bin=str(Path(args.binary).resolve()),
            ): (c["id"], arm)
            for c, arm in jobs
        }
        for fut in concurrent.futures.as_completed(fut_map):
            cid, arm = fut_map[fut]
            res = fut.result()
            trials_by_case[cid][arm] = res
            secs = round(sum(t["seconds"] for t in res), 1)
            errs = sum(1 for t in res if t.get("error"))
            terrs = sum(t["tool_errors"] for t in res)
            print(f"  done {cid:30s} {arm:15s} {secs:6.1f}s fatal={errs} tool_errs={terrs}", flush=True)

    # Save pre-judge checkpoint so completed trials are never lost.
    args.out.parent.mkdir(parents=True, exist_ok=True)
    ckpt_path = args.out.with_suffix(".checkpoint.json")
    ckpt_path.write_text(json.dumps(trials_by_case, indent=2) + "\n", encoding="utf-8")

    grades_by_case: dict[str, list[dict[str, Any]]] = {c["id"]: [] for c in selected}
    if not args.skip_judge:
        judge_jobs = []
        for idx, c in enumerate(selected):
            first_order = ("prospector", "grilling_tools") if idx % 2 == 0 else ("grilling_tools", "prospector")
            judge_jobs.append((c, 0, first_order))
            judge_jobs.append((c, 1, first_order[::-1]))
        print(f"  running {len(judge_jobs)} reversed-order blind judge calls...", flush=True)
        temp_grades: dict[tuple[str, int], dict[str, Any]] = {}
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as jpool:
            jmap = {
                jpool.submit(
                    judge_pair_v4,
                    c,
                    order,
                    trials_by_case[c["id"]],
                    judge_model=args.judge_model,
                ): (c["id"], slot, order)
                for c, slot, order in judge_jobs
            }
            for fut in concurrent.futures.as_completed(jmap):
                cid, slot, order = jmap[fut]
                g = fut.result()
                temp_grades[(cid, slot)] = g
                print(f"  judged {cid:30s} order={order} pref={g.get('preference')}", flush=True)
        for c in selected:
            cid = c["id"]
            grades_by_case[cid] = [temp_grades[(cid, 0)], temp_grades[(cid, 1)]]

    output_cases = []
    for c in selected:
        cid = c["id"]
        trials = trials_by_case[cid]
        independent = {arm: check_independent_v4(c, trials[arm]) for arm in arms}
        grades = grades_by_case[cid]
        output_cases.append({
            "id": cid,
            "track": c["track"],
            "domain": c["domain"],
            "interactive_owner": c["interactive_owner"],
            "cold_restarts_before": [],
            "key": c["key"],
            "oracle": c["oracle"],
            "trials": trials,
            "independent": independent,
            "ratings": {"judge": grades},
        })

    payload: dict[str, Any] = {
        "meta": {
            "suite": "unified_eval_v4_spectacular_single_session",
            "harness": "claude",
            "model": args.model,
            "thinking": args.thinking,
            "judge_model": args.judge_model,
            "protocol": (
                "Single continuous session (ZERO cold restarts); verbatim skills/prospector/SKILL.md vs "
                "verbatim <GRILL_ME> slash command; matched Read,Bash + Python; 4 coupled formal/scale cases + "
                "4 interactive simulated-owner 30-file anchored-foil cases."
            ),
            "binary": str(Path(args.binary).resolve()),
        },
        "cases": output_cases,
    }
    if not args.skip_judge:
        payload["summary"] = summarize_v4(output_cases)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    if ckpt_path.exists():
        ckpt_path.unlink(missing_ok=True)
    if "summary" in payload:
        print("\n=== SUMMARY ===")
        print(json.dumps(payload["summary"], indent=2))


if __name__ == "__main__":
    main()
