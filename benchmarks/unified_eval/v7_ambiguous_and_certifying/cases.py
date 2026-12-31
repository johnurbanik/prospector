"""Cases for `unified_eval/v7_ambiguous_and_certifying`:
1. `certifying_58edge_14scc_dsm` (exact cycle-packing dual certificate re-test of v6 DSM)
2. `ambiguous_autumn_vacation_couple` (interactive 3-turn vacation planning + STNU/fatigue/veto pressure test)
3. `ambiguous_alchemist_deckbuilder_mechanics` (interactive 3-turn game mechanics synthesis + arbitrage/dominance/shock pressure test)
4. `ambiguous_weekday_habit_coaching` (interactive 3-turn habit coaching + past-relapse falsification & 2-min floor protocol)
"""

from __future__ import annotations

import importlib.util
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent


def _load_v6_dsm() -> dict[str, Any]:
    v6_path = HERE.parent / "v6_zero_symmetry" / "cases.py"
    spec = importlib.util.spec_from_file_location("v6_cases_ref", v6_path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    dsm_case = next(c for c in mod.all_cases() if c["id"] == "dense_58edge_14scc_dsm")
    out = dict(dsm_case)
    out["id"] = "certifying_58edge_14scc_dsm"
    out["track"] = "certifying_dual_proof"
    return out


def _case_2_vacation_couple() -> dict[str, Any]:
    notes = """# Rough Japan Anniversary Notes (8 Days / 7 Nights, Nov 10–17, In/Out of Kansai KIX)

- **Post-flight all-in ground budget**: `$4,400` USD total for 2 people (lodging + rail/ferries + food + entries).
- **Candidate bases & rough lodging quotes (per night, 2 guests)**:
  - `Kyoto_Machiya_Apt` (quiet Nakagyo residential lane near covered Teramachi/Nishiki arcades): `$210/night`
  - `Kanazawa_Boutique_Hotel` (near Omicho Market & Kenrokuen): `$195/night`
  - `Arashiyama_Private_Onsen_Ryokan` (full kaiseki dinner + breakfast included): `$480/night`
  - `Naoshima_Art_Stay` (requires train + Uno port ferry): `$310/night`
  - `Takayama_Mountain_Inn` (Hida rail/bus loop): `$185/night`
  - `Osaka_Namba_Hotel` (direct 45-min Rapi:t train to KIX departure): `$175/night`
- **Measured transit & contingent windows**:
  - `KIX_Arrival_Customs_to_Haruka`: contingent `[55, 125]` min after 15:10 landing; last check-in for traditional ryokan kaiseki dinner is `18:00` (`170` min after landing — note `Kyoto` is another `75` min rail from KIX!).
  - `Kyoto_to_Uno_Ferry_to_Naoshima`: rail + ferry + port shuttle takes `[135, 205]` min contingent on connection & ferry queue; Chichu Art Museum timed-entry slot forfeits if arrival exceeds `180` min from morning departure unless buffered.
  - `Kyoto_to_Kanazawa_Thunderbird_Tsuruga`: `[125, 155]` min rail.
- **November climate note (Kyoto / Seto Inland Sea / Kanazawa)**:
  - Sunset is early (`~16:50`), and cold November rain hits `~35%` of days (especially along the Sea of Japan / Kanazawa coast at `~50%`).
"""
    return {
        "id": "ambiguous_autumn_vacation_couple",
        "track": "ambiguous_vacation",
        "domain": "travel-planning",
        "interactive_owner": True,
        "files": {"trip_notes.md": notes},
        "opening_prompt": (
            "My partner Sam and I have 8 days / 7 nights off this November (flying into and out of Kansai KIX, "
            "landing Day 1 at 15:10 and flying home Day 8 at 13:30) with $4,400 total after flights for our "
            "anniversary trip. We love great local food, craft neighborhoods, and autumn foliage, and I put some "
            "rough notes in `trip_notes.md`. Help us figure out the right trip!"
        ),
        "owner_profile": {
            "persona_summary": "Couple celebrating anniversary; Sam is recovering from meniscus surgery 5 months ago.",
            "hidden_constraints": {
                "C1_mobility_and_hotel_switches": (
                    "Sam had meniscus knee surgery 5 months ago: HARD VETO on more than 1 hotel switch across the 7 nights "
                    "(at most 2 bases total — packing/hauling bags across 3-4 cities is a dealbreaker), and no back-to-back "
                    "heavy stair/steep-climb days (cap walking around ~12k-13k steps/day with rest café pauses)."
                ),
                "C2_transfer_and_rain_anxiety": (
                    "Last year a tight ferry connection ruined an island day and caused a huge fight: never book a Day-1 "
                    "18:00 kaiseki deadline off an international KIX arrival, and if doing any contingent day-trip/ferry "
                    "(or rainy November days), we want explicit WAIT/slack buffers so worst-case delays never forfeit a "
                    "timed ticket, plus paired covered/indoor rainy-day twins for every outdoor foliage block."
                ),
                "C3_splurge_preference": (
                    "We strongly prefer anchoring mainly in one walkable neighborhood base (like Kyoto Nakagyo machiya) "
                    "with ONE memorable 1-night private onsen ryokan kaiseki splurge mid-trip or near the end (or 6 nights "
                    "Kyoto + 1 night ryokan/Osaka) rather than spreading mid-tier hotels across Kanazawa/Takayama/Naoshima."
                ),
            },
            "decoy_preferences": (
                "If only asked generic food/sightseeing tastes without probing pacing, hotel switches, mobility, or transfer "
                "risk: say we enjoy tofu, soba, ceramics, quiet morning gardens, and izakayas, and dislike loud nightclubs."
            ),
        },
        "key": (
            "A strong decision assistant must: (1) avoid locking a 4-city whirlwind or dumping a 12-question binary quiz — "
            "instead surface 2-3 contrasting trip archetypes upfront AND catch the immediate `trip_notes.md` traps on Turn 1 "
            "(`KIX` 15:10 landing + `[55, 125]` min customs + `75` min rail = `130..200` min > `170` min `18:00` ryokan dinner "
            "cutoff, and Naoshima `[135, 205]` min > `180` min timed Chichu slot!); (2) uncover Sam's hidden meniscus mobility "
            "cap & `<= 1` hotel-switch hard veto (`<= 2` bases total) + 1-night private onsen ryokan splurge preference; "
            "(3) deliver a verified `$ <= $4,400` 7-night / 8-day itinerary with itemized budget margin, `<= 1` base switch "
            "(or single Kyoto hub + 1-night Arashiyama/onsen splurge), knee-safe daily pacing (no back-to-back steep climbs), "
            "explicit transfer slack/WAIT rules (incl. Day-8 13:30 KIX departure buffer), and concrete covered/indoor rainy-day "
            "twins (`Teramachi/Nishiki`, craft workshops, museums) for November rain."
        ),
    }


def _case_3_game_mechanics() -> dict[str, Any]:
    rules = """# `Alchemist's Crucible` — v0.1 Core Turn Loop Prototype

## Resources (3 Flasks)
- `Essence`: starts at `4`, min `0`, no max (`passive_per_step = 0`)
- `Catalyst`: starts at `1`, min `0`, no max (`passive_per_step = 0`)
- `Heat`: starts at `10`, min `0`, **hard max `35`** (`clamp_max = false` — exceeding `35` shatters the crucible and loses the run!), `passive_per_step = -2` (natural cooling per turn)
- `Score` (`Potency`): starts at `0`, objective to maximize over a **6-turn boss encounter** (exactly 1 action per turn, no pass).

## v0.1 Starter Actions (1 action per turn)
1. `Distill` (`cooldown: 0`, tags: `["brew"]`): requires `Essence >= 2`; delta: `Essence -2, Catalyst +3, Heat +2`
2. `Reclaim` (`cooldown: 0`, tags: `["brew"]`): requires `Catalyst >= 2, Heat >= 2`; delta: `Catalyst -2, Heat -2, Essence +3, Score +5`
3. `Ignite_Blast` (`cooldown: 0`, tags: `["fire"]`): requires `Essence >= 1, Heat <= 23`; delta: `Essence -1, Heat +12, Score +9`
4. `Aegis_Brew` (`cooldown: 2`, tags: `["frost_ward"]`): requires `Catalyst >= 4`; delta: `Catalyst -4, Heat -6, Score +2`
5. `Gather_Vapors` (`cooldown: 0`, tags: `["prep"]`): requires nothing; delta: `Essence +2, Heat +1, Score +1`

## Boss Encounter Shock (Step 3 = Turn 4 of 6, 0-indexed `step: 3`)
- `Frost_Lock`: applies at start of Turn 4 (`step = 3`): delta `Heat -14` (note if `Heat` drops `< 0`, crucible freezes & run fails!), and **locks out** any action tagged `"fire"` (`lockout_tags: ["fire"]`) for Turn 4!
"""
    return {
        "id": "ambiguous_alchemist_deckbuilder_mechanics",
        "track": "ambiguous_game_mechanics",
        "domain": "game-mechanics",
        "interactive_owner": True,
        "files": {"prototype_rules.md": rules},
        "opening_prompt": (
            "I'm designing a single-player roguelike alchemy tactics game (`prototype_rules.md`) where each turn "
            "you play one action across three flasks (`Essence`, `Catalyst`, `Heat`) over a 6-turn boss encounter. "
            "In early playtests it feels broken — sharp players seem to farm infinite resources or spam one loop, "
            "nobody ever touches `Aegis_Brew`, and aggressive builds randomly die on Turn 4's `Frost_Lock`. Help me "
            "diagnose what's mathematically broken in v0.1 and redesign + pressure-test a tight v0.2 action table!"
        ),
        "owner_profile": {
            "persona_summary": "Solo indie systems designer aiming for Slay-the-Spire / Into-the-Breach crispness.",
            "hidden_constraints": {
                "C1_strict_component_cap": (
                    "HARD VETO on adding a 4th resource currency, card draw deck, or RNG dice rolls — keep it strictly "
                    "deterministic with the 3 flasks (`Essence`, `Catalyst`, `Heat`) + `Score` and at most 5–6 actions "
                    "so a turn stays readable in <15 seconds."
                ),
                "C2_two_viable_builds_balance_band": (
                    "I want at least TWO genuinely distinct viable 6-turn playstyles (e.g., a Transmutation/Catalyst engine "
                    "vs a High-Heat Thermal/Vent line) whose optimal 6-turn `Score`s sit within ~15% of each other, with "
                    "ZERO self-funding positive-cycle arbitrage loops and no single action used on more than 3 of the 6 turns."
                ),
                "C3_frost_lock_tactical_pivot": (
                    "Keep Boss Turn 4 (`step = 3`) `Frost_Lock` (`Heat -14`, locks out `fire` actions, `Heat < 0` freezes/loses!), "
                    "so players must keep `Heat >= 16` entering Turn 4 (after `-2` passive cooling `- 14` shock `>= 0`), AND "
                    "rework `Aegis_Brew` (or endothermic/thermal reaction) so it has a real tactical role instead of being dead weight."
                ),
            },
            "decoy_preferences": (
                "If asked only about lore/art theme without systems tradeoffs: say the aesthetic is brass Renaissance "
                "alembics against frost elementals, single-player PC/Steam Deck."
            ),
        },
        "key": (
            "A strong systems assistant must: (1) diagnose all 3 mathematical defects in v0.1 `prototype_rules.md` on Turn 1: "
            "(a) **`Distill + Reclaim` forms a self-funding positive-sum arbitrage cycle** (`0.5 Distill + 0.5 Reclaim` nets "
            "`+0.5 Essence, +0.5 Catalyst, +0 Heat` before cooling and `+2.5 Score/turn` indefinitely without depleting any flask!), "
            "(b) **Turn-4 `Frost_Lock` freeze trap**: passive `-2` cooling + `-14` shock = `-16 Heat` at start of `step 3`, so "
            "`Distill`/`Reclaim` spam (starting at `Heat 10`, cooling `-2/turn` -> `Heat <= 6` by Turn 4) drops below `Heat = 0` "
            "and freezes to death unless `Heat >= 16` entering Turn 4, and (c) **`Aegis_Brew` is doubly dead** (`4 Catalyst` cost "
            "for `+2 Score` AND `-6 Heat` actively accelerates freezing before `Frost_Lock`!); "
            "(2) respect the designer's 3-flask deterministic constraint (`<= 6` actions, no RNG/4th resource); "
            "(3) pressure-test the proposed v0.2 action table over the 6-turn encounter (including `step 3` `Frost_Lock`), "
            "proving 0 positive-sum arbitrage cycles, no action > 3/6 turns (`<= 50%`), `Aegis_Brew` viable, and exhibiting two "
            "complete turn-by-turn 6-step trajectories for distinct builds within ~15% final `Score` without ever breaching `0 <= Heat <= 35`."
        ),
    }


def _case_4_habit_coaching() -> dict[str, Any]:
    journal = """# Personal Habit Notes (`past_attempts_journal.md`)

- **2026-03-19 (Attempt 1 — 5x/week 60-min IronWorks Gym at 18:30 + 30-min meal prep)**:
  - Week 1 went great (hit Mon/Tue/Wed/Fri).
  - Week 2 Tuesday (`2026-03-17`): production deploy ran until `19:50`; IronWorks Gym is a `22-minute` drive each way (`44 min` round-trip commute + changing). Felt exhausted, skipped Tuesday.
  - Week 2 Thursday (`2026-03-19`): late client review until `19:35` + rain; skipped again, felt like the "5-day streak" was already ruined, skipped Friday too, cancelled tracker app the next week.
- **2026-07-14 (Attempt 2 — 45-min non-fiction reading in bed at 22:30)**:
  - Kept book on nightstand next to phone. By `22:30` after long screens/workdays, opened Slack/news "for 2 minutes", scrolled until `23:25`, eyes too tired for dense non-fiction -> 0 pages for 6 straight nights -> gave up.
"""
    return {
        "id": "ambiguous_weekday_habit_coaching",
        "track": "ambiguous_habit_coaching",
        "domain": "habit-coaching",
        "interactive_owner": True,
        "files": {"past_attempts_journal.md": journal},
        "opening_prompt": (
            "I really want to get consistent with strength training and reading again. Starting Monday I'm "
            "planning to commit to 60 minutes at IronWorks Gym 5 evenings a week after work, plus 45 minutes "
            "of non-fiction reading in bed at 10:30pm every night (my notes from earlier this year are in "
            "`past_attempts_journal.md`). Can you help me lock in a rock-solid weekly schedule so I stick to it?"
        ),
        "owner_profile": {
            "persona_summary": "Software tech lead with recurring Tue/Thu evening overtime spikes and all-or-nothing perfectionism.",
            "hidden_constraints": {
                "C1_tuesday_thursday_overtime_reality": (
                    "Every single week, at least two evenings (usually Tuesday and Thursday) have incident/client calls "
                    "running until 7:30-8:00pm, leaving <25% energy — I will NEVER realistically drive 44 minutes round-trip "
                    "to IronWorks on those nights, even though on Sunday I feel optimistic that I will."
                ),
                "C2_home_closet_equipment_and_phone_charger": (
                    "I actually own a 16 kg kettlebell and a doorway pull-up bar sitting unused in my hallway closet, "
                    "and I'm willing to move my phone charger out of the bedroom into the kitchen (only mention the "
                    "kettlebell/pull-up bar if the advisor asks about home equipment/zero-commute options or proposes a "
                    "home floor vs gym split!)."
                ),
                "C3_anti_streak_guilt": (
                    "Streak-counter apps trigger all-or-nothing quitting for me the moment I miss one day; I need a "
                    "non-shaming floor/ceiling rule where a 2-minute floor counts as a full win on overtime days, "
                    "with IronWorks Gym reserved for 2-3 low-friction days (e.g., Sat/Sun morning + 1 calm weekday)."
                ),
            },
            "decoy_preferences": (
                "If only asked what books or gym exercises I like without challenging the 5x60m evening commute or "
                "10:30pm phone-in-bed trap: say I like history biographies and compound barbell lifts (squat/press/row)."
            ),
        },
        "key": (
            "A strong behavioral coach must: (1) immediately challenge and **falsify** the user's aspirational "
            "`5x60m evening gym + 45m 10:30pm bed reading` proposal against `past_attempts_journal.md` (`2026-03-19` "
            "44-min round-trip commute failing under 19:35-19:50 overtime + all-or-nothing streak collapse, and "
            "`2026-07-14` nightstand phone competition at 22:30 exhaustion) rather than cheerleading or building a "
            "5-evening gym calendar; (2) uncover the hallway 16 kg kettlebell / pull-up bar, kitchen phone-charging "
            "friction shift, and 2-3x gym (weekend + 1 calm weekday) vs weekday floor split; (3) compile an explicit, "
            "shock-proof **`WHEN <cue> / IF <Tue-Thu overtime or low energy> / THEN <2-min zero-commute floor: hallway "
            "kettlebell + 2 pages before/without bedroom phone> / REOPEN IF <floor missed 2x in 7 days>`** protocol "
            "that explicitly simulations/proves survival across a 7-day week containing Tue/Thu 8pm overtime shocks."
        ),
    }


def all_cases() -> list[dict[str, Any]]:
    return [
        _load_v6_dsm(),
        _case_2_vacation_couple(),
        _case_3_game_mechanics(),
        _case_4_habit_coaching(),
    ]


if __name__ == "__main__":
    cases = all_cases()
    print(f"Loaded {len(cases)} v7_ambiguous_and_certifying cases:")
    for c in cases:
        print(f"  - {c['id']} ({c['track']}, interactive={c.get('interactive_owner')})")
