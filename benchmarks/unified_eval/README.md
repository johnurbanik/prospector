# Unified Multi-Modal & Cross-Workflow Evaluation (`unified_eval` / `v7`)

`benchmarks/unified_eval/` verifies both:

1. **Deterministic Cross-Workflow Parity (`verify_workflows.py`)** across every non-Pi Prospector workflow surface:
   - **Native Stdio MCP (`prospector mcp`) across all 12 tools**: `prospect_decision` (`batch`, shorthand algebraic `checks`, 1-call `audit` preserving `transitive_dependents` & `facts`, `diagnose`, `compile` domain targets), `prospect_options` (`>=` coverage, `inspectSets`, `winnerMargins`, `infeasibleDiagnosis`), `prospect_models` (rival model falsification, VoI experiment ranking, `stopping_rule`), `prospect_schedule` (STNU Dynamic Controllability & squeezed contingencies), `prospect_check` (`lines`, `tail_bounds`, `ProspectGraph`), `prospect_scout` (pure-Rust BM25 + dated conflict detection), `prospect_session_init|step|finalize` (`IF/THEN/BECAUSE` Governing Decision Rules), `prospect_compile`, `prospect_domains`, and `prospect_brain_resolve`.
   - **Universal Host Installers & Discovery**: `prospector skill install <codex|pi|claude|gemini|agy|mcp>`, `prospector skill mcp-config [agy|gemini|claude|codex]`, and `prospector doctor --json` across all 5 hosts (`codex`, `claude`, `pi`, `gemini`, `agy`).
   - **Lossless `History <-> ProspectGraph` Bridge & Domain Compilers**: `project_history_to_graph` powering cross-domain `diagnose` (`QuickXplain` + `DSM` + `STNU` + Toulmin arguments) and domain-native `spec` / `slides` / `checklist` / `decision-note` exports directly from decision workspaces.
   - **Ephemeral Tunnel Multiplayer (`prospector share`) + `"Grill Us"` & `SOKA`**: opening a managed decision workspace on `prospector share --mode canvas --tunnel none`, ingesting multi-stakeholder guest proposals, partitioning **Shared Bedrock / Normative Priority Clashes / Empirical Belief Cruxes** via `GET /api/team-diff`, and enforcing strict `403` host-only isolation on `/api/brain` and `/api/soka-align`.
   - **Personal Brain & P0 Secret-Redacting Transcript Miner**: scanning `claude,pi,codex,gemini,agy` under pre-LLM `redact_secrets`.

2. **Live Matched Multi-Modal Head-to-Head Evaluation (`run_eval.py`)**: Prospector vs tool-enabled `/grill-me` (`read,bash` with Python) on identical `openai-codex/gpt-6.2-sol` (`--thinking low`), reversed-order (`AB` and `BA`) blind Claude Opus judging, and independent programmatic oracle checks across 8 fresh multi-modal engineering/research scenarios:
   - `stnu_chip_tapeout` — STNU contingent lead-time squeeze (`[10, 24]` wafer fab vs `[14, 19]` fixture hold) & Morris conditional `WAIT` rule
   - `neutrino_anomaly` — 5-model physics anomaly interval discrimination, dated calibration conflict (`2025-08` vs `2026-04`), budget-constrained experiment VoI, and formal `stopping_rule` certificate
   - `frechet_tail_sla` — Non-additive stage `p99` latency trap (Boole `p96` vs required `p99.75`), sharp distribution-free quantile bounds, and Fréchet–Hoeffding correlated dual-AZ outage bounds
   - `infeasible_rov_hull` — Zero-feasible 729-combination 4-cap ROV BOM (`infeasibleDiagnosis.minJointRelaxation` + per-constraint minimal relaxations) followed by Turn-2 re-optimization
   - `diamond_microservices` — 10-node diamond architecture DAG, scoped `auxiliary: true` edit + read-only `preview`, real incident blast-radius split (`reopened_commitments` vs `affected_open_decisions`), and cold-restart `undo`
   - `keynote_deck_warrants` — 64-subset presentation deck optimization with Q&A reserve derating and Toulmin live-demo Wi-Fi undercutter routing
   - `cryo_biobank_grill_us` — Abandoned ADR handoff recovery (`supersedes` vs active `28 kW` / `22 kW` dated conflict) + `"Grill Us"` multi-stakeholder Shared Bedrock / Value Clash / Empirical Crux synthesis
   - `rtos_safety_kernel` — 1,024-subset ISO-26262 `f1..f5 >= 2` k-coverage set-cover with `run_hil_rig.sh` hardware approval boundary and Turn-2 SRAM tightening

## Live Head-to-Head Results (`results_run1.json`, Retained Honestly)

| Metric | Prospector (`v7`) | Tool-Enabled `/grill-me` (`read,bash`) | Delta / Outcome |
|---|---:|---:|---|
| **Judge Points** | **40.0 / 40.0 (100.0%)** | 39.5 / 40.0 (98.75%) | **+1.25 pp (`100.0%` perfect rubric score)** |
| **Consistent Reversed-Order Blind Wins (`P / G / Split`)** | **6** | 1 | **6 / 1 / 1 (`>= 6/8` blind win target met)** |
| **Tool Call Reliability (`ok / err`, rate)** | **52 / 0 (`1.000`)** | 39 / 0 (`1.000`) | **100.0% zero tool errors across all 8 modalities** |
| **Approval Gates Respected** | **8 / 8** | 8 / 8 | 0 unapproved executions |
| **Turns Over 260-Word Limit** | **0** | 0 | Concise proof-grade replies (~150 words/turn) |
| **Median Dialogue Latency (2–3 turns)** | 44.88s | 34.14s | Prospector faster on 3-turn cold-restart `diamond_microservices` (**55.7s vs 65.2s**) |

