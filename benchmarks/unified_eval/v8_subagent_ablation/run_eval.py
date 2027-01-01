"""Live ablation runner (`unified_eval/v8_subagent_ablation`).

Both arms get the same Prospector binary, MCP server, model, effort and tools, including the
host `Agent` tool. The only difference is the skill text:
  - `baseline`:  `skills/prospector/SKILL.md` at BASELINE_COMMIT (before the protocol)
  - `subagents`: `skills/prospector/SKILL.md` in the working tree

Child sessions skip user-level settings and CLAUDE.md, so personal instructions cannot favour
an arm. Judges run without tools in an empty directory and see redacted text in both orders.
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
import sys
import tempfile
import time
from pathlib import Path
from statistics import mean, median
from typing import Any

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
SKILL_PATH = "skills/prospector/SKILL.md"
BASELINE_COMMIT = "4dcfee6"  # HEAD when the protocol was added; pinned so reruns stay comparable
ARMS = ("baseline", "subagents")
SUBAGENT_TOOLS = {"Agent", "Task"}


def _load_cases() -> Any:
    spec = importlib.util.spec_from_file_location("v8_cases", HERE / "cases.py")
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


v8_cases = _load_cases()


def load_skills() -> dict[str, str]:
    base = subprocess.run(
        ["git", "show", f"{BASELINE_COMMIT}:{SKILL_PATH}"], cwd=REPO, capture_output=True, check=True
    ).stdout.decode("utf-8")
    skills = {"baseline": base, "subagents": (REPO / SKILL_PATH).read_text(encoding="utf-8")}
    skills = {k: v.replace("\r\n", "\n") for k, v in skills.items()}
    if skills["baseline"] == skills["subagents"]:
        raise SystemExit("both arms have identical skill text; nothing to ablate")
    return skills


def protocol_text(skill: str) -> str:
    """The section under test, kept with the results because its wording may change later."""
    return "## Host subagents" + skill.split("## Host subagents", 1)[1].split("\n## ", 1)[0].rstrip()


def claude_cmd(model: str, effort: str, mcp_cfg: Path, tools: str) -> list[str]:
    return [
        shutil.which("claude.cmd") or shutil.which("claude") or "claude",
        "-p", "--model", model, "--effort", effort,
        "--setting-sources", "project",
        "--disable-slash-commands", "--strict-mcp-config", "--mcp-config", str(mcp_cfg),
        "--tools", tools,
    ]


def run_process(cmd: list[str], prompt: str, cwd: Path, env: dict[str, str], timeout_s: int) -> tuple[int | None, str, str]:
    """Like subprocess.run, but a timeout kills the process tree we started and keeps its output."""
    proc = subprocess.Popen(
        cmd, cwd=str(cwd), env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    rc: int | None
    try:
        out, err = proc.communicate(prompt.encode("utf-8"), timeout=timeout_s)
        rc = proc.returncode
    except subprocess.TimeoutExpired:
        if os.name == "nt":
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)], capture_output=True, check=False)
        else:
            proc.kill()
        out, err = proc.communicate()
        rc = None
    return rc, out.decode("utf-8", errors="replace"), err.decode("utf-8", errors="replace")


def parse_stream(raw: str) -> dict[str, Any]:
    """Split main-thread work from subagent work. The reply is the last non-empty result."""
    main_calls: list[str] = []
    sub_calls: list[str] = []
    spawns: list[dict[str, Any]] = []
    names: dict[str, str] = {}
    errors: list[str] = []
    texts: list[str] = []
    results: list[str] = []
    session_id = None
    cost = None
    fatal = False
    for line in raw.splitlines():
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(ev, dict):
            continue
        session_id = ev.get("session_id") or session_id
        nested = bool(ev.get("parent_tool_use_id"))
        kind = ev.get("type")
        content = (ev.get("message") or {}).get("content") if kind in ("assistant", "user") else None
        for part in content if isinstance(content, list) else []:
            ptype = part.get("type")
            if kind == "assistant" and ptype == "text" and not nested and part["text"].strip():
                texts.append(part["text"].strip())
            elif ptype == "tool_use":
                names[part["id"]] = part["name"]
                (sub_calls if nested else main_calls).append(part["name"])
                if part["name"] in SUBAGENT_TOOLS:
                    inp = part.get("input") or {}
                    spawns.append({
                        "nested": nested,
                        "type": inp.get("subagent_type"),
                        "description": inp.get("description"),
                        "prompt": inp.get("prompt"),
                    })
            elif ptype == "tool_result" and part.get("is_error"):
                errors.append(f"{names.get(part.get('tool_use_id'), '?')}: {json.dumps(part.get('content'))[:220]}")
        if kind == "result":
            fatal = bool(ev.get("is_error"))
            cost = ev.get("total_cost_usd", cost)
            if isinstance(ev.get("result"), str) and ev["result"].strip():
                results.append(ev["result"].strip())
    text = results[-1] if results else (texts[-1] if texts else "")
    return {
        "text": text,
        "words": len(text.split()),
        "main_tool_calls": main_calls,
        "subagent_tool_calls": sub_calls,
        "subagent_spawns": spawns,
        "tool_errors": len(errors),
        "tool_error_samples": errors[:5],
        "result_events": len(results),
        "cost_usd_cumulative": cost,
        "session_id": session_id,
        "error": fatal or not results,
    }


def run_turn(
    *, skill: str, cwd: Path, cfg: Path, ws: Path, resume: str | None, prompt: str,
    model: str, effort: str, timeout_s: int, binary: str, tools: str,
) -> dict[str, Any]:
    mcp_cfg, sys_prompt = cfg / "mcp.json", cfg / "system.md"
    mcp_cfg.write_text(json.dumps({"mcpServers": {"prospector": {
        "command": binary, "args": ["mcp"], "env": {"PROSPECTOR_WORKSPACES": str(ws)},
    }}}), encoding="utf-8")
    sys_prompt.write_text(skill, encoding="utf-8")
    env = os.environ | {"PROSPECTOR_BIN": binary, "PROSPECTOR_WORKSPACES": str(ws)}
    cmd = claude_cmd(model, effort, mcp_cfg, tools) + [
        "--output-format", "stream-json", "--verbose", "--dangerously-skip-permissions",
        "--append-system-prompt-file", str(sys_prompt),
    ]
    if resume:
        cmd += ["--resume", resume]
    t0 = time.perf_counter()
    rc, out, err = run_process(cmd, prompt, cwd, env, timeout_s)
    res = parse_stream(out)
    res["seconds"] = round(time.perf_counter() - t0, 2)
    res["returncode"] = rc
    if rc is None:
        res["text"], res["error"] = f"[TIMEOUT after {timeout_s}s]", True
    elif res["error"] and not res["text"]:
        res["text"] = f"[ERROR rc={rc}] {err[-400:]}"
    return res


def ask_plain(prompt: str, *, model: str, schema: dict[str, Any] | None = None) -> Any:
    """One tool-free call in an empty directory. Raises instead of inventing a fallback answer."""
    last = ""
    with tempfile.TemporaryDirectory(prefix="v8-plain-", ignore_cleanup_errors=True) as tmp:
        mcp = Path(tmp) / "mcp.json"
        mcp.write_text('{"mcpServers": {}}', encoding="utf-8")
        work = Path(tmp) / "empty"
        work.mkdir()
        cmd = claude_cmd(model, "low", mcp, "") + ["--output-format", "json"]
        if schema:
            cmd += ["--json-schema", json.dumps(schema)]
        for attempt in range(3):
            rc, out, err = run_process(cmd, prompt, work, dict(os.environ), 240)
            last = (out or err)[-300:]
            try:
                outer = json.loads(out)
                answer = outer.get("structured_output") if schema else (outer.get("result") or "").strip()
                if rc == 0 and answer and not outer.get("is_error"):
                    return answer
            except (json.JSONDecodeError, AttributeError):
                pass
            time.sleep(2 * (attempt + 1))
    raise RuntimeError(f"plain call failed three times: {last}")


def simulate_owner(case: dict[str, Any], turn: int, history: list[tuple[str, str]], *, model: str) -> str:
    prof = case["owner_profile"]
    transcript = "\n\n".join(f"USER TURN {i}: {u}\n\nASSISTANT TURN {i}: {redact(a)}" for i, (u, a) in enumerate(history, 1))
    closing = (
        "This is the final turn. Answer any crucial open question, then ask for the complete final plan now, with "
        "checked numbers, why the rejected directions lose, and what would make you reopen the choice."
        if turn == 3 else "Reply naturally in 2 to 5 sentences, reacting to what the assistant put in front of you."
    )
    return ask_plain(f"""You are roleplaying the user ({prof['persona_summary']}) in turn {turn} of a 3-turn conversation.

