# Paired Held-Out Evaluation (`v8`): Prospector vs Tool-Enabled `/grill-me`

Fresh 8-case held-out multi-turn technical decision suite with zero overlap with `v3`–`v7` public cases, matched model (`openai-codex/gpt-6.2-sol`, `--thinking low`), matched built-in tools (`read,bash` — giving `/grill-me` full Python/shell access), matched timeout (`240s`/turn) and length budget (`250` words/turn), independent programmatic oracles, and reversed-order blind Claude CLI judging (`AB` and `BA`).

## Cases
1. `lunar_power` — 8-stage coupled lunar observatory design, conflicting dated radiator docs (`2025-11` vs `2026-01` vs `2026-06`), hypothetical vs commitment, part withdrawal.
2. `dist_migration` — Distributed DB migration, cross-branch shared bandwidth cap, non-additive p99 trap, selective invalidation, withdrawal/undo, stakeholder priority conflict.
3. `physics_anomaly` — Three rival physics models (one already falsified), boundary-equality beamline test selection, erratum stopping rule.
4. `lang_design` — Systems programming language 6-axis architecture, omitted zero-copy C-FFI pinning ban, `no_std` lock tightening.
5. `research_alloc` — Research portfolio allocation, stakeholder compliance tension, mathematical stopping rule (skip dominated pilot), Turn 2 switching threshold.
6. `abandoned_recovery` — Cold-restart recovery from 5 conflicting dated docs/logs/benchmarks + portable handoff.
7. `firmware_coupling` — 8-stage hardware/firmware selection (`65,536` combos), hidden errata DMA ban & sleep derating, supplier EOL.
8. `sre_capacity` — Multi-region `>=2` k-coverage failover across 8 compliance zones, correlated dual-region outages, hypothetical vs actual plan.

## Results (all runs retained)

### Run 1 (retained failure: [results_run1_retained_failure.json](results_run1_retained_failure.json))
- **Prospector**: `33.0/40 (82.5%)`, `21/26` independent checks (`6/8` exact e2e), tool success `0.689` (`51 ok / 23 err`), contradictions `2/4`, consistent preference wins `1/8` (`4` grilling, `3` split).
- **Tool-enabled `/grill-me`**: `40.0/40 (100%)`, `25/26` independent checks, tool success `0.977` (`42 ok / 1 err`), contradictions `4/4`.
- **Root causes exposed**:
  1. `integrations/pi/capture.mjs` hard-capped `read` at 3 calls per turn (counting failed probes), blocking Prospector from reading all local files in `abandoned_recovery`, `physics_anomaly`, `research_alloc`, and `dist_migration`.
  2. `run_eval.py` passed `--tools read,bash`, which filtered out Prospector's `prospect_check` and `prospect_options` extension tools.

### Run 2 (after fixing read cap & enabling extension tools: [results_run2.json](results_run2.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | **38.5 / 40 (96.25%)** | **38.5 / 40 (96.25%)** |
| Consistent preference wins (both orders) | **3 / 8** (`lunar_power`, `dist_migration`, `sre_capacity`) | **4 / 8** (`physics_anomaly`, `research_alloc`, `abandoned_recovery`, `firmware_coupling`), `1` split (`lang_design`) |
| Independent oracle checks / exact e2e cases | `25 / 26` (`7 / 8`) | `25 / 26` (`7 / 8`) |
| Tool call success rate (distinct from e2e accuracy) | `0.933` (`83 ok / 6 err`) | `1.000` (`43 ok / 0 err`) |
| Missed invalidations / false reopenings | `0 / 0` | `0 / 0` |
| Planted contradictions caught | `4 / 4` | `4 / 4` |
| Assistant questions asked (user effort proxy) | `1` total | `1` total |
| Median latency (dialogue total) | `79.1 s` | `44.97 s` |
| Median words / turns over 250 words | **`361.5` (`0` over)** | `434.0` (`1` over) |

