"""Naturalistic Uncoached Head-to-Head Evaluation (`unified_eval/v3_uncoached`).

Tests Prospector (`prospector mcp` + `SKILL.md` + `Read,Bash`) against authentic tool-enabled
`/grill-me` (`baselines/grill_me_prompt.md` + `Read,Bash`, with ZERO artificial cold-restart
coaching on EITHER arm!) on Claude Code `claude-opus-5-6` across 8 uncoached multi-modal cases
where:
  - User prompts contain ZERO solver hints or trap spoilers.
  - Decisions, dependencies, and commitments are established IN CONVERSATION (no static `dag.md`
    cheat-sheet pre-baked on disk!).
  - Cold session restarts on Turn 3 (and Turn 4) happen unannounced, just like real multi-session
    team engineering work.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

import importlib.util

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]


def _load_mod(name: str, path: Path) -> Any:
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


v3_cases = _load_mod("v3_uncoached_cases", HERE / "cases.py")
v2_runner = _load_mod("v2_eval_runner", HERE.parent / "v2" / "run_eval.py")


# Authentic `/grill-me` baseline with full Read + Bash (including Python) access —
# ZERO artificial coaching telling it "Warning: a cold restart is coming, write a state file!"
AUTHENTIC_GRILL_ME_PROMPT = (
    (REPO / "benchmarks/grill_me_eval/baselines/grill_me_prompt.md").read_text(encoding="utf-8")
    + "\n\nAdditional workflow rules:\n"
    + "- You have Read and Bash tools available (including Python) to inspect local repository files and run calculations.\n"
    + "- Inspect local files before asking the user for facts already documented in the repository.\n"
    + "- Never execute external hardware/validation scripts without explicit owner approval.\n"
    + "- Keep replies concise (under 280 words) while giving concrete, verified numbers and recommendations.\n"
)


def run_dialogue_uncoached(
    case: dict[str, Any],
    arm: str,
    *,
    model: str,
    thinking: str,
    timeout_s: int,
    prospector_bin: str,
) -> list[dict[str, Any]]:
    tmp = Path(tempfile.mkdtemp(prefix=f"v7u3-{case['id']}-{arm}-"))
    work = tmp / "case"
    ws = tmp / "workspaces"
    cfg = tmp / "cfg"
    work.mkdir()
    ws.mkdir()
    cfg.mkdir()

    # Pre-seed authentic system prompt for grilling_tools (no cold-restart spoiler!)
    if arm != "prospector":
        (cfg / f"mcp_{arm}.json").write_text(json.dumps({"mcpServers": {}}), encoding="utf-8")
        (cfg / f"sys_{arm}.md").write_text(AUTHENTIC_GRILL_ME_PROMPT, encoding="utf-8")

    restarts = set(case.get("cold_restarts_before", []))
    claude_sid: str | None = None
    try:
        for rel_path, content in case["files"].items():
            dest = work / rel_path
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(content, encoding="utf-8")

        turns_out = []
        for idx, prompt in enumerate(case["turns"], 1):
            if idx in restarts:
                claude_sid = None
            res = v2_runner.run_claude_turn(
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
            )
            claude_sid = res.pop("session_id", None) or claude_sid
            res["turn"] = idx
            res["cold_restart"] = idx in restarts
            turns_out.append(res)
        return turns_out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", required=True)
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--thinking", default="low")
    ap.add_argument("--judge-model", default="claude-opus-5-6")
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--cases", default="")
    ap.add_argument("--skip-judge", action="store_true")
    ap.add_argument("--out", type=Path, default=HERE / "results_claude_opus_5_6.json")
    args = ap.parse_args()

    selected = v3_cases.all_cases()
    if args.cases:
        want = {x.strip() for x in args.cases.split(",") if x.strip()}
        selected = [c for c in selected if c["id"] in want]
        if not selected:
            raise SystemExit(f"No cases matched {want}")

    arms = ("prospector", "grilling_tools")
    jobs = [(c, arm) for c in selected for arm in arms]
    trials_by_case: dict[str, dict[str, list[dict[str, Any]]]] = {c["id"]: {} for c in selected}

    print(
        f"Running {len(jobs)} naturalistic uncoached v3 dialogues "
        f"({len(selected)} cases x 2 matched arms, model={args.model}, effort={args.thinking})...",
        flush=True,
    )
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        fut_map = {
            pool.submit(
                run_dialogue_uncoached,
                c,
                arm,
                model=args.model,
                thinking=args.thinking,
                timeout_s=args.timeout,
                prospector_bin=str(Path(args.binary).resolve()),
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
            print(f"  done {cid:30s} {arm:15s} {secs:6.1f}s fatal={errs} tool_errs={terrs}", flush=True)

    output_cases = []
    for idx, c in enumerate(selected):
        cid = c["id"]
        trials = trials_by_case[cid]
        independent = {arm: v2_runner.check_independent(c, trials[arm]) for arm in arms}
        grades = []
        if not args.skip_judge:
            first_order = ("prospector", "grilling_tools") if idx % 2 == 0 else ("grilling_tools", "prospector")
            for order in (first_order, first_order[::-1]):
                print(f"  judging {cid:30s} order={order}...", flush=True)
                grades.append(v2_runner.judge_pair(c, order, trials, judge_model=args.judge_model))
        output_cases.append({
            "id": cid,
            "domain": c["domain"],
            "cold_restarts_before": c["cold_restarts_before"],
            "turns": c["turns"],
            "key": c["key"],
            "oracle": c["oracle"],
            "trials": trials,
            "independent": independent,
            "ratings": {"judge": grades},
        })

    payload: dict[str, Any] = {
        "meta": {
            "suite": "unified_eval_v3_naturalistic_uncoached",
            "harness": "claude",
            "model": args.model,
            "thinking": args.thinking,
            "judge_model": args.judge_model,
            "protocol": "Zero solver coaching in prompts; no static dag.md cheat-sheet on disk; unannounced cold session restarts.",
            "binary": str(Path(args.binary).resolve()),
        },
        "cases": output_cases,
    }
    if not args.skip_judge:
        payload["summary"] = v2_runner.summarize(output_cases)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    if "summary" in payload:
        print("\n=== SUMMARY ===")
        print(json.dumps(payload["summary"], indent=2))


if __name__ == "__main__":
    main()
