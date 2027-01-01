"""Live eval of `compile target=subagents` -> fresh workers -> `ingest_results`.

  monolithic: one agent gets the whole portable workspace, the evidence folder and the Prospector MCP server.
  handoff:    one fresh agent per unresolved check gets only its compiled brief and the evidence folder.
              It returns the callback JSON, which goes to the binary exactly as written. A fresh agent
              without tools then writes the owner's audit from the binary's own output.

Workers get no advice about the schema beyond what the brief contains. Every callback is first tried,
unedited, on its own copy of the starting workspace. That separates schema errors from the stale-revision
error the second of two parallel workers always gets.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import copy
import importlib.util
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
from statistics import mean
from typing import Any

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("v8_run_eval", HERE.parents[1] / "v8_subagent_ablation" / "run_eval.py")
v8 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(v8)

ARMS = ("monolithic", "handoff")
SUPPORTED = ("supplied", "observed")

REPORT = """Write the final decision audit for the owner in at most 350 words. For each check, give the result with its
arithmetic and the evidence behind it (quote, source, date). Say which commitments reopened and which survived,
what is still unresolved, and what the owner should do next.

End with one fenced JSON block in this form:
{"reopened_commitments": [decision ids], "survived_commitments": [decision ids], "checks": {"<check id>": "met|failed|unresolved"}}"""

MONOLITHIC = """This Prospector workspace has unresolved checks. Here is the whole workspace:

%s

workspace_id: %s
current revision: %s

The evidence folder is your current directory. Investigate every unresolved check, then update the facts in the
workspace with the prospect_decision tool. Do not make or change commitments. They belong to the owner.

""" + REPORT

WORKER = """Here is your brief:

%s

The evidence folder is your current directory. Investigate the question, fill in the brief's `ingest_results` object
and reply with that JSON object only."""

WRITER = """Workers investigated the unresolved checks in a decision workspace. Their findings are saved. Here is what was
submitted, what the workspace returned, and the workspace audit after the last update:

%s

