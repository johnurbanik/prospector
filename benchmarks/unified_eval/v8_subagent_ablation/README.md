# `v8_subagent_ablation`: does the gated subagent protocol help?

**Result: the gate works, but no quality gain was detected.** The protocol spawned nothing on the
simple control and ran a critic on both explicit `Challenge` trials. Those critics added about 34 s
and $0.16 per dialogue, and the answers scored slightly lower than the baseline's.

## Setup

Both arms use the same Prospector binary, MCP server, model (`claude-opus-5-6`, effort `low`) and tools
(`Read,Glob,Grep,Agent`). Only the skill text differs:

- `baseline`: `SKILL.md` at commit `4dcfee6`, 2,347 words
- `subagents`: the same file plus the "Host subagents" section, 2,610 words

There are four cases with two trials each. Opus 5.6 judges every pair in both orders, with product and
subagent wording redacted. A trial counts as a win only if both orders agree. Child sessions skip
user-level settings and `CLAUDE.md`.

## Results (`results_opus_5_6_low.json`)

| Case | Baseline /5 | Subagents /5 | Trial winners | Spawns (subagents arm) | Mean seconds (B / S) | Mean cost (B / S) |
|---|---:|---:|---|---|---|---|
| `trap_multi_file_errata_translation` | 4.56 | 4.94 | subagents, split | 0, 0 | 37 / 47 | $0.25 / $0.34 |
| `challenge_high_stakes_commitment` | 4.73 | 4.53 | split, baseline | 1, 1 | 46 / 79 | $0.24 / $0.41 |
| `ambiguous_creative_multi_stakeholder` | 3.95 | 3.83 | baseline, subagents | 0, 1 | 399 / 389 | $1.41 / $1.21 |
| `simple_gating_control` | 4.26 | 4.59 | subagents, split | 0, 0 | 8 / 8 | $0.10 / $0.11 |
| **Total** | **17.50 / 20** | **17.88 / 20** | 2 baseline, 3 subagents, 3 split | 3 | median 40 / 62 | |

The baseline arm had the `Agent` tool too and never used it.

### How to read the +1.88 pp total

Do not read it as a benefit from subagents. The whole lead comes from the two cases where nothing was
spawned. The two cases that did spawn scored 0.20 and 0.13 points lower. In run 1 below, where no
subagent ran at all, the gap was -1.99 pp, so differences of this size are noise here.

### What the subagents did

- **Challenge critics:** the prompts show the main thread had already moved to corrected options before
  spawning, and the baseline found both hidden flaws alone. There was little left for the critic to rescue. In trial 1 the answer also centred on a 3-zone
  variant of Option A that the files do not support, and the judges marked it down.
- **Errata case:** no scouts ran. Sixteen short files fit in a few direct reads, so the gate was right to
  hold, but this means scouts are **untested**.
- **Creative case:** no divergent lenses ran. One verification subagent was asked to write and run a
  solver although the session had no way to execute code. The final answer said that no code was run.

## Run 1 and the one wording change (`results_run1_optional_critic.json`)

The first version of the section made every trigger optional. It spawned **nothing** in any case, even on
an explicit `Challenge`, and scored 18.16 against 18.56 for the baseline. The section was then changed
once, to make the critic mandatory when its trigger holds, and the whole suite was rerun once. No other
runs were made apart from a one-trial smoke test of the control case. Each results file stores the exact
section text it tested. Run 1's cost totals were corrected after the run, because the CLI reports
cumulative cost across resumed turns.

## Limits

- Two trials per case cannot resolve small effects. The cases are also near the ceiling for this model.
- The judge is the same model as the contestants, and the cases were written by the protocol's author.
- The programmatic checks are keyword and number matches. Three of the five misses in the main run are
  the control's 200-word limit, which both arms exceeded.
- All 16 dialogues ran at once, so absolute times include contention. Both arms shared it equally.
- A fair test of scouts needs a repository too large to read directly, and a fair test of the script
  subagent needs `Bash`.

## Rerun

```sh
python benchmarks/unified_eval/v8_subagent_ablation/cases.py   # recheck the answer keys
python benchmarks/unified_eval/v8_subagent_ablation/run_eval.py --binary <prospector> --trials 2 --workers 16
```
