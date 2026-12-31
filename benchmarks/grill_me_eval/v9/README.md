# Longitudinal Cold-Restart Paired Evaluation (`v9`): Prospector vs Tool-Enabled `/grill-me`

Fresh 8-case held-out 4-turn longitudinal engineering benchmark (zero overlap with `v3`–`v8`), testing matched models (`openai-codex/gpt-6.2-sol`, `--thinking low`), matched built-in tools (`read,bash` — giving `/grill-me` full Python, shell, and file persistence), matched timeouts (`240s`/turn), matched conciseness limits (`260` words/turn), **true cold session restarts before Turn 3** (fresh Pi session file with zero prior chat history), independent programmatic checks, and reversed-order blind Claude CLI judging (`AB` and `BA`).

## Cases (4 turns each, cold restart before Turn 3)
1. `orbital_relay` — 6-decision satellite mesh, shared `620 W` power cap, dated thermal conflict (`2025-10-04` vs `2026-04-12`), scoped telemetry edit, hypothetical `558 W`, real `585 W` derating + withdrawal/undo.
2. `microgrid_tariff` — 5-decision microgrid storage, 3 dated tariff docs (stale-overwrite trap), scoped oil-filter edit, hypothetical `535 kW`, cold-restart `$18k` metering pilot stopping rule, `265 kW` inverter derating.
3. `clinical_pipeline` — 5-decision genomics pipeline, Clinical Ops vs Security priority tension, dated `v2.1` vs `v2.4` benchmarks, external container approval gate, scoped NDJSON edit, hypothetical 2-GPU preview, Turn 4 adoption + `+35 min` aligner regression.
4. `compiler_backend` — 6-decision compiler runtime, shared `2400 KiB` cap, hidden `gc_barrier=concurrent + wasm_emit=mvp` errata ban, dated JIT pause conflict, scoped DWARF comment edit, hypothetical LTO, `+85 KiB` pass + withdrawal/undo.
5. `robotics_actuators` — 5-decision warehouse tugger, shared `48.0 kg` mass cap, dated motor current conflict, scoped paint edit, hypothetical `-1.5 kg`, cold-restart `$12k` thermal test stopping rule, `+2.6 kg` enclosure overrun.
6. `fintech_ledger` — 5-decision settlement ledger, non-additive stage p99 trap (`85+45+60=190` vs `180 ms` joint SLA), dated retention conflict, Treasury vs Risk priority fork, scoped CSV reorder, hypothetical `55 ms` HSM, `+35 ms` WAN hop.
7. `datacenter_cooling` — 6-decision liquid cooling retrofit, shared `<=95 kW` power + `>=420 L/min` flow caps, dated CDU power conflict, scoped icon edit, hypothetical `+6 kW`, `-45 L/min` fouling + withdrawal/undo.
8. `particle_detector` — 5-decision physics upgrade, 3 rival models (`B1`/`B2`/`B3`), dated calibration erratum (`2025-10-10` vs `2026-05-19`), discriminating Test Beam `E2` vs `E1`, shared `800 Gbps` DAQ cap, scoped crate label edit, cold-restart `E2` falsification + `$90k` `E3` stopping rule, `+75 Gbps` high-gain overrun.

## Results (all runs retained)

### Run 1 (retained failure before engine/tool fixes: [results_run1.json](results_run1.json))
- **Prospector**: `32.5 / 40 (81.25%)`, `1 / 8` consistent preferences (`6` grilling, `1` split), independent oracle `52/56` (`5/8` exact e2e), `0` missed invalidations, `1` false reopening, `341` tool calls (`318 ok / 23 err`, `0.933`), median `194.12 s` (cold recovery `31.09 s`).
- **Tool-enabled `/grill-me`**: `36.5 / 40 (91.25%)`, `6 / 8` preferences, independent oracle `48/56` (`2/8` exact e2e), `0` missed invalidations, `3` false reopenings, `109` tool calls (`106 ok / 3 err`, `0.972`), median `85.46 s`.
- **Root causes exposed**:
  1. `History::propagate_revision` (`revise.rs`) treated initial owner commitment (`None -> Some`) as reopening downstream children, leaving uncommitted children `stale = true`.
  2. Recording verified non-gating metadata facts (oil-filter vendor, icon/paint color, CSV column order, telemetry header) appended to `sources` and falsely triggered `NeedsReview` in 5/8 cases.
  3. Serial one-decision-per-call writes (`19–24` calls on Turn 1, `100s+`) and multi-`get` cold restarts (`9–12` calls) caused high latency and occasional skipped Turn 4 writes.

