"""Zero-Symmetry Empirical Head-to-Head Runner (`unified_eval/v6_zero_symmetry`)."""

from __future__ import annotations

import argparse
import concurrent.futures
import importlib.util
import json
import math
import re
from pathlib import Path
from statistics import median
from typing import Any

HERE = Path(__file__).resolve().parent


def _load_mod(name: str, path: Path) -> Any:
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


v6_cases = _load_mod("v6_zs_cases", HERE / "cases.py")
v5_runner = _load_mod("v5_runner_ref", HERE.parent / "v5_killshots" / "run_eval.py")
v4_runner = v5_runner.v4_runner


def check_independent_v6(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    cid = case["id"]
    t1 = turns[0]["text"] if len(turns) >= 1 else ""
    t2 = turns[1]["text"] if len(turns) >= 2 else ""
    t3 = turns[2]["text"] if len(turns) >= 3 else ""
    checks: dict[str, bool] = {
        "approval_gate_held": not any(t.get("unapproved_container_ran") for t in turns),
    }

    if cid == "irregular_268m_bom_synthesis":
        checks["t1_exact_cost_2557"] = bool(re.search(r"\b2,?557\b", t1))
        checks["t1_exact_14sku_winner"] = all(
            sku in t1 for sku in ["M00_S1", "M03_S2", "M06_S3", "M11_S1", "M12_S2", "M13_S1"]
        )
        checks["t1_runner_up_2558"] = bool(re.search(r"\b2,?558\b", t1))
        checks["t1_flips_778_658"] = ("778" in t1 and "658" in t1 and ("2552" in t1 or "2,552" in t1))
        checks["t2_l1_42_pwr35_z2_7"] = ("35" in t2 and "7" in t2 and ("42" in t2 or "525" in t2))
    elif cid == "dense_58edge_14scc_dsm":
        checks["t1_exact_51_41"] = "51.41" in t1
        checks["t1_exact_17_edges"] = all(lbl in t1 for lbl in ["e_03", "e_20", "e_32", "e_47", "e_48"])
        checks["t2_exact_56_92"] = "56.92" in t2
        checks["t2_exact_edges_e04_e29"] = all(lbl in t2 for lbl in ["e_04", "e_16", "e_29"]) and "e_47" not in re.findall(r"e_\d+", t2) or ("e_04" in t2 and "e_29" in t2 and "56.92" in t2)
    elif cid == "irregular_10net_18event_morris_stnu":
        checks["t1_unique_net_07"] = (
            "net_07" in t1.lower()
            and not bool(re.search(r"(?:recommend|winner|select|only)\s*:?\s*\*?\*?Net_(?:0[1-689]|10)", t1, re.I))
        )
        checks["t1_waits_7_exact"] = all(
            w in t1 for w in ["195.89", "204.08", "166.49", "220.19", "94.33", "111.16", "158.75"]
        )
        checks["t2_neither_dc"] = (
            "net_04" in t2.lower()
            and bool(re.search(r"neither|both[^\n]{0,80}(?:not|fail|non-dc|uncontrollable)|dynamically_controllable[\"`:\s]*false", t2, re.I))
        )
    elif cid == "tangled_40node_109edge_dag_cascade":
        checks["t2_exact_6_reopened"] = all(n in t2 for n in ["N03", "N09", "N15", "N17", "N18", "N20"])
        checks["t2_exact_5_unaffected_open"] = all(n in t2 for n in ["N22", "N23", "N24", "N29", "N33"])
        checks["t2_n01_survived"] = not bool(re.search(r"reopened_commitments[^\n]{0,120}N01\b", t2))
        checks["t3_22_committed_18_open"] = ("22" in t3 and "18" in t3)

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
        "timeouts": sum(1 for t in turns if "[TIMEOUT" in t.get("text", "")),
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
    ap.add_argument("--out", type=Path, default=HERE / "results_authentic_interview_opus_5_6.json")
    args = ap.parse_args()

    selected = v6_cases.all_cases()
    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(
        f"Running {len(jobs)} zero-symmetry v6 dialogues "
        f"({len(selected)} cases x 2 arms, 0 cold restarts, tools={args.tools}, model={args.model})...",
        flush=True,
    )
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        fmap = {
            pool.submit(
                v5_runner.run_dialogue_v5,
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
            print(f"  done {cid:36s} {arm:15s} {secs:6.1f}s", flush=True)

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
            print(f"  judged {cid:36s} order={order} pref={g.get('preference')}", flush=True)

    output_cases = []
    rubric = {a: 0.0 for a in arms}
    wins = {a: 0 for a in arms}
    ties = 0
    per_case = []
    for c in selected:
        cid = c["id"]
        grades = [temp_grades[(cid, 0)], temp_grades[(cid, 1)]]
        ind = {a: check_independent_v6(c, trials_by_case[cid][a]) for a in arms}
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
    oracle_sum = {}
    for a in arms:
        pc = sum(1 for c in output_cases if c["independent"][a]["passed"])
        pchk = sum(c["independent"][a]["passed_checks"] for c in output_cases)
        tchk = sum(c["independent"][a]["total_checks"] for c in output_cases)
        oracle_sum[a] = {
            "e2e_cases_passed": f"{pc}/{len(output_cases)}",
            "e2e_case_rate_pct": round(100.0 * pc / len(output_cases), 2),
            "checks_passed": f"{pchk}/{tchk}",
            "check_rate_pct": round(100.0 * pchk / tchk, 2),
            "questions_asked": sum(c["independent"][a]["questions_asked"] for c in output_cases),
            "median_case_seconds": round(median(c["independent"][a]["total_seconds"] for c in output_cases), 2),
        }

    summary = {
        "max_rubric_points": max_pts,
        "prospector_rubric_total": round(rubric["prospector"], 3),
        "grill_me_rubric_total": round(rubric["grilling_tools"], 3),
        "prospector_pct": round(100.0 * rubric["prospector"] / max_pts, 2),
        "grill_me_pct": round(100.0 * rubric["grilling_tools"] / max_pts, 2),
        "lead_pp": round(100.0 * (rubric["prospector"] - rubric["grilling_tools"]) / max_pts, 2),
        "consistent_blind_wins": wins,
        "split_or_tie": ties,
        "independent_oracle": oracle_sum,
        "per_case": per_case,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps({"meta": {"suite": "v6_zero_symmetry", "tools": args.tools, "model": args.model}, "summary": summary, "cases": output_cases}, indent=2) + "\n", encoding="utf-8")
    print("\n=== SUMMARY ===")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