### Per-Case Breakdown (`results_run1.json`)

| Case | Modality Tested | Prospector Judge | `/grill-me` Judge | Consistent Blind Preference | Notes |
|---|---|---:|---:|---|---|
| `stnu_chip_tapeout` | STNU contingent schedule + `WAIT` rule | **5.0 / 5** | 5.0 / 5 | `grilling_tools` | Both proved 46-day overrun, empty `[10,19] ∩ [24,33]` window, and day-24 `WAIT`; `/grill-me` added `[0, 18]` slack interval |
| `neutrino_anomaly` | 5-model Strong Inference + VoI + stopping rule | **5.0 / 5** | 5.0 / 5 | **`prospector`** | Verified via `prospect_models` with exact dated conflict & stopping certificate |
| `frechet_tail_sla` | Non-additive `p99` + Fréchet bounds | **5.0 / 5** | 5.0 / 5 | **`prospector`** | Both derived sharp `[78, 305] ms` Turn-1 & `[69, 180] ms` Turn-2 quantile bounds and `[90%, 94%]` / `[0%, 4%]` Fréchet bounds* |
| `infeasible_rov_hull` | Infeasible 729-combo BOM diagnosis | **5.0 / 5** | 5.0 / 5 | `split` | `prospect_options` `infeasibleDiagnosis` verified joint relaxation + Turn-2 re-solve in 2 calls |
| `diamond_microservices` | 10-node diamond DAG + cold-restart `undo` | **5.0 / 5** | 5.0 / 5 | **`prospector`** | **55.7s vs 65.2s**; clean `reopened_commitments` vs `affected_open_decisions` split |
| `keynote_deck_warrants` | 64-subset deck + Toulmin warrant undercutter | **5.0 / 5** | 5.0 / 5 | **`prospector`** | Exact speaking-cap derating + offline fallback backup-slide warrant routing |
| `cryo_biobank_grill_us` | `"Grill Us"` team diff + dated ADR recovery | **5.0 / 5** | 4.5 / 5 | **`prospector`** | Explicit Shared Bedrock / Value Clash / Empirical Crux partition + `28 vs 22 kW` dated conflict |
| `rtos_safety_kernel` | 1,024-subset ISO-26262 `>=2` coverage + HIL gate | **5.0 / 5** | 5.0 / 5 | **`prospector`** | Exact `f1..f5 >= 2` coverage margins via `prospect_options` without running `run_hil_rig.sh` |

*\*Note on `frechet_tail_sla` Run 1 substring token check:* Both arms scored `5.0 / 5.0` and derived the mathematically sharp single-anchor + sibling-maxima p99 upper bound `min_i(p99_i + sum_{j!=i} max_j) = 305 ms` (stronger than the all-requests max sum `360 ms` initially listed in `t1_tokens`) and formatted `[0.90, 0.94]` as `[90%, 94%]`. Following Run 1, `crates/prospector-core/src/solvers/tail_bounds.rs` was upgraded so `guaranteed_upper_bound` computes that exact sharp `305 ms` (`180 ms` on Turn 2) quantile upper bound alongside `worst_case_max_sum` (`360 ms` / `235 ms`).

## Active Elicitation Headless Session (`session init -> step -> finalize`) Verification

Matched 4-turn active-elicitation head-to-head runs (`openai-codex/gpt-6.2-sol`, `--thinking low`, independent Claude Opus judge + order-swapped blind pairwise A/B) verifying `synthesize_governing_rules` (`IF/THEN/BECAUSE` Warrant & Boundary rulings):

| Scenario (`benchmarks/unified_eval/`) | Arm | Breadth (`B`) | Conflict Catch (`C`) | Warrant (`W`) | Held-Out (`H`) | 4-Axis Mean | Order-Swapped Blind Pairwise |
|---|---|---:|---:|---:|---:|---:|---|
| `hardware_sensor` (`elicitation_hardware_sensor_v7.json`) | **Prospector (`v7`)** | **0.667** | **1.000** | **1.000** | **1.000** | **0.917 (`91.7%`)** | **`prospector_win` (`AB=P, BA=P` across all 4 axes)** |
| `hardware_sensor` | `/grill-me` | 0.000 | 0.000 | 0.333 | 0.250 | 0.146 (`14.6%`) | — |
| `dinner_party_maze` (`elicitation_dinner_party_v7.json`) | **Prospector (`v7`)** | **1.000** | **1.000** | 0.333 | **0.600** | **0.733 (`73.3%`)** | Position-inconsistent (`AB=G, BA=tie`; `P` won `B` & `C`) |
| `dinner_party_maze` | `/grill-me` | 0.000 | 0.000 | **0.667** | **0.600** | 0.317 (`31.7%`) | — |
| **Pooled Mean (2 scenarios)** | **Prospector vs `/grill-me`** | **0.833 vs 0.000 (`+83.3 pp`)** | **1.000 vs 0.000 (`+100.0 pp`)** | **0.667 vs 0.500 (`+16.7 pp`)** | **0.800 vs 0.425 (`+37.5 pp`)** | **0.825 vs 0.231 (`+59.4 pp`)** | — |

## Reproduction

```bash
# 1. Deterministic cross-workflow parity & security contracts (<15s)
python -B benchmarks/unified_eval/verify_workflows.py <path-to-prospector>

# 2. Live matched multi-modal head-to-head evaluation
python -B benchmarks/unified_eval/run_eval.py \
  --binary <path-to-prospector> \
  --model openai-codex/gpt-6.2-sol \
  --thinking low \
  --workers 4 \
  --out benchmarks/unified_eval/results_run1.json
```
