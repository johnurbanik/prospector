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

## Honest interpretation & remaining gaps
- **Quality target (`>=20 pp` lead and `>=6/8` preference wins)**: **NOT met** on standalone 2–3 turn tasks when `/grill-me` has full Python/bash access (`0.0 pp` tie at `96.25%`, `3/8` vs `4/8` preference).
- **Where Prospector helped**: Prospector beat tool-enabled `/grill-me` on `dist_migration` (`5.0` vs `4.0`, where grilling contradicted its own arithmetic in the headline), won preference on `lunar_power` and `sre_capacity` (zero errors on 9-column `>=` coverage via `prospect_options`), stayed 17% more concise (`0` turns over 250 words), and kept calibration tighter on `abandoned_recovery` (avoiding premature commitment).
- **Remaining gaps**:
  1. Prospector's median latency (`79.1s` vs `44.97s`) is higher when the model calls both `prospect_options`/`prospect_check` and redundant `bash` scripts, or calls `prospect_options` on non-additive 3-model problems (`physics_anomaly`, `abandoned_recovery`).
  2. Judge preferred clean scannable tables of rejected options' explicit predictions (`physics_anomaly`, `research_alloc`) and explicit superseded-history lists in handoffs (`abandoned_recovery`) over dense inline exclusion lists.
  3. On short 2–3 turn standalone sessions with a strong coding model + Python shell, Prospector's primary structural advantage lies in **longitudinal multi-decision state** (see `benchmarks/longitudinal/`), not out-computing Python on isolated 2-turn scripts.

## Reproduce

```sh
python -B benchmarks/grill_me_eval/v8/cases.py
python -B benchmarks/grill_me_eval/v8/run_eval.py --binary path/to/prospector --model openai-codex/gpt-6.2-sol --thinking low
```
