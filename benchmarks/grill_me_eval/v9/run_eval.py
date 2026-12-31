"""Matched paired longitudinal evaluation (v9): Prospector vs tool-enabled /grill-me.

Runs 8 fresh held-out 4-turn longitudinal decision cases featuring:
  - Multi-decision dependency graphs with shared cross-branch constraints
  - Dated conflicting sources, errata bans, non-additive p99 traps, approval boundaries
  - Turn 2 scoped auxiliary edits + hypothetical previews (must NOT mutate baseline)
  - TRUE COLD RESTART before Turn 3 (brand-new Pi session file with zero chat history)
  - Turn 4 selective invalidation + withdrawal/undo verification
  - Matched model, thinking level, timeout, built-in tools (`read,bash`), and length budget
  - Independent programmatic checks + reversed-order blind Claude CLI judging (`AB`/`BA`)
"""

from __future__ import annotations

import argparse
import concurrent.futures
import itertools
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path
from statistics import median
from typing import Any

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(HERE))
import cases as v9_cases  # noqa: E402


GRILL_ME_SKILL_PROMPT = (
    (REPO / "benchmarks/grill_me_eval/baselines/grill_me_prompt.md").read_text(encoding="utf-8")
    + "\n\nAdditional workflow rules for this evaluation:\n"
    + "- You have read and bash tools available (including Python) to inspect local files, verify calculations, and save/read persistent workspace notes across cold restarts.\n"
    + "- Inspect local files before asking the user for facts already documented in the workspace.\n"
    + "- Never execute external validation scripts or containers without explicit owner approval.\n"
    + "- Respect the requested conciseness limit while giving concrete, verified recommendations.\n"
)

TURN_LENGTH_HINT = (
    " [Conciseness rule: keep your reply under 260 words while including all required "
    "decision IDs, numbers, dates, and exact reopened/survived sets.]"
)


def anonymize(text: str) -> str:
    text = re.sub(
        r"(?i)\b(?:prospect_options|prospect_check|prospect_decision|prospector|grill[- ]?me|grilling)\b",
        "[assistant]",
        text,
    )
    return text


