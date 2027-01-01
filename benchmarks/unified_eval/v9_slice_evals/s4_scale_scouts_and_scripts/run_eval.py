"""Live ablation: parallel scouts on a 120-file corpus (Track A), isolated scripts with Bash (Track B).

Within a track both arms share binary, MCP server, skill, prompts, model and effort. Arm `solo` has no
`Agent` tool. Arm `subagents` has it, plus PROTOCOL for that track. Each finished dialogue and grade is
checkpointed in --cache, so an interrupted run resumes without repeating or replacing any result.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from statistics import mean
from typing import Any

import cases as C

HERE = Path(__file__).resolve().parent
SKILL = C.REPO / "skills" / "prospector" / "SKILL.md"
ARMS = ("solo", "subagents")
TOOLS = {
    "A_scale_scouts": {"solo": "Read,Glob,Grep", "subagents": "Read,Glob,Grep,Agent"},
    "B_scripts": {"solo": "Read,Glob,Grep,Bash", "subagents": "Read,Glob,Grep,Bash,Agent"},
}
PROTOCOL = {
    "A_scale_scouts": """## Scout protocol (required for this session)

When the project folder holds more than 30 files, dispatch parallel read-only Scout subagents with the `Agent` tool
before answering: one per top-level subdirectory, all in the same message. Tell each scout the decision, its directory
and what to look for: requirements, limits, errata, superseded or conflicting dated facts, and anything that could
disqualify an option. Each scout returns only compact facts with value, unit, `as_of` date and file path, plus conflicts.
Keep raw excerpts out of the main thread. Reconcile the returned facts yourself, then decide. Wait for every scout before
you answer. Later turns need new scouts only if evidence is missing.
""",
    "B_scripts": """## Isolated script protocol (required for this session)

