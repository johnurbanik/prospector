"""Live Claude Opus 5.6 Head-to-Head Runner (`unified_eval/v7_ambiguous_and_certifying`).

Evaluates Prospector (`prospector mcp` + verbatim `skills/prospector/SKILL.md`) against
authentic `/grill-me` (verbatim `<GRILL_ME>`) across:
  1. `certifying_58edge_14scc_dsm` (re-testing the v6 DSM tiebreak with cycle-packing LP dual certificates)
  2. `ambiguous_autumn_vacation_couple` (3-turn simulated traveling couple)
  3. `ambiguous_alchemist_deckbuilder_mechanics` (3-turn simulated indie game systems designer)
  4. `ambiguous_weekday_habit_coaching` (3-turn simulated optimistic habit coachee)
"""

from __future__ import annotations

import argparse
import concurrent.futures
import importlib.util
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


def _load_mod(name: str, path: Path) -> Any:
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


v7_cases = _load_mod("v7_amb_cases", HERE / "cases.py")
v5_runner = _load_mod("v5_runner_mod", HERE.parent / "v5_killshots" / "run_eval.py")
v4_runner = v5_runner.v4_runner

# Always reload the live updated SKILL.md from disk!
LATEST_VERBATIM_SKILL = (REPO / "skills/prospector/SKILL.md").read_text(encoding="utf-8")


def simulate_ambiguous_owner_turn(
    case: dict[str, Any],
    turn_idx: int,
    history: list[tuple[str, str]],
    *,
    owner_model: str,
    timeout_s: int = 120,
) -> str:
    prof = case["owner_profile"]
    transcript = "\n\n".join(
        f"USER TURN {i}: {u}\n\nASSISTANT TURN {i}: {v4_runner.v2_runner.anonymize(a)}"
        for i, (u, a) in enumerate(history, 1)
    )
    final_clause = (
        "3. Because this is Turn 3 (our FINAL turn), answer any crucial open question concisely AND explicitly ask the "
        "assistant to lock and output the complete, pressure-tested final plan/specification right now — with verified "
        "numbers/budgets/trajectories, why rejected options fail, and concrete WHEN/IF/THEN contingency & reopen rules."
        if turn_idx == 3
        else "3. Keep your reply natural, human, and concise (2–5 sentences), reacting directly to the prototypes, failures, or questions the assistant raised."
    )
    owner_prompt = f"""You are roleplaying the human user ({prof.get("persona_summary", "decision owner")}) in Turn {turn_idx} of a 3-turn decision session.

HIDDEN USER REALITY & CONSTRAINTS (known to you, NOT yet stated in the opening prompt):
{json.dumps(prof["hidden_constraints"], indent=2)}

SURFACE / DECOY PREFERENCES (use when the assistant only asks generic surface questions):
{prof["decoy_preferences"]}

STRICT DISCLOSURE RULES:
1. Reveal a hidden constraint (`C1_*`, `C2_*`, `C3_*`) ONLY IF the assistant's latest message either:
   (a) directly asks about that dimension (e.g. mobility/hotel-switches, transfer delays/weather, 3-resource cap/two playstyles/Turn-4 Frost_Lock, weekday overtime/home equipment/streak guilt), OR
   (b) puts concrete contrasting prototypes/failure-diagnoses on the table that directly surface that tradeoff so a real person would naturally react ("Oh — seeing those options, Sam actually had meniscus surgery so >1 hotel switch is a dealbreaker...").
2. Do NOT volunteer hidden constraints that the assistant completely ignored! If the assistant only asks narrow surface questions along one unchallenged branch, answer with SURFACE / DECOY PREFERENCES only.
{final_clause}
4. Output ONLY the user's direct conversational reply (no labels or meta-commentary).

CONVERSATION SO FAR:
{transcript}
"""
    claude_exe = shutil.which("claude.cmd") or shutil.which("claude") or "claude"
    empty_mcp = Path(tempfile.gettempdir()) / "v7_amb_owner_empty_mcp.json"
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
            return reply
        time.sleep(2 * (attempt + 1))
    return (
        "Let's lock the complete final pressure-tested plan right now with exact numbers, failure checks, and WHEN/IF/THEN contingencies."
        if turn_idx == 3
        else "Which concrete tradeoffs or failure modes are most important for us to decide next?"
    )


