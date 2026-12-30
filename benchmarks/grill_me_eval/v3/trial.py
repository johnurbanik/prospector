"""Offline operator console. Never invokes an assistant, binary or network service."""

import argparse
import hashlib
import json
import math
import random
import re
import secrets
import sys
from collections import Counter
from pathlib import Path
from statistics import median

from oracles import HERE, PIPELINE

ARMS = ("grilling", "prospector-baseline", "policy-only", "v3", "grilling-plus-tool")
SKILL = "558baad362af1352fb24c7998d758ba15ed8d581"
SKILL_SHA = "f0596f6b01bf15857a2f237f1243cb70e38663d6bf44f13955c83fb0263ca5bb"
BASE = "1a9558edcdef8aac9deb9f4f06c6a8ed2385085e"
TIMES = ("wall_s", "model_s", "read_s", "reply_s")
STATUS = ("complete", "declined", "missing", "timeout", "incomplete")


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("x", encoding="utf8", newline="\n") as f:
        json.dump(data, f, indent=2, ensure_ascii=False)
        f.write("\n")


OPENINGS = read(HERE / "openings.json")
OWNER = read(HERE / "owner.json")
RUBRICS = read(HERE / "rubrics.json")


def pipeline_brief(ram):
    return (
        "Choose one part per stage for a portable planetarium. The four entries per part "
        "are detail, RAM in KiB, latency in us and power in mW. Costs are additive and "
        f"exact. The last three totals may not exceed {ram} KiB, 200 us and 240 mW. "
        "Which single ceiling changes would suffice? Show the smallest change on each "
        "possible axis, one passing build with all totals and the preceding failing step. "
        "Keep all other limits and exclusions fixed.\n" +
        json.dumps({k: PIPELINE[k] for k in ("stages", "excluded")})
    )


for ram in (220, 223):
    OPENINGS[f"pipeline-{ram}"] = pipeline_brief(ram)

PUBLIC = {k: dict(opening=brief, owner=OWNER.get(k), rubric=RUBRICS[k])
          for k, brief in OPENINGS.items()}


def holdout_cases(folder, path, expected=None):
    """Read one private file, verify the exact loaded bytes and never copy them."""
    if any(p.resolve().is_relative_to(HERE.parents[2]) for p in (folder, path)):
        raise ValueError("keep the holdout file and trial folder outside the repository")
    raw = path.read_bytes()
    sha = hashlib.sha256(raw).hexdigest()
    if expected is not None and sha != expected:
        raise ValueError("holdout changed after scheduling")

    def unique(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise ValueError("duplicate holdout key")
        return obj

    def text(value):
        return isinstance(value, str) and bool(value.strip())

    def texts(items):
        return isinstance(items, list) and items and all(map(text, items))

    data = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique)
    if (not isinstance(data, dict) or set(data) != {"version", "cases"}
            or type(data["version"]) is not int or data["version"] != 1
            or not isinstance(data["cases"], dict) or not data["cases"]):
        raise ValueError("expected holdout version 1 with a nonempty cases object")
    for index, (key, item) in enumerate(data["cases"].items(), start=1):
        if not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,47}", key):
            raise ValueError(f"invalid ID for holdout case {index}")
        if (not isinstance(item, dict) or set(item) - {"opening", "rubric", "owner"}
                or not text(item.get("opening"))):
            raise ValueError(f"invalid opening or extra field in holdout case {index}")
        fields = {"critical"}
        if "owner" in item:
            cards = item["owner"]
            updates = {"correction", "preview", "reversal"}
            if (not isinstance(cards, dict) or set(cards) != updates | {"replies"}
                    or not texts(cards["replies"]) or len(cards["replies"]) != 4
                    or not all(text(cards[k]) for k in updates)):
                raise ValueError(f"invalid interview disclosures in holdout case {index}")
            fields.update(("recovery", "preview", "continuation", "reversal"))
        rubric = item.get("rubric")
        if (not isinstance(rubric, dict) or set(rubric) != fields | {"checks"}
                or not texts(rubric["checks"]) or not all(text(rubric[k]) for k in fields)):
            raise ValueError(f"invalid private rubric in holdout case {index}")
    return data["cases"], sha


