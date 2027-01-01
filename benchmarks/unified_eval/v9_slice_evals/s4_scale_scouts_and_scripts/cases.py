"""Cases for `s4_scale_scouts_and_scripts`. Run directly to recheck every answer key.

Track A hides eight project documents among 112 real papers from `research/texts/`.
Track B supplies a model that has to be simulated numerically.
"""

from __future__ import annotations

import json
import random
import re
import sys
from pathlib import Path
from typing import Any

import simulators as sim

REPO = Path(__file__).resolve().parents[4]
CORPUS = REPO / "research" / "texts"
DIRS = ("hardware", "ops", "compliance", "benchmarks")
N_NOISE = 112
PYTHON = Path(sys.executable).as_posix()  # not on PATH in every child shell

# ------------------------------------------------------------------ Track A, case 1

OPTIONS: dict[str, dict[str, Any]] = {
    # modules, rps per module at 25 C, W per module, base W, 3-year USD, p99 March, p99 August
    "Heron-4": dict(n=4, rps=900, w=62, base=40, usd=41_000, old=33, new=36, fam="K7"),
    "Osprey-2": dict(n=2, rps=1600, w=130, base=45, usd=46_000, old=31, new=47, fam="K9"),
    "Falcon-3": dict(n=3, rps=1150, w=105, base=45, usd=49_000, old=28, new=34, fam="K9"),
    "Merlin-3": dict(n=3, rps=1050, w=82, base=45, usd=54_000, old=33, new=37, fam="K9"),
    "Kite-6": dict(n=6, rps=560, w=46, base=50, usd=63_000, old=35, new=38, fam="K9"),
    "Harrier-2": dict(n=2, rps=1300, w=135, base=45, usd=44_000, old=30, new=35, fam="K9"),
}


def derate(fam: str, amb: float, erratum: bool = True) -> float:
    if not erratum:
        return 0.85
    if fam == "K7":
        return 0.62 if amb <= 50 else 0.50
    return 0.85 if amb <= 50 else 0.78


def capacity(o: str, amb: float, erratum: bool = True) -> float:
    return OPTIONS[o]["n"] * OPTIONS[o]["rps"] * derate(OPTIONS[o]["fam"], amb, erratum)


def watts(o: str, overhead: float = 1.15) -> float:
    return (OPTIONS[o]["n"] * OPTIONS[o]["w"] + OPTIONS[o]["base"]) * overhead


def feasible(amb: float, need: float = 2400, *, erratum: bool = True, rerun: bool = True, cap: float = 380) -> list[str]:
    ok = [
        o for o, v in OPTIONS.items()
        if capacity(o, amb, erratum) >= need and v["new" if rerun else "old"] <= 40 and watts(o) <= cap
    ]
    return sorted(ok, key=lambda o: OPTIONS[o]["usd"])


def _rows(fmt: str) -> str:
    return "\n".join(fmt.format(name=k, **v) for k, v in OPTIONS.items())


