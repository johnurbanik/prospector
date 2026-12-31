# `v5_killshots` — Single-Session Structural Regimes Where Authentic `/grill-me` Fails Spectacularly

## What `v4_spectacular` vs `v5_killshots` Revealed

In `v4_spectacular`, `claude-opus-5-6` `/grill-me` (with full `Read,Bash` + Python) survived small discrete state spaces (`9! = 362,880` DSM permutations, `[5..20] ms` integer-tick STNU game search, and `9 KB` 30-file repos with pre-compiled `candidate_topologies.md` summary tables), **but timed out hard (`420.0s`) and scored `0` on Turn 1 of `billion_combo_ai_cluster` (`4^16 = 4.29B` combinations)** while Prospector solved it to `5.0 / 5.0` in `71.5s` (`92.9 ms` in Rust).

`v5_killshots` isolates **6 single-session (`0` cold restarts!), uncoached (`skills/prospector/SKILL.md` verbatim vs `<GRILL_ME>` verbatim), zero-bio-filter engineering tasks** across the structural regimes where ad-hoc Python brute-force and `<GRILL_ME>` tree-interrogation hit hard computational or stateful walls:

1. **`cluster_4b_combinatorics`** (`4^16 = 4,294,967,296` combinations across 16 rack subsystems, 5-way optimal tie census, 10-way runner-up, single-cap sensitivity flips, and Turn-2 ECO into `L1 = 1` infeasibility relaxation).
2. **`constellation_10b_fault_synthesis`** (`3^21 = 10,460,353,203` — **10.46 billion** combinations across 21 LEO satellite subsystems, 3 simultaneous `>=` orbital fault/downlink bounds, `<=` eclipse power cap, 8 harness bans, 2 locks, and Turn-2 `L1 = 3` (`pwr_w` `152 -> 155 W`) relaxation).
3. **`continuous_18event_12stnu_morris`** (`12` candidate **18-event, 7-contingent-link fractional-millisecond** interferometer networks defeating discrete integer-tick minimax brute-force, where 10/12 have `0` plain STN squeezes yet 11/12 fail 3-to-5 round Morris `Cross-Case` propagation, isolating `Sched_09` on Turn 1 and flipping to `Sched_05` on Turn 2).
4. **`dsm_14scc_87b_pollock_qx`** (**14-service shuffled cyclic `DSM` (`14! = 87,178,291,200` permutations)** where greedy Eades-Lin-Smyth tears `20.25` while exact $O(2^{14} \cdot 14)$ subset-DP finds `10.25`, coupled with a **Pollock symmetric-rebuttal vs asymmetric-undercutter** security graph).
5. **`auv_24node_single_session_cascade`** (**24-decision coupled AUV DAG** in one continuous session testing unadopted `preview` isolation, `auxiliary: true` metadata immunity, dated-source supersession guard, exact `reopened_commitments` vs `affected_open_decisions` vs `survived_commitments`, and 1-step `undo`).
6. **`haystack_150file_no_cheatsheet_owner`** (**155-file, `485 KB` monorepo** — 16x Claude Code's 30 KB Bash truncation cap, with **zero** `candidate_topologies.md` summary cheat-sheet — paired with a live `claude-opus-5-6` Simulated Principal Owner holding 3 latent business/SLA constraints across 3 interactive turns).

## Reproducing

```powershell
python -B benchmarks/unified_eval/v5_killshots/run_eval.py --binary target/release/prospector.exe --model claude-opus-5-6 --thinking low --workers 4 --timeout 240
```
