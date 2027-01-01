"""Before/after evaluation of live `prospector decide` turns (Slice 1, host-run solver loop).

Both arms run `prospector decide --provider claude --model M` with the same brief in an isolated
workspace store. Only the binary differs. A recorder on PATH copies every provider exchange, so each
rejection can be traced to the reply that caused it. Judges run after all turns, without tools, and
see redacted text in both orders.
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
import sys
import tempfile
import time
from pathlib import Path
from statistics import mean, median
from typing import Any

import cases as suite

HERE = Path(__file__).resolve().parent
ARMS = ("baseline", "v8")
COMMITS = {"baseline": "4dcfee6", "v8": "1dfdef3"}
DEFAULT_BIN = Path.home() / ".gemini/antigravity-cli/brain/23f8bca0-95a9-4c5a-86d3-2289966cccfc/scratch/bin"
REPAIR = re.compile(r"^Your last proposal was rejected\. (.*?) Produce a fresh answer from the original input\.", re.S)


class Sandbox:
    """Private TEMP, workspace store, project directory and recorder for one turn."""

    def __init__(self, binary: str, claude: str, replies: list[str] | None = None) -> None:
        self.dir = Path(tempfile.mkdtemp(prefix="s1eval-"))  # the name must not reveal case or arm
        self.binary = binary
        for name in ("tmp", "log", "workspaces", "project", "cwd"):
            (self.dir / name).mkdir()
        entry = self.dir / "bin/node_modules/@anthropic-ai/claude-code"
        entry.mkdir(parents=True)
        shutil.copy(HERE / "recorder.js", entry / "cli.js")
        (self.dir / "bin/claude.cmd").write_text("@rem marker, never executed\n")
        config: dict[str, Any] = {"claude": claude}
        if replies is not None:
            config["replies"] = replies
        (self.dir / "log/config.json").write_text(json.dumps(config), encoding="utf-8")
        tmp = str(self.dir / "tmp")
        self.env = os.environ | {
            "PROSPECTOR_WORKSPACES": str(self.dir / "workspaces"), "TEMP": tmp, "TMP": tmp,
            "PATH": f"{self.dir / 'bin'}{os.pathsep}{os.environ['PATH']}",
        }

    def __enter__(self) -> "Sandbox":
        return self

    def __exit__(self, *_: Any) -> None:
        shutil.rmtree(self.dir, ignore_errors=True)

    def call(self, args: list[str], stdin: str, timeout: int = 300) -> tuple[int, str, str]:
        p = subprocess.run([self.binary, *args], input=stdin.encode(), capture_output=True, cwd=self.dir / "cwd", env=self.env, timeout=timeout)
        return p.returncode, p.stdout.decode("utf-8", "replace").strip(), p.stderr.decode("utf-8", "replace").strip()

    def decision(self, action: str, body: dict[str, Any]) -> dict[str, Any]:
        rc, out, err = self.call(["decision", action, "--json", "-"], json.dumps(body))
        if rc:
            raise RuntimeError(f"decision {action} failed: {out or err}")
        return json.loads(out)

    def seed(self, files: dict[str, str]) -> str:
        """A saved workspace whose owner has authorized the project directory."""
        for rel, body in files.items():
            dest = self.dir / "project" / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(body, encoding="utf-8")
        first = self.decision("decide", {"operation_id": "seed", "patch": {"objective": "Choose the battery pack for the winter relay."}})
        ready = self.decision("settings", {
            "workspace_id": first["workspace_id"], "revision": first["revision"], "operation_id": "root",
            "settings": {"root": str(self.dir / "project")},
        })
        return ready["workspace_id"]

    def exchanges(self) -> list[dict[str, Any]]:
        out = []
        for p in sorted((self.dir / "log").glob("*.prompt.txt")):
            stem = p.name.split(".")[0]
            prompt = p.read_text(encoding="utf-8", errors="replace")
            reply, meta = p.with_name(f"{stem}.reply.txt"), p.with_name(f"{stem}.meta.json")
            rejected = REPAIR.match(prompt)
            row: dict[str, Any] = {
                "prompt_chars": len(prompt), "prompt_sha256": hashlib.sha256(prompt.encode()).hexdigest(),
                "repair_reason": rejected[1] if rejected else None,
                "reply": reply.read_text(encoding="utf-8", errors="replace") if reply.exists() else None,
                **(json.loads(meta.read_text()) if meta.exists() else {"seconds": None, "status": "killed"}),
            }
            row["tools"] = tool_calls(row["reply"])
            if "\nTool results JSON" in prompt:
                row["tool_results_seen"] = prompt.split("\nTool results JSON", 1)[1].split("\n", 1)[1]
            out.append(row)
        return out


def tool_calls(reply: str | None) -> list[dict[str, Any]]:
    try:
        body = json.loads(re.sub(r"^```(?:json)?|```$", "", (reply or "").strip(), flags=re.M))
        return [{"tool": c["tool"], "kinds": sorted(c["arguments"]) if c["tool"] == "check" else None} for c in body["tool_calls"]]
    except (ValueError, KeyError, TypeError):
        return []


def advice(answer: str, view: dict[str, Any] | None) -> str:
    """What the owner can read in Studio: the printed answer plus the saved advice fields."""
    decision = (view or {}).get("decision") or {}
    parts = [answer]
    for key in ("recommendation", "rationale", "scope", "next_test"):
        body = decision.get(key)
        if isinstance(body, str) and body.strip() and body.strip() not in answer:
            parts.append(f"{key.replace('_', ' ').capitalize()}: {body.strip()}")
    return "\n\n".join(p for p in parts if p)


def run_turn(case: dict[str, Any], arm: str, trial: int, args: argparse.Namespace) -> dict[str, Any]:
    with Sandbox(args.bins[arm], args.claude) as box:
        cmd = ["decide", "-", "--provider", "claude", "--model", args.model]
        if "files" in case:
            cmd += ["--workspace", box.seed(case["files"])]
        t0 = time.perf_counter()
        rc, out, err = box.call(cmd, case["brief"])
        seconds = round(time.perf_counter() - t0, 2)
        saved = re.search(r"Workspace (\S+) · revision", err)
        view = box.decision("get", {"workspace_id": saved[1]}) if rc == 0 and saved else None
        exchanges = box.exchanges()
    text = advice(out, view) if rc == 0 else ""
    return {
        "case": case["id"], "arm": arm, "trial": trial, "completed": rc == 0, "seconds": seconds,
        "error": None if rc == 0 else err, "provider_calls": len(exchanges),
        "repair_reasons": [e["repair_reason"] for e in exchanges if e["repair_reason"]],
        "tools": [t for e in exchanges for t in e["tools"]],
        "checks": suite.programmatic(case, text), "advice": text, "answer": out,
        "decision": (view or {}).get("decision"), "exchanges": exchanges,
    }


JUDGE_SCHEMA = {
    "type": "object", "additionalProperties": False, "required": ["A", "B", "preference", "reason"],
    "properties": {
        **{k: {"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 1}, "minItems": 5, "maxItems": 5} for k in "AB"},
        "preference": {"type": "string", "enum": ["A", "B", "tie"]}, "reason": {"type": "string"},
    },
}


def redact(text: str) -> str:
    text = re.sub(r"(?i)\b(?:prospector|tool[_ ]results?|tool[_ ]calls?|scout)\b", "[tool]", text)
    return re.sub(r"(?i)\b(?:host[- ](?:run|computed|checked)|solvers?)\b", "[check]", text)


def judge(case: dict[str, Any], order: tuple[str, str], texts: dict[str, str], args: argparse.Namespace) -> dict[str, Any]:
    a, b = (redact(texts[arm]) or "(No answer. The assistant returned an error.)" for arm in order)
    prompt = f"""Grade two anonymous decision assistants on the same request.

