# `v6_zero_symmetry` — Empirical Irregular (Zero-Symmetry) Single-Session Evaluation

## Why Zero-Symmetry Matters

In `v5_killshots`, Prospector achieved **`30.0 / 30.0` (`100.0%`)** blind rubric points and **`35 / 35` (`100.0%`)** oracle checks under `--tools Read,Glob,Grep` (`28.75 / 30.0` and `35 / 35` under `Read,Bash`). Analyzing the transcripts showed why `claude-opus-5-6` `/grill-me` still solved the `4^16` and `3^21` tables when `Bash` was *disabled* (`69s` vs `277s` timeout with `Bash`): hand-authored benchmark tables repeated identical rows (`10 10 8 1 1` across 12 groups) and identical baseline STNU templates differing in a single parameter, letting a frontier LLM compress $10^{10}$ combinations by visual algebraic symmetry.

Real measured engineering data — vendor BOM quotes, dense microservice coupling measurements, empirical OTDR/cryo timing traces, and organic multi-team dependency graphs — have **zero textbook symmetry**. `v6_zero_symmetry` tests 4 deterministic pseudo-randomly parameterized empirical tasks (`0` cold restarts, `0` harness coaching):

1. **`irregular_268m_bom_synthesis`** — `4^14 = 268,435,456` irregular 3-digit BOM combinations across 14 modules with 18 random cross-module EMI bans, 2 `<=` caps, 2 `>=` coverage bounds, exact winner (`2557`), runner-up (`2558`), single-cap sensitivity flips (`lat=778 -> 2556`, `pwr=658 -> 2552`), and Turn-2 `L1 = 42` (`pwr +35, z2 -7`) joint relaxation.
2. **`dense_58edge_14scc_dsm`** — 14-module, 58-seam dense irregular cyclic `DSM` (`87,178,291,200` permutations, irregular 2-decimal weights, exact subset-DP minimum tear `51.41` across 17 torn seams -> `56.92` on Turn 2).
3. **`irregular_10net_18event_morris_stnu`** — 10 independently parameterized irregular 18-event, 7-contingent-link decimal-ms STNUs (all 10 pass plain STN closure with `0` plain squeezes; only `Net_07` is Dynamically Controllable in Round 4 with 7 exact conditional `WAIT` gates, and both `Net_07` and `Net_04` fail Round-3 `AllMax` closure under Turn-2's proposed adjustment).
4. **`tangled_40node_109edge_dag_cascade`** — 40 decisions with 109 irregular multi-hop DAG edges (`20` committed, `20` open), testing preview isolation, auxiliary-fact immunity, exact 6-node `reopened_commitments` vs 14-node `survived_commitments` vs 15-node `affected_open_decisions`, and Turn-3 `undo`.

---

## Retained Live Results (`results_authentic_interview_opus_5_6.json`, `claude-opus-5-6`, `--tools Read,Glob,Grep`)

- **Reversed-Order Blind Rubric (`AB` + `BA`)**: Prospector **`18.0 / 20.0 (90.0%)`** vs `/grill-me` **`14.75 / 20.0 (73.75%)`** (**`+16.25 pp`**)
- **Median Case Latency & User Effort**: Prospector **`62.8s`** (`3` questions asked total) vs `/grill-me` **`120.1s` (`1.91x` slower, `18` questions asked — `6.0x` more interruptions)**
- **Per-Case Highlights**:
  - `irregular_268m_bom_synthesis`: Prospector **`5.0 / 5.0`** (`72.4s`, exact `2557` winner, `2558` runner-up, `lat=778` / `pwr=658` flips, exact Turn-2 `L1 = 42` joint `pwr +35, z2 -7` relaxation) vs `/grill-me` **`3.0 / 5.0`** (`151.3s`, miscomputed joint `<=`/`>=` L1 relaxation as `L1 = 121` instead of `42`).
  - `tangled_40node_109edge_dag_cascade`: Prospector **`5.0 / 5.0`** (`66.8s`, exact 6 reopened vs 14 survived commitments, `N24`/`N33` committed, clean Turn-3 `undo`) vs `/grill-me` **`3.5 / 5.0`** (`93.1s`, refused explicit owner commitments `N24`/`N33` and spammed generic clarification questions).
  - `irregular_10net_18event_morris_stnu`: Prospector **`4.5 / 5.0`** (`58.7s`, exact `Net_07` 7-wait solution & exact Turn-2 proof that both `Net_07` and `Net_04` fail DC; note the retained run had a stale 4-wait `key` note from an earlier RNG seed which the Opus judge caught and graded fairly against the actual generated `networks/*.json`, now aligned in `cases.py`/`run_eval.py`) vs `/grill-me` **`3.75 / 5.0`** (`127.0s`).
  - `dense_58edge_14scc_dsm`: Prospector `3.5 / 5.0` (`48.6s`, passed `5/5` exact `51.41` -> `56.92` oracle checks; lost judge style points for questioning the prompt's wording on Turn 2 while still reporting `56.92`) vs `/grill-me` `4.5 / 5.0` (`113.2s`).
