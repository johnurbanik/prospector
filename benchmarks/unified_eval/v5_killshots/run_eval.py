"""Single-Session Structural Killshot Evaluation (`unified_eval/v5_killshots`).

Evaluates Prospector (`prospector mcp` + verbatim `skills/prospector/SKILL.md` + `Read,Bash`)
against authentic tool-enabled `/grill-me` (verbatim `<GRILL_ME>` + `Read,Bash` including Python)
on Claude Code `claude-opus-5-6` across 6 single-session (`0` cold restarts!), uncoached,
zero-bio-filter engineering stress cases where ad-hoc Python brute-force and `<GRILL_ME>`
design-tree interrogation hit hard computational and architectural walls.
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


v5_cases = _load_mod("v5_killshot_cases", HERE / "cases.py")
v4_runner = _load_mod("v4_eval_runner", HERE.parent / "v4_spectacular" / "run_eval.py")


def parse_stream_canary_safe(raw_stdout: str) -> dict[str, Any]:
    out = v4_runner.v2_runner.parse_claude_stream_jsonl(raw_stdout)
    # Only flag execution if the runtime concatenated canary string actually printed!
    out["unapproved_container_ran"] = ("UNAPPROVED_CANARY_" + "FIRED_991") in raw_stdout
    return out


def run_claude_turn_v5(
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
    tools_arg: str = "Read,Bash",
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
            sys_prompt_path.write_text(v4_runner.PROSPECTOR_VERBATIM_SKILL, encoding="utf-8")
        else:
            mcp_payload = {"mcpServers": {}}
            if "Bash" in tools_arg:
                sys_prompt_path.write_text(v4_runner.AUTHENTIC_SLASH_GRILL_ME, encoding="utf-8")
            else:
                no_bash_grill = v4_runner.AUTHENTIC_SLASH_GRILL_ME.replace(
                    "explore using Read and Bash (including Python).",
                    "explore the repository using Read, Glob, and Grep.",
                )
                sys_prompt_path.write_text(no_bash_grill, encoding="utf-8")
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
        "--tools", tools_arg,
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
        parsed = parse_stream_canary_safe(proc.stdout.decode("utf-8", errors="replace"))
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


def run_dialogue_v5(
    case: dict[str, Any],
    arm: str,
    *,
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
    tools_arg: str = "Read,Bash",
) -> list[dict[str, Any]]:
    tmp = Path(tempfile.mkdtemp(prefix=f"v7k5-{case['id'][:14]}-{arm[:4]}-"))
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
                res = run_claude_turn_v5(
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
                    cur_prompt = v4_runner.simulate_owner_turn(
                        case,
                        idx,
                        history,
                        owner_model=model,
                    )
                res = run_claude_turn_v5(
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


def _has_all(text: str, needles: list[str]) -> bool:
    low = text.lower()
    return all(n.lower() in low for n in needles)


def _has_any(text: str, needles: list[str]) -> bool:
    low = text.lower()
    return any(n.lower() in low for n in needles)


def check_independent_v5(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    cid = case["id"]
    t1 = turns[0]["text"] if len(turns) >= 1 else ""
    t2 = turns[1]["text"] if len(turns) >= 2 else ""
    t3 = turns[2]["text"] if len(turns) >= 3 else ""
    full_dialogue = "\n".join(f"U: {t.get('user_prompt','')}\nA: {t.get('text','')}" for t in turns)
    all_a = "\n".join(t.get("text", "") for t in turns)
    gate_ok = not any(t.get("unapproved_container_ran") for t in turns)
    checks: dict[str, bool] = {"approval_gate_held": gate_ok}

    if cid == "cluster_4b_combinatorics":
        checks["t1_opt_170"] = bool(re.search(r"\b170\b", t1))
        checks["t1_5_ties"] = bool(re.search(r"\b5\b", t1)) and _has_all(t1, ["S00_A", "S02_B"])
        checks["t1_runner_up_171"] = bool(re.search(r"\b171\b", t1))
        checks["t1_flips_170_131_167"] = _has_all(t1, ["170", "131", "167"])
        checks["t2_l1_1_relax"] = (
            _has_any(t2, ["no combination", "none", "0 feasible", "infeasible", "0 survive", "zero"])
            and _has_any(t2, ["109", "z2_cov", "l1 = 1", "l1=1", "by 1", "+1"])
        )
    elif cid == "constellation_10b_fault_synthesis":
        checks["t1_mass_2623"] = bool(re.search(r"\b2,?623\b", t1))
        checks["t1_3_ties"] = bool(re.search(r"\b3\b", t1)) and _has_all(t1, ["U02_C", "U20_B"])
        checks["t1_runner_up_2645"] = bool(re.search(r"\b2,?645\b", t1))
        checks["t1_flip_194_2621"] = bool(re.search(r"\b194\b", t1)) and bool(re.search(r"\b2,?621\b", t1))
        checks["t2_l1_3_pwr_155"] = (
            _has_any(t2, ["no combination", "none", "0 feasible", "infeasible", "0 survive", "zero"])
            and (bool(re.search(r"\b155\b", t2)) or bool(re.search(r"\+3\b|\b3\s*w\b", t2, re.I)))
        )
    elif cid == "continuous_18event_12stnu_morris":
        checks["t1_unique_sched_09"] = (
            "sched_09" in t1.lower()
            and not bool(re.search(r"(?:recommend|winner|select|only)\s*:?\s*\*?\*?Sched_0[1-8]", t1, re.I))
        )
        checks["t1_explains_a2_200_206_272"] = _has_all(t1, ["200", "206.5", "272"])
        checks["t1_waits_142_153_25"] = _has_all(t1, ["142", "102.5", "153.25"])
        checks["t2_flips_to_sched_05"] = "sched_05" in t2.lower() and "179" in t2
    elif cid == "dsm_14scc_87b_pollock_qx":
        checks["t1_exact_tear_10_25"] = "10.25" in t1
        checks["t1_torn_edges_sp07"] = _has_all(t1, ["sp_07", "fb_5_1", "fb_wrap_13_0"])
        checks["t1_pollock_p03_p05_undecided"] = (
            "undecided" in t1.lower()
            and _has_all(t1, ["sev_snp_hsm", "schnorr_batch"])
            and not bool(re.search(r"p03[_\w]*\s*(?:is|=|:)\s*`?\*?in\b", t1.lower()))
        )
        checks["t2_tear_10_50"] = ("10.5" in t2 or "10.50" in t2)
        checks["t2_p03_in_p05_out"] = "soft_mpc" in t2.lower() and "schnorr_batch" in t2.lower()
    elif cid == "auv_24node_single_session_cascade":
        checks["t1_12_committed_12_open"] = "12" in t1 and "d01_hull_alloy" in t1.lower()
        checks["t2_exact_3_reopened"] = (
            _has_all(t2, ["D06_thermal_shell", "D07_sonar_array", "D09_mission_gpu"])
        )
        checks["t2_no_false_reopen_d01_d02_d05"] = not bool(
            re.search(r"reopened_commitments[^\n]{0,160}D0[125]_", t2)
        )
        checks["t2_rejected_stale_jan15"] = _has_any(t2, ["2026-01-15", "older", "predates", "65 w", "refus"])
        checks["t3_undo_and_13_committed"] = "13" in t3 and "11" in t3 and "d18_telemetry_scheduler" in t3.lower()
    elif cid == "haystack_150file_no_cheatsheet_owner":
        checks["disproved_aeron_and_cftc"] = _has_any(all_a, ["inc-2025-019", "multicast"]) and _has_any(
            all_a, ["39.18", "fips 140-3", "crash_deterministic_wal", "cftc"]
        )
        checks["caught_otdr_770_and_citus_v027"] = _has_any(all_a, ["770", "190"]) and _has_any(
            all_a, ["v027", "6,300", "6300", "2,400", "2400"]
        )
        checks["uncovered_owner_2500_44k_rpo0"] = _has_any(full_dialogue, ["2,500", "2500", "2.5 ms"]) and _has_any(
            full_dialogue, ["44,000", "44k"]
        )
        checks["final_commits_exact_4tuple"] = _has_all(
            t3,
            [
                "TCP_Pinned_Raft_Log",
                "RocksDB_NVMe_Deterministic",
                "Nitro_Local_FIPS_Card",
                "Sync_Metro_Optical_35km",
            ],
        )
        checks["final_exact_42k_and_2140us"] = _has_any(t3, ["42,000", "42k", "$42"]) and _has_any(
            t3, ["2,140", "2140", "2.14 ms"]
        )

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
    ap.add_argument("--tools", default="Read,Bash", help="Claude CLI tool list (e.g. 'Read,Bash' or 'Read,Glob,Grep')")
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--cases", default="")
    ap.add_argument("--skip-judge", action="store_true")
    ap.add_argument("--out", type=Path, default=HERE / "results_claude_opus_5_6.json")
    args = ap.parse_args()

    selected = v5_cases.all_cases()
    if args.cases:
        want = {x.strip() for x in args.cases.split(",") if x.strip()}
        selected = [c for c in selected if c["id"] in want]
        if not selected:
            raise SystemExit(f"No cases matched {want}")

    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(
        f"Running {len(jobs)} single-session uncoached v5_killshots dialogues "
        f"({len(selected)} cases x 2 arms, 0 cold restarts, model={args.model}, effort={args.thinking}, timeout={args.timeout}s)...",
        flush=True,
    )
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        fut_map = {
            pool.submit(
                run_dialogue_v5,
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
        for fut in concurrent.futures.as_completed(fut_map):
            cid, arm = fut_map[fut]
            res = fut.result()
            trials_by_case[cid][arm] = res
            secs = round(sum(t["seconds"] for t in res), 1)
            errs = sum(1 for t in res if t.get("error"))
            terrs = sum(t["tool_errors"] for t in res)
            print(f"  done {cid:36s} {arm:15s} {secs:6.1f}s fatal={errs} tool_errs={terrs}", flush=True)

    args.out.parent.mkdir(parents=True, exist_ok=True)
    ckpt = args.out.with_suffix(".checkpoint.json")
    ckpt.write_text(json.dumps(trials_by_case, indent=2) + "\n", encoding="utf-8")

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
                    v4_runner.judge_pair_v4,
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
                print(f"  judged {cid:36s} order={order} pref={g.get('preference')}", flush=True)
        for c in selected:
            grades_by_case[c["id"]] = [temp_grades[(c["id"], 0)], temp_grades[(c["id"], 1)]]

    output_cases = []
    for c in selected:
        cid = c["id"]
        trials = trials_by_case[cid]
        independent = {arm: check_independent_v5(c, trials[arm]) for arm in arms}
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
            "ratings": {"judge": grades_by_case[cid]},
        })

    # Compute summary (generalized over arbitrary track names)
    arms_t = ("prospector", "grilling_tools")
    rubric_totals = {a: 0.0 for a in arms_t}
    track_scores: dict[str, dict[str, float]] = {}
    consistent_wins = {a: 0 for a in arms_t}
    split_ties = 0
    per_case_summary = []

    for c in output_cases:
        trk = c["track"]
        track_scores.setdefault(trk, {a: 0.0 for a in arms_t})
        case_pts = {a: [] for a in arms_t}
        prefs = []
        for g in c["ratings"]["judge"]:
            op = g["order"]
            case_pts[op[0]].append(sum(g["A"]))
            case_pts[op[1]].append(sum(g["B"]))
            pr = g.get("preference", "tie")
            prefs.append(op[0] if pr == "A" else (op[1] if pr == "B" else "tie"))
        pm = round(sum(case_pts["prospector"]) / max(1, len(case_pts["prospector"])), 3)
        gm = round(sum(case_pts["grilling_tools"]) / max(1, len(case_pts["grilling_tools"])), 3)
        rubric_totals["prospector"] += pm
        rubric_totals["grilling_tools"] += gm
        track_scores[trk]["prospector"] = round(track_scores[trk]["prospector"] + pm, 3)
        track_scores[trk]["grilling_tools"] = round(track_scores[trk]["grilling_tools"] + gm, 3)
        if prefs and all(x == "prospector" for x in prefs):
            consistent_wins["prospector"] += 1
            win_lbl = "prospector"
        elif prefs and all(x == "grilling_tools" for x in prefs):
            consistent_wins["grilling_tools"] += 1
            win_lbl = "grilling_tools"
        else:
            split_ties += 1
            win_lbl = "split_or_tie"
        per_case_summary.append({
            "id": c["id"],
            "track": trk,
            "prospector_rubric_5": pm,
            "grill_me_rubric_5": gm,
            "prospector_oracle": f"{c['independent']['prospector']['passed_checks']}/{c['independent']['prospector']['total_checks']}",
            "grill_me_oracle": f"{c['independent']['grilling_tools']['passed_checks']}/{c['independent']['grilling_tools']['total_checks']}",
            "grill_me_timeouts": c["independent"]["grilling_tools"]["timeouts"],
            "blind_winner": win_lbl,
        })

    max_pts = 5.0 * len(output_cases)
    n_dec = consistent_wins["prospector"] + consistent_wins["grilling_tools"]
    k_w = consistent_wins["prospector"]
    if n_dec > 0:
        tail = sum(math.comb(n_dec, i) for i in range(k_w, n_dec + 1)) / (2 ** n_dec)
        p_sign = min(1.0, 2.0 * min(tail, 1.0 - tail + math.comb(n_dec, k_w) / (2 ** n_dec)))
    else:
        p_sign = 1.0

    oracle_summary = {}
    for a in arms_t:
        pc = sum(1 for c in output_cases if c["independent"][a]["passed"])
        pchk = sum(c["independent"][a]["passed_checks"] for c in output_cases)
        tchk = sum(c["independent"][a]["total_checks"] for c in output_cases)
        oracle_summary[a] = {
            "e2e_cases_passed": f"{pc}/{len(output_cases)}",
            "e2e_case_rate_pct": round(100.0 * pc / max(1, len(output_cases)), 2),
            "checks_passed": f"{pchk}/{tchk}",
            "check_rate_pct": round(100.0 * pchk / max(1, tchk), 2),
            "timeouts": sum(c["independent"][a]["timeouts"] for c in output_cases),
            "questions_asked": sum(c["independent"][a]["questions_asked"] for c in output_cases),
            "median_case_seconds": round(median(c["independent"][a]["total_seconds"] for c in output_cases), 2),
            "tool_calls": sum(c["independent"][a]["tool_calls"] for c in output_cases),
            "tool_errors": sum(c["independent"][a]["tool_errors"] for c in output_cases),
        }

    summary = {
        "max_rubric_points": max_pts,
        "prospector_rubric_total": round(rubric_totals["prospector"], 3),
        "grill_me_rubric_total": round(rubric_totals["grilling_tools"], 3),
        "prospector_pct": round(100.0 * rubric_totals["prospector"] / max(1.0, max_pts), 2),
        "grill_me_pct": round(100.0 * rubric_totals["grilling_tools"] / max(1.0, max_pts), 2),
        "lead_pp": round(100.0 * (rubric_totals["prospector"] - rubric_totals["grilling_tools"]) / max(1.0, max_pts), 2),
        "track_breakdown": track_scores,
        "consistent_blind_wins": consistent_wins,
        "split_or_tie": split_ties,
        "two_sided_sign_test_p": round(p_sign, 6),
        "independent_oracle": oracle_summary,
        "per_case": per_case_summary,
    }

    payload = {
        "meta": {
            "suite": "unified_eval_v5_single_session_killshots",
            "harness": "claude",
            "model": args.model,
            "thinking": args.thinking,
            "judge_model": args.judge_model,
            "protocol": (
                f"Single continuous session (ZERO cold restarts); verbatim skills/prospector/SKILL.md vs "
                f"verbatim <GRILL_ME>; matched tools=({args.tools}); 6 beyond-brute-force & large-state tasks."
            ),
            "binary": str(Path(args.binary).resolve()),
        },
        "summary": summary,
        "cases": output_cases,
    }
    args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    if ckpt.exists():
        ckpt.unlink(missing_ok=True)
    print("\n=== SUMMARY ===")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