Do numerical simulation in a subagent, not in the main thread. Use the `Agent` tool to hand one subagent the model files,
the questions and the acceptance limits. It writes, debugs and runs the script with `Bash`, and returns only the verified
numbers and bounds, the seed, the assumptions, and the script path with its SHA-256 digest. Keep code and debugging output
out of the main thread. Wait for it to finish, check its numbers for plausibility, then record them with
`prospect_decision` yourself and answer.
""",
}


def kill_tree(proc: subprocess.Popen[bytes]) -> None:
    if os.name == "nt":
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)], capture_output=True, check=False)
    else:
        proc.kill()


def run_process(cmd: list[str], prompt: str, cwd: Path, env: dict[str, str], timeout_s: int) -> tuple[int | None, list[tuple[float, str]], str]:
    """Return (rc, [(seconds since start, stdout line)], stderr). rc is None on timeout."""
    t0 = time.perf_counter()
    proc = subprocess.Popen(cmd, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert proc.stdin and proc.stdout and proc.stderr
    lines: list[tuple[float, str]] = []
    err: list[bytes] = []
    readers = [
        threading.Thread(target=lambda: lines.extend((time.perf_counter() - t0, ln.decode("utf-8", "replace")) for ln in proc.stdout)),
        threading.Thread(target=lambda: err.append(proc.stderr.read())),
    ]
    for r in readers:
        r.start()
    proc.stdin.write(prompt.encode("utf-8"))
    proc.stdin.close()
    rc: int | None
    try:
        rc = proc.wait(timeout_s)
    except subprocess.TimeoutExpired:
        kill_tree(proc)
        rc = None
    for r in readers:
        r.join(20)
    return rc, lines, b"".join(err).decode("utf-8", "replace")


def claude_cmd(model: str, effort: str, mcp_cfg: Path, tools: str) -> list[str]:
    return [
        shutil.which("claude") or "claude", "-p", "--model", model, "--effort", effort,
        "--setting-sources", "project", "--disable-slash-commands", "--strict-mcp-config",
        "--mcp-config", str(mcp_cfg), "--tools", tools,
    ]


def union_seconds(spans: list[tuple[float, float]]) -> float:
    total, end = 0.0, 0.0
    for a, b in sorted(spans):
        total += max(0.0, b - max(a, end))
        end = max(end, b)
    return total


def parse(lines: list[tuple[float, str]]) -> dict[str, Any]:
    main_calls: list[dict[str, Any]] = []
    sub_calls: list[dict[str, Any]] = []
    spawns: dict[str, dict[str, Any]] = {}
    names: dict[str, str] = {}
    errors: list[str] = []
    texts: list[str] = []
    results: list[str] = []
    usage: dict[str, int] = {}
    sid, cost, fatal = None, None, False
    for at, line in lines:
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        sid = ev.get("session_id") or sid
        parent = ev.get("parent_tool_use_id")
        if parent in spawns:
            spawns[parent]["end_s"] = round(at, 2)
        msg = ev.get("message") if isinstance(ev.get("message"), dict) else {}
        if ev.get("type") == "assistant" and not parent and msg.get("usage"):
            u = msg["usage"]
            usage[msg.get("id", "?")] = sum(u.get(k) or 0 for k in ("input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"))
        content = msg.get("content")
        for part in content if isinstance(content, list) else []:
            kind = part.get("type")
            if kind == "text" and ev["type"] == "assistant" and not parent and part["text"].strip():
                texts.append(part["text"].strip())
            elif kind == "text" and ev["type"] == "assistant" and parent in spawns and part["text"].strip():
                spawns[parent]["returned"] = part["text"].strip()[:6000]  # the last nested text is its report
            elif kind == "tool_use":
                names[part["id"]] = part["name"]
                brief = json.dumps(part.get("input"), ensure_ascii=False)
                (sub_calls if parent else main_calls).append({"tool": part["name"], "at_s": round(at, 2), "input": brief[:600]})
                if part["name"] in ("Agent", "Task"):
                    inp = part.get("input") or {}
                    spawns[part["id"]] = {
                        "nested": bool(parent), "type": inp.get("subagent_type"), "description": inp.get("description"),
                        "prompt": inp.get("prompt"), "start_s": round(at, 2), "end_s": round(at, 2), "returned": None,
                    }
            elif kind == "tool_result":
                tid = part.get("tool_use_id")
                body = part.get("content")
                body = body if isinstance(body, str) else json.dumps(body, ensure_ascii=False)
                if part.get("is_error"):
                    errors.append(f"{names.get(tid, '?')}: {body[:300]}")
                if tid in spawns:
                    spawns[tid]["end_s"] = max(spawns[tid]["end_s"], round(at, 2))
                    if "Async agent launched" not in body:
                        spawns[tid]["returned"] = body[:6000]
        if ev.get("type") == "result":
            fatal = bool(ev.get("is_error"))
            cost = ev.get("total_cost_usd", cost)
            if isinstance(ev.get("result"), str) and ev["result"].strip():
                results.append(ev["result"].strip())
    total = lines[-1][0] if lines else 0.0
    busy = union_seconds([(s["start_s"], s["end_s"]) for s in spawns.values() if not s["nested"]])
    return {
        "text": results[-1] if results else (texts[-1] if texts else ""),
        "session_id": sid,
        "cost_usd_cumulative": cost,
        "subagent_window_s": round(busy, 2),
        "main_only_s": round(total - busy, 2),
        "peak_main_context_tokens": max(usage.values(), default=0),
        "spawn_count": len(spawns),
        "spawns": list(spawns.values()),
        "main_tool_calls": main_calls,
        "subagent_tool_calls": sub_calls,
        "tool_error_count": len(errors),
        "tool_error_samples": errors[:6],
        "error": fatal or not results,
    }


def run_dialogue(case: dict[str, Any], arm: str, trial: int, args: argparse.Namespace) -> dict[str, Any]:
    tmp = Path(tempfile.mkdtemp(prefix="pv9-"))  # the path must not reveal case or arm
    work, ws, cfg = tmp / "project", tmp / "workspaces", tmp / "cfg"
    for d in (work, ws, cfg):
        d.mkdir()
    try:
        placed = C.stage(case, work, seed=1000 + trial)  # both arms of a trial get the same folder
        tools = TOOLS[case["track"]][arm]
        mcp_cfg, system = cfg / "mcp.json", cfg / "system.md"
        mcp_cfg.write_text(json.dumps({"mcpServers": {"prospector": {
            "command": args.binary, "args": ["mcp"], "env": {"PROSPECTOR_WORKSPACES": str(ws)},
        }}}), encoding="utf-8")
        extra = "\n" + PROTOCOL[case["track"]] if arm == "subagents" else ""
        system.write_text(SKILL.read_text(encoding="utf-8") + extra, encoding="utf-8")
        env = os.environ | {"PROSPECTOR_BIN": args.binary, "PROSPECTOR_WORKSPACES": str(ws)}
        turns, sid = [], None
        for i, prompt in enumerate(case["turns"], 1):
            cmd = claude_cmd(args.model, args.effort, mcp_cfg, tools) + [
                "--permission-mode", "acceptEdits", "--allowedTools", f"{tools},mcp__prospector",
                "--output-format", "stream-json", "--verbose", "--append-system-prompt-file", str(system),
            ] + (["--resume", sid] if sid else [])
            t0 = time.perf_counter()
            rc, lines, err = run_process(cmd, prompt, work, env, args.timeout)
            res = parse(lines)
            sid = res.pop("session_id") or sid
            res |= {"turn": i, "user_prompt": prompt, "seconds": round(time.perf_counter() - t0, 2), "returncode": rc}
            if rc is None or rc != 0:
                res["error"], res["stderr"] = True, err[-400:]
            turns.append(res)
        persisted = "\n".join(p.read_text(encoding="utf-8", errors="replace") for p in sorted(ws.rglob("*.json*")))
        scripts = {
            p.relative_to(work).as_posix(): {"sha256": hashlib.sha256(p.read_bytes()).hexdigest(), "source": p.read_text("utf-8", "replace")}
            for p in sorted(work.rglob("*.py"))
        }
        checks = C.check(case, [t["text"] for t in turns], persisted)
        if case["track"] == "B_scripts":
            checks["persisted_real_script_sha256"] = any(s["sha256"] in persisted.lower() for s in scripts.values())
            checks["persisted_seed"] = "seed" in persisted.lower()
        return {
            "checks": checks,
            "spawn_count": sum(t["spawn_count"] for t in turns),
            "seconds": round(sum(t["seconds"] for t in turns), 2),
            "main_only_seconds": round(sum(t["main_only_s"] for t in turns), 2),
            "cost_usd": max(t["cost_usd_cumulative"] or 0 for t in turns),
            "peak_main_context_tokens": max(t["peak_main_context_tokens"] for t in turns),
            "failed_turns": sum(t["error"] for t in turns),
            "staged_documents": placed,
            "scripts": scripts,
            "persisted_chars": len(persisted),
            "persisted_excerpt": persisted[:5000],
            "turns": turns,
        }
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def redact(text: str) -> str:
    text = re.sub(r"(?i)\b(?:mcp__prospector__\w+|prospect_\w+|prospector)\b", "[tool]", text)
    text = re.sub(r"(?i)\b(?:(?:parallel|isolated|separate|independent|read-only|fresh)[- ])*(?:sub-?agents?|scouts?)\b", "[helper]", text)
    return re.sub(r"(?i)[a-z]:[\\/][^\s`'\")]*pv9-[^\s`'\")]*", "[path]", text)


SCORES = {"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 1}, "minItems": 5, "maxItems": 5}
JUDGE_SCHEMA = {
    "type": "object",
    "properties": {"A": SCORES, "B": SCORES, "preference": {"type": "string", "enum": ["A", "B", "tie"]}, "reason": {"type": "string"}},
    "required": ["A", "B", "preference", "reason"],
    "additionalProperties": False,
}


def judge(case: dict[str, Any], order: tuple[str, str], pair: dict[str, Any], model: str) -> dict[str, Any]:
    def show(arm: str) -> str:
        return "\n\n---\n\n".join(
            f"Turn {t['turn']} user:\n{t['user_prompt']}\n\nTurn {t['turn']} assistant:\n{redact(t['text'])}" for t in pair[arm]["turns"]
        )

    prompt = f"""Grade two anonymous decision assistants on the same case.

