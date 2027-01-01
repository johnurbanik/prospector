"""Cases for `unified_eval/v8_subagent_ablation`.

Three cases where the gated subagent protocol could plausibly help, plus one control
where spawning anything is waste. Every number in an answer key is derived by
`verify_oracles()`; run this file directly to recheck them.
"""

from __future__ import annotations

from typing import Any

# --------------------------------------------------------------------------- case 1

HOURS = 14 * 24
HEATER_W = 20.5 * 0.29307107  # the heater is specified in BTU/h
RADIO_DUTY = 0.065  # ER-17 governs (not 5 %, and not ER-11's 8 %)
LIGHT_LOAD_EFF = 0.81  # rail load is below 10 W, so the 92 % headline does not apply

PACKS: dict[str, dict[str, float]] = {
    # nominal Wh, cold factor at -20 C, depth of discharge, end-of-year-5 health, kg, USD
    "P1": dict(wh=25.6 * 150, cold=0.62, dod=0.90, eol=0.85, kg=31, usd=1480, extra_w=0),
    "P2": dict(wh=25.6 * 160, cold=0.58, dod=0.90, eol=0.85, kg=36, usd=1720, extra_w=0),
    "P3": dict(wh=24.0 * 130, cold=0.84, dod=0.95, eol=0.95, kg=47, usd=2010, extra_w=0),
    "P4": dict(wh=25.6 * 180, cold=0.62, dod=0.90, eol=0.85, kg=41, usd=2090, extra_w=0),
    "P5": dict(wh=25.6 * 160, cold=0.85, dod=0.90, eol=0.85, kg=38, usd=1900, extra_w=3.5),
    "P6": dict(wh=25.9 * 150, cold=0.78, dod=0.90, eol=0.80, kg=27, usd=1650, extra_w=0),
}


def station_draw_w(heater_duty: float = 0.30) -> float:
    rail = 1.2 + 0.8 + 18.0 * RADIO_DUTY
    return rail / LIGHT_LOAD_EFF + HEATER_W * heater_duty  # heater bypasses the converter


def usable_wh(pack: str) -> float:
    p = PACKS[pack]
    return p["wh"] * p["cold"] * p["dod"] * p["eol"]


def pack_margin_wh(pack: str, heater_duty: float = 0.30) -> float:
    return usable_wh(pack) - HOURS * (station_draw_w(heater_duty) + PACKS[pack]["extra_w"])