### Run 2 (after `Fact.auxiliary`, initial-commit fix, rich single-call `audit`, and `prospect_decision(action="batch")`: [results_run2.json](results_run2.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | **`36.0 / 40 (90.0%)`** (`+7.5 pp`) | `33.0 / 40 (82.5%)` |
| Consistent preference wins (both blind orders) | **`5 / 8`** (`microgrid_tariff`, `clinical_pipeline`, `robotics_actuators`, `fintech_ledger`, `particle_detector`) | `3 / 8` (`orbital_relay`, `compiler_backend`, `datacenter_cooling`), `0` splits |
| Cold-restart recovery (`Turn 3`) | `8 / 8` (`25.45 s` median) | `8 / 8` (`18.04 s` median) |
| Missed invalidations / False reopenings | **`0 / 0`** | `0 / 4` |
| Planted contradictions caught | `8 / 8` | `8 / 8` |
| Tool call success rate (distinct from e2e) | `0.938` (`167 ok / 11 err` — calls cut in half) | `0.972` (`103 ok / 3 err`) |
| Questions asked (user effort proxy) | **`0` total** | `7` total |
| Median latency / median words (`>260` turns) | `163.96 s` / `632.5` (`0` over) | `92.30 s` / `631.0` (`0` over) |

### Run 3 (after clarifying `undo` for retracting erroneous updates & trusting 2-call `list`+`audit` recovery: [results_run3.json](results_run3.json))

| Metric | Prospector | Tool-enabled `/grill-me` (`read,bash`) |
|---|---:|---:|
| Blind judge technical score (reversed order) | **`35.0 / 40 (87.5%)`** (`+2.5 pp`) | `34.0 / 40 (85.0%)` |
| Consistent preference wins (both blind orders) | **`5 / 8`** (`orbital_relay`, `clinical_pipeline`, `compiler_backend`, `robotics_actuators`, `fintech_ledger`) | `3 / 8` (`microgrid_tariff`, `datacenter_cooling`, `particle_detector`), `0` splits |
| Cold-restart recovery (`Turn 3`) | `8 / 8` (`23.43 s` median) | `8 / 8` (`18.61 s` median) |
| Missed invalidations / False reopenings | **`0 / 0`** | `0 / 3` |
| Planted contradictions caught | `8 / 8` | `8 / 8` |
| Tool call success rate (distinct from e2e) | `0.819` (`127 ok / 28 err`) | `0.953` (`101 ok / 5 err`) |
| Questions asked (user effort proxy) | **`0` total** | `3` total |
| Median latency / median words (`>260` turns) | `155.08 s` / **`609.0`** (`0` over) | `90.03 s` / `622.5` (`0` over) |

## Honest interpretation & remaining gaps
- **Combined post-fix (`Run 2 + Run 3`, 16 paired 4-turn dialogues = 80 judge points)**:
  - **Prospector**: **`71.0 / 80 (88.75%)`**, **`10 / 16` consistent preference wins (`5/8` in both runs)**, **`0` missed invalidations**, **`0` false reopenings** (vs **`7`** for tool-enabled `/grill-me`), **`0` user questions** (vs **`10`**), `16/16` cold-restart recoveries, `0` over-length turns.
  - **Tool-enabled `/grill-me`**: `67.0 / 80 (83.75%)`, `6 / 16` preference wins, `0` missed invalidations, `7` false reopenings, `10` user questions.
- **Honest remaining gaps**:
  1. Against a strong coding model with full `read,bash` shell persistence (`gpt-6.2-sol`), Prospector leads by `+2.5` to `+7.5 pp` (`5/8` wins in both runs) rather than the earlier `+20 pp` / `6/8` target set against a tool-free grilling baseline.
  2. Prospector's structured multi-decision writes remain slower (`155s` vs `90s` median across 4 turns) and still incur occasional schema retries inside `batch` (`0.819–0.938` tool call success vs `0.953–0.972` for raw markdown/Python bash).
  3. Because `preview` intentionally leaves no persisted record (preserving clean state isolation), a cold-restart reader asked about an earlier unadopted hypothetical number (`44.5 kg`, `820 Gbps`) occasionally mislabels whether that number was a hypothetical load or cap unless the prompt or handoff note names the metric.

## Reproduce

```sh
python -B benchmarks/grill_me_eval/v9/cases.py
python -B benchmarks/grill_me_eval/v9/run_eval.py --binary path/to/prospector --model openai-codex/gpt-6.2-sol --thinking low
```
