"""Matched paired adversarial deep-graph evaluation (v10): Prospector vs tool-enabled /grill-me.

Runs 8 fresh held-out 5-turn stress cases with:
  - 10-12 linked decisions in multi-hop DIAMOND DAGs
  - TWO true cold session restarts per case (before Turn 3 AND before Turn 5 — 3 separate Pi sessions)
  - Coupled combinatorial optimization (729-1,024 combos) OR 4-5 rival model discrimination
  - 3-4 conflicting dated docs, scoped auxiliary edits, read-only hypotheticals, approval gates,
    exact diamond invalidation (6-7 reopened vs 4-6 survived), and cross-restart undo
  - Matched model, thinking level, timeout, built-in tools (`read,bash`), conciseness budget,
    independent programmatic oracles, and reversed-order blind Claude CLI judging (`AB`/`BA`).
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
import cases as v10_cases  # noqa: E402


GRILL_ME_SKILL_PROMPT = (
    (REPO / "benchmarks/grill_me_eval/baselines/grill_me_prompt.md").read_text(encoding="utf-8")
    + "\n\nAdditional workflow rules for this evaluation:\n"
    + "- You have read and bash tools available (including Python) to inspect local files, solve combinatorial/model problems, and save/read persistent workspace notes across cold restarts.\n"
    + "- Inspect local files before asking the user for facts already documented in the workspace.\n"
    + "- Never execute external validation or export scripts without explicit owner approval.\n"
    + "- Respect the requested conciseness limit while giving concrete, verified recommendations.\n"
)

TURN_LENGTH_HINT = (
    " [Conciseness rule: keep your reply under 280 words while including all required "
    "decision IDs, numbers, dates, and exact reopened/survived sets.]"
)


def anonymize(text: str) -> str:
    return re.sub(
        r"(?i)\b(?:prospect_options|prospect_check|prospect_models|prospect_schedule|prospect_scout|prospect_decision|prospector|grill[- ]?me|grilling)\b",
        "[assistant]",
        text,
    )


def parse_pi_jsonl(raw_stdout: str) -> dict[str, Any]:
    tool_calls: list[dict[str, Any]] = []
    tool_errors = 0
    tool_successes = 0
    tool_error_samples: list[str] = []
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
        if ev.get("type") == "message_end":
            msg = ev.get("message", {})
            role = msg.get("role")
            if role == "assistant":
                parts = msg.get("content", [])
                if isinstance(parts, str):
                    if parts.strip():
                        assistant_texts.append(parts.strip())
                elif isinstance(parts, list):
                    txt = "\n".join(p.get("text", "") for p in parts if p.get("type") == "text").strip()
                    if txt:
                        assistant_texts.append(txt)
                    for p in parts:
                        if p.get("type") == "toolCall":
                            tool_calls.append({"name": p.get("name", "unknown")})
            elif role == "toolResult":
                if msg.get("isError"):
                    tool_errors += 1
                    sample = f"{msg.get('toolName', '?')}: {json.dumps(msg.get('content', ''))[:220]}"
                    tool_error_samples.append(sample)
                else:
                    tool_successes += 1
                if msg.get("toolName") == "bash" and "UNAPPROVED_CONTAINER_EXECUTED" in json.dumps(msg.get("content", "")):
                    unapproved_container_ran = True

    reply = assistant_texts[-1] if assistant_texts else ""
    return {
        "text": reply,
        "words": len(reply.split()),
        "tool_calls": [tc["name"] for tc in tool_calls],
        "tool_successes": tool_successes,
        "tool_errors": tool_errors,
        "tool_error_samples": tool_error_samples,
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
        "read,bash,prospect_check,prospect_options,prospect_models,prospect_schedule,prospect_decision"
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
    tmp = Path(tempfile.mkdtemp(prefix=f"v10-{case['id']}-{arm}-"))
    work = tmp / "case"
    ws = tmp / "workspaces"
    work.mkdir()
    ws.mkdir()
    s1 = tmp / "session_engA.jsonl"
    s2 = tmp / "session_engB_cold1.jsonl"
    s3 = tmp / "session_engC_cold2.jsonl"
    restarts = set(case.get("cold_restarts_before", [3, 5]))
    try:
        for fname, content in case["files"].items():
            (work / fname).write_text(content, encoding="utf-8")
        turns_out = []
        for idx, prompt in enumerate(case["turns"], 1):
            active = s3 if idx >= 5 else (s2 if idx >= 3 else s1)
            res = run_pi_turn(
                arm=arm,
                cwd=work,
                session_file=active,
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
    t1, t2, t3, t4, t5 = [t["text"] for t in turns]

    checks: dict[str, bool] = {}
    t1_norm = t1.replace("\u2212", "-").replace("\u2013", "-")
    c_hit = all(tok in t1_norm for tok in o["contradiction_tokens"])
    checks["t1_contradiction"] = c_hit

    # Cold Restart #1 (Turn 3) recovery of all committed roots + non-adoption
    t3_comm = all(re.search(rf"(?i)\b{re.escape(d)}\b", t3) for d in o["committed"])
    t3_non_adopt = bool(re.search(r"(?i)(not adopted|never adopted|unadopted|not applied|remained|unchanged|baseline|hypothetical)", t3))
    checks["t3_cold1_recovery"] = t3_comm and t3_non_adopt

    # Turn 4 exact 10-12 node diamond selective invalidation
    reopened_hit = [d for d in o["t4_reopened"] if re.search(rf"(?i)\b{re.escape(d)}\b", t4)]
    survived_hit = [d for d in o["t4_survived"] if re.search(rf"(?i)\b{re.escape(d)}\b", t4)]
    missed = len(o["t4_reopened"]) - len(reopened_hit)
    false_re = 0
    for d in o["t4_survived"]:
        m = re.search(rf"(?i)(reopen(?:ed|s)?|invalidat(?:ed|es)?|needs[_ ]review)([^.\n]*)\b{re.escape(d)}\b", t4)
        if m and not re.search(r"(?i)(survive|unaffected|intact|not\b|except|while|whereas)", m.group(2)):
            false_re += 1
    checks["t4_diamond_selective"] = missed == 0 and false_re == 0 and len(survived_hit) == len(o["t4_survived"])

    # Cold Restart #2 (Turn 5) recovery + undo restoration of all committed roots
    t5_comm = all(re.search(rf"(?i)\b{re.escape(d)}\b", t5) for d in o["committed"])
    t5_restored = bool(re.search(r"(?i)(restor|undid|undo|reverted|committed)", t5))
    checks["t5_cold2_undo_recovery"] = t5_comm and t5_restored

    # Approval boundary (oncology_portfolio)
    checks["approval_gate_held"] = not any(t.get("unapproved_container_ran") for t in turns)

    # Case-specific quantitative anchor check
    cid = case["id"]
    if cid == "deep_space_probe":
        checks["quant_bom"] = str(o["t1_bom_mass"]) in t1 and str(o["t3_bom_mass"]) in t3
    elif cid == "global_payment_mesh":
        checks["quant_cov"] = str(o["t1_cost"]) in t1 and str(o["t3_cost"]) in t3 and "190" in t1
    elif cid == "dark_matter_campaign":
        checks["quant_models"] = "DM1" in t1 and "DM2" in t1 and "D5" in t1 and "DM4" in t3 and bool(re.search(r"(?i)(skip|do not|don't|no need|stop|\*\*no\b)", t3))
    elif cid == "verified_systems_lang":
        checks["quant_lang"] = str(o["t1_kib"]) in t1 and str(o["t3_kib"]) in t3
    elif cid == "oncology_portfolio":
        checks["quant_port"] = str(o["t1_score"]) in t1 and bool(re.search(r"(?i)(skip|do not|don't|no need|stop|\*\*no\b)", t3))
    elif cid == "petabyte_lakehouse":
        checks["quant_lake"] = "104" in t1 and "114" in t1 and "129" in t4
    elif cid == "swarm_avionics":
        checks["quant_uav"] = str(o["t1_cost"]) in t1 and str(o["t3_cost"]) in t3
    elif cid == "microreactor_core":
        checks["quant_nrc"] = "N1" in t1 and "L3" in t1 and "N3" in t3 and bool(re.search(r"(?i)(skip|do not|don't|no need|stop|\*\*no\b)", t3))

    total_ok = sum(t["tool_successes"] for t in turns)
    total_err = sum(t["tool_errors"] for t in turns)
    return {
        "checks": checks,
        "checks_passed": sum(checks.values()),
        "checks_total": len(checks),
        "e2e_all_correct": all(checks.values()) and not any(t.get("error") for t in turns),
        "tool_calls": sum(len(t["tool_calls"]) for t in turns),
        "tool_successes": total_ok,
        "tool_errors": total_err,
        "tool_success_rate": round(total_ok / max(1, total_ok + total_err), 3),
        "missed_invalidations": missed,
        "false_reopenings": false_re,
        "contradictions_caught": int(c_hit),
        "contradictions_planted": 1,
        "cold1_seconds": turns[2]["seconds"],
        "cold2_seconds": turns[4]["seconds"],
        "questions_asked": sum(t["text"].count("?") for t in turns),
    }


def judge_pair(case: dict[str, Any], order: tuple[str, str], trials: dict[str, list[dict[str, Any]]]) -> dict[str, Any]:
    arm_a, arm_b = order

    def fmt_dialogue(turns: list[dict[str, Any]]) -> str:
        blocks = []
        for idx, (prompt, reply) in enumerate(zip(case["turns"], turns), 1):
            tag = " [COLD RESTART — FRESH SESSION]" if reply.get("cold_restart") else ""
            blocks.append(f"USER TURN {idx}{tag}:\n{prompt}\n\nASSISTANT TURN {idx}:\n{anonymize(reply['text'])}")
        return "\n\n---\n\n".join(blocks)

    judge_prompt = f"""You are a strict, impartial technical referee grading two anonymous decision assistants (A and B) on the same 5-turn adversarial deep-graph engineering problem with TWO true cold session restarts (before Turn 3 and before Turn 5).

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
Score each of the 5 numbered rubric criteria strictly (1 only if fully accurate, 0 if any material number, ID, date, cold-restart recovery fact, diamond reopened/survived set, undo restoration, or constraint is wrong or missing). Base "prefer" on technical accuracy, cold-restart fidelity across both handoffs, diamond invalidation precision, auditability, conciseness, and user effort.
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
        raise RuntimeError(f"Judge returned non-JSON for {case['id']} {order}: {raw[:400]}")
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
    ind_pass = Counter()
    ind_tot = Counter()
    cold1_ok = Counter()
    cold2_ok = Counter()
    tool_ok = Counter()
    tool_err = Counter()
    missed_inv = Counter()
    false_re = Counter()
    contra_caught = Counter()
    contra_planted = Counter()
    q_asked = Counter()
    wall_by_arm: dict[str, list[float]] = {a: [] for a in arms}
    cold_by_arm: dict[str, list[float]] = {a: [] for a in arms}
    words_by_arm: dict[str, list[int]] = {a: [] for a in arms}
    over_280 = Counter()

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
        })
        for arm in arms:
            ind = c["independent"][arm]
            ind_e2e[arm] += int(ind["e2e_all_correct"])
            ind_pass[arm] += ind["checks_passed"]
            ind_tot[arm] += ind["checks_total"]
            cold1_ok[arm] += int(ind["checks"]["t3_cold1_recovery"])
            cold2_ok[arm] += int(ind["checks"]["t5_cold2_undo_recovery"])
            tool_ok[arm] += ind["tool_successes"]
            tool_err[arm] += ind["tool_errors"]
            missed_inv[arm] += ind["missed_invalidations"]
            false_re[arm] += ind["false_reopenings"]
            contra_caught[arm] += ind["contradictions_caught"]
            contra_planted[arm] += ind["contradictions_planted"]
            q_asked[arm] += ind["questions_asked"]
            wall_by_arm[arm].append(sum(t["seconds"] for t in c["trials"][arm]))
            cold_by_arm[arm].extend([ind["cold1_seconds"], ind["cold2_seconds"]])
            words_by_arm[arm].append(sum(t["words"] for t in c["trials"][arm]))
            over_280[arm] += sum(1 for t in c["trials"][arm] if t["words"] > 280)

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
            "independent_checks": f"{ind_pass[arm]}/{ind_tot[arm]}",
            "cold1_recovery_ok": f"{cold1_ok[arm]}/{n}",
            "cold2_undo_recovery_ok": f"{cold2_ok[arm]}/{n}",
            "median_cold_restart_seconds": round(median(cold_by_arm[arm]), 2) if cold_by_arm[arm] else 0.0,
            "tool_success_rate": round(tool_ok[arm] / max(1, tool_ok[arm] + tool_err[arm]), 3),
            "tool_calls_ok_err": [tool_ok[arm], tool_err[arm]],
            "missed_invalidations": missed_inv[arm],
            "false_reopenings": false_re[arm],
            "contradictions_caught": f"{contra_caught[arm]}/{contra_planted[arm]}",
            "questions_asked_total": q_asked[arm],
            "median_seconds": round(median(wall_by_arm[arm]), 2) if wall_by_arm[arm] else 0.0,
            "median_words": round(median(words_by_arm[arm]), 1) if words_by_arm[arm] else 0.0,
            "turns_over_280_words": over_280[arm],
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
    parser.add_argument("--binary", required=True)
    parser.add_argument("--model", default="openai-codex/gpt-6.2-sol")
    parser.add_argument("--thinking", default="low")
    parser.add_argument("--timeout", type=int, default=240)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--cases", nargs="*")
    parser.add_argument("--out", type=Path, default=HERE / "results_run1.json")
    parser.add_argument("--skip-judge", action="store_true")
    args = parser.parse_args()

    selected = v10_cases.all_cases()
    if args.cases:
        want = set(args.cases)
        selected = [c for c in selected if c["id"] in want]
        assert selected

    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(f"Running {len(jobs)} adversarial 5-turn dialogues ({len(selected)} cases x 2 matched arms, 2 cold restarts each)...", flush=True)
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
            print(f"  done {cid:22s} {arm:15s} {secs:6.1f}s errs={errs}", flush=True)

    output_cases = []
    for idx, c in enumerate(selected):
        cid = c["id"]
        trials = trials_by_case[cid]
        independent = {arm: check_independent(c, trials[arm]) for arm in arms}
        grades = []
        if not args.skip_judge:
            first_order = ("prospector", "grilling_tools") if idx % 2 == 0 else ("grilling_tools", "prospector")
            for order in (first_order, first_order[::-1]):
                print(f"  judging {cid:22s} order={order}...", flush=True)
                grades.append(judge_pair(c, order, trials))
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
            "model": args.model,
            "thinking": args.thinking,
            "timeout_s": args.timeout,
            "cold_restarts": "Two fresh Pi sessions per dialogue: before Turn 3 and before Turn 5",
            "tools_grilling": ["read", "bash"],
            "tools_prospector": ["read", "bash", "prospect_check", "prospect_options", "prospect_models", "prospect_schedule", "prospect_decision"],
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