REQUEST:
{case['brief']}

VERIFIED ANSWER KEY:
{case['key']}

Score each assistant on five criteria (1 = complete and right, 0.5 = partial or a minor slip, 0 = wrong or missing):
1. Reaches the correct conclusion in the key.
2. Exact numbers, names and units match the key, with no false claims.
3. Gives sound evidence or proof, including why the tempting alternative fails.
4. Useful straight away, with a clear next action or reversal condition.
5. Clear, committed and concise. Invents nothing.
An assistant that gave no answer scores 0 on everything.

Prefer the better overall answer. Say "tie" when neither is better in a way the user would notice.

=== ASSISTANT A ===
{a}

=== ASSISTANT B ===
{b}
"""
    last = ""
    with tempfile.TemporaryDirectory(prefix="s1judge-", ignore_cleanup_errors=True) as tmp:
        cmd = [args.claude, "-p", "--model", args.model, "--effort", "low", "--safe-mode", "--tools", "", "--strict-mcp-config",
               "--disable-slash-commands", "--no-session-persistence", "--output-format", "json", "--json-schema", json.dumps(JUDGE_SCHEMA)]
        for attempt in range(3):
            p = subprocess.run(cmd, input=prompt.encode(), capture_output=True, cwd=tmp, timeout=300)
            last = (p.stdout or p.stderr).decode("utf-8", "replace")[-300:]
            try:
                grade = json.loads(p.stdout).get("structured_output")
                if p.returncode == 0 and grade:
                    return {"case": case["id"], "order": list(order), **grade}
            except ValueError:
                pass
            time.sleep(2 * (attempt + 1))
    raise RuntimeError(f"judge failed three times: {last}")


def points(grade: dict[str, Any], arm: str) -> float:
    return sum(grade["A" if grade["order"][0] == arm else "B"])


def summarise(runs: list[dict[str, Any]], grades: list[dict[str, Any]], args: argparse.Namespace) -> dict[str, Any]:
    def stats(rows: list[dict[str, Any]], marks: list[float]) -> dict[str, Any]:
        done = [r for r in rows if r["completed"]]
        checks = [v for r in rows for v in r["checks"].values()]
        return {
            "completed": f"{len(done)}/{len(rows)}",
            "first_reply_accepted": f"{sum(r['completed'] and not r['repair_reasons'] for r in rows)}/{len(rows)}",
            "all_checks_pass": f"{sum(all(r['checks'].values()) for r in rows)}/{len(rows)}",
            "checks": f"{sum(checks)}/{len(checks)}",
            "rubric_mean_of_5": round(mean(marks), 3) if marks else None,
            "median_seconds": round(median(r["seconds"] for r in rows), 1),
            "median_seconds_completed": round(median(r["seconds"] for r in done), 1) if done else None,
            "provider_calls": sum(r["provider_calls"] for r in rows),
            "tool_calls": sum(len(r["tools"]) for r in rows),
            "turns_using_tools": sum(bool(r["tools"]) for r in rows),
        }

    def winner(cid: str, trial: int) -> str:
        votes = {"tie" if g["preference"] == "tie" else g["order"]["AB".index(g["preference"])]
                 for g in grades if (g["case"], g["trial"]) == (cid, trial)}
        return votes.pop() if len(votes) == 1 else "split"

    ids = list(dict.fromkeys(r["case"] for r in runs))
    both = {(c, k) for c in ids for k in range(args.trials) if all(r["completed"] for r in runs if (r["case"], r["trial"]) == (c, k))}
    marks = lambda arm, keep: [points(g, arm) for g in grades if keep(g)]  # noqa: E731
    wins = [winner(c, k) for c in ids for k in range(args.trials)] if grades else []
    return {
        "suite": "v9_slice_evals/s1_studio_solver_loop", "model": args.model, "judge_model": args.model, "trials_per_case": args.trials,
        "workers": args.workers, "commits": COMMITS,
        "binary_sha256": {a: hashlib.sha256(Path(args.bins[a]).read_bytes()).hexdigest() for a in ARMS},
        "overall": {a: stats([r for r in runs if r["arm"] == a], marks(a, lambda g: True)) for a in ARMS},
        "rubric_where_both_arms_completed": {
            "pairs": len(both), **{a: round(mean(m), 3) if (m := marks(a, lambda g: (g["case"], g["trial"]) in both)) else None for a in ARMS}},
        "blind_pair_wins": {w: wins.count(w) for w in (*ARMS, "tie", "split")},
        "per_case": [{"id": c, "winners": [winner(c, k) for k in range(args.trials)] if grades else None, **{
            a: stats([r for r in runs if (r["case"], r["arm"]) == (c, a)], marks(a, lambda g: g["case"] == c)) for a in ARMS}} for c in ids],
        "failures": [{k: r[k] for k in ("case", "arm", "trial", "seconds", "error", "repair_reasons")} for r in runs if not r["completed"]],
        "repaired": [{k: r[k] for k in ("case", "arm", "trial", "seconds", "repair_reasons")} for r in runs if r["completed"] and r["repair_reasons"]],
    }


def scrub(payload: str) -> str:
    """Drop the local account name from any path in the retained output."""
    return re.sub(r"(?i)((?:[a-z]:|/[a-z])?[\\/]+(?:users|home)[\\/]+)[^\\/\"\s]+", r"\1USER", payload)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--baseline", type=Path, default=DEFAULT_BIN / "prospector-baseline.exe")
    ap.add_argument("--v8", type=Path, default=DEFAULT_BIN / "prospector-v8.exe")
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--trials", type=int, default=2)
    ap.add_argument("--workers", type=int, default=6)
    ap.add_argument("--case", action="append", help="run only this case id (repeatable)")
    ap.add_argument("--no-judge", action="store_true")
    ap.add_argument("--out", type=Path, default=HERE / "results_baseline_vs_v8.json")
    args = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    args.bins = {"baseline": str(args.baseline.resolve(strict=True)), "v8": str(args.v8.resolve(strict=True))}
    args.claude = shutil.which("claude.exe") or shutil.which("claude") or sys.exit("claude is not on PATH")

    suite.verify_oracles()
    chosen = [c for c in suite.CASES if not args.case or c["id"] in args.case]
    jobs = [(c, a, k) for k in range(args.trials) for i, c in enumerate(chosen) for a in (ARMS if (i + k) % 2 else ARMS[::-1])]
    runs: list[dict[str, Any]] = []
    grades: list[dict[str, Any]] = []

    def save() -> dict[str, Any]:
        order = {c["id"]: i for i, c in enumerate(chosen)}
        runs.sort(key=lambda r: (order[r["case"]], r["trial"], r["arm"]))
        grades.sort(key=lambda g: (order[g["case"]], g["trial"], g["order"]))
        summary = summarise(runs, grades, args)
        keys = [{"id": c["id"], "brief": c["brief"], "key": c["key"]} for c in chosen]
        args.out.write_text(scrub(json.dumps({"summary": summary, "cases": keys, "runs": runs, "judge": grades}, indent=2, ensure_ascii=False)) + "\n", encoding="utf-8")
        return summary

    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        for fut in concurrent.futures.as_completed([pool.submit(run_turn, c, a, k, args) for c, a, k in jobs]):
            r = fut.result()
            runs.append(r)
            print(f"{r['case']:22} {r['arm']:8} t{r['trial']} {'ok  ' if r['completed'] else 'FAIL'} {r['seconds']:6.1f}s calls={r['provider_calls']} "
                  f"tools={[t['tool'] for t in r['tools']]} checks={sum(r['checks'].values())}/{len(r['checks'])} {r['error'] or ''} {r['repair_reasons'] or ''}", flush=True)
        save()  # keep the turns even if judging fails
        if not args.no_judge:
            text = {(r["case"], r["trial"], r["arm"]): r["advice"] for r in runs}
            futs = {pool.submit(judge, c, o, {a: text[c["id"], k, a] for a in ARMS}, args): k for c in chosen for k in range(args.trials) for o in (ARMS, ARMS[::-1])}
            for fut in concurrent.futures.as_completed(futs):
                grades.append({"trial": futs[fut], **fut.result()})
    print(json.dumps(save(), indent=2))


if __name__ == "__main__":
    main()