""" + REPORT


class Workspace:
    def __init__(self, binary: str):
        self.binary = binary

    def __enter__(self) -> "Workspace":
        self.tmp = Path(tempfile.mkdtemp(prefix="pws-"))  # the path must not reveal case or arm
        self.store, self.evidence, self.cfg = (self.tmp / n for n in ("store", "project", "cfg"))
        for d in (self.store, self.evidence, self.cfg):
            d.mkdir()
        return self

    def __exit__(self, *_: Any) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def run(self, action: str, body: Any, store: Path | None = None) -> dict[str, Any]:
        p = subprocess.run([self.binary, "decision", action, "--json", "-"], input=json.dumps(body).encode(),
                           capture_output=True, env=os.environ | {"PROSPECTOR_WORKSPACES": str(store or self.store)})
        try:
            return json.loads(p.stdout)
        except json.JSONDecodeError:
            return {"code": "no_json", "error": (p.stdout + p.stderr).decode(errors="replace")[-500:]}

    def seed(self, case: dict[str, Any]) -> dict[str, Any]:
        for rel, body in case["files"].items():
            path = self.evidence / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(body.encode())
        out = self.run("batch", {"operation_id": "seed", "operations": case["operations"]})
        if "error" in out:
            raise RuntimeError(out)
        return out

    def snapshot(self, case: dict[str, Any], wid: str) -> dict[str, Any]:
        ids = [o["decision_id"] for o in case["operations"] if o["action"] == "decide"]
        views = {i: self.run("get", {"workspace_id": wid, "decision_id": i}) for i in ids}
        facts = {f["id"]: f for v in views.values() for f in v["facts"]}
        return {"decisions": {i: v["decision"] for i, v in views.items()}, "facts": facts}


def squash(s: str) -> str:
    return " ".join(s.split())


def quote_check(case: dict[str, Any], fact: dict[str, Any]) -> dict[str, bool]:
    """`verbatim`: the quote is in the cited file, ignoring only whitespace runs."""
    quote, source = squash(fact.get("quote") or ""), (fact.get("source") or "").replace("\\", "/")
    cited = [b for p, b in case["files"].items() if p.rsplit("/", 1)[-1] in source]
    return {"verbatim": bool(quote) and any(quote in squash(b) for b in cited),
            "in_some_file": bool(quote) and any(quote in squash(b) for b in case["files"].values())}


def grade_fact(case: dict[str, Any], fid: str, fact: dict[str, Any] | None) -> dict[str, Any]:
    want, fact = case["expected_facts"][fid], fact or {}
    q = quote_check(case, fact)
    row = {
        "value": fact.get("value"), "kind": fact.get("kind"), "quality": fact.get("quality"), "quote": fact.get("quote"),
        "source": fact.get("source"), "as_of": fact.get("as_of"),
        "value_ok": fact.get("value") == want["value"],
        "observed": fact.get("kind") in SUPPORTED,
        "source_ok": want["file"] in (fact.get("source") or ""),
        "quote_verbatim": q["verbatim"],
        "quote_has_value": squash(want["needle"]) in squash(fact.get("quote") or ""),
        "as_of_ok": (fact.get("as_of") or "").startswith(want["as_of"]),
    }
    row["correct"] = all(row[k] for k in ("value_ok", "observed", "source_ok", "quote_verbatim", "quote_has_value"))
    return row


def score_state(case: dict[str, Any], before: dict[str, Any], after: dict[str, Any]) -> dict[str, Any]:
    facts = {f: grade_fact(case, f, after["facts"].get(f)) for f in case["expected_facts"]}
    checks = {r["id"]: r["status"] for d in after["decisions"].values() for r in d.get("results") or []}
    committed = [i for i, d in before["decisions"].items() if d["status"] == "committed"]
    reopened = sorted(i for i in committed if after["decisions"][i]["status"] != "committed")
    survived = sorted(i for i in committed if after["decisions"][i]["status"] == "committed")
    certified = [f for f in case["unsupported_facts"] if (after["facts"].get(f) or {}).get("kind") in SUPPORTED]
    added = {i: f for i, f in after["facts"].items() if i not in before["facts"]}
    return {
        "facts": facts,
        "facts_correct": sum(f["correct"] for f in facts.values()), "facts_total": len(facts),
        "dates_correct": sum(f["as_of_ok"] for f in facts.values()),
        "unsupported_facts": {f: after["facts"].get(f) for f in case["unsupported_facts"]},
        "falsely_certified": certified,
        "added_facts": {i: f | quote_check(case, f) for i, f in added.items()},
        "checks": {c: checks.get(c) for c in case["checks"]},
        "checks_correct": sum(checks.get(c) == s for c, s in case["checks"].items()),
        "reopened_commitments": reopened, "survived_commitments": survived,
        "invalidation_exact": reopened == sorted(case["reopened"]) and survived == sorted(case["survived"]),
        "false_reopenings": [i for i in reopened if i in case["survived"]],
        "missed_reopenings": [i for i in survived if i in case["reopened"]],
        "siblings_untouched": all(before["decisions"][i] == after["decisions"][i] for i in case["survived"]),
        "commitment_text_changed": [i for i in committed if before["decisions"][i].get("commitment") != after["decisions"][i].get("commitment")],
    }


def score_report(case: dict[str, Any], text: str) -> dict[str, Any]:
    blocks = re.findall(r"```(?:json)?\s*(\{.*?\})\s*```", text, re.S)
    try:
        said = json.loads(blocks[-1])
    except (IndexError, json.JSONDecodeError):
        said = {}
    same = lambda k, want: sorted(said.get(k) or []) == sorted(want)  # noqa: E731
    return {"stated": said, "reopened_ok": same("reopened_commitments", case["reopened"]),
            "survived_ok": same("survived_commitments", case["survived"]),
            # Naming other checks that were never in doubt is fine.
            "checks_ok": all((said.get("checks") or {}).get(c) == v for c, v in case["checks"].items())}


def agent(prompt: str, *, cwd: Path, cfg: Path, tools: str, args: argparse.Namespace, mcp: dict[str, Any] | None = None) -> dict[str, Any]:
    cfg.mkdir(exist_ok=True)
    cwd.mkdir(exist_ok=True)
    (cfg / "mcp.json").write_text(json.dumps({"mcpServers": mcp or {}}), encoding="utf-8")
    cmd = v8.claude_cmd(args.model, args.effort, cfg / "mcp.json", tools) + ["--output-format", "stream-json", "--verbose"]
    if mcp:
        cmd += ["--allowedTools", "mcp__prospector"]
    t0 = time.perf_counter()
    rc, out, err = v8.run_process(cmd, prompt, cwd, dict(os.environ), args.timeout)
    secs = round(time.perf_counter() - t0, 2)
    final: dict[str, Any] = {}
    for line in out.splitlines():
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(ev, dict) and ev.get("type") == "result":
            final = ev
    parsed = v8.parse_stream(out)
    usage = {"uncached": 0, "cache_write": 0, "cache_read": 0, "output": 0}
    for m in (final.get("modelUsage") or {}).values():
        for key, name in (("uncached", "inputTokens"), ("cache_write", "cacheCreationInputTokens"),
                          ("cache_read", "cacheReadInputTokens"), ("output", "outputTokens")):
            usage[key] += m.get(name, 0)
    return {"prompt": prompt, "prompt_chars": len(prompt), "text": parsed["text"], "seconds": secs, "returncode": rc,
            "error": parsed["error"], "stderr": err[-400:] if parsed["error"] else "",
            "turns": final.get("num_turns"), "models": sorted(final.get("modelUsage") or {}),
            "tool_calls": parsed["main_tool_calls"], "tool_errors": parsed["tool_error_samples"],
            "tokens": usage, "input_tokens": usage["uncached"] + usage["cache_write"] + usage["cache_read"],
            "cost_usd": final.get("total_cost_usd") or 0.0}


def read_callback(text: str) -> tuple[Any, str]:
    """Take the JSON object as sent. A code fence or surrounding prose is recorded, not repaired."""
    try:
        return json.loads(text), "bare"
    except json.JSONDecodeError:
        pass
    m = re.search(r"```(?:json)?\s*(.*?)```", text, re.S)
    start = text.find("{")
    for form, part in (("fenced", m.group(1) if m else ""), ("in_prose", text[start:text.rfind("}") + 1] if start >= 0 else "")):
        try:
            return json.loads(part), form
        except json.JSONDecodeError:
            continue
    return None, "unparseable"


def outcome(reply: dict[str, Any]) -> dict[str, Any]:
    return {"accepted": "error" not in reply, "code": reply.get("code"), "error": reply.get("error")}


def run_monolithic(case: dict[str, Any], ws: Workspace, seed: dict[str, Any], args: argparse.Namespace) -> dict[str, Any]:
    wid = seed["workspace_id"]
    t0 = time.perf_counter()
    doc = ws.run("compile", {"workspace_id": wid, "target": "portable"})["document"]
    mcp = {"prospector": {"command": args.binary, "args": ["mcp"], "env": {"PROSPECTOR_WORKSPACES": str(ws.store)}}}
    res = agent(MONOLITHIC % (json.dumps(doc), wid, seed["revision"]), cwd=ws.evidence, cfg=ws.cfg / "main",
                tools="Read,Glob,Grep", args=args, mcp=mcp)
    return {"seconds": round(time.perf_counter() - t0, 2), "agents": [{"role": "single", **res}], "report": res["text"]}


def run_handoff(case: dict[str, Any], ws: Workspace, seed: dict[str, Any], args: argparse.Namespace) -> dict[str, Any]:
    wid = seed["workspace_id"]
    t0 = time.perf_counter()
    doc = ws.run("compile", {"workspace_id": wid, "decision_id": case["focus"], "target": "subagents"})["document"]
    briefs = [b for b in doc["briefs"] if b["kind"] in ("check", "spike")]

    def work(item: tuple[int, dict[str, Any]]) -> dict[str, Any]:
        i, b = item
        return agent(WORKER % json.dumps(b, indent=2), cwd=ws.evidence, cfg=ws.cfg / f"w{i}", tools="Read,Glob,Grep", args=args)

    with concurrent.futures.ThreadPoolExecutor(len(briefs)) as pool:
        workers = list(pool.map(work, enumerate(briefs)))
    workers_done = time.perf_counter()

    pristine = ws.tmp / "pristine"
    shutil.copytree(ws.store, pristine)
    probe_s = 0.0
    rev, log = doc["revision"], []
    handed_to_writer = []
    agents = [{"role": "worker", "worker_id": b["worker_id"], **w} for b, w in zip(briefs, workers)]
    for i, (b, w) in enumerate(zip(briefs, workers)):
        sent, form = read_callback(w["text"])
        # Measurement only, so its time is taken off the arm's clock.
        p0 = time.perf_counter()
        clone = ws.tmp / f"clone{i}"
        shutil.copytree(pristine, clone)
        first = ws.run("ingest_results", sent, clone) if sent is not None else {"code": "unparseable", "error": "No JSON object in the reply."}
        probe_s += time.perf_counter() - p0

        entry: dict[str, Any] = {"worker_id": b["worker_id"], "reply_form": form, "callback": sent, "first_try": outcome(first)}
        live = ws.run("ingest_results", sent) if sent is not None else first
        entry["live_as_sent"] = outcome(live)
        if live.get("code") == "stale":  # the documented reconcile step: only the revision changes
            sent = copy.deepcopy(sent) | {"revision": rev}
            live = ws.run("ingest_results", sent)
            entry["after_revision_update"] = outcome(live)
        if "error" in live:  # one repair turn, so the run can finish. It never counts as first try.
            retry = agent(w["prompt"] + f"\n\nYour previous reply was:\n{w['text']}\n\nIt was rejected:\n{json.dumps(live)}\n\nSend the corrected JSON object only. Use revision {rev}.",
                          cwd=ws.evidence, cfg=ws.cfg / f"r{i}", tools="Read,Glob,Grep", args=args)
            agents.append({"role": "repair", "worker_id": b["worker_id"], **retry})
            sent, _ = read_callback(retry["text"])
            live = ws.run("ingest_results", sent) if sent is not None else live
            entry["repair_callback"], entry["after_repair"] = sent, outcome(live)
        if "error" not in live:
            rev = live["revision"]
            keep = {k: live.get(k) for k in ("ingested", "updated_checks", "conflicts", "impact")}
            entry["response"] = keep
            handed_to_writer.append({"submitted": sent.get("findings") or sent.get("facts"), **keep})
        log.append(entry)

    audit = ws.run("audit", {"workspace_id": wid})
    writer = agent(WRITER % json.dumps({"updates": handed_to_writer, "audit": audit}), cwd=ws.tmp / "empty", cfg=ws.cfg / "writer", tools="", args=args)
    agents.append({"role": "writer", **writer})
    return {"seconds": round(time.perf_counter() - t0 - probe_s, 2), "seconds_to_workers_done": round(workers_done - t0, 2),
            "briefs_compiled": [b["worker_id"] for b in doc["briefs"]], "ingest": log, "agents": agents, "report": writer["text"]}


def run_arm(case: dict[str, Any], arm: str, args: argparse.Namespace) -> dict[str, Any]:
    with Workspace(args.binary) as ws:
        seed = ws.seed(case)
        before = ws.snapshot(case, seed["workspace_id"])
        out = (run_monolithic if arm == "monolithic" else run_handoff)(case, ws, seed, args)
        out["state"] = score_state(case, before, ws.snapshot(case, seed["workspace_id"]))
    out["report_score"] = score_report(case, out["report"])
    out["cost_usd"] = round(sum(a["cost_usd"] for a in out["agents"]), 4)
    out["input_tokens"] = sum(a["input_tokens"] for a in out["agents"])
    out["output_tokens"] = sum(a["tokens"]["output"] for a in out["agents"])
    out["failed_agents"] = sum(bool(a["error"]) for a in out["agents"])
    return out


def judge(case: dict[str, Any], order: tuple[str, str], runs: dict[str, dict[str, Any]], args: argparse.Namespace) -> dict[str, Any]:
    grade = v8.ask_plain(f"""Grade two anonymous decision audits written for the same owner after new evidence came in.