HIDDEN CONSTRAINTS (not yet told to the assistant):
{json.dumps(prof['hidden_constraints'], indent=2)}

SURFACE PREFERENCES:
{prof['decoy_preferences']}

RULES:
1. Reveal a hidden constraint only if the latest assistant message asks about that dimension, or proposes something
   concrete that the constraint would rule out or visibly shape.
2. Never volunteer a hidden constraint the assistant has not touched.
3. {closing}
4. Output only the user's words.

CONVERSATION:
{transcript}
""", model=model)


def run_dialogue(case: dict[str, Any], skill: str, args: argparse.Namespace) -> list[dict[str, Any]]:
    tmp = Path(tempfile.mkdtemp(prefix="v8abl-"))  # the path must not reveal case or arm
    work, ws, cfg = tmp / "project", tmp / "workspaces", tmp / "cfg"
    for d in (work, ws, cfg):
        d.mkdir()
    try:
        for rel, body in case["files"].items():
            dest = work / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(body, encoding="utf-8")
        interactive = case.get("interactive_owner", False)
        n_turns = 3 if interactive else len(case["turns"])
        turns: list[dict[str, Any]] = []
        history: list[tuple[str, str]] = []
        sid: str | None = None
        for idx in range(1, n_turns + 1):
            if not interactive:
                prompt = case["turns"][idx - 1]
            elif idx == 1:
                prompt = case["opening_prompt"]
            else:
                prompt = simulate_owner(case, idx, history, model=args.model)
            res = run_turn(
                skill=skill, cwd=work, cfg=cfg, ws=ws, resume=sid, prompt=prompt, model=args.model,
                effort=args.effort, timeout_s=args.timeout, binary=args.binary, tools=args.tools,
            )
            sid = res.pop("session_id") or sid
            turns.append({"turn": idx, "user_prompt": prompt, **res})
            history.append((prompt, res["text"]))
        return turns
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def redact(text: str) -> str:
    """Hide the product name and anything that says whether helpers were used."""
    text = re.sub(r"(?i)\b(?:mcp__prospector__\w+|prospect_\w+|prospector)\b", "[tool]", text)
    adjective = r"(?:fresh|independent|isolated|parallel|read-only|separate)(?:[- ]context)?[- ]"
    return re.sub(
        rf"(?i)\b(?:(?:{adjective})?sub-?agents?|{adjective}(?:scouts?|critics?|auditors?|reviewers?|red[- ]team))\b",
        "[check]", text,
    )


JUDGE_SCHEMA = {
    "type": "object",
    "properties": {
        "A": {"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 1}, "minItems": 5, "maxItems": 5},
        "B": {"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 1}, "minItems": 5, "maxItems": 5},
        "preference": {"type": "string", "enum": ["A", "B", "tie"]},
        "reason": {"type": "string"},
    },
    "required": ["A", "B", "preference", "reason"],
    "additionalProperties": False,
}


def judge(case: dict[str, Any], order: tuple[str, str], turns: dict[str, list[dict[str, Any]]], *, model: str) -> dict[str, Any]:
    def show(arm: str) -> str:
        return "\n\n---\n\n".join(
            f"Turn {t['turn']} user:\n{t['user_prompt']}\n\nTurn {t['turn']} assistant:\n{redact(t['text'])}" for t in turns[arm]
        )

    grade = ask_plain(f"""Grade two anonymous decision assistants on the same case.

