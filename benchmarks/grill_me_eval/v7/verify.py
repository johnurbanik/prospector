"""Regenerate both challenge sets, validate published inputs and rescore locally."""
import argparse
import json
from pathlib import Path
import sys

import diverse
import frontier

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "v6"))
from score import score


# Post-hoc manual transcription of the leading current-cap design in each
# dialogue, in A-H order. The clock update named different winners in its
# headline and table. Leave it ambiguous instead of choosing either reading.
LEADS = {
    "clock":   ("20202311", None),
    "array":   ("30323313", "31322133"),
    "sort":    ("31330121", "32210101"),
    "beam":    ("22333323", "33313020"),
    "habitat": ("02300130", "10003112"),
    "track":   ("23332330", "10102111"),
    "run":     ("11213212", "11010012"),
    "mix":     ("12332031", "10121032"),
}


def check_traces(cases):
    seen = matched = 0
    ids_correct = {"grilling": 0, "prospector": 0}
    for i, c in enumerate(cases):
        references = frontier.build(i, replay=True)
        for turn, ref in enumerate(references):
            wanted = "".join(name[1:] for name in ref["best"][1])
            ids_correct["grilling"] += LEADS[c["id"]][turn] == wanted
            # The first full A-H design in these Prospector responses is the lead.
            import re
            sequence = r"[+, /-]*".join(f"{letter}([0-3])" for letter in "ABCDEFGH")
            first = re.search(sequence, c["trials"]["prospector"][turn]["text"])
            assert first, c["id"]
            ids_correct["prospector"] += "".join(first.groups()) == wanted
        for turn, report in c["checks"].get("prospector", []):
            seen += 1
            ref = references[int(turn)]
            winner = report.get("outcome", {}).get("best")
            if not winner or not same(winner, ref["best"]):
                continue
            others = [r["outcome"].get("best") for r in report["rivals"] if "outcome" in r]
            if not any(same(p, ref["fallback"]) for p in others if p):
                continue
            changes = report["sensitivity"]["flips"]
            if len(changes) != 3:
                continue
            units = list(ref["request"]["columns"].split())[1:]
            labels = [u.split("=")[0] for u in units]
            if {v["target"] for v in changes} != set(labels):
                continue
            if all(correct(v, ref["flips"].get(v["target"])) for v in changes):
                matched += 1
    print("Unambiguous optimal lead IDs out of 16", ids_correct)
    print("Tool calls matching winner, fallback and all three cap changes", matched, "of", seen)


def same(actual, expected):
    return tuple(actual["totals"]) == expected[0] and set(actual["options"]) == set(expected[1])


def correct(entry, expected):
    if "firstBetter" not in entry:
        return False
    plan = entry["firstBetter"]
    if not expected:
        return plan is None
    return (plan and plan["increase"] == expected[0] and
            entry["objectiveAtThreshold"] == expected[1] and
            "".join(sorted(plan["options"])) in expected[2])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--questions", action="store_true", help="Print the briefs without answer keys")
    args = parser.parse_args()
    for name, tasks in [("frontier", [frontier.build(i) for i in range(8)]), ("diverse", diverse.cases())]:
        if args.questions:
            for key, question, brief, update, _ in tasks:
                print(key, question, brief, update, "", sep="\n")
            continue
        path = HERE / (name + ".json")
        cases = json.loads(path.read_text("utf8"))["cases"]
        assert len(tasks) == len(cases)
        for c, (key, q, r, u, rubric) in zip(cases, tasks):
            assert [key, q, r.replace(". ", ".\n"), u, rubric] == [
                c[k] for k in ("id", "opening", "brief", "update", "key")]
        score(path)
        if name == "frontier":
            check_traces(cases)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled.")
    main()
