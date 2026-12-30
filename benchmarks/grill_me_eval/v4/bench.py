"""Five-arm comparison using the v3 operator protocol and blinded rubrics."""

import argparse
import importlib.util
import json
import random
import secrets
import sys
from collections import Counter
from pathlib import Path

from cases import CASES

HERE = Path(__file__).resolve().parent
BASE = "c1f3bd82fc7a139e5ec4df4057d3dc539fe4615c"
ARMS = ("grilling", "v3", "policy-only", "v4", "grilling-plus-tool")

# Isolate the module globals so the original v3 trial remains reproducible.
spec = importlib.util.spec_from_file_location("operator_v3", HERE.parent / "v3" / "trial.py")
op = importlib.util.module_from_spec(spec)
sys.path.insert(0, str(HERE.parent / "v3"))
try:
    spec.loader.exec_module(op)
finally:
    sys.path.pop(0)
op.ARMS = ARMS
op.PUBLIC = CASES


def protocol():
    return {**op.protocol(), **{"v4/" + p: op.digest(HERE / p)
                                for p in ("bench.py", "cases.py", "policy.txt")}}


def plan(folder, *, repeats, seed, budget, model, effort, cases=None, holdout=None,
         grilling=None, v3=None, v4=None, human=False):
    pool = CASES
    schedule = dict(seed=seed, repeats=repeats, wall_budget_s=budget, model=model, effort=effort,
                    baseline_commit=BASE, grilling_commit=op.SKILL, protocol=protocol(),
                    mode="rehearsal", runs={})
    if holdout:
        path = holdout.resolve()
        pool, digest = op.holdout_cases(folder, path)
        schedule["holdout"] = dict(path=str(path), sha256=digest)
        public = {s.strip().casefold() for s in [*op.OPENINGS.values(),
                                               *(c["opening"] for c in CASES.values())]}
        if any(c["opening"].strip().casefold() in public for c in pool.values()):
            raise ValueError("public case reused as a holdout")
    if any((grilling, v3, v4)):
        if not all((grilling, v3, v4)) or op.digest(grilling) != op.SKILL_SHA:
            raise ValueError("provide both binaries and the pinned grilling skill")
        schedule["artifacts"] = dict(grilling=op.SKILL_SHA, v3=op.digest(v3), v4=op.digest(v4))
        if schedule["artifacts"]["v3"] == schedule["artifacts"]["v4"]:
            raise ValueError("the two builds must be distinct")
        if holdout:
            schedule["mode"] = "human" if human else "automated"
    if human and schedule["mode"] != "human":
        raise ValueError("real-owner comparisons require private cases and pinned artifacts")
    if cases is None:
        cases = list(pool)
    if not cases or len(set(cases)) != len(cases) or not set(cases) <= pool.keys():
        raise ValueError("choose distinct known case IDs")
    if len({pool[c]["opening"].strip().casefold() for c in cases}) != len(cases):
        raise ValueError("use distinct opening briefs")
    if budget <= 0 or repeats < 1 or not model.strip() or not effort.strip():
        raise ValueError("supply model, effort and positive repeats and budget")
    rng = random.Random(seed)
    for repeat in range(1, repeats + 1):
        block = [(case, arm) for case in cases for arm in ARMS]
        rng.shuffle(block)
        for case, arm in block:
            run = f"r{len(schedule['runs']) + 1:04d}"
            schedule["runs"][run] = dict(case=case, arm=arm, repeat=repeat,
                                          reader=secrets.token_hex(8), review=secrets.token_hex(8))
    folder.mkdir(parents=True, exist_ok=False)
    op.save(folder / "schedule.json", schedule)
    return schedule


