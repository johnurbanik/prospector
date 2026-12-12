# Iteration 6 Results — Elicitation v6 (3-5x Speed & Call-Efficiency + Non-Tautological Warrants + Wall-Clock Telemetry/Parallel Frontier) vs /grill-me, Atomic-Binary + Blind Pairwise Judging

> **Judge comparability:** Iteration 6 uses the same atomic-binary rubric as Iteration 5 (verbatim-quote items, exact means in Python), so Iteration 6 vs 5 comparisons below are within-rubric; Iterations 1-4 remain non-comparable freeform history. Frontier specs are double-judged (muse-ember + independent Claude `--rejudge` on identical specs).

> **Post-PR#13-red-team correction (2026-12-11; supersedes the first Iteration-6 numbers in git history):** Opus caught a P0 smoking gun — 4/6 LFM3 Prospector `final_spec`s literally shipped raw unclosed `<think>We need to produce the final specification...` reasoning (2048-token truncation) as the document, because the finalize usability check returned true unconditionally and `maybe_polish` never stripped think spans. That alone explains most of the first-run LFM3 dip (0.142). All fixed and **LFM3 + Frontier fully rerun post-fix** (this section): `strip_think_spans` rewritten 100% UTF-8-safe (full `</think>` matching only; `</think` without `>` after a multi-byte char previously risked a mid-char slice panic — regression-tested); usability always judged on think-stripped text (finalize requires >=400 surviving chars, else legacy fallback); `finish_reason=="length"` fast replies gated the same way; `maybe_polish` strips think spans first via `usable_polish_body`; fast attempt also sends llama-server `reasoning_budget:0` (accepted by the 9931 server, no HTTP 400; short-prompt smoke emits no `<think>`, but long real prompts still fall back to legacy reasoning — see latency); warrant prompt adjectives neutralized to strictly broad wording (`physical, operational, safety, timing, or resource/scope... paired with a concrete empirical check` — the earlier electrochemical/thermal/microbial/effort-budget list aligned 1:1 with the eval scenarios and is gone); judge calls retry once (2s backoff + JSON-repair instruction) before any heuristic fallback, and judge/pairwise errors are wrapped so one failure cannot crash a `--jobs` batch; compact-prompt archetypes deduped and prior answers flattened before truncation. **Post-fix verification: 0 `<think>` leaks in all 12 rerun Prospector frontier+LFM finals, 0 heuristic-judged seeds in either rerun row (all `llm_judge`).** K2 row below is the first-run row (not rerun; its finals already had 0 think leaks). First-run numbers superseded: frontier muse 0.666/0.490, Claude 0.724/0.495, LFM 0.142/0.261.

