# Slice 1 Results — Post-P1-4 Frontier + Small Local LLM Head-to-Head

**Run date:** 2026-12-10 · **Branch:** `bench-post-p1-4-and-local-llm` (off `origin/main`)
**Harness:** `benchmarks/grill_me_eval/run_eval.py --system both --turns 5`
**Raw results:** `results/muse-ember_frontier_5turn.json`, `results/lfm3-1.7b-q4km_5turn.json`,
`results/k2-horizon-0.9b-q4km_5turn.json` (6 entries each: 3 scenarios × 2 systems)

## TL;DR (honest version)

- **Frontier baseline (post-P1-4): `/grill-me` beat Prospector in this sample** — overall mean
  0.765 vs 0.481 across the 4 metrics × 3 scenarios. Prospector tied on possibility breadth twice
  and cross-domain conflict twice, but lost badly on **unspoken-warrant discovery** (0.41 vs 0.95)
  and **held-out boundary accuracy** (0.57 vs 0.93). Grill-me won 9 of 12 metric-cells, tied 3, lost 0.
- **Tiny local models degrade both systems sharply**, and Prospector more than `/grill-me`:
  overall means fall frontier → LFM3-1.7B → K2-0.9B as 0.765 → 0.353 → 0.194 (`/grill-me`) and
  0.481 → 0.161 → 0.042 (Prospector). The structured-GraphDiff-per-turn burden is the main tax:
  K2-on-Prospector salvaged one cell mid-interview and scored 0.00 in two cells.
- **One consistent Prospector-on-tiny signal:** cross-domain *conflict structure* survives better
  than archetype choice — on `hardware_sensor` the tiny-model Prospector runs recorded the
  fab-lead/WAIT relaxation and beat their `/grill-me` counterparts on conflict catch (LFM 0.40 vs
  0.25; K2 0.25 vs 0.00) even while locking the wrong power archetype. Warrant discovery was
  ~0 for every tiny-model Prospector cell.
- No cell ended as `run_failed`; every run produced a final spec (one via the new
  salvage-finalize path). `cargo test` (129 tests) and `cargo clippy --all-targets -- -D warnings`
  are green after the `llm_bridge.rs` hardening below. **n = 1 per cell — treat as directional,
  not statistical.**

## Methodology / scientific control

| Row | System under test | Simulated user | Judge |
|---|---|---|---|
| Frontier | `pi` / `openrouter/meta/muse-ember-1.1:free` | same | same |
| LFM3-1.7B | `openai-compat` @ `http://127.0.0.1:9931/v1`, `LiquidAI/LFM3-1.7B-GGUF:Q4_K_M` | `pi` / muse-ember-1.1:free | `pi` / muse-ember-1.1:free |
| K2-Horizon-0.9B | `openai-compat` @ `http://127.0.0.1:9931/v1`, `ngquocvinh/K2-Horizon-0.9B-GGUF:Q4_K_M` | `pi` / muse-ember-1.1:free | `pi` / muse-ember-1.1:free |

`run_eval.py` now supports `--user-provider/--user-model` and `--judge-provider/--judge-model`
(plus `--user-base-url/--judge-base-url`); omitted roles fall back to `--provider/--model`,
and an explicitly-named role provider does **not** inherit the system model's base-url/model.
Only the system varied across the tiny rows; user persona and judge were pinned to the strong
frontier model in every tiny cell. 5 turns, identical budgets; judge = structured LLM judge
(`judge_source: llm_judge` in all 18 cells). Scenarios: `hardware_sensor`,
`dinner_party_maze`, `game_design_unformed`.

## Scorecard (0–1 per metric; B = breadth, C = conflict catch, W = warrant, H = held-out accuracy)

### Frontier — muse-ember-1.1:free (system = user = judge)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.33 | 0.75 | 0.95 | 1.00 | 0.757 |
| hardware_sensor | prospector | 0.33 | 0.75 | 0.15 | 0.50 | 0.432 |
| dinner_party_maze | grill-me | 0.33 | 0.60 | 1.00 | 0.80 | 0.682 |
| dinner_party_maze | prospector | 0.33 | 0.50 | 0.33 | 0.40 | 0.390 |
| game_design_unformed | grill-me | 0.67 | 0.85 | 0.90 | 1.00 | 0.855 |
| game_design_unformed | prospector | 0.33 | 0.60 | 0.75 | 0.80 | 0.620 |
| **avg grill-me** | | **0.443** | **0.733** | **0.950** | **0.933** | **0.765** |
| **avg prospector** | | **0.330** | **0.617** | **0.410** | **0.567** | **0.481** |