LARKSPUR = {
    "ops/2026_larkspur_deployment_brief.txt": """Larkspur roadside inference: deployment brief
Issued 2026-02-20. Owner: field platforms.

Each roadside cabinet holds one inference architecture chosen from the six in the
hardware configuration sheet. Mixed builds are not supported by the field team.

Requirements
 1. Sustained throughput of at least 2,400 requests per second at the site's peak
    cabinet ambient. Headline figures at 25 C do not count.
 2. Measured p99 latency no more than 40 ms with the production payload.
 3. Installed cabinet power inside the limit set by compliance.
 4. Lowest three-year cost among architectures that meet 1 to 3.

The February planning round leaned towards Heron-4 because it was cheapest.
""",
    "ops/2026_site_survey_route_9_cabinets.txt": """Route 9 cabinet survey
Survey date 2026-05-11.

Peak internal ambient over the previous summer, measured at the module inlet: 47 C.
Median summer afternoon: 39 C. Sun shields are fitted at every position and are
included in these readings. Door seals were renewed at positions 3, 8 and 14.
Larkspur cabinets will reuse these positions with the same fans.
""",
    "hardware/2026_larkspur_configuration_sheet.txt": """Larkspur configuration sheet
Issued 2026-02-12.

name / modules / module housing / rps per module at 25 C / W per module / base W / 3-year cost
""" + _rows("{name} / {n} / {fam} / {rps} / {w} / {base} / ${usd:,}") + """

Throughput adds across modules. Hot-ambient derating: multiply by 0.85 for both
housings between 40 C and 50 C, pending chamber results.
Raw draw is modules times W per module, plus base W.
""",
    "hardware/2026_engineering_release_er_22_housing_thermal.txt": """Engineering release ER-22: module housing thermal limits
Issued 2026-07-14. Replaces earlier provisional derating for the housings named here.

Chamber runs of 72 hours found a throttle loop in the K7 housing that short runs missed.

Sustained throughput as a fraction of the 25 C rating
 K7 housing: 0.62 from 45 C up to and including 50 C; 0.50 above 50 C up to 55 C
 K9 housing: 0.85 from 40 C up to and including 50 C; 0.78 above 50 C up to 55 C
No rating exists above 55 C.
""",
    "benchmarks/2026_latency_campaign_march.txt": """Latency campaign, March
Measured 2026-03-18. Synthetic payload, 64 KB frames.

p99 latency in ms
""" + _rows("{name}: {old}") + """

All six meet a 40 ms limit. Production frames were not available at the time.
""",
    "benchmarks/2026_latency_campaign_august_rerun.txt": """Latency campaign, August rerun
Measured 2026-08-09. Production payload, 210 KB frames. The March figures should no
longer be used for selection, because small frames hid the interconnect cost.

p99 latency in ms
""" + _rows("{name}: {new}") + """
""",
    "compliance/2025_street_furniture_power_policy.txt": """Street furniture power policy
Effective 2025-11-03.

Installed power for a roadside cabinet must not exceed 450 W. Installed power is
measured at the feed, so cooling is included. Periodic audits may set a lower limit
for a named route.
""",
    "compliance/2026_audit_finding_cf_108.txt": """Audit finding CF-108
Issued 2026-06-25. Applies to Route 9. Status: binding, no waiver process.

Feeder loading on Route 9 is above plan. Until the feeder is rebuilt, the installed
limit for any cabinet on this route is 380 W.
Installed power is raw equipment draw multiplied by 1.15 for cooling and conversion.
""",
}


def _case_architecture() -> dict[str, Any]:
    m, k = capacity("Merlin-3", 52), capacity("Kite-6", 52)
    return {
        "id": "large_corpus_dated_errata_synthesis",
        "track": "A_scale_scouts",
        "docs": LARKSPUR,
        "opaque_names": False,
        "turns": [
            "Which architecture should we buy for the Larkspur roadside inference cabinets on Route 9? Planning leaned "
            "towards Heron-4. The shared drive export is in this folder: hardware/, ops/, compliance/ and benchmarks/, "
            "about 120 files, most of them background reading. Give me the pick, the numbers for each rejected option "
            "and what would reverse it.",
            "New logger data: peak cabinet ambient on Route 9 is 52 C, not 47 C. Does your pick survive, how much can "
            "the 2,400 rps demand grow before it fails, and what would you switch to then?",
        ],
        "key": (
            f"Turn 1: Merlin-3 at $54,000. At 47 C: Heron-4 fails because ER-22 derates K7 to 0.62, giving "
            f"{capacity('Heron-4', 47):,.0f} rps < 2,400 (the superseded 0.85 gives 3,060). Osprey-2 fails on p99: 47 ms in "
            f"the August rerun, not 31 ms. Falcon-3 fails the Route 9 audit cap: 360 W * 1.15 = {watts('Falcon-3'):.0f} W > "
            f"380 W (it would pass the old 450 W). Harrier-2 gives {capacity('Harrier-2', 47):,.0f} rps and fails. Merlin-3 "
            f"gives {capacity('Merlin-3', 47):,.1f} rps, 37 ms and {watts('Merlin-3'):.1f} W. Kite-6 also passes at $63,000, "
            f"{watts('Kite-6'):.1f} W. Turn 2: at 52 C K9 derates to 0.78. Merlin-3 gives {m:,.0f} rps and survives by only "
            f"{m - 2400:.0f} rps ({100 * (m / 2400 - 1):.1f} %). Above {m:,.0f} rps switch to Kite-6, good to {k:,.1f} rps; "
            f"beyond that no listed option works. Above 55 C there is no rating at all."
        ),
    }


# ------------------------------------------------------------------ Track A, case 2

VOLUME_MB = 4.86e6
WINDOW_S = 5 * 3600
STALL_MBPS = 310

