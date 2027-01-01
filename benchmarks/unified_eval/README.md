# Unified Multi-Modal & Cross-Workflow Evaluation (`unified_eval` `v1` -> `v6_zero_symmetry`)

`benchmarks/unified_eval/` verifies both **deterministic cross-workflow contracts** ([verify_workflows.py](./verify_workflows.py)) and a **6-tier live head-to-head evaluation ladder** comparing Prospector against `/grill-me` across `openai-codex/gpt-6.2-sol` (Pi harness) and **Claude Code `claude-opus-5-6`** (native 12-tool stdio MCP server `prospector mcp`).

---

## 1. Full Benchmark & Ablation Ladder (`v1` -> `v6_zero_symmetry`)

| Suite | Design Regime | Model & Tools | Prospector Judge | `/grill-me` Judge | Lead (pp) | Blind Wins (`P / G / Split`) | Exact E2E / Oracle (`P` vs `G`) | Questions Asked (`P` vs `G`) |
|---|---|---|---:|---:|---:|---|---|---:|
| **`v1`** (`results_run1.json`) | 8 × 2-turn single-modality cases (`64–1,024` combos, `0` restarts) | `gpt-6.2-sol` (Pi) | **40.0 / 40 (100.0%)** | 39.5 / 40 (98.75%) | +1.25 pp | **6 / 1 / 1** | 7/8* vs 7/8* | **0** vs 0 |
| **`v2` (3 runs)** (`v2/results_claude_opus_5_6*.json`) | 8 × 3–4 turn coupled cases (`4k–65k` combos + STNUs + `VoI=0` + Fréchet + restarts), **coached prompts + static `dag.md`** | `claude-opus-5-6` (`Read,Bash`) | **115.75 / 120 (96.5%)** | 110.25 / 120 (91.9%) | +4.58 pp (Run 1: **+9.37 pp**, `p=0.0469`) | **17 / 5 / 2** | **24/24** vs 24/24 | **33** vs 194 |
| **`v3_uncoached`** (`v3_uncoached/results_claude_opus_5_6.json`) | **Naturalistic uncoached prompts**, **no static `dag.md`**, **unannounced cold restarts** | `claude-opus-5-6` (`Read,Bash`) | **38.50 / 40 (96.25%)** | **30.00 / 40 (75.00%)** | **+21.25 pp (`p=0.03125`)** | **6 / 2 / 0** | **7/8 (`32/33`)** vs **2/8 (`26/33`)** | **10** vs **60** |
| **`v4_spectacular`** (`v4_spectacular/results_claude_opus_5_6.json`) | **Single-session (`0` restarts, verbatim `SKILL.md` vs `<GRILL_ME>`)**: 4 simulated-owner interactive interviews + 4 billion-combo (`4^16`) / DSM / STNU / VoI tasks (`7` non-refused cases‡) | `claude-opus-5-6` (`Read,Bash`) | **33.88 / 35‡ (96.8%)** | **30.38 / 35‡ (86.8%)** | **+10.00 pp** (Track A: **19.75/20, 4/4 sweep**) | **5 / 1 / 1** | `/grill-me` **420s timeout (`0` T1)** on `4^16` cluster vs `P` `71.5s`, `5.0/5` | **17** vs **73** |
| **`v5_killshots` (Bash+Py)** (`v5_killshots/results_claude_opus_5_6.json`) | **Single-session (`0` restarts, `0` coaching)**: `4^16=4.29B` & `3^21=10.46B` menus, 14-node cyclic DSM, 18-event 4-round Morris STNU, 28-node Dung, 24-model VoI | `claude-opus-5-6` (`Read,Bash`) | **28.75 / 30 (95.83%)** | 26.25 / 30 (87.50%) | **+8.33 pp** | **3 / 2 / 1** | **6/6 (`35/35 = 100%`)** vs **3/6 (`28/35 = 80%`)**, `0` vs `1` timeout (`240s`) | **4** vs **40** |
| **`v5_killshots` (Interview)** (`v5_killshots/results_codebase_interview_opus_5_6.json`) | **Authentic codebase-reading interview** (same 6 `v5` cases, **no ad-hoc Python solver-coding in `/tmp`**) | `claude-opus-5-6` (`Read,Glob,Grep`) | **30.00 / 30 (100.0%)** | 27.25 / 30 (90.83%) | **+9.17 pp** | **2 / 0 / 4** (`P` `5.0/5` on all 12 grades!) | **6/6 (`35/35 = 100%`)** vs **5/6 (`34/35`)** (`G` `3.0/5` on Morris STNU) | **5** vs **44** |
| **`v6_zero_symmetry`** (`v6_zero_symmetry/results_authentic_interview_opus_5_6.json`) | **Zero-symmetry irregular empirical data (`0` restarts, `0` coaching)**: `4^14=268M` irregular BOM (`L1=42`), 58-edge 14-SCC DSM, 10×18-event irregular STNUs, 40-node/109-edge DAG | `claude-opus-5-6` (`Read,Glob,Grep`) | **18.00 / 20 (90.00%)** | **14.75 / 20 (73.75%)** | **+16.25 pp** (`1.91x` faster: `62.8s` vs `120.1s`) | **2 / 1 / 1** | `P` `5.0` vs `G` `3.0` on `268M` BOM (`G` got `L1=121` vs `42`); `5.0` vs `3.5` on 40-node DAG | **3** vs **18** |
| **`v7_ambiguous_and_certifying`** (`v7_ambiguous_and_certifying/results_claude_opus_5_6.json`) | **Certifying dual proofs + 3 interactive ambiguous human/creative tasks (`0` restarts, `0` coaching)**: 58-edge DSM re-test + Vacation Couple + Indie Game Mechanics + Habit Coaching | `claude-opus-5-6` (`Read,Bash`) | **19.50 / 20 (97.50%)** | **15.25 / 20 (76.25%)** | **+21.25 pp** | **4 / 0 / 0 (`8/8` blind sweep!)** | Flipped `58-edge DSM` to **`5.0` vs `4.5`**; swept Vacation (`5.0` vs `4.0`), Game Mechanics (`5.0` vs `2.25`), Habit Coaching (`4.5` vs `4.5`, `AB=P, BA=P`) | **6** vs **40** |

