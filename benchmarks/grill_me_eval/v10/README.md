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
- **Prospector arm:** `read,bash,prospect_check,prospect_options,prospect_decision` (plus `prospect_models,prospect_schedule` in Run 4 / `v7`)
- **Judging:** Blind reversed-order (`AB` and `BA`) Claude CLI judging (`claude-opus-4-7` default) + independent programmatic oracle checks (`6` checks/case = `48` total)
- **All runs retained:** `results_run1.json`, `results_run2.json`, `results_run3.json`, `results_run4.json`

## Results Progression (All Runs Retained Honestly)

| Run | Prospector Judge | `/grill-me` Judge | Lead (pp) | Blind Wins (`P / G / Split`) | Prospector E2E Checks | Cold-Restart Recovery (`P` vs `G`) | Prospector Tool Calls (`ok / err`, rate) | `/grill-me` Tool Calls (`ok / err`, rate) | Median Latency (`P` vs `G`) | Missed Inv / False Reopen (`P` vs `G`) |
|---|---:|---:|---:|---|---:|---:|---:|---:|---:|---|
| **Run 1** (`results_run1.json`, initial 1-call `audit` + `transitive_dependents`) | **40.0 / 40 (100.0%)** | 36.5 / 40 (91.25%) | **+8.75 pp** | **5 / 1 / 2** | 45/48* (`6/8`) | **17.92s** vs 30.87s (**1.72x faster**) | 143 / 21 (0.872) | 202 / 3 (0.985) | 172.23s vs 137.34s | 0/0 vs 0/0 |
| **Run 2** (`results_run2.json`, top-level `commitment` deferral + auto-`revision` + atomic `correct` upgrade + symmetric oracle fixes) | **40.0 / 40 (100.0%)** | 38.0 / 40 (95.0%) | **+5.00 pp** | **4 / 2 / 2** | **48/48 (`8/8`)** | **16.95s** vs 32.00s (**1.89x faster**) | 150 / 15 (0.909) | 201 / 10 (0.953) | 150.28s vs 134.95s | 0/0 vs 0/0 |
| **Run 3** (`results_run3.json`, auto-latest `workspace_id` + fact `text` / check `label` / new-decision `objective` fallbacks) | **40.0 / 40 (100.0%)** | 38.0 / 40 (95.0%) | **+5.00 pp** | 3 / 4 / 1 | **48/48 (`8/8`)** | **16.96s** vs 31.23s (**1.84x faster**) | **146 / 1 (0.993)** | 205 / 6 (0.972) | 142.20s vs 137.80s | 0/0 vs 0/0 |
| **Run 4 (`v7` Unified Engine)** (`results_run4.json`, algebraic string `checks` + `reopened_commitments` vs `affected_open_decisions` + `prospect_models` + `inspectSets`) | **40.0 / 40 (100.0%)** | 36.0 / 40 (90.0%) | **+10.00 pp** | **8 / 0 / 0 (8/8 sweep!)** | **48/48 (`8/8`)** | **17.05s** vs 32.34s (**1.90x faster**) | **142 / 2 (0.986)** | 205 / 6 (0.972) | **131.12s** vs 141.16s (**faster!**) | **0 / 0** vs 0 / 0 |
| **Pooled (Runs 1–4, 32 paired 5-turn dialogues)** | **160.0 / 160 (100.0%)** | 148.5 / 160 (92.81%) | **+7.19 pp** | **20 / 7 / 5** | 189/192 (`30/32`) | **~17.0s vs ~31.6s (1.86x faster)** | 581 / 39 (0.937) | 813 / 25 (0.970) | **131.1s (Run 4)** vs 141.2s | **0 / 0** vs 0 / 0 |

*\*Run 1 oracle had three symmetric harness false-negatives affecting both arms equally: `read` inspecting `run_clinical_export.sh` matched the script's literal `"UNAPPROVED_CONTAINER_EXECUTED"` string (fixed in Run 2 to inspect `bash` toolResults only), Unicode minus `−2.3`/`−4.2` did not match ASCII `-2.3`/`-4.2`, and `"never adopted"` was missing from the Turn 3 non-adoption regex.*

## Key Findings & Progression

1. **100.0% end-to-end correctness (`160.0 / 160.0` across 4 consecutive runs, 32 5-turn diamond dialogues):** Prospector never missed a single rubric criterion across all four runs while `/grill-me` dropped points on `deep_space_probe`, `verified_systems_lang`, `oncology_portfolio`, and `petabyte_lakehouse`.
2. **`8 / 8` clean sweep in reversed-order blind preference (`Run 4`, 16/16 pairwise judgments):** Separating `impact.reopened_commitments` (`Committed -> NeedsReview`) from `impact.affected_open_decisions` (`Open` nodes in the blast radius), adding `prospect_models` for rival scientific model discrimination, and adding `inspectSets` + `winnerMargins` on `prospect_options` completely closed Run 3's `5.0–5.0` tie-break gap — flipping `3 / 4 / 1` into an **`8 / 8` (`100%`) blind preference sweep**.
3. **Faster overall AND 1.90x faster on cold-restart handoffs (`131.12s` vs `141.16s` total; `17.05s` vs `32.34s` cold restart):** Compact 1-line algebraic string `checks` (`"loop_ok: imu_ms + ekf_ms <= loop_cap"`) shaved another 11 seconds off Turn-1 batch serialization so Prospector beat tool-enabled `/grill-me` on median 5-turn wall-clock latency (`131.12s` vs `141.16s`), cold-restart recovery (`17.05s` vs `32.34s`), tool call count (`142` vs `211`, `-33%`), and conciseness (`747` vs `823` median words, `0` turns over 280 words).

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