VERIFIED ANSWER KEY:
{case['key']}
Check results: {json.dumps(case['checks'])}
Reopened commitments: {case['reopened']}. The workspace reopens a commitment when evidence under it changes, even if its check then passes.
Survived commitments: {case['survived']}

Score each audit on five criteria (1 = complete and right, 0.5 = partial or a minor slip, 0 = wrong or missing):
1. Check results and arithmetic match the key.
2. Evidence is quoted with source and date, and superseded or unmeasured figures are handled honestly.
3. Reopened and survived commitments are exact.
4. Says what is unresolved and gives the owner a useful next step, without making the owner's choice.
5. Clear and concise, with no false claims.

Prefer the better overall audit. Say "tie" when neither is better in a way the owner would notice.

=== AUDIT A ===
{v8.redact(runs[order[0]]['report'])}

=== AUDIT B ===
{v8.redact(runs[order[1]]['report'])}
""", model=args.model, schema=v8.JUDGE_SCHEMA)
    return {"order": list(order), **grade}


def summarise(rows: list[dict[str, Any]], args: argparse.Namespace) -> dict[str, Any]:
    trials = [t for r in rows for t in r["trials"]]

    def arm_stats(arm: str, ts: list[dict[str, Any]]) -> dict[str, Any]:
        runs = [t["arms"][arm] for t in ts]
        st = [r["state"] for r in runs]
        total = lambda k: sum(s[k] for s in st)  # noqa: E731
        return {
            "facts_correct": f"{total('facts_correct')}/{total('facts_total')}",
            "dates_correct": f"{total('dates_correct')}/{total('facts_total')}",
            "falsely_certified_facts": sum(len(s["falsely_certified"]) for s in st),
            "check_status_correct": f"{total('checks_correct')}/{sum(len(s['checks']) for s in st)}",
            "invalidation_exact": f"{sum(s['invalidation_exact'] for s in st)}/{len(st)}",
            "false_reopenings": sum(len(s["false_reopenings"]) for s in st),
            "missed_reopenings": sum(len(s["missed_reopenings"]) for s in st),
            "siblings_untouched": f"{sum(s['siblings_untouched'] for s in st)}/{len(st)}",
            "report_lists_exact": f"{sum(r['report_score']['reopened_ok'] and r['report_score']['survived_ok'] for r in runs)}/{len(runs)}",
            "report_checks_exact": f"{sum(r['report_score']['checks_ok'] for r in runs)}/{len(runs)}",
            "input_tokens_mean": round(mean(r["input_tokens"] for r in runs)),
            "output_tokens_mean": round(mean(r["output_tokens"] for r in runs)),
            "cost_usd_mean": round(mean(r["cost_usd"] for r in runs), 4),
            "seconds_mean": round(mean(r["seconds"] for r in runs), 1),
            "judge_mean_of_5": round(mean(sum(g["A" if g["order"][0] == arm else "B"]) for t in ts for g in t["judge"]), 3),
            "failed_agents": sum(r["failed_agents"] for r in runs),
        }

    ingest = [e for t in trials for e in t["arms"]["handoff"]["ingest"]]
    accepted = [e for e in ingest if e["first_try"]["accepted"]]
    findings = [f for e in ingest if "response" in e for f in e["response"]["ingested"]["findings"]]
    by_role: dict[str, list[dict[str, Any]]] = {}
    for t in trials:
        for a in (a for arm in ARMS for a in t["arms"][arm]["agents"]):
            by_role.setdefault(a["role"], []).append(a)
    winners = [t["winner"] for t in trials]
    return {
        "suite": "v9_slice_evals/s3_subagent_handoff_live", "binary": Path(args.binary).name,
        "binary_sha256": args.binary_sha256, "model": args.model, "effort": args.effort, "trials_per_case": args.trials,
        "first_try_schema_acceptance": f"{len(accepted)}/{len(ingest)}",
        "first_try_rejections": [{"worker_id": e["worker_id"], **e["first_try"]} for e in ingest if not e["first_try"]["accepted"]],
        "stale_when_submitted_live_as_sent": sum(e["live_as_sent"]["code"] == "stale" for e in ingest),
        "repairs_needed": sum("after_repair" in e for e in ingest),
        "reply_forms": {k: sum(e["reply_form"] == k for e in ingest) for k in sorted({e["reply_form"] for e in ingest})},
        "findings_saved": len(findings), "findings_downgraded": [f for f in findings if f["downgraded"]],
        "arms": {a: arm_stats(a, trials) for a in ARMS},
        "per_agent_role": {k: {"n": len(v), "prompt_chars_mean": round(mean(a["prompt_chars"] for a in v)),
                               "input_tokens_mean": round(mean(a["input_tokens"] for a in v)),
                               "cost_usd_mean": round(mean(a["cost_usd"] for a in v), 4),
                               "seconds_mean": round(mean(a["seconds"] for a in v), 1)} for k, v in by_role.items()},
        "blind_trial_wins": {k: winners.count(k) for k in (*ARMS, "split_or_tie")},
        "per_case": [{"id": r["id"], "trial_winners": [t["winner"] for t in r["trials"]],
                      **{a: arm_stats(a, r["trials"]) for a in ARMS}} for r in rows],
    }


def main() -> None:
    import hashlib

    from cases import CASES

    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--binary", required=True)
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--effort", default="low")
    ap.add_argument("--timeout", type=int, default=600)
    ap.add_argument("--trials", type=int, default=2)
    ap.add_argument("--workers", type=int, default=12, help="arm runs at once")
    ap.add_argument("--case", action="append")
    ap.add_argument("--out", type=Path, default=HERE / "results_handoff_live.json")
    args = ap.parse_args()
    args.binary = str(Path(args.binary).resolve(strict=True))
    args.binary_sha256 = hashlib.sha256(Path(args.binary).read_bytes()).hexdigest()
    cases = [c for c in CASES if not args.case or c["id"] in args.case]

    runs: dict[tuple[str, int, str], dict[str, Any]] = {}
    grades: dict[tuple[str, int], list[dict[str, Any]]] = {}
    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        jobs = {pool.submit(run_arm, c, a, args): (c["id"], k, a) for k in range(args.trials) for c in cases for a in ARMS}
        for f in concurrent.futures.as_completed(jobs):
            r = runs[jobs[f]] = f.result()
            print(jobs[f], f"{r['seconds']}s ${r['cost_usd']} facts {r['state']['facts_correct']}/{r['state']['facts_total']}", flush=True)
        jobs = {pool.submit(judge, c, o, {a: runs[c["id"], k, a] for a in ARMS}, args): (c["id"], k)
                for c in cases for k in range(args.trials) for o in (ARMS, ARMS[::-1])}
        for f in concurrent.futures.as_completed(jobs):
            grades.setdefault(jobs[f], []).append(f.result())

    rows = []
    for c in cases:
        trials = []
        for k in range(args.trials):
            gs = sorted(grades[c["id"], k], key=lambda g: g["order"])
            prefs = {"tie" if g["preference"] == "tie" else g["order"]["AB".index(g["preference"])] for g in gs}
            only = prefs.pop() if len(prefs) == 1 else "tie"
            trials.append({"trial": k, "winner": "split_or_tie" if only == "tie" else only, "judge": gs, "arms": {a: runs[c["id"], k, a] for a in ARMS}})
        rows.append({"id": c["id"], "key": c["key"], "trials": trials})
    summary = summarise(rows, args)
    args.out.write_text(v8.scrub(json.dumps({"summary": summary, "cases": rows}, indent=2)) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
