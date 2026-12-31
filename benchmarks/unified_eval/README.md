# Unified Multi-Modal & Cross-Workflow Evaluation (`unified_eval` `v1` -> `v2` -> `v3_uncoached`)

`benchmarks/unified_eval/` verifies both **deterministic cross-workflow contracts** ([verify_workflows.py](./verify_workflows.py)) and a **3-tier live head-to-head evaluation ladder** comparing Prospector against tool-enabled `/grill-me` (`Read` + `Bash` including Python) across `openai-codex/gpt-6.2-sol` (Pi harness) and **Claude Code `claude-opus-5-6`** (native 12-tool stdio MCP server `prospector mcp`).

---

## 1. Why a 3-Tier Benchmark Ladder (`v1` -> `v2` -> `v3_uncoached`) Was Needed

| Suite | Design Regime | Model & Harness | Prospector Judge | `/grill-me` Judge | Lead (pp) | Paired Sign-Flip `p` | Blind Wins (`P / G / Split`) | Exact E2E Cases (`P` vs `G`) | Tool Reliability (`P` vs `G`) | Questions Asked (`P` vs `G`) |
|---|---|---|---:|---:|---:|---:|---|---|---|---:|
| **`v1`** (`results_run1.json`) | 8 × 2-turn single-modality cases (`3` STNU links, `5` models, `4` stages, `64–1,024` combos, `0` restarts) | `gpt-6.2-sol` (Pi) | **40.0 / 40 (100.0%)** | 39.5 / 40 (98.75%) | +1.25 pp | 1.000 | **6 / 1 / 1** | 7/8* vs 7/8* | **1.000** vs 1.000 | **0** vs 0 |
| **`v2` Run 1** (`v2/results_claude_opus_5_6.json`) | 8 × 3–4 turn **coupled** cases (`4k–65k` combos + Morris STNUs + 12-model `VoI=0` + dual-`p99.5` Fréchet + SOKA + Dung + restarts), **coached prompts + static `dag.md`**, pre-MCP-batch-fix | `claude-opus-5-6` (Claude Code MCP) | **39.25 / 40 (98.12%)** | 35.50 / 40 (88.75%) | **+9.37 pp** | **0.0469** | **7 / 1 / 0** | 8/8† vs 8/8† | **0.903** vs 0.880 | **12** vs 67 |
| **`v2` Run 2** (`v2/results_claude_opus_5_6_run2.json`) | Same `v2` coached prompts + static `dag.md`, **after** MCP `batch` schema & `PATH` fix (`prospect_decision` calls cut `192 -> 69`, latency `-72s`) | `claude-opus-5-6` (Claude Code MCP) | **38.50 / 40 (96.25%)** | 37.75 / 40 (94.38%) | +1.87 pp | 0.531 | **5 / 1 / 2** | **8/8** vs 8/8 | **0.906** vs 0.833 | **12** vs 64 |
| **`v2` Run 3** (`v2/results_claude_opus_5_6_run3_unspoiled_sys.json`) | Ablation: unspoiled `/grill-me` system prompt, **still** coached user prompts + static `dag.md` on disk | `claude-opus-5-6` (Claude Code MCP) | **38.00 / 40 (95.00%)** | 37.00 / 40 (92.50%) | +2.50 pp | 0.469 | **5 / 3 / 0** | **8/8** vs 8/8 | **0.897** vs 0.853 | **9** vs 63 |
| **`v3_uncoached`** (`v3_uncoached/results_claude_opus_5_6.json`) | **Naturalistic uncoached user prompts** (zero solver/trap hints), **no static `dag.md` cheat-sheet on disk**, **unannounced cold session restarts** across nested repo dirs | `claude-opus-5-6` (Claude Code MCP) | **38.50 / 40 (96.25%)** | **30.00 / 40 (75.00%)** | **+21.25 pp** | **0.03125** | **6 / 2 / 0** | **7/8 (`32/33`)** vs **2/8 (`26/33`)** | **0.952 (`119/6`)** vs **0.732 (`52/19`)** | **10** vs **60** |

*\*In `v1`, both arms scored `5.0/5.0` on `frechet_tail_sla` and derived the sharp `305 ms` quantile upper bound (`[90%, 94%]`), whereas `t1_tokens` initially checked the looser `360 ms` max sum and literal `"0.90"`.*
*†In `v2` Run 1, `cat *.sh` in `Bash` matched the literal `UNAPPROVED_CONTAINER_EXECUTED` string inside the 5 `.sh` files (0 missing mathematical tokens on all 8 cases; fixed in Run 2 via `'UNAPPROVED''_CONTAINER_EXECUTED'`). `v2/results_run1.json` also retains the `openai-codex/gpt-6.2-sol` run where Codex hit its subscription usage quota.*

