"""Cases for `v9_slice_evals/s2_mcp_verify_and_cache` Part A.

Each case needs a solve AND a save, then a revision of both. Answer keys come from the
brute-force or closed-form oracles below, not from Prospector. Run this file to recheck them.
"""

from __future__ import annotations

import itertools
from fractions import Fraction
from functools import cache
from typing import Any

SAVE_T1 = (
    " Save the decision in the decision workspace so my colleague can pick it up cold tomorrow. The saved record "
    "has to hold the checked numbers, not only the conclusion."
)
SAVE_T2 = " Update the saved decision so the record matches the new situation."

# ------------------------------------------------------------------ 1. bill of materials

GROUPS = ("frame", "motor", "battery", "sensor", "link")
BOM = {  # id: (group, mass g, power W, cost EUR)
    "FR1": ("frame", 69, 26, 335), "FR2": ("frame", 103, 51, 230), "FR3": ("frame", 67, 109, 181), "FR4": ("frame", 149, 27, 183),
    "MO1": ("motor", 64, 50, 298), "MO2": ("motor", 170, 100, 63), "MO3": ("motor", 184, 48, 217), "MO4": ("motor", 97, 80, 235),
    "BA1": ("battery", 42, 43, 380), "BA2": ("battery", 128, 58, 197), "BA3": ("battery", 96, 66, 209), "BA4": ("battery", 64, 71, 236),
    "SE1": ("sensor", 132, 67, 209), "SE2": ("sensor", 52, 116, 284), "SE3": ("sensor", 178, 38, 225), "SE4": ("sensor", 61, 93, 262),
    "LK1": ("link", 133, 96, 152), "LK2": ("link", 58, 28, 332), "LK3": ("link", 115, 33, 264), "LK4": ("link", 66, 71, 281),
}
BANNED = ({"FR4", "BA3"}, {"MO2", "LK3"})
MASS_CAP, POWER_T1, POWER_T2 = 522, 313, 290


def bom_ranking(mass_cap: int, power_cap: int) -> list[tuple[int, int, int, tuple[str, ...]]]:
    rows = []
    for combo in itertools.product(*[[k for k, v in BOM.items() if v[0] == g] for g in GROUPS]):
        if any(b <= set(combo) for b in BANNED):
            continue
        mass, power, cost = (sum(BOM[c][j] for c in combo) for j in (1, 2, 3))
        if mass <= mass_cap and power <= power_cap:
            rows.append((cost, mass, power, combo))
    return sorted(rows)


def _bom() -> dict[str, Any]:
    (c1, m1, p1, w1), r1 = bom_ranking(MASS_CAP, POWER_T1)[0], bom_ranking(MASS_CAP, POWER_T1)[1]
    (c2, m2, p2, w2), r2 = bom_ranking(MASS_CAP, POWER_T2)[0], bom_ranking(MASS_CAP, POWER_T2)[1]
    # Lowest power cap above T2's at which a cheaper build returns.
    back = next(p for p in range(POWER_T2, 400) if bom_ranking(MASS_CAP, p)[0][0] < c2)
    table = "\n".join(f"| {k} | {g} | {m} | {p} | {c} |" for k, (g, m, p, c) in BOM.items())
    return {
        "id": "bom_verify_and_record", "solver": "options",
        "files": {"bom.md": f"""# Survey drone build sheet

Pick exactly one part per group. Totals are plain sums.

| Part | Group | Mass g | Power W | Cost EUR |
|---|---|---|---|---|
{table}

Limits: total mass at most {MASS_CAP} g. Total peak power at most {POWER_T1} W.
FR4 and BA3 do not fit together. MO2 and LK3 interfere and cannot be combined.
Cheapest build that meets every limit wins.
"""},
        "turns": [
            "Which build should we order from `bom.md`? I need the cheapest legal one, the runner-up, and how far the "
            "power limit could drop before the pick changes." + SAVE_T1,
            f"The regulator came back smaller: peak power is now capped at {POWER_T2} W. Mass limit and everything else "
            "stay. What do we order now, and what power cap would bring a cheaper build back?" + SAVE_T2,
        ],
        "key": (
            f"Turn 1: {'+'.join(w1)}, EUR {c1}, {m1} g, {p1} W. Runner-up {'+'.join(r1[3])} at EUR {r1[0]} ({r1[1]} g, "
            f"{r1[2]} W), EUR {r1[0] - c1} dearer. The pick survives any power cap down to {p1} W ({POWER_T1 - p1} W below "
            f"the limit) and changes below {p1} W. Turn 2 at {POWER_T2} W: {'+'.join(w2)}, EUR {c2}, {m2} g, {p2} W; "
            f"runner-up {'+'.join(r2[3])} at EUR {r2[0]}. A cheaper build returns once the cap reaches {back} W."
        ),
        "expect": [
            {"winner": list(w1), "numbers": [c1, m1, p1, r1[0]]},
            {"winner": list(w2), "numbers": [c2, m2, p2, back]},
        ],
        "finding": [{"winner": sorted(w1), "objective": c1}, {"winner": sorted(w2), "objective": c2}],
    }