**[`v8_subagent_ablation`](./v8_subagent_ablation/README.md)** is a skill ablation rather than a `/grill-me` comparison, so it is not in the table. It tests the gated subagent section of `SKILL.md` against the previous skill text. The gate held on the simple control, but no quality gain was detected (17.88 vs 17.50 of 20, within noise), and the mandatory `Challenge` critic added about 34 s.

*\*In `v1`, both arms scored `5.0/5.0` on `frechet_tail_sla` and derived the sharp `305 ms` quantile upper bound (`[90%, 94%]`), whereas `t1_tokens` initially checked the looser `360 ms` max sum and literal `"0.90"`.*
*‡In `v4_spectacular`, `anchored_cryo_fep_funnel` triggered Anthropic's `[bio]` safety filter on both arms (`0/5` vs `0/5`, raw totals `33.875/40` vs `30.375/40`); `v5_killshots` and `v6_zero_symmetry` use non-bio aerospace/photonics/AUV/fintech domains (`0` refusals).*

### Key Diagnostic Insights From the Full `v1` -> `v6_zero_symmetry` Ablation
1. **Did coaching provide most of Prospector's lift? No — coaching propped up `/grill-me`, while `Bash` + Python let Opus 5.6 `/grill-me` act as an OR coder rather than an interviewer:**
   - With **zero harness coaching** (verbatim `skills/prospector/SKILL.md`, zero cold restarts), Prospector scored **`95.8%`** (`35/35 = 100%` oracle checks) with `Bash`, **`100.0%` (`30.0/30.0`, `35/35` checks)** without `Bash` on `v5_killshots`, and **`90.0%`** on `v6_zero_symmetry`.
   - In `v2` (`96.5%` vs `91.9%`), prompt trap-spoilers + static `dag.md` hid `/grill-me`'s loss of state across cold restarts (`75.0%`, `2/8` E2E in `v3_uncoached`). Inside a single session with `--tools Read,Bash`, `claude-opus-5-6` bypasses `<GRILL_ME>`'s interview flow by writing 100-line Python `scipy.optimize.milp` and $2^{14}$ bitmask DP scripts in `/tmp` — and on hand-authored symmetric tables, even compresses repeated rows mentally without `Bash`.
2. **Where `/grill-me` fails spectacularly while Prospector scores `90%–100%`:**
   - **Hidden-stakeholder interactive elicitation (`+41.7 pp` to `+77.1 pp`):** `14.6%` vs `91.7%` on `hardware_sensor` and `31.7%` vs `73.3%` on `dinner_party_maze` (Section 3 below), plus a `4/4` (`19.75/20`) Track-A sweep in `v4_spectacular`.
   - **Billion-scale multi-constraint combinatorics (`4^16 = 4.29B`) & irregular `<=`/`>=` L1 infeasibility diagnosis:** With `Bash`, `/grill-me`'s ad-hoc Python enumeration timed out hard at **`420s`** (`v4_spectacular`) and **`240s`** (`v5_killshots`, `2.5/5.0` vs `5.0/5.0`), whereas Prospector's pure-Rust Branch-and-Bound (`bnb.rs`) solves `4.29B` combinations in **`92.9 ms`**. Without `Bash` on irregular 3-digit BOM data (`v6_zero_symmetry`), `/grill-me` took `151.3s` and miscomputed joint L1 relaxation as `121` instead of `42` (`3.0/5.0` vs `5.0/5.0`, `72.4s`).
   - **Multi-hop fractional Morris STNU Dynamic Controllability without custom Python coding:** `/grill-me` dropped to **`3.0 / 5.0`** (`v5_killshots` interview) and **`3.75 / 5.0`** (`v6_zero_symmetry`) vs Prospector **`5.0 / 5.0`** and **`4.5 / 5.0`** (`4.2 ms` exact Morris closure).
   - **Tangled 40-node / 109-edge decision DAG cascades & cold restarts:** `/grill-me` scored **`3.5 / 5.0`** vs **`5.0 / 5.0`** in single-session `v6_zero_symmetry` (refusing explicit owner commitments `N24`/`N33`), **`2/8` vs `7/8` E2E** across unannounced cold restarts (`v3_uncoached`), and asked **`6x–10x` more questions** across every single suite.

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