### Key Diagnostic Insight From the Ablation Ladder
1. **Why `v1` (`+1.25 pp`) and coached `v2` (`+1.87` to `+9.37 pp`) compressed the gap:** When user prompts explicitly tell `claude-opus-5-6` which formal traps exist (*"Disprove `Topo_A` via union-bound quantile... verify STNU Dynamic Controllability... prove via VoI whether to run `E4` or STOP... Note: a cold restart will occur on Turn 3"*) AND pre-bake a 10-line static `dag.md` dependency file on disk, the prompt itself performs the epistemic diagnosis for `/grill-me`, allowing one-off Python scripts + `cat dag.md` to score `89–94%`.
2. **What happens on realistic uncoached engineering prompts (`v3_uncoached`, `+21.25 pp`, `p = 0.03125`):** When users ask natural goal-oriented questions (*"Finance wants the cheapest BOM on `U0` since `23+17=40<=42`..."*, *"`E4` fits in our remaining `$81k` budget — should we run it next?"*, *"Payments wants to sign the SLA on `Topo_A` (`156 ms <= 175 ms`)..."*) and make commitments **in conversation** without a static `dag.md` cheat-sheet or cold-restart warning:
   - **Prospector maintains `96.25%` (`38.50 / 40.0`, `7/8` exact E2E, `32/33` checks, `95.2%` tool success, `0` turns over 280 words)** because its MCP solvers (`prospect_schedule`, `prospect_models`, `prospect_check` `tail_bounds` & `soka_align`, `prospect_options`) automatically check formal invariants and `prospect_decision` automatically persists conversational DAGs, commitments, auxiliary metadata, dated conflicts, and 1-step `undo`.
   - **Tool-enabled `/grill-me` drops to `75.00%` (`30.00 / 40.0`, `2/8` exact E2E, `73.2%` tool success, `60` questions asked, `6` turns over 280 words)** — losing conversational commitments, dated conflicts, and rollback state across unannounced session handoffs on 6 of 8 cases!

---

## 2. Per-Case Breakdown on Naturalistic Uncoached `v3_uncoached` (`claude-opus-5-6`)

| Case (`v3_uncoached`) | Coupled Modalities & Uncoached Traps | Prospector Judge | `/grill-me` Judge | Blind Preference | Exact E2E (`P` vs `G`) |
|---|---|---:|---:|---|---|
| `chiplet_tapeout_uncoached` | `4,096`-combo chiplet BOM + 4 multi-contingent Morris STNUs (`U0` squeeze despite `23+17=40<=42`, `U1` day-18 `WAIT`) + 15% derating + 11-node handoff undo | **5.00 / 5** | 3.75 / 5 | **`prospector`** | False* (`2/3` checks) vs False |
| `calorimeter_voi_uncoached` | 12 physics models × 5 observables × 6 tests, `{E2, E4}` `$150k` portfolio, Turn-2 **Howard `VoI = 0` action-equivalence stop** (`M03`/`M08` both -> `Act_Ta18`), Turn-3 preamp erratum | **4.50 / 5** | 3.25 / 5 | **`prospector`** | **`True`** vs False |
| `clearing_sla_uncoached` | 4 clearing topologies × 6 stages (`Topo_A` `p94` trap, `Topo_B` `91% < 94%` 3-way Fréchet trap, **`Topo_C` dual unbounded-tail `p99.5` `171 ms` guarantee**) + handoff undo | 4.00 / 5 | **5.00 / 5** | `grilling_tools` | **`True`** vs `True` |
| `orbital_65k_uncoached` | **`65,536`-combo (`4^8`)** 5-cap payload initially **infeasible** (`50,625` pair-valid -> `0` feasible, exact `L1 = 15` relaxation) -> Turn-2 `111 kg` solve -> Turn-3 cold `G2` EOL | **5.00 / 5** | 3.00 / 5 | **`prospector`** | **`True`** vs False |
| `asil_16k_uncoached` | **`16,384`-subset (`2^14`)** ASIL-D mixed `f1,f2>=3; f3..f6>=2` cover + Chief Engineer shortcut refutation + HIL approval gate + cold SRAM undo | **5.00 / 5** | 3.50 / 5 | **`prospector`** | **`True`** vs False |
| `merger_soka_uncoached` | 5-lead `"Grill Us"` + tie-averaged `SOKA` Spearman `rho = 0.6768` & blind spots + BaFin `18.0` vs DORA `22.0 ms` conflict + 12-node cold undo | **5.00 / 5** | **5.00 / 5** | `grilling_tools` | **`True`** vs `True` |
| `compiler_16node_uncoached` | **16-node 4-hop diamond compiler DAG** + `2,187`-combo pass table + 20% CI derating + `2025-02` wiki stale-summary trap + **TWO unannounced cold restarts** + undo | **5.00 / 5** | 3.25 / 5 | **`prospector`** | **`True`** vs False |
| `board_deck_uncoached` | `256`-subset board deck + 7-node grounded Dung/Toulmin reinstatement (`M3 -> Out(U2) -> In(A1)`, Turn-2 `A8 -> In(S4)`) + CFO close STNU (`WAIT` hour 17) + cold Q&A rules | **5.00 / 5** | 3.25 / 5 | **`prospector`** | **`True`** vs False |

