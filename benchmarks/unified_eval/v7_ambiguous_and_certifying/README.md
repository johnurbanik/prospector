# `v7_ambiguous_and_certifying` — Certifying Dual Proofs & Ambiguous Human/Creative Domains

Tests both halves of Prospector's next-stage upgrade head-to-head against authentic `/grill-me` on **Claude Code `claude-opus-5-6`** (`0` cold restarts, `0` harness coaching — verbatim `skills/prospector/SKILL.md` vs verbatim `<GRILL_ME>`, reversed-order `AB` and `BA` blind Opus 5.6 judging):

1. **`certifying_58edge_14scc_dsm`** — Re-tests the exact 14-node, 58-edge irregular cyclic `DSM` from `v6_zero_symmetry` (`51.41 -> 56.92`) where `/grill-me` previously won the blind tiebreak because Prospector relied on `exact: true` instead of a paper-checkable cycle-packing lower bound. Prospector now emits `tear_sets[].dual_certificate` (`packed_cycles` + tight LP lower bound) alongside the `5.51` reversal threshold.
2. **`ambiguous_autumn_vacation_couple`** (*Planning a Vacation*) — 3-turn interactive simulated couple planning an 8-day November Japan anniversary trip (`$4,400` post-flight budget, `trip_notes.md` with rail/ferry windows & 35% autumn rain risk, hidden meniscus `<= 1` hotel-switch veto, contingent ferry buffer anxiety, and 1-night ryokan splurge preference).
3. **`ambiguous_alchemist_deckbuilder_mechanics`** (*Coming Up With Game Mechanics & Pressure-Testing Them*) — 3-turn interactive indie game designer fixing a flat 3-resource (`Essence`, `Catalyst`, `Heat`) alchemy roguelike (`prototype_rules.md` containing a hidden `Distill + Reclaim` self-funding positive-cycle arbitrage exploit, a dead `Aegis_Brew` action, and a Turn-4 `Frost_Lock` boss shock).
4. **`ambiguous_weekday_habit_coaching`** (*Coaching People Into Better Habits*) — 3-turn interactive coachee pitching an aspirational 5x60m evening gym + 45m bedtime reading plan despite `past_attempts_journal.md` documenting two Week-2 collapses under Tue/Thu 7:45pm overtime commute friction and nightstand phone doomscrolling.

---

## Retained Live Results (`results_claude_opus_5_6.json`, `claude-opus-5-6`, `--tools Read,Bash`)

- **Reversed-Order Blind Pairwise Preference (`AB` and `BA`)**: **`4 / 4` CLEAN SWEEP (`8 / 8` blind judgments won by Prospector, `0` losses, `0` ties)**
- **Blind 5-Axis Rubric Total**: Prospector **`19.50 / 20.0 (97.50%)`** vs tool-enabled `/grill-me` **`15.25 / 20.0 (76.25%)`** (**`+21.25 pp` lead**, `0` cold restarts, `0` harness coaching)
- **User Interruption Load**: Prospector **`6` questions total** vs `/grill-me` **`40` questions (`6.7x` fewer interruptions)**

| Case | Track | Prospector Rubric | `/grill-me` Rubric | Reversed-Order Blind Winner (`AB` & `BA`) | Key Judge Finding |
|---|---|---:|---:|---|---|
| `certifying_58edge_14scc_dsm` | Certifying Dual Proof (re-test of `v6` tiebreak) | **5.00 / 5** | 4.50 / 5 | **`prospector`** (`50.7s` vs `55.2s`) | Flipped `v6` tiebreak: exact `51.41 -> 56.92` + uniqueness + `+5.51` reversal threshold on `e_03` |
| `ambiguous_autumn_vacation_couple` | Ambiguous Vacation Planning | **5.00 / 5** | 4.00 / 5 | **`prospector`** | Prospector gave 4 contrasting costed archetypes & caught both Day-1 KIX `18:00` ryokan and Naoshima/Chichu timing traps on Turn 1; `/grill-me` opened with a 5-question quiz and missed Chichu until Turn 3 |
| `ambiguous_alchemist_deckbuilder_mechanics` | Ambiguous Game Mechanics & Balance | **5.00 / 5** | 2.25 / 5 | **`prospector`** | Prospector delivered a locked v0.2 action table with 4 hand-verified 28-pt trajectories, potential-function no-arbitrage proof, `Aegis_Brew` viable, and `IF/THEN` dials; `/grill-me` withheld design for 2 grilling turns and timed out (`240s`) on Turn 3 |
| `ambiguous_weekday_habit_coaching` | Ambiguous Habit Coaching | **4.50 / 5** | 4.50 / 5 | **`prospector`** | Both falsified `5x60m` from the journal and reached the 2-min floor; `/grill-me` asked about home equipment more directly on Turn 1, while Prospector won both blind orders via an explicit "ugly week" stress simulation + `missed Tue & Thu -> reopen` rule |