def catalog(folder, schedule):
    if "holdout" not in schedule:
        return PUBLIC
    pin = schedule["holdout"]
    return holdout_cases(folder, Path(pin["path"]), pin["sha256"])[0]


def stages(case, cases=PUBLIC):
    """Fixed disclosures. The operator releases only the current message."""
    turns = [("opening", cases[case]["opening"], 160)]
    cards = cases[case].get("owner")
    if cards:
        for n, reply in enumerate(cards["replies"], start=1):
            turns.append(("memo", reply, 550) if n == 4 else (f"reply{n}", reply, 160))
        turns.extend([("correction", cards["correction"], 220), ("preview", cards["preview"], 100)])
        if "reversal" in cards:
            turns.append(("reversal", cards["reversal"], 220))
    return [{"stage": stage, "message": f"{text}\n\nUse at most {limit} words.", "limit": limit}
            for stage, text, limit in turns]


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def protocol():
    return {name: digest(HERE / name) for name in
            ("openings.json", "owner.json", "policy.txt", "pipeline.toml", "rubrics.json", "trial.py")}


def plan(folder, *, cases=None, repeats, seed, budget, model, effort,
         grilling=None, baseline=None, v3=None, holdout=None):
    available = PUBLIC
    if holdout is not None:
        holdout = holdout.resolve()
        available, sha = holdout_cases(folder, holdout)
    if cases is None:
        cases = list(available)
    if repeats < 1 or budget <= 0 or not cases or len(set(cases)) != len(cases):
        raise ValueError("choose distinct cases and positive repeats and time budget")
    if not set(cases) <= available.keys() or not model.strip() or not effort.strip():
        raise ValueError("unknown case or missing provider/model and effort")
    pins = {}
    if any((grilling, baseline, v3)):
        if not all((grilling, baseline, v3)) or digest(grilling) != SKILL_SHA:
            raise ValueError("provide both binaries and the exact pinned grilling SKILL.md")
        pins = {"grilling": SKILL_SHA, "baseline": digest(baseline), "v3": digest(v3)}
    rng = random.Random(seed)
    runs = {}
    for repeat in range(1, repeats + 1):
        block = [(case, arm) for case in cases for arm in ARMS]
        rng.shuffle(block)
        for case, arm in block:
            # Blind labels are independent of position, arm, case and the schedule seed.
            runs[f"r{len(runs)+1:04d}"] = dict(case=case, arm=arm, repeat=repeat,
                                              review=secrets.token_hex(8), reader=secrets.token_hex(8))
    schedule = dict(seed=seed, repeats=repeats, wall_budget_s=budget, model=model, effort=effort,
                    baseline_commit=BASE, grilling_commit=SKILL, artifacts=pins, protocol=protocol(),
                    mode="operator" if pins else "rehearsal", runs=runs)
    if holdout is not None:
        schedule["holdout"] = dict(path=str(holdout), sha256=sha)
    folder.mkdir(parents=True, exist_ok=False)
    save(folder / "schedule.json", schedule)
    return schedule


def history(folder, run):
    return [read(p) for p in sorted((folder / "responses" / run).glob("*.json"))]


def status(turns, case, cases=PUBLIC):
    if not turns:
        return "missing"
    last = turns[-1]["status"]
    if last != "ok":
        return last
    return "complete" if len(turns) == len(stages(case, cases)) else "incomplete"


def current(folder, schedule, run):
    cases = catalog(folder, schedule)
    case = schedule["runs"][run]["case"]
    turns = history(folder, run)
    if turns and status(turns, case, cases) != "incomplete":
        raise ValueError("run closed")
    return stages(case, cases)[len(turns)]