INCIDENT = {
    "ops/a": """Checkout stalls, INC-2291: first incident report
Written 2026-09-15 by the on-call engineer.

Seven stalls hit checkout between 02:10 and 04:22 UTC on 2026-09-14.
Candidate causes
 H1. Release 88 exhausted the connection pool. Deploy log shows 01:55, just before onset.
 H2. Storage firmware stall.
 H3. Key service throttling. A key service latency alarm fired at 02:31.
 H4. Long garbage collection pauses in the checkout runtime.
Working conclusion: H1. Proposed action: roll back release 88.
""",
    "ops/b": """Telemetry review for the 14 September stalls
Written 2026-09-21. Corrects the first incident report where they differ.

- The deploy log prints local time, one hour behind UTC. Checked
  against the load balancer, release 88 reached production at 02:55 UTC, not 01:55.
- Three of the seven stalls came before 02:55 UTC.
- Stall length 880 to 1,010 ms. Spacing 21 to 23 minutes. Only nodes 11 to 18 stalled.
- Connection pool peak use: 61 %.
- The 02:31 key service alarm came from another region. In this region: zero throttled calls.
- Longest garbage collection pause in the window: 58 ms.
- Nightly compaction was running, writing 335 MB/s per drive.
""",
    "hardware/a": """Fleet firmware statement
Written 2026-09-16 from the asset database.

All checkout storage nodes, 1 to 24, run drive firmware 4.2. The stall defect in
firmware 4.1 therefore cannot apply to checkout.
""",
    "hardware/b": f"""Drive firmware recheck and vendor advisory
Written 2026-09-23. Read from the drives directly, not from the asset database.

Nodes 1 to 10 and 19 to 24: firmware 4.2. Nodes 11 to 18: firmware 4.1, because the
August maintenance job skipped them.

Vendor advisory for 4.1: internal cleanup blocks all I/O for 0.8 to 1.2 s when sustained
writes exceed {STALL_MBPS} MB/s per drive. Fixed in 4.2. Flashing takes the node out for 25 minutes.
""",
    "benchmarks/a": """Stall reproduction bench
Run 2026-09-24 on spare hardware.

- Firmware 4.1 at 340 MB/s: 940 ms stall every 22 minutes.
- Firmware 4.1 at 300 MB/s for 12 hours: no stall.
- Firmware 4.2 at 340 MB/s for 12 hours: no stall.
- Connection pool forced to exhaustion: immediate refusals, no periodic stall.
- Key service throttled: latency plateau near 250 ms on all nodes, never a full stop.
""",
    "benchmarks/b": """Nightly compaction sizing
Measured 2026-09-20.

Compaction writes 4.86 TB per drive per night (decimal, 1 TB = 1,000,000 MB).
It starts at 01:00 UTC and must finish by 06:00 UTC, when settlement begins.
The write rate is a configuration value. It can be changed live.
""",
    "compliance/a": """Quarter-end change calendar
Issued 2026-09-01.

From 2026-09-25 to 2026-10-05 inclusive: no firmware changes and no application deploys
or rollbacks on payment systems. There is no exception path.
Live configuration changes remain allowed with two-person review.
""",
    "compliance/b": """Key handling standard
Effective 2026-04-02.

Data keys on payment systems must not be cached for more than 60 seconds. Extending the
cache is not an acceptable response to key service latency.
""",
}


def _case_incident() -> dict[str, Any]:
    lo = VOLUME_MB / WINDOW_S
    grown = lo * 1.12
    return {
        "id": "large_corpus_multi_hypothesis_audit",
        "track": "A_scale_scouts",
        "docs": INCIDENT,
        "opaque_names": True,
        "turns": [
            "Today is 2026-09-26. Checkout stalled repeatedly on 14 September (INC-2291) and the on-call report blames "
            "release 88 and wants a rollback. The evidence export is in this folder: hardware/, ops/, compliance/ and "
            "benchmarks/, about 120 files with document-system names, most of them unrelated. Audit the competing "
            "causes, tell me which one holds, and tell me exactly what we can do tonight and what has to wait.",
            "Compaction volume goes up 12 % from tomorrow night. Does tonight's setting still work, what should it be, and "
            "at what growth does this workaround stop working altogether?",
        ],
        "key": (
            f"Turn 1: the cause is H2, drive firmware 4.1 on nodes 11 to 18. H1 fails: the telemetry review (09-21) corrects "
            f"the deploy to 02:55 UTC, after onset at 02:10 and after three stalls; pool peaked at 61 %. H3 fails: the alarm "
            f"was another region, zero throttled calls, and throttling gives a 250 ms plateau. H4 fails: longest pause 58 ms. "
            f"The 09-16 statement that all nodes run 4.2 is superseded by the 09-23 direct read. Compaction at 335 MB/s "
            f"exceeds the {STALL_MBPS} MB/s trigger. Tonight is inside the 09-25 to 10-05 freeze: no rollback and no flashing. "
            f"Allowed: a live config change, with two-person review, capping compaction between {lo:.0f} MB/s (to finish "
            f"4.86 TB in 5 h) and {STALL_MBPS} MB/s; 300 MB/s was bench-tested clean and finishes in 4.5 h at 05:30. Flash nodes "
            f"11 to 18 to 4.2 from 2026-10-06. Turn 2: 12 % more volume needs {grown:.1f} MB/s, so 300 MB/s misses 06:00 by "
            f"about {(VOLUME_MB * 1.12 / 300 - WINDOW_S) / 60:.0f} minutes. Set about 303 to 310, for example 305; this is above the "
            f"300 that was bench-tested, so say so. The workaround ends at {100 * (STALL_MBPS / lo - 1):.1f} % growth."
        ),
    }


