"""Recount already recorded scores. Never treat a stored label as a new judgment."""

import csv
import json
from statistics import mean, median

from oracles import HERE


def records(name):
    with (HERE / name).open(encoding="utf8", newline="") as source:
        return list(csv.DictReader(source))


def openings():
    data = records("historical.csv")
    results = {}
    for arm in "GCNP":
        samples = [r for r in data if r["arm"].startswith(arm)]
        seen = [r for r in samples if r["required"]]
        results[arm] = {
            "seen": len(seen),
            "missing": len(samples) - len(seen),
            "complete": sum(r["required"] == "111" and r["critical"] == "0" for r in seen),
            "request": sum(int(r["request"]) for r in seen),
            "median_words": median(int(r["words"]) for r in seen),
        }
    return results


def pairs():
    data = records("historical_pairs.csv")
    return {arm: {column: sum(int(r[column]) for r in data if r["arm"] == arm)
                  for column in ("open_checks", "open_choice", "settled_checks", "contradiction",
                                 "settled_request", "words")}
            for arm in "GCD"}


def interviews():
    data = records("historical_interviews.csv")
    results = {}
    for arm in "GP":
        rows = [r for r in data if r["arm"] == arm]
        results[arm] = {
            "total_words": sum(int(r[k]) for r in rows
                               for k in ("interview_words", "memo_words", "change_words")),
            "within_limits": sum(int(r[k]) <= limit for r in rows
                                 for k, limit in (("memo_words", 550), ("change_words", 220))),
            "client_seconds_to_memo": round(sum(float(r["client_seconds_to_memo"]) for r in rows), 1),
        }
    return results


def local_proxy():
    # The two judges saw the same six output pairs. Read only these checked-in files.
    source = HERE.parent / "results-v6"
    cases = ("hardware_sensor", "dinner_party_maze", "game_design_unformed")
    metrics = ("possibility_breadth", "cross_domain_conflict_catch_rate",
               "unspoken_warrant_discovery", "held_out_boundary_accuracy")
    results = {}
    reference = None
    for judge, suffix in (("Muse", ""), ("Claude", "_claudejudge")):
        rows = [row for case in cases for row in json.loads(
            (source / f"frontier_{case}{suffix}.json").read_text(encoding="utf8"))]
        memos = {(r["scenario_id"], r["seed"], r["system"]): r["final_spec"] for r in rows}
        if len(rows) != 12 or len(memos) != 12 or (reference is not None and memos != reference):
            raise ValueError("expected two judgments on the same six pairs")
        reference = memos
        for system in ("prospector", "grill-me"):
            arm = [r for r in rows if r["system"] == system]
            results[f"{judge}/{system}"] = {
                "mean_pct": round(100 * mean(r["scores"][m] for r in arm for m in metrics), 1),
                "held_out_pct": round(100 * mean(r["scores"][metrics[-1]] for r in arm), 1),
                "replies": [sum(t["role"] == "user" for t in r["transcript"][1:]) for r in arm],
            }
    return results


if __name__ == "__main__":
    print(json.dumps({"historical_openings": openings(), "historical_pairs": pairs(),
                      "historical_interviews": interviews(), "historical_local_proxy": local_proxy()},
                     indent=2))
