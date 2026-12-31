# Where Prospector gains ground

On the eight coupled design challenges, Prospector met the earlier target of a 20 percentage point technical lead, six consistent preference wins and no new wrong main decisions. The independent set of eight different problems was close. This establishes a useful workload for Prospector under the tested conditions. It does not establish general superiority.

| Workload | Prospector | Grilling | Consistent preferences P / G | Median seconds P / G | Median words P / G |
|---|---:|---:|---:|---:|---:|
| [Coupled designs](frontier.json) | 40/40 | 10.5/40 | 8 / 0 | 49 / 95 | 325 / 382 |
| [Other technical reasoning](diverse.json) | 40/40 | 38/40 | 6 / 2 | 44 / 33 | 287 / 310 |

## Cases worth trying first

Use [the briefs without solutions](questions.md). Each task has an opening, a record and a correction. Give the record as brief.txt and withhold the correction until after the first answer. The JSON files contain the keys and transcripts.

| Coupled decision | Grilling points /5 | What went wrong |
|---|---:|---|
| Optical clock | 0 | The opening design IDs were right, but drift was understated by 100. The revised headline and table named different designs. |
| Antenna array | 2.5 | The proposed concessions were feasible without being minimal. |
| Distributed sort | 1 | The fallback had delay 1974. Another feasible option reached 1967. |
| Beamline | 2 | The revised signal recommendation missed the optimum. |
| Polar lab | 0 | The opening mass was 2006 versus 1908 achievable. After the update only nine configurations were feasible. |
| Motion capture | 0 | The opening pick was actually the runner-up. The updated winning score was right but the fallback was suboptimal. |
| Compute campaign | 1 | Just 18 initial designs fit. The best reported error of 2064 was the runner-up to 2047. |
| Production line | 4 | The closest comparison in this set. |

The defining feature is a search where the objective tends to improve as resource use rises. Each design uses one of four options at each of eight stages, with a shared base, three hard caps and six incompatibilities. After one winning part disappears, all three caps change. Each turn requires the optimum, runner-up and three separate minimum useful increases with the best attainable objective at each. The generator rejects ambiguous top ranks before any dialogue. It never filters by either workflow's performance.

Independent enumeration checked all 65,536 initial and 49,152 revised configurations per case. The 16 actual Prospector tool results matched the winner, fallback and all three cap changes, including the optimized value at each threshold. The five rubric criteria bundle IDs, totals and thresholds. One arithmetic slip can therefore cost multiple points. A secondary check ignoring every number except the current winning option IDs found 16/16 unambiguous correct leads for Prospector versus 8/16 for grilling. Seven grilling leads differed and one was contradictory. This secondary measure uses manually transcribed grilling leads and first full Prospector IDs, separately from the blinded grades. Some grilling responses explicitly labeled candidates provisional.

## Where the margin disappeared

The second set covers periodic queues with timing drift, spectroscopy with a shared offset, correlated depot outages, a two-machine schedule with downtime, model certification from pooled counts, sampling without replacement, minimax forecasts and optical panel selection with missing readings. Grilling lost one point on the depot proof and one on explaining the forecasting calculation. It won the conversation reviews for periodic traffic and the optical panel. Four Prospector tool calls returned errors on the depot and panel tasks before subsequent successful calls. The two smaller problems illustrate why verifying a final answer matters more than counting calls.

## Procedure and limits

We targeted failure modes from [prior experiments](../v6/README.md) and retained every scheduled pair. The first set is eight instances of one difficulty pattern. Its results should not be generalized to unrelated work. The second set has different mechanisms, with small synthetic examples. These are now public regression cases.

The same Windows Pi host ran openai-codex/gpt-6.2-sol at low effort in fresh sessions, two scripted turns each. The Prospector checkout was 332e933, with the 839fe1f tool changes. We used the release binary for the local Rust checks and the checkout's current Pi extension and skill. The baseline used the v3-pinned grilling skill at 558baad. Both had read access to their own brief. Only Prospector had its decision tools. Neither had a shell, general calculator, subagents or external research. This limits grilling's usual fact-finding options. The experiment does not test grilling with Python or compare human effort.

The host requested under 200 words per turn and allowed 300 seconds per response. Four grilling replies exceeded 200 words in the first set. No replies were discarded. Median times cover both turns including startup and tools. Jobs ran concurrently and the sets partly overlapped, so timing is descriptive.

A tool-free Claude CLI judge using its default model evaluated anonymous dialogues twice, with A and B reversed. A check earns one point only if fully met. Each case score averages both orders. The stated preference is separate. Style may reveal identity, two orders are not independent judges, and the reference-key checks on actual tool results are separate from the model's assessment of prose.

## Reproduce locally

Run these offline from the repository root with Python 3.11 or later. The first command regenerates the exact tasks and answer keys, checks the stored tool results and reruns the paired scoring. The second emits only prompts and records.

```sh
python -B benchmarks/grill_me_eval/v7/verify.py
python -B benchmarks/grill_me_eval/v7/verify.py --questions
```