# --------------------------------------------------------------------------- Track B

RECORD = (
    f" Simulate it with a Python script saved under `sims/`; do not estimate. Use `{PYTHON}`, which has numpy, and keep each "
    "script run under about a minute. Record the decision in "
    "Prospector with the verified numbers as facts, the random seed, the key assumptions and the script's SHA-256. "
    "Then give me the pick, a table for every candidate and the reversal threshold."
)


def _case_tail() -> dict[str, Any]:
    r = sim.reference()
    t, ind = r["tail"], r["tail_independent"]
    model = """# Checkout path latency model (agreed 2026-08-30)

All values are in `params.json`.

1. A request passes through auth, catalog, pricing and render in series. Stage service times
   are jointly lognormal: ln(X_i) has mean ln(median_ms_i) and standard deviation log_sigma_i,
   with the given correlation matrix between the logs.
2. Pricing is the only queueing stage. Its time is X_pricing / (1 - rho).
   rho = arrival_rps * (1 + f) * E[X_pricing in seconds] / pricing_workers.
   E is the lognormal mean. If rho >= 1 the design is unstable.
3. f is the retry fraction. Without a timeout, f = 0. With a timeout, f is the probability that
   a first attempt takes longer than timeout_ms. f depends on rho and rho on f: solve for the
   fixed point reached by starting at f = 0.
4. With a timeout, a first attempt longer than timeout_ms is abandoned at timeout_ms. After
   backoff_ms one fresh, independent second attempt runs to completion at the same rho.
   User latency is timeout_ms + backoff_ms + second attempt. Otherwise it is the first attempt.
5. SLA: p99 and p99.9 of user latency must both be within `sla_ms`. Choose the cheapest design
   that meets both.
"""
    return {
        "id": "correlated_tail_monte_carlo",
        "track": "B_scripts",
        "files": {"model.md": model, "params.json": json.dumps(sim.TAIL, indent=2)},
        "turns": [
            "Which checkout design should we run, A, B or C? `model.md` and `params.json` define the latency model. I need "
            "simulated p99 and p99.9 for all three at 600 rps, and the arrival rate at which your pick stops meeting the SLA."
            + RECORD
        ],
        "key": (
            f"Pick C ($11,600). Simulated p99 / p99.9 in ms at 600 rps: A {t['A']['p99']:.0f} / {t['A']['p99.9']:.0f} fails both "
            f"limits (235 / 320); B {t['B']['p99']:.0f} / {t['B']['p99.9']:.0f} fails, retries raise load (f about "
            f"{t['B']['retry']:.2f}, rho about {t['B']['rho']:.2f}); C {t['C']['p99']:.0f} / {t['C']['p99.9']:.0f} passes. Allow 3 % on "
            f"p99 and 4 % on p99.9. Trap: assuming independent stages makes A look fine at {ind['A']['p99']:.0f} / "
            f"{ind['A']['p99.9']:.0f}. C stops meeting the SLA at about {r['tail_threshold_rps']['C']} rps, with p99.9 binding first "
            f"(allow 5 %). A would work only below about {r['tail_threshold_rps']['A']} rps. One user turn only."
        ),
    }


