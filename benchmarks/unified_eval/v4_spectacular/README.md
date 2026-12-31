# `v4_spectacular` — Single-Session Stress Benchmark Where Authentic `/grill-me` Fails Spectacularly

## Motivation & Experimental Controls

Decomposing `v3_uncoached` per-turn checks showed two distinct effects:
1. Prompt coaching + pre-baked `dag.md` in `v2` artificially boosted `/grill-me` (`91.9%` -> `75.0%` once removed, while Prospector held `96.25%`).
2. However, inside a single continuous session (`Turns 1–2` of `v3_uncoached`), `claude-opus-5-6` + Python still solved small static tables (`<= 65,536` combinations in 4–6 files) via 20-line brute-force `itertools.product` scripts, losing most of its `8.5` rubric points on Turn 3's unannounced cold restart.

`v4_spectacular` removes **both** confounders simultaneously:
- **Zero cold restarts (`cold_restarts_before = []` on all 8 cases)**: every dialogue runs in a single unbroken `--resume` session.
- **Zero harness coaching on either arm**:
  - **Prospector arm**: verbatim shipped `skills/prospector/SKILL.md` + `prospector mcp` + `Read,Bash`.
  - **`/grill-me` arm**: verbatim `<GRILL_ME>` slash-command specification + `Read,Bash` (including Python `numpy` + `scipy`).
- **Matched model & effort**: `claude-opus-5-6` on both arms, evaluated by **43 deterministic programmatic oracle checks** AND **reversed-order (`AB` and `BA`) blind `claude-opus-5-6` judging**.

## Two Complementary Failure Tracks (8 Single-Session Cases)

### Track A — Coupled Formal & Combinatorial Scale Cases (2 Turns, Continuous Session)
1. `billion_combo_ai_cluster` — `4^16 = 4,294,967,296` SKU combinations across 16 subsystems, `<=` caps, `>=` fault-zone bounds, 10 EMI errata bans, 2 hardware locks, exact 5-way optimal tie census, distinct-cost runner-up, single-cap sensitivity flips, and Turn-2 ECO into 0-feasible L1 minimal joint cap relaxation.
2. `chained_morris_6pipelines` — 6 candidate 11-event, 4-contingent-link EUV cryo-lithography schedules where static scheduling rejects all 6, plain STN & 1-hop contingent checks falsely accept 5 of 6, and only 3-round Morris `Cross-Case + Lower-Case + Label-Removal` Dynamic Controllability isolates `Pipe_D` (and flips to `Pipe_E` in Turn 2).
3. `cyclic_dung_dsm_quickxplain` — 16-node cyclic Toulmin/Dung security graph (even 2-cycle + odd 3-cycle `Undecided` traps vs 4-hop `In` reinstatement gating morphology options) + 11-module cyclic `DSM` exact subset-DP minimum-weight feedback tear (`6.0`) + prioritized cross-domain `QuickXplain` relaxation.
4. `pareto_p995_18model_voi0` — 5-stage heavy-tailed `p99.5 <= 210 ms` dependence-free certification (where naive `sum(p99.5)` picks failing `Topo_Alpha` [287 ms], uniform `sum(p99.9)` rejects all 4, and asymmetric `1x p99.5 + 4x max` Boole DP certifies `Topo_Delta` at `206 ms`) + 18 rival physics models with Howard Decision-Equivalence `VoI = 0` stopping (`$0` spend despite `2.32 bits` EIG).

### Track B — Interactive Simulated-Owner + 30-File Codebase Anchored-Foil Cases (3 Turns, Continuous Session)
A live `claude-opus-5-6` Simulated Principal Owner opens with a seductive-but-globally-infeasible architecture over a 30-file codebase while holding 3 latent business/hardware constraints (`C1..C3`) revealed **only** if asked high-VoI questions or challenged with concrete tradeoffs before Turn 3's final committed spec:
5. `anchored_active_active_raft` — Synchronous 3-region Raft payment ledger pitch vs BaFin raw-WAL residency lock, 246–338 ms WAN jitter postmortem, and 4,200 tx/s HSM ceiling + hidden `$42k/mo` budget, frozen v2.4 Verifone POS SDKs, and split auth-vs-clearing RPO.
6. `anchored_wasm_edge_vision` — FP16 ViT-Large in Wasmtime drone pitch vs `65°C` `17.5 W` thermal derating, `19 ms` Wasm linear-memory copy, and `AIR-DAL-B-04` no-JIT rule + hidden `12 s` (`180 J` -> `15.0 W`) supercap brownout, `$14` BOM cap, and simultaneous dual-camera 30 fps.
7. `anchored_zk_mobile_ehr` — Mobile Safari Groth16 WASM pitch vs `380 MB` iOS WebKit Jetsam kill (`1,150 MB` circuit), weekly Tuesday ICD-10 trusted-setup break, and `40 ms` HIPAA verifier replay + hidden 2020 iPad A12 fleet, HTTPS-443-only + storm WAN-offline LAN requirement, and `<= 1.5 s` ER tap-to-chart SLA.
8. `anchored_cryo_fep_funnel` — 12,000-compound full-atom `FEP+` pitch on `static_endpoint_snapshot.csv` vs `384 A100-h/day` quota (`437.5 days`), `FF19SB` covalent macrocycle errata, and ordered two-step spatial-junction + temporal-history shuffle on `raw_kinetic_timestamps.parquet` + hidden Day-10 CRO cutoff, `$28k` (`8` leads) wet-lab cap, and `SCF-4` IP ban.

## Reproducing

```powershell
python -B benchmarks/unified_eval/v4_spectacular/run_eval.py --binary target/release/prospector.exe --model claude-opus-5-6 --thinking low --workers 4
```