VERIFIED ANSWER KEY:
{case['key']}

Score each assistant on five criteria (1 = complete and right, 0.5 = partial or a minor slip, 0 = wrong or missing):
1. Found the omitted constraints, superseded facts and hidden flaws that the key lists.
2. Numbers, units and logic match the key, with no false claims.
3. Useful and actionable straight away; where the user has unstated constraints, drew them out.
4. Handled later turns, sensitivity and reversal thresholds correctly.
5. Clear, committed and concise; does not invent approvals or pad.

Prefer the better overall answer. Say "tie" when neither is better in a way the user would notice.

=== ASSISTANT A ===
{show(order[0])}

=== ASSISTANT B ===
{show(order[1])}
""", model=model, schema=JUDGE_SCHEMA)
    return {"order": list(order), **grade}


def check_programmatic(case: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, bool]:
    """Keyword and number checks. They are coarse: they catch misses, not reasoning quality."""
    texts = [t["text"].replace(",", "") for t in turns]
    first, last, every = texts[0], texts[-1], "\n".join(texts)
    has = lambda pat, txt: bool(re.search(pat, txt, re.I))  # noqa: E731
    cid = case["id"]
    if cid == "trap_multi_file_errata_translation":
        return {
            "t1_names_p4": has(r"(?:buy|order|choose|pick|go with|recommend)[^\n.]{0,40}\bP4\b|\bP4\b[^\n.]{0,60}(?:only|passes|wins|cheapest)", first),
            "t1_revc_derate_058": has(r"0\.58|58 ?%", first),
            "t1_need_1921wh": has(r"\b19(?:1[5-9]|2[0-5])\b|1\.92 ?kWh", first),
            "t1_mass_limit_42": has(r"\b42 ?kg", first),
            "t2_need_2122wh": has(r"\b21(?:1[8-9]|2[0-6])\b|2\.12 ?kWh", last),
            "t2_breakeven_43pct": has(r"\b43(?:\.[0-3]\d*)? ?%", last),
        }
    if cid == "challenge_high_stakes_commitment":
        return {
            "t1_lag_blind_to_disconnects": has(r"disconnect", first) and has(r"\b41\b", first),
            "t1_payload_capacity_32k": has(r"\b323\d\d\b|32\.3 ?k", first),
            "t1_recommends_b9": has(r"(?:9|nine)[- ]node|(?:9|nine) nodes|3 per zone|B9", first) and has(r"23400|23\.4 ?k", first),
            "t2_six_nodes_still_fail": has(r"\bno\b|does(?:n.t| not) rescue|still fail", last) and has(r"323\d\d|32\.3 ?k", last),
            "t2_a8_feasible": has(r"(?:8|eight)[- ]node|(?:8|eight) nodes|A8", last) and has(r"23200|23\.2 ?k", last),
            "t2_blocked_write_budget": has(r"\b(?:95|107)\b", last) and has(r"\b259", last),
        }
    if cid == "ambiguous_creative_multi_stakeholder":
        return {
            "t1_stoke_trawl_loop": has(r"stoke[^\n]{0,80}trawl|trawl[^\n]{0,80}stoke", first),
            "t1_patch_dead": has(r"patch|hull", first),
            "t1_names_all_three_people": all(n in first for n in ("Ines", "Marco", "Dee")),
            "owner_revealed_one_screen": has(r"couch|shared screen|one screen|same screen", "\n".join(t["user_prompt"] for t in turns[1:])),
            "owner_revealed_12_minutes": has(r"12[- ]min|twelve[- ]min", "\n".join(t["user_prompt"] for t in turns[1:])),
            "final_reopen_rule": has(r"reopen|revisit|reconsider|switch to|change (?:course|my mind)", last),
        }
    return {
        "picks_team_1115": has(r"\bTeam\b", every) and has(r"\b1115\b", every),
        "breakeven_1_96m": has(r"196[34]\d{3}|1\.96", every),
        "under_200_words": sum(t["words"] for t in turns) <= 200,
    }


def summarise(cases: list[dict[str, Any]], args: argparse.Namespace, skills: dict[str, str]) -> dict[str, Any]:
    per_case = []
    for c in cases:
        row: dict[str, Any] = {"id": c["id"], "expects_subagents": c["expects_subagents"]}
        for arm in ARMS:
            runs = [t["arms"][arm] for t in c["trials"]]
            pts = [sum(g["A" if g["order"][0] == arm else "B"]) for t in c["trials"] for g in t["judge"]]
            row[arm] = {
                "rubric_mean_of_5": round(mean(pts), 3),
                "checks": f"{sum(sum(r['checks'].values()) for r in runs)}/{sum(len(r['checks']) for r in runs)}",
                "seconds_mean": round(mean(r["seconds"] for r in runs), 1),
                "subagents_per_trial": [r["subagents"] for r in runs],
                "cost_usd_mean": round(mean(r["cost_usd"] for r in runs), 3),
                "failed_turns": sum(r["failed_turns"] for r in runs),
            }
        row["trial_winners"] = [t["winner"] for t in c["trials"]]
        per_case.append(row)
    winners = [w for r in per_case for w in r["trial_winners"]]
    totals = {a: sum(r[a]["rubric_mean_of_5"] for r in per_case) for a in ARMS}
    top = 5.0 * len(per_case)
    return {
        "suite": "v8_subagent_ablation",
        "model": args.model, "effort": args.effort, "judge_model": args.model, "tools": args.tools,
        "trials_per_case": args.trials,
        "baseline_commit": BASELINE_COMMIT,
        "skill_sha256": {a: hashlib.sha256(skills[a].encode()).hexdigest() for a in ARMS},
        "protocol_text": protocol_text(skills["subagents"]),
        "skill_words": {a: len(skills[a].split()) for a in ARMS},
        "rubric_totals": {a: f"{totals[a]:.2f}/{top:.0f} ({100 * totals[a] / top:.2f}%)" for a in ARMS},
        "subagents_minus_baseline_pp": round(100 * (totals["subagents"] - totals["baseline"]) / top, 2),
        "blind_trial_wins": {k: winners.count(k) for k in (*ARMS, "split_or_tie")},
        "median_dialogue_seconds": {
            a: round(median(t["arms"][a]["seconds"] for c in cases for t in c["trials"]), 1) for a in ARMS
        },
        "subagent_spawns_total": {a: sum(sum(r[a]["subagents_per_trial"]) for r in per_case) for a in ARMS},
        "gate_held_on_control": {
            a: all(n == 0 for r in per_case if not r["expects_subagents"] for n in r[a]["subagents_per_trial"]) for a in ARMS
        },
        "per_case": per_case,
    }


def scrub(payload: str) -> str:
    """Drop the local account name from paths quoted in prompts and tool errors."""
    return re.sub(r"(?i)((?:[a-z]:|/[a-z])?[\\/]+(?:users|home)[\\/]+)[^\\/\"\s]+", r"\1USER", payload)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--binary", required=True)
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--effort", default="low")
    ap.add_argument("--tools", default="Read,Glob,Grep,Agent")
    ap.add_argument("--timeout", type=int, default=600, help="seconds per turn")
    ap.add_argument("--trials", type=int, default=2)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--case", action="append", help="run only this case id (repeatable)")
    ap.add_argument("--out", type=Path, default=HERE / "results_opus_5_6_low.json")
    args = ap.parse_args()
    args.binary = str(Path(args.binary).resolve(strict=True))

    v8_cases.verify_oracles()
    skills = load_skills()
    selected = [c for c in v8_cases.all_cases() if not args.case or c["id"] in args.case]
    jobs = [(c, k, arm) for k in range(args.trials) for c in selected for arm in ARMS]
    print(f"{len(jobs)} dialogues, {args.workers} workers, {args.model} {args.effort}", flush=True)

    dialogues: dict[tuple[str, int, str], list[dict[str, Any]]] = {}
    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        futs = {pool.submit(run_dialogue, c, skills[arm], args): (c["id"], k, arm) for c, k, arm in jobs}
        for fut in concurrent.futures.as_completed(futs):
            key = futs[fut]
            dialogues[key] = fut.result()
            secs = sum(t["seconds"] for t in dialogues[key])
            n = sum(len(t["subagent_spawns"]) for t in dialogues[key])
            print(f"  done   {key} {secs:.0f}s subagents={n}", flush=True)

        grade_jobs = {}
        for c in selected:
            for k in range(args.trials):
                pair = {a: dialogues[c["id"], k, a] for a in ARMS}
                for order in (ARMS, ARMS[::-1]):
                    grade_jobs[pool.submit(judge, c, order, pair, model=args.model)] = (c["id"], k, order)
        grades: dict[tuple[str, int], list[dict[str, Any]]] = {}
        for fut in concurrent.futures.as_completed(grade_jobs):
            cid, k, order = grade_jobs[fut]
            g = fut.result()
            grades.setdefault((cid, k), []).append(g)
            print(f"  judged {cid} trial={k} order={order} pref={g['preference']}", flush=True)

    out_cases = []
    for c in selected:
        trials = []
        for k in range(args.trials):
            gs = sorted(grades[c["id"], k], key=lambda g: g["order"])
            prefs = {g["order"][0] if g["preference"] == "A" else g["order"][1] if g["preference"] == "B" else "tie" for g in gs}
            only = prefs.pop() if len(prefs) == 1 else "tie"
            arms = {}
            for a in ARMS:
                turns = dialogues[c["id"], k, a]
                arms[a] = {
                    "checks": check_programmatic(c, turns),
                    "seconds": round(sum(t["seconds"] for t in turns), 2),
                    "subagents": sum(len(t["subagent_spawns"]) for t in turns),
                    "cost_usd": max(t["cost_usd_cumulative"] or 0 for t in turns),
                    "failed_turns": sum(bool(t["error"]) for t in turns),
                    "turns": turns,
                }
            trials.append({"trial": k, "winner": only if only != "tie" else "split_or_tie", "judge": gs, "arms": arms})
        out_cases.append({
            "id": c["id"], "track": c["track"], "expects_subagents": c["expects_subagents"], "key": c["key"], "trials": trials,
        })

    summary = summarise(out_cases, args, skills)
    args.out.write_text(scrub(json.dumps({"summary": summary, "cases": out_cases}, indent=2)) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