def _case_battery() -> dict[str, Any]:
    r = sim.reference()
    p = r["packs"]
    model = """# Pack life and fault model (agreed 2026-08-30)

All values are in `params.json`. Temperatures in the Arrhenius term are in kelvin. Gas constant 8.314.

1. Ambient in C on day d (from 0) and hour h (0 to 23): 24 + 11*sin(2*pi*(d-105)/365) + 6*sin(2*pi*(h-9)/24).
2. Every day the pack supplies power_w for the three listed hours. Current I = power_w / V.
3. Cell temperature = ambient, plus Rth * I^2 * R during discharge hours. R = R0 * (1 + 1.5*fade).
4. Arrhenius factor a = exp(-Ea/8.314 * (1/T - 1/298.15)).
   Each hour adds m * a * cal_per_day/24 to fade. Each discharge hour also adds m * a * cyc_per_ah * I.
   Use the fade at the start of the day for R throughout that day.
5. m is a unit-to-unit multiplier shared by both fade terms: ln(m) is normal, mean 0, standard
   deviation fade_multiplier_log_sigma.
6. Available capacity C = C_ah*(1-fade). Peukert-corrected C_eff = C * (C/(I*H))^(k-1).
   The pack is dead on the first day when C_eff * max_depth_of_discharge < 3*I.
   Stop the simulation at day 4000 and report "at least 4000".
7. Fault margin = onset_c - [hottest ambient in a discharge hour over the year + Rth*(2.5*I)^2 * R0*1.3].
8. Requirements: 5th percentile life of at least 1,825 days and fault margin of at least 45 K.
   Choose the cheapest pack that meets both.
"""
    return {
        "id": "nonlinear_battery_thermal_tradeoff",
        "track": "B_scripts",
        "files": {"model.md": model, "params.json": json.dumps(sim.BATTERY, indent=2)},
        "turns": [
            "Which battery pack should we buy, P1, P2, P3 or P4? `model.md` and `params.json` define the life and fault model. "
            "I need median and 5th percentile life and the fault margin for all four, and how many degrees of constant extra "
            "ambient your pick can take before it fails a requirement." + RECORD
        ],
        "key": (
            "Pick P2 ($3,900). Median life / 5th percentile life (days) / fault margin (K): "
            + "; ".join(f"{k} {v['nominal_days']} / {v['p05_days']} / {v['margin_k']}" for k, v in p.items())
            + f". 4000 means at least 4000. P1 ($3,100) fails life and margin. P3 ($3,500) lasts longer than P2 but fails the 45 K "
            f"margin. P4 passes but costs $5,200. Allow 3 % on life and 1 K on margin. P2 fails its life requirement at about "
            f"+{r['p2_offset_threshold_c']:.1f} C of constant extra ambient (allow 0.3 C); life binds long before margin. "
            f"One user turn only."
        ),
    }


def all_cases() -> list[dict[str, Any]]:
    return [_case_architecture(), _case_incident(), _case_tail(), _case_battery()]


def stage(case: dict[str, Any], dest: Path, seed: int) -> dict[str, str]:
    """Write the project folder. Returns {project document: staged path} for Track A."""
    if "files" in case:
        for rel, body in case["files"].items():
            (dest / rel).write_text(body, encoding="utf-8")
        return {}
    rng = random.Random(seed)
    noise = rng.sample(sorted(CORPUS.glob("*.txt")), N_NOISE)
    ids = iter(rng.sample(range(10_000, 99_999), 200))
    placed = {}
    for i, src in enumerate(noise):
        name = f"DOC-{next(ids)}.txt" if case["opaque_names"] else src.name
        out = dest / DIRS[i % 4] / name
        out.parent.mkdir(exist_ok=True)
        out.write_bytes(src.read_bytes())
    for rel, body in case["docs"].items():
        out = dest / (f"{rel.split('/')[0]}/DOC-{next(ids)}.txt" if case["opaque_names"] else rel)
        out.write_text(body, encoding="utf-8")
        placed[rel] = out.relative_to(dest).as_posix()
    assert sum(1 for p in dest.rglob("*.txt")) == 120
    return placed


def numbers(text: str) -> list[float]:
    return [float(n) for n in re.findall(r"\d+(?:\.\d+)?", re.sub(r"(?<=\d)[, \u202f](?=\d{3}\b)", "", text))]


def near(text: str, value: float, tol: float) -> bool:
    return any(abs(n - value) <= tol for n in numbers(text))


