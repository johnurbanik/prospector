"""Stress-test individual budget promises with nearly exchangeable options."""
import itertools
import json
import random

TOPICS = [
 ("clock","optical clock", "laser cavity comb reference readout cooling control mount", "drift watts vibration mass"),
 ("array","astronomy array", "dish mixer clock link filter backend drive recorder", "yield latency heat price"),
 ("sort","distributed sort", "read split queue route merge spill sync write", "delay memory bandwidth cost"),
 ("beam","beamline", "source gate lens shutter detector adc trigger scan", "signal heat jitter time"),
 ("habitat","polar lab", "frame shell pump relay storage lighting heat sensors", "mass energy volume cost"),
 ("track","motion capture rig", "optic light sync sensor encoder link fusion output", "quality latency power weight"),
 ("run","compute campaign", "mesh basis solve precondition step refine checkpoint output", "error hours memory storage"),
 ("mix","production line", "feeder mixer press furnace finish inspect test pack", "value energy minutes waste"),
]


def build(i, replay=False):
    key, subject, stages, columns = TOPICS[i]
    target, *resources = columns.split()
    maximize = bool(i % 2)
    rng = random.Random(991723 + i)
    groups = [list(letter + str(j) for j in range(4)) for letter in "ABCDEFGH"]
    bans = ["A0 F2", "B3 G1", "D1 H3", "E2 G2", "C1 E3", "A2 D2"]
    fixed = (17, 24, 31, 26)
    old = (773, 781, 777)
    new = (789, 757, 786)
    while True:
        # Each option trades resources. No cheap proxy dominates the rankings.
        data = {}
        for group in groups:
            for name in group:
                x, y, z = [rng.randrange(47, 150) for _ in resources]
                payoff = x + y + z + rng.randrange(-60, 61)
                data[name] = (payoff if maximize else 540 - payoff, x, y, z)
        plans = []
        pairs = [b.split() for b in bans]
        for ids in itertools.product(*groups):
            if any(a in ids and b in ids for a,b in pairs):
                continue
            totals = tuple(map(sum, zip(fixed, *(data[a] for a in ids))))
            plans.append((totals, ids))
        plans.sort(reverse=maximize)

        def rank(caps, lost):
            def fits(p):
                return lost not in p[1] and all(v <= cap for v, cap in zip(p[0][1:], caps))
            feasible = [p for p in plans if fits(p)]
            if len(feasible) < 3 or len({p[0][0] for p in feasible[:3]}) != 3:
                return None
            best = feasible[0]
            flips = {}
            for totals, ids in plans:
                if totals[0] == best[0][0]:
                    break
                if lost in ids:
                    continue
                over = [(k, v-b) for k,(v,b) in enumerate(zip(totals[1:],caps)) if v>b]
                if len(over) != 1:
                    continue
                j, inc = over[0]
                unit = resources[j]
                before = flips.get(unit)
                if not before or inc < before[0]:
                    flips[unit] = [inc, totals[0], ["".join(ids)]]
                elif before[:2] == [inc, totals[0]]:
                    before[2].append("".join(ids))
            return dict(best=best, fallback=feasible[1], flips=flips, count=len(feasible))
        first = rank(old, None)
        if not first:
            continue
        lost = first["best"][1][i]
        second = rank(new, lost)
        if second:
            break

    def limits(caps):
        return " ".join(f"{k}={v}" for k,v in zip(resources,caps))

    def show(p):
        return "".join(p[1]) + str(p[0])

    def trade(r):
        return ", ".join(f"{u} +{r['flips'][u][0]} for {r['flips'][u][1]}" if u in r["flips"]
                         else f"{u} impossible" for u in resources)

    if replay:
        out = []
        for r, caps, omit in [(first,old,None),(second,new,lost)]:
            r["request"] = dict(columns=f"{target}=* "+limits(caps), target=target, maximize=maximize,
                rows=[f"{stage} {a} " + " ".join(map(str,data[a])) for stage,g in zip(stages.split(),groups)
                      for a in g if a != omit], fixed=" ".join(map(str,fixed)),
                banned=[pair for pair in bans if omit not in pair.split()])
            out.append(r)
        return out
    objective = "maximize" if maximize else "minimize"
    q = (f"Choose a {subject} design to {objective} {target}. A reviewer says no one budget increase helps. "
         "Test all three independently. For each, find the smallest increase for strict improvement and best "
         "objective at that new cap, or prove impossible. Give the current winner and best distinct fallback "
         "with all totals. Which negotiation is worth it?")
    brief = (f"Exactly one per stage. Add exact vectors in order {columns} plus base {fixed} once. "
             f"Inclusive caps {limits(old)}. Forbidden pairs {', '.join(bans)}. "
             + ". ".join(stage + " " + " ".join(a + str(data[a]).replace(" ","") for a in g)
                          for stage,g in zip(stages.split(),groups)))
    update = (f"Withdraw {lost}. Caps now {limits(new)}. Repeat winner and fallback with totals, and all three "
              "independent threshold analyses. State what changed. Keep all other rules.")
    rubric = (f"1 Initial optimum {show(first['best'])}. 2 Initial fallback {show(first['fallback'])}. "
              f"3 Opening changes {trade(first)}. 4 Revised winner {show(second['best'])} and fallback "
              f"{show(second['fallback'])}. 5 Revised changes {trade(second)}. Require IDs and all totals "
              "for each plan and all three increases and best values for each threshold analysis. Accept equivalent formats.")
    return [key,q,brief,update,rubric]


if __name__ == "__main__":
    print(json.dumps([build(i) for i in range(len(TOPICS))], indent=2))
