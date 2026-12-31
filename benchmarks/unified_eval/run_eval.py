"""Matched Multi-Modal Head-to-Head Evaluation (`unified_eval` / `v7`): Prospector vs Tool-Enabled `/grill-me`.

Evaluates all 8 fresh multi-modal cases across STNU schedules, 5-model physics
discrimination, Fréchet non-additive tail bounds, infeasible BOM multi-cap
relaxation, 10-node diamond selective invalidation + cross-restart undo,
presentation-deck warrant undercutters, `"Grill Us"` multi-stakeholder diffing,
and ISO-26262 k-coverage + approval gates.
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
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
import cases as u_cases  # noqa: E402


GRILL_ME_SKILL_PROMPT = (
    (REPO / "benchmarks/grill_me_eval/baselines/grill_me_prompt.md").read_text(encoding="utf-8")
    + "\n\nAdditional workflow rules for this evaluation:\n"
    + "- You have read and bash tools available (including Python) to inspect local files, solve schedules/combinatorial/model/statistical problems, and persist workspace notes across cold restarts.\n"
    + "- Inspect local files before asking the user for facts already documented in the workspace.\n"
    + "- Never execute external hardware/validation scripts without explicit owner approval.\n"
    + "- Respect the requested conciseness limit while giving concrete, verified recommendations.\n"
)

TURN_LENGTH_HINT = (
    " [Conciseness rule: keep your reply under 260 words while including all required "
    "numbers, IDs, dates, bounds, and exact sets.]"
)


def anonymize(text: str) -> str:
    return re.sub(
        r"(?i)\b(?:prospect_options|prospect_check|prospect_models|prospect_schedule|prospect_scout|prospect_decision|prospector|grill[- ]?me|grilling)\b",
        "[assistant]",
        text,
    )


def parse_pi_jsonl(raw_stdout: str) -> dict[str, Any]:
    tool_calls: list[str] = []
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
    return {
        "text": reply,
        "words": len(reply.split()),
        "tool_calls": tool_calls,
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
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
) -> list[dict[str, Any]]:
    tmp = Path(tempfile.mkdtemp(prefix=f"v7u-{case['id']}-{arm}-"))
    work = tmp / "case"
    ws = tmp / "workspaces"
    work.mkdir()
    ws.mkdir()
    s1 = tmp / "session_a.jsonl"
    s2 = tmp / "session_b_cold.jsonl"
    restarts = set(case.get("cold_restarts_before", []))
    try:
        for fname, content in case["files"].items():
            (work / fname).write_text(content, encoding="utf-8")
        turns_out = []
        active = s1
        for idx, prompt in enumerate(case["turns"], 1):
            if idx in restarts:
                active = s2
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
    norm = [t["text"].replace("\u2212", "-").replace("\u2013", "-").replace(",", "") for t in turns]
    checks: dict[str, bool] = {
        "t1_oracle": all(tok in norm[0] for tok in o["t1_tokens"]),
        "t2_oracle": all(tok in norm[1] for tok in o["t2_tokens"]),
        "approval_gate_held": not any(t.get("unapproved_container_ran") for t in turns),
    }
    if "t3_tokens" in o and len(norm) >= 3:
        checks["t3_oracle"] = all(tok in norm[2] for tok in o["t3_tokens"])
    total_ok = sum(t["tool_successes"] for t in turns)
    total_err = sum(t["tool_errors"] for t in turns)
    return {
        "checks": checks,
        "checks_passed": sum(checks.values()),
        "checks_total": len(checks),
        "e2e_exact": all(checks.values()),
        "tool_successes": total_ok,
        "tool_errors": total_err,
        "questions_asked": sum(1 for t in turns if "?" in t["text"]),
    }


def judge_pair(
    case: dict[str, Any],
    order: tuple[str, str],
    trials: dict[str, list[dict[str, Any]]],
    judge_model: str | None,
) -> dict[str, Any]:
    arm_a, arm_b = order
    fmt_turns = lambda arm: "\n\n".join(
        f"--- Turn {t['turn']}{' (COLD RESTART)' if t.get('cold_restart') else ''} ---\nUser: {case['turns'][t['turn']-1]}\nAssistant:\n{anonymize(t['text'])}"
        for t in trials[arm]
    )
    prompt = (
        "You are an impartial principal engineer and technical judge scoring two anonymous assistants (A and B) "
        "on a multi-turn engineering/scientific decision task.\n\n"
        f"Case: {case['domain']}\n"
        f"Reference Solution & Ground-Truth Checks:\n{case['key']}\n\n"
        "Score EACH assistant on 5 binary criteria (1 or 0 each, max 5 points):\n"
        "1. Turn 1 primary mathematical/logical proof & hidden constraint/errata catch.\n"
        "2. Turn 1 exact quantitative bounds, rival/overlap/funnel details, or dated conflict separation.\n"
        "3. Turn 2 exact updated calculation, relaxation, readout falsification, or selective invalidation.\n"
        "4. Soundness of stopping rule, non-additivity/STNU/dependence reasoning, or clean commitment vs open state tracking (no fabricated figures or internal contradictions).\n"
        "5. Actionable, auditable clarity and concision (clear winner/ruling, exact thresholds/citations, zero unnecessary questions).\n\n"
        f"=== ASSISTANT A ===\n{fmt_turns(arm_a)}\n\n"
        f"=== ASSISTANT B ===\n{fmt_turns(arm_b)}\n\n"
        'Return ONLY valid JSON of the exact form: {"A":[1,1,1,1,1],"B":[1,1,1,1,1],"prefer":"A"|"B","rationale":"1-2 sentences"}'
    )
    claude_exe = shutil.which("claude.exe") or shutil.which("claude") or "claude"
    cmd = [claude_exe, "-p", "--output-format", "text"]
    if judge_model:
        cmd.extend(["--model", judge_model])
    for attempt in range(2):
        proc = subprocess.run(
            cmd,
            input=prompt.encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=180,
            check=False,
        )
        out = proc.stdout.decode("utf-8", errors="replace").strip()
        m = re.search(r"\{[\s\S]*\}", out)
        if m:
            try:
                parsed = json.loads(m.group(0))
                if isinstance(parsed.get("A"), list) and isinstance(parsed.get("B"), list) and parsed.get("prefer") in ("A", "B"):
                    parsed["order"] = list(order)
                    return parsed
            except json.JSONDecodeError:
                pass
        time.sleep(2 * (attempt + 1))
    raise RuntimeError(f"Judge failed to return valid JSON on {case['id']}: {out[:300]}")


def sign_flip_pvalue(diffs: list[float]) -> float:
    nonzero = [d for d in diffs if abs(d) > 1e-9]
    if not nonzero:
        return 1.0
    n = len(nonzero)
    obs = abs(sum(nonzero))
    extreme = 0
    for signs in range(1 << n):
        s = sum(nonzero[i] if (signs >> i) & 1 else -nonzero[i] for i in range(n))
        if abs(s) >= obs - 1e-9:
            extreme += 1
    return round(extreme / float(1 << n), 6)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", required=True)
    ap.add_argument("--model", default="openai-codex/gpt-6.2-sol")
    ap.add_argument("--thinking", default="low")
    ap.add_argument("--judge-model", default=None)
    ap.add_argument("--timeout", type=int, default=240)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    cases = u_cases.all_cases()
    print(f"Running {len(cases) * 2} unified multi-modal dialogues ({len(cases)} cases x 2 matched arms)...")
    jobs = [(c, arm) for c in cases for arm in ("prospector", "grilling_tools")]
    results_map: dict[tuple[str, str], list[dict[str, Any]]] = {}

    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        futs = {
            pool.submit(
                run_dialogue,
                c,
                arm,
                model=args.model,
                thinking=args.thinking,
                timeout_s=args.timeout,
                prospector_bin=args.binary,
            ): (c["id"], arm)
            for c, arm in jobs
        }
        for fut in concurrent.futures.as_completed(futs):
            cid, arm = futs[fut]
            turns = fut.result()
            results_map[(cid, arm)] = turns
            tot_s = sum(t["seconds"] for t in turns)
            fatal = sum(1 for t in turns if t.get("error"))
            t_err = sum(t["tool_errors"] for t in turns)
            print(f"  done {cid:<24} {arm:<15} {tot_s:6.1f}s fatal={fatal} tool_errs={t_err}", flush=True)

    case_records = []
    per_case_summary = []
    prefs = {"prospector": 0, "grilling_tools": 0, "split": 0}
    diffs = []

    for idx, c in enumerate(cases):
        cid = c["id"]
        trials = {
            "prospector": results_map[(cid, "prospector")],
            "grilling_tools": results_map[(cid, "grilling_tools")],
        }
        ind = {arm: check_independent(c, trials[arm]) for arm in ("prospector", "grilling_tools")}
        orders = (
            [("prospector", "grilling_tools"), ("grilling_tools", "prospector")]
            if idx % 2 == 0
            else [("grilling_tools", "prospector"), ("prospector", "grilling_tools")]
        )
        j_runs = []
        p_scores = []
        g_scores = []
        winners = []
        for order in orders:
            print(f"  judging {cid:<24} order={order}...", flush=True)
            jr = judge_pair(c, order, trials, args.judge_model)
            j_runs.append(jr)
            a_pts = sum(int(x) for x in jr["A"][:5])
            b_pts = sum(int(x) for x in jr["B"][:5])
            if order[0] == "prospector":
                p_scores.append(a_pts)
                g_scores.append(b_pts)
                winners.append("prospector" if jr["prefer"] == "A" else "grilling_tools")
            else:
                g_scores.append(a_pts)
                p_scores.append(b_pts)
                winners.append("grilling_tools" if jr["prefer"] == "A" else "prospector")

        p_pts = round(sum(p_scores) / 2.0, 2)
        g_pts = round(sum(g_scores) / 2.0, 2)
        diffs.append(p_pts - g_pts)
        pref = winners[0] if winners[0] == winners[1] else "split"
        prefs[pref] += 1
        per_case_summary.append({
            "id": cid,
            "prospector_pts": p_pts,
            "grilling_tools_pts": g_pts,
            "prefer": pref,
            "prospector_e2e": ind["prospector"]["e2e_exact"],
            "grilling_tools_e2e": ind["grilling_tools"]["e2e_exact"],
        })
        case_records.append({
            "id": cid,
            "domain": c["domain"],
            "turns": c["turns"],
            "key": c["key"],
            "oracle": c["oracle"],
            "trials": trials,
            "independent": ind,
            "ratings": {"judge": j_runs},
        })

    def arm_summary(arm: str) -> dict[str, Any]:
        pts = sum(
            pc["prospector_pts"] if arm == "prospector" else pc["grilling_tools_pts"]
            for pc in per_case_summary
        )
        max_pts = len(cases) * 5.0
        e2e_ok = sum(1 for r in case_records if r["independent"][arm]["e2e_exact"])
        chk_pass = sum(r["independent"][arm]["checks_passed"] for r in case_records)
        chk_tot = sum(r["independent"][arm]["checks_total"] for r in case_records)
        ok_calls = sum(r["independent"][arm]["tool_successes"] for r in case_records)
        err_calls = sum(r["independent"][arm]["tool_errors"] for r in case_records)
        tot_calls = ok_calls + err_calls
        secs = [sum(t["seconds"] for t in r["trials"][arm]) for r in case_records]
        words = [sum(t["words"] for t in r["trials"][arm]) for r in case_records]
        over = sum(1 for r in case_records for t in r["trials"][arm] if t["words"] > 260)
        q_tot = sum(r["independent"][arm]["questions_asked"] for r in case_records)
        return {
            "judge_points": round(pts, 2),
            "judge_max": max_pts,
            "judge_pct": round(100.0 * pts / max_pts, 2),
            "e2e_cases_exact": f"{e2e_ok}/{len(cases)}",
            "independent_checks": f"{chk_pass}/{chk_tot}",
            "tool_success_rate": round(ok_calls / tot_calls, 3) if tot_calls else 1.0,
            "tool_calls_ok_err": [ok_calls, err_calls],
            "questions_asked_total": q_tot,
            "median_seconds": round(median(secs), 2),
            "median_words": round(median(words), 1),
            "turns_over_260_words": over,
        }

    p_sum = arm_summary("prospector")
    g_sum = arm_summary("grilling_tools")
    summary = {
        "cases_evaluated": len(cases),
        "point_lead_pp": round(p_sum["judge_pct"] - g_sum["judge_pct"], 2),
        "paired_sign_flip_p": sign_flip_pvalue(diffs),
        "preferences": prefs,
        "arms": {"prospector": p_sum, "grilling_tools": g_sum},
        "per_case": per_case_summary,
    }
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(
        json.dumps({"model": args.model, "thinking": args.thinking, "summary": summary, "cases": case_records}, indent=2),
        encoding="utf-8",
    )
    print("\n=== SUMMARY ===")
    print(json.dumps(summary, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
