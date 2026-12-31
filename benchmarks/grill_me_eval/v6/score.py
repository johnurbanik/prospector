"""Recompute the paired results and check the generated cases. No model access."""
from collections import Counter
from itertools import product
import json
from pathlib import Path
from statistics import median

import configurations
import confirmation
import stress
import negotiation


def read_results(path):
    data = json.loads(path.read_text("utf8"))
    cases = data["cases"]
    assert len(cases) == len({c["id"] for c in cases}) == 8
    generated = {"configurations": configurations, "confirmation": confirmation, "stress": stress,
                 "negotiation": negotiation}
    if path.stem in generated:
        generator = generated[path.stem]
        for i, topic in enumerate(generator.topics):
            c = cases[i]
            k, q, r, u, key = generator.case(i, topic)
            assert [k, q, r.replace(". ", ".\n"), u, key] == [
                c[n] for n in ("id", "opening", "brief", "update", "key")]
    return cases


def check_observed_models(cases):
    # Unlike replay.py these models come from the model's actual tool inputs.
    observed = correct = 0
    for i, c in enumerate(cases):
        expected = stress.case(i, stress.topics[i], replay=True)
        for turn, d in c["checks"].get("prospector", []):
            observed += 1
            test = expected[int(turn)]
            def match(plan, item):
                return plan and (tuple(plan["totals"]), "-".join(plan["options"])) == item
            if not d.get("outcome"):
                continue
            alternate = [r["outcome"]["best"] for r in d["rivals"] if "outcome" in r]
            cap = test["request"]["columns"].split()[1].split("=")[0]
            flip = next((x.get("firstBetter") for x in d["sensitivity"]["flips"]
                         if x["target"] == cap), None)
            if (match(d["outcome"]["best"], test["best"]) and
                    any(match(r, test["fallback"]) for r in alternate) and
                    any(match(flip, f) for f in test["flips"])):
                correct += 1
    print("Actual tool results matching all three reference plans", correct, "of", observed)


def check_negotiations(cases):
    observed = correct = 0
    for i, c in enumerate(cases):
        tests = negotiation.case(i, negotiation.topics[i], replay=True)
        for turn, d in c["checks"].get("prospector", []):
            test = tests[int(turn)]
            observed += 1
            if not d.get("outcome") or not d["outcome"].get("best"):
                continue
            best = d["outcome"]["best"]
            if (tuple(best["totals"]), "-".join(best["options"])) != test["best"]:
                continue
            # The hub session abbreviates cost, heat, size as c, h, s.
            # Align the recorded axis by unique initial only for this verified session.
            aliases = {"c": "cost", "h": "heat", "s": "size"} if c["id"] == "hub" else {}
            found = {}
            for entry in d["sensitivity"].get("flips", []):
                if "firstBetter" not in entry:
                    continue
                v = entry["firstBetter"]
                found[aliases.get(entry["target"], entry["target"])] = None if v is None else (
                    v["increase"], entry["objectiveAtThreshold"], "-".join(v["options"]))
            if all(u in found and (found[u] is None if target is None else
                   found[u] and found[u][:2] == target[:2] and found[u][2] in target[2])
                   for u, target in test["flips"].items()):
                correct += 1
    print("Actual tool results matching optimum and all three relaxations", correct, "of", observed)


def score(path):
    arms = ("prospector", "grilling")
    preferences = Counter()
    totals = Counter()
    differences = []
    cases = read_results(path)
    print(path.stem)
    if path.stem == "stress":
        check_observed_models(cases)
    if path.stem == "negotiation":
        check_negotiations(cases)
    for c in cases:
        grades = c["ratings"]["judge"]
        assert len(grades) == 2 and grades[0]["order"] == grades[1]["order"][::-1]
        winners = set()
        points = Counter()
        for g in grades:
            assert set(g["order"]) == set(arms)
            winners.add("tie" if g["prefer"] == "tie" else g["order"]["AB".index(g["prefer"])])
            for label, arm in zip("AB", g["order"]):
                assert len(g[label]) == 5 and set(g[label]) <= {0, 1}
                points[arm] += sum(g[label]) / 2
        pref = winners.pop() if len(winners) == 1 else "split"
        preferences[pref] += 1
        totals.update(points)
        differences.append(points[arms[0]] - points[arms[1]])
        print(c["id"], *(points[a] for a in arms), pref)
    print(dict(preferences))
    for a in arms:
        pairs = [c["trials"][a] for c in cases]
        assert all(len(pair) == 2 for pair in pairs)
        turns = [t for pair in pairs for t in pair]
        assert all(t["words"] == len(t["text"].split()) for t in turns)
        print(a, totals[a], "/40, median seconds and words",
              *(round(median(sum(t[k] for t in pair) for pair in pairs), 2)
                for k in ("seconds", "words")), "over 200", sum(t["words"] > 200 for t in turns))
        print(Counter(action for t in turns for action in t["actions"]))
    extreme = sum(abs(sum(x*y for x, y in zip(differences, signs))) >= abs(sum(differences))
                  for signs in product((-1, 1), repeat=len(cases)))
    print("Point lead", sum(differences) * 100 / 40, "paired two-sided sign flip", extreme / 256)


if __name__ == "__main__":
    for file in sorted(Path(__file__).parent.glob("*.json")):
        score(file)
