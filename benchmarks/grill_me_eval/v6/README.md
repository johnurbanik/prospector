# Paired decision trials

Five successive versions of Prospector faced the pinned grilling skill on fresh scripted decisions. Each row uses different cases. Comparing rows cannot establish which change caused a difference.

| Set | Candidate | Technical points /40, Prospector vs grilling | Preferred in both orders, Prospector vs grilling | Split | Median seconds | Median words |
|---|---|---|---|---:|---|---|
| [Technical](technical.json) | 750d6ac | 36 vs 32.5 | 6 vs 1 | 1 | 33 vs 27 | 323 vs 299 |
| [Configurations](configurations.json) | e79c5cf | 40 vs 36 | 3 vs 4 | 1 | 38 vs 31 | 280 vs 265 |
| [Mixed confirmation](confirmation.json) | 673a0c9 | 38 vs 38 | 4 vs 2 | 2 | 54 vs 104 | 326 vs 337 |
| [Stress](stress.json) | 0cc8b9e | 40 vs 38 | 5 vs 2 | 1 | 47 vs 104 | 404 vs 345 |
| [Negotiation](negotiation.json) | 839fe1f | 40 vs 38 | 3 vs 4 | 1 | 85 vs 79 | 331 vs 325 |

## What the experiments changed

1. The [prior pilot](../v5/README.md) showed no completed formal calculation. A numeric tool translating ordinary inequalities to the Rust checker produced 85 evaluated comparisons in the technical set. A false inequality counts as an evaluated comparison. Five leading-decimal expressions initially failed parsing. The model corrected them and the next version added support for this syntax. One opening still recommended two incompatible scans.
2. An option tool verified all 16 initial and revised tables in the configuration set. The judge often preferred explanations identifying the specific better-looking candidate that violated a cap. Reporting a combination count was insufficient.
3. Sensitivity checks find the minimum change to one cap that permits strict improvement. The mixed set included four 625-way designs and four non-table decisions. Both workflows got every design criterion right and missed the same two causal inference criteria. Neither reconstructed all strata at both endpoints. At 95% baseline coverage, this set cannot demonstrate a 20-point advantage.
4. The next version extends the exclusion proof to eight groups and surfaces bounds from independently best contributions. Each stress case selects from six groups of five options under three caps and four banned pairs. Each update drops one available part and changes all caps. At 15,625 combinations initially and 12,500 after revision, this specifically tests large finite searches. The actual 16 submitted models produced the expected three reference plans in every case. Nine Prospector responses went over 200 words. The flight recorder case exposed a distinction between the first witness at the threshold and the best plan at that same threshold.
5. The final version reoptimizes at each minimum relaxation and asks for compact identifiers and vectors. The negotiation set asks which of three independent increases buys the best result. Impossible changes must be identified. This tests a narrower capability than giving general advice. Both grilling losses involved a missed improvement at a single cap. Prospector met the length request on all 16 turns. One judge invocation timed out and was retried on identical saved responses. For tool trace verification the hub example's c, h and s are its submitted names for cost, heat and size.

## Method and interpretation

The target fixed before collection was at least 20 percentage points more technical coverage (8 points out of 40), at least six consistent preference wins and no new incorrect main decisions on eight cases. Keep the individual sets visible. The stress and negotiation sets were chosen after seeing earlier results. They test a strength of the tool and do not estimate performance across arbitrary decisions. No blind result here establishes general superiority.

All cases were synthetic. Each workflow saw the same two user turns, authorized local brief and request for fewer than 200 words per answer. Longer answers remain in the scores. Timeouts were 150 seconds per answer in the first three sets and 300 for both workflows on stress and negotiation. The second turn was fixed independently of questions. A fresh Windows Pi session ran each pair member with openai-codex/gpt-6.2-sol at low effort. Both had read access. Grilling used the v3 pinned skill (558baad). Prospector used the corresponding checkout skill, local Pi extension, decision MCP and the same debug Rust binary throughout. No subagents, shell, network research or external calculators were available to participants. This restricts the usual grilling fact-finding workflow. These results compare the available workflows, including Prospector's extra tools. They do not compare base reasoning ability or grilling with a coding environment. The tools validate submitted models and arithmetic, not the model's interpretation of the brief.

A tool-free Claude CLI judge using its default model saw both anonymous dialogues, task and reference key twice, with reversed A/B assignment. Each of five criteria received zero or one. We average the two grades per answer. Preference is a separate judgment of usefulness, grounding and effort. Split includes a change of preference or a tie in just one order. Style can reveal identity. Grading twice does not double the number of cases. The exploratory paired sign flip printed by the scoring script is descriptive given adaptive task selection. Median elapsed time sums two invocations per session, including startup and tools under up to five concurrent jobs. Host latency varied. No human time was measured.

The JSON files contain prompts, keys, tool actions, answers, timing and grade explanations. The generated sets use deterministic seeds. Rejection sampling requires distinct top three objective values and, where requested, an attainable improvement under a single relaxed cap. No model response is used to select an instance. Now that prompts and keys are published, reuse only for regression testing.

## Recheck

From the repository root, run the scoring script with Python 3.11 or later. The second command also needs Node 22.19+ and a built Prospector CLI. Use the executable path appropriate to your platform.

```sh
python -B benchmarks/grill_me_eval/v6/score.py
python -B benchmarks/grill_me_eval/v6/replay.py target/release/prospector
```

Replay passes structured inputs directly to the Pi tool, comparing winner, fallback, full totals, threshold and witness with independent Python enumeration for the 16 stress decisions and the 16 negotiation decisions. The latter check all 48 single-cap counterfactuals, including reoptimized values or impossibility. This skips conversational extraction and judging.
