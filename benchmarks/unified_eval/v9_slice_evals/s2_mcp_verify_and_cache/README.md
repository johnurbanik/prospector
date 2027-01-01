# Slice 2: does `verify` help a live agent, and does `ScoutCache` help on a real corpus?

**`verify`: always used, no better answers.** Opus 5.6 `low` found `prospect_decision` `verify` unprompted and used
it in 16 of 16 turns. Every one of those turns left a correct, replayable solver record. But the baseline agent's
hand-written records had no detected errors either, blind scores were level (4.80 vs 4.85 of 5), tool calls did
not fall, and cost rose 15 %.

**`ScoutCache`: a clear win.** On 168 papers a warm query took 60 ms instead of 3.5 s (about 59x), with identical
replies and correct invalidation. It costs about 190 MB of resident memory while the server runs.

## Part A: live agent ablation

| | Baseline | Integrated |
|---|---|---|
| Binary and `SKILL.md` | `4dcfee6` | `1dfdef3` |

Both arms use `claude-opus-5-6` at effort `low`, `Read,Glob,Grep` plus the Prospector MCP server, and the same prompts.
The prompts ask for a saved record that "has to hold the checked numbers" and never name a tool, a solver or `verify`.
There are four cases, two turns each and two trials per case, run 8 at a time. Answer keys come from brute force or
closed form in `cases.py`. Prospector's solvers agreed with all of them.

| Measure (8 dialogues, 16 turns per arm) | Baseline | Integrated |
|---|---:|---:|
| Turns that used `verify` | 0/16 (not available) | **16/16** |
| Turns ending with a correct solver record | 0/16 (not available) | **16/16** |
| Saved advice names the right choice | 16/16 | 16/16 |
| Expected result numbers found in the record | 36/36 | 36/36 |
| Wrong statements in final records (model audit) | 0 | 0 |
| Results missing from final records (model audit) | 0 | 1 |
| Blind rubric, mean of 5 | 4.85 | 4.80 |
| Blind trial wins (5 split or tied) | 2 | 1 |
| MCP calls per dialogue, mean / median | 10.5 / 8.5 | 10.9 / 9.0 |
| Rejected MCP calls | 9 | 5 |
| Dialogue seconds, median / mean | 118 / 133 | 115 / 125 |
| Cost per dialogue, mean | $0.85 | $0.98 |

| Case | Rubric (B / I) | MCP calls (B / I) | Mean seconds (B / I) | Mean cost (B / I) |
|---|---|---|---|---|
| `bom_verify_and_record` | 4.83 / 4.93 | 8.5 / 5.5 | 115 / 84 | $0.75 / $0.74 |
| `dsm_verify_and_record` | 4.99 / 4.63 | 9 / 9 | 122 / 136 | $0.79 / $1.06 |
| `stnu_verify_and_record` | 4.89 / 4.76 | 8 / 8 | 97 / 107 | $0.61 / $0.73 |
| `dynamics_verify_and_record` | 4.69 / 4.88 | 16.5 / 21 | 196 / 173 | $1.25 / $1.39 |

### What this means

- **`verify` was added to the old workflow, not swapped in.** In 15 of 16 turns the agent ran a standalone solver first
  and then ran `verify` to store the result. That is why calls did not fall.
- **There was no transcription problem to fix.** At this size the model copies numbers reliably. The benefit
  that remains is provenance: a stored request, certificate and hashes that a later reader can rerun. Every stored
  request replayed to the same output hash. This eval did not test whether a later reader benefits.
- **Cost was higher in 7 of 8 pairs**, by up to $0.39. Replies were 59 % larger in total (884k vs 557k characters).
  The run does not separate `verify` from the larger tool schemas and skill text.
- **Only the parts list looked faster.** There, one batch replaced several calls. Two trials cannot confirm it.
- **Gap in the product:** `verify` with schedule `candidates` stores which plans are controllable and how many WAIT gates
  exist, but not the gate hour. The single `links` form stores it. All four schedule turns in this run ended with a record
  that held the right hour.

### Checks on the audit itself

- **Planted errors:** `post_hoc.py` put one wrong number into final baseline records, and the same auditor caught 7 of 7. The
  eighth record had no matching number to corrupt. These slips contradicted other text in the record, so they were easy to spot.
- **One metric was corrected after the run.** "Names the right choice" first required the economy advice to name the loop's
  actions, although that advice is a price. It gave 13/16 for both arms. The fixed version gives 16/16 for both. No judge score or
  agent run changed.

## Part B: `prospect_scout` on `research/texts/`

Five repeats, each with fresh servers and a private copy of the 168 files (12.9 MB). Both arms received the same requests in
alternating order. The files were read beforehand, so "cold" means a cold index, not a cold disk.

| Step | Baseline median ms | Cached median ms | Ratio |
|---|---:|---:|---:|
| Query 1, cold (n=5) | 3,877 | 3,445 | 1.1x |
| Queries 2 to 10, warm (n=45) | 3,541 | **60** | **59x** |
| First query after an edit (n=5) | 3,837 | 3,167 | 1.2x |
| Next query after that (n=5) | 3,405 | 60 | 57x |
| Ten-query session, total | 38,219 | 3,931 | **9.7x** |

- `cache_hit` was false on query 1 and after the edit, and true on every other query.
- The post-edit query found the newly added token in both arms. It was absent before the edit.
- Apart from `cache_hit`, replies were identical in all 65 request pairs.
- Resident memory after ten queries was 200 MB against 8 MB. Peak memory was the same (201 MB), because the baseline builds
  the same index and frees it.
- The cold and post-edit gaps are within noise. The cache does not speed up indexing.

## Limits

- Two trials per case cannot resolve small differences, and both arms scored near the ceiling.
- The arms differ by the whole integrated build, not only `verify`. That includes Slice 3, fuller tool schemas and other skill
  text, so this is not an isolated test of `verify`.
- The judge and auditor are the same model as the contestants. Judging was blind to arm names, but answers sometimes mention stored
  solver results, and the judges noticed. The record audit was not blind.
- The number search is coarse: a small number such as 8 can match by accident.
- No Part A dialogue used `prospect_scout`, so the cache played no part there.
- The machine was busy with other work (CPU at 92 to 100 % in Part B), so absolute times are inflated. The fastest runs give a similar
  ratio (2,126 ms vs 34 ms).
- A one-trial smoke test of the schedule case came first. It exposed a crash in the audit code and is not included in the results.

## Files and rerun

- `results_verify_ablation.json`: every prompt, reply, tool call, saved record, score and audit from Part A
- `results_scout_cache.json`: every timed request from Part B

```sh
cd benchmarks/unified_eval/v9_slice_evals/s2_mcp_verify_and_cache
python cases.py   # recheck the answer keys
python run_verify_ablation.py --baseline <old prospector> --integrated <new prospector>
python post_hoc.py
python run_scout_cache.py --baseline <old prospector> --integrated <new prospector>
```
