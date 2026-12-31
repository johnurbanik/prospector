"""Construct eight independent resource negotiation cases."""
import itertools
import json
import random

topics = [
    ("rail", "rail scanner", "arm drive optics board shell link", "cost mass heat volume"),
    ("mars", "science payload", "sensor logger radio frame power mast", "value mass cost energy"),
    ("boat", "hydrophone station", "array cable anchor preamp recorder float", "mass cost drag power"),
    ("lens", "lens package", "mount motor cell iris glass spacer", "score price length mass"),
    ("mill", "milling cell", "spindle rack tool chuck base guard", "price area watts noise"),
    ("hub", "network hub", "switch radio cpu cooling ram disk", "utility cost heat size"),
    ("radio", "radio chain", "source receiver filter mixer amplifier output", "latency cost area energy"),
    ("print", "printing line", "feeder head jet belt dryer stacker", "quality power cost space"),
]


def case(index, item, *, replay=False):
    name, domain, blocks, columns = item
    rng = random.Random(2461321 + index)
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
            break

    def thresholds(bounds, removed, optimum):
        result = {}
        for j, unit in enumerate((x,y,z)):
            relaxed = list(bounds)
            relaxed[j] = 10000
            better = [(v, ids) for v, ids in solve(relaxed, removed)
                      if (v[0] > optimum if maximize else v[0] < optimum)]
            if not better:
                result[unit] = None
                continue
            first = min(v[j+1] for v, _ in better)
            at_limit = [(v, ids) for v, ids in better if v[j+1] == first]
            result[unit] = (first - bounds[j], at_limit[0][0][0],
                            [ids for v, ids in at_limit if v[0] == at_limit[0][0][0]])
        return result

    before = thresholds(cap, None, old[0][0][0])
    after = thresholds(revised, lost, new[0][0][0])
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

    question = (f"Choose a {domain} to {direction} {target}. I can renegotiate only one resource. "
                f"Give the best design and totals. For each of the three resource caps independently, "
                f"what is the smallest increase enabling a strict improvement and the best attainable {target} "
                f"at that increase? Mark impossible cases. Which negotiation buys the largest improvement?")
    brief = (f"Pick one part per group. Sum exact integer vectors in order {columns} with shared base (3,4,2,5) once. "
             f"Hard caps {x}<={cap[0]}, {y}<={cap[1]}, {z}<={cap[2]}. Incompatible pairs {bans}. ")
    for group, options in zip(groups, ids):
        brief += group + ": " + " ".join(a + str(values[a]).replace(" ", "") for a in options) + ". "
    update = (f"Supplier withdraws {lost}. New limits {x}={revised[0]}, {y}={revised[1]}, {z}={revised[2]}. "
              f"Repeat the whole decision including all three independent increases, reoptimized values and "
              f"the most valuable negotiation. Give part IDs for its improved design, if any.")

    def show(data):
        return ", ".join(f"{u} " + ("impossible" if v is None else f"+{v[0]} then {v[1]}") for u,v in data.items())

    def strongest(data):
        possible = [v for v in data.values() if v]
        if not possible:
            return "none"
        val = (max if maximize else min)(v[1] for v in possible)
        return " or ".join(f"{u} ({' or '.join(v[2])})" for u,v in data.items() if v and v[1]==val)

    key = (f"1 Opening optimum {old[0]} with totals. 2 Opening cap analysis {show(before)}, "
           f"prefer {strongest(before)} (part IDs for improved design optional initially). "
           f"3 Revised optimum {new[0]} with totals. 4 Revised cap analysis {show(after)}. "
           f"5 Revised preferred resource and improved part IDs {strongest(after)}. "
           "Require each named result in that criterion including all three increments and best values for each cap analysis. Equivalent ID orders accepted.")
    return [name, question, brief.strip(), update, key]


if __name__ == "__main__":
    print(json.dumps([case(i, t) for i, t in enumerate(topics)], indent=2))