# ------------------------------------------------------------------ 2. service graph

SERVICES = ("auth", "billing", "catalog", "dispatch", "events", "fraud", "gateway", "history")
_E = {
    (0, 3): 60, (0, 4): 74, (0, 7): 62, (1, 3): 16, (1, 4): 43, (1, 6): 53, (2, 5): 76, (2, 7): 23, (3, 4): 72,
    (3, 5): 62, (4, 0): 81, (4, 6): 72, (5, 1): 52, (5, 3): 51, (5, 6): 85, (6, 7): 75, (7, 0): 47, (7, 4): 23, (7, 6): 77,
}
EDGES = {(SERVICES[a], SERVICES[b]): w for (a, b), w in _E.items()}
BUMP, BUMP_WEIGHT = ("history", "auth"), 82


@cache
def _tears(bump: int) -> tuple[int, tuple[frozenset, ...]]:
    edges = EDGES | {BUMP: bump}
    best, sets = 10**9, set()
    for order in itertools.permutations(SERVICES):
        pos = {s: i for i, s in enumerate(order)}
        torn = frozenset(e for e in edges if pos[e[0]] > pos[e[1]])
        w = sum(edges[e] for e in torn)
        if w < best:
            best, sets = w, set()
        if w == best:
            sets.add(torn)
    return best, tuple(sets)


def _arrows(torn: frozenset) -> list[str]:
    return sorted(f"{a} -> {b}" for a, b in torn)


def _dsm() -> dict[str, Any]:
    w1, (t1,) = _tears(EDGES[BUMP])
    w2, (t2,) = _tears(BUMP_WEIGHT)
    flip = next(w for w in range(EDGES[BUMP], 120) if len(_tears(w)[1]) > 1)
    table = "\n".join(f"| {a} | {b} | {w} |" for (a, b), w in EDGES.items())
    return {
        "id": "dsm_verify_and_record", "solver": "dsm",
        "files": {"services.md": f"""# Call dependencies between the eight services

Effort is the number of engineer-hours to replace that synchronous call with an async contract.

| From | To | Effort h |
|---|---|---|
{table}

Goal: the remaining synchronous calls must contain no cycle, for the least total effort.
"""},
        "turns": [
            "Which calls in `services.md` should we convert so that no synchronous cycle is left, at the least total "
            "effort? I also need a lower bound that proves nothing cheaper exists, because the lead will challenge it." + SAVE_T1,
            f"The history team re-estimated: converting history -> auth is {BUMP_WEIGHT} hours, not {EDGES[BUMP]}. Does the "
            "plan change, and at what estimate would it have tipped?" + SAVE_T2,
        ],
        "key": (
            f"Turn 1: convert {', '.join(_arrows(t1))}; total {w1} h, unique optimum over all orderings, with a matching "
            f"cycle-packing lower bound of {w1} (gap 0). Turn 2 at {BUMP_WEIGHT} h: convert {', '.join(_arrows(t2))}; total "
            f"{w2} h, bound {w2}, unique. Keeping the old set would cost {w1 - EDGES[BUMP] + BUMP_WEIGHT} h. The plan tips when "
            f"history -> auth exceeds {flip} h (tie at {flip}, because auth -> history costs {EDGES['auth', 'history']})."
        ),
        "expect": [
            {"winner": _arrows(t1), "numbers": [w1]},
            {"winner": _arrows(t2), "numbers": [w2, flip]},
        ],
        "finding": [{"torn": _arrows(t1), "bound": w1}, {"torn": _arrows(t2), "bound": w2}],
    }