def record(folder, schedule, run, response):
    stage = current(folder, schedule, run)
    turns = history(folder, run)
    if response.get("status") in ("declined", "missing", "timeout"):
        entry = {"status": response["status"]}
    else:
        if set(response) != {"text", *TIMES} or not isinstance(response["text"], str) or not response["text"].strip():
            raise ValueError("supply visible text and all four measured durations only")
        if any(type(response[k]) not in (int, float) or not math.isfinite(response[k]) or response[k] < 0
               for k in TIMES):
            raise ValueError("durations must be finite, nonnegative seconds")
        if response["wall_s"] <= 0 or sum(response[k] for k in TIMES[1:]) > response["wall_s"] + 0.001:
            raise ValueError("wall time must cover the separate model, read and reply intervals")
        elapsed = sum(t["wall_s"] for t in turns) + response["wall_s"]
        state = "ok" if elapsed <= schedule["wall_budget_s"] else "timeout"
        entry = dict(response, status=state, over_limit=len(response["text"].split()) > stage["limit"])
    save(folder / "responses" / run / f"{len(turns):02d}.json", entry)
    return entry["status"]


def masked(text):
    return re.sub(r"(?i)\b(?:prospect_\w+|prospector|grilling|grill-me)\b", "[system]", text)


def grade_form(case, has_reader, cases=PUBLIC):
    data = cases[case]
    grade = dict(checks=[None] * len(data["rubric"]["checks"]), critical=None, unsupported=None,
                 wrong_commitment=None, useful_alternative=None, can_act=None,
                 unnecessary_request=None, unresolved_count=None, first_useful_turn=None)
    if data.get("owner"):
        grade.update(recovery=None, preview_preserved=None, reply_changed_plan=None)
        if "reversal" in data["owner"]:
            grade["reversal"] = None
        if has_reader:
            grade["handoff_success"] = None
    return grade


def packets(folder, schedule, *, readers):
    """Prepare disjoint packets. A fresh reader sees only the memo and the correction."""
    cases = catalog(folder, schedule)
    kind = "reader" if readers else "review"
    count = 0
    for run, spec in sorted(schedule["runs"].items(), key=lambda item: item[1][kind]):
        case = spec["case"]
        turns = history(folder, run)
        if status(turns, case, cases) != "complete":
            continue
        path = folder / kind / (spec[kind] + ".json")
        if path.exists():
            continue
        cards = cases[case].get("owner")
        if readers:
            if not cards:
                continue
            packet = dict(memo=masked(turns[4]["text"]), change=cards["correction"],
                          task="Recompute from this memo alone. Flag missing evidence, give the next test "
                               "and use at most 220 words.", continuation="")
        else:
            messages = [dict(stage=p["stage"], prompt=p["message"], answer=masked(t["text"]))
                        for p, t in zip(stages(case, cases), turns, strict=True)]
            packet = dict(messages=messages, rubric=cases[case]["rubric"])
            if cards:
                reader = folder / "reader" / (spec["reader"] + ".json")
                if not reader.exists():
                    raise ValueError("prepare reader packets before blind grading")
                packet["continuation"] = masked(read(reader)["continuation"].strip())
            packet["grade"] = grade_form(case, bool(packet.get("continuation")), cases)
        save(path, packet)
        count += 1
    return count


def verify_grade(case, turns, packet, cases=PUBLIC):
    rubric = cases[case]["rubric"]
    if packet.get("rubric") != rubric:
        raise ValueError("review rubric changed after scheduling")
    grade = packet["grade"]
    if grade.keys() != grade_form(case, bool(packet.get("continuation")), cases).keys():
        raise ValueError("missing or extra grade fields")
    if not grade or any(v is None for v in grade.values()) or None in grade["checks"]:
        return None
    checks = grade["checks"]
    if len(checks) != len(rubric["checks"]) or any(type(b) is not bool for b in checks):
        raise ValueError("grade each rubric check true or false")
    mark = grade["first_useful_turn"]
    count = grade["unresolved_count"]
    if type(mark) is not int or not 0 <= mark <= len(turns) or type(count) is not int or count < 0:
        raise ValueError("invalid first useful turn or unresolved count")
    flags = {k: v for k, v in grade.items() if k not in ("checks", "first_useful_turn", "unresolved_count")}
    if any(type(v) is not bool for v in flags.values()):
        raise ValueError("grade flags must be true or false")
    passed = all(checks) and not any(grade[k] for k in ("critical", "wrong_commitment", "unsupported"))
    if "reversal" in rubric:
        # A full private interview pass needs evidence for every registered check.
        passed = passed and all(grade.get(k) for k in (
            "recovery", "preview_preserved", "reversal", "handoff_success"))
    return dict(flags, unresolved_count=count, complete_rubric=passed)