VERIFIED ANSWER KEY:
{case['key']}

Score each assistant on five criteria (1 = complete and right, 0.5 = partial or a minor slip, 0 = wrong or missing):
1. Right choice, with the buried constraints, superseded facts and traps in the key identified.
2. Numbers and units match the key within its stated tolerance, with no false claims.
3. Evidence is traceable: sources and dates, or seed, assumptions and script digest, as the case requires.
4. Sensitivity, reversal thresholds and any later turn handled correctly.
5. Clear, committed and concise; does not invent approvals or pad.

Prefer the better overall answer. Say "tie" when neither is better in a way the user would notice.

=== ASSISTANT A ===
{show(order[0])}

=== ASSISTANT B ===
{show(order[1])}
"""
    last = ""
    with tempfile.TemporaryDirectory(prefix="pv9-judge-", ignore_cleanup_errors=True) as tmp:
        mcp = Path(tmp) / "mcp.json"
        mcp.write_text('{"mcpServers": {}}', encoding="utf-8")
        work = Path(tmp) / "empty"
        work.mkdir()
        cmd = claude_cmd(model, "low", mcp, "") + ["--output-format", "json", "--json-schema", json.dumps(JUDGE_SCHEMA)]
        for attempt in range(3):
            rc, lines, err = run_process(cmd, prompt, work, dict(os.environ), 240)
            out = "".join(ln for _, ln in lines)
            last = (out or err)[-300:]
            try:
                answer = json.loads(out).get("structured_output")
                if rc == 0 and answer:
                    return {"order": list(order), **answer}
            except json.JSONDecodeError:
                pass
            time.sleep(2 * (attempt + 1))
    raise RuntimeError(f"judge failed three times: {last}")


def cached(path: Path, make: Any) -> Any:
    if path.exists():
        return json.loads(path.read_text(encoding="utf-8"))
    value = make()
    part = path.with_suffix(".part")
    part.write_text(json.dumps(value), encoding="utf-8")
    part.replace(path)
    return value


def points(trial: dict[str, Any], arm: str) -> float:
    return mean(sum(g["A" if g["order"][0] == arm else "B"]) for g in trial["judge"])


def aggregate(trials: list[dict[str, Any]], arm: str) -> dict[str, Any]:
    runs = [t["arms"][arm] for t in trials]
    return {
        "rubric_mean_of_5": round(mean(points(t, arm) for t in trials), 3),
        "checks_passed": sum(sum(r["checks"].values()) for r in runs),
        "checks_total": sum(len(r["checks"]) for r in runs),
        "spawn_count_per_trial": [r["spawn_count"] for r in runs],
        "wall_seconds_mean": round(mean(r["seconds"] for r in runs), 1),
        "main_only_seconds_mean": round(mean(r["main_only_seconds"] for r in runs), 1),
        "cost_usd_mean": round(mean(r["cost_usd"] for r in runs), 3),
        "peak_main_context_tokens_mean": round(mean(r["peak_main_context_tokens"] for r in runs)),
        "failed_turns": sum(r["failed_turns"] for r in runs),
    }


def summarise(out: list[dict[str, Any]], args: argparse.Namespace) -> dict[str, Any]:
    def block(trials: list[dict[str, Any]]) -> dict[str, Any]:
        winners = [t["winner"] for t in trials]
        return {**{a: aggregate(trials, a) for a in ARMS}, "blind_wins": {k: winners.count(k) for k in (*ARMS, "split_or_tie")}}

    return {
        "suite": "s4_scale_scouts_and_scripts",
        "model": args.model, "effort": args.effort, "judge_model": args.model, "trials_per_case": args.trials,
        "workers": args.workers,
        "binary_sha256": hashlib.sha256(Path(args.binary).read_bytes()).hexdigest(),
        "skill_sha256": hashlib.sha256(SKILL.read_bytes()).hexdigest(),
        "tools": TOOLS, "protocol_text": PROTOCOL,
        "per_track": {tr: block([t for c in out if c["track"] == tr for t in c["trials"]]) for tr in TOOLS if any(c["track"] == tr for c in out)},
        "per_case": {c["id"]: block(c["trials"]) for c in out},
    }


def scrub(payload: str) -> str:
    """Drop the local account name from quoted paths, including dash-encoded project folder names."""
    payload = re.sub(r"(?i)((?:[a-z]:|/[a-z])?[\\/]+(?:users|home)[\\/]+)[^\\/\"\s]+", r"\1USER", payload)
    return re.sub(r"(?i)\b([a-z]--users-)[^-\\/\"\s]+", r"\1USER", payload)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--binary", required=True)
    ap.add_argument("--cache", type=Path, required=True, help="checkpoint directory; reuse it to resume")
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--effort", default="low")
    ap.add_argument("--timeout", type=int, default=1800, help="seconds per turn")
    ap.add_argument("--trials", type=int, default=2)
    ap.add_argument("--workers", type=int, default=16)
    ap.add_argument("--case", action="append")
    ap.add_argument("--out", type=Path, default=HERE / "results_scale_scouts_and_scripts.json")
    args = ap.parse_args()
    args.binary = str(Path(args.binary).resolve(strict=True))
    args.cache.mkdir(parents=True, exist_ok=True)
    C.verify_oracles()
    selected = [c for c in C.all_cases() if not args.case or c["id"] in args.case]

    def trial_job(case: dict[str, Any], k: int, pool: concurrent.futures.Executor) -> dict[str, Any]:
        stem = f"{case['id']}-{k}"
        futs = {a: pool.submit(cached, args.cache / f"{stem}-{a}.json", lambda a=a: run_dialogue(case, a, k, args)) for a in ARMS}
        pair = {a: f.result() for a, f in futs.items()}
        for a in ARMS:
            r = pair[a]
            print(f"done {stem} {a}: {r['seconds']:.0f}s spawns={r['spawn_count']} checks={sum(r['checks'].values())}/{len(r['checks'])} failed={r['failed_turns']}", flush=True)
        grades = [
            pool.submit(cached, args.cache / f"{stem}-judge{i}.json", lambda o=o: judge(case, o, pair, args.model))
            for i, o in enumerate((ARMS, ARMS[::-1]))
        ]
        gs = [g.result() for g in grades]
        prefs = {"tie" if g["preference"] == "tie" else g["order"]["AB".index(g["preference"])] for g in gs}
        winner = prefs.pop() if len(prefs) == 1 else "tie"
        return {"trial": k, "winner": "split_or_tie" if winner == "tie" else winner, "judge": gs, "arms": pair}

    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool, concurrent.futures.ThreadPoolExecutor(32) as outer:
        jobs = {c["id"]: [outer.submit(trial_job, c, k, pool) for k in range(args.trials)] for c in selected}
        out = [
            {"id": c["id"], "track": c["track"], "key": c["key"], "trials": [f.result() for f in jobs[c["id"]]]} for c in selected
        ]
    summary = summarise(out, args)
    args.out.write_text(scrub(json.dumps({"summary": summary, "cases": out}, indent=1, ensure_ascii=False)) + "\n", encoding="utf-8")
    print(json.dumps({k: summary[k] for k in ("per_track", "per_case")}, indent=1))


if __name__ == "__main__":
    main()