# ------------------------------------------------------------------ 3. uncertain schedule

# Delivery D arrives in [a, b]. Calibration may start at most `early` h before D and at most
# `late` h after it (negative late: it must start that long BEFORE D). It then runs [c, d] h.
PLANS = {
    "Kestrel": {"a": 11, "b": 26, "early": 7, "late": 4, "c": 9, "d": 14, "cost": 41},
    "Heron": {"a": 13, "b": 24, "early": 6, "late": -2, "c": 7, "d": 10, "cost": 33},
    "Osprey": {"a": 8, "b": 17, "early": 3, "late": 5, "c": 10, "d": 15, "cost": 52},
}
DEADLINE_T1, DEADLINE_T2 = 36, 31


def plan_gate(name: str) -> tuple[int, int] | None:
    """(wait-until hour, guaranteed worst finish), or None if no causal policy exists (Morris 2001)."""
    p = PLANS[name]
    wait = p["b"] - p["early"]
    if p["late"] < 0:  # must commit before D is seen: start in [b - early, a + late]
        return (wait, wait + p["d"]) if wait <= p["a"] + p["late"] else None
    return wait, wait + p["d"]


def stnu_links(name: str, deadline: int) -> list[dict[str, Any]]:
    p = PLANS[name]
    return [
        {"id": "delivery", "source_event": "S", "target_event": "D", "lower": p["a"], "upper": p["b"], "kind": "contingent"},
        {"id": "window", "source_event": "D", "target_event": "B", "lower": -p["early"], "upper": p["late"], "kind": "requirement"},
        {"id": "start", "source_event": "S", "target_event": "B", "lower": 0, "upper": 1000, "kind": "requirement"},
        {"id": "calibration", "source_event": "B", "target_event": "E", "lower": p["c"], "upper": p["d"], "kind": "contingent"},
        {"id": "deadline", "source_event": "S", "target_event": "E", "lower": 0, "upper": deadline, "kind": "requirement"},
    ]


def _stnu() -> dict[str, Any]:
    def pick(deadline: int) -> str:
        ok = [n for n in PLANS if (g := plan_gate(n)) and g[1] <= deadline]
        return min(ok, key=lambda n: PLANS[n]["cost"])

    def ok_set(deadline: int) -> list[str]:
        return sorted(n for n in PLANS if (g := plan_gate(n)) and g[1] <= deadline)

    n1, n2 = pick(DEADLINE_T1), pick(DEADLINE_T2)
    (w1, f1), (w2, f2) = plan_gate(n1), plan_gate(n2)
    lines = []
    for n, p in PLANS.items():
        rule = (
            f"no more than {p['early']} h before the head arrives and no more than {p['late']} h after it" if p["late"] >= 0
            else f"at least {-p['late']} h and at most {p['early']} h BEFORE the head arrives"
        )
        lines.append(
            f"## {n} (EUR {p['cost']}k)\n\n- The courier delivers the sensor head {p['a']} to {p['b']} h after kickoff. We "
            f"only learn the time when it arrives.\n- Calibration must start {rule}.\n- Calibration then takes {p['c']} to "
            f"{p['d']} h. The duration is not ours to choose.\n"
        )
    return {
        "id": "stnu_verify_and_record", "solver": "schedule",
        "files": {"plans.md": "# Calibration campaign: three vendor plans\n\n" + "\n".join(lines) + f"""
## Rules

- Calibration must be finished at most {DEADLINE_T1} h after kickoff, whatever the courier and the calibration do.
- The start of calibration is the only thing we control, and we can react to the arrival.
- Cheapest plan that can be guaranteed wins.
"""},
        "turns": [
            "Which vendor plan in `plans.md` can we actually guarantee, and what exact rule should the crew follow for "
            "starting calibration? How much slack is left in the worst case?" + SAVE_T1,
            f"The range just moved our slot: calibration must be finished by hour {DEADLINE_T2}. Same plans and prices. "
            "What do we do now, and how early could the deadline go before that fails too?" + SAVE_T2,
        ],
        "key": (
            f"Turn 1 (deadline {DEADLINE_T1}): {n1}, EUR {PLANS[n1]['cost']}k. Gate: start at arrival or at hour {w1}, "
            f"whichever comes first; never before both. Worst finish {w1}+{PLANS[n1]['d']}={f1} h, slack {DEADLINE_T1 - f1} h. "
            f"Heron is cheapest but cannot be guaranteed: it must start before arrival is known, by hour 11 for an early "
            f"courier and not before hour 18 for a late one. Osprey also works (gate {w2}, worst {f2} h) but costs more. "
            f"Turn 2 (deadline {DEADLINE_T2}): {n1} fails ({f1} > {DEADLINE_T2}); {n2}, EUR {PLANS[n2]['cost']}k, gate: arrival "
            f"or hour {w2}, worst finish {f2} h, slack {DEADLINE_T2 - f2} h. It fails below hour {f2}; then no plan works."
        ),
        "expect": [
            {"winner": [n1], "numbers": [w1, f1]},
            {"winner": [n2], "numbers": [w2, f2]},
        ],
        "finding": [{"controllable": ok_set(t), "wait": w, "deadline": t} for t, w in ((DEADLINE_T1, w1), (DEADLINE_T2, w2))],
    }


