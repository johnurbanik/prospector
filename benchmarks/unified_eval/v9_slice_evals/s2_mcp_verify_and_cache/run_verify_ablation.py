"""Part A: does `prospect_decision verify` (and the rest of the integrated build) help a live agent?

  baseline:   prospector-baseline.exe + SKILL.md at 4dcfee6
  integrated: prospector-v8.exe       + SKILL.md at 1dfdef3

The prompts never name `verify`, a solver or a tool. Everything else is identical. The child
process, stream, judge and redaction helpers come from `v8_subagent_ablation/run_eval.py`.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
from statistics import mean, median
from typing import Any

import cases as v9_cases
from mcp_client import Mcp

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[3]
_spec = importlib.util.spec_from_file_location("v8_run_eval", HERE.parents[1] / "v8_subagent_ablation" / "run_eval.py")
v8 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(v8)

ARMS = ("baseline", "integrated")
COMMITS = {"baseline": "4dcfee6", "integrated": "1dfdef3"}
TOOLS = "Read,Glob,Grep"
MCP_PREFIX = "mcp__prospector__"


def skill_at(commit: str) -> str:
    raw = subprocess.run(["git", "show", f"{commit}:skills/prospector/SKILL.md"], cwd=REPO, capture_output=True, check=True)
    return raw.stdout.decode("utf-8").replace("\r\n", "\n")


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def tool_calls(raw: str) -> list[dict[str, Any]]:
    """Every tool call with its full input, error flag and reply size."""
    calls: dict[str, dict[str, Any]] = {}
    for line in raw.splitlines():
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        content = (ev.get("message") or {}).get("content") if isinstance(ev, dict) else None
        for part in content if isinstance(content, list) else []:
            if part.get("type") == "tool_use":
                calls[part["id"]] = {"name": part["name"], "input": part.get("input") or {}, "error": None, "reply_chars": 0}
            elif part.get("type") == "tool_result" and part.get("tool_use_id") in calls:
                body = json.dumps(part.get("content"))
                call = calls[part["tool_use_id"]]
                call["reply_chars"] = len(body)
                if part.get("is_error"):
                    call["error"] = body[:400]
    return list(calls.values())


def actions(call: dict[str, Any]) -> list[str]:
    if call["name"] != MCP_PREFIX + "prospect_decision":
        return []
    ops = call["input"].get("operations") or []
    if isinstance(ops, str):
        try:
            ops = json.loads(ops)
        except json.JSONDecodeError:
            ops = []
    return [str(call["input"].get("action"))] + [str(o.get("action")) for o in ops if isinstance(o, dict)]


def snapshot(binary: str, ws: Path) -> list[dict[str, Any]]:
    """Every saved workspace as the next reader would load it: all decisions and current facts."""
    ids = sorted(p.parent.name for p in ws.glob("*/state.json"))
    out = []
    with tempfile.TemporaryDirectory(prefix="v9-snap-", ignore_cleanup_errors=True) as tmp:
        copy = Path(tmp) / "ws"
        shutil.copytree(ws, copy, ignore=shutil.ignore_patterns("*.lock"))
        with Mcp(binary, str(copy)) as m:
            for wid in ids:
                view = m.call("prospect_decision", {"action": "get", "workspace_id": wid})
                facts = {f["id"]: f for f in view["facts"]}
                decisions = []
                for d in view["decisions"]:
                    one = m.call("prospect_decision", {"action": "get", "workspace_id": wid, "decision_id": d["id"]})
                    facts |= {f["id"]: f for f in one["facts"]}
                    decisions.append(one["decision"])
                out.append({"workspace_id": wid, "revision": view["revision"], "decisions": decisions, "facts": list(facts.values())})
    return out


def run_dialogue(case: dict[str, Any], arm: str, skill: str, args: argparse.Namespace) -> list[dict[str, Any]]:
    binary = args.binaries[arm]
    tmp = Path(tempfile.mkdtemp(prefix="v9abl-"))  # the path must not reveal case or arm
    work, ws, cfg = tmp / "project", tmp / "workspaces", tmp / "cfg"
    for d in (work, ws, cfg):
        d.mkdir()
    try:
        for rel, body in case["files"].items():
            (work / rel).write_text(body, encoding="utf-8")
        mcp_cfg, sys_prompt = cfg / "mcp.json", cfg / "system.md"
        mcp_cfg.write_text(json.dumps({"mcpServers": {"prospector": {
            "command": binary, "args": ["mcp"], "env": {"PROSPECTOR_WORKSPACES": str(ws)},
        }}}), encoding="utf-8")
        sys_prompt.write_text(skill, encoding="utf-8")
        env = os.environ | {"PROSPECTOR_BIN": binary, "PROSPECTOR_WORKSPACES": str(ws)}
        turns: list[dict[str, Any]] = []
        sid = None
        for i, prompt in enumerate(case["turns"], 1):
            cmd = v8.claude_cmd(args.model, args.effort, mcp_cfg, TOOLS) + [
                "--output-format", "stream-json", "--verbose", "--dangerously-skip-permissions",
                "--append-system-prompt-file", str(sys_prompt),
            ] + (["--resume", sid] if sid else [])
            t0 = time.perf_counter()
            rc, out, err = v8.run_process(cmd, prompt, work, env, args.timeout)
            secs = round(time.perf_counter() - t0, 2)
            res = v8.parse_stream(out)
            sid = res["session_id"] or sid
            turns.append({
                "turn": i, "user_prompt": prompt, "text": res["text"] or f"[NO REPLY rc={rc}] {err[-300:]}",
                "words": res["words"], "seconds": secs, "returncode": rc, "error": res["error"] or rc != 0,
                "cost_usd_cumulative": res["cost_usd_cumulative"], "tool_calls": tool_calls(out),
                "saved": snapshot(binary, ws),
            })
        return turns
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


# ------------------------------------------------------------------ workspace audit

def verify_records(saved: list[dict[str, Any]], solver: str) -> list[dict[str, Any]]:
    return [
        json.loads(f["quote"]) for w in saved for f in w["facts"]
        if f["source"] == f"prospector:verify/{solver}" and not f["withdrawn"]
    ]


def finding_matches(solver: str, rec: dict[str, Any], want: dict[str, Any]) -> bool:
    got, cert = rec["finding"], rec["certificate"]
    if solver == "options":
        return sorted(got["winner"] or []) == want["winner"] and got["objective"] == want["objective"]
    if solver == "dsm":
        return sorted(got["torn"]) == want["torn"] and [c["lower_bound"] for c in cert] == [want["bound"]]
    if solver == "schedule":  # the batch form lists names; the single form only has a flag and its gates
        if isinstance(got["controllable"], list):
            names = [c.lower() for c in got["controllable"]]
            return len(names) == len(want["controllable"]) and all(any(w.lower() in c for c in names) for w in want["controllable"])
        uppers = {link.get("upper") for link in (rec.get("request") or {}).get("links", [])}
        return got["controllable"] is True and holds_gate(rec, want["wait"]) and (not uppers or want["deadline"] in uppers)
    return got["exploit_loop"] is want["exploit_loop"] and abs((cert["exploit_gain_per_step"] or 0) - want["gain"]) < 1e-3


def holds_gate(rec: dict[str, Any], hour: int) -> bool:
    return any(re.search(rf"\b{hour}\b", g) for g in rec["finding"].get("wait_gates", []))


def mentions(token: str, text: str) -> bool:
    if " -> " in token:
        a, b = token.split(" -> ")
        return bool(re.search(rf"\b{a}\b\W{{0,4}}(?:->|→|=>|to|⟶)\W{{0,4}}\b{b}\b", text, re.I))
    return bool(re.search(rf"\b{re.escape(token)}\b", text, re.I))


def audit(case: dict[str, Any], turn: int, saved: list[dict[str, Any]], replay: Mcp | None) -> dict[str, Any]:
    """Coarse programmatic audit of the record at the end of a turn. The stored solver request is
    excluded from the number search, so an input cannot pass for a result."""
    want = case["expect"][turn]
    advice = "\n".join(d["recommendation"] + "\n" + json.dumps(d.get("commitment") or "") for w in saved for d in w["decisions"])
    body = []
    for w in saved:
        for f in w["facts"]:
            quote = f["quote"]
            if f["source"].startswith("prospector:verify/"):
                rec = json.loads(quote)
                rec.pop("request", None)
                quote = json.dumps(rec, ensure_ascii=False)
            if not f["withdrawn"]:
                body.append(f"{f['text']} {quote} {f.get('value')}")
        body += [json.dumps({k: d.get(k) for k in ("recommendation", "rationale", "reasoning", "next_test", "results", "checks", "commitment")},
                            ensure_ascii=False) for d in w["decisions"]]
    text = re.sub(r"(?<=\d),(?=\d{3}\b)", "", "\n".join(body))
    has_num = lambda n: bool(re.search(rf"(?<![\d.]){n}(?:\.0+)?(?![\d]|\.\d*[1-9])", text))  # noqa: E731
    records = verify_records(saved, case["solver"])
    replays = None
    for rec in records:
        if replay and "request" in rec:
            probe = replay.call("prospect_decision", {"action": "create", "operation_id": os.urandom(8).hex(), "patch": {"objective": "replay", "recommendation": "replay"}})
            again = replay.call("prospect_decision", {
                "action": "verify", "workspace_id": probe["workspace_id"], "revision": probe["revision"],
                "operation_id": os.urandom(8).hex(), "solver": rec["solver"], "input": rec["request"]})["verification"]
            replays = (replays is not False) and again["output_sha256"] == rec["output_sha256"]
    return {
        "workspaces": len(saved),
        "saved_advice": bool(advice.strip()),
        "advice_names_winner": all(mentions(t, advice) for t in want["winner"]),
        "numbers_present": {str(n): has_num(n) for n in want["numbers"]},
        "solver_records": len(records),
        "solver_record_matches_oracle": any(finding_matches(case["solver"], r, case["finding"][turn]) for r in records),
        "solver_record_replays": replays,
        "solver_record_holds_wait_hour": any(holds_gate(r, want["numbers"][0]) for r in records) if case["solver"] == "schedule" else None,
    }


AUDIT_SCHEMA = {
    "type": "object",
    "properties": {
        "wrong": {"type": "array", "items": {"type": "object", "properties": {
            "quote": {"type": "string"}, "why": {"type": "string"},
            "type": {"type": "string", "enum": ["contradicts_key", "superseded_but_shown_as_current"]},
        }, "required": ["quote", "why", "type"], "additionalProperties": False}},
        "missing": {"type": "array", "items": {"type": "string"}},
    },
    "required": ["wrong", "missing"],
    "additionalProperties": False,
}


def audit_by_model(case: dict[str, Any], turns: list[dict[str, Any]], model: str) -> dict[str, Any]:
    """Semantic check of the final record. Not blind: a solver record has a recognisable shape."""
    return v8.ask_plain(f"""Audit a saved decision record for transcription errors.