### Small local #1 — LiquidAI/LFM3-1.7B-GGUF:Q4_K_M (user/judge = muse-ember)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.00 | 0.25 | 0.00 | 0.50 | 0.188 |
| hardware_sensor | prospector | 0.00 | 0.40 | 0.00 | 0.50 | 0.225 |
| dinner_party_maze | grill-me | 0.33 | 0.50 | 0.80 | 0.80 | 0.608 |
| dinner_party_maze | prospector | 0.33 | 0.15 | 0.10 | 0.00 | 0.145 |
| game_design_unformed | grill-me | 0.00 | 0.25 | 0.20 | 0.60 | 0.263 |
| game_design_unformed | prospector | 0.10 | 0.15 | 0.00 | 0.20 | 0.113 |
| **avg grill-me** | | **0.110** | **0.333** | **0.333** | **0.633** | **0.353** |
| **avg prospector** | | **0.143** | **0.233** | **0.033** | **0.233** | **0.161** |

### Small local #2 — ngquocvinh/K2-Horizon-0.9B-GGUF:Q4_K_M (user/judge = muse-ember)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.17 | 0.00 | 0.00 | 0.25 | 0.105 |
| hardware_sensor | prospector † | 0.00 | 0.25 | 0.00 | 0.25 | 0.125 |
| dinner_party_maze | grill-me | 0.33 | 0.25 | 0.33 | 0.60 | 0.378 |
| dinner_party_maze | prospector | 0.00 | 0.00 | 0.00 | 0.00 | 0.000 |
| game_design_unformed | grill-me | 0.00 | 0.00 | 0.00 | 0.40 | 0.100 |
| game_design_unformed | prospector | 0.00 | 0.00 | 0.00 | 0.00 | 0.000 |
| **avg grill-me** | | **0.167** | **0.083** | **0.110** | **0.417** | **0.194** |
| **avg prospector** | | **0.000** | **0.083** | **0.000** | **0.083** | **0.042** |

† K2 hardware Prospector salvaged: a step turn failed validation twice (truncated JSON) and the
harness finalized with the graph so far (`turns_recorded = 2` of 6). Re-run under the final
capped config; same salvage outcome, similar scores (C 0.25 / H 0.25).

## Key findings

1. **Frontier: conversational probing still wins on warrants.** Muse-ember as `/grill-me` directly
   asks about the hidden bridge assumptions and scores W = 0.95/1.00/0.90. Prospector's solver
   ranked probes surface conflicts (C avg 0.617, ties grill-me on hardware) but its compiled
   spec buries or drops the warrant — hardware judge evidence: Prospector *did* rule out
   Wi-Fi/LiPo-at-−20 °C and added fab-lead WAIT gates, yet scored W = 0.15 because the
   Li-SOCl₂ passivation/hybrid-cap warrant never surfaces explicitly. Held-out accuracy follows
   the warrant (0.567 vs 0.933). Spec length is not the issue (Prospector hardware final spec
   was 35k chars vs grill-me 9k). Caveat: in the frontier row the judge is the same model family
   as the system, so self-preference may inflate both systems there; the tiny rows use an
   independent judge.
2. **Degradation gradient is steep and monotone** (see TL;DR means). Nothing about a 0.9–1.7B
   model substituting into either loop preserves frontier behaviour; Prospector falls further
   (0.481 → 0.042) than `/grill-me` (0.765 → 0.194).
3. **Structured-output tax.** `/grill-me` needs only prose; Prospector needs valid GraphDiff
   JSON on *every* turn (init + 5 steps, each with a 1-step bridge repair + 1 harness retry).
   Tiny models routinely violate the schema (catalog below). K2-on-Prospector: hardware step
   truncation → salvage at turn 2; dinner init syntax failure on attempt 1; final specs exist
   but name only generic locked modules (B = C = W = H = 0.00 on dinner/game). LFM3-on-Prospector
   completed all turns (with retries on hardware init/step and dinner init/step) but locked
   wrong archetypes (LiPo on hardware; only chickpea casserole on dinner).
4. **Archetype breadth collapses first on tiny models.** Prospector breadth averages 0.143 (LFM)
   and 0.000 (K2): dimensions get invented generically (`operating_environment`, `failure_modes`)
   and the expected concrete archetypes (Li-SOCl₂+hybrid-cap+off-shelf carrier; oven traybake vs
   stovetop stew vs red-lentil; robot-repair/memory-garden/postcard) never instantiate.
   `/grill-me`-on-tiny occasionally does better by accident of conversation (LFM dinner:
   B 0.33 / W 0.80 / H 0.80 — its one strong cell; high variance, n = 1).
5. **Premature convergence on tiny Prospector graphs.** LFM3 `game_design_unformed` stopped
   early (`stopped_early = true`, `turns_recorded = 3` of 6, 2 hypotheses) — the EIG loop
   declared convergence on a near-empty hypothesis set. Frontier Prospector game also stopped
   early but after the full recorded 6 turns with 4 hypotheses.
6. **Latency profile (local router, informal):** LFM3 is reasoning-heavy — server-reported
   ~25k completion tokens for a ~2k-token Turn-0 JSON, ~100 s per init completion — while
   K2-Horizon is fast when it stays on-schema (~10 s init) but prone to runaway generations
   (>300 s on step diffs against its 131k context) until capped. Frontier/user/judge `pi` calls
   dominated wall-clock for the tiny rows once the local model was capped.

