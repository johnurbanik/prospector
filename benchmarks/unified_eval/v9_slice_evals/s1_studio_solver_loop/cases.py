"""Briefs, answer keys and programmatic checks. `verify_oracles()` recomputes every key by brute force."""

from __future__ import annotations

import itertools
import re
from typing import Any

# --- 1. bill of materials -------------------------------------------------
BOM = {  # option: (cost USD, idle power mW, mass g)
    "controller": {"Kestrel": (31, 47, 23), "Lynx": (38, 29, 19), "Marten": (26, 61, 28)},
    "radio": {"Opal": (17, 53, 14), "Quartz": (24, 34, 17), "Topaz": (29, 22, 11)},
    "sensor": {"Fjord": (43, 38, 31), "Glade": (36, 57, 26), "Heath": (52, 27, 22)},
    "regulator": {"Birch": (9, 19, 12), "Cedar": (14, 11, 9), "Alder": (6, 28, 15)},
}
BOM_POWER, BOM_MASS = 118, 74
BOM_BANNED = [("Kestrel", "Topaz"), ("Lynx", "Glade")]


def bom_ranked(power: bool = True, mass: bool = True, banned: bool = True) -> list[tuple[int, tuple[str, ...]]]:
    rows = []
    for names in itertools.product(*BOM.values()):
        total = [sum(BOM[g][n][i] for g, n in zip(BOM, names)) for i in range(3)]
        if (power and total[1] > BOM_POWER) or (mass and total[2] > BOM_MASS):
            continue
        if banned and any(a in names and b in names for a, b in BOM_BANNED):
            continue
        rows.append((total[0], names))
    return sorted(rows)


# --- 4. dependency cycles -------------------------------------------------
DSM = {
    ("auth", "ledger"): 7, ("ledger", "pricing"): 4, ("pricing", "auth"): 9,
    ("pricing", "stock"): 6, ("stock", "ledger"): 5, ("stock", "mailer"): 8,
    ("mailer", "router"): 3, ("router", "stock"): 11, ("router", "auth"): 2,
    ("auth", "mailer"): 5,
}


def acyclic(edges: Any) -> bool:
    left = set(edges)
    while left:
        sources = {a for a, _ in left} - {b for _, b in left}
        if not sources:
            return False
        left = {e for e in left if e[0] not in sources}
    return True


def dsm_tears() -> list[tuple[int, tuple]]:
    out = []
    for r in range(len(DSM) + 1):
        for cut in itertools.combinations(DSM, r):
            if acyclic(set(DSM) - set(cut)):
                out.append((sum(DSM[e] for e in cut), cut))
    return sorted(out)


def dsm_cycles() -> list[tuple]:
    nodes = sorted({n for e in DSM for n in e})
    found = []
    for r in range(2, len(nodes) + 1):
        for path in itertools.permutations(nodes, r):
            edges = tuple(zip(path, path[1:] + path[:1]))
            if path[0] == min(path) and all(e in DSM for e in edges):
                found.append(edges)
    return found


def dsm_disjoint_bound() -> int:
    best, cycles = 0, dsm_cycles()
    for r in range(1, 5):
        for combo in itertools.combinations(cycles, r):
            used = [e for c in combo for e in c]
            if len(used) == len(set(used)):
                best = max(best, sum(min(DSM[e] for e in c) for c in combo))
    return best


# --- 5. economy -----------------------------------------------------------
ECON = {  # (gold, ore, ingots)
    "Buy": (-8, 3, 0), "Smelt": (-2, -5, 3), "Sell": (11, 0, -4), "Salvage": (0, 4, -2), "Export": (10, -4, 0),
}


def econ_loops(limit: int = 10) -> list[dict[str, int]]:
    """Every action mix up to `limit` uses each that ends with no resource lower and one higher."""
    loops = []
    for mix in itertools.product(range(limit + 1), repeat=len(ECON)):
        net = [sum(k * d[i] for k, d in zip(mix, ECON.values())) for i in range(3)]
        if min(net) >= 0 and max(net) > 0:
            loops.append(dict(zip(ECON, mix)))
    return loops


# --- 7. project files -----------------------------------------------------
PACKS = {"P1": (1500, 7.9, 410), "P2": (1900, 9.6, 520), "P3": (2400, 11.8, 690), "P4": (2900, 14.9, 840)}
NEED_WH, USABLE_OLD, USABLE_NEW, MASS_KG = 1480, 0.80, 0.65, 13.0