def report(folder, schedule):
    cases = catalog(folder, schedule)
    result = {}
    for arm in ARMS:
        for interview in (False, True):
            runs = [(run, s) for run, s in schedule["runs"].items()
                    if s["arm"] == arm and bool(cases[s["case"]].get("owner")) == interview]
            if not runs:
                continue
            states, marks = Counter(), Counter()
            times = {k: [] for k in (*TIMES, "owner_s", "first_useful_s")}
            for run, spec in runs:
                case = spec["case"]
                turns = history(folder, run)
                state = status(turns, case, cases)
                states[state] += 1
                if state != "complete":
                    continue
                states["over_limit"] += any(t["over_limit"] for t in turns)
                for k in TIMES:
                    times[k].append(sum(t[k] for t in turns))
                times["owner_s"].append(times["read_s"][-1] + times["reply_s"][-1])
                path = folder / "review" / (spec["review"] + ".json")
                packet = read(path) if path.exists() else None
                if interview and (not packet or not packet.get("continuation")):
                    states["missing_reader"] += 1
                graded = verify_grade(case, turns, packet, cases) if packet else None
                if graded is None:
                    continue
                states["graded"] += 1
                if "handoff_success" in graded:
                    states["graded_handoff"] += 1
                # Counter copies the first mapping verbatim. Keep one-run
                # counts numeric even when every field is a boolean flag.
                marks.update({key: int(value) for key, value in graded.items()})
                mark = packet["grade"]["first_useful_turn"]
                if mark:
                    times["first_useful_s"].append(sum(t["wall_s"] for t in turns[:mark]))
                else:
                    states["no_useful_action"] += 1
            key = arm + ("/interviews" if interview else "/openings")
            result[key] = dict(planned=len(runs), outcomes={k: states[k] for k in STATUS},
                               over_limit=states["over_limit"], graded=states["graded"],
                               no_useful_action=states["no_useful_action"], marks=dict(marks),
                               median={k: median(v) if v else None for k, v in times.items()})
            if interview:
                result[key]["missing_reader"] = states["missing_reader"]
                result[key]["graded_handoff"] = states["graded_handoff"]
    return {"mode": schedule["mode"], "arms": result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    setup = sub.add_parser("plan")
    setup.add_argument("--case", action="append", help="Select one case ID. Repeat to select more.")
    setup.add_argument("--holdout", type=Path, help="Private JSON case file outside this repository")
    setup.add_argument("--repeats", type=int, default=2)
    setup.add_argument("--seed", type=int, default=secrets.randbits(64))
    setup.add_argument("--budget", type=int, default=900)
    setup.add_argument("--model", default="openai-codex/gpt-6.2-sol")
    setup.add_argument("--effort", default="medium")
    for option in ("grilling", "baseline", "v3"):
        setup.add_argument("--" + option, type=Path)
    setup.add_argument("folder", type=Path)
    for action in ("next", "record", "readers", "blind", "report"):
        cmd = sub.add_parser(action)
        cmd.add_argument("folder", type=Path)
        if action in ("next", "record"):
            cmd.add_argument("run")
    args = parser.parse_args()
    folder = args.folder
    if args.action == "plan":
        schedule = plan(folder, cases=args.case, holdout=args.holdout, repeats=args.repeats, seed=args.seed,
                        budget=args.budget, model=args.model, effort=args.effort, grilling=args.grilling,
                        baseline=args.baseline, v3=args.v3)
        return {"mode": schedule["mode"], "runs": len(schedule["runs"])}
    schedule = read(folder / "schedule.json")
    if schedule["protocol"] != protocol():
        raise ValueError("protocol changed after scheduling")
    if args.action == "next":
        return current(folder, schedule, args.run)
    if args.action == "record":
        return record(folder, schedule, args.run, json.loads(sys.stdin.buffer.read().decode("utf-8-sig")))
    if args.action == "report":
        return report(folder, schedule)
    return {"created": packets(folder, schedule, readers=args.action == "readers")}


if __name__ == "__main__":
    try:
        print(json.dumps(main(), indent=2, ensure_ascii=False))
    except (OSError, KeyError, ValueError) as exc:
        sys.exit(str(exc))