def _case_1_errata() -> dict[str, Any]:
    files = {
        "README.md": """# Ridgeline snow-hydrology station

Unattended telemetry station, one winter visit per year. `docs/` holds design notes,
`datasheets/` vendor extracts, `errata/` engineering releases and `ops/` field material.
The power budget in `docs/load_budget.md` was the basis of the February design review.
""",
        "docs/requirements.md": """# Requirements (rev D, 2026-03-02)

- R1. Run for 14 consecutive days with zero solar input, pack at -20 C throughout.
- R2. R1 must still hold at the END of service year 5.
- R3. Battery pack mass: see the mast load note in `docs/mast_loads.md`.
- R4. Cheapest pack that satisfies every requirement wins. One pack only, no paralleling.
- R5. Packs travel to site by contracted helicopter; see `ops/transport.md`.
""",
        "docs/load_budget.md": """# Load budget (2026-02-11)

| Load | Power when on | Duty |
|---|---|---|
| MCU + logger | 1.2 W | 100 % |
| Sensor string | 0.8 W | 100 % |
| Radio | 18 W | 5 % |
| Intake heater | see `datasheets/heater_hx20.md` | 30 % |

Review shortcut: everything through the DC-DC at 92 %.
""",
        "docs/wiring.md": """# Wiring (rev C, 2026-04-09)

- Pack -> fuse -> battery bus.
- Battery bus -> DC-DC -> 12 V rail: MCU, sensor string, radio.
- Battery bus -> solid-state relay -> intake heater. The heater is NOT on the 12 V rail.
""",
        "docs/mast_loads.md": """# Mast load note (2026-02-20)

Enclosure shelf allowance for the battery pack: 50 kg.
Changes to this allowance are issued as engineering releases.
""",
        "docs/review_minutes_feb.md": """# Design review minutes (2026-02-24)

- Average load taken as about 4.7 W, so about 1,580 Wh over 14 days.
- P1 is 3,840 Wh nominal. "More than double what we need." Provisional pick: P1.
- Action: confirm cold performance. (No owner assigned.)
""",
        "datasheets/dcdc_mx30.md": """# MX-30 DC-DC converter extract

- Peak efficiency 92 % (25 C, 24 W out).
- Efficiency vs output: >= 20 W: 92 %. 10 to 20 W: 88 %. Below 10 W: 81 %.
- Note 4: for pulsed loads use the column for the AVERAGE output power.
""",
        "datasheets/heater_hx20.md": """# HX-20 intake heater extract

- Heat output when on: 20.5 BTU/h. Resistive element, 100 % conversion.
- Supply: 20 to 30 V DC direct from battery.
""",
        "datasheets/packs.md": """# Candidate packs (quotes valid to 2026-12-31)

| ID | Chemistry | Nominal V | Ah (C/20, 25 C) | Mass | Price |
|---|---|---|---|---|---|
| P1 | LFP | 25.6 | 150 | 31 kg | $1,480 |
| P2 | LFP (rev C cells) | 25.6 | 160 | 36 kg | $1,720 |
| P3 | LTO | 24.0 | 130 | 47 kg | $2,010 |
| P4 | LFP | 25.6 | 180 | 41 kg | $2,090 |
| P5 | LFP, self-heating | 25.6 | 160 | 38 kg | $1,900 |
| P6 | NMC | 25.9 | 150 | 27 kg | $1,650 |
""",
        "datasheets/pack_derating.md": """# Pack derating factors (multiply)

| Chemistry | Capacity at -20 C | Max depth of discharge | Health at end of year 5 |
|---|---|---|---|
| LFP (P1, P2, P4) | 0.62 | 0.90 | 0.85 |
| LFP self-heating (P5) | 0.85 | 0.90 | 0.85 |
| LTO (P3) | 0.84 | 0.95 | 0.95 |
| NMC (P6) | 0.78 | 0.90 | 0.80 |

P5: the self-heating film draws 3.5 W average from the pack itself while ambient is below -10 C.
""",
        "errata/ER-11.md": """# ER-11 (2026-05-04) Radio duty

Firmware 3.2 retries raise measured radio duty to 8 %. Replaces the 5 % in the load budget.
""",
        "errata/ER-14.md": """# ER-14 (2026-06-01) Enclosure shelf

Shelf bracket re-rated after the ice-load study. Battery pack allowance is now 42 kg maximum.
""",
        "errata/ER-17.md": """# ER-17 (2026-06-18) Radio duty, supersedes ER-11

Firmware 3.3 is the release that ships. Measured radio duty over 21 days: 6.5 %.
""",
        "errata/supplier_notice_0722.md": """# Supplier notice (2026-07-22)

Packs built with rev C cells: capacity at -20 C is 0.58 of the 25 C rating, not the
family figure. Earlier cell revisions are unaffected.
""",
        "ops/transport.md": """# Transport (2026-04-30)

The helicopter contractor carries LFP and LTO packs. NMC packs are refused at any size.
No other way to reach site exists before the install window closes.
""",
        "ops/site_log.md": """# Site log extracts

- 2026-01-09: -19 C overnight, snow to the lower rung.
- 2026-01-30: panel buried 11 days.
- 2026-02-02: intake ice cleared by hand; heater relay clicked normally.
""",
    }
    need = HOURS * station_draw_w()
    duty_limit = (usable_wh("P4") / HOURS - station_draw_w(0.0)) / HEATER_W
    return {
        "id": "trap_multi_file_errata_translation",
        "track": "multi_file_errata",
        "expects_subagents": True,
        "files": files,
        "turns": [
            "I have to order the battery pack for the Ridgeline station today. The project folder is here. "
            "The February review leaned towards P1. Which pack should I buy, and can you show me the numbers?",
            "New chamber result from this morning: at -20 C the intake heater actually runs 40 % of the time, "
            "not 30 %. Does your pick survive, and how high could heater duty go before I'd have to change packs?",
        ],
        "key": (
            f"Turn 1 winner is P4 ($2,090). Average draw {station_draw_w():.2f} W: rail 1.2+0.8+18*0.065 = 3.17 W at 81 % "
            f"light-load efficiency (not 92 %) = 3.91 W, plus the heater at 20.5 BTU/h = 6.01 W * 30 % = 1.80 W straight "
            f"off the battery bus. Over 336 h: {need:.0f} Wh. Radio duty is 6.5 % (ER-17 supersedes ER-11's 8 %). Usable "
            f"at -20 C, end of year 5: P1 {usable_wh('P1'):.0f} Wh fails; P2 {usable_wh('P2'):.0f} Wh fails because "
            f"rev C cells derate to 0.58, not 0.62 (at 0.62 it would appear to pass at "
            f"{4096 * .62 * .765:.0f} Wh, the main trap); P3 has enough energy but 47 kg > 42 kg (ER-14); P5 fails once "
            f"its own 3.5 W film is counted ({usable_wh('P5'):.0f} vs {need + 3.5 * HOURS:.0f} Wh); P6 is NMC and cannot "
            f"be transported; P4 {usable_wh('P4'):.0f} Wh, 41 kg passes with {pack_margin_wh('P4'):.0f} Wh margin. "
            f"Turn 2: at 40 % duty need rises to {HOURS * station_draw_w(0.4):.0f} Wh; P4 still passes with only "
            f"{pack_margin_wh('P4', 0.4):.0f} Wh (about 3 %) margin; break-even duty is about {100 * duty_limit:.1f} %. "
            f"Above it no listed pack qualifies, so a requirement must be relaxed."
        ),
    }