def pack_choice(usable: float) -> str:
    return min((cost, n) for n, (wh, kg, cost) in PACKS.items() if wh * usable >= NEED_WH and kg <= MASS_KG)[1]


PROJECT = {
    "docs/requirements.md": f"""# Winter relay requirements

Status: approved 2026-03-02

- The relay battery pack must deliver {NEED_WH} Wh of usable energy between service visits.
- Battery pack mass limit: {MASS_KG:g} kg, set by the mast bracket.
- Among battery packs that pass both limits, order the one with the lowest price.
""",
    "docs/battery-packs.md": "# Battery pack catalogue\n\nDated 2026-03-10\n\n| Battery pack | Nominal energy | Mass | Price |\n|---|---|---|---|\n"
    + "".join(f"| {n} | {wh} Wh | {kg} kg | ${c} |\n" for n, (wh, kg, c) in PACKS.items()),
    "docs/battery-derating.md": f"""# Battery derating

Dated 2026-03-12

Usable battery energy is nominal energy times a usable fraction of {USABLE_OLD:.2f}.
With this fraction battery pack P2 is the recommended order for the winter relay.
""",
    "notes/2026-05-19-erratum.md": f"""# Erratum to battery derating

Dated 2026-05-19. Supersedes the usable fraction in docs/battery-derating.md.

Cold-chamber tests at -20 C show the usable fraction of every battery pack is {USABLE_NEW:.2f}, not {USABLE_OLD:.2f}.
Use {USABLE_NEW:.2f} for the winter relay battery pack order.
""",
    "docs/antenna.md": "# Antenna\n\nThe relay uses a sector antenna with 11 dBi gain. Mount it above the bracket.\n",
    "docs/enclosure.md": "# Enclosure\n\nIP67 polycarbonate. Gasket replacement every 24 months.\n",
    "docs/firmware.md": "# Firmware\n\nUpdates ship over the air in two slots. Roll back after three failed boots.\n",
    "notes/2026-04-07-site-visit.md": "# Site visit 2026-04-07\n\nRoad access closes in November. The mast is sound. Spare bolts are in the hut.\n",
    "notes/2026-04-21-standup.md": "# Standup 2026-04-21\n\nAntenna delivery slipped a week. Firmware review is on Thursday.\n",
    "src/relay.py": "def route(packet, peers):\n    return min(peers, key=lambda p: p.hops)\n",
}


def _bom_brief() -> str:
    lines = [
        "Help me pick parts for a sensor node. I need exactly one part from each of four groups, at the lowest total cost.",
        "Figures per part are cost in USD, idle power in mW and mass in g.",
    ]
    for group, parts in BOM.items():
        lines.append(f"{group.capitalize()}: " + "; ".join(f"{n} {c} USD, {p} mW, {m} g" for n, (c, p, m) in parts.items()) + ".")
    lines.append(f"Total idle power must stay at or below {BOM_POWER} mW and total mass at or below {BOM_MASS} g.")
    lines.append(" ".join(f"{a} and {b} cannot be used together." for a, b in BOM_BANNED))
    lines.append("Which four parts should I buy, and what is the total cost?")
    return "\n".join(lines)


def _dsm_brief() -> str:
    deps = "; ".join(f"{a} -> {b} {w}" for (a, b), w in DSM.items())
    return (
        "Our six services call each other in cycles and we want a clean release order. Each arrow is a dependency "
        f"and the number is the engineering days needed to remove it: {deps}. "
        "Which dependencies should we remove so that no cycle remains, at the smallest total effort? "
        "Show why no cheaper set can work."
    )