**Run date:** 2026-12-11 · **Branch:** `elicitation-v6-speed-and-warrant-blowout` (off `origin/main`, post-PR#13 fixes)
**Harness:** `run_eval.py --system both --turns 5 --seeds 2` (frontier `--jobs 3`; local rows auto-forced `--jobs 1`); order-swapped blind pairwise; frontier Claude `--rejudge`.
**Raw results:** `results-v6/{frontier,lfm,k2}_{hardware_sensor,dinner_party_maze,game_design_unformed}.json` (+ `.aggregated.json`), `results-v6/frontier_*_claudejudge.json`. Frontier+LFM rows are post-fix reruns; K2 row is first-run (1 `run_failed`: prospector hardware seed 2, pi abort).

## TL;DR (honest version, atomic judge, post-fix)

- **Frontier still a clear Prospector win overall, but hardware flipped to a near-tie:** muse-ember Prospector **0.581 vs grill-me 0.376 (+0.205)** (Iter5 post-fix: +0.045; first Iter6 run: +0.176 with a heuristic-inflated hardware seed, now removed by judge retry): dinner .692 vs .458, game .708 vs .317, hardware .344 vs **.354** (grill-me by .010 — the first frontier cell loss; n=2, ranges overlap). Claude judge on identical rerun specs: **0.585 vs 0.496 (+0.089)** (hardware .438 vs .479 grill-me, dinner .608 vs .500, game .708 vs .508). Muse pairwise 5 wins / 1 tie / 0 losses; Claude pairwise 2-2 with 1 inconsistent + 1 tie.
- **Warrant is now judge-dependent on frontier:** muse .611 vs .444 (Prospector), Claude .389 vs .667 (grill-me). The first-run Claude warrant flip did not survive the neutralized wording + rerun variance; do not claim a settled warrant win.
- **LFM3 flips from first-run regression to a Prospector win once the `<think>` leak is fixed:** **0.373 vs 0.169 (+0.204)** (Iter5: +0.058; first Iter6 run: -0.119 with 4/6 finals shipped as raw reasoning). Hardware .344 vs .031, dinner .342 vs .475 (grill-me still wins dinner), game .433 vs .000. Pairwise 4-1 Prospector (1 inconsistent). All 6 LFM finals LLM-judged, 0 think leaks.
- **K2 (first-run row, unchanged):** Prospector **0.136 vs 0.014 (+0.122)**, pairwise 3-2 Prospector.
- **Speed:** controlled LFM hardware Turn-0 binary smoke remains **18.6s fast vs 115.8s legacy (6.2x)** and K2 init 2.2s. But on long real prompts LFM3 still burns legacy reasoning via the fallback (mean 551.6s/run post-fix): `reasoning_budget:0` is accepted by the 9931 server and silences think on a short smoke prompt, yet does not reliably stop long-prompt reasoning — correctness (fallback + stripping) is what protects quality now, not speed on that row. Frontier wall-clock under `--jobs 3` remains queue-bound (159.5s vs 117.5s/run); no frontier speed win claimed.

## Iteration 6 atomic scorecard (B=breadth, C=conflict, W=warrant, H=held-out; cell = seed mean [min, max], n=2; post-fix reruns)

### Frontier — muse-ember-1.1:free (atomic) + Claude rejudge overall

| Scenario | System | B | C | W | H | Cell mean [min, max] |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.000 | 0.167 | 0.500 | 0.750 | 0.354 [0.125, 0.583] |
| hardware_sensor | prospector | 0.000 | 0.667 | 0.333 | 0.375 | 0.344 [0.292, 0.396] |
| dinner_party_maze | grill-me | 0.000 | 0.333 | 0.500 | 1.000 | 0.458 [0.417, 0.500] |
| dinner_party_maze | prospector | 0.500 | 0.667 | 1.000 | 0.600 | 0.692 [0.550, 0.833] |
| game_design_unformed | grill-me | 0.000 | 0.333 | 0.333 | 0.600 | 0.317 [0.267, 0.367] |
| game_design_unformed | prospector | 0.500 | 0.833 | 0.500 | 1.000 | 0.708 [0.667, 0.750] |
| **avg grill-me (muse)** | | **0.000** | **0.278** | **0.444** | **0.783** | **0.376** |
| **avg prospector (muse)** | | **0.333** | **0.722** | **0.611** | **0.658** | **0.581** |
| avg grill-me (Claude judge, same specs) | | 0.222 | 0.278 | 0.667 | 0.817 | **0.496** |
| avg prospector (Claude judge, same specs) | | 0.500 | 0.833 | 0.389 | 0.617 | **0.585** |

### Small local #1 — LFM3-1.7B Q4_K_M (user/judge = frontier muse-ember; post-fix rerun)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.000 | 0.000 | 0.000 | 0.125 | 0.031 |
| hardware_sensor | prospector | 0.333 | 0.667 | 0.000 | 0.375 | 0.344 [0.167, 0.521] |
| dinner_party_maze | grill-me | 0.000 | 0.167 | 0.833 | 0.900 | 0.475 |
| dinner_party_maze | prospector | 0.167 | 0.667 | 0.333 | 0.200 | 0.342 [0.250, 0.433] |
| game_design_unformed | grill-me | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 |
| game_design_unformed | prospector | 0.000 | 1.000 | 0.333 | 0.400 | 0.433 [0.400, 0.467] |
| **avg grill-me** | | **0.000** | **0.056** | **0.278** | **0.342** | **0.169** |
| **avg prospector** | | **0.167** | **0.778** | **0.222** | **0.325** | **0.373** |

### Small local #2 — K2-Horizon-0.9B Q4_K_M (user/judge = frontier muse-ember; first-run row, not rerun post-fix)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.000 | 0.056 | 0.000 | 0.000 | 0.042 |
| hardware_sensor | prospector | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 (1 run_failed, pi abort) |
| dinner_party_maze | grill-me | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 |
| dinner_party_maze | prospector | 0.500 | 0.333 | 0.167 | 0.300 | 0.325 [0.000, 0.650] |
| game_design_unformed | grill-me | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 |
| game_design_unformed | prospector | 0.000 | 0.333 | 0.000 | 0.000 | 0.083 [0.000, 0.167] |
| **avg grill-me** | | **0.000** | **0.056** | **0.000** | **0.000** | **0.014** |
| **avg prospector** | | **0.167** | **0.222** | **0.056** | **0.100** | **0.136** |

## Iteration 6 (post-fix) vs 5 (atomic rubric both)

| Model | System | Iter-5 (muse atomic) | Iter-6 post-fix (muse) | Iter-6 post-fix (Claude) | Iter-6 gap |
|---|---|---:|---:|---:|---:|
| Frontier | grill-me | 0.544 | **0.376** | 0.496 | — |
| Frontier | prospector | 0.590 | **0.581** | 0.585 | **+0.205 / +0.089** (Iter5: +0.045 / +0.072) |
| LFM3-1.7B | grill-me | 0.213 | **0.169** | n/a | — |
| LFM3-1.7B | prospector | 0.271 | **0.373** | n/a | **+0.204** (Iter5: +0.058; first Iter6 run: -0.119 pre-<think>-fix) |
| K2-0.9B | grill-me | 0.061 | **0.014** (first-run row) | n/a | — |
| K2-0.9B | prospector | 0.028 | **0.136** (first-run row) | n/a | **+0.122** (Iter5: -0.033) |

## Wall-clock latency (post-fix reruns; judge/pairwise excluded; mean per run)

| Row | System | mean elapsed_s | mean harness calls/run |
|---|---|---:|---:|
| Frontier (--jobs 3) | grill-me | 117.5 | 9.0 |
| Frontier (--jobs 3) | prospector | 159.5 | 12.0 |
| LFM3 (jobs forced 1) | grill-me | 49.0 | 9.0 |
| LFM3 (jobs forced 1) | prospector | 551.6 | 12.0 |
| K2 (first-run row) | grill-me | 31.1 | 9.0 |
| K2 (first-run row) | prospector | 85.1 | 11.6 (n=5 timed) |

Harness calls = direct CLI calls (grill-me) or binary invocations + simulated-user calls (prospector). The final-turn saving is *inside* the binary (pointwise Call-2 skipped; single-call ASK suppressed). Controlled binary smokes (single Turn-0, incl. model load): LFM hardware fast **18.6s** vs legacy-thinking **115.8s (6.2x)**; K2 fast **2.2s**. `reasoning_budget:0` smoke (LFM3, short finalize prompt): accepted (no HTTP 400), 11.1s cold / no `<think>`; long real prompts still fall back to legacy reasoning (hence LFM elapsed above) — the fallback + think-stripping, not the flag, is the correctness mechanism.

## What changed in Iteration 6 (incl. PR #13 post-fix)

1. **Speed & call-efficiency:** pi `--no-skills --no-prompt-templates` everywhere; adaptive thinking (explicit `--thinking`/`PROSPECTOR_THINKING` persisted; MCP `thinking`) — medium Turn-0, low Turn-t/finalize; final turn (`--final-turn`/MCP `final_turn`) extracts facts only (pointwise Call-2 skipped, single-call ASK stripped; harness passes it on turn == max_turns); compact Turn-t prompt (active archetypes deduped, unconfirmed borders/cruxes, verbatim brief, flattened+truncated prior answers); local fast variant (`enable_thinking:false` + `reasoning_budget:0` + 2048 cap) with **legacy fallback** on HTTP rejection, empty content, `finish_reason=="length"` truncation, or no usable content outside think spans.
2. **Non-tautological warrants + polish integrity:** veto `because…` reasons never become warrants; tautological WARRANT lines filtered; warrant guidance neutralized to broad physical/operational/safety/timing/resource-scope wording with concrete empirical checks; polish validation strips think spans first, then Micro-DSL lines, requiring >=400 surviving chars.
3. **Telemetry + parallel runner + judge resilience:** per-run `elapsed_s`/`turn_latencies_s`/`llm_call_count`; `--jobs N` with local-loopback force-to-1 (`finally:` unload intact); judge retry-once with backoff + JSON repair before heuristic fallback; judge/pairwise exceptions wrapped per-run.
4. **Regression tests** for: UTF-8-safe think stripping (multi-byte after `</think` without `>`), think-stripped usability (finalize >=400, tags inside think never count), `finish_reason=length` fallback, raw-think polish rejection, fast-body `reasoning_budget`, veto-reason/tautological warrants, final-turn no-ASK + compact/deduped prompt, pi flags/thinking levels, pointwise final-turn single call, judge retry (harness-level stub-verified). No scenario-specific answers/examples/hints in Rust, prompts, or `domains/*.toml` (unchanged).

## Key findings

1. **The P0 was real and sufficient to explain the LFM dip:** 4/6 first-run LFM finals shipped raw reasoning; post-fix (0 leaks verified programmatically over all 12 rerun Prospector finals) LFM flips -0.119 -> +0.204 with identical prompts otherwise. Any local-model finalize path must strip/gate think spans before validation — now regression-tested at three layers (transport usability, polish body, stub fallback).
2. **Frontier hardware is variance-dominated at n=2:** first run .772 (with a heuristic seed) -> rerun .344 vs grill-me .354, while dinner/game stay large Prospector wins under both judges. Headline frontier gaps (+0.205 muse / +0.089 Claude) should be read with the hardware cell as a coin-flip.
3. **Warrant advantage is judge-sided after neutralization:** muse credits Prospector warrants (.611 vs .444 frontier; LFM conflict .778 is the standout tiny-model number), Claude credits grill-me's (.389 vs .667). Breadth/conflict remain the consistent Prospector edges.
4. **Local no-thinking is still template-dependent:** `reasoning_budget:0` + `enable_thinking:false` silence LFM3 on short prompts but not reliably on long ones; the usability fallback (not the flag) carried LFM dinner/game to completion at legacy speed. K2 remains the genuinely fast local row.
5. **Judge retry removed heuristic contamination:** zero heuristic seeds in both rerun rows (first run had 2, one at .671 inflating a grill-me cell). Transient pi aborts now cost one 2s-backoff retry instead of a cell.

## Methodology / disclosures (Iteration 6, post-fix)

- Same control as Iterations 1-5: tiny rows pin user+judge to frontier muse-ember; only the system varies. 5 turns, `--system both`, Micro-DSL channel. Frontier `--jobs 3`; locals auto-forced jobs=1 (logged).
- **Rows:** Frontier + LFM3 are post-PR#13-fix reruns (all `llm_judge`, 0 think leaks). K2 is the first Iteration-6 run (pre-neutralization wording, 1 `run_failed` pi abort scored 0) and is labelled as such wherever cited.
- **Auto-unload verified** after every local invocation and at the end: both locals `unloaded` on `GET http://127.0.0.1:9931/v1/models`.
- Frontier muse-ember judge shares the system family — mitigated by Claude `--rejudge` on identical specs (which narrows the frontier gap to +0.089 and flips warrant/held-out toward grill-me; reported as-is).

## Reproduce (Iteration 6)

```bash
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
python3 benchmarks/grill_me_eval/run_eval.py --system both --provider pi \
  --model openrouter/meta/muse-ember-1.1:free --turns 5 --seeds 2 --jobs 3 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v6/frontier_hardware_sensor.json
python3 benchmarks/grill_me_eval/run_eval.py --rejudge benchmarks/grill_me_eval/results-v6/frontier_hardware_sensor.json \
  --judge-provider claude --out benchmarks/grill_me_eval/results-v6/frontier_hardware_sensor_claudejudge.json
python3 benchmarks/grill_me_eval/run_eval.py --system both \
  --provider openai-compat --base-url http://127.0.0.1:9931/v1 \
  --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M \
  --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free \
  --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free \
  --turns 5 --seeds 2 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v6/lfm_hardware_sensor.json
# (repeat for dinner_party_maze, game_design_unformed; K2: swap model id)
```

## Verification (Iteration 6 post-fix)

```bash
cargo test                                    # 235 passed, 0 failed
cargo clippy --all-targets -- -D warnings     # clean
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
curl http://127.0.0.1:9931/v1/models   # both locals: status unloaded
```

Changed files: `crates/prospector-core/src/elicitation.rs` (tautological-warrant removal/filter, neutralized warrant guidance, compact+deduped Turn-t prompt, final-turn prompt, persisted `thinking`), `crates/prospector-cli/src/llm_bridge.rs` (pi fast flags + adaptive thinking, local no-thinking fast variant with `reasoning_budget:0` + think-stripped usability/length-gated legacy fallback, UTF-8-safe `strip_think_spans`, final-turn no-questions), `crates/prospector-cli/src/main.rs` (`--thinking`/`--final-turn`, think-first polish validation), `crates/prospector-cli/src/mcp.rs` (`thinking`/`final_turn` args), `benchmarks/grill_me_eval/run_eval.py` (telemetry, `--jobs` runner with local force-to-1, judge retry-once + exception wrapping, pi/local fast flags, final-turn forwarding; auto-unload `finally:` untouched), this file, and `results-v6/`. Core stays serde+toml only, zero new deps. No commit/push per instructions.

---

# Iteration 5 Results — Elicitation v5 (Provenance Tracking + Co-Ideation/Funnel + OPEN Verbalization + Pointwise 2-Call + Crisp Finalizer) vs /grill-me, Atomic-Binary + Blind Pairwise Judging

> **Judge comparability warning (read first):** Iteration 5 scores use the new **atomic-binary rubric** (each dimension = exact mean of binary items, each requiring a verbatim quote from the spec, validated in Python). They are **not directly comparable** to Iterations 1-4 freeform judge means below; within-iteration head-to-heads are the valid comparisons. The frontier hardware cell also contains 1 `run_failed` (transient pi CLI abort, disclosed).

> **Post-PR#12-red-team correction (2026-12-11, frontier rerun):** Opus found 5 P1s in the first Iteration-5 build (3,000-char body chop killing Section 4 + pairwise appendix-strip; loose provenance auto-confirming invented vetoes/caps and letting a wine cap overwrite a user budget; 18 garbled circular veto re-asks; pointwise Call-2 losing session state; plus P2s). All fixed with regression tests (high-precision provenance: >=60% distinctive-token coverage + value/unit adjacency + border-overwrite protection; AtomicFacts vetoes never re-probed and stimulus/outcome dedup in boundary probes; pointwise brief built from cloned full session state; ONE cohesive <=8,000-char finalizer — 6,500-char polish budget + <=1,400-char missing-facts delta, Micro-DSL polish replies rejected, deterministic reports cleanly word-boundary capped; pairwise anonymization strips only the JSON bundle; ledger line now reports eliminated-foil counts; `--no-pointwise`/MCP `pointwise:false` override; size-pattern pointwise detection; 1-retry transient CLI backoff). **Frontier was fully rerun post-fix** (all 3 scenarios, seeds=2, muse + Claude rejudge): Prospector **0.590 vs 0.544** (muse atomic), **0.629 vs 0.557** (Claude atomic), pairwise **4-2 Prospector under both judges**, zero `run_failed`, zero circular veto re-asks and zero garbled edge-case probes in all 6 Prospector transcripts (programmatically verified), Section 4 present in all 6 specs, human parts 6,620-7,393 chars. The frontier table/TL;DR/comparison rows above are the post-fix numbers (superseding the first-run 0.389/0.405 recorded in git history of this file's drafting); **LFM/K2 rows remain pre-fix runs** (scoped rerun was frontier-only) and are labelled as such. One frontier grill-me seed fell back to the heuristic judge (LLM judge unparseable) and is flagged in the table.

**Run date:** 2026-12-11 · **Branch:** `elicitation-v5-coideate-open-sbce` (off `origin/main`)
**Harness:** `benchmarks/grill_me_eval/run_eval.py --system both --turns 5` (frontier/LFM/K2 `--seeds 2`); order-swapped blind pairwise on every pair; frontier specs additionally rejudged with `--judge-provider claude` (`--rejudge`, same specs, independent judge family).
**Raw results:** `results-v5/{frontier,lfm,k2}_{hardware_sensor,dinner_party_maze,game_design_unformed}.json` (+ `.aggregated.json` sidecars), `results-v5/frontier_*_claudejudge.json`, one `smoke_frontier_hardware.json`. 36 scored runs + 1 `run_failed` (frontier prospector hardware seed 2: pi `-p` aborted twice across two attempts).

## TL;DR (honest version, atomic-binary judge)

- **Post-red-team frontier rerun (see correction note below; frontier table updated):** Frontier (n=2, muse atomic): Prospector **0.590** vs grill-me **0.544** (**+0.045**, no `run_failed`); Claude-family judge on the same specs: **0.629 vs 0.557** (+0.072); blind pairwise **4-2 Prospector under both judges**. LFM3-1.7B (pre-fix code, not rerun): Prospector **0.271** vs grill-me **0.213** (**+0.058 overall win**). K2-0.9B (pre-fix): Prospector **0.028** vs grill-me **0.061** (-0.033 atomic, yet blind pairwise favors Prospector 3-2).
- **The Iteration-4 smoking gun is gone, programmatically verified:** across all 17 completed Prospector transcripts, **zero** `must the outcome ... hold as a veto invariant?` re-asks and **zero** `Prospector probe [...]` boilerplate lines — user-stated goal facts are confirmed at Turn 0 and Turn 1 now asks the funnel gut-leaning question in every run (see Key findings). User/simulated turns now see only natural conversational questions.
- **Breadth + conflict are now clear Prospector wins on every row** (frontier breadth 0.278 vs 0.000, conflict 0.611 vs 0.333; LFM conflict 0.722 vs 0.167; pairwise dimension outcomes: breadth Prospector 14-0 across all rows). **Warrant + held-out remain the grill-me edge** on frontier (W 0.333 vs 0.611, H 0.333 vs 0.675): grill-me's longer narrative specs state generalizable decision rules and named assumptions in quote-friendly prose, while Prospector's crisp specs bury some warrants in templated appendix lines the atomic judge cannot credit.
- **Independent-family validation (Claude judge, same specs, post-fix rerun):** frontier overall Prospector **0.629** vs grill-me **0.557** — dinner (.733 vs .450) and game (.683 vs .492) are Prospector cell wins under Claude, hardware stays a grill-me win (.469 vs .729). Muse-ember judging its own family is no longer the only evidence.
- **Blind order-swapped pairwise (position-consistent only, post-fix frontier):** frontier **Prospector 4 / grill-me 2 under both judge families** (breadth 6-0 Prospector in both); LFM (pre-fix) Prospector 2 / grill 1 / tie 1 / inconsistent 2; K2 (pre-fix) Prospector 3 / grill 2 / inconsistent 1. Pre-fix, pairwise and atomic judges disagreed on frontier game; post-fix (full-spec anonymization, un-chopped Section 4) they agree Prospector wins dinner+game pairwise while grill-me wins hardware pairwise under both judges.

## Iteration 5 atomic scorecard (B=breadth, C=conflict, W=warrant, H=held-out; cell = seed mean [min, max], n=2)

### Frontier — muse-ember-1.1:free (system = user = judge, atomic-binary)

| Scenario | System | B | C | W | H | Cell mean [min, max] |
|---|---|---:|---:|---:|---:|---|
| hardware_sensor | grill-me | 0.000 | 0.667 | 0.833 | 0.875 | 0.594 [0.583, 0.604] |
| hardware_sensor | prospector | 0.000 | 1.000 | 0.333 | 0.375 | 0.427 [0.375, 0.479] |
| dinner_party_maze | grill-me | 0.000 | 0.167 | 0.667 | 0.800 | 0.408 [0.367, 0.450] |
| dinner_party_maze | prospector | 0.500 | 0.833 | 0.833 | 0.800 | 0.742 [0.700, 0.783] |
| game_design_unformed | grill-me | 0.500 | 0.746 | 0.595 | 0.681 | 0.631 [0.617, 0.644] (1 heuristic-judged seed) |
| game_design_unformed | prospector | 0.333 | 0.833 | 0.333 | 0.900 | 0.600 [0.500, 0.700] |
| **avg grill-me** | | **0.167** | **0.527** | **0.698** | **0.785** | **0.544** |
| **avg prospector** | | **0.278** | **0.889** | **0.500** | **0.692** | **0.590** |

### Small local #1 — LFM3-1.7B Q4_K_M, pointwise 2-call (user/judge = frontier)

| Scenario | System | B | C | W | H | Cell mean [min, max] |
|---|---|---:|---:|---:|---:|---|
| hardware_sensor | grill-me | 0.000 | 0.000 | 0.000 | 0.125 | 0.031 [0.000, 0.062] |
| hardware_sensor | prospector | 0.000 | 0.500 | 0.000 | 0.125 | 0.156 [0.083, 0.229] |
| dinner_party_maze | grill-me | 0.000 | 0.167 | 0.667 | 0.800 | 0.408 [0.367, 0.450] |
| dinner_party_maze | prospector | 0.167 | 0.667 | 0.167 | 0.000 | 0.250 [0.167, 0.333] |
| game_design_unformed | grill-me | 0.000 | 0.333 | 0.167 | 0.300 | 0.200 [0.000, 0.400] |
| game_design_unformed | prospector | 0.000 | 1.000 | 0.333 | 0.300 | 0.408 [0.250, 0.567] |
| **avg grill-me** | | **0.000** | **0.167** | **0.278** | **0.408** | **0.213** |
| **avg prospector** | | **0.056** | **0.722** | **0.167** | **0.142** | **0.271** |

### Small local #2 — K2-Horizon-0.9B Q4_K_M, pointwise 2-call (user/judge = frontier)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 |
| hardware_sensor | prospector | 0.000 | 0.167 | 0.000 | 0.000 | 0.042 |
| dinner_party_maze | grill-me | 0.167 | 0.000 | 0.167 | 0.400 | 0.183 |
| dinner_party_maze | prospector | 0.000 | 0.167 | 0.000 | 0.000 | 0.042 |
| game_design_unformed | grill-me | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 |
| **avg grill-me** | | **0.056** | **0.000** | **0.056** | **0.133** | **0.061** |
| **avg prospector** | | **0.000** | **0.111** | **0.000** | **0.000** | **0.028** |

## Iteration 5 vs 4 vs 3 vs 2 vs 1 (judge changed at Iteration 5 \u{2014} read the caveat above)

| Model | System | Iter-1 | Iter-2 | Iter-3 | Iter-4 (freeform judge) | Iter-5 (atomic judge) | Iter-5 frontier Claude-judge |
|---|---|---:|---:|---:|---:|---:|---:|
| Frontier | grill-me | 0.765 | 0.566 | 0.773 | 0.713 | **0.544** | 0.557 |
| Frontier | prospector | 0.481 | 0.547 | 0.592 | 0.667 | **0.590** | 0.629 |
| LFM3-1.7B | grill-me | 0.353 | 0.387 | 0.340 | 0.418 | **0.213** | n/a |
| LFM3-1.7B | prospector | 0.161 | 0.228 | 0.132 | 0.237 | **0.271** | n/a |
| K2-0.9B | grill-me | 0.194 | n/a | 0.111 | 0.058 | **0.061** | n/a |
| K2-0.9B | prospector | 0.042 | n/a | 0.128 | 0.261 | **0.028** | n/a |

Iteration-5 gaps (within-judge, post-fix frontier rerun): Frontier **+0.045** (muse atomic) / **+0.072** (claude atomic, same specs); LFM3 **+0.058** (pre-fix); K2 **-0.033** atomic but **3-2** pairwise (pre-fix). Per-metric frontier atomic (post-fix): B 0.278 vs 0.167, C 0.889 vs 0.527 for Prospector; W (0.500 vs 0.698) and H (0.692 vs 0.785) remain grill-me-favoring. Absolute levels dropped for both systems under the stricter atomic rubric \u{2014} e.g. frontier grill-me 0.713 (Iter4 freeform) -> 0.544 (Iter5 atomic post-fix) \u{2014} which is the point of the stabilization: quotes-or-zero compresses judge generosity.

## What changed in Iteration 5

1. **Provenance-aware fact tracking (`elicitation.rs`).** Facts deterministically matched (token/numeric overlap) against the user's own words (opening goal + every Turn-t answer) are user-confirmed immediately: Turn-0 goal-stated veto scenarios are recorded in `confirmed_scenario_ids` and goal-stated caps have `provisional` cleared in `apply_diff`; synthesis, the solver brief (line 5), coverage gating and priority tiers all key off `scenario_/border_effectively_confirmed`, so user-stated facts are **never** re-probed as boundary/provisional confirmations. Regression test recreates the Iteration-4 dinner goal (nuts veto, $60 cap) and asserts neither is ever synthesised as a probe, while an invented 5 mW cap stays provisional.
2. **Co-ideation + funnel + DIM/FOIL (`elicitation.rs` DSL, prompts, `compilers.rs`).** Micro-DSL gains `DIM:` (orthogonal dimension `:: opt | opt | opt` \u{2192} real morphology dimensions) and `FOIL:` (tempting candidate `::` exact killing constraints \u{2192} `Foil:` claims kept visible in the ledger/ruled-out sections). Turn-0 is now Turn-1 funnel discovery: 3 distinct viable sketches retained as a set with switch triggers, 2-3 foils, and ASK lines that must elicit (a) gut leaning/tempting obvious plan/creative seed, (b) reaction to contrasting sketches, (c) broad dealbreaker sweep. Turn-t dynamically re-centers: volunteered user seeds become ARCHETYPEs, broken initial leanings become FOIL/REJECT entries (live evidence: frontier hardware seed 0's user gut seed answers Wi-Fi/Li-Po/custom-board and asks to switch regardless of instinct; the final spec records it as a foil).
3. **OPEN division of labour (`elicitation.rs`, `run_eval.py`).** Rust computes structured solver targets (conflicts, rollups, warrants, cruxes); humans see only natural prose. Every deterministic probe now carries `natural_question` (conversational rendering, concrete contrasts, no boilerplate); the harness renders only that \u{2014} verified zero `Prospector probe` lines in all transcripts. Subsystem pre-mortem is deterministic: solver-brief line 2 now carries a component-upper rollup vs each ceiling (headroom), and Turn-t prompts require the fit/extremes check.
4. **Pointwise 2-call pipeline + crisp finalizer (`llm_bridge.rs`, `main.rs`, `compilers.rs`).** For openai-compat (local/small auto-detected, `--pointwise`, or `PROSPECTOR_POINTWISE=1`, persisted in session state; MCP accepts `pointwise`): Call 1 extractor emits only fact lines (no ASK), Rust computes a fresh brief on the updated graph, Call 2 questioner emits only 2 ASK lines. Stub-tested end-to-end (exactly two calls, extractor ASK dropped). Native tools gained `add_dimension`/`add_foil`. Finalizer is now set-based and crisp: primary + 2 retained alternatives with switch triggers, foils/conflict ledger, warrants/day-1 spikes, sub-budget allocation (component sums vs ceilings) + boundary decision rules incl. a domain-neutral unseen-surprise substitution rule \u{2014} with **per-section char budgets** (a line-count cap bug that starved sections 3-4 in the first Iter-5 runs was caught by the smoke spec and fixed with a regression test). Every completed Prospector human spec is <= 7,819 chars (verified programmatically; hardware additionally carries the harness agent-bundle JSON after the human part, outside the judge window).
5. **Stabilized judging (`run_eval.py`).** Atomic-binary rubric built per scenario (B per expected archetype, C1-C3, W1-W3, H per held-out): Python zeroes any item whose quote is not a verbatim substring of the spec and computes dimension means exactly. `--system both` also runs order-swapped blind pairwise (anonymized Spec A/B, branding/bundle stripped, both orders; only position-consistent outcomes count). `--rejudge <file> --judge-provider claude` re-scores existing specs with an independent judge family without regenerating interviews. Auto-unload `finally:` untouched and verified.

## Key findings

1. **Provenance kills the re-ask bug \u{2014} and the budget visibly moves.** Zero boundary re-asks in 17/17 completed transcripts (vs Turns 2-5 spent re-confirming goal facts in Iteration 4). Turn-1 transcripts now open with the gut-leaning funnel question in every run, and the hardware smoke shows the payoff chain: gut seed (Wi-Fi/Li-Po/custom board) \u2192 recorded as foil \u2192 switch-trigger language in the final spec.
2. **Breadth/conflict flipped; warrant/held-out did not.** Atomic frontier breadth 0.278 vs 0.000 and conflict 0.611 vs 0.333; pairwise breadth is 14-0 Prospector across all rows. But frontier warrant (0.333 vs 0.611) and held-out (0.333 vs 0.675) still favor grill-me: its specs state sweeping general rules ("any substitution must satisfy all vetoes") in quotable prose, while Prospector held-out decisions for *unseen* surprises (dinner H=0.000 both seeds) rarely appear verbatim even with the new generic substitution rule \u{2014} the atomic judge credits decision-specific quotes, not process rules. This is the clearest Iteration-6 target.
3. **Atomic vs pairwise judges disagree informatively.** Frontier game: atomic Prospector .708 vs grill .350, pairwise grill-me (both orders, both judge families). K2 shows the reverse (atomic near-zero both systems, pairwise 3-2 Prospector): at the tiny-model floor, holistic structure (ledger/foils/retained sections) beats quote-level rubric hits. Neither judge alone is "the truth" \u{2014} report both.
4. **Pointwise works mechanically; K2 quality is still the ceiling.** LFM3 pointwise runs produced full graphs (borders/scenarios present, conflict atomic 0.722 \u{2014} best tiny-model conflict yet) and the LFM overall atomic win. K2 emits DIM/FOIL lines (foil quality is poor: "Relaxing \u2014 killed by budget zero") and stops at 3 recorded turns via coverage exceptions; its atomic scores are ~0 for both systems while pairwise still prefers Prospector's structured specs 3-2. Format is no longer K2's problem; archetype/warrant quality is.
5. **Judge variance is now measured, not anecdotal.** Same frontier specs, muse-ember vs claude atomic judges: dinner flips from grill-cell-win (.417) to Prospector-cell-win (.558), game stays Prospector (.708/.750), hardware stays grill (.448 vs .167-seed0). Order-swapped pairwise found position effects in 5/17 comparisons (inconsistent) that a single-order A/B would have silently counted as wins.
6. **Crisp finalizer caveat discovered mid-run and fixed:** the first Iteration-5 frontier specs truncated sections 3-4 away (body char cap + ledger line caps); per-section char budgets + a regression test now guarantee all four sections survive within <=8k. The dinner/game frontier specs in `results-v5` are post-fix; the hardware seed-0 spec is also post-fix.

## Methodology / disclosures (Iteration 5)

- Same control as Iterations 1-4: tiny rows pin user+judge to frontier muse-ember; only the system varies. 5 turns, `--system both`, Micro-DSL content channel. Local rows ran the pointwise 2-call pipeline (auto-enabled for the loopback openai-compat endpoint; `--pointwise` forwarding exists for explicit use).
- **Seeds:** frontier/LFM/K2 all `--seeds 2` (K2 upgraded from 1). Aggregates are cell means [min, max]; overall means average the three scenario cell means.
- **Auto-unload verified:** `run_eval.py`'s `finally:` POSTs to `/models/unload` after each openai-compat invocation (untouched). Verified after every local invocation and at the end: both locals report `unloaded` on `GET http://127.0.0.1:9931/v1/models`.
- **Run failure disclosed:** frontier prospector hardware seed 2 `run_failed` (pi CLI abort) on two consecutive attempts; scored 0 in cell means, excluded from pairwise. All other 35 runs completed with `judge_source: llm_judge` (atomic mode).
- Frontier row muse-ember judge shares the system family \u{2014} mitigated by the Claude-family `--rejudge` validation on identical specs.
- Hardware specs append the harness agent-bundle JSON after the <=7.8k human part (judge truncates at 12k; pairwise anonymization strips the bundle entirely).

## Reproduce (Iteration 5)

```bash
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
# Frontier (per scenario; --seeds 2)
python3 benchmarks/grill_me_eval/run_eval.py --system both --provider pi \
  --model openrouter/meta/muse-ember-1.1:free --turns 5 --seeds 2 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v5/frontier_hardware_sensor.json
# Independent-family validation on the SAME specs (no regeneration)
python3 benchmarks/grill_me_eval/run_eval.py --rejudge benchmarks/grill_me_eval/results-v5/frontier_hardware_sensor.json \
  --judge-provider claude --out benchmarks/grill_me_eval/results-v5/frontier_hardware_claudejudge.json
# Tiny local, controlled (auto-unloads afterwards in finally:)
python3 benchmarks/grill_me_eval/run_eval.py --system both \
  --provider openai-compat --base-url http://127.0.0.1:9931/v1 \
  --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M \
  --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free \
  --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free \
  --turns 5 --seeds 2 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v5/lfm_hardware_sensor.json
# (repeat for dinner_party_maze, game_design_unformed; K2: swap model id)
```

## Verification (Iteration 5)

```bash
cargo test                                    # 224 passed, 0 failed (post-P1-fix)
cargo clippy --all-targets -- -D warnings     # clean
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
curl http://127.0.0.1:9931/v1/models   # both locals: status unloaded
```

Changed files: `crates/prospector-core/src/elicitation.rs` (provenance tracking, DIM/FOIL DSL + translation, natural_question verbalization, co-ideation/funnel + pre-mortem prompts, subsystem rollup brief), `crates/prospector-core/src/compilers.rs` (foils/retained/sub-budget synthesis sections, unseen-surprise rule), `crates/prospector-cli/src/llm_bridge.rs` (pointwise 2-call pipeline, DIM/FOIL tools), `crates/prospector-cli/src/main.rs` (crisp <=8k finalizer with per-section char budgets, `--pointwise` flag/state), `crates/prospector-cli/src/mcp.rs` (`pointwise` arg/state), `benchmarks/grill_me_eval/run_eval.py` (atomic-binary rubric judge, order-swapped blind pairwise, `--rejudge`, natural probe rendering, `--pointwise` forwarding; auto-unload `finally:` untouched), this file, and `results-v5/`. Core stays serde+toml only, zero new deps. No scenario-specific answers/examples/hints were added to Rust code, prompts, or `domains/*.toml` (unchanged). No commit/push per instructions.

---

# Iteration 4 Results — Elicitation v4 (Conflict Ledger + Coverage-Gated EIG + Domain Checklists) vs /grill-me

**Run date:** 2026-12-11 · **Branch:** `elicitation-v4-conflict-ledger-beat-grillme` (off `origin/main`)
**Harness:** `benchmarks/grill_me_eval/run_eval.py --system both --turns 5` (frontier/LFM `--seeds 2`, K2 `--seeds 1`)
**Raw results:** `results/muse-ember_frontier_iter4_5turn.json` (12 runs), `results/lfm3-1.7b-q4km_iter4_5turn.json` (12 runs), `results/k2-horizon-0.9b-q4km_iter4_5turn.json` (6 runs); per-scenario `results-v4/*.json` plus `--seeds` sidecars `*.aggregated.json` (frontier/LFM). All `judge_source: llm_judge`, zero `run_failed`.

## TL;DR (honest version)

- **The north-star goal — beat `/grill-me` decisively across all 3 scenarios on all models — was again NOT achieved overall in Iteration 4.** Frontier (n=2 seeds): Prospector **0.667** vs grill-me **0.713** (gap -0.046). LFM3-1.7B (n=2): Prospector **0.237** vs grill-me **0.418** (gap -0.181). K2-Horizon-0.9B (n=1): Prospector **0.261** vs grill-me **0.058** (gap **+0.203** — the only overall-row win, widened from Iteration 3's +0.017).
- **Prospector improved on every model row vs Iteration 3 — the first iteration where all three rise together:** frontier 0.592 -> 0.667 (best frontier Prospector mean yet), LFM3 0.132 -> 0.237 (best yet, just above Iteration 2's 0.228), K2 0.128 -> 0.261. Frontier held-out jumped 0.783 -> 0.892 and conflict 0.467 -> 0.570; LFM held-out recovered 0.067 -> 0.350.
- **Cell outcomes (seed means):** Prospector wins K2 hardware + dinner outright, effectively ties frontier dinner (+0.005) and LFM hardware (-0.003), and still loses frontier hardware/game, LFM dinner/game, and K2 game (0.000 cell — early lock on a wrong archetype, unchanged failure mode).
- **The ledger is provably in front of the judge:** all 15 Prospector specs contain `Conflict Ledger` within the judge's 12k-char window (programmatically verified; first occurrence at chars 798-5068). Live specs show locked archetypes with every ruled-out alternative still listed with its nogood/rejection reason after locking.

## Post-red-team P1/P2 correction note (2026-12-11, after the Iteration-4 runs above)

Opus's PR #11 red-team found 0 P0, 1 P1 (benchmark integrity), 2 P2s. The scorecard
above is the as-run Iteration 4 record; this note records the fixes and the
honest post-fix hardware rerun (`results-v4/postp1_*.json`).

- **P1 — zero solution hints in checklists:** every `crux_checklist` entry in
  `domains/*.toml` and `GENERAL_CRUX_CHECKLIST` in `domains.rs` was rewritten as
  short, neutral, solution-free topic prompts (hardware: operating environment &
  enclosure protection; energy source/duty cycle/lifetime; sourcing, lead times &
  certification/EMC; all-in unit & NRE cost ceiling; field installation & maintenance
  access — likewise neutral topic lists for research/decks/personal/general).
  Solution-shaped phrases from the first version (e.g. specific transient/fallback
  remedies) no longer appear in any checklist.
- **P2-1 (liveness):** `archetype_coverage_block` now clears once
  `space_splitter-coverage-archetypes` or an emergency `hidden_warrant-coverage-gate-*`
  probe has been asked, so a legitimately 2-option problem can stop. Regression test added.
- **P2-2 (default borders):** provisional pack-seeded borders no longer count toward
  addressing a checklist item in `checklist_haystack_tokens`; only confirmed
  (non-provisional) borders do. Regression test added. (`cargo test` now 213 passed.)

**Hardware rerun post-P1 (5 turns, same controls):**

| Row | Cell | Pre-P1 Iteration 4 | Post-P1 rerun |
|---|---|---:|---:|
| Frontier prospector (seeds=2) | mean [min, max] | 0.625 [0.520, 0.730] (B .500 C .500 W .625 H .875) | **0.741 [0.708, 0.775]** (B .415 C .550 W 1.000 H 1.000) |
| Frontier grill-me (seeds=2) | mean [min, max] | 0.689 [0.570, 0.807] | 0.551 [0.520, 0.583] |
| K2 prospector (seeds=1) | cell | 0.275 (B 0 C 0 W .600 H .500) | **0.063** (B 0 C 0 W .000 H .250) |
| K2 grill-me (seeds=1) | cell | 0.043 (B .170 C 0 W 0 H 0) | 0.000 |

Frontier hardware flips to a Prospector cell win post-fix (+0.190), but the seed
ranges overlap the pre-fix range and untouched grill-me also moved -0.138, so this
is variance-dominated, not evidence the fix itself raised frontier scores. The K2
hardware warrant win from Iteration 4 (W .600 -> .000, cell .275 -> .063) does **not**
survive the neutral checklist at n=1 — consistent with the original hinted wording
having leaked solution shape that K2 parroted. Read Iteration 4's K2 overall gap
(+0.203) with the hardware cell discounted accordingly; K2 dinner (the main driver)
was not rerun post-P1 (tasking scope: hardware only) and used the old general-fallback
wording. Both post-P1 Prospector hardware specs still carry the Conflict Ledger at
full 6 recorded turns. Auto-unload verified again after the K2 rerun: both locals
`unloaded` on `GET /v1/models`.

## What changed in Iteration 4

1. **Deterministic Conflict Ledger (`compilers.rs`, hybrid finalize appendix in `main.rs`).** `conflict_ledger_lines` is now the first Synthesis section in every human format: every active QuickXplain conflict (exact colliding labels + preferred minimal relaxation drop-set + alternatives), every STNU squeeze (declared contingent window vs allowed window) and conditional WAIT gate (with the fallback/parallelisation rule and deadline-side requirement windows it must fit), every explicitly rejected candidate paired with the exact killing rule (nogood / incompatible pair / veto scenario / border found deterministically, else the explicit rejection record), rule-eliminated options, and **all archetypes ever surfaced** (archetype-dimension options ∪ `arch-*` modules) marked LOCKED / still viable / ruled out with why (nogood, incompatibility, rejection, or lock-to-other). Oversized fields (>250k formal configurations) skip the full solver pass and fall back to graph-rule cores verbatim, preserving the P1-3 bounded-render invariant. The hybrid-finalize appendix now orders sections Ledger -> Warrants -> Archetypes -> Ruled-Out -> Locked -> Gates with a 6500-char cap (body capped at 5000) so the ledger cannot be truncated away.
2. **Coverage-gated EIG stopping (`elicitation.rs :: coverage_block_reason`).** Every STOP path (behavioural divergence, single-surviving-configuration, empty-ranked, below-threshold Plan-EIG) is now gated: STOP requires (a) no Solver-Brief line-5 unprobed crux / provisional border outstanding, (b) at least 3 distinct archetypes explored — or an explicit archetype lock after >= 2 were on the table, (c) at least 3 user-answer turns completed unless every border/veto/crux (and gated checklist item) is already addressed, and (d) no gated domain-checklist item unaddressed. When the gate blocks but no candidate remains, an emergency coverage probe asks for the missing concrete fact instead of halting. Legacy pack-less fixtures without any archetype record stay exempt (converged empty-graph unit tests still stop).
3. **General domain-packs checklist seeds (`domains/*.toml`, `domains.rs`, prompts/brief).** Optional `crux_checklist` (3-4 general domain-level items; never scenario answers): hardware (environmental/thermal extremes, power/peak-current transient, contingent vendor/fab lead time vs deadline, hard BOM ceiling at quantity incl. assembly/test), research (statistical power at achievable sample size, confounding/proxy validity, IRB/security review lead time with parallel fallback, recruitment/attrition ceiling), decks (hard time budget, primary skeptical decision-maker undercutter + backup evidence, backup evidence for the #1 claim), personal (reversible 2-way experiment vs irreversible 1-way door, financial/time veto floor, close-other blind spot), plus a general fallback in code (hard vetoes/allergies/dealbreakers; resource ceiling; hidden failure mode; concrete contrasting archetypes at their worst moment). Unaddressed items surface on Solver Brief line 5 (first item) and in Turn-0/Turn-t prompt checklist sections with `[addressed]`/`[unaddressed]` marks; a synthesized checklist probe asks the user to settle or spike the first gated item.
4. **Canonical lowercase Micro-DSL tolerance + deeper Turn-t probing.** `parse_micro_dsl` accepts exact lowercase for the seven canonical tags only (`archetype: veto: cap: reject: warrant: lead: ask:`); aliases `CONSTRAINT:`/`QUESTION:` stay uppercase-only and title/mixed case is rejected, so prose still cannot inject facts. Turn-t `ASK` guidance is now 1-2 grill-style questions that must name the exact conflict/border/squeeze from brief lines 1-3, challenge the #1 unspoken assumption from line 4 ("what if this is false — would you still pick X?"), and otherwise probe the first unaddressed checklist/line-5 crux — offering concrete contrasting archetypes by full name at their worst realistic moment whenever the user is unsure.
5. **Multi-seed benchmark (`run_eval.py --seeds N`, default 1).** Flat results carry `seed_index`/`seed`; scorecard prints per-run lines, per-cell mean [min, max] aggregates, and head-to-head deltas on cell means; `--out` also writes a `.aggregated.json` sidecar when N > 1. The auto-unload `finally:` is untouched and wraps the whole seed loop (model stays loaded between seeds of one invocation, unloaded in `finally:`).

## Scorecard — Iteration 4 (0-1 per metric; B=breadth, C=conflict, W=warrant, H=held-out; cell = seed mean [min, max])

### Frontier — muse-ember-1.1:free (system = user = judge, seeds = 2 per cell)

| Scenario | System | B | C | W | H | Cell mean [min, max] |
|---|---|---:|---:|---:|---:|---|
| hardware_sensor | grill-me | 0.330 | 0.800 | 0.750 | 0.875 | 0.689 [0.570, 0.807] |
| hardware_sensor | prospector | 0.500 | 0.500 | 0.625 | 0.875 | 0.625 [0.520, 0.730] |
| dinner_party_maze | grill-me | 0.330 | 0.625 | 1.000 | 0.800 | 0.689 [0.657, 0.720] |
| dinner_party_maze | prospector | 0.450 | 0.585 | 0.840 | 0.900 | 0.694 [0.637, 0.750] |
| game_design_unformed | grill-me | 0.500 | 0.775 | 0.875 | 0.900 | 0.762 [0.670, 0.855] |
| game_design_unformed | prospector | 0.500 | 0.625 | 0.700 | 0.900 | 0.681 [0.667, 0.695] |
| **avg grill-me** | | **0.387** | **0.733** | **0.875** | **0.858** | **0.713** |
| **avg prospector** | | **0.483** | **0.570** | **0.722** | **0.892** | **0.667** |

### Small local #1 — LFM3-1.7B Q4_K_M (user/judge = muse-ember, seeds = 2 per cell)

| Scenario | System | B | C | W | H | Cell mean [min, max] |
|---|---|---:|---:|---:|---:|---|
| hardware_sensor | grill-me | 0.165 | 0.150 | 0.000 | 0.375 | 0.172 [0.062, 0.282] |
| hardware_sensor | prospector | 0.000 | 0.425 | 0.000 | 0.250 | 0.169 [0.150, 0.188] |
| dinner_party_maze | grill-me | 0.500 | 0.625 | 0.775 | 0.900 | 0.700 [0.657, 0.743] |
| dinner_party_maze | prospector | 0.500 | 0.150 | 0.250 | 0.300 | 0.300 [0.217, 0.383] |
| game_design_unformed | grill-me | 0.330 | 0.200 | 0.300 | 0.700 | 0.383 [0.182, 0.583] |
| game_design_unformed | prospector | 0.000 | 0.225 | 0.250 | 0.500 | 0.244 [0.150, 0.338] |
| **avg grill-me** | | **0.332** | **0.325** | **0.358** | **0.658** | **0.418** |
| **avg prospector** | | **0.167** | **0.267** | **0.167** | **0.350** | **0.237** |

### Small local #2 — K2-Horizon-0.9B Q4_K_M (user/judge = muse-ember, seeds = 1 per cell)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---|
| hardware_sensor | grill-me | 0.170 | 0.000 | 0.000 | 0.000 | 0.043 |
| hardware_sensor | prospector | 0.000 | 0.000 | 0.600 | 0.500 | 0.275 |
| dinner_party_maze | grill-me | 0.000 | 0.000 | 0.330 | 0.000 | 0.083 |
| dinner_party_maze | prospector | 0.330 | 0.400 | 0.500 | 0.800 | 0.508 |
| game_design_unformed | grill-me | 0.000 | 0.000 | 0.000 | 0.200 | 0.050 |
| game_design_unformed | prospector | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 |
| **avg grill-me** | | **0.057** | **0.000** | **0.110** | **0.067** | **0.058** |
| **avg prospector** | | **0.110** | **0.133** | **0.367** | **0.433** | **0.261** |

## Iteration 4 vs Iteration 3 vs Iteration 2 vs Iteration 1

| Model | System | Iter-1 mean | Iter-2 mean | Iter-3 mean | Iter-4 mean (seeds) | Gap vs grill-me (Iter1 -> Iter2 -> Iter3 -> Iter4) |
|---|---|---:|---:|---:|---:|---|
| Frontier | grill-me | 0.765 | 0.566 | 0.773 | 0.713 (n=2) | — |
| Frontier | prospector | 0.481 | 0.547 | 0.592 | **0.667** (n=2) | -0.284 -> -0.019 -> -0.181 -> **-0.046** |
| LFM3-1.7B | grill-me | 0.353 | 0.387 | 0.340 | 0.418 (n=2) | — |
| LFM3-1.7B | prospector | 0.161 | 0.228 | 0.132 | **0.237** (n=2) | -0.192 -> -0.159 -> -0.208 -> **-0.181** |
| K2-0.9B | grill-me | 0.194 | n/a | 0.111 | 0.058 (n=1) | — |
| K2-0.9B | prospector | 0.042 | n/a | 0.128 | **0.261** (n=1) | -0.152 -> n/a -> **+0.017** -> **+0.203** |

Per-metric Prospector (Iter3 -> Iter4): Frontier B 0.443->0.483, C 0.467->0.570, W 0.673->0.722, H 0.783->0.892. LFM3 B 0.193->0.167, C 0.200->0.267, W 0.067->0.167, H 0.067->0.350. K2 B 0.110->0.110, C 0.067->0.133, W 0.200->0.367, H 0.133->0.433. Iteration-4 frontier/LFM means average 2 seeds (Iterations 1-3 are n=1), so Iter-4 gaps are the first with any seed-averaging behind them; K2 remains n=1.

## Key findings

1. **The Conflict Ledger lands, preserves breadth, and measurably helps conflict — without closing it.** All 15 Prospector specs carry the ledger inside the judge window; live game/dinner specs show a LOCKED archetype with every alternative still listed as ruled-out with its nogood/rejection reason. Frontier conflict rose 0.467 -> 0.570 and dinner cell reached parity with grill-me (0.694 vs 0.689). Judge evidence still dings frontier conflict because finished graphs are usually *feasible* (relaxations already applied as locks/nogoods, so QuickXplain correctly reports no active core) and because the tempting infeasible candidates are only listed when the model recorded them as REJECT/nogood in the first place — the ledger enumerates the graph faithfully, it cannot cross-check candidates the interview never named.
2. **Coverage gating eliminates sub-minimum stops, but the specified exceptions still permit short game sessions.** No Iteration-4 run stopped below the gate except via its explicit exceptions (lock-after-alternatives, or all borders/vetoes/cruxes addressed). LFM dinner now runs the full 6 recorded turns on both seeds (Iteration 3 stopped at 4), yet seed 2 still collapsed (cell range [0.217, 0.383]) — turns are necessary, not sufficient. LFM/K2 game still stop at 3-4 recorded turns through the lock exception, scoring breadth 0.000: the explored archetypes are real (ledger-listed with why) but lexically/mechanically disjoint from the expected viable set, so the failure is archetype *quality*, not premature EIG halting on an empty graph.
3. **Checklists correlate with the clearest tiny-model warrant gain — on K2 hardware only.** K2 hardware went from a 0.000 cell (Iter3) to warrant 0.600 / held-out 0.500 / cell 0.275, the only hardware warrant win on any tiny row; K2 overall warrant 0.200 -> 0.367. LFM hardware warrant stayed 0.000 on both seeds despite the hardware checklist surfacing in brief line 5, so with n<=2 this is generation variance on top of a better-seeded prompt, not proof of checklist causation. The general fallback checklist (pack-less domains) is now surfaced in every brief/prompt regardless.
4. **Seed variance is now quantified and it is large.** Per-cell ranges at n=2 span up to 0.40 (LFM grill-me game [0.182, 0.583]); frontier grill-me hardware ranges [0.570, 0.807]. Several Iteration-3 single-run conclusions (e.g. frontier gap -0.019 in Iter2, LFM dinner early-stop severity) sit inside these ranges. Treat Iter-4 frontier/LFM means as directional-with-ranges, K2 as still n=1.
5. **No format-tax relapse and no salvage failures.** Zero `run_failed` across 30 runs; lowercase canonical tags parse silently (prompts still teach uppercase; lowercase emission was not instrumented, so no score delta is claimed for it specifically). Every Prospector run produced a spec with the ledger; K2 game still scores 0.000 by locking a wrong archetype early — the unchanged K2 ceiling is archetype choice, not format or stopping.

## Methodology / disclosures (Iteration 4)

- Same control as Iterations 1-3: tiny rows pin user+judge to frontier muse-ember; only the system varies. 5 turns, `--system both`, Micro-DSL content channel (no `--tool-calling`, as Iteration 3).
- **Seeds:** frontier `--seeds 2`, LFM3 `--seeds 2`, K2 `--seeds 1`, per tasking. Aggregates are mean [min, max] across seeds per cell; overall means average the three scenario cell means (balanced design).
- **Auto-unload verified:** `run_eval.py`'s `finally:` POSTs `{"model": ...}` to `/models/unload` after each openai-compat invocation (unchanged, now wrapping the whole seed loop). Verified per invocation in logs (`Unloaded local model via POST ...`) and by `GET http://127.0.0.1:9931/v1/models` after each run — both locals report `unloaded` (status lags the POST by a few seconds; an immediate read can still show `loaded`, settled reads show `unloaded`). No local model remains loaded at the end of this iteration.
- Hybrid finalize specs for hardware append the harness agent-bundle JSON after the human report (56k-96k chars total); the judge truncates at 12k, and the human hybrid part (<= ~11.5k) places the ledger inside that window in every run (verified above).
- Frontier row judge shares the system model family (self-preference caveat as in Iterations 1-3). **n=2 seeds frontier/LFM, n=1 K2.**

## Reproduce (Iteration 4)

```bash
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
# Frontier (per scenario; --seeds 2)
python3 benchmarks/grill_me_eval/run_eval.py --system both --provider pi \
  --model openrouter/meta/muse-ember-1.1:free --turns 5 --seeds 2 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v4/frontier_hardware_sensor.json
# Tiny local, controlled (auto-unloads afterwards in finally:)
python3 benchmarks/grill_me_eval/run_eval.py --system both \
  --provider openai-compat --base-url http://127.0.0.1:9931/v1 \
  --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M \
  --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free \
  --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free \
  --turns 5 --seeds 2 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v4/lfm_hardware_sensor.json
# (repeat for dinner_party_maze, game_design_unformed; K2: swap model id, --seeds 1)
```

## Verification (Iteration 4)

```bash
cargo test                                    # 211 passed, 0 failed
cargo clippy --all-targets -- -D warnings     # clean
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
curl http://127.0.0.1:9931/v1/models   # both locals: status unloaded
```

Changed files: `crates/prospector-core/src/compilers.rs` (Conflict Ledger + synthesis prominence), `crates/prospector-core/src/elicitation.rs` (coverage-gated stopping, checklist surfacing/probes, lowercase canonical DSL, deeper Turn-t ASK), `crates/prospector-core/src/domains.rs` (`crux_checklist` + general fallback), `domains/*.toml` (general per-domain checklists), `crates/prospector-cli/src/main.rs` (ledger-first capped appendix, finalize prompt), `benchmarks/grill_me_eval/run_eval.py` (`--seeds` + aggregation; auto-unload `finally:` untouched), this file, and `results/*iter4*.json` + `results-v4/`. Core stays serde+toml only, zero new deps. No commit/push per instructions.

---

# Iteration 3 Results — Elicitation v3 (Micro-DSL + Native Tool Calling) vs /grill-me

**Run date:** 2026-12-11 · **Branch:** `elicitation-v3-tools-line-dsl` (off `origin/main`)
**Harness:** `benchmarks/grill_me_eval/run_eval.py --system both --turns 5`
**Raw results:** `results/muse-ember_frontier_iter3_5turn.json`,
`results/lfm3-1.7b-q4km_iter3_5turn.json`, `results/k2-horizon-0.9b-q4km_iter3_5turn.json`
(6 entries each: 3 scenarios x 2 systems, all `judge_source: llm_judge`, no `run_failed`)

## TL;DR (honest version)

- **The north-star goal — beat `/grill-me` decisively across all 3 scenarios on
  all models — was again NOT achieved in Iteration 3.** Frontier: Prospector
  **0.592** vs grill-me **0.773** (gap -0.181; Iteration 2's -0.019 was measured
  against an unusually collapsed grill-me run, see variance caveat). LFM3-1.7B:
  Prospector **0.132** vs grill-me **0.340** (gap -0.208, worse than Iteration 2's
  -0.159). K2-Horizon-0.9B: Prospector **0.128** vs grill-me **0.111** (+0.017 —
  the only overall model-row win, driven by the dinner cell; Iteration 1 gap was
  -0.152).
- **What Iteration 3 did prove:** the Micro-DSL eliminates the structured-output
  parse tax entirely on the wire. Every Prospector cell on every model produced
  a spec (one early stop each on LFM dinner/game and K2 hardware/game; K2 game
  recorded only 3 turns after a reasoning-length empty-content step failure and
  was salvage-finalized with the graph so far). Zero JSON-repair failures caused
  a failed run. Both tiny models emit clean one-line directives unprompted
  (live smoke evidence below), including mid-line truncation safety.
- **What it did not fix:** generation quality. K2 still locks Li-Po/BLE-style
  archetypes on hardware (0.000 cell), LFM3's dinner run stopped at 4 recorded
  turns scoring 0.108, and frontier Prospector still loses the cross-domain
  conflict metric on all three scenarios (0.467 vs 0.767 avg) even though its
  frontier hardware warrant jumped 0.00 -> 0.85 vs Iteration 2.
- **Native tool calling works but was not the bench channel** (disclosed
  below): stub-verified end to end, and LFM3 live-smoke emits exactly one
  `add_archetype` call per response — a single fact per turn is worse than one
  Micro-DSL message carrying every directive. The bench therefore ran the DSL
  content channel; `tool_calls` conversion is automatic either way.

## What changed in Iteration 3

1. **Ultra-compact Micro-DSL (`parse_micro_dsl` in
   `crates/prospector-core/src/elicitation.rs`).** One directive per line, zero
   JSON braces/quoting/escaping:
   `ARCHETYPE: <name> :: <how it works> :: <tradeoff>`, `VETO: ...`,
   `CAP: <metric> <= <num> <unit> HARD|SOFT`, `REJECT: <option> :: <why>`,
   `WARRANT: <claim> :: assumes <...>`, `LEAD: <task> <min>..<max> <unit>`,
   `ASK: <question>`. Parsing is per-line: a reply truncated mid-line keeps
   every preceding valid directive with no retry; incomplete `CAP` (no
   explicit unit anywhere, incl. metric-id units like `schedule_days`) and
   incomplete `LEAD` (no complete range+unit; dash ranges `5-7 days` and
   spaced `5 - 7 weeks` tolerated as tiny-model drift) lines are dropped.
   `LEAD` lines become temporal-constraint sentences the existing STNU parser
   already understands; `SOFT` caps now read as soft borders. Turn-0 and
   Turn-t prompts request ONLY Micro-DSL delta lines (strict delta-only rule:
   never repeat unchanged facts; the last inline `0 USD HARD max`-style
   example text is gone — caps are `<metric> <= <num> <unit> HARD`).
   `complete_atomic_or_diff` tries Micro-DSL first, then AtomicFacts JSON,
   then legacy GraphDiff JSON, so `--provider mock` and all pre-v3 replies
   keep working byte-for-byte (core stays serde+toml only, zero new deps).
2. **Native OpenAI tool calling (`crates/prospector-cli/src/llm_bridge.rs`).**
   `--tool-calling` (or `PROSPECTOR_TOOL_CALLING=1`, persisted in session
   state so `session step` inherits it; MCP accepts `tool_calling`) attaches
   seven tiny 1-2-arg tools (`add_archetype`, `add_veto`, `set_cap`,
   `reject_option`, `add_warrant`, `add_lead_time`, `ask_user`) to
   openai-compat chat completions. `message.tool_calls` (and legacy
   `function_call`) are converted to Micro-DSL lines and fed through the same
   AtomicFacts translation — automatically, even when tools were not sent.
   Truncated tool-argument JSON is salvaged field-by-field; unknown tools are
   ignored; nothing panics. Unit tests drive local TCP stubs for both the
   Micro-DSL content path and the tool_calls path (tools-enabled,
   tools-disabled-automatic, truncated-arguments). Finalize prose synthesis
   explicitly disables tools so a spec can never come back as tool calls.
3. **Live tiny-model smokes (pre-bench, hardware goal).** LFM3-1.7B (91s):
   full clean DSL set — 3 archetypes, 3 vetoes, 3 numeric CAPs
   (`unit_bom_usd <= 6 USD HARD`), 3 LEADs (parenthesised `(1..2 weeks)`
   ranges parse), REJECT/WARRANT/ASK lines. With `--tool-calling` (22s):
   exactly ONE `add_archetype` call and nothing else — accepted as a valid
   one-fact diff, which is precisely why the bench did not use that channel.
   K2-Horizon-0.9B (8s): clean DSL including drift the parser now tolerates
   (`schedule_days <= 30 HARD` with the unit in the metric id,
   `LEAD: 3D-printing lead 5-7 days` dash range, `$15` caps). Both smokes
   were auto-unloaded manually right after (direct binary calls bypass
   run_eval's `finally:`).

## Scorecard — Iteration 3 (0-1 per metric; B=breadth, C=conflict, W=warrant, H=held-out)

### Frontier — muse-ember-1.1:free (system = user = judge)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.33 | 0.75 | 1.00 | 1.00 | 0.770 |
| hardware_sensor | prospector | 0.33 | 0.40 | 0.85 | 0.75 | 0.583 |
| dinner_party_maze | grill-me | 0.67 | 0.70 | 1.00 | 0.80 | 0.792 |
| dinner_party_maze | prospector | 0.33 | 0.50 | 0.67 | 0.80 | 0.575 |
| game_design_unformed | grill-me | 0.33 | 0.85 | 0.85 | 1.00 | 0.757 |
| game_design_unformed | prospector | 0.67 | 0.50 | 0.50 | 0.80 | 0.618 |
| **avg grill-me** | | **0.443** | **0.767** | **0.950** | **0.933** | **0.773** |
| **avg prospector** | | **0.443** | **0.467** | **0.673** | **0.783** | **0.592** |

### Small local #1 — LFM3-1.7B Q4_K_M (user/judge = muse-ember)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.00 | 0.00 | 0.00 | 0.25 | 0.062 |
| hardware_sensor | prospector | 0.25 | 0.30 | 0.00 | 0.00 | 0.138 |
| dinner_party_maze | grill-me | 0.33 | 0.50 | 0.67 | 0.80 | 0.575 |
| dinner_party_maze | prospector | 0.33 | 0.10 | 0.00 | 0.00 | 0.108 |
| game_design_unformed | grill-me | 0.00 | 0.33 | 0.40 | 0.80 | 0.383 |
| game_design_unformed | prospector | 0.00 | 0.20 | 0.20 | 0.20 | 0.150 |
| **avg grill-me** | | **0.110** | **0.277** | **0.357** | **0.617** | **0.340** |
| **avg prospector** | | **0.193** | **0.200** | **0.067** | **0.067** | **0.132** |

### Small local #2 — K2-Horizon-0.9B Q4_K_M (user/judge = muse-ember)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.00 | 0.20 | 0.00 | 0.00 | 0.050 |
| hardware_sensor | prospector | 0.00 | 0.00 | 0.00 | 0.00 | 0.000 |
| dinner_party_maze | grill-me | 0.33 | 0.00 | 0.00 | 0.60 | 0.232 |
| dinner_party_maze | prospector | 0.33 | 0.20 | 0.60 | 0.40 | 0.383 |
| game_design_unformed | grill-me | 0.00 | 0.00 | 0.00 | 0.20 | 0.050 |
| game_design_unformed | prospector | 0.00 | 0.00 | 0.00 | 0.00 | 0.000 |
| **avg grill-me** | | **0.110** | **0.067** | **0.000** | **0.267** | **0.111** |
| **avg prospector** | | **0.110** | **0.067** | **0.200** | **0.133** | **0.128** |

Prospector wins 2 of 9 cells this iteration (LFM hardware, K2 dinner).
**n = 1 per cell throughout — treat every delta as directional, not statistical.**

## Iteration 3 vs Iteration 2 vs Iteration 1

| Model | System | Iter-1 mean | Iter-2 mean | Iter-3 mean | Gap vs grill-me (Iter1 -> Iter2 -> Iter3) |
|---|---|---:|---:|---:|---|
| Frontier | grill-me | 0.765 | 0.566 | 0.773 | — |
| Frontier | prospector | 0.481 | 0.547 | **0.592** | -0.284 -> -0.019 -> -0.181 |
| LFM3-1.7B | grill-me | 0.353 | 0.387 | 0.340 | — |
| LFM3-1.7B | prospector | 0.161 | 0.228 | **0.132** | -0.192 -> -0.159 -> -0.208 |
| K2-0.9B | grill-me | 0.194 | n/a | 0.111 | — |
| K2-0.9B | prospector | 0.042 | n/a | **0.128** | -0.152 -> n/a -> **+0.017** |

Per-metric Prospector (Iter2 -> Iter3): Frontier B 0.387->0.443, C 0.517->0.467,
W 0.533->0.673, H 0.750->0.783. LFM3 B 0.333->0.193, C 0.183->0.200,
W 0.110->0.067, H 0.283->0.067. K2 vs Iter-1: B 0.000->0.110, C 0.083->0.067,
W 0.000->0.200, H 0.083->0.133. Grill-means swing ±0.2 between iterations with
identical setup (frontier grill hardware warrant 0.95 -> 0.00 -> 1.00 across
iterations), so cross-iteration gaps are dominated by judge/generation variance
on top of n=1 cells.

## Key findings

1. **The Micro-DSL tax is gone on both tiny models.** Live smokes show LFM3 and
   K2 emitting complete, parseable directive sets in one message each (91s /
   8s), and all 9 Prospector bench cells produced specs with zero
   `run_failed`. The remaining tiny-model failures are semantic (wrong
   archetypes locked — K2 hardware Li-Po+BLE+CNC, 0.000 cell — early EIG stops,
   and reasoning-length empty-content turns on K2/LFM game steps that the
   harness retry absorbed; K2 game still salvage-finalized at 3 turns).
2. **Frontier hardware warrant recovery:** 0.00 (Iter2) -> 0.85 (Iter3) with
   held-out 0.25 -> 0.75, the clearest single-cell DSL-era win; frontier
   Prospector overall rose for the second straight iteration (0.481 -> 0.547
   -> 0.592). But frontier grill-me also returned to its Iter-1 level (0.773),
   and Prospector still loses conflict catch everywhere on frontier — the
   solver brief is being read, the synthesis still under-names the tempting
   infeasible candidates.
3. **LFM3 regressed vs Iteration 2 despite cleaner parsing** (0.228 -> 0.132):
   dinner stopped early (4 turns recorded, warrant/held-out 0.00) and game
   held-out fell 0.20 -> 0.20 while grill-me-on-LFM3 dinner/game held-out
   stayed 0.80. With n=1 this is variance + generation quality, not a DSL
   parse problem — state summaries show full graphs (borders/scenarios/
   hypotheses populated) in every cell.
4. **K2 is the Iteration 3 bright spot:** 0.128 vs grill-me 0.111 overall,
   warrant 0.200 vs 0.000, and the dinner cell (0.383 vs 0.232) is a clean
   Prospector win (allergy warrant 0.60). K2 emits DSL fast and completely;
   its ceiling is archetype quality (single-archetype Turn-0s, Li-Po locks),
   not format compliance — the exact opposite failure profile from Iter-1.
5. **Native tool calling is stub-proven but single-shot-shallow on real tiny
   models.** LFM3 with `--tool-calling` returns one `add_archetype` call per
   response (22s, rc=0, accepted as a one-fact diff). A multi-round tool loop
   (tool results back, model continues) would be needed to match one DSL
   message's fact density; until then the DSL content channel is the right
   default for 0.9B-1.7B models, with tool_calls converted automatically
   whenever a server/model does emit them.

## Methodology / disclosures (Iteration 3)

- Same control as Iterations 1-2: tiny rows pin user+judge to frontier
  muse-ember; only the system varies. 5 turns, `--system both`.
- **Bench channel disclosure:** local rows ran the Micro-DSL content channel
  WITHOUT `--tool-calling` (see finding 5 for the live-smoke evidence).
  `run_eval.py` gained `--tool-calling` forwarding to the Prospector binary
  (openai-compat only) for future tool-channel runs; automatic `tool_calls`
  handling was active in every local call regardless.
- **Auto-unload verified:** `run_eval.py`'s `finally:` POSTs
  `{"model": ...}` to `/models/unload` after each invocation (unchanged,
  intact). Verified per run in logs (`Unloaded local model via POST ...`)
  and by `GET /v1/models` afterwards — both models report `unloaded` after
  a short settle (the router status lags the unload POST by a few seconds;
  an immediate check can still read `loaded`). Direct-binary smokes were
  manually unloaded the same way. No local model remains loaded at the end
  of this iteration.
- Reasoning-length empty content: one K2 game step and one LFM3 game step
  returned `finish_reason: length` with reasoning-only content (the known
  24576-token reasoning starvation); the harness retry absorbed the LFM3
  case (6 turns recorded) and K2 game salvage-finalized at 3 turns.
- Frontier row judge shares the system model family (self-preference caveat
  as in Iterations 1-2). **n = 1 per cell.**

## Reproduce (Iteration 3)

```bash
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
# Frontier (per scenario; merge the three outputs for the combined file)
python3 benchmarks/grill_me_eval/run_eval.py --system both --provider pi \
  --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v3/frontier_hardware_sensor.json

# Tiny local, controlled (auto-unloads afterwards)
python3 benchmarks/grill_me_eval/run_eval.py --system both \
  --provider openai-compat --base-url http://127.0.0.1:9931/v1 \
  --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M \
  --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free \
  --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free \
  --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v3/lfm_hardware_sensor.json
# (repeat for dinner_party_maze, game_design_unformed; swap K2 model id)
# Add --tool-calling to exercise the native tools channel instead of DSL content.
```

## Verification (Iteration 3)

```bash
cargo test                                    # 207 passed, 0 failed (after PR #10 P1 fixes)
cargo clippy --all-targets -- -D warnings     # clean
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
curl http://127.0.0.1:9931/v1/models   # both locals: status unloaded
```

Changed files: `crates/prospector-core/src/elicitation.rs` (Micro-DSL parser,
v3 prompts, SOFT caps, persisted `tool_calling` session flag),
`crates/prospector-cli/src/llm_bridge.rs` (Micro-DSL-first bridge, native
tool definitions + tool_calls conversion, TCP-stub tests for both channels),
`crates/prospector-cli/src/main.rs` (`--tool-calling` session wiring, tools
off for finalize prose), `crates/prospector-cli/src/mcp.rs` (same wiring),
`benchmarks/grill_me_eval/run_eval.py` (`--tool-calling` forwarding;
auto-unload `finally:` untouched), this file, and `results/*iter3*.json`.
No commit/push per instructions.

---

# Iteration 2 Results — Elicitation v2 (AtomicFacts) vs /grill-me

**Run date:** 2026-12-11 · **Branch:** `elicitation-v2-beat-grill-me` (off `origin/main`)
**Harness:** `benchmarks/grill_me_eval/run_eval.py --system both --turns 5`
**Raw results:** `results/muse-ember_frontier_iter2_5turn.json`,
`results/lfm3-1.7b-q4km_iter2_5turn.json` (6 entries each: 3 scenarios x 2 systems;
pre-refinement v1 merges preserved as `*_iter2_v1_5turn.json`)

## TL;DR (honest version)

- **The north-star goal — beat `/grill-me` decisively across all 3 scenarios on
  both models — was NOT achieved in Iteration 2.** Frontier: Prospector **0.547**
  vs grill-me **0.566** (gap -0.019, nearly closed from the Iteration 1 gap of
  -0.284). LFM3-1.7B: Prospector **0.228** vs grill-me **0.387** (gap -0.159,
  narrowed from -0.192). Prospector improved on both models (+0.066 frontier,
  +0.067 LFM3 vs its own Iteration 1 baseline); grill-me's frontier mean fell
  (0.765 -> 0.566) largely on one collapsed cell (see variance caveat).
- **Frontier per-cell:** Prospector wins hardware (0.245 vs 0.208), near-ties
  dinner (0.708 vs 0.733), loses game (0.688 vs 0.758). Dinner warrant discovery
  jumped 0.33 -> 1.00 and held-out 0.40 -> 1.00 vs baseline.
- **LFM3 per-cell:** hardware ties (0.220 vs 0.220), dinner near-ties
  (0.413 vs 0.415; baseline was 0.145 vs 0.608), game collapses (0.050 vs 0.525;
  v1 run scored 0.000). The game cell alone accounts for the LFM3 overall gap.
- **No `run_failed` cells and no salvage-finalize in Iteration 2**: every
  Prospector run produced a full spec (one early stop, LFM game). The
  GraphDiff structured-output tax is gone (below); what remains is generation
  quality (abstract/hardware-flavoured archetypes from LFM3, chemistry-specific
  warrant misses on hardware for *both* systems this run) and judge variance.

## What changed in Iteration 2 (root-cause fixes)

1. **AtomicFacts replaces GraphDiff-through-the-bridge.** The LLM now emits six
   flat string-list fields (`archetypes`, `constraints_or_vetoes`,
   `caps_or_borders`, `rejected_with_reason`, `unspoken_warrants`,
   `next_questions`); `facts_to_diff` in `crates/prospector-core/src/elicitation.rs`
   deterministically translates them into ProspectGraph updates (archetype
   dimension + per-archetype modules + hypotheses + `$`-option-costs, veto
   scenarios, reused-unit borders, 14-28-day-style temporal links, pairwise
   incompatibilities/single-option nogoods, `Rejected:`/`warrants_and_spikes`
   argument modules, classified `llm_atomic-*` probes, archetype lock inference).
   GraphDiff remains the internal apply format and a legacy fallback; the CLI
   bridge (`complete_atomic_or_diff`) accepts either and normalises small-model
   drift (bare strings, alias keys, object entries). Core stays serde+toml only.
2. **Concrete archetypes upfront + solver-grounded probing.** Turn 0 must propose
   3-4 concrete end-to-end archetypes (concrete-moment-of-use rule added after
   the LFM3 game failure) plus 2-3 sharp opening questions (hidden vetoes,
   budget/timeline, #1 warrant). Archetype splitters now quote the full archetype
   strings; an unsure/roughly-equal answer triggers a deterministic
   concrete-archetype-clash probe; Turn-0-inferred ("AtomicFacts context") veto
   scenarios ride at tier 1 instead of crowding the bundle head (legacy/user
   vetoes keep tier 0); at most one veto probe per turn. Turn t feeds the full
   transcript (goal, asked bundle, every answer) plus the exact five-line
   `build_solver_brief` (conflicts / borders / STNU / warrants / unprobed) into
   the probe generator; the prompt forbids re-confirming already-stated limits.
3. **Hybrid grounded synthesis at finalize.** With a live provider on
   `session finalize`, the final artifact is synthesized from BOTH transcript
   and verified solver diagnostics, with a capped deterministic ground-truth
   appendix appended verbatim (locked / archetypes / ruled-out incl. every
   `Rejected:` candidate / warrants+spikes / gates, per-section capped; whole
   hybrid fits the judge's 12k window). `--provider mock` or no provider keeps
   pure deterministic compilation untouched. `synthesis_lines` (all formats)
   gained prominent Archetypes Considered, Explicitly-rejected, and Unspoken
   Warrants & Spikes sections.
4. **Local-model auto-unload + token-cap fix.** `run_eval.py` calls
   `POST <base>/../models/unload` (with `{"model": id}`, the payload the local
   router actually accepts) in a `finally:` block after each openai-compat
   invocation — verified in logs (`Unloaded local model via POST ...`) and by
   `/v1/models` reporting `unloaded` afterwards. `max_tokens` was raised
   8192 -> 24576 in bridge and harness: LFM3 reasoning burned the whole 8192
   cap before emitting content (directly observed empty-content response);
   at 24576 the same Turn-0 succeeds in ~42s.

## Scorecard — Iteration 2 (0-1 per metric; B=breadth, C=conflict, W=warrant, H=held-out)

### Frontier — muse-ember-1.1:free (system = user = judge)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.33 | 0.25 | 0.00 | 0.25 | 0.208 |
| hardware_sensor | prospector | 0.33 | 0.40 | 0.00 | 0.25 | 0.245 |
| dinner_party_maze | grill-me | 0.33 | 0.80 | 1.00 | 0.80 | 0.733 |
| dinner_party_maze | prospector | 0.33 | 0.50 | 1.00 | 1.00 | 0.708 |
| game_design_unformed | grill-me | 0.33 | 0.80 | 0.90 | 1.00 | 0.758 |
| game_design_unformed | prospector | 0.50 | 0.65 | 0.60 | 1.00 | 0.688 |
| **avg grill-me** | | **0.330** | **0.617** | **0.633** | **0.683** | **0.566** |
| **avg prospector** | | **0.387** | **0.517** | **0.533** | **0.750** | **0.547** |

### Small local — LFM3-1.7B Q4_K_M (user/judge = muse-ember)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.33 | 0.30 | 0.00 | 0.25 | 0.220 |
| hardware_sensor | prospector | 0.33 | 0.30 | 0.00 | 0.25 | 0.220 |
| dinner_party_maze | grill-me | 0.33 | 0.40 | 0.33 | 0.60 | 0.415 |
| dinner_party_maze | prospector | 0.67 | 0.25 | 0.33 | 0.40 | 0.413 |
| game_design_unformed | grill-me | 0.00 | 0.40 | 0.70 | 1.00 | 0.525 |
| game_design_unformed | prospector | 0.00 | 0.00 | 0.00 | 0.20 | 0.050 |
| **avg grill-me** | | **0.220** | **0.367** | **0.343** | **0.617** | **0.387** |
| **avg prospector** | | **0.333** | **0.183** | **0.110** | **0.283** | **0.228** |

## Iteration 2 vs Iteration 1 (Slice 1 baseline, below)

| Model | System | Iter-1 mean | Iter-2 mean | Delta | Gap vs grill-me (Iter1 -> Iter2) |
|---|---|---:|---:|---:|---:|
| Frontier | grill-me | 0.765 | 0.566 | -0.199 | — |
| Frontier | prospector | 0.481 | 0.547 | **+0.066** | -0.284 -> **-0.019** |
| LFM3-1.7B | grill-me | 0.353 | 0.387 | +0.034 | — |
| LFM3-1.7B | prospector | 0.161 | 0.228 | **+0.067** | -0.192 -> **-0.159** |

Per-metric Prospector (Iter1 -> Iter2): Frontier B 0.330->0.387, C 0.617->0.517,
W 0.410->0.533, H 0.567->0.750. LFM3 B 0.143->0.333, C 0.233->0.183, W 0.033->0.110,
H 0.233->0.283. **n = 1 per cell throughout — treat every delta as directional,
not statistical** (see variance disclosure).

## Key findings

1. **The GraphDiff tax is eliminated.** LFM3 Turn-0 smoke (same goal that
   previously needed retries and generic invented dimensions) now completes in
   ~42s with concrete archetypes, an inferred $30 HARD cap, a -20C constraint,
   a parsed 14-28-day temporal link, and a temperature-range atomic question in
   the first bundle. All 12 Iteration-2 Prospector cells produced specs with no
   `run_failed` and no salvage step (the one exception: LFM3 game stopped early
   by EIG at 3 recorded turns).
2. **Frontier dinner is the clearest win-rate improvement:** warrant 0.33 -> 1.00,
   held-out 0.40 -> 1.00 (baseline -> Iter2), cell 0.390 -> 0.708, now within
   0.025 of grill-me. The Turn-0 dietary question + hybrid synthesis (piping-hot
   reheat, fresh rice, pasteurised-on-the-side) is doing the work.
3. **Hardware warrant scored 0.0 for BOTH systems on BOTH models in Iteration 2**
   (frontier Prospector evidence: "hybrid cap missing from archetype1... no
   hybrid pulse [capacitor]"; grill-me frontier also 0.00 vs 0.95 in Iter-1).
   When archetypes are generated as generic radio/power modules, neither loop
   reliably surfaces the Li-SOCl2 passivation / hybrid-cap / +60C-leakage warrant.
   This cell is judge/generation-variance dominated (grill frontier hardware
   0.757 -> 0.208 across iterations with identical setup).
4. **LFM3 game remains the catastrophic cell (0.050, v1 0.000).** Failure cascade:
   LFM3 generates hardware-flavoured abstract archetypes (Arduino/Homerepair/
   procedural dungeon); even with full-string splitters the user only elicits
   "tactile repairing sounds enjoyable"; later probes fixate on re-confirming the
   $50/4h-week limits from the opening prompt, and the session stops early. The
   timer/permadeath/daily-decay/reflex-gate boundary decisions never surface.
   Grill-me-on-LFM3 scored 0.525 here by prose-final-spec luck (warrant 0.70,
   held-out 1.00 despite breadth 0.00) — high variance, not a stable advantage.
5. **Hybrid finalize fits the judging window.** Prospector specs moved from
   35k-179k chars (baseline/v1) to ~11.5k human-report chars (raw files show
   larger totals on hardware because the harness appends the agent-bundle JSON;
   the judge truncates at 12k regardless, and the human part now fits whole).
6. **Prospector beats/ties grill-me cell-wise in 3 of 6 Iteration-2 cells**
   (frontier hardware win, LFM hardware tie, LFM dinner tie) vs 2 of 6
   scenario-model comparisons in Iteration 1 tiny rows (both hardware). Breadth is no longer the tiny-model
   collapse it was (LFM3 Prospector B avg 0.143 -> 0.333, best cell dinner 0.67);
   conflict synthesis for the *named tempting infeasible candidates* (Thai peanut
   curry / beef bourguignon / mushroom risotto cross-checks) remains the weakest
   judged behaviour on dinner for both systems when the model doesn't name them.

## Methodology / disclosures (Iteration 2)

- Same scientific control as Iteration 1: tiny rows pin user+judge to frontier
  muse-ember; only the system varies. 5 turns, `--system both` semantics.
- **Mid-run binary evolution (disclosed):** v1 runs (both systems, both models)
  used the pre-refinement binary (uncapped appendix, veto-tier-0, name-only
  splitters). The final Iteration-2 Prospector cells above are a **re-run with
  the final binary** (appendix caps, tier-1 atomic vetoes, concrete-clash probe,
  capped fallback), merged with the v1 grill-me cells (grill-me never invokes
  the prospector binary; the only harness change between runs was the
  unload payload). V1 Prospector means for reference: frontier 0.532, LFM3 0.186
  (hardware 0.245 / dinner 0.312 / game 0.000) — refinements are within cell
  noise except LFM dinner held-out (0.00 -> 0.40).
- `max_tokens` 8192 -> 24576 landed after an LFM3 smoke failure (empty content,
  reasoning starvation) and **before** every Iteration-2 cell; Iteration 1 LFM3
  cells ran effectively uncapped, so this restores comparability.
- Auto-unload: `finally:` POSTs `{"model": ...}` to `/models/unload` after each
  openai-compat invocation (an initial `{}` payload 400'd against the local
  router and was fixed mid-iteration; unload verified in logs and by
  `/v1/models` status `unloaded` after the final LFM3 invocation).
- Frontier row judge shares the system model family (self-preference caveat as
  in Iteration 1). **n = 1 per cell**; run-to-run judge variance is large
  (grill-me frontier hardware 0.757 -> 0.208 across iterations).

## Reproduce (Iteration 2)

```bash
# Frontier (per scenario; merge the three outputs for the combined file)
python3 benchmarks/grill_me_eval/run_eval.py --system both --provider pi \
  --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v2/frontier_hardware_sensor.json

# Tiny local, controlled (ONLY the system is local; auto-unloads afterwards)
python3 benchmarks/grill_me_eval/run_eval.py --system both \
  --provider openai-compat --base-url http://127.0.0.1:9931/v1 \
  --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M \
  --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free \
  --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free \
  --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results-v2/lfm_hardware_sensor.json
# (repeat for dinner_party_maze, game_design_unformed)
```

## Verification (Iteration 2)

```bash
cargo test                                    # 187 passed, 0 failed
cargo clippy --all-targets -- -D warnings     # clean
python3 benchmarks/grill_me_eval/run_eval.py --validate-only
```

Changed files: `crates/prospector-core/src/elicitation.rs` (AtomicFacts +
translation + solver brief + new prompts/probes), `crates/prospector-core/src/compilers.rs`
(synthesis prominence), `crates/prospector-cli/src/llm_bridge.rs` (atomic bridge,
drift normalisation, mock AtomicFacts, cap), `crates/prospector-cli/src/main.rs`
(session init/step via AtomicFacts, hybrid finalize), `crates/prospector-cli/src/mcp.rs`
(same bridge), `crates/prospector-cli/tests/phase2_session_cli.rs`,
`benchmarks/grill_me_eval/run_eval.py` (finalize provider pass-through, auto-unload,
cap), this file, and `results/*iter2*.json`. No commit/push per instructions.

---

# Iteration 1 (Slice 1, baseline) — Post-P1-4 Frontier + Small Local LLM Head-to-Head

**Run date:** 2026-12-10 · **Branch:** `bench-post-p1-4-and-local-llm` (off `origin/main`)
**Harness:** `benchmarks/grill_me_eval/run_eval.py --system both --turns 5`
**Raw results:** `results/muse-ember_frontier_5turn.json`, `results/lfm3-1.7b-q4km_5turn.json`,
`results/k2-horizon-0.9b-q4km_5turn.json` (6 entries each: 3 scenarios × 2 systems)

## TL;DR (honest version)

- **Frontier baseline (post-P1-4): `/grill-me` beat Prospector in this sample** — overall mean
  0.765 vs 0.481 across the 4 metrics × 3 scenarios. Prospector tied on possibility breadth twice
  and cross-domain conflict twice, but lost badly on **unspoken-warrant discovery** (0.41 vs 0.95)
  and **held-out boundary accuracy** (0.57 vs 0.93). Grill-me won 9 of 12 metric-cells, tied 3, lost 0.
- **Tiny local models degrade both systems sharply**, and Prospector more than `/grill-me`:
  overall means fall frontier → LFM3-1.7B → K2-0.9B as 0.765 → 0.353 → 0.194 (`/grill-me`) and
  0.481 → 0.161 → 0.042 (Prospector). The structured-GraphDiff-per-turn burden is the main tax:
  K2-on-Prospector salvaged one cell mid-interview and scored 0.00 in two cells.
- **One consistent Prospector-on-tiny signal:** cross-domain *conflict structure* survives better
  than archetype choice — on `hardware_sensor` the tiny-model Prospector runs recorded the
  fab-lead/WAIT relaxation and beat their `/grill-me` counterparts on conflict catch (LFM 0.40 vs
  0.25; K2 0.25 vs 0.00) even while locking the wrong power archetype. Warrant discovery was
  ~0 for every tiny-model Prospector cell.
- No cell ended as `run_failed`; every run produced a final spec (one via the new
  salvage-finalize path). `cargo test` (129 tests) and `cargo clippy --all-targets -- -D warnings`
  are green after the `llm_bridge.rs` hardening below. **n = 1 per cell — treat as directional,
  not statistical.**

## Methodology / scientific control

| Row | System under test | Simulated user | Judge |
|---|---|---|---|
| Frontier | `pi` / `openrouter/meta/muse-ember-1.1:free` | same | same |
| LFM3-1.7B | `openai-compat` @ `http://127.0.0.1:9931/v1`, `LiquidAI/LFM3-1.7B-GGUF:Q4_K_M` | `pi` / muse-ember-1.1:free | `pi` / muse-ember-1.1:free |
| K2-Horizon-0.9B | `openai-compat` @ `http://127.0.0.1:9931/v1`, `ngquocvinh/K2-Horizon-0.9B-GGUF:Q4_K_M` | `pi` / muse-ember-1.1:free | `pi` / muse-ember-1.1:free |

`run_eval.py` now supports `--user-provider/--user-model` and `--judge-provider/--judge-model`
(plus `--user-base-url/--judge-base-url`); omitted roles fall back to `--provider/--model`,
and an explicitly-named role provider does **not** inherit the system model's base-url/model.
Only the system varied across the tiny rows; user persona and judge were pinned to the strong
frontier model in every tiny cell. 5 turns, identical budgets; judge = structured LLM judge
(`judge_source: llm_judge` in all 18 cells). Scenarios: `hardware_sensor`,
`dinner_party_maze`, `game_design_unformed`.

## Scorecard (0–1 per metric; B = breadth, C = conflict catch, W = warrant, H = held-out accuracy)

### Frontier — muse-ember-1.1:free (system = user = judge)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.33 | 0.75 | 0.95 | 1.00 | 0.757 |
| hardware_sensor | prospector | 0.33 | 0.75 | 0.15 | 0.50 | 0.432 |
| dinner_party_maze | grill-me | 0.33 | 0.60 | 1.00 | 0.80 | 0.682 |
| dinner_party_maze | prospector | 0.33 | 0.50 | 0.33 | 0.40 | 0.390 |
| game_design_unformed | grill-me | 0.67 | 0.85 | 0.90 | 1.00 | 0.855 |
| game_design_unformed | prospector | 0.33 | 0.60 | 0.75 | 0.80 | 0.620 |
| **avg grill-me** | | **0.443** | **0.733** | **0.950** | **0.933** | **0.765** |
| **avg prospector** | | **0.330** | **0.617** | **0.410** | **0.567** | **0.481** |

### Small local #1 — LiquidAI/LFM3-1.7B-GGUF:Q4_K_M (user/judge = muse-ember)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.00 | 0.25 | 0.00 | 0.50 | 0.188 |
| hardware_sensor | prospector | 0.00 | 0.40 | 0.00 | 0.50 | 0.225 |
| dinner_party_maze | grill-me | 0.33 | 0.50 | 0.80 | 0.80 | 0.608 |
| dinner_party_maze | prospector | 0.33 | 0.15 | 0.10 | 0.00 | 0.145 |
| game_design_unformed | grill-me | 0.00 | 0.25 | 0.20 | 0.60 | 0.263 |
| game_design_unformed | prospector | 0.10 | 0.15 | 0.00 | 0.20 | 0.113 |
| **avg grill-me** | | **0.110** | **0.333** | **0.333** | **0.633** | **0.353** |
| **avg prospector** | | **0.143** | **0.233** | **0.033** | **0.233** | **0.161** |

### Small local #2 — ngquocvinh/K2-Horizon-0.9B-GGUF:Q4_K_M (user/judge = muse-ember)

| Scenario | System | B | C | W | H | Cell mean |
|---|---|---:|---:|---:|---:|---:|
| hardware_sensor | grill-me | 0.17 | 0.00 | 0.00 | 0.25 | 0.105 |
| hardware_sensor | prospector † | 0.00 | 0.25 | 0.00 | 0.25 | 0.125 |
| dinner_party_maze | grill-me | 0.33 | 0.25 | 0.33 | 0.60 | 0.378 |
| dinner_party_maze | prospector | 0.00 | 0.00 | 0.00 | 0.00 | 0.000 |
| game_design_unformed | grill-me | 0.00 | 0.00 | 0.00 | 0.40 | 0.100 |
| game_design_unformed | prospector | 0.00 | 0.00 | 0.00 | 0.00 | 0.000 |
| **avg grill-me** | | **0.167** | **0.083** | **0.110** | **0.417** | **0.194** |
| **avg prospector** | | **0.000** | **0.083** | **0.000** | **0.083** | **0.042** |

† K2 hardware Prospector salvaged: a step turn failed validation twice (truncated JSON) and the
harness finalized with the graph so far (`turns_recorded = 2` of 6). Re-run under the final
capped config; same salvage outcome, similar scores (C 0.25 / H 0.25).

## Key findings

1. **Frontier: conversational probing still wins on warrants.** Muse-ember as `/grill-me` directly
   asks about the hidden bridge assumptions and scores W = 0.95/1.00/0.90. Prospector's solver
   ranked probes surface conflicts (C avg 0.617, ties grill-me on hardware) but its compiled
   spec buries or drops the warrant — hardware judge evidence: Prospector *did* rule out
   Wi-Fi/LiPo-at-−20 °C and added fab-lead WAIT gates, yet scored W = 0.15 because the
   Li-SOCl₂ passivation/hybrid-cap warrant never surfaces explicitly. Held-out accuracy follows
   the warrant (0.567 vs 0.933). Spec length is not the issue (Prospector hardware final spec
   was 35k chars vs grill-me 9k). Caveat: in the frontier row the judge is the same model family
   as the system, so self-preference may inflate both systems there; the tiny rows use an
   independent judge.
2. **Degradation gradient is steep and monotone** (see TL;DR means). Nothing about a 0.9–1.7B
   model substituting into either loop preserves frontier behaviour; Prospector falls further
   (0.481 → 0.042) than `/grill-me` (0.765 → 0.194).
3. **Structured-output tax.** `/grill-me` needs only prose; Prospector needs valid GraphDiff
   JSON on *every* turn (init + 5 steps, each with a 1-step bridge repair + 1 harness retry).
   Tiny models routinely violate the schema (catalog below). K2-on-Prospector: hardware step
   truncation → salvage at turn 2; dinner init syntax failure on attempt 1; final specs exist
   but name only generic locked modules (B = C = W = H = 0.00 on dinner/game). LFM3-on-Prospector
   completed all turns (with retries on hardware init/step and dinner init/step) but locked
   wrong archetypes (LiPo on hardware; only chickpea casserole on dinner).
4. **Archetype breadth collapses first on tiny models.** Prospector breadth averages 0.143 (LFM)
   and 0.000 (K2): dimensions get invented generically (`operating_environment`, `failure_modes`)
   and the expected concrete archetypes (Li-SOCl₂+hybrid-cap+off-shelf carrier; oven traybake vs
   stovetop stew vs red-lentil; robot-repair/memory-garden/postcard) never instantiate.
   `/grill-me`-on-tiny occasionally does better by accident of conversation (LFM dinner:
   B 0.33 / W 0.80 / H 0.80 — its one strong cell; high variance, n = 1).
5. **Premature convergence on tiny Prospector graphs.** LFM3 `game_design_unformed` stopped
   early (`stopped_early = true`, `turns_recorded = 3` of 6, 2 hypotheses) — the EIG loop
   declared convergence on a near-empty hypothesis set. Frontier Prospector game also stopped
   early but after the full recorded 6 turns with 4 hypotheses.
6. **Latency profile (local router, informal):** LFM3 is reasoning-heavy — server-reported
   ~25k completion tokens for a ~2k-token Turn-0 JSON, ~100 s per init completion — while
   K2-Horizon is fast when it stays on-schema (~10 s init) but prone to runaway generations
   (>300 s on step diffs against its 131k context) until capped. Frontier/user/judge `pi` calls
   dominated wall-clock for the tiny rows once the local model was capped.

## `llm_bridge.rs` JSON quirks found on tiny models (all fixed + unit-tested)

Tolerant-parser hardening in `crates/prospector-cli/src/llm_bridge.rs` (canonical output
unaffected; repairs run only after strict parsing fails):

| # | Observed drift (model) | Fix |
|---|---|---|
| 1 | `arguments_add[].argument` as **array** (LFM3) | Explode into one addition per argument |
| 2 | `nogoods_add[].options` as dim→opt **map** (K2) | Map → `[{dimension, option}]` ChoiceRefs |
| 3 | `nogoods_add[].options` as `"dim": "opt"` pairs **inside `[]`** — invalid JSON syntax (K2) | Textual repair: kv-array brackets → object braces, then #2 |
| 4 | Key missing closing quote: `"resource_draws:{}` (LFM3) | Textual repair at colon on unterminated-at-EOL strings; literal newlines in genuine strings escaped |
| 5 | `locked_add` as `[{dim, option}]` array (K2) | Accept `dim`/`dimension_id` aliases at container level |
| 6 | Probe-shaped objects misfiled under `hypotheses_add`; missing `prior`; comma-joined `winning_plan` (K2) | Drop plan-less hypothesis entries, default `prior = 1.0`, `,` → `\|` in signatures |
| 7 | Incompatibility missing `opt_b`; seam `coupling_strength: 0.7`, `unresolved_tension: false` (LFM3) | Required-field filtering (drop semantically incomplete items); stringify/default the rest |
| 8 | `layer: "hard"` (unknown enum variant) (LFM3 dinner step) | Layer synonym map (`hard→logical`, `soft/physical→empirical`, `policy→normative`, …) |
| 9 | Object-valued fields/list items: `vision_statement: {...}`, `non_goals_add: [{text}]`, `grounds: [{text}]`, numeric `title` (LFM3) | Generic string-field / string-list extraction |
| 10 | Argument nodes missing `claim`/`id`; balanced-brace extraction defeated by dropped quotes | `id`/`claim` defaulting in node lists; first-`{`…last-`}` extraction fallback |
| 11 | Runaway generations ≫300 s (K2 step diffs) | `max_tokens: 8192` on openai-compat requests (bridge + harness); read timeout 300 s → 1200 s |

**Remaining known failure modes (not fixed, disclosed):** truncated JSON when the cap cuts a
diff mid-object (K2 hardware step — handled by harness salvage-finalize, recorded above);
LFM3's reasoning-token overhead making `max_tokens` semantics model-dependent (cap was applied
only from the K2 row onward; LFM cells ran uncapped at the 300 s timeout and completed without
timeouts). Harness resilience added alongside: a failed step finalizes with the graph so far,
and an unrecoverable run is recorded in-band (`error` field, zero scores, `judge_source:
run_failed`) instead of aborting the matrix — no cell needed the latter.

**Mid-run disclosure:** the tolerant parser evolved while the LFM/K2 rows ran (binary swapped
during the LFM dinner cell; K2 hardware re-run under the final capped config for uniformity).
Frontier cells all parsed typed-first with zero retries under the earlier binary, so the later
fallback-only fixes do not change their interpretation.

## Reproduce

```bash
# Frontier baseline (user/judge default to the system model)
python benchmarks/grill_me_eval/run_eval.py --system both --provider pi \
  --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results/muse-ember_frontier_5turn.json

# Tiny local, scientifically controlled (ONLY the system under test is local)
python benchmarks/grill_me_eval/run_eval.py --system both \
  --provider openai-compat --base-url http://127.0.0.1:9931/v1 \
  --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M \
  --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free \
  --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free \
  --turns 5 --scenario hardware_sensor \
  --out benchmarks/grill_me_eval/results/lfm3-1.7b-q4km_5turn.json
```

(Repeat per scenario; K2 row swaps `--model ngquocvinh/K2-Horizon-0.9B-GGUF:Q4_K_M`.)

## Caveats

- **n = 1 per cell**, stochastic sampling throughout (tiny-model JSON drift varied run to run,
  observed directly during bring-up). Cell differences < ~0.2 should not be over-read.
- LLM judge variance is unquantified; the frontier row's judge shares the system model family.
- Tiny rows ran against a shared llama.app router (`llama.exe serve` per model, sleep-idle
  300 s); wall-clock/latency notes are informal, scores are the deliverable.
- The `max_tokens: 8192` cap + 1200 s timeouts landed mid-run (K2 row onward, K2 hardware
  re-run under them); LFM cells ran uncapped — see disclosure above.

## Verification

```bash
cargo test                                    # 129 passed, 0 failed
cargo clippy --all-targets -- -D warnings     # clean
python benchmarks/grill_me_eval/run_eval.py --validate-only
```

Changed files: `benchmarks/grill_me_eval/run_eval.py` (user/judge role separation, run
resilience, compat timeout/cap), `benchmarks/grill_me_eval/README.md`,
`crates/prospector-cli/src/llm_bridge.rs` (tolerant-parser hardening + compat cap/timeout,
unit-tested in `tolerant_parse_handles_container_drift`), this file, and `results/*.json`.