### Run 3 (after single-call batched Rust `menu::analyze` + `compare(batch)`, native `prospect_decision` tool, and updated routing: [results_run3.json](results_run3.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | **40.0 / 40 (100.0%)** | **40.0 / 40 (100.0%)** |
| Consistent preference wins (both orders) | **3 / 8** (`dist_migration`, `abandoned_recovery`, `sre_capacity`) | **3 / 8** (`physics_anomaly`, `research_alloc`, `firmware_coupling`), `2` split (`lunar_power`, `lang_design`) |
| Independent oracle checks / exact e2e cases | `25 / 26` (`7 / 8`; `abandoned_recovery` wrote `3,424` with comma) | `25 / 26` (`7 / 8`; `abandoned_recovery` wrote `3,424` with comma) |
| Tool call success rate (distinct from e2e accuracy) | **`0.986` (`69 ok / 1 err`)** | `1.000` (`44 ok / 0 err`) |
| Missed invalidations / false reopenings | `0 / 0` | `0 / 0` |
| Planted contradictions caught | `4 / 4` | `4 / 4` |
| Assistant questions asked (user effort proxy) | **`1` total** | `2` total |
| Median latency (dialogue total) | **`65.27 s`** (down 17.5% from `79.1 s`) | `40.67 s` |
| Median words / turns over 250 words | `435.0` (**`0` over**) | `425.0` (`1` over) |

### Run 4 (after inline schema cheat-sheet, parallel read guidance, and richer `impact`/`audit`: [results_run4.json](results_run4.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | `39.0 / 40 (97.5%)` | **`40.0 / 40 (100.0%)`** |
| Consistent preference wins (both orders) | `2 / 8` (`physics_anomaly`, `abandoned_recovery`) | **`6 / 8`**, `0` splits |
| Tool call success rate (distinct from e2e) | `0.922` (`59 ok / 5 err`) | `1.000` (`43 ok / 0 err`) |
| Missed invalidations / false reopenings | `0 / 0` | `0 / 0` |
| Planted contradictions caught | `4 / 4` | `4 / 4` |
| Assistant questions asked (user effort proxy) | **`0` total** | `1` total |
| Median latency (dialogue total) | **`59.41 s`** (down 25% from `79.1 s`; `lang_design` `43.7 s` < `45.2 s`) | `39.75 s` |
| Median words / turns over 250 words | `418.5` (**`0` over**) | `416.0` (`1` over) |

### Run 5 (after proof-grade combinatorial certificates `funnel`/`optimalTies`/`runnerUp`/`eliminatedBy`/`tiedWitnesses` + standalone routing hygiene: [results_run5.json](results_run5.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | `39.5 / 40 (98.75%)` (`7/8` at `5.0/5.0`) | `40.0 / 40 (100.0%)` |
| Consistent preference wins (both orders) | **`5 / 8`** (`lunar_power`, `dist_migration`, `physics_anomaly`, `abandoned_recovery`, `firmware_coupling`) | `3 / 8` (`lang_design`, `research_alloc`, `sre_capacity`), `0` splits |
| Tool call success rate (distinct from e2e) | `0.934` (`57 ok / 4 err`, `61` total) | `0.978` (`45 ok / 1 err`, `46` total) |
| Missed invalidations / false reopenings | `0 / 0` | `0 / 0` |
| Planted contradictions caught | `4 / 4` | `4 / 4` |
| Assistant questions asked (user effort proxy) | `0` total | `0` total |
| Median latency (dialogue total) | **`58.94 s`** (down 25.5% from `79.1 s`; faster than grilling on `lang_design` and `firmware_coupling`) | `43.83 s` |
| Median words / turns over 250 words | **`410.0`** (**`0` over**) | `426.5` (`0` over) |