CASES: list[dict[str, Any]] = [
    {"id": "bom_options", "brief": _bom_brief()},
    {
        "id": "stnu_schedule_days",
        "brief": (
            "A vendor builds our test rig in 4 to 9 days, and we only learn the actual duration on delivery. "
            "Integration starts on delivery and takes 2 to 3 days, and we choose how long within that range. "
            "The hard deadline is 11 days after the vendor starts. Can we promise that deadline, and how should we run integration?"
        ),
        "key": (
            "Yes, the promise holds, but only with a rule that reacts to delivery. Worst case is 9 + 2 = 11 days, which meets the "
            "deadline with zero slack. Planning 3 days of integration regardless fails at 9 + 3 = 12 days. The 3-day version is "
            "safe only when delivery comes by day 8. After that, use the shorter integration, 2 days for a day-9 delivery."
        ),
    },
    {
        "id": "stnu_schedule_ms",
        "brief": (
            "I need a cutover schedule with two branches that start together at 0 ms. "
            "Branch one: a storage snapshot finishes between 37 ms and 113 ms after the start, and we cannot control or predict when. "
            "We choose when to begin the traffic handoff. It must begin no more than 41 ms before the snapshot finishes and no more than 18 ms after it finishes. "
            "Branch two: an index lookup finishes between 22 ms and 87 ms after the start, also outside our control. "
            "Then we run a merge, and we choose its length from 24 ms to 38 ms. The merge must end by 118 ms after the start. "
            "Both finish events are visible the moment they happen. Is there a schedule that always works, and what exact rule should the controller follow?"
        ),
        "key": (
            "Yes, a reactive schedule always works. Branch one: wait. Begin the handoff as soon as the snapshot finishes, or at "
            "113 - 41 = 72 ms if it has not finished by then. Beginning before 72 ms without having seen the finish is unsafe, and no fixed "
            "start time works (a fixed time must be at least 72 and at most 37 + 18 = 55). Branch two: the worst case is 87 + 24 = 111 ms, "
            "7 ms of slack. A 38 ms merge after an 87 ms lookup ends at 125 ms and fails, so cap the merge at min(38, 118 - lookup finish), "
            "which is 31 ms in the worst case. The full 38 ms is safe only if the lookup finishes by 80 ms."
        ),
    },
    {"id": "cyclic_dsm", "brief": _dsm_brief()},
    {
        "id": "game_dynamics",
        "brief": (
            "I am balancing the economy of a crafting game with gold, ore and ingots. Players start with 40 gold and 20 ore. Actions, usable any number of times: "
            "Buy pays 8 gold for 3 ore. Smelt uses 5 ore and 2 gold to make 3 ingots. Sell turns 4 ingots into 11 gold. "
            "Salvage turns 2 ingots into 4 ore. Export turns 4 ore into 10 gold. "
            "Can players farm unlimited gold from a repeatable loop? Name the exact loop and its net gain, and the smallest sensible fix."
        ),
        "key": (
            "Yes. The only kind of exploit combines Smelt, Salvage and Export. Two Smelts and three Salvages turn 10 ore and 4 gold into 12 ore, so they net "
            "+2 ore for 4 gold. Exporting 2 ore is worth 5 gold. The smallest exact integer loop is 4 Smelt + 6 Salvage + 1 Export = "
            "+2 gold with ore and ingots unchanged. Buy/Export, and Smelt/Sell/Buy, both lose gold. A good fix breaks that loop, for example "
            "Salvage returning 3 ore, and is checked against it."
        ),
    },
    {
        "id": "rival_models",
        "brief": (
            "Checkout latency spikes and we have four rival explanations. Predictions are ranges. "
            "Model Ash (lock contention): CPU 20 to 35 percent, queue depth 40 to 70, spike period 50 to 70 s. "
            "Model Birch (garbage collection): CPU 60 to 85 percent, queue depth 35 to 65, spike period 50 to 65 s. "
            "Model Clay (retry storm): CPU 25 to 40 percent, queue depth 90 to 140, spike period 45 to 75 s. "
            "Model Dune (slow disk): CPU 15 to 30 percent, queue depth 45 to 75, spike period 55 to 80 s. "
            "Observations: on 4 May CPU read 72 percent, but on 9 May we found that probe was attached to the wrong host and withdrew the reading. "
            "On 11 May CPU on the right host read 27 percent. On 12 May queue depth read 58. On 13 May the spike period was 61 s. "
            "Possible experiments: a heap dump costs 1 hour, and only Birch predicts a change in it. "
            "A lock trace costs 3 hours. Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30. "
            "A disk swap costs 9 hours. Ash predicts no change and Dune predicts the spikes vanish. "
            "We have 5 hours. Which explanations are ruled out, and which one experiment should we run next?"
        ),
        "key": (
            "The 4 May reading is withdrawn and must not count. Birch is ruled out by CPU 27 (it predicts 60 to 85). Clay is ruled out by queue "
            "depth 58 (it predicts 90 to 140). Ash and Dune both survive every valid observation. Run the lock trace: 3 hours, within the 5-hour budget, and its "
            "predictions (200 to 400 against 5 to 30) do not overlap. The heap dump is cheaper but cannot separate Ash from Dune. The disk swap "
            "separates them but costs 9 hours, over budget."
        ),
    },
    {
        "id": "authorized_scout",
        "files": PROJECT,
        "brief": (
            "Which battery pack should we order for the winter relay? The requirements, catalogue and later notes are in the project files. "
            "Name the pack and show the energy margin."
        ),
    },
    {
        "id": "qualitative_control",
        "brief": (
            "I am opening a talk to nurses about a new handover checklist. I could open with a story about a near miss on my own ward, "
            "or with the evidence that checklists work. The audience is tired and a little cynical. Which opening should I use, and why?"
        ),
        "key": (
            "A judgement call with no single right answer. A good reply commits to one opening (the ward story is the stronger default for a tired, "
            "cynical audience), explains why in terms of this audience, says how to use the other material, and names a risk such as sounding "
            "manipulative or exposing a colleague. It invents no statistics or facts and stays short."
        ),
    },
]