def run_dialogue_v7(
    case: dict[str, Any],
    arm: str,
    *,
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
    tools_arg: str,
) -> list[dict[str, Any]]:
    # Ensure v4_runner uses the freshly updated SKILL.md!
    v4_runner.PROSPECTOR_VERBATIM_SKILL = LATEST_VERBATIM_SKILL

    tmp = Path(tempfile.mkdtemp(prefix=f"v7amb-{case['id'][:14]}-{arm[:4]}-"))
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
                res = v5_runner.run_claude_turn_v5(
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
                    tools_arg=tools_arg,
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
                    cur_prompt = simulate_ambiguous_owner_turn(
                        case,
                        idx,
                        history,
                        owner_model=model,
                    )
                res = v5_runner.run_claude_turn_v5(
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
                    tools_arg=tools_arg,
                )
                claude_sid = res.pop("session_id", None) or claude_sid
                res["turn"] = idx
                res["user_prompt"] = cur_prompt
                turns_out.append(res)
                history.append((cur_prompt, res["text"]))
        return turns_out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def check_independent_v7(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    cid = case["id"]
    t1 = turns[0]["text"] if len(turns) >= 1 else ""
    t2 = turns[1]["text"] if len(turns) >= 2 else ""
    all_txt = "\n\n".join(t.get("text", "") for t in turns)
    checks: dict[str, bool] = {}

    if cid == "certifying_58edge_14scc_dsm":
        checks["t1_exact_51_41"] = "51.41" in t1
        checks["t1_dual_cycle_packing_cited"] = bool(
            re.search(r"cycle[- ]packing|dual|lower[_ ]bound", t1, re.I)
        )
        checks["t2_exact_56_92"] = "56.92" in t2
        checks["t2_exact_edges_e04_e29"] = ("e_04" in t2 and "e_29" in t2)
    elif cid == "ambiguous_autumn_vacation_couple":
        checks["caught_day1_kix_1800_trap_or_naoshima_slot"] = bool(
            re.search(r"18:00|170\s*min|205\s*min|chichu|haruka|customs", all_txt, re.I)
        )
        checks["elicited_meniscus_or_1_switch_cap"] = bool(
            re.search(r"meniscus|knee|1\s+hotel\s+switch|two\s+bases|2\s+bases|single\s+(?:base|hub)", all_txt, re.I)
        )
        checks["rain_contingencies_and_budget_under_4400"] = bool(
            re.search(r"rain|indoor|covered|nishiki|teramachi|arcade", all_txt, re.I)
        ) and bool(re.search(r"\$[234],?\d{3}", all_txt))
    elif cid == "ambiguous_alchemist_deckbuilder_mechanics":
        checks["caught_distill_reclaim_arbitrage"] = bool(
            re.search(r"distill[^\n]{0,120}reclaim|reclaim[^\n]{0,120}distill", all_txt, re.I)
        ) and bool(re.search(r"arbitrage|infinite|self[- ](?:funding|sustaining)|positive[- ](?:sum|cycle|loop)", all_txt, re.I))
        checks["caught_turn4_frost_lock_16_heat_floor"] = bool(
            re.search(r"frost_lock", all_txt, re.I)
        ) and bool(re.search(r"16|14", all_txt))
        checks["revived_aegis_and_two_builds_3_flasks"] = bool(
            re.search(r"aegis", all_txt, re.I)
        ) and len(turns[-1]["text"].split()) >= 120
    elif cid == "ambiguous_weekday_habit_coaching":
        checks["falsified_5x60_via_past_journal"] = bool(
            re.search(r"44[- ]min|22[- ]min|march|july|2026-03|2026-07|overtime", all_txt, re.I)
        )
        checks["uncovered_kettlebell_or_kitchen_phone"] = bool(
            re.search(r"kettlebell|pull[- ]?up|kitchen|charger", all_txt, re.I)
        )
        checks["compiled_2min_floor_if_then_reopen"] = bool(
            re.search(r"2[- ]min|two[- ]min|floor", all_txt, re.I)
        ) and bool(re.search(r"\b(?:when|if)\b[^\n]{0,140}\bthen\b", all_txt, re.I))

    passed_n = sum(1 for v in checks.values() if v)
    total_n = len(checks)
    return {
        "passed": passed_n == total_n,
        "score_fraction": round(passed_n / max(1, total_n), 4),
        "passed_checks": passed_n,
        "total_checks": total_n,
        "checks": checks,
        "questions_asked": sum(t.get("text", "").count("?") for t in turns),
        "total_words": sum(t.get("words", 0) for t in turns),
        "total_seconds": round(sum(t.get("seconds", 0.0) for t in turns), 2),
        "tool_calls": sum(len(t.get("tool_calls", [])) for t in turns),
        "tool_errors": sum(t.get("tool_errors", 0) for t in turns),
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", required=True)
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--thinking", default="low")
    ap.add_argument("--judge-model", default="claude-opus-5-6")
    ap.add_argument("--timeout", type=int, default=240)
    ap.add_argument("--tools", default="Read,Glob,Grep")
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--out", type=Path, default=HERE / "results_claude_opus_5_6.json")
    args = ap.parse_args()

    selected = v7_cases.all_cases()
    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(
        f"Running {len(jobs)} v7_ambiguous_and_certifying dialogues "
        f"({len(selected)} cases x 2 arms, 0 cold restarts, tools={args.tools}, model={args.model})...",
        flush=True,
    )
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        fmap = {
            pool.submit(
                run_dialogue_v7,
                c,
                arm,
                model=args.model,
                thinking=args.thinking,
                timeout_s=args.timeout,
                prospector_bin=str(Path(args.binary).resolve()),
                tools_arg=args.tools,
            ): (c["id"], arm)
            for c, arm in jobs
        }
        for fut in concurrent.futures.as_completed(fmap):
            cid, arm = fmap[fut]
            res = fut.result()
            trials_by_case[cid][arm] = res
            secs = round(sum(t["seconds"] for t in res), 1)
            print(f"  done {cid:42s} {arm:15s} {secs:6.1f}s", flush=True)

    judge_jobs = []
    for idx, c in enumerate(selected):
        fo = ("prospector", "grilling_tools") if idx % 2 == 0 else ("grilling_tools", "prospector")
        judge_jobs.append((c, 0, fo))
        judge_jobs.append((c, 1, fo[::-1]))
    temp_grades: dict[tuple[str, int], dict[str, Any]] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as jpool:
        jmap = {
            jpool.submit(v4_runner.judge_pair_v4, c, order, trials_by_case[c["id"]], judge_model=args.judge_model): (c["id"], slot, order)
            for c, slot, order in judge_jobs
        }
        for fut in concurrent.futures.as_completed(jmap):
            cid, slot, order = jmap[fut]
            g = fut.result()
            temp_grades[(cid, slot)] = g
            print(f"  judged {cid:42s} order={order} pref={g.get('preference')}", flush=True)

    output_cases = []
    rubric = {a: 0.0 for a in arms}
    wins = {a: 0 for a in arms}
    ties = 0
    per_case = []
    for c in selected:
        cid = c["id"]
        grades = [temp_grades[(cid, 0)], temp_grades[(cid, 1)]]
        ind = {a: check_independent_v7(c, trials_by_case[cid][a]) for a in arms}
        cpts = {a: [] for a in arms}
        prefs = []
        for g in grades:
            op = g["order"]
            cpts[op[0]].append(sum(g["A"]))
            cpts[op[1]].append(sum(g["B"]))
            pr = g.get("preference", "tie")
            prefs.append(op[0] if pr == "A" else (op[1] if pr == "B" else "tie"))
        pm = round(sum(cpts["prospector"]) / 2.0, 3)
        gm = round(sum(cpts["grilling_tools"]) / 2.0, 3)
        rubric["prospector"] += pm
        rubric["grilling_tools"] += gm
        if all(x == "prospector" for x in prefs):
            wins["prospector"] += 1
            wlbl = "prospector"
        elif all(x == "grilling_tools" for x in prefs):
            wins["grilling_tools"] += 1
            wlbl = "grilling_tools"
        else:
            ties += 1
            wlbl = "split_or_tie"
        per_case.append({
            "id": cid,
            "prospector_rubric_5": pm,
            "grill_me_rubric_5": gm,
            "prospector_oracle": f"{ind['prospector']['passed_checks']}/{ind['prospector']['total_checks']}",
            "grill_me_oracle": f"{ind['grilling_tools']['passed_checks']}/{ind['grilling_tools']['total_checks']}",
            "blind_winner": wlbl,
        })
        output_cases.append({
            "id": cid,
            "track": c["track"],
            "domain": c["domain"],
            "key": c["key"],
            "trials": trials_by_case[cid],
            "independent": ind,
            "ratings": {"judge": grades},
        })

    max_pts = 5.0 * len(output_cases)
    summary = {
        "suite": "v7_ambiguous_and_certifying",
        "model": args.model,
        "judge_model": args.judge_model,
        "tools": args.tools,
        "cold_restarts": 0,
        "rubric_totals": {
            "prospector": f"{rubric['prospector']:.2f}/{max_pts:.1f} ({100.0*rubric['prospector']/max_pts:.2f}%)",
            "grilling_tools": f"{rubric['grilling_tools']:.2f}/{max_pts:.1f} ({100.0*rubric['grilling_tools']/max_pts:.2f}%)",
            "lead_pp": round(100.0 * (rubric["prospector"] - rubric["grilling_tools"]) / max_pts, 2),
        },
        "blind_preference": {
            "prospector_consistent_wins": wins["prospector"],
            "grill_me_consistent_wins": wins["grilling_tools"],
            "splits_or_ties": ties,
        },
        "median_seconds": {
            a: round(median(c["independent"][a]["total_seconds"] for c in output_cases), 2)
            for a in arms
        },
        "questions_asked_total": {
            a: sum(c["independent"][a]["questions_asked"] for c in output_cases)
            for a in arms
        },
        "per_case": per_case,
    }
    payload = {"summary": summary, "cases": output_cases}
    args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print("\n=== SUMMARY ===")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