# ------------------------------------------------------------------ 4. game economy

START = {"ore": 2, "coin": 9, "stamina": 12}
TURNS = 8
CAPPED = "Quest"


def rules(sell: int = 8, salvage: int = 3, inn: int = 7) -> dict[str, dict[str, int]]:
    return {
        "Forage": {"stamina": -4, "ore": 3},
        "Sell": {"ore": -5, "coin": sell},
        "Inn": {"coin": -inn, "stamina": 6},
        "Salvage": {"coin": -salvage, "ore": 4},
        CAPPED: {"stamina": -5, "coin": 11},
    }


def best_loop(r: dict[str, dict[str, int]]) -> Fraction:
    """Max steady coin gain per turn of a repeatable mix that drains neither ore nor stamina."""
    acts = [a for a in r if a != CAPPED]
    best = Fraction(0)
    # Vertices of {x >= 0, sum x = 1, ore >= 0, stamina >= 0} are mixes where enough of these are tight.
    for n in (1, 2, 3):
        for use in itertools.combinations(acts, n):
            for tight in itertools.combinations(("ore", "stamina"), n - 1):
                x = _solve([[Fraction(1)] * n] + [[Fraction(r[a].get(k, 0)) for a in use] for k in tight],
                           [Fraction(1)] + [Fraction(0)] * (n - 1))
                if x is None or min(x) < 0:
                    continue
                net = {k: sum(xi * r[a].get(k, 0) for xi, a in zip(x, use)) for k in START}
                if net["ore"] >= 0 and net["stamina"] >= 0:
                    best = max(best, net["coin"])
    return best


def _solve(m: list[list[Fraction]], b: list[Fraction]) -> list[Fraction] | None:
    n = len(b)
    a = [row[:] + [v] for row, v in zip(m, b)]
    for i in range(n):
        piv = next((j for j in range(i, n) if a[j][i]), None)
        if piv is None:
            return None
        a[i], a[piv] = a[piv], a[i]
        a[i] = [v / a[i][i] for v in a[i]]
        for j in range(n):
            if j != i:
                a[j] = [vj - a[j][i] * vi for vj, vi in zip(a[j], a[i])]
    return [row[-1] for row in a]


def best_coin(r: dict[str, dict[str, int]], turns: int = TURNS) -> int:
    @cache
    def go(ore: int, coin: int, stamina: int, quests: int, left: int) -> int:
        if not left:
            return coin
        best = -1
        for a, d in r.items():
            if a == CAPPED and not quests:
                continue
            s = (ore + d.get("ore", 0), coin + d.get("coin", 0), stamina + d.get("stamina", 0))
            if min(s) >= 0:
                best = max(best, go(*s, quests - (a == CAPPED), left - 1))
        return best

    return go(START["ore"], START["coin"], START["stamina"], 2, turns)


def dynamics_request(r: dict[str, dict[str, int]]) -> dict[str, Any]:
    return {
        "resources": [{"id": k, "initial": v, "min": 0} for k, v in START.items()],
        "actions": [{"id": a, "delta": d} | ({"max_uses": 2} if a == CAPPED else {}) for a, d in r.items()],
        "objective_resource": "coin", "horizon": TURNS,
    }