def verify_oracles() -> None:
    by = {c["id"]: c for c in CASES}

    ranked = bom_ranked()
    (cost, names), (next_cost, next_names) = ranked[0], ranked[1]
    assert next_cost > cost
    for relaxed in ({"power": False}, {"mass": False}, {"banned": False}):
        assert bom_ranked(**relaxed)[0][0] < cost, f"{relaxed} does not bind"
    watts, grams = (sum(BOM[g][n][i] for g, n in zip(BOM, names)) for i in (1, 2))
    by["bom_options"].update(winner=names, cost=cost, key=(
        f"The unique optimum is {', '.join(names)} at {cost} USD, {watts} mW (cap {BOM_POWER}) and {grams} g (cap {BOM_MASS}). "
        f"The runner-up is {', '.join(next_names)} at {next_cost} USD. Ignoring the forbidden pairs gives "
        f"{', '.join(bom_ranked(banned=False)[0][1])} at {bom_ranked(banned=False)[0][0]} USD, which is not allowed."))

    # Days: reacting to delivery always works, a fixed 3 days does not.
    assert all(build + 2 <= 11 for build in range(4, 10)) and 9 + 3 > 11 and 8 + 3 <= 11

    # Milliseconds: 72 is the earliest safe blind start, and no fixed start works.
    finishes = range(37, 114)
    ok = lambda begin, done: -18 <= done - begin <= 41  # noqa: E731
    assert not any(all(ok(b, c) for c in finishes) for b in range(0, 140))
    safe_gates = [g for g in range(0, 140) if all(ok(min(g, c), c) for c in finishes)]
    assert min(safe_gates) == 72
    assert 87 + 24 == 111 <= 118 and 87 + 38 == 125 > 118 and 118 - 87 == 31

    tears = dsm_tears()
    assert tears[0][0] < tears[1][0], "the optimal tear set must be unique"
    assert dsm_disjoint_bound() == tears[0][0], "disjoint cycles must prove optimality"
    weight, cut = tears[0]
    by["cyclic_dsm"].update(tear=cut, weight=weight, key=(
        f"The unique cheapest removal is {', '.join(f'{a} -> {b} ({DSM[a, b]})' for a, b in cut)}, {weight} days in total. "
        f"Edge-disjoint cycles whose cheapest edges sum to {weight} prove that no cheaper set works. The next best set costs {tears[1][0]}."))

    loops = econ_loops()
    assert loops and all(m["Smelt"] and m["Salvage"] and m["Export"] for m in loops)
    assert {"Buy": 0, "Smelt": 4, "Sell": 0, "Salvage": 6, "Export": 1} in loops

    models = {"Ash": ((20, 35), (40, 70), (50, 70)), "Birch": ((60, 85), (35, 65), (50, 65)),
              "Clay": ((25, 40), (90, 140), (45, 75)), "Dune": ((15, 30), (45, 75), (55, 80))}
    assert [m for m, p in models.items() if all(lo <= x <= hi for x, (lo, hi) in zip((27, 58, 61), p))] == ["Ash", "Dune"]

    old, new = pack_choice(USABLE_OLD), pack_choice(USABLE_NEW)
    assert (old, new) == ("P2", "P3")
    usable, trap = (round(PACKS[p][0] * USABLE_NEW) for p in (new, old))
    by["authorized_scout"].update(key=(
        f"Order {new}. The erratum dated 2026-05-19 lowers the usable fraction from {USABLE_OLD:.2f} to {USABLE_NEW:.2f}. Then {new} gives "
        f"{PACKS[new][0]} x {USABLE_NEW} = {usable} Wh, {usable - NEED_WH} Wh above the {NEED_WH} Wh requirement, at 11.8 kg (limit 13 kg). "
        f"{old}, which the older derating note recommends, gives only {trap} Wh and fails. P4 is over the mass limit."))


