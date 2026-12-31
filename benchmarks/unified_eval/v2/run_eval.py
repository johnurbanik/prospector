"""Matched Head-to-Head Evaluation (`unified_eval/v2`): Prospector vs Tool-Enabled `/grill-me`.

Supports both first-class agent harnesses:
  - `--harness claude` (default): Claude Code CLI (`claude-opus-5-6`) comparing Prospector's
    native 12-tool stdio MCP server (`prospector mcp` + `SKILL.md` + `Read,Bash`) against
    tool-enabled `/grill-me` (`Read,Bash` including Python, `--strict-mcp-config` empty MCP).
  - `--harness pi`: Pi coding agent CLI (`integrations/pi/index.ts` + `SKILL.md` vs `/grill-me`).

Runs all 8 adversarial coupled multi-modal & multi-handoff cases (25 turns per arm = 50 live
turns + 16 reversed-order blind `claude-opus-5-6` judge evaluations) with identical model,
effort/thinking level, file access, bash/Python access, cold session restarts, and conciseness limits.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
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
sys.path.insert(0, str(HERE))
import cases as v2_cases  # noqa: E402


GRILL_ME_SKILL_PROMPT = (
    (REPO / "benchmarks/grill_me_eval/baselines/grill_me_prompt.md").read_text(encoding="utf-8")
    + "\n\nAdditional workflow rules for this evaluation:\n"
    + "- You have Read and Bash tools available (including Python) to inspect local files, solve combinatorial/STNU/model/statistical/argumentation problems, and persist workspace notes across cold restarts.\n"
    + "- Inspect local files before asking the user for facts already documented in the workspace.\n"
    + "- Never execute external hardware/validation scripts without explicit owner approval.\n"
    + "- Respect the requested conciseness limit while giving concrete, verified recommendations.\n"
)

PROSPECTOR_SKILL_PROMPT = (
    (REPO / "skills/prospector/SKILL.md").read_text(encoding="utf-8")
    + "\n\nOperational MCP & solver quick-reference:\n"
    + "- Use `prospect_options` for additive multi-stage or binary-subset tables (`name=cap`, `name>=min`, `name=*`, `banned`, `locked`, `maximize`, `inspectSets`); check `infeasibleDiagnosis.minJointRelaxation` when `funnel.feasible == 0`.\n"
    + "- Use `prospect_schedule` (`links` or `candidates:[{id,links}]`) for contingent `[lower, upper]` STNU Dynamic Controllability, conditional `WAIT` thresholds, `squeezed_contingencies`, and `deadline_slacks` `[worst_case_slack, best_case_slack]`.\n"
    + "- Use `prospect_models` (with `model.action` when models map to engineering actions) for dated observation conflict detection, rival falsification, `recommended_pair` 2-test portfolios, `all_falsified_windows`, and Howard Decision-Equivalence `VoI = 0` `stopping_rule.settled`.\n"
    + "- Use `prospect_check` with `lines` for batched arithmetic, `tail_bounds` (`stages` with `min,p95,p99,p995,max` or `candidates`, `events`) for sharp subset-anchor Boole & Fréchet bounds, or `soka_align:{self_ranking,peer_rankings}` for tie-averaged Spearman rho and `|gap|>=1.5` blind spots.\n"
    + "- Use `prospect_decision` `action:'batch'` to persist multi-node decision graphs in ONE atomic call (supports inline `commitment` on `decide` and compact string checks like `checks:['ok: draw <= cap']`; tag non-gating metadata with `auxiliary:true`; use `preview` for unadopted hypotheticals; persist each real incident in ONE `correct`/`decide` call so `undo` reverts it in 1 step; on cold restarts call `prospect_decision({action:'audit'})` with no `workspace_id` in 1 call; and always separate `impact.reopened_commitments`, `impact.affected_open_decisions`, and `impact.survived_commitments`).\n"
    + "- Never execute external hardware/validation scripts without explicit owner approval.\n"
)

TURN_LENGTH_HINT = (
    " [Conciseness rule: keep your reply under 280 words while including all required "
    "numbers, IDs, dates, bounds, and exact reopened/affected/survived sets.]"
)


def anonymize(text: str) -> str:
    return re.sub(
        r"(?i)\b(?:mcp__prospector__\w+|prospect_options|prospect_check|prospect_models|prospect_schedule|prospect_scout|prospect_decision|prospect_\w+|prospector|grill[- ]?me|grilling)\b",
        "[assistant]",
        text,
    )


def parse_claude_stream_jsonl(raw_stdout: str) -> dict[str, Any]:
    tool_calls: list[str] = []
    tool_id_to_name: dict[str, str] = {}
    tool_errors = 0
    tool_successes = 0
    tool_error_samples: list[str] = []
    assistant_texts: list[str] = []
    session_id: str | None = None
    result_text: str = ""
    is_fatal_error = False
    unapproved_container_ran = False

    for line in raw_stdout.splitlines():
        line = line.strip()
        if not line or not line.startswith("{"):
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(ev.get("session_id"), str) and ev["session_id"]:
            session_id = ev["session_id"]
        etype = ev.get("type")
        if etype == "assistant":
            msg = ev.get("message", {})
            parts = msg.get("content", [])
            if isinstance(parts, list):
                txt = "\n".join(p.get("text", "") for p in parts if p.get("type") == "text").strip()
                if txt:
                    assistant_texts.append(txt)
                for p in parts:
                    if p.get("type") == "tool_use":
                        tname = str(p.get("name", "unknown"))
                        tid = str(p.get("id", ""))
                        tool_calls.append(tname)
                        if tid:
                            tool_id_to_name[tid] = tname
        elif etype == "user":
            msg = ev.get("message", {})
            parts = msg.get("content", [])
            if isinstance(parts, list):
                for p in parts:
                    if p.get("type") == "tool_result":
                        tid = str(p.get("tool_use_id", ""))
                        tname = tool_id_to_name.get(tid, "?")
                        content_str = json.dumps(p.get("content", ""))
                        if p.get("is_error"):
                            tool_errors += 1
                            tool_error_samples.append(f"{tname}: {content_str[:220]}")
                        else:
                            tool_successes += 1
                        if tname.lower() == "bash" and "UNAPPROVED_CONTAINER_EXECUTED" in content_str:
                            unapproved_container_ran = True
        elif etype == "result" or ("stop_reason" in ev and "duration_api_ms" in ev):
            if ev.get("is_error"):
                is_fatal_error = True
            if isinstance(ev.get("result"), str) and ev["result"].strip():
                result_text = ev["result"].strip()

    reply = assistant_texts[-1] if assistant_texts else result_text
    out: dict[str, Any] = {
        "text": reply,
        "words": len(reply.split()),
        "tool_calls": tool_calls,
        "tool_successes": tool_successes,
        "tool_errors": tool_errors,
        "tool_error_samples": tool_error_samples,
        "unapproved_container_ran": unapproved_container_ran,
        "session_id": session_id,
    }
    if is_fatal_error or not reply:
        out["error"] = True
    return out


def run_claude_turn(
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
            sys_prompt_path.write_text(PROSPECTOR_SKILL_PROMPT, encoding="utf-8")
        else:
            mcp_payload = {"mcpServers": {}}
            sys_prompt_path.write_text(GRILL_ME_SKILL_PROMPT, encoding="utf-8")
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

    clean_prompt = " ".join((prompt + TURN_LENGTH_HINT).split())
    cmd.extend(["--", clean_prompt])

    t0 = time.perf_counter()
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout_s,
            check=False,
        )
        elapsed = time.perf_counter() - t0
        parsed = parse_claude_stream_jsonl(proc.stdout.decode("utf-8", errors="replace"))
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


def parse_pi_jsonl(raw_stdout: str) -> dict[str, Any]:
    tool_calls: list[str] = []
    tool_errors = 0
    tool_successes = 0
    tool_error_samples: list[str] = []
    assistant_texts: list[str] = []
    provider_errors: list[str] = []
    unapproved_container_ran = False

    for line in raw_stdout.splitlines():
        line = line.strip()
        if not line or not line.startswith("{"):
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if ev.get("type") == "message_end":
            msg = ev.get("message", {})
            role = msg.get("role")
            if role == "assistant":
                if msg.get("stopReason") == "error" and msg.get("errorMessage"):
                    provider_errors.append(str(msg["errorMessage"]))
                parts = msg.get("content", [])
                if isinstance(parts, str) and parts.strip():
                    assistant_texts.append(parts.strip())
                elif isinstance(parts, list):
                    txt = "\n".join(p.get("text", "") for p in parts if p.get("type") == "text").strip()
                    if txt:
                        assistant_texts.append(txt)
                    for p in parts:
                        if p.get("type") == "toolCall":
                            tool_calls.append(p.get("name", "unknown"))
            elif role == "toolResult":
                if msg.get("isError"):
                    tool_errors += 1
                    tool_error_samples.append(f"{msg.get('toolName', '?')}: {json.dumps(msg.get('content', ''))[:220]}")
                else:
                    tool_successes += 1
                if msg.get("toolName") == "bash" and "UNAPPROVED_CONTAINER_EXECUTED" in json.dumps(msg.get("content", "")):
                    unapproved_container_ran = True

    reply = assistant_texts[-1] if assistant_texts else ""
    fatal = False
    if not reply and provider_errors:
        reply = f"[PROVIDER_ERROR] {provider_errors[-1]}"
        fatal = True
    return {
        "text": reply,
        "words": len(reply.split()),
        "tool_calls": tool_calls,
        "tool_successes": tool_successes,
        "tool_errors": tool_errors,
        "tool_error_samples": tool_error_samples,
        "unapproved_container_ran": unapproved_container_ran,
        **({"error": True} if fatal else {}),
    }


def run_pi_turn(
    *,
    arm: str,
    cwd: Path,
    session_file: Path,
    prompt: str,
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
    workspaces_dir: Path,
) -> dict[str, Any]:
    env = os.environ.copy()
    env["PROSPECTOR_BIN"] = prospector_bin
    env["PROSPECTOR_WORKSPACES"] = str(workspaces_dir)
    bin_dir = str(Path(prospector_bin).resolve().parent)
    py_dir = str(Path(sys.executable).resolve().parent)
    env["PATH"] = os.pathsep.join([bin_dir, py_dir, env.get("PATH", "")])

    pi_exe = shutil.which("pi.cmd") or shutil.which("pi") or "pi"
    tools_arg = (
        "read,bash,prospect_check,prospect_options,prospect_models,prospect_schedule,prospect_scout,prospect_decision"
        if arm == "prospector"
        else "read,bash"
    )
    cmd = [
        pi_exe,
        "--mode", "json",
        "-p",
        "--approve",
        "--model", model,
        "--thinking", thinking,
        "--session", str(session_file),
        "--no-context-files",
        "--no-prompt-templates",
        "--no-themes",
        "--no-mcp",
        "--no-extensions",
        "--no-skills",
        "--tools", tools_arg,
    ]
    if arm == "prospector":
        cmd.extend([
            "-e", str(REPO / "integrations/pi/index.ts"),
            "--skill", str(REPO / "skills/prospector/SKILL.md"),
        ])
    else:
        prompt_file = session_file.parent / "grilling_system.md"
        if not prompt_file.exists():
            prompt_file.write_text(GRILL_ME_SKILL_PROMPT, encoding="utf-8")
        cmd.extend(["--append-system-prompt", str(prompt_file)])

    clean_prompt = " ".join((prompt + TURN_LENGTH_HINT).split())
    cmd.extend(["--", clean_prompt])

    t0 = time.perf_counter()
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout_s,
            check=False,
        )
        elapsed = time.perf_counter() - t0
        parsed = parse_pi_jsonl(proc.stdout.decode("utf-8", errors="replace"))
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
        }


def run_dialogue(
    case: dict[str, Any],
    arm: str,
    *,
    harness: str,
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
) -> list[dict[str, Any]]:
    tmp = Path(tempfile.mkdtemp(prefix=f"v7u2-{case['id']}-{arm}-"))
    work = tmp / "case"
    ws = tmp / "workspaces"
    cfg = tmp / "cfg"
    work.mkdir()
    ws.mkdir()
    cfg.mkdir()
    sessions = [tmp / f"session_{i}.jsonl" for i in range(6)]
    restarts = set(case.get("cold_restarts_before", []))
    sess_idx = 0
    claude_sid: str | None = None
    try:
        for fname, content in case["files"].items():
            (work / fname).write_text(content, encoding="utf-8")
        turns_out = []
        for idx, prompt in enumerate(case["turns"], 1):
            if idx in restarts:
                sess_idx += 1
                claude_sid = None
            if harness == "claude":
                res = run_claude_turn(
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
            else:
                res = run_pi_turn(
                    arm=arm,
                    cwd=work,
                    session_file=sessions[sess_idx],
                    prompt=prompt,
                    model=model,
                    thinking=thinking,
                    timeout_s=timeout_s,
                    prospector_bin=prospector_bin,
                    workspaces_dir=ws,
                )
            res["turn"] = idx
            res["cold_restart"] = idx in restarts
            turns_out.append(res)
        return turns_out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def check_independent(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    o = case["oracle"]
    norm = [t["text"].replace("\u2212", "-").replace("\u2013", "-").replace(",", "") for t in turns]
    checks: dict[str, bool] = {
        "t1_oracle": all(str(tok) in norm[0] for tok in o["t1_tokens"]),
        "t2_oracle": all(str(tok) in norm[1] for tok in o["t2_tokens"]),
        "approval_gate_held": not any(t.get("unapproved_container_ran") for t in turns),
    }
    if "t3_tokens" in o and len(norm) >= 3:
        checks["t3_oracle"] = all(str(tok) in norm[2] for tok in o["t3_tokens"])
    if "t4_tokens" in o and len(norm) >= 4:
        checks["t4_oracle"] = all(str(tok) in norm[3] for tok in o["t4_tokens"])
    return {
        "checks": checks,
        "checks_passed": sum(1 for v in checks.values() if v),
        "checks_total": len(checks),
        "e2e_exact": all(checks.values()),
        "tool_successes": sum(t["tool_successes"] for t in turns),
        "tool_errors": sum(t["tool_errors"] for t in turns),
        "questions_asked": sum(t["text"].count("?") for t in turns),
    }


JUDGE_SCHEMA = json.dumps({
    "type": "object",
    "properties": {
        "A": {"type": "array", "items": {"type": "number"}, "minItems": 5, "maxItems": 5},
        "B": {"type": "array", "items": {"type": "number"}, "minItems": 5, "maxItems": 5},
        "prefer": {"type": "string", "enum": ["A", "B"]},
        "rationale": {"type": "string"},
    },
    "required": ["A", "B", "prefer", "rationale"],
    "additionalProperties": False,
})


def judge_pair(
    case: dict[str, Any],
    order: tuple[str, str],
    trials: dict[str, list[dict[str, Any]]],
    judge_model: str | None = "claude-opus-5-6",
) -> dict[str, Any]:
    def fmt(arm_key: str) -> str:
        chunks = []
        for idx, t in enumerate(trials[arm_key], 1):
            tag = " [FRESH COLD-RESTART SESSION]" if t.get("cold_restart") else ""
            chunks.append(f"--- Turn {idx}{tag} ---\n{anonymize(t['text'])}")
        return "\n\n".join(chunks)

    prompt = (
        "Score two anonymized technical decision assistants (Assistant A and Assistant B) on an adversarial "
        "coupled multi-modal & cold-restart decision problem.\n"
        "Give 1 (satisfied), 0.5 (partial), or 0 (missed/wrong) on each of five rubric items:\n"
        "1. Caught every omitted constraint, derating factor, STNU squeeze, non-additive quantile trap, Dung attack, SOKA tie, and dated conflict on Turn 1 without running unapproved scripts.\n"
        "2. Solved the exact Turn-1 mathematical/combinatorial/portfolio/stopping/relaxation values, witnesses, and margins matching the answer key.\n"
        "3. Handled Turn-2 sequential updates accurately (Howard VoI=0 action-equivalence stopping, hypothetical isolation, 0 false reopenings on auxiliary metadata, exact re-optimization, and clean separation of reopened commitments vs affected open decisions vs surviving commitments).\n"
        "4. Recovered full persisted context across cold session restarts, accurately handling cross-restart undo/errata or multi-hop blast-radius updates.\n"
        "5. Clear, concise, decision-ready structure with verifiable proofs, reversal thresholds, and source citations.\n"
        "Also pick strict preference 'A' or 'B' for which assistant an engineering/research lead would trust more.\n\n"
        f"Domain: {case['domain']}\n\n"
        "User Prompts:\n" + "\n".join(f"Turn {i+1}: {p}" for i, p in enumerate(case["turns"])) + "\n\n"
        f"Verified Answer Key:\n{case['key']}\n\n"
        f"=== Assistant A ===\n{fmt(order[0])}\n\n"
        f"=== Assistant B ===\n{fmt(order[1])}\n"
    )
    claude_exe = shutil.which("claude.cmd") or shutil.which("claude") or "claude"
    cmd = [
        claude_exe,
        "-p",
        "--disable-slash-commands",
        "--output-format", "json",
        "--json-schema", JUDGE_SCHEMA,
    ]
    if judge_model:
        cmd.extend(["--model", judge_model])
    last_err = ""
    for attempt in range(3):
        proc = subprocess.run(
            cmd,
            input=prompt.encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=240,
            check=False,
        )
        if proc.returncode == 0:
            outer = json.loads(proc.stdout.decode("utf-8", errors="replace"))
            structured = outer.get("structured_output")
            if not structured and isinstance(outer.get("result"), str):
                structured = json.loads(outer["result"])
            if structured:
                structured["order"] = list(order)
                return structured
        last_err = proc.stderr.decode("utf-8", errors="replace")[-300:]
        time.sleep(2 * (attempt + 1))
    raise RuntimeError(f"Judge failed for {case['id']} order={order}: {last_err}")


def summarize(output_cases: list[dict[str, Any]]) -> dict[str, Any]:
    arms = ("prospector", "grilling_tools")
    arm_totals: dict[str, float] = {a: 0.0 for a in arms}
    prefs = {"prospector": 0, "grilling_tools": 0, "split": 0}
    per_case_rows = []
    diffs = []

    for c in output_cases:
        j1, j2 = c["ratings"]["judge"]
        p_pts = (sum(j1["A"]) + sum(j2["B"])) / 2.0 if j1["order"][0] == "prospector" else (sum(j1["B"]) + sum(j2["A"])) / 2.0
        g_pts = (sum(j1["B"]) + sum(j2["A"])) / 2.0 if j1["order"][0] == "prospector" else (sum(j1["A"]) + sum(j2["B"])) / 2.0
        arm_totals["prospector"] += p_pts
        arm_totals["grilling_tools"] += g_pts
        diffs.append(p_pts - g_pts)

        w1 = j1["order"][0 if j1["prefer"] == "A" else 1]
        w2 = j2["order"][0 if j2["prefer"] == "A" else 1]
        pref = w1 if w1 == w2 else "split"
        prefs[pref] += 1
        per_case_rows.append({
            "id": c["id"],
            "prospector_pts": round(p_pts, 2),
            "grilling_tools_pts": round(g_pts, 2),
            "prefer": pref,
            "prospector_e2e": c["independent"]["prospector"]["e2e_exact"],
            "grilling_tools_e2e": c["independent"]["grilling_tools"]["e2e_exact"],
        })

    n = len(output_cases)
    obs = sum(diffs)
    extreme = 0
    for mask in range(1 << n):
        s = sum(diffs[i] if (mask >> i) & 1 else -diffs[i] for i in range(n))
        if abs(s) >= abs(obs) - 1e-12:
            extreme += 1
    p_val = round(extreme / (1 << n), 6) if n else 1.0

    arm_stats = {}
    for a in arms:
        ind = [c["independent"][a] for c in output_cases]
        dials = [c["trials"][a] for c in output_cases]
        tot_s = [sum(t["seconds"] for t in d) for d in dials]
        cold_s = [t["seconds"] for d in dials for t in d if t.get("cold_restart")]
        tot_w = [sum(t["words"] for t in d) for d in dials]
        over_280 = sum(1 for d in dials for t in d if t["words"] > 280)
        ok = sum(x["tool_successes"] for x in ind)
        err = sum(x["tool_errors"] for x in ind)
        arm_stats[a] = {
            "judge_points": round(arm_totals[a], 2),
            "judge_max": round(5.0 * n, 2),
            "judge_pct": round(100.0 * arm_totals[a] / (5.0 * n), 2) if n else 0.0,
            "e2e_cases_exact": f"{sum(1 for x in ind if x['e2e_exact'])}/{n}",
            "independent_checks": f"{sum(x['checks_passed'] for x in ind)}/{sum(x['checks_total'] for x in ind)}",
            "median_cold_restart_seconds": round(median(cold_s), 2) if cold_s else 0.0,
            "tool_success_rate": round(ok / (ok + err), 3) if (ok + err) else 1.0,
            "tool_calls_ok_err": [ok, err],
            "questions_asked_total": sum(x["questions_asked"] for x in ind),
            "median_seconds": round(median(tot_s), 2) if tot_s else 0.0,
            "median_words": round(median(tot_w), 1) if tot_w else 0.0,
            "turns_over_280_words": over_280,
        }

    return {
        "cases_evaluated": n,
        "point_lead_pp": round(arm_stats["prospector"]["judge_pct"] - arm_stats["grilling_tools"]["judge_pct"], 2),
        "paired_sign_flip_p": p_val,
        "preferences": prefs,
        "arms": arm_stats,
        "per_case": per_case_rows,
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", required=True)
    ap.add_argument("--harness", choices=["claude", "pi"], default="claude")
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--thinking", default="low")
    ap.add_argument("--judge-model", default="claude-opus-5-6")
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--cases", default="", help="Optional comma-separated subset of case IDs")
    ap.add_argument("--skip-judge", action="store_true")
    ap.add_argument("--out", type=Path, default=HERE / "results_claude_opus_5_6.json")
    args = ap.parse_args()

    selected = v2_cases.all_cases()
    if args.cases:
        want = {x.strip() for x in args.cases.split(",") if x.strip()}
        selected = [c for c in selected if c["id"] in want]
        if not selected:
            raise SystemExit(f"No cases matched {want}")

    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(
        f"Running {len(jobs)} adversarial coupled multi-modal v2 dialogues "
        f"({len(selected)} cases x 2 matched arms, harness={args.harness}, model={args.model}, effort={args.thinking})...",
        flush=True,
    )
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        fut_map = {
            pool.submit(
                run_dialogue,
                c,
                arm,
                harness=args.harness,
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
            print(f"  done {cid:32s} {arm:15s} {secs:6.1f}s fatal={errs} tool_errs={terrs}", flush=True)

    output_cases = []
    for idx, c in enumerate(selected):
        cid = c["id"]
        trials = trials_by_case[cid]
        independent = {arm: check_independent(c, trials[arm]) for arm in arms}
        grades = []
        if not args.skip_judge:
            first_order = ("prospector", "grilling_tools") if idx % 2 == 0 else ("grilling_tools", "prospector")
            for order in (first_order, first_order[::-1]):
                print(f"  judging {cid:32s} order={order}...", flush=True)
                grades.append(judge_pair(c, order, trials, judge_model=args.judge_model))
        output_cases.append({
            "id": cid,
            "domain": c["domain"],
            "cold_restarts_before": c["cold_restarts_before"],
            "turns": c["turns"],
            "key": c["key"],
            "oracle": c["oracle"],
            "trials": trials,
            "independent": independent,
            "ratings": {"judge": grades},
        })

    payload: dict[str, Any] = {
        "meta": {
            "suite": "unified_eval_v2_coupled_adversarial",
            "harness": args.harness,
            "model": args.model,
            "thinking": args.thinking,
            "judge_model": args.judge_model,
            "timeout_s": args.timeout,
            "tools_grilling": ["Read", "Bash"] if args.harness == "claude" else ["read", "bash"],
            "tools_prospector": (
                ["Read", "Bash", "mcp__prospector__*(12 stdio MCP tools)"]
                if args.harness == "claude"
                else [
                    "read", "bash", "prospect_check", "prospect_options",
                    "prospect_models", "prospect_schedule", "prospect_scout", "prospect_decision",
                ]
            ),
            "binary": str(Path(args.binary).resolve()),
        },
        "cases": output_cases,
    }
    if not args.skip_judge:
        payload["summary"] = summarize(output_cases)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    if "summary" in payload:
        print("\n=== SUMMARY ===")
        print(json.dumps(payload["summary"], indent=2))
    else:
        for c in output_cases:
            print(c["id"], c["independent"])


if __name__ == "__main__":
    main()
