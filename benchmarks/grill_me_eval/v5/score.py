"""Recompute the paired pilot from the published anonymous ratings."""
import json
from itertools import product
from pathlib import Path
from statistics import mean, median

cases = json.loads(Path(__file__).with_name("pilot.json").read_text("utf8"))["cases"]
arms = ("prospector", "grilling")
totals = {arm: [] for arm in arms}


def preference(pair):
    votes = {g["order"]["AB".index(g["prefer"])] if g["prefer"] != "tie" else "tie"
             for g in pair}
    return votes.pop() if len(votes) == 1 else "split"


for case in cases:
    grades = case["ratings"]["judge"]
    for phase in case["ratings"].values():
        assert [sorted(g["order"]) for g in phase] == [sorted(arms)] * 2
        assert phase[0]["order"] == phase[1]["order"][::-1]
    for arm in arms:
        checks = [g["AB"[g["order"].index(arm)]] for g in grades]
        assert all(len(c) == 5 and set(c) <= {0, 1} for c in checks)
        totals[arm].append(mean(map(sum, checks)))
        turns = case["trials"][arm]
        assert len(turns) == 2 and all(t["words"] == len(t["text"].split()) <= 200 for t in turns)
    print(case["id"], *(totals[a][-1] for a in arms), preference(grades),
          preference(case["ratings"]["revision"]))

for arm in arms:
    print(arm, sum(totals[arm]), "median words and seconds",
          *(median(sum(t[k] for t in c["trials"][arm]) for c in cases)
            for k in ("words", "seconds")))
delta = [x - y for x, y in zip(*totals.values())]
extreme = sum(abs(sum(x * y for x, y in zip(delta, signs))) >= abs(sum(delta))
              for signs in product((-1, 1), repeat=len(delta)))
print("Paired difference", sum(delta), "two-sided sign flip p", extreme / 2**len(delta))