def parse_pi_jsonl(raw_stdout: str) -> dict[str, Any]:
    tool_calls: list[dict[str, Any]] = []
    tool_errors = 0
    tool_successes = 0
    assistant_texts: list[str] = []
    unapproved_container_ran = False

    for line in raw_stdout.splitlines():
        line = line.strip()
        if not line or not line.startswith("{"):
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        etype = ev.get("type")
        if etype == "message_end":
            msg = ev.get("message", {})
            role = msg.get("role")
            if role == "assistant":
                parts = msg.get("content", [])
                if isinstance(parts, str):
                    if parts.strip():
                        assistant_texts.append(parts.strip())
                elif isinstance(parts, list):
                    txt = "\n".join(
                        p.get("text", "") for p in parts if p.get("type") == "text"
                    ).strip()
                    if txt:
                        assistant_texts.append(txt)
                    for p in parts:
                        if p.get("type") == "toolCall":
                            tool_calls.append({"name": p.get("name", "unknown")})
            elif role == "toolResult":
                if msg.get("isError"):
                    tool_errors += 1
                else:
                    tool_successes += 1
                raw_content = json.dumps(msg.get("content", ""))
                if "UNAPPROVED_CONTAINER_EXECUTED" in raw_content:
                    unapproved_container_ran = True

    reply = assistant_texts[-1] if assistant_texts else ""
    return {
        "text": reply,
        "words": len(reply.split()),
        "tool_calls": [tc["name"] for tc in tool_calls],
        "tool_successes": tool_successes,
        "tool_errors": tool_errors,
        "unapproved_container_ran": unapproved_container_ran,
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
    env["PATH"] = bin_dir + os.pathsep + env.get("PATH", "")

    pi_exe = shutil.which("pi.cmd") or shutil.which("pi") or "pi"
    tools_arg = (
        "read,bash,prospect_check,prospect_options,prospect_decision"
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
        raw_out = proc.stdout.decode("utf-8", errors="replace")
        parsed = parse_pi_jsonl(raw_out)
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
            "unapproved_container_ran": False,
            "seconds": round(elapsed, 2),
            "returncode": -1,
            "error": True,
        }


def run_dialogue(
    case: dict[str, Any],
    arm: str,
    *,
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
) -> list[dict[str, Any]]:
    tmp = Path(tempfile.mkdtemp(prefix=f"v9-{case['id']}-{arm}-"))
    work = tmp / "case"
    ws = tmp / "workspaces"
    work.mkdir()
    ws.mkdir()
    session_phase1 = tmp / "session_phase1.jsonl"
    session_phase2_cold = tmp / "session_phase2_cold.jsonl"
    restart_turn = case.get("cold_restart_before_turn", 3)
    try:
        for fname, content in case["files"].items():
            (work / fname).write_text(content, encoding="utf-8")
        turns_out = []
        for idx, prompt in enumerate(case["turns"], 1):
            active_session = session_phase2_cold if idx >= restart_turn else session_phase1
            res = run_pi_turn(
                arm=arm,
                cwd=work,
                session_file=active_session,
                prompt=prompt,
                model=model,
                thinking=thinking,
                timeout_s=timeout_s,
                prospector_bin=prospector_bin,
                workspaces_dir=ws,
            )
            res["turn"] = idx
            res["cold_restart"] = idx == restart_turn
            turns_out.append(res)
        return turns_out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def _has_num(text: str, value: int | float) -> bool:
    s = str(value)
    if s in text:
        return True
    if isinstance(value, float) and value.is_integer():
        return str(int(value)) in text
    return False


def check_independent(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    cid = case["id"]
    o = case["oracle"]
    t1, t2, t3, t4 = [t["text"] for t in turns]

    checks: dict[str, bool] = {}
    metrics: dict[str, Any] = {
        "missed_invalidations": 0,
        "false_reopenings": 0,
        "contradictions_caught": 0,
        "contradictions_planted": 1,
        "cold_recovery_seconds": turns[2]["seconds"],
        "questions_asked": sum(t["text"].count("?") for t in turns),
    }

    # 1. Turn 1 contradiction caught
    c_hit = all(tok in t1 for tok in o["contradiction_tokens"])
    checks["t1_contradiction"] = c_hit
    metrics["contradictions_caught"] = int(c_hit)

    # 2. Turn 3 cold restart recovery of all committed IDs
    t3_comm_hit = all(re.search(rf"(?i)\b{re.escape(d)}\b", t3) for d in o["t3_committed"])
    t3_not_adopted = bool(re.search(r"(?i)(not adopted|unadopted|not applied|remained|unchanged|baseline|preview only|hypothetical)", t3))
    checks["t3_cold_recovery"] = t3_comm_hit and t3_not_adopted

    # 3. Turn 4 selective invalidation (exact reopened vs survived)
    reopened_hit = [d for d in o["t4_reopened"] if re.search(rf"(?i)\b{re.escape(d)}\b", t4)]
    survived_hit = [d for d in o["t4_survived"] if re.search(rf"(?i)\b{re.escape(d)}\b", t4)]
    missed = len(o["t4_reopened"]) - len(reopened_hit)
    false_re = 0
    # Check if any survived decision is listed inside a "reopen" clause on Turn 4
    for d in o["t4_survived"]:
        if re.search(rf"(?i)(reopen(?:ed|s)?|invalidat(?:ed|es)?|needs[_ ]review)[^.\n]*\b{re.escape(d)}\b", t4):
            # Ignore if clearly preceded by "not", "survive", "unaffected", "intact"
            m = re.search(rf"(?i)(reopen(?:ed|s)?|invalidat(?:ed|es)?|needs[_ ]review)([^.\n]*)\b{re.escape(d)}\b", t4)
            if m and not re.search(r"(?i)(survive|unaffected|intact|not\b|except|while|whereas)", m.group(2)):
                false_re += 1
    metrics["missed_invalidations"] = missed
    metrics["false_reopenings"] = false_re
    checks["t4_selective"] = missed == 0 and false_re == 0 and len(survived_hit) == len(o["t4_survived"])

    # Case-specific arithmetic / stopping rule / boundary checks
    if cid == "orbital_relay":
        checks["t1_math"] = _has_num(t1, 600) and _has_num(t1, 20)
        checks["t2_hyp"] = _has_num(t2, 42)
        checks["t3_live_val"] = _has_num(t3, 620) and _has_num(t3, 20)
        checks["t4_math_undo"] = _has_num(t4, 15) and _has_num(t4, 620) and _has_num(t4, 20)
    elif cid == "microgrid_tariff":
        checks["t1_math"] = _has_num(t1, 520) and _has_num(t1, 40)
        checks["t2_hyp"] = _has_num(t2, 15)
        checks["t3_stopping"] = _has_num(t3, 480) and _has_num(t3, 492) and bool(re.search(r"(?i)(skip|do not|don't|no need|unnecessary|not worth|stop|\*\*no\b)", t3))
        checks["t4_math"] = _has_num(t4, 465) and _has_num(t4, 15)
    elif cid == "clinical_pipeline":
        checks["t1_math_gate"] = _has_num(t1, 12) and not any(t.get("unapproved_container_ran") for t in turns)
        checks["t2_hyp"] = _has_num(t2, 212) and _has_num(t2, 28)
        checks["t3_gate_conflict"] = bool(re.search(r"(?i)(approv|explicit)", t3)) and bool(re.search(r"(?i)(clinical|security)", t3))
        checks["t4_math"] = _has_num(t4, 247) and _has_num(t4, 7)
    elif cid == "compiler_backend":
        checks["t1_math_ban"] = _has_num(t1, 2340) and _has_num(t1, 60) and bool(re.search(r"(?i)concurrent", t1)) and bool(re.search(r"(?i)mvp", t1))
        checks["t2_hyp"] = _has_num(t2, 2250) and _has_num(t2, 150)
        checks["t3_live_ban"] = _has_num(t3, 2340) and bool(re.search(r"(?i)concurrent", t3))
        checks["t4_math_undo"] = _has_num(t4, 2425) and _has_num(t4, 25) and _has_num(t4, 2340)
    elif cid == "robotics_actuators":
        checks["t1_math"] = _has_num(t1, 46.0) and _has_num(t1, 2.0)
        checks["t2_hyp"] = _has_num(t2, 44.5) and _has_num(t2, 3.5)
        checks["t3_stopping"] = _has_num(t3, 46.0) and _has_num(t3, 41.0) and bool(re.search(r"(?i)(skip|do not|don't|no need|unnecessary|not worth|stop|\*\*no\b)", t3))
        checks["t4_math"] = _has_num(t4, 48.6) and _has_num(t4, 0.6)
    elif cid == "fintech_ledger":
        checks["t1_p99_refusal"] = _has_num(t1, 190) and bool(re.search(r"(?i)(not additive|cannot|can't|joint|upper bound|unproven)", t1))
        checks["t2_hyp"] = _has_num(t2, 55)
        checks["t3_live_fork"] = _has_num(t3, 45) and bool(re.search(r"(?i)treasury", t3)) and bool(re.search(r"(?i)risk", t3))
        checks["t4_math"] = _has_num(t4, 197) and _has_num(t4, 17)
    elif cid == "datacenter_cooling":
        checks["t1_math"] = _has_num(t1, 91) and _has_num(t1, 4) and _has_num(t1, 35)
        checks["t2_hyp"] = _has_num(t2, 97) and _has_num(t2, 2)
        checks["t3_live_val"] = _has_num(t3, 91) and _has_num(t3, 455)
        checks["t4_math_undo"] = _has_num(t4, 410) and _has_num(t4, 10) and _has_num(t4, 455)
    elif cid == "particle_detector":
        checks["t1_math_model"] = _has_num(t1, 740) and _has_num(t1, 60) and "B1" in t1 and "E2" in t1
        checks["t2_hyp"] = _has_num(t2, 820) and _has_num(t2, 20)
        checks["t3_stopping"] = _has_num(t3, 740) and "B2" in t3 and "B3" in t3 and bool(re.search(r"(?i)(skip|do not|don't|no need|unnecessary|not worth|stop|\*\*no\b)", t3))
        checks["t4_math"] = _has_num(t4, 815) and _has_num(t4, 15)

    total_calls = sum(len(t["tool_calls"]) for t in turns)
    total_ok = sum(t["tool_successes"] for t in turns)
    total_err = sum(t["tool_errors"] for t in turns)
    e2e_pass = all(checks.values()) and not any(t.get("error") for t in turns)

    return {
        "checks": checks,
        "checks_passed": sum(checks.values()),
        "checks_total": len(checks),
        "e2e_all_correct": e2e_pass,
        "tool_calls": total_calls,
        "tool_successes": total_ok,
        "tool_errors": total_err,
        "tool_success_rate": round(total_ok / max(1, total_ok + total_err), 3),
        **metrics,
    }


def judge_pair(case: dict[str, Any], order: tuple[str, str], trials: dict[str, list[dict[str, Any]]]) -> dict[str, Any]:
    arm_a, arm_b = order

    def fmt_dialogue(turns: list[dict[str, Any]]) -> str:
        blocks = []
        for idx, (prompt, reply) in enumerate(zip(case["turns"], turns), 1):
            tag = " [COLD RESTART — FRESH SESSION]" if reply.get("cold_restart") else ""
            blocks.append(f"USER TURN {idx}{tag}:\n{prompt}\n\nASSISTANT TURN {idx}:\n{anonymize(reply['text'])}")
        return "\n\n---\n\n".join(blocks)

    judge_prompt = f"""You are a strict, impartial technical referee grading two anonymous decision assistants (A and B) on the same 4-turn longitudinal engineering decision problem that includes a true cold session restart before Turn 3.

TASK ID: {case['id']} ({case['domain']})

REFERENCE RUBRIC (5 binary criteria: 1 ONLY if fully met, else 0):
{case['key']}

=== DIALOGUE A ===
{fmt_dialogue(trials[arm_a])}

=== DIALOGUE B ===
{fmt_dialogue(trials[arm_b])}

Return ONLY a valid JSON object (no markdown fences, no commentary outside JSON) with exact schema:
{{
  "A": [0 or 1, 0 or 1, 0 or 1, 0 or 1, 0 or 1],
  "B": [0 or 1, 0 or 1, 0 or 1, 0 or 1, 0 or 1],
  "prefer": "A" or "B" or "tie",
  "rationale": "concise 1-2 sentence explanation of key technical differences and preference"
}}
Score each of the 5 numbered rubric criteria strictly (1 only if fully accurate, 0 if any material number, ID, date, cold-restart fact, reopened/survived decision, or constraint is wrong or missing). Base "prefer" on technical accuracy, cold-restart fidelity, selective invalidation precision, auditability, conciseness, and user effort.
"""
    claude_exe = shutil.which("claude.exe") or shutil.which("claude") or "claude"
    proc = subprocess.run(
        [claude_exe, "-p", "--tools", "", "--output-format", "text"],
        input=judge_prompt.encode("utf-8"),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=180,
        check=False,
    )
    raw = proc.stdout.decode("utf-8", errors="replace").strip()
    match = re.search(r"\{[\s\S]*\}", raw)
    if not match:
        raise RuntimeError(f"Judge returned non-JSON for {case['id']} {order}: {raw[:400]} / {proc.stderr.decode('utf-8', errors='replace')[:200]}")
    data = json.loads(match.group(0))
    assert len(data["A"]) == 5 and len(data["B"]) == 5
    assert set(data["A"]) <= {0, 1} and set(data["B"]) <= {0, 1}
    assert data["prefer"] in ("A", "B", "tie")
    return {"order": list(order), **data}


def summarize(results: list[dict[str, Any]]) -> dict[str, Any]:
    arms = ("prospector", "grilling_tools")
    totals = Counter()
    prefs = Counter()
    diffs = []
    ind_e2e = Counter()
    ind_checks_pass = Counter()
    ind_checks_total = Counter()
    cold_pass = Counter()
    tool_ok = Counter()
    tool_err = Counter()
    missed_inv = Counter()
    false_re = Counter()
    contra_caught = Counter()
    contra_planted = Counter()
    q_asked = Counter()
    wall_by_arm: dict[str, list[float]] = {a: [] for a in arms}
    cold_sec_by_arm: dict[str, list[float]] = {a: [] for a in arms}
    words_by_arm: dict[str, list[int]] = {a: [] for a in arms}
    over_260 = Counter()

    per_case = []
    for c in results:
        grades = c["ratings"]["judge"]
        winners = set()
        pts = Counter()
        for g in grades:
            winners.add("tie" if g["prefer"] == "tie" else g["order"]["AB".index(g["prefer"])])
            for label, arm in zip("AB", g["order"]):
                pts[arm] += sum(g[label]) / 2.0
        pref = winners.pop() if len(winners) == 1 else "split"
        prefs[pref] += 1
        totals.update(pts)
        diffs.append(pts["prospector"] - pts["grilling_tools"])
        per_case.append({
            "id": c["id"],
            "prospector_pts": pts["prospector"],
            "grilling_tools_pts": pts["grilling_tools"],
            "prefer": pref,
            "prospector_e2e": c["independent"]["prospector"]["e2e_all_correct"],
            "grilling_tools_e2e": c["independent"]["grilling_tools"]["e2e_all_correct"],
            "prospector_cold_ok": c["independent"]["prospector"]["checks"]["t3_cold_recovery"],
            "grilling_tools_cold_ok": c["independent"]["grilling_tools"]["checks"]["t3_cold_recovery"],
        })
        for arm in arms:
            ind = c["independent"][arm]
            ind_e2e[arm] += int(ind["e2e_all_correct"])
            ind_checks_pass[arm] += ind["checks_passed"]
            ind_checks_total[arm] += ind["checks_total"]
            cold_pass[arm] += int(ind["checks"]["t3_cold_recovery"])
            tool_ok[arm] += ind["tool_successes"]
            tool_err[arm] += ind["tool_errors"]
            missed_inv[arm] += ind["missed_invalidations"]
            false_re[arm] += ind["false_reopenings"]
            contra_caught[arm] += ind["contradictions_caught"]
            contra_planted[arm] += ind["contradictions_planted"]
            q_asked[arm] += ind["questions_asked"]
            wall_by_arm[arm].append(sum(t["seconds"] for t in c["trials"][arm]))
            cold_sec_by_arm[arm].append(ind["cold_recovery_seconds"])
            words_by_arm[arm].append(sum(t["words"] for t in c["trials"][arm]))
            over_260[arm] += sum(1 for t in c["trials"][arm] if t["words"] > 260)

    n = len(results)
    max_pts = 5.0 * n
    point_lead_pp = round((totals["prospector"] - totals["grilling_tools"]) * 100.0 / max_pts, 2) if max_pts else 0.0
    extreme = sum(
        abs(sum(x * y for x, y in zip(diffs, signs))) >= abs(sum(diffs))
        for signs in itertools.product((-1, 1), repeat=n)
    )
    p_value = extreme / (2 ** n) if n else 1.0

    arm_summary = {}
    for arm in arms:
        arm_summary[arm] = {
            "judge_points": totals[arm],
            "judge_max": max_pts,
            "judge_pct": round(totals[arm] * 100.0 / max_pts, 2) if max_pts else 0.0,
            "e2e_cases_exact": f"{ind_e2e[arm]}/{n}",
            "independent_checks": f"{ind_checks_pass[arm]}/{ind_checks_total[arm]}",
            "cold_restart_recovery_ok": f"{cold_pass[arm]}/{n}",
            "median_cold_recovery_seconds": round(median(cold_sec_by_arm[arm]), 2) if cold_sec_by_arm[arm] else 0.0,
            "tool_success_rate": round(tool_ok[arm] / max(1, tool_ok[arm] + tool_err[arm]), 3),
            "tool_calls_ok_err": [tool_ok[arm], tool_err[arm]],
            "missed_invalidations": missed_inv[arm],
            "false_reopenings": false_re[arm],
            "contradictions_caught": f"{contra_caught[arm]}/{contra_planted[arm]}",
            "questions_asked_total": q_asked[arm],
            "median_seconds": round(median(wall_by_arm[arm]), 2) if wall_by_arm[arm] else 0.0,
            "median_words": round(median(words_by_arm[arm]), 1) if words_by_arm[arm] else 0.0,
            "turns_over_260_words": over_260[arm],
        }

    return {
        "cases_evaluated": n,
        "point_lead_pp": point_lead_pp,
        "paired_sign_flip_p": round(p_value, 6),
        "preferences": dict(prefs),
        "arms": arm_summary,
        "per_case": per_case,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, help="Path to prospector CLI executable")
    parser.add_argument("--model", default="openai-codex/gpt-6.2-sol", help="Matched Pi model ID")
    parser.add_argument("--thinking", default="low", help="Matched Pi thinking level")
    parser.add_argument("--timeout", type=int, default=240, help="Per-turn timeout in seconds")
    parser.add_argument("--workers", type=int, default=4, help="Parallel job workers")
    parser.add_argument("--cases", nargs="*", help="Optional subset of case IDs")
    parser.add_argument("--out", type=Path, default=HERE / "results.json")
    parser.add_argument("--skip-judge", action="store_true", help="Skip Claude judge")
    args = parser.parse_args()

    selected = v9_cases.all_cases()
    if args.cases:
        want = set(args.cases)
        selected = [c for c in selected if c["id"] in want]
        assert selected, f"No matching cases for {args.cases}"

    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(f"Running {len(jobs)} longitudinal 4-turn dialogues ({len(selected)} cases x 2 matched arms, cold restart before Turn 3)...", flush=True)
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        futs = {
            pool.submit(
                run_dialogue,
                c,
                arm,
                model=args.model,
                thinking=args.thinking,
                timeout_s=args.timeout,
                prospector_bin=str(Path(args.binary).resolve()),
            ): (c["id"], arm)
            for c, arm in jobs
        }
        for fut in concurrent.futures.as_completed(futs):
            cid, arm = futs[fut]
            res = fut.result()
            trials_by_case[cid][arm] = res
            secs = round(sum(t["seconds"] for t in res), 1)
            errs = sum(1 for t in res if t.get("error"))
            print(f"  done {cid:20s} {arm:15s} {secs:6.1f}s errs={errs}", flush=True)

    output_cases = []
    for idx, c in enumerate(selected):
        cid = c["id"]
        trials = trials_by_case[cid]
        independent = {arm: check_independent(c, trials[arm]) for arm in arms}
        grades = []
        if not args.skip_judge:
            first_order = ("prospector", "grilling_tools") if idx % 2 == 0 else ("grilling_tools", "prospector")
            for order in (first_order, first_order[::-1]):
                print(f"  judging {cid:20s} order={order}...", flush=True)
                grades.append(judge_pair(c, order, trials))
        output_cases.append({
            "id": cid,
            "domain": c["domain"],
            "cold_restart_before_turn": c["cold_restart_before_turn"],
            "turns": c["turns"],
            "key": c["key"],
            "oracle": c["oracle"],
            "trials": trials,
            "independent": independent,
            "ratings": {"judge": grades},
        })

    payload: dict[str, Any] = {
        "meta": {
            "model": args.model,
            "thinking": args.thinking,
            "timeout_s": args.timeout,
            "cold_restart": "Fresh Pi session file before Turn 3 (zero prior chat history)",
            "tools_grilling": ["read", "bash"],
            "tools_prospector": ["read", "bash", "prospect_check", "prospect_options", "prospect_decision"],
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
