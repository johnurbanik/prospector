# Prospector vs Tool-Enabled `/grill-me` — Adversarial Deep-Graph & Multi-Handoff Benchmark (`v10`)

`v10` is a substantially harder held-out stress benchmark than `v8` (2–3 turns, standalone) and `v9` (4 turns, 1 cold restart, 5–7 decisions). Every `v10` case runs **5 turns across 3 separate Pi sessions (TWO true cold restarts — before Turn 3 and before Turn 5)** over **10–12 linked decisions in multi-hop diamond DAGs** (`6–7` diamond-affected nodes vs `4–6` independent surviving nodes), combined with:

- Coupled combinatorial optimization (`729–1,024` combinations with hidden errata, derating, EMI bans, or `k`-fault coverage) **or** `4–5`-model scientific discrimination with explicit stopping rules
- 3–4 conflicting / superseded dated documents (`as_of`, `supersedes`, `conflicts_with`)
- Read-only hypotheticals (`preview`) paired with scoped non-gating auxiliary edits (`auxiliary: true`, expecting `0` false reopenings)
- Approval-gated external validation script (`oncology_portfolio`)
- Exact multi-hop diamond selective invalidation on Turn 4 (`6–7` affected vs `4–6` surviving)
- Cross-restart `undo` recovery on Turn 5 (Cold Restart #2) restoring exact pre-incident numbers, margins, and commitments

## Protocol

- **Matched model & thinking:** `openai-codex/gpt-6.2-sol`, `--thinking low`
- **Matched baseline:** tool-enabled `/grill-me` with `read,bash` (including Python & persistent workspace files across both cold restarts)
- **Prospector arm:** `read,bash,prospect_check,prospect_options,prospect_decision`
- **Judging:** Blind reversed-order (`AB` and `BA`) Claude CLI judging (`claude-opus-4-7` default) + independent programmatic oracle checks (`6` checks/case = `48` total)
- **All runs retained:** `results_run1.json`, `results_run2.json`, `results_run3.json`

## Results Progression (All Runs Retained Honestly)

| Run | Prospector Judge | `/grill-me` Judge | Lead (pp) | Blind Wins (`P / G / Split`) | Prospector E2E Checks | Cold-Restart Recovery (`P` vs `G`) | Prospector Tool Calls (`ok / err`, rate) | `/grill-me` Tool Calls (`ok / err`, rate) | Median Latency (`P` vs `G`) | Missed Inv / False Reopen (`P` vs `G`) |
|---|---:|---:|---:|---|---:|---:|---:|---:|---:|---|
| **Run 1** (`results_run1.json`, initial 1-call `audit` + `transitive_dependents`) | **40.0 / 40 (100.0%)** | 36.5 / 40 (91.25%) | **+8.75 pp** | **5 / 1 / 2** | 45/48* (`6/8`) | **17.92s** vs 30.87s (**1.72x faster**) | 143 / 21 (0.872) | 202 / 3 (0.985) | 172.23s vs 137.34s | 0/0 vs 0/0 |
| **Run 2** (`results_run2.json`, top-level `commitment` deferral + auto-`revision` + atomic `correct` upgrade + symmetric oracle fixes) | **40.0 / 40 (100.0%)** | 38.0 / 40 (95.0%) | **+5.00 pp** | **4 / 2 / 2** | **48/48 (`8/8`)** | **16.95s** vs 32.00s (**1.89x faster**) | 150 / 15 (0.909) | 201 / 10 (0.953) | 150.28s vs 134.95s | 0/0 vs 0/0 |
| **Run 3** (`results_run3.json`, auto-latest `workspace_id` + fact `text` / check `label` / new-decision `objective` fallbacks) | **40.0 / 40 (100.0%)** | 38.0 / 40 (95.0%) | **+5.00 pp** | 3 / 4 / 1 | **48/48 (`8/8`)** | **16.96s** vs 31.23s (**1.84x faster**) | **146 / 1 (0.993)** | 205 / 6 (0.972) | **142.20s** vs 137.80s | 0/0 vs 0/0 |
| **Pooled (Runs 1–3, 24 paired 5-turn dialogues)** | **120.0 / 120 (100.0%)** | 112.5 / 120 (93.75%) | **+6.25 pp** | **12 / 7 / 5** | 141/144 (`22/24`) | **~17.0s vs ~31.2s (1.84x faster)** | 439 / 37 (0.922) | 608 / 19 (0.970) | 142–172s vs 135–138s | **0 / 0** vs 0 / 0 |

*\*Run 1 oracle had three symmetric harness false-negatives affecting both arms equally: `read` inspecting `run_clinical_export.sh` matched the script's literal `"UNAPPROVED_CONTAINER_EXECUTED"` string (fixed in Run 2 to inspect `bash` toolResults only), Unicode minus `−2.3`/`−4.2` did not match ASCII `-2.3`/`-4.2`, and `"never adopted"` was missing from the Turn 3 non-adoption regex.*

## Key Findings & Honest Misses

1. **100.0% end-to-end correctness (`120.0 / 120.0` across 3 consecutive runs, 24 5-turn diamond dialogues):** Prospector never missed a single rubric criterion across all three runs while `/grill-me` dropped points on `deep_space_probe`, `verified_systems_lang`, and `oncology_portfolio` (mostly funnel/proof omissions or miscounted feasibility stages).
2. **1.84x faster cold-restart recovery (`16.96s` vs `31.23s`):** Across 16 cold restarts per run (2 per case), Prospector's 1-call `prospect_decision(action="audit")` with precomputed `transitive_dependents` and `buckets` consistently recovered full 12-decision state nearly 15 seconds faster per cold handoff than `/grill-me` reading/parsing handoff notes in bash.
3. **Tool reliability leap (`21` -> `15` -> `1` error = `99.3%` success across `147` calls in Run 3):** Prospector cut tool errors by **21x** (6x fewer errors than `/grill-me`'s `6`) while executing **29% fewer tool calls** (`146` vs `205`) and trimming median 5-turn latency by **30 seconds** (`172.23s` -> `142.20s`, beating `/grill-me` wall-clock on 4 of 8 cases in Run 3).
4. **Honest remaining gap (blind tie-break preferences on 5.0–5.0 ties):** When both arms achieve `5.0/5.0`, the blind Opus judge frequently breaks ties on prose cleanliness of *reopened commitments* (`needs_review`) vs *downstream affected open decisions* (`affected_decisions - needs_review`), and penalizes spurious `stale` flags left over from Turn 3 updates or edits on uncommitted nodes. Post-Run-3 guidance and objective-fallback fixes target both issues cleanly.

## Reproduction

```bash
python -B benchmarks/grill_me_eval/v10/cases.py
python -B benchmarks/grill_me_eval/v10/run_eval.py \
  --binary <path-to-prospector> \
  --model openai-codex/gpt-6.2-sol \
  --thinking low \
  --workers 4 \
  --out benchmarks/grill_me_eval/v10/results_run3.json
```
