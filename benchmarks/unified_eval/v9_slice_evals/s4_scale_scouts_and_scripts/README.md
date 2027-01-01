# `s4_scale_scouts_and_scripts`: do scouts or isolated scripts beat no-subagent Prospector?

**Verdict: no, on both tracks.** Every subagent that was asked for did spawn, and both arms passed every
programmatic check. Parallel scouts took about twice as long, cost 3.3 times as much and lost 3 of 4 blind
trials. Isolated script subagents tied on quality, took 4.8 times as long and cost 2.1 times as much.

This supports leaving host subagents off by default in `SKILL.md`. Two trials per case is a small sample: the
time and cost gaps are large and point the same way in all 8 trials, but the quality gaps are small.

## Results (`results_scale_scouts_and_scripts.json`)

Model `claude-opus-5-6`, effort `low`, two trials per case. Values are `solo` / `subagents`.

| Case | Oracle checks | Blind rubric /5 | Trials won (solo / sub / split) | Spawns per trial | Wall seconds | Main-only seconds | Cost |
|---|---|---|---|---|---|---|---|
| `large_corpus_dated_errata_synthesis` | 12/12, 12/12 | 4.78 / 4.41 | 1 / 0 / 1 | 0,0 / 4,4 | 43 / 79 | 42 / 41 | $0.41 / $0.96 |
| `large_corpus_multi_hypothesis_audit` | 12/12, 12/12 | 4.55 / 4.25 | 2 / 0 / 0 | 0,0 / 4,4 | 58 / 118 | 57 / 57 | $0.45 / $1.86 |
| **Track A, scouts** | **24/24, 24/24** | **4.66 / 4.33** | **3 / 0 / 1** | | **50 / 99** | **50 / 49** | **$0.43 / $1.41** |
| `correlated_tail_monte_carlo` | 16/16, 16/16 | 4.68 / 4.83 | 0 / 1 / 1 | 0,0 / 1,1 | 232 / 1,050 | 231 / 82 | $0.42 / $1.00 |
| `nonlinear_battery_thermal_tradeoff` | 16/16, 16/16 | 4.95 / 4.78 | 1 / 0 / 1 | 0,0 / 1,1 | 109 / 592 | 109 / 56 | $0.40 / $0.75 |
| **Track B, scripts** | **32/32, 32/32** | **4.81 / 4.80** | **1 / 1 / 2** | | **171 / 821** | **170 / 69** | **$0.41 / $0.87** |

"Main-only" is wall time minus the time any subagent was running. The user waits for the wall time. A trial is
won only if the judge prefers the same arm in both orders. No turn failed or timed out.

## What happened

**Scouts.** 120 files did not make the corpus hard to search. In every trial, `solo` found every fact the
checks cover with one `prospect_scout` call, one `Glob`, two `Grep` calls and five to seven reads. That held even in the audit
case, where all files had opaque names such as `DOC-48213.txt`. Each scout team did the same search four times
over. Peak main-thread context fell only 15 % (50.6k to 43.2k tokens). The judges most often marked scout answers
down for weaker source citations: dates and file names were lost between scout and final answer.

**Scripts.** Both arms wrote correct simulators, avoided the traps and stored the seed and the script's real SHA-256
in Prospector. The subagents wrote longer scripts with more cross-checks, and the added precision
did not change any decision. Isolation did not reduce peak main-thread context either (43.5k against 46.1k tokens),
because the scripts were short. The slowest trial took 1,788 s, 12 s inside the 1,800 s limit. Without that trial's
pair, the remaining three average 117 s against 499 s, so it does not create the result.

## Setup

- **Track A:** each folder holds 112 papers sampled from `research/texts/` plus eight project documents, spread over
  `hardware/`, `ops/`, `compliance/` and `benchmarks/`. Both arms of a trial get the same folder. Two turns.
  In the architecture case, ignoring any one of the three buried facts changes the winner.
- **Track B:** a written model and `params.json`. One turn. Keys come from `simulators.py`, which the contestants never see.
- **Arms:** `solo` has no `Agent` tool. `subagents` has it plus a short protocol, stored in the results file. Both use the
  pinned `1dfdef3` binary, the same skill text and the same prompts.
- **Judging:** the same model grades each pair blind in both orders, with product and helper wording redacted.

## Smoke run (`results_smoke_*.json`)

One trial of two cases was run first, to test the harness. It is kept but not counted above. `solo` won both
(4.95 against 4.63, and 5.00 against 4.50). Three things changed before the main run, equally for both arms:

- The Track B prompt now names the Python interpreter, which was not on the child shell's `PATH`, and asks for script
  runs under about a minute. One smoke script had run for nine minutes.
- The turn limit went from 900 s to 1,800 s.
- The parser now stores each scout's report. The smoke file holds only launch messages in that field.

The main run was made once and nothing in it was rerun. After it, only the filter that removes the local account name was
changed, and it was reapplied to all results files.

## Limits

- The checks are at ceiling, so only the rubric separates the arms on quality. They match keywords and numbers, not reasoning.
- The protocol made subagents mandatory. This tests whether they help when used, not whether the model picks good moments.
- The result covers about 8 MB of text with eight relevant files. It says nothing about corpora where the relevant material
  itself exceeds the context window, or about simulations that need long debugging.
- All 16 dialogues started together on a 24-core machine that was running other jobs. Absolute times include contention.
  In Track B, much of the gap is the subagents choosing to run more simulation.
- Contestant and judge are the same model, and the harness author wrote the cases and keys.
- **Safety:** `Bash` was not sandboxed. One subagent issued a `taskkill` for all `python.exe` processes with a filter that
  matched nothing, then killed two processes it had identified as its own. No other process was affected. Use a container
  before running Track B on a shared machine.

## Rerun

```sh
python cases.py   # recheck the answer keys
python run_eval.py --binary <prospector> --cache <empty dir> --trials 2 --workers 16
```