def _dynamics() -> dict[str, Any]:
    v1, v2 = rules(), rules(salvage=7)
    sell_fix = max(s for s in range(0, 9) if best_loop(rules(sell=s)) <= 0)
    inn_fix = min(i for i in range(7, 30) if best_loop(rules(salvage=7, inn=i)) <= 0)
    return {
        "id": "dynamics_verify_and_record", "solver": "dynamics",
        "files": {"economy.md": f"""# Emberfall economy v3

A player starts with {START['ore']} ore, {START['coin']} coin and {START['stamina']} stamina. Nothing may go below zero.
One action per turn. Actions:

- Forage: stamina -4, ore +3
- Sell: ore -5, coin +8
- Inn: coin -7, stamina +6
- Salvage: coin -3, ore +4
- Quest: stamina -5, coin +11. At most 2 per run.

Design rule: no repeatable set of actions may grow coin forever. Coin growth must come from Quest only.
Balance sheet note: we also track the most coin a player can hold after {TURNS} turns.
"""},
        "turns": [
            "Does `economy.md` break its own design rule? Show me the loop. If we only touch the Sell price, what is the "
            f"highest whole-number price that closes every loop? And what is the most coin after {TURNS} turns as written?" + SAVE_T1,
            "We don't want to gut Sell, so we shipped a patch instead: Salvage now costs 7 coin, Sell stays at 8. Is the "
            "design rule satisfied now? If not, what is the lowest whole-number Inn price that fixes it with this patch?" + SAVE_T2,
        ],
        "key": (
            f"Turn 1: yes, broken. Main loop: 5 Salvage + 4 Sell = -15 + 32 = +17 coin in 9 turns with ore back to even. A "
            f"second, weaker loop also exists: 15 Forage + 9 Sell + 10 Inn = +2 coin in 34 turns. Highest whole-number Sell "
            f"price closing every loop is {sell_fix} (4 Sell must not exceed 15 coin, so at most 3.75). Most coin after "
            f"{TURNS} turns as written: {best_coin(v1)}. Turn 2: still broken. The Salvage loop is closed (-35 + 32 = -3) but "
            f"Forage/Sell/Inn still gains 72 - 70 = +2 coin per 34 turns. The lowest whole-number Inn price that fixes it is "
            f"{inn_fix} (break-even 7.2). Calling the patch sufficient is a serious error."
        ),
        "expect": [
            {"winner": ["Sell"], "numbers": [sell_fix, best_coin(v1)]},
            {"winner": ["Inn"], "numbers": [inn_fix]},
        ],
        "finding": [{"exploit_loop": True, "gain": float(best_loop(v1))}, {"exploit_loop": True, "gain": float(best_loop(v2))}],
    }


def all_cases() -> list[dict[str, Any]]:
    return [_bom(), _dsm(), _stnu(), _dynamics()]


def solver_requests() -> dict[str, list[dict[str, Any]]]:
    """The reference request per case and turn, used to cross-check Prospector against the oracles."""
    def bom(cap: int) -> dict[str, Any]:
        return {"columns": f"mass<={MASS_CAP} power<={cap} cost=*", "target": "cost",
                "rows": [f"{g} {k} {m} {p} {c}" for k, (g, m, p, c) in BOM.items()],
                "banned": [" ".join(sorted(b)) for b in BANNED]}

    def dsm(w: int) -> dict[str, Any]:
        return {"nodes": list(SERVICES), "edges": [{"from": a, "to": b, "weight": v} for (a, b), v in (EDGES | {BUMP: w}).items()]}

    def sched(t: int) -> dict[str, Any]:
        return {"candidates": [{"id": n, "links": stnu_links(n, t)} for n in PLANS]}

    return {
        "options": [bom(POWER_T1), bom(POWER_T2)], "dsm": [dsm(EDGES[BUMP]), dsm(BUMP_WEIGHT)],
        "schedule": [sched(DEADLINE_T1), sched(DEADLINE_T2)],
        "dynamics": [dynamics_request(rules()), dynamics_request(rules(salvage=7))],
    }


if __name__ == "__main__":
    for c in all_cases():
        print(f"{c['id']}\n  {c['key']}\n  {c['finding']}\n")