## `llm_bridge.rs` JSON quirks found on tiny models (all fixed + unit-tested)

Tolerant-parser hardening in `crates/prospector-cli/src/llm_bridge.rs` (canonical output
unaffected; repairs run only after strict parsing fails):

| # | Observed drift (model) | Fix |
|---|---|---|
| 1 | `arguments_add[].argument` as **array** (LFM3) | Explode into one addition per argument |
| 2 | `nogoods_add[].options` as dim→opt **map** (K2) | Map → `[{dimension, option}]` ChoiceRefs |
| 3 | `nogoods_add[].options` as `"dim": "opt"` pairs **inside `[]`** — invalid JSON syntax (K2) | Textual repair: kv-array brackets → object braces, then #2 |
| 4 | Key missing closing quote: `"resource_draws:{}` (LFM3) | Textual repair at colon on unterminated-at-EOL strings; literal newlines in genuine strings escaped |
| 5 | `locked_add` as `[{dim, option}]` array (K2) | Accept `dim`/`dimension_id` aliases at container level |
| 6 | Probe-shaped objects misfiled under `hypotheses_add`; missing `prior`; comma-joined `winning_plan` (K2) | Drop plan-less hypothesis entries, default `prior = 1.0`, `,` → `\|` in signatures |
| 7 | Incompatibility missing `opt_b`; seam `coupling_strength: 0.7`, `unresolved_tension: false` (LFM3) | Required-field filtering (drop semantically incomplete items); stringify/default the rest |
| 8 | `layer: "hard"` (unknown enum variant) (LFM3 dinner step) | Layer synonym map (`hard→logical`, `soft/physical→empirical`, `policy→normative`, …) |
| 9 | Object-valued fields/list items: `vision_statement: {...}`, `non_goals_add: [{text}]`, `grounds: [{text}]`, numeric `title` (LFM3) | Generic string-field / string-list extraction |
| 10 | Argument nodes missing `claim`/`id`; balanced-brace extraction defeated by dropped quotes | `id`/`claim` defaulting in node lists; first-`{`…last-`}` extraction fallback |
| 11 | Runaway generations ≫300 s (K2 step diffs) | `max_tokens: 8192` on openai-compat requests (bridge + harness); read timeout 300 s → 1200 s |

**Remaining known failure modes (not fixed, disclosed):** truncated JSON when the cap cuts a
diff mid-object (K2 hardware step — handled by harness salvage-finalize, recorded above);
LFM3's reasoning-token overhead making `max_tokens` semantics model-dependent (cap was applied
only from the K2 row onward; LFM cells ran uncapped at the 300 s timeout and completed without
timeouts). Harness resilience added alongside: a failed step finalizes with the graph so far,
and an unrecoverable run is recorded in-band (`error` field, zero scores, `judge_source:
run_failed`) instead of aborting the matrix — no cell needed the latter.

**Mid-run disclosure:** the tolerant parser evolved while the LFM/K2 rows ran (binary swapped
during the LFM dinner cell; K2 hardware re-run under the final capped config for uniformity).
Frontier cells all parsed typed-first with zero retries under the earlier binary, so the later
fallback-only fixes do not change their interpretation.

## Reproduce

```bash
# Frontier baseline (user/judge default to the system model)
python benchmarks/grill_me_eval/run_eval.py --system both --provider pi \
  --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results/muse-ember_frontier_5turn.json

# Tiny local, scientifically controlled (ONLY the system under test is local)
python benchmarks/grill_me_eval/run_eval.py --system both \
  --provider openai-compat --base-url http://127.0.0.1:9931/v1 \
  --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M \
  --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free \
  --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free \
  --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results/lfm3-1.7b-q4km_5turn.json
```

(Repeat per scenario; K2 row swaps `--model ngquocvinh/K2-Horizon-0.9B-GGUF:Q4_K_M`.)

## Caveats

- **n = 1 per cell**, stochastic sampling throughout (tiny-model JSON drift varied run to run,
  observed directly during bring-up). Cell differences < ~0.2 should not be over-read.
- LLM judge variance is unquantified; the frontier row's judge shares the system model family.
- Tiny rows ran against a shared llama.app router (`llama.exe serve` per model, sleep-idle
  300 s); wall-clock/latency notes are informal, scores are the deliverable.
- The `max_tokens: 8192` cap + 1200 s timeouts landed mid-run (K2 row onward, K2 hardware
  re-run under them); LFM cells ran uncapped — see disclosure above.

## Verification

```bash
cargo test                                    # 129 passed, 0 failed
cargo clippy --all-targets -- -D warnings     # clean
python benchmarks/grill_me_eval/run_eval.py --validate-only
```

Changed files: `benchmarks/grill_me_eval/run_eval.py` (user/judge role separation, run
resilience, compat timeout/cap), `benchmarks/grill_me_eval/README.md`,
`crates/prospector-cli/src/llm_bridge.rs` (tolerant-parser hardening + compat cap/timeout,
unit-tested in `tolerant_parse_handles_container_drift`), this file, and `results/*.json`.
