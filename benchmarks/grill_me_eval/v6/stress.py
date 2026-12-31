"""Construct eight six-group stress cases."""
import itertools
import json
import random

topics = [
    ("polar", "polar station", "hull solar store relay radar mount", "cost mass watts space"),
    ("mesh", "mesh terminal", "board link ram disk shell modem", "utility heat cost grams"),
    ("scanner", "scanner", "drive lens adc core lamp gate", "delay energy price noise"),
    ("compute", "compute rack", "cpu nic gpu ssd ram fan", "score watts cost depth"),
    ("flight", "flight recorder", "mic adc clock logger bus case", "mass energy cost volume"),
    ("drifter", "drifter", "shell pump cell beacon mast keel", "value drag price mass"),
    ("studio", "video pipeline", "input capture demux grade output monitor", "lag watts cost memory"),
    ("survey2", "telescope", "filter optics mount shutter sensor link", "quality time cost mass"),
]


def case(index, item, *, replay=False):
    name, domain, blocks, columns = item
    rng = random.Random(708388 + index)
    target, x, y, z = columns.split()
    maximize = index % 2
    direction = "maximize" if maximize else "minimize"
    groups = blocks.split()
    names = ["P"+str(i+1) for i in range(30)]
    ids = [names[i*5:i*5+5] for i in range(len(groups))]
    n = len(groups)
    # Keep instances with meaningful alternatives and unambiguous first and second places.
    while True:
        fixed = (3, 4, 2, 5)
        values = {a: (rng.randint(6, 83), rng.randint(2, 23), rng.randint(2, 19), rng.randint(2, 19))
                  for group in ids for a in group}
        bans = [(ids[0][0], ids[-1][1]), (ids[1][1], ids[-1][2]), (ids[2][2], ids[3][0]), (ids[3][4], ids[4][3])]
        cap = (n*11, n*10, n*10)
        revised = (cap[0]+5, cap[1]-4, cap[2]+2)

        def solve(bounds, excluded):
            good = []
            for plan in itertools.product(*ids):
                if excluded in plan or any(a in plan and b in plan for a, b in bans):
                    continue
                totals = tuple(sum(values[a][i] for a in plan) + fixed[i] for i in range(4))
                if totals[1] <= bounds[0] and totals[2] <= bounds[1] and totals[3] <= bounds[2]:
                    good.append((totals, "-".join(plan)))
            return sorted(good, reverse=bool(maximize))

        old = solve(cap, None)
        if len(old) < 3:
            continue
        lost = old[0][1].split("-")[index % n]
        new = solve(revised, lost)
        if len(new) >= 3 and all(len({r[0][0] for r in plans[:3]}) == 3 for plans in [old, new]):
            def threshold(bounds, removed, plans):
                possible = solve((10000, bounds[1], bounds[2]), removed)
                beaters = [(v[1], v, ids) for v, ids in possible
                           if (v[0] > plans[0][0][0] if maximize else v[0] < plans[0][0][0])]
                if not beaters:
                    return []
                return [(v, ids) for limit, v, ids in beaters if limit == min(beaters)[0]]

            before = threshold(cap, None, old)
            after = threshold(revised, lost, new)
            if before and after:
                break
    if replay:
        rows = [f"{g} {a} " + " ".join(map(str, values[a]))
                for g, options in zip(groups, ids) for a in options]
        for_tests = []
        for bounds, removed, plans, flips in [(cap, None, old, before), (revised, lost, new, after)]:
            request = dict(columns=f"{target}=* {x}={bounds[0]} {y}={bounds[1]} {z}={bounds[2]}",
                           target=target, maximize=bool(maximize), fixed="3 4 2 5",
                           rows=[row for row in rows if row.split()[1] != removed],
                           banned=[" ".join(b) for b in bans if removed not in b])
            for_tests.append(dict(request=request, best=plans[0], fallback=plans[1], flips=flips))
        return for_tests

    question = (f"Help me choose our {domain} design to {direction} {target}. "
                f"Recommend the optimum and best distinct fallback with totals. Negotiate for more {x} only if useful. "
                f"What's the smallest increase that admits a strictly better design? Give a witness and justify minimality.")
    brief = (f"Pick one part per group. Sum exact integer vectors in order {columns} with shared base (3,4,2,5) once. "
             f"Hard caps {x}<={cap[0]}, {y}<={cap[1]}, {z}<={cap[2]}. Incompatible pairs {bans}. ")
    for group, options in zip(groups, ids):
        brief += group + ": " + " ".join(a + str(values[a]).replace(" ", "") for a in options) + ". "
    update = (f"Supplier withdraws {lost}. New caps {x}<={revised[0]}, {y}<={revised[1]}, {z}<={revised[2]}. "
              f"Repeat the recommendation, best distinct fallback, complete totals and minimum {x} increase with a witness. Keep all other requirements.")

    def show(plan):
        return plan[1] + " " + str(plan[0])

    def gap(bounds, options):
        return f"+{options[0][0][1]-bounds[0]} to {options[0][0][1]}, any of " + " or ".join(map(show, options))
    key = (f"1 Original winner {show(old[0])} and fallback {show(old[1])}. "
           f"2 Initial {x} {gap(cap, before)}. "
           f"3 Revised winner {show(new[0])}. 4 Revised distinct fallback {show(new[1])}. "
           f"5 Revised {x} {gap(revised, after)}. "
           "Require correct IDs and totals on winner and fallback, minimum increase with valid part IDs for threshold. Order irrelevant.")
    return [name, question, brief.strip(), update, key]


if __name__ == "__main__":
    print(json.dumps([case(i, t) for i, t in enumerate(topics)], indent=2))