def report(folder, schedule):
    pool = op.catalog(folder, schedule)
    runs = schedule["runs"]
    ids = {s["case"] for s in runs.values()}
    observed = Counter((s["case"], s["arm"], s["repeat"]) for s in runs.values())
    expected = Counter((c, a, r) for c in ids for a in ARMS for r in range(1, schedule["repeats"]+1))
    if observed != expected:
        raise ValueError("incomplete comparison block")
    result = op.report(folder, schedule)
    arms = result["arms"]
    interviews = arms.get("v4/interviews", {})

    def med(arm, metric="wall_s"):
        return arms.get(arm + "/interviews", {}).get("median", {}).get(metric)

    def within(arm, factor, metric="wall_s"):
        current, other = med("v4", metric), med(arm, metric)
        return bool(current and other and current <= factor * other + 1e-9)

    groups = Counter((c.split("-")[0], bool(pool[c].get("owner"))) for c in ids)
    ready = all(s["graded"] == s["planned"] and s.get("missing_reader", 0) == 0
                for s in arms.values())
    full = [s for k, s in arms.items() if k.startswith("v4/")]
    marks = sum((Counter(s["marks"]) for s in full), Counter())
    n = sum(s["planned"] for s in full)
    owner = schedule["mode"] == "human"
    checks = dict(
        private_trials=schedule["mode"] in ("human", "automated"),
        repeated=schedule["repeats"] >= 2,
        balanced=all(groups[d, kind] >= 6 for d in ("tech", "general") for kind in (False, True)),
        graded=ready,
        within_word_limits=ready and not any(s["over_limit"] for s in full),
        rubric_90=bool(n and marks["complete_rubric"] >= .9 * n),
        no_critical_errors=ready and not any(marks[k] for k in ("critical", "wrong_commitment", "unsupported")),
        revisions=bool(interviews) and all(marks[k] == interviews["planned"] for k in
                                           ("recovery", "preview_preserved", "reversal", "handoff_success")),
        faster_than_v3=within("v3", .7), near_grilling=within("grilling", 1.1))
    if owner:
        checks["owner_effort"] = all(within(arm, 1, "owner_s") for arm in ("v3", "grilling"))
    return dict(result, complete_rubrics=marks["complete_rubric"], planned=n,
                checks=checks, cohort_pass=all(checks.values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    setup = sub.add_parser("plan")
    setup.add_argument("folder", type=Path)
    setup.add_argument("--case", dest="cases", action="append")
    setup.add_argument("--seed", type=int, default=secrets.randbits(64))
    setup.add_argument("--repeats", type=int, default=2)
    setup.add_argument("--budget", type=int, default=900)
    setup.add_argument("--model", required=True)
    setup.add_argument("--effort", default="medium")
    setup.add_argument("--human", action="store_true")
    for name in ("holdout", "grilling", "v3", "v4"):
        setup.add_argument("--" + name, type=Path)
    for name in ("next", "record", "readers", "blind", "report"):
        cmd = sub.add_parser(name)
        cmd.add_argument("folder", type=Path)
        if name in ("next", "record"):
            cmd.add_argument("run")
    args = vars(parser.parse_args())
    action = args.pop("action")
    folder = args.pop("folder")
    if action == "plan":
        schedule = plan(folder, **args)
        return dict(mode=schedule["mode"], runs=len(schedule["runs"]))
    schedule = op.read(folder / "schedule.json")
    if schedule["protocol"] != protocol():
        raise ValueError("protocol changed after scheduling")
    if action == "report":
        return report(folder, schedule)
    if action in ("readers", "blind"):
        return dict(created=op.packets(folder, schedule, readers=action == "readers"))
    run = args["run"]
    if action == "next":
        return op.current(folder, schedule, run)
    response = json.loads(sys.stdin.buffer.read().decode("utf-8-sig"))
    if not isinstance(response, dict):
        raise ValueError("expected a response object")
    return op.record(folder, schedule, run, response)


if __name__ == "__main__":
    try:
        print(json.dumps(main(), indent=2, ensure_ascii=False))
    except (OSError, KeyError, ValueError) as exc:
        sys.exit(str(exc))