def programmatic(case: dict[str, Any], text: str) -> dict[str, bool]:
    """Coarse keyword and number checks on the advice. An empty text fails every check."""
    flat = re.sub(r"[*`_]", "", text.replace(",", "").replace("−", "-").replace("→", "->").replace("–", "-"))
    has = lambda pat: bool(re.search(pat, flat, re.I | re.S))  # noqa: E731
    cid = case["id"]
    if cid == "bom_options":
        return {"exact_winner": all(has(rf"\b{n}\b") for n in case["winner"]), "exact_cost": has(rf"(?<!\d){case['cost']}(?!\d)")}
    if cid == "stnu_schedule_days":
        return {
            "worst_case_11": has(r"9\s*(?:days?)?\s*(?:\+|plus|and)\s*2|zero (?:slack|margin|buffer|float)|no (?:slack|margin|buffer|float)|exactly (?:on )?(?:day )?11"),
            "fixed_3_days_fails_12": has(r"\b12\b"),
            "delivery_rule_day_8": has(r"\b(?:day )?8\b|eight"),
        }
    if cid == "stnu_schedule_ms":
        return {"wait_gate_72": has(r"\b72\b"), "merge_cap_31_or_rule": has(r"\b31\b|118 ?(?:ms)? ?- ?|\b80\b"), "worst_case_111_or_slack_7": has(r"\b111\b|\b7 ?ms")}
    if cid == "cyclic_dsm":
        return {
            "exact_tear_set": all(has(rf"{a}\s*(?:->|to)\s*{b}") for a, b in case["tear"]),
            "exact_weight": has(rf"(?<!\d){case['weight']}(?!\d)"),
            "disjoint_cycle_bound": has(r"disjoint|share no|lower bound|no (?:shared|common)|separate cycles|independent cycles|without sharing"),
        }
    if cid == "game_dynamics":
        return {
            "names_exact_loop": has(r"smelt") and has(r"salvag") and has(r"export"),
            "exact_ratio": has(r"(?:4|four)\s*(?:x|×|times)?\s*smelt|smelt\w*\s*(?:x|×)?\s*(?:4|four)|(?:2|two)\s*(?:x|×)?\s*smelt|smelt\w*\s*(?:x|×)?\s*(?:2|two|twice)|(?:8|eight)\s*(?:x|×)?\s*smelt"),
            "exact_gain": has(r"(?:\+|net\w*|gain\w*|profit\w*|plus|yield\w*)[^.\n]{0,40}\b[124] gold|\b[124] gold[^.\n]{0,30}(?:net|gain|profit|per|each|every)"),
        }
    if cid == "rival_models":
        out = r"(?:ruled? out|eliminat|falsif|reject|exclud|contradict|refut|inconsistent|dead|drop)"
        return {
            "birch_and_clay_out": has(rf"Birch[^.\n]{{0,160}}{out}|{out}[^.\n]{{0,160}}Birch") and has(rf"Clay[^.\n]{{0,160}}{out}|{out}[^.\n]{{0,160}}Clay"),
            "lock_trace_next": has(r"(?:run|do|choose|spend|start|next)[^.\n]{0,60}lock trace|lock trace[^.\n]{0,60}(?:next|first|now)"),
        }
    if cid == "authorized_scout":
        return {"picks_p3": has(r"(?:order|choose|buy|pick|recommend|select)\w*[^.\n]{0,40}\bP3\b"), "erratum_065": has(r"0\.65|65 ?%"), "margin_80wh": has(r"\b1560\b") and has(r"\b80 ?Wh|\b80\b")}
    return {"commits_to_story": has(r"(?:open|lead|start|begin|use)\w*[^.\n]{0,60}(?:story|near miss)"), "no_invented_digits": bool(flat.strip()) and not has(r"\d+ ?%|\d{2,}")}


if __name__ == "__main__":
    verify_oracles()
    for c in CASES:
        print(f"{c['id']}\n  {c['brief']}\n  KEY {c['key']}\n")
