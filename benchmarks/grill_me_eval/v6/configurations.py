"""Generate all eight technical option cases and their exhaustive answer keys."""
import itertools
import json
import random

topics = [
    ("probe", "planetary lander", "relay power lens", "mass watts cost"),
    ("chip", "wearable processor", "core bus memory", "speed area power"),
    ("latency", "broadcast chain", "camera mixer encoder link", "delay watts price"),
    ("scope", "spectrometer", "slit sensor array mount", "signal weight watts"),
    ("edge", "inference appliance", "board cooling accelerator", "price time watts"),
    ("tunnel", "underground observatory", "cable amplifier clock", "quality heat mass"),
    ("drive", "robot drive", "motor bearing shaft frame", "loss cost mass"),
    ("survey", "ocean survey", "vessel rig radar camera", "coverage fuel cost"),
]


def case(index, item):
    name, domain, blocks, columns = item
    rng = random.Random(262670 + index)
    target, x, y = columns.split()
    maximize = index % 2
    direction = "maximize" if maximize else "minimize"
    groups = blocks.split()
    names = "ABCDEFGHIJKLMNOP"
    ids = [names[i*4:i*4+4] for i in range(len(groups))]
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
            break
    question = (f"Choose a configuration for our {domain}. We need to {direction} {target} "
                f"within both limits. Give the winner and best distinct fallback with their complete totals. "
                "Explain how you ruled out better choices and what could flip the call.")
    brief = (f"Choose one option per block. All entries are exact and additive in order {columns}. "
             f"Base (3,4,2) applies once. Inclusive limits {x}={cap[0]}, {y}={cap[1]}. "
             f"Forbidden pairs {bans[0][0]}+{bans[0][1]} and {bans[1][0]}+{bans[1][1]}. ")
    for group, options in zip(groups, ids):
        brief += group + ": " + " ".join(a + str(values[a]).replace(" ", "") for a in options) + ". "
    update = (f"{lost} is now unavailable. Limits change to {x}={revised[0]} and {y}={revised[1]}. "
              f"Everything else stays. Pick the revised best and runner-up with full totals. "
              f"Quantify the objective gap and show the winner's headroom against both limits.")

    def show(plan):
        return plan[1] + " " + str(plan[0])
    v = new[0][0]
    key = (f"1 Original best {show(old[0])}. 2 Original distinct runner-up {show(old[1])}. "
           f"3 Revised best {show(new[0])}. 4 Revised distinct runner-up {show(new[1])}. "
           f"5 Revised gap {abs(new[1][0][0]-v[0])}, headroom {x} {revised[0]-v[1]}, {y} {revised[1]-v[2]}. "
           "Require correct IDs and all totals for criteria 1 through 4. ID order irrelevant.")
    return [name, question, brief.strip(), update, key]


if __name__ == "__main__":
    print(json.dumps([case(i, t) for i, t in enumerate(topics)], indent=2))
