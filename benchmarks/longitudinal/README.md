# Longitudinal Benchmark — Lunar South Pole Observatory (`100` Decisions / `300` Dependencies)

Reproducible end-to-end longitudinal benchmark exercising the compiled `prospector` binary across fresh CLI invocations (`small`: 15/24, `medium`: 40/120, `full`: 100 decisions / 300 dependencies).

## What is planted and verified against an independent graph oracle

1. **Planted DAG (`100` decisions, `300` directed dependencies, `41` initial owner commitments)** across 5 subsystems (`pwr`, `thm`, `opt`, `com`, `ops`) partitioned into interacting and independent cohorts.
2. **Scoped auxiliary edit (False-Reopening Test)**: mutating `aux_telemetry_margin` on a scoped decision (`advice_claims` excludes the auxiliary claim) with 34 downstream dependents must update the auxiliary claim while causing **0** false reopenings and **0** false commitment invalidations.
3. **Hypothetical preview (`preview`)**: testing a cross-branch solar bus derating (`1200 W -> 850 W`) must expose cross-branch `impact` without mutating saved state or commitments.
4. **Actual cross-branch shared constraint correction (`correct`)**: derating `shared_bus_power_w` across 4 subsystem roots must reopen the exact 35-node transitive closure (`0` missed invalidations, `0` false reopenings) while all 27 unaffected commitments survive intact.
5. **Conflicting dated sources & freshness**: linking contradicting dated measurements (`as_of`, `conflicts_with`) blocks reliance on the affected claim, surfaces the conflict in `answer`/`audit`/`investigate`, and blocks older-dated overwrites (`2025-11-01` over `2026-06-03`) without `supersedes`.
6. **Withdrawal (`withdraw`) & Undo (`undo`)**: withdrawing `shared_downlink_mbps` reopens the exact 18-node closure; `undo` restores all 100 decisions bit-for-bit to their pre-withdrawal status, staleness, recommendations, and commitments.
7. **Discriminating experiment, approval boundary & staleness invalidation**: with `require_approval: true`, a submitted experiment stays `pending`, runs on explicit `approve`, and transitions to `stale` when a linked fact changes.
8. **Cold restart & portable replay**: `compile(target="portable")` -> fresh workspace `import` -> `get` + `audit` verifies exact recovery of all 100 decisions, 300 dependencies, provenance (`source`, `quote`), and explicit research stopping rule (`stop: true`).
9. **Conflicting stakeholder priorities**: attributed third-party priority statements trigger clarification rather than silent overwrite.

## Baseline (`1bedf47`) vs `v6-decision-engine` (100 decisions / 300 dependencies)

| Metric | Baseline (`1bedf47`, debug) | `v6-decision-engine` (release) |
|---|---:|---:|
| Missed invalidations | 0 | **0** |
| False reopenings (Phase 2 auxiliary edit) | **34** (14 false commitment reviews) | **0** (0 false commitment reviews) |
| Hypothetical isolated / `impact` digest | yes / **no** | **yes / yes** |
| Conflicting dated sources caught / stale overwrite blocked | **no / no** | **yes / yes** |
| Undo exact recovery (100/100 decisions) | yes | **yes** |
| Approval boundary & experiment invalidation | yes | **yes** |
| Cold-restart exact recovery & provenance | yes | **yes** |
| Workspace `audit` / explicit research stopping rule | **no / no** | **yes / yes** |
| Median op latency / p95 op latency | 74.4 ms / 302.0 ms | **28.2 ms / 55.0 ms** |
| Phase 1 build (`100` decisions / `300` deps / `41` commits) | ~14,000 ms (serial) | **5,483 ms** (serial) / **84.8 ms** (single atomic `O(N)` `batch`, **65x faster than serial, 165x faster than baseline**) |
| Cold-restart portable roundtrip | 766.2 ms | **141.6–179.8 ms** (`cold_get`: **19.2 ms**) |

## Reproduce

```sh
python -B benchmarks/longitudinal/lunar_observatory.py path/to/prospector --scale small --assert-pass
python -B benchmarks/longitudinal/lunar_observatory.py path/to/prospector --scale full --assert-pass
python -B benchmarks/longitudinal/lunar_observatory.py path/to/prospector --scale full --batch --assert-pass
```
