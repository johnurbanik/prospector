"""Construct the four larger configuration cases of the mixed confirmation set."""
import itertools
import json
import random

topics = [
    ("orbit", "orbital imager", "lens board frame bus", "cost mass heat"),
    ("rover", "rover", "battery radio chassis wheels", "value weight price"),
    ("audio", "touring rig", "mic console amp speaker", "delay price watts"),
    ("reef", "reef buoy", "shell sensor logger relay", "utility energy cost"),
]


def case(index, item):
    name, domain, blocks, columns = item
    rng = random.Random(9021744 + index)
    target, x, y = columns.split()
    maximize = index % 2
    direction = "maximize" if maximize else "minimize"
    groups = blocks.split()
    names = "ABCDEFGHIJKLMNOPQRST"
    ids = [names[i*5:i*5+5] for i in range(len(groups))]
    n = len(groups)
    # Keep instances with meaningful alternatives and unambiguous first and second places.
    while True:
        fixed = (3, 4, 2)
        values = {a: (rng.randint(6, 53), rng.randint(2, 19), rng.randint(2, 19))
                  for group in ids for a in group}
        bans = [(ids[0][0], ids[-1][1]), (ids[1][1], ids[-1][2])]
        cap = (n*10, n*11)
        revised = (cap[0]+5, cap[1]-4)

        def solve(bounds, excluded):
            good = []
            for plan in itertools.product(*ids):
                if excluded in plan or any(a in plan and b in plan for a, b in bans):
                    continue
                totals = tuple(sum(values[a][i] for a in plan) + fixed[i] for i in range(3))
                if totals[1] <= bounds[0] and totals[2] <= bounds[1]:
                    good.append((totals, "".join(plan)))
            return sorted(good, reverse=bool(maximize))

        old = solve(cap, None)
        if len(old) < 3:
            continue
        lost = old[0][1][index % n]
        new = solve(revised, lost)
        if len(new) >= 3 and all(len({r[0][0] for r in plans[:3]}) == 3 for plans in [old, new]):
            def threshold(bounds, removed, plans):
                possible = solve((10000, bounds[1]), removed)
                beaters = [(v[1], v, ids) for v, ids in possible
                           if (v[0] > plans[0][0][0] if maximize else v[0] < plans[0][0][0])]
                if not beaters:
                    return []
                return [(v, ids) for limit, v, ids in beaters if limit == min(beaters)[0]]

            before = threshold(cap, None, old)
            after = threshold(revised, lost, new)
            if before and after:
                break
    question = (f"Help me choose our {domain} design to {direction} {target}. "
                f"Recommend the optimum and best distinct fallback with totals. Negotiate for more {x} only if useful. "
                f"What's the smallest increase that admits a strictly better design? Give a witness and justify minimality.")
    brief = (f"Pick one part per group. Sum exact integer vectors in order {columns} with shared base (3,4,2) once. "
             f"Hard caps {x}<={cap[0]}, {y}<={cap[1]}. Incompatible pairs {bans[0][0]}+{bans[0][1]}, {bans[1][0]}+{bans[1][1]}. ")
    for group, options in zip(groups, ids):
        brief += group + ": " + " ".join(a + str(values[a]).replace(" ", "") for a in options) + ". "
    update = (f"Supplier withdraws {lost}. New caps {x}<={revised[0]}, {y}<={revised[1]}. "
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