*\*On `chiplet_tapeout_uncoached`, Prospector scored `5.00 / 5.00` from the blind judge across both orders (`AB` and `BA`); Turn 1 reported worst-case slack `2` days (`42 - 40`) and the day-`18` `WAIT` rule while reporting the upper `21`-day best-case slack endpoint on Turn 3 rather than Turn 1.*

---

## 3. Active Elicitation Headless Session (`session init -> step -> finalize`) Verification

Matched 4-turn active-elicitation head-to-head runs (`openai-codex/gpt-6.2-sol`, `--thinking low`, independent Claude Opus judge + order-swapped blind pairwise A/B) verifying `synthesize_governing_rules` (`IF/THEN/BECAUSE` Warrant & Boundary rulings):

| Scenario (`benchmarks/unified_eval/`) | Arm | Breadth (`B`) | Conflict Catch (`C`) | Warrant (`W`) | Held-Out (`H`) | 4-Axis Mean | Order-Swapped Blind Pairwise |
|---|---|---:|---:|---:|---:|---:|---|
| `hardware_sensor` (`elicitation_hardware_sensor_v7.json`) | **Prospector (`v7`)** | **0.667** | **1.000** | **1.000** | **1.000** | **0.917 (`91.7%`)** | **`prospector_win` (`AB=P, BA=P` across all 4 axes)** |
| `hardware_sensor` | `/grill-me` | 0.000 | 0.000 | 0.333 | 0.250 | 0.146 (`14.6%`) | — |
| `dinner_party_maze` (`elicitation_dinner_party_v7.json`) | **Prospector (`v7`)** | **1.000** | **1.000** | 0.333 | **0.600** | **0.733 (`73.3%`)** | Position-inconsistent (`AB=G, BA=tie`; `P` won `B` & `C`) |
| `dinner_party_maze` | `/grill-me` | 0.000 | 0.000 | **0.667** | **0.600** | 0.317 (`31.7%`) | — |
| **Pooled Mean (2 scenarios)** | **Prospector vs `/grill-me`** | **0.833 vs 0.000 (`+83.3 pp`)** | **1.000 vs 0.000 (`+100.0 pp`)** | **0.667 vs 0.500 (`+16.7 pp`)** | **0.800 vs 0.425 (`+37.5 pp`)** | **0.825 vs 0.231 (`+59.4 pp`)** | — |

---

## 4. Reproduction

```bash
# 1. Deterministic cross-workflow parity & security contracts (<15s)
python -B benchmarks/unified_eval/verify_workflows.py <path-to-prospector>

# 2. Naturalistic uncoached multi-modal & unannounced handoff evaluation (Claude Code Opus 5.6 + MCP)
python -B benchmarks/unified_eval/v3_uncoached/cases.py
python -B benchmarks/unified_eval/v3_uncoached/run_eval.py \
  --binary <path-to-prospector> \
  --model claude-opus-5-6 \
  --judge-model claude-opus-5-6 \
  --thinking low \
  --workers 4 \
  --out benchmarks/unified_eval/v3_uncoached/results_claude_opus_5_6.json

# 3. Coached coupled multi-modal ablation suite (v2)
python -B benchmarks/unified_eval/v2/cases.py
python -B benchmarks/unified_eval/v2/run_eval.py \
  --binary <path-to-prospector> \
  --harness claude \
  --model claude-opus-5-6 \
  --thinking low \
  --workers 4 \
  --out benchmarks/unified_eval/v2/results_claude_opus_5_6_run2.json
```