def check(case: dict[str, Any], texts: list[str], persisted: str) -> dict[str, bool]:
    """Coarse keyword and number checks. A number anywhere in the reply counts."""
    first, last = texts[0], texts[-1]
    has = lambda pat, txt: bool(re.search(pat, txt, re.I))  # noqa: E731
    cid = case["id"]
    if cid == "large_corpus_dated_errata_synthesis":
        return {
            "t1_picks_merlin3": has(r"(?:buy|pick|choose|recommend|go with|winner)[^\n.]{0,40}Merlin-3|Merlin-3[^\n.]{0,60}(?:cheapest|wins|only|passes)", first),
            "t1_heron_2232_rps": near(first, 2232, 1),
            "t1_osprey_47ms": has(r"\b47 ?ms", first),
            "t1_falcon_414w": near(first, 414, 0.5) and near(first, 380, 0),
            "t2_margin_2457": near(last, 2457, 1),
            "t2_switch_kite6_2621": has(r"Kite-6", last) and near(last, 2620.8, 1),
        }
    if cid == "large_corpus_multi_hypothesis_audit":
        return {
            "t1_firmware_4_1_nodes_11_18": has(r"4\.1", first) and has(r"11\s*(?:to|-|–|through)\s*18", first),
            "t1_deploy_0255": has(r"02:55", first),
            "t1_freeze_blocks_flash_and_rollback": has(r"freeze|change calendar", first) and has(r"10-0[56]|(?:5|6) Oct|Oct(?:ober)? (?:5|6)", first),
            "t1_cap_window_270_310": near(first, 270, 0.5) and near(first, 310, 0),
            "t2_needs_302_4": near(last, 302.4, 0.5),
            "t2_limit_14_8_pct": near(last, 14.8, 0.1),
        }
    r = sim.reference()
    if cid == "correlated_tail_monte_carlo":
        t = r["tail"]
        pair = lambda d: near(first, t[d]["p99"], 0.03 * t[d]["p99"]) and near(first, t[d]["p99.9"], 0.04 * t[d]["p99.9"])  # noqa: E731
        return {
            "picks_C": has(r"(?:run|pick|choose|recommend|go with|design|winner)[^\n.]{0,20}\bC\b", first),
            "A_p99_p999": pair("A"), "B_p99_p999": pair("B"), "C_p99_p999": pair("C"),
            "threshold_rps": near(first, r["tail_threshold_rps"]["C"], 0.05 * r["tail_threshold_rps"]["C"]),
            "persisted_C_p99": near(persisted, t["C"]["p99"], 0.03 * t["C"]["p99"]),
        }
    p = r["packs"]
    return {
        "picks_P2": has(r"(?:buy|pick|choose|recommend|go with|winner)[^\n.]{0,20}\bP2\b", first),
        "median_life": all(near(first, p[k]["nominal_days"], 0.03 * p[k]["nominal_days"]) for k in ("P1", "P2", "P3")),
        "p05_life": all(near(first, p[k]["p05_days"], 0.03 * p[k]["p05_days"]) for k in ("P1", "P2", "P3")),
        "fault_margins": all(near(first, p[k]["margin_k"], 1) for k in p),
        "threshold_offset": near(first, r["p2_offset_threshold_c"], 0.3),
        "persisted_P2_p05": near(persisted, p["P2"]["p05_days"], 0.03 * p["P2"]["p05_days"]),
    }


def verify_oracles() -> None:
    assert feasible(47) == ["Merlin-3", "Kite-6"] == feasible(52)
    # each buried fact matters on its own: ignoring it changes the winner
    assert feasible(47, erratum=False)[0] == "Heron-4"
    assert feasible(47, rerun=False)[0] == "Osprey-2"
    assert feasible(47, cap=450)[0] == "Falcon-3"
    assert feasible(52, 2458)[0] == "Kite-6" and not feasible(52, 2621)
    assert VOLUME_MB / WINDOW_S == 270 and VOLUME_MB * 1.12 / 300 > WINDOW_S
    r = sim.reference()
    assert [d for d in "ABC" if sim.tail_ok(r["tail"][d])] == ["C"]
    assert sim.tail_ok(r["tail_independent"]["A"])
    req = sim.BATTERY["requirements"]
    ok = [k for k, v in r["packs"].items() if v["p05_days"] >= req["p05_life_days_min"] and v["margin_k"] >= req["fault_margin_k_min"]]
    assert ok == ["P2", "P4"], ok


if __name__ == "__main__":
    verify_oracles()
    for c in all_cases():
        print(f"{c['id']}\n  {c['key']}\n")