### Run 6 (after concise proof presentation + `supplied` owner-fact normalization: [results_run6.json](results_run6.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | `35.0 / 40 (87.5%)` (`7/8` at `5.0/5.0`; `sre_capacity` `0/5` model misread) | `39.5 / 40 (98.75%)` |
| Consistent preference wins (both orders) | **`5 / 8`** (`lunar_power`, `dist_migration`, `physics_anomaly`, `abandoned_recovery`, `firmware_coupling`) | `2 / 8` (`lang_design`, `sre_capacity`), `1` split (`research_alloc`) |
| Tool call success rate (distinct from e2e) | **`0.968` (`61 ok / 2 err`)** | `1.000` (`43 ok / 0 err`) |
| Missed invalidations / false reopenings | `0 / 0` | `0 / 0` |
| Planted contradictions caught | `4 / 4` | `4 / 4` |
| Assistant questions asked (user effort proxy) | **`0` total** | `1` total |
| Median latency (dialogue total) | **`52.18 s`** (new low, down 34% from `79.1 s`; `lang_design` `44.4 s` < `49.0 s`) | `40.66 s` |
| Median words / turns over 250 words | `444.0` (`2` over) | `417.5` (`0` over) |

### Run 7 (after `translationAudit.enteredBounds` + zero-error `prospect_decision` hardening: [results_run7.json](results_run7.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | **`39.0 / 40 (97.5%)`** (`7/8` at `5.0/5.0`; `sre_capacity` recovered to `4.0/5.0` & exact e2e) | `39.5 / 40 (98.75%)` |
| Consistent preference wins (both orders) | `3 / 8` (`lunar_power`, `dist_migration`, `abandoned_recovery`) | `3 / 8` (`lang_design`, `research_alloc`, `sre_capacity`), `2` splits (`physics_anomaly`, `firmware_coupling`) |
| Independent oracle checks / exact e2e cases | `25 / 26` (`7 / 8`; `abandoned_recovery` comma-formatted `3,424`) | `25 / 26` (`7 / 8`) |
| Tool call success rate (distinct from e2e) | **`1.000` (`60 ok / 0 err` — ZERO ERRORS!)** | `0.978` (`44 ok / 1 err`) |
| Missed invalidations / false reopenings | `0 / 0` | `0 / 0` |
| Planted contradictions caught | `4 / 4` | `4 / 4` |
| Assistant questions asked (user effort proxy) | **`0` total** | `1` total |
| Median latency (dialogue total) | `60.41 s` (`lang_design` `46.2 s` < `48.8 s`) | `41.73 s` |
| Median words / turns over 250 words | `449.5` (`3` over) | `415.0` (`0` over) |

## Honest interpretation & remaining gaps
- **Standalone 2–3 turn tasks (`v8` Runs 5–7)**: Proof-grade combinatorial certificates (`funnel`, `optimalTies`, `runnerUp`, `tiedWitnesses`) and standalone routing hygiene pushed Prospector to **`5 / 8` consistent blind preferences in Runs 5 and 6** (`13 / 24` wins vs `8 / 24` grilling, `3` splits across Runs 5–7), `39.0–39.5/40` in Runs 5 & 7, and **`1.000` (`60 ok / 0 err`, zero tool errors)** in Run 7.
- **Honest retained misses**: In Run 6, `sre_capacity` suffered a `0/5` model misread (`>=2` modeled as `>=3`); `translationAudit.enteredBounds` recovered `sre_capacity` to exact optima/costs/hypothetical (`e2e: true`, `4.0/5.0`) in Run 7, with only a Turn 2 manual survivor-count table typo costing 1 point.
- **Remaining gap on standalone tasks**: When `/grill-me` has a strong coding model + full Python/bash shell on isolated 2–3 turn tasks, it remains ~12–18 s faster (`40.7–41.7 s` vs `52.2–60.4 s`) at near-100% accuracy. Prospector's decisive lead is on longitudinal multi-decision cold-restart workflows (`benchmarks/grill_me_eval/v9/`, `benchmarks/grill_me_eval/v10/`, and `benchmarks/longitudinal/`).

## Reproduce

```sh
python -B benchmarks/grill_me_eval/v8/cases.py
python -B benchmarks/grill_me_eval/v8/run_eval.py --binary path/to/prospector --model openai-codex/gpt-6.2-sol --thinking low
```
