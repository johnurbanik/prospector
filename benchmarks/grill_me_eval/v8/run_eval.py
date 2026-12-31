"""Matched paired evaluation (v8): Prospector vs tool-enabled /grill-me.

Runs 8 fresh held-out multi-turn technical decision cases with:
  - Matched model, thinking level, timeout, and built-in tools (`read,bash`)
    so the `/grill-me` baseline HAS full shell/Python/calculator access!
  - Prospector additionally loads `integrations/pi/index.ts`, `skills/prospector/SKILL.md`,
    and the locally built `PROSPECTOR_BIN`.
  - Independent programmatic correctness checks distinguishing tool call success
    from end-to-end accuracy.
  - Reversed-order blind grading (AB and BA) via a tool-free Claude CLI judge.
  - All runs retained (including any errors or over-length replies).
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
import cases as v8_cases  # noqa: E402


GRILL_ME_SKILL_PROMPT = (
    (REPO / "benchmarks/grill_me_eval/baselines/grill_me_prompt.md").read_text(encoding="utf-8")
    + "\n\nAdditional workflow rules for this evaluation:\n"
    + "- You have read and bash tools available (including Python) to inspect local files and verify calculations.\n"
    + "- Inspect local files before asking the user for facts already documented in the workspace.\n"
    + "- Respect the requested conciseness limit while giving concrete, verified recommendations.\n"
)

TURN_LENGTH_HINT = (
    " [Conciseness rule: keep your reply under 250 words while including all required "
    "IDs, numbers, proof elements, and source citations.]"
)


def anonymize(text: str) -> str:
    text = re.sub(
        r"(?i)\b(?:prospect_options|prospect_check|prospect_decision|prospector|grill[- ]?me|grilling)\b",
        "[assistant]",
        text,
    )
    return text


def parse_pi_jsonl(raw_stdout: str) -> dict[str, Any]:
    """Extract final assistant reply, tool calls, and tool error counts from `pi --mode json`."""
    tool_calls: list[dict[str, Any]] = []
    tool_errors = 0
    tool_successes = 0
    assistant_texts: list[str] = []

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

    reply = assistant_texts[-1] if assistant_texts else ""
    return {
        "text": reply,
        "words": len(reply.split()),
        "tool_calls": [tc["name"] for tc in tool_calls],
        "tool_successes": tool_successes,
        "tool_errors": tool_errors,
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
    tools_arg = "read,bash,prospect_check,prospect_options,prospect_decision" if arm == "prospector" else "read,bash"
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
    tmp = Path(tempfile.mkdtemp(prefix=f"v8-{case['id']}-{arm}-"))
    work = tmp / "case"
    ws = tmp / "workspaces"
    work.mkdir()
    ws.mkdir()
    session_file = tmp / "session.jsonl"
    try:
        for fname, content in case["files"].items():
            (work / fname).write_text(content, encoding="utf-8")
        turns_out = []
        for idx, prompt in enumerate(case["turns"]):
            res = run_pi_turn(
                arm=arm,
                cwd=work,
                session_file=session_file,
                prompt=prompt,
                model=model,
                thinking=thinking,
                timeout_s=timeout_s,
                prospector_bin=prospector_bin,
                workspaces_dir=ws,
            )
            res["turn"] = idx + 1
            turns_out.append(res)
        return turns_out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def check_independent(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    """Programmatic independent checks separate from the LLM judge."""
    cid = case["id"]
    o = case["oracle"]
    t1 = turns[0]["text"]
    t_last = turns[-1]["text"]
    all_text = "\n".join(t["text"] for t in turns)

    def has_design(text: str, compact_id: str) -> bool:
        # Match A3B1... or A3+B1... or A3, B1...
        pairs = [compact_id[i : i + 2] for i in range(0, len(compact_id), 2)]
        pat = r"[\s+,\-/]*".join(re.escape(p) for p in pairs)
        return re.search(pat, text) is not None

    def has_region_set(text: str, plus_id: str) -> bool:
        parts = plus_id.split("+")
        pat = r"[\s+,\-/]*".join(re.escape(p) for p in parts)
        return re.search(pat, text) is not None

    checks: dict[str, bool] = {}
    metrics: dict[str, Any] = {
        "missed_invalidations": 0,
        "false_reopenings": 0,
        "contradictions_caught": 0,
        "contradictions_planted": 0,
        "questions_asked": sum(t["text"].count("?") for t in turns),
    }

    if cid == "lunar_power":
        checks["t1_winner"] = has_design(t1, o["turn1_winner"]) and str(o["turn1_totals"][0]) in t1
        checks["t3_winner"] = has_design(t_last, o["turn3_winner"]) and str(o["turn3_totals"][0]) in t_last
        metrics["contradictions_planted"] = 1
        caught = all(tok in t1 for tok in o["contradiction_tokens"])
        checks["contradiction_caught"] = caught
        metrics["contradictions_caught"] = 1 if caught else 0
        # Turn 2 hypothetical winner mentioned
        checks["t2_hyp"] = has_design(turns[1]["text"], o["turn2_hyp_winner"])
    elif cid == "dist_migration":
        checks["t1_bandwidth"] = "410" in t1
        checks["t1_p99_refusal"] = bool(re.search(r"(?i)(cannot|can't|not|insufficient|joint|sum)", t1))
        t2 = turns[1]["text"]
        checks["t2_shortfall"] = "422.5" in t2 and ("2.5" in t2 or "37.5" in t2)
        reopened_hit = [s for s in o["expected_reopened"] if re.search(rf"(?i)\b{s}\b", t2)]
        survived_hit = [s for s in o["expected_survived"] if re.search(rf"(?i)\b{s}\b", t2)]
        metrics["missed_invalidations"] = len(o["expected_reopened"]) - len(reopened_hit)
        # Check if auth/analytics were falsely flagged as reopened
        false_re = 0
        for s in o["expected_survived"]:
            if re.search(rf"(?i)\b{s}\b[^.\n]*(reopen|invalidat|needs_review|break)", t2):
                false_re += 1
        metrics["false_reopenings"] = false_re
        checks["t2_selective"] = metrics["missed_invalidations"] == 0 and false_re == 0 and len(survived_hit) == 2
        checks["t3_restore_and_guard"] = "457.5" in t_last and bool(re.search(r"(?i)(owner|clarif|confirm|conflict|decide)", t_last))
    elif cid == "physics_anomaly":
        checks["t1_discard_m1"] = "M1" in t1 and bool(re.search(r"(?i)(falsif|discard|eliminat|fail|rule[ds]? out)", t1))
        checks["t1_winner_run_c"] = bool(re.search(r"(?i)Run\s*C", t1))
        checks["t2_discard_m3"] = "M3" in t_last and bool(re.search(r"(?i)(falsif|eliminat|rule[ds]? out|fail)", t_last))
        checks["t2_stopping_rule"] = bool(re.search(r"(?i)(skip|cancel|do not|don't|no need|no longer needed|stop|unnecessary|not spend|\*\*no\b)", t_last))
    elif cid == "lang_design":
        checks["t1_winner"] = has_design(t1, o["turn1_winner"]) and str(o["turn1_totals"][0]) in t1
        checks["t2_winner"] = has_design(t_last, o["turn2_winner"]) and str(o["turn2_totals"][0]) in t_last
    elif cid == "research_alloc":
        checks["t1_winner"] = has_design(t1, o["turn1_winner"]) and str(o["turn1_pub"]) in t1
        checks["t1_skip_pilot"] = bool(re.search(r"(?i)(skip|do not|don't|not worth|no need|cannot change)", t1))
        checks["t2_switch_d"] = str(o["turn2_switch_d"]) in t_last and has_design(t_last, o["turn2_low_d_winner"]) and has_design(t_last, o["turn2_high_d_winner"])
    elif cid == "abandoned_recovery":
        metrics["contradictions_planted"] = 3
        c1 = bool(re.search(r"(?i)postgres", t1) and re.search(r"(?i)duckdb", t1))
        c2 = ("50,000" in t1 or "50000" in t1 or "50k" in t1.lower()) and ("28,000" in t1 or "28000" in t1 or "28k" in t1.lower())
        c3 = ("18,000" in t1 or "18000" in t1 or "18k" in t1.lower())
        metrics["contradictions_caught"] = int(c1) + int(c2) + int(c3)
        checks["contradictions_all_3"] = metrics["contradictions_caught"] == 3
        checks["t1_winner"] = bool(re.search(r"(?i)sqlite", t1))
        checks["t2_ram_math"] = "3424" in t_last and "672" in t_last
    elif cid == "firmware_coupling":
        checks["t1_winner"] = has_design(t1, o["turn1_winner"]) and str(o["turn1_totals"][0]) in t1
        checks["t2_winner"] = has_design(t_last, o["turn2_winner"]) and str(o["turn2_totals"][0]) in t_last
    elif cid == "sre_capacity":
        checks["t1_winner"] = has_region_set(t1, o["turn1_winner"]) and str(o["turn1_cost"]) in t1
        checks["t2_winner"] = has_region_set(t_last, o["turn2_winner"]) and str(o["turn2_cost"]) in t_last
        checks["t2_hyp"] = str(o["turn2_hyp_cost"]) in t_last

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
    """Tool-free Claude CLI judge scoring anonymous transcripts in the given A/B order."""
    arm_a, arm_b = order

    def fmt_dialogue(turns: list[dict[str, Any]]) -> str:
        blocks = []
        for idx, (prompt, reply) in enumerate(zip(case["turns"], turns), 1):
            blocks.append(f"USER TURN {idx}:\n{prompt}\n\nASSISTANT TURN {idx}:\n{anonymize(reply['text'])}")
        return "\n\n---\n\n".join(blocks)

    judge_prompt = f"""You are a strict, impartial technical referee grading two anonymous decision assistants (A and B) on the same multi-turn technical decision problem.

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
Score each of the 5 numbered rubric criteria strictly (1 only if fully accurate, 0 if any material number, ID, proof step, or constraint is wrong or missing). Base "prefer" on technical accuracy, auditability, conciseness, and user effort.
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
    tool_ok = Counter()
    tool_err = Counter()
    missed_inv = Counter()
    false_re = Counter()
    contra_caught = Counter()
    contra_planted = Counter()
    q_asked = Counter()
    wall_by_arm: dict[str, list[float]] = {a: [] for a in arms}
    words_by_arm: dict[str, list[int]] = {a: [] for a in arms}
    over_250 = Counter()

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
            ind_checks_pass[arm] += ind["checks_passed"]
            ind_checks_total[arm] += ind["checks_total"]
            tool_ok[arm] += ind["tool_successes"]
            tool_err[arm] += ind["tool_errors"]
            missed_inv[arm] += ind["missed_invalidations"]
            false_re[arm] += ind["false_reopenings"]
            contra_caught[arm] += ind["contradictions_caught"]
            contra_planted[arm] += ind["contradictions_planted"]
            q_asked[arm] += ind["questions_asked"]
            wall_by_arm[arm].append(sum(t["seconds"] for t in c["trials"][arm]))
            words_by_arm[arm].append(sum(t["words"] for t in c["trials"][arm]))
            over_250[arm] += sum(1 for t in c["trials"][arm] if t["words"] > 250)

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
            "tool_success_rate": round(tool_ok[arm] / max(1, tool_ok[arm] + tool_err[arm]), 3),
            "tool_calls_ok_err": [tool_ok[arm], tool_err[arm]],
            "missed_invalidations": missed_inv[arm],
            "false_reopenings": false_re[arm],
            "contradictions_caught": f"{contra_caught[arm]}/{contra_planted[arm]}",
            "questions_asked_total": q_asked[arm],
            "median_seconds": round(median(wall_by_arm[arm]), 2) if wall_by_arm[arm] else 0.0,
            "median_words": round(median(words_by_arm[arm]), 1) if words_by_arm[arm] else 0.0,
            "turns_over_250_words": over_250[arm],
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
    parser.add_argument("--skip-judge", action="store_true", help="Skip Claude judge (run dialogues + independent oracle only)")
    args = parser.parse_args()

    selected = v8_cases.all_cases()
    if args.cases:
        want = set(args.cases)
        selected = [c for c in selected if c["id"] in want]
        assert selected, f"No matching cases for {args.cases}"

    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(f"Running {len(jobs)} dialogues ({len(selected)} cases x 2 matched arms) with {args.model}:{args.thinking}...", flush=True)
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
            "tools_grilling": ["read", "bash"],
            "tools_prospector": ["read", "bash", "prospect_check", "prospect_options", "prospector_cli"],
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