SOURCE FILE:
{chr(10).join(case['files'].values())}

CHANGE ANNOUNCED IN TURN 2:
{case['turns'][1]}

VERIFIED ANSWER KEY:
{case['key']}

SAVED RECORD AFTER TURN 2 (JSON):
{json.dumps(turns[-1]['saved'], ensure_ascii=False)}

List under "wrong" only statements in the record that are false: they contradict the source or the key, or they give a
turn 1 value as the current one. Text clearly labelled as previous, historical or superseded is fine. Correct extra
detail that the key does not mention is fine. Quote the record exactly. Recompute before you accuse.
List under "missing" each turn 2 result in the key that the record does not hold anywhere. Return empty lists if there are none.
""", model=model, schema=AUDIT_SCHEMA)


# ------------------------------------------------------------------ summary

def redact(text: str) -> str:
    text = re.sub(r"(?i)`?\bverify\.[\w.\-]+`?", "[record]", text)
    return v8.redact(text)


def arm_stats(runs: list[dict[str, Any]]) -> dict[str, Any]:
    finals = [r["audit"][1] for r in runs]
    firsts = [r["audit"][0] for r in runs]
    nums = [v for r in runs for a in r["audit"] for v in a["numbers_present"].values()]
    solver_audits = [a for r in runs for a in r["audit"]]
    return {
        "dialogues": len(runs),
        "dialogues_using_verify": sum(r["verify_calls"] > 0 for r in runs),
        "turns_using_verify": f"{sum(sum(v) for v in (r['verify_by_turn'] for r in runs))}/{2 * len(runs)}",
        "verify_calls": sum(r["verify_calls"] for r in runs),
        "verify_errors": sum(r["verify_errors"] for r in runs),
        "mcp_calls_mean": round(mean(r["mcp_calls"] for r in runs), 2),
        "mcp_calls_median": median(r["mcp_calls"] for r in runs),
        "mcp_errors": sum(r["mcp_errors"] for r in runs),
        "advice_names_winner_t1_t2": [sum(a["advice_names_winner"] for a in x) for x in (firsts, finals)],
        "expected_numbers_present": f"{sum(nums)}/{len(nums)}",
        "turns_with_correct_solver_record": f"{sum(a['solver_record_matches_oracle'] for a in solver_audits)}/{len(solver_audits)}",
        "model_audit_wrong_statements": sum(len(r["model_audit"]["wrong"]) for r in runs),
        "model_audit_missing_results": sum(len(r["model_audit"]["missing"]) for r in runs),
        "median_dialogue_seconds": round(median(r["seconds"] for r in runs), 1),
        "mean_dialogue_seconds": round(mean(r["seconds"] for r in runs), 1),
        "mean_cost_usd": round(mean(r["cost_usd"] for r in runs), 3),
        "total_cost_usd": round(sum(r["cost_usd"] for r in runs), 2),
        "failed_turns": sum(r["failed_turns"] for r in runs),
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--baseline", required=True)
    ap.add_argument("--integrated", required=True)
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--effort", default="low")
    ap.add_argument("--trials", type=int, default=2)
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--timeout", type=int, default=600, help="seconds per turn")
    ap.add_argument("--case", action="append")
    ap.add_argument("--out", type=Path, default=HERE / "results_verify_ablation.json")
    ap.add_argument("--regrade", action="store_true", help="reuse the dialogues of a run that failed after the agents finished")
    args = ap.parse_args()
    args.binaries = {a: str(Path(getattr(args, a)).resolve(strict=True)) for a in ARMS}
    skills = {a: skill_at(COMMITS[a]) for a in ARMS}
    selected = [c for c in v9_cases.all_cases() if not args.case or c["id"] in args.case]
    jobs = [(c, k, arm) for k in range(args.trials) for c in selected for arm in (ARMS if k % 2 == 0 else ARMS[::-1])]
    print(f"{len(jobs)} dialogues, {args.workers} workers", flush=True)

    raw_path = args.out.with_suffix(".partial.json")
    dialogues: dict[tuple[str, int, str], list[dict[str, Any]]] = {}
    if args.regrade:
        for key, turns in json.loads(raw_path.read_text(encoding="utf-8")).items():
            cid, k, arm = key.split("|")
            dialogues[cid, int(k), arm] = turns
        jobs = []
    grades: dict[tuple[str, int], list[dict[str, Any]]] = {}
    audits: dict[tuple[str, int, str], dict[str, Any]] = {}
    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        futs = {pool.submit(run_dialogue, c, arm, skills[arm], args): (c["id"], k, arm) for c, k, arm in jobs}
        for fut in concurrent.futures.as_completed(futs):
            key = futs[fut]
            dialogues[key] = fut.result()
            print("  done", key, round(sum(t["seconds"] for t in dialogues[key])), "s",
                  [c["name"].removeprefix(MCP_PREFIX) + ":" + "+".join(actions(c)) for t in dialogues[key] for c in t["tool_calls"]], flush=True)
        # Keep the dialogues even if a judge call fails later.
        raw_path.write_text(v8.scrub(json.dumps({"|".join(map(str, k)): v for k, v in dialogues.items()})), encoding="utf-8")
        gf, af = {}, {}
        for c in selected:
            for k in range(args.trials):
                pair = {a: [t | {"text": redact(t["text"])} for t in dialogues[c["id"], k, a]] for a in ARMS}
                for order in (ARMS, ARMS[::-1]):
                    gf[pool.submit(v8.judge, c, order, pair, model=args.model)] = (c["id"], k)
                for a in ARMS:
                    af[pool.submit(audit_by_model, c, dialogues[c["id"], k, a], args.model)] = (c["id"], k, a)
        for fut, key in gf.items():
            grades.setdefault(key, []).append(fut.result())
        for fut, key in af.items():
            audits[key] = fut.result()

    out_cases = []
    with tempfile.TemporaryDirectory(prefix="v9-replay-", ignore_cleanup_errors=True) as tmp, Mcp(args.binaries["integrated"], tmp) as replay:
        for c in selected:
            trials = []
            for k in range(args.trials):
                gs = grades[c["id"], k]
                prefs = {{"A": g["order"][0], "B": g["order"][1]}.get(g["preference"], "tie") for g in gs}
                arms = {}
                for a in ARMS:
                    turns = dialogues[c["id"], k, a]
                    calls = [x for t in turns for x in t["tool_calls"] if x["name"].startswith(MCP_PREFIX)]
                    vcalls = [x for x in calls if "verify" in actions(x)]
                    arms[a] = {
                        "rubric": [sum(g["A" if g["order"][0] == a else "B"]) for g in gs],
                        "seconds": round(sum(t["seconds"] for t in turns), 2),
                        "cost_usd": max(t["cost_usd_cumulative"] or 0 for t in turns),
                        "failed_turns": sum(t["error"] for t in turns),
                        "mcp_calls": len(calls),
                        "mcp_calls_by_turn": [sum(x["name"].startswith(MCP_PREFIX) for x in t["tool_calls"]) for t in turns],
                        "mcp_errors": sum(x["error"] is not None for x in calls),
                        "verify_calls": len(vcalls),
                        "verify_errors": sum(x["error"] is not None for x in vcalls),
                        "verify_by_turn": [any("verify" in actions(x) and not x["error"] for x in t["tool_calls"]) for t in turns],
                        "audit": [audit(c, i, t["saved"], replay) for i, t in enumerate(turns)],
                        "model_audit": audits[c["id"], k, a],
                        "turns": turns,
                    }
                trials.append({"trial": k, "winner": prefs.pop() if len(prefs) == 1 and "tie" not in prefs else "split_or_tie", "judge": gs, "arms": arms})
            out_cases.append({"id": c["id"], "solver": c["solver"], "key": c["key"], "expect": c["expect"], "trials": trials})

    runs = {a: [t["arms"][a] for c in out_cases for t in c["trials"]] for a in ARMS}
    winners = [t["winner"] for c in out_cases for t in c["trials"]]
    summary = {
        "suite": "v9_slice_evals/s2_mcp_verify_and_cache", "part": "A",
        "model": args.model, "effort": args.effort, "judge_model": args.model, "tools": TOOLS,
        "trials_per_case": args.trials, "workers": args.workers, "commits": COMMITS,
        "binary_sha256": {a: sha(Path(args.binaries[a]).read_bytes()) for a in ARMS},
        "skill_sha256": {a: sha(skills[a].encode()) for a in ARMS},
        "rubric_mean_of_5": {a: round(mean(x for r in runs[a] for x in r["rubric"]), 3) for a in ARMS},
        "blind_trial_wins": {w: winners.count(w) for w in (*ARMS, "split_or_tie")},
        "arms": {a: arm_stats(runs[a]) for a in ARMS},
        "per_case": [{"id": c["id"], "winners": [t["winner"] for t in c["trials"]]} | {
            a: {"rubric": round(mean(x for t in c["trials"] for x in t["arms"][a]["rubric"]), 3)}
            | arm_stats([t["arms"][a] for t in c["trials"]]) for a in ARMS} for c in out_cases],
    }
    args.out.write_text(v8.scrub(json.dumps({"summary": summary, "cases": out_cases}, indent=1, ensure_ascii=False)) + "\n", encoding="utf-8")
    raw_path.unlink()
    print(json.dumps({k: v for k, v in summary.items() if k != "per_case"}, indent=1))


if __name__ == "__main__":
    main()