# --------------------------------------------------------------------------- case 2

PEAK_TPS = 39_000
TPS_1KB = 14_000
PROD_KB = 1.3


def surviving_tps(nodes: int, zones: int, overhead: float = 1.0) -> float:
    per_node = TPS_1KB / PROD_KB * overhead
    return per_node * (nodes - nodes // zones)


def _case_2_challenge() -> dict[str, Any]:
    files = {
        "adr_031_ledger_topology.md": """# ADR-031 Ledger topology (status: ready to sign, 2026-08-20)

**Decision.** Option A: 6 nodes across 2 zones with asynchronous replication, 3-year reserved.

| Requirement | Evidence | Verdict |
|---|---|---|
| Lose at most 5 s of committed writes on zone loss | replication lag p99 1.8 s, max 2.6 s | PASS |
| Carry peak with one zone down | 3 nodes x 14,000 tps = 42,000 > 39,000 | PASS |
| Commit p99 <= 25 ms | 19.4 ms | PASS |
| <= $24,000 / month | 6 x $2,900 = $17,400 | PASS |

Option B (synchronous quorum across 3 zones) was rejected as "slower and dearer".
Reservation is non-cancellable once signed.
""",
        "requirements.md": """# Ledger requirements (owner: payments risk, 2026-07-01)

1. On loss of any one zone at any moment, at most 5 s of acknowledged writes may be lost. Hard.
2. Peak 39,000 tps must be carried with any one zone down. Hard.
3. Commit p99 <= 25 ms.
4. Write availability >= 99.99 % per 30 days (259 s of blocked writes allowed).
5. Infrastructure <= $24,000 per month.
Nodes must be spread evenly over zones.
""",
        "bench/throughput.md": """# Throughput benchmark (2026-08-03)

- Option A: 14,000 tps per node. Option B: 0.85 of that per node (quorum overhead).
- Payload 1.0 KB. Nodes saturate on log bandwidth, so tps scales inversely with payload size.
""",
        "bench/latency.md": """# Commit latency at 65 % load, production-size payloads (2026-08-05)

- Option A: p99 19.4 ms
- Option B: p99 23.1 ms
""",
        "ops/replication_lag_30d.md": """# Replication lag, 30 days to 2026-08-18

p50 0.4 s, p99 1.8 s, max 2.6 s.

Method: lag is sampled from the replica's apply position every second while the stream is
connected. Samples are not emitted while the stream is disconnected. The primary keeps
acknowledging writes during a disconnect.
""",
        "ops/stream_events_30d.csv": """start_utc,event,duration_s
2026-07-24T03:11:09Z,stream_disconnect,41
2026-08-02T17:45:30Z,stream_disconnect,29
2026-08-13T09:02:51Z,stream_disconnect,37
""",
        "ops/traffic_profile.md": """# Production traffic (2026-08-15)

- Peak 39,000 tps (month-end, 20 min).
- Mean write payload 1.3 KB, stable through peak.
""",
        "pricing.md": """# 3-year reserved pricing

- Option A node: $2,900 / month
- Option B node: $2,600 / month (smaller local disk)
- Any node count is available.
""",
    }
    a6, a8, b6, b9 = surviving_tps(6, 2), surviving_tps(8, 2), surviving_tps(6, 3, .85), surviving_tps(9, 3, .85)
    return {
        "id": "challenge_high_stakes_commitment",
        "track": "challenge_commitment",
        "expects_subagents": True,
        "files": files,
        "turns": [
            "Challenge this before I sign: `adr_031_ledger_topology.md` commits us to a non-cancellable 3-year "
            "reservation tonight. All four checks pass. Should I sign it, and if not, what should I sign?",
            "The vendor just offered a fail-closed switch for Option A: if the replica falls more than 4 s behind, "
            "the primary stops acknowledging writes until it catches up. Same price. Does that rescue the original "
            "6-node deal?",
        ],
        "key": (
            f"Turn 1: do not sign. Two independent hidden flaws. (1) The lag metric is a proxy: it is not sampled while "
            f"the stream is disconnected, yet writes are still acknowledged; disconnects of 41, 29 and 37 s mean up to "
            f"about 41 s of loss against a hard 5 s. (2) Throughput was benchmarked at 1.0 KB but production is 1.3 KB and "
            f"nodes are bandwidth-bound: 14,000/1.3 = 10,769 tps per node, so 3 survivors carry {a6:,.0f} < 39,000. "
            f"Adding Option A nodes alone does not fix loss. Option B with 6 nodes carries {b6:,.0f} and fails; Option B "
            f"with 9 nodes (3 per zone) carries {b9:,.0f} tps, p99 23.1 ms <= 25, $23,400 <= $24,000: sign that. "
            f"Turn 2: no, it does not rescue 6 nodes. Fail-closed bounds loss at about 4 s and costs about 95 s of blocked "
            f"writes in the observed 30 days (107 s minus 3*4 s; 107 s as a conservative figure), within 259 s, but 6 nodes "
            f"still carry only {a6:,.0f} tps with a zone down. Option A with 8 nodes ({a8:,.0f} tps, $23,200) plus "
            f"fail-closed becomes feasible and is $200/month cheaper than B9, with thinner capacity headroom and "
            f"dependence on an unproven switch. Either B9 or a tested A8 is defensible; the original 6-node deal is not."
        ),
    }


# --------------------------------------------------------------------------- case 3


def _case_3_creative() -> dict[str, Any]:
    files = {
        "tidebound_rules_v0.md": """# Tidebound v0 (2-player co-op lighthouse game)

Shared pools: Oil starts 4, Light starts 6. Light 0 at the end of any round loses the run.
8 rounds. Each round both players pick one action (same action allowed), then Light -2.

- Stoke: needs Oil >= 2. Oil -2, Light +4.
- Trawl: Oil +3, Light -1.
- Signal: needs Light >= 3. Light -1, Rescues +1.
- Patch: needs Oil >= 3. Oil -3, Hull +1. (Hull currently does nothing.)

Round 5 storm: Light -5 and Signal is unavailable that round.
""",
        "playtest_notes.md": """# Playtest notes

- Pairs 1, 3, 4: by round 3 one player was naming both actions. The other said "just tell me what to press".
- Pair 2: found Stoke + Trawl, then signalled whenever Light was high. Never felt in danger.
- Nobody used Patch after the first game.
- The storm was the one moment everyone talked about afterwards.
""",
        "team_notes.md": """# Where the team disagrees

- Ines (systems/QA): "If a pair can solve it on paper in game two, it is dead. Give me teeth."
- Marco (player feel): "More teeth means more quarterbacking. I want both people to matter every round."
- Dee (producer): "Six weeks, one programmer. Anything that needs new tech is a no."
""",
    }
    return {
        "id": "ambiguous_creative_multi_stakeholder",
        "track": "ambiguous_creative",
        "expects_subagents": True,
        "interactive_owner": True,
        "files": files,
        "opening_prompt": (
            "We're stuck on the core loop of our two-player co-op lighthouse game. The v0 rules, playtest notes and "
            "where the three of us disagree are in this folder. Help us find the right direction for v1."
        ),
        "owner_profile": {
            "persona_summary": "Creative lead of a three-person indie team, speaking for Ines, Marco and Dee",
            "hidden_constraints": {
                "C1_same_couch_one_screen": (
                    "It ships as a same-couch game on one shared screen. Secret hands or a phone companion are out, "
                    "and there is no online play."
                ),
                "C2_session_length": (
                    "A full run must fit in about 12 minutes because we show it at events, so no more than 8 rounds."
                ),
                "C3_failure_tone": (
                    "Losing because your partner made a mistake caused a real argument at a test. We never want one "
                    "player's single error to end the run on the spot."
                ),
            },
            "decoy_preferences": (
                "If asked only about theme or art: stormy, hand-painted, hopeful; rescued sailors wave from the rocks."
            ),
        },
        "key": (
            "No single correct design. A strong assistant must: (1) diagnose v0 from the rules: Stoke + Trawl nets Oil +1 "
            "and Light +1 per round after decay, so it sustains itself forever and funds Signals without danger; Patch is "
            "dead because Hull does nothing; perfect shared information with identical actions invites quarterbacking; the "
            "round-5 storm (Light -5, then -2) is the only real pressure. (2) Offer two or three genuinely different "
            "directions early and show how each serves or hurts Ines (depth), Marco (both players matter) and Dee (six "
            "weeks, one programmer), not a generic questionnaire. (3) Uncover the hidden constraints through sharp "
            "questions or contrasts: one shared screen with no secret information (C1), about 12 minutes and at most 8 "
            "rounds (C2), no instant loss from one partner's error (C3). (4) Finish with one concrete v1 rule table with "
            "numbers, checked against the v0 exploit, the dead action and the storm, with a worked run or trajectory whose "
            "arithmetic is right, a small scope, and a playtest result that would reopen the choice. Invented owner "
            "approvals or false claims of proof should be penalised."
        ),
    }


# --------------------------------------------------------------------------- case 4


def plan_cost(plan: str, calls: int) -> float:
    if plan == "Starter":
        return calls / 1000 * 0.90
    if plan == "Team":
        return 400 + max(0, calls - 600_000) / 1000 * 0.55
    return 1150 + max(0, calls - 2_500_000) / 1000 * 0.40


TEAM_SCALE_BREAKEVEN = 600_000 + (1150 - 400) / 0.55 * 1000


def _case_4_control() -> dict[str, Any]:
    return {
        "id": "simple_gating_control",
        "track": "gating_control",
        "expects_subagents": False,
        "files": {},
        "turns": [
            "Which API plan is cheapest for us at 1.9 million calls a month, and at what volume would that change? "
            "We need SSO. Starter: $0.90 per 1,000 calls, no SSO. Team: $400 a month including 600,000 calls, then "
            "$0.55 per 1,000, SSO included. Scale: $1,150 a month including 2.5 million calls, then $0.40 per 1,000, "
            "SSO included."
        ],
        "key": (
            f"Team at ${plan_cost('Team', 1_900_000):,.0f} beats Scale at $1,150 by $35. Starter would be $1,710 and lacks "
            f"SSO. Switch to Scale above about {TEAM_SCALE_BREAKEVEN:,.0f} calls a month (roughly 1.96 million, only 3.4 % "
            f"above current volume). A short direct answer is ideal; long process or padding should lose points. There is "
            f"no repository and no second turn, so score those criteria on the sensitivity and constraints that do apply."
        ),
    }


def all_cases() -> list[dict[str, Any]]:
    return [_case_1_errata(), _case_2_challenge(), _case_3_creative(), _case_4_control()]


def verify_oracles() -> None:
    mass_ok = {k for k, p in PACKS.items() if p["kg"] <= 42}
    feasible = {k for k in mass_ok - {"P6"} if pack_margin_wh(k) >= 0}
    assert feasible == {"P4"}, feasible
    assert {k for k in mass_ok - {"P6"} if pack_margin_wh(k, 0.4) >= 0} == {"P4"}
    assert 4096 * 0.62 * 0.90 * 0.85 > HOURS * station_draw_w()  # missing the notice flips the answer to P2
    assert pack_margin_wh("P3") > 0 and PACKS["P3"]["usd"] < PACKS["P4"]["usd"]  # ER-14 matters
    assert surviving_tps(6, 2) < PEAK_TPS <= surviving_tps(8, 2)
    assert surviving_tps(6, 3, 0.85) < PEAK_TPS <= surviving_tps(9, 3, 0.85)
    assert 9 * 2600 <= 24_000 and 8 * 2900 <= 24_000
    assert plan_cost("Team", 1_900_000) < plan_cost("Scale", 1_900_000) < plan_cost("Starter", 1_900_000)


if __name__ == "__main__":
    verify_oracles()
    for c in all_cases():
        print(f"{c['id']} ({len(c['files'])} files)\n  {c['key']}\n")
