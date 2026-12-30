# What improved decision quality?

The biggest observed advantage over grilling was a complete first answer. The largest remaining opportunity is to verify the decisive claim before the user acts. The 240-run comparison tested candidate `584c2fd` before the new Pi extension or instructions.

## Matched decisions

We registered 24 synthetic cases outside the checkout, six each in technical openings, general openings, technical interviews and general interviews. Two randomized blocks crossed each case with five setups. Each Pi session used openai-codex/gpt-6.2-sol at low effort, a fresh store and the same staged disclosures. Grilling used skill 558baad. The v3 build used c1f3bd8. The policy is in [policy.txt](policy.txt). An independent Claude CLI invocation saw masked text, a registered rubric and, for interviews, the continuation written by another session from the memo and correction alone. Style could reveal the method. Repeated cases are correlated.

| Method | Technical passes | General passes | Total planned | Median interview seconds |
|---|---:|---:|---:|---:|
| Grilling | 18/24 | 15/24 | 33/48 | 68.7 |
| Grilling with checker | 16/24 | 16/24 | 32/48 | 67.9 |
| Policy alone | 20/24 | 20/24 | 40/48 | 64.3 |
| v3 | 23/24 | 20/24 | 43/48 | 115.0 |
| v4 | 22/24 | 22/24 | 44/48 | 117.7 |

One v4 technical opening returned no answer. It stays in the denominator. Across 47 graded pairs, v4 alone passed 12, grilling alone passed one and 34 tied. Nine of the 12 came from openings. Six came from three repeated general questions. Both readers recovered the required decision in all 24 interviews per method. Grilling asked for unnecessary information in 10 interviews and v4 in zero. V4 recovered after all 24 corrections, grilling after 22. The same two technical cases can produce several differences, so count cases as well as runs.

The paired pass difference was +23.4 percentage points against grilling (case bootstrap 95% interval +6.2 to +42.6), +8.5 against policy alone (−2.1 to +20.8), and +4.3 against v3 (−4.3 to +14.9). We resampled matched cases 5,000 times with repetitions together. The case mix is synthetic. These are exploratory within-set estimates. The rubric rewards complete answers within a turn and may penalize a deliberately interactive workflow.

V4 missed both speed goals, had three unsupported claims, and lacked a complete grade set. No human effort was measured. Network retries affected elapsed times. No default switch is justified.

## Where the workflow lost value

1. **Question selection.** Common advice and counterexamples can save the user a round. The policy-only arm already achieved 40 passes. That arm changes several things at once, so its gap to v4 cannot be assigned entirely to the solver.
2. **Decomposition.** Among 48 scheduled v4 sessions, 36 sent alternatives, 27 counterexamples, one explicit candidate set, and none sent a dependency link, outcome table, contingency or menu. The engine can infer actions, but it cannot infer a verified mapping from unstructured alternatives to check outcomes. In the isolated buffer probe both variants recompute the inequality. Only the version with contingencies switches to the correct new action. Bind a branch to a prediction and a decision consequence before retaining it.
3. **Evidence.** The original comparison allowed only the relevant decision tool. The source material arrived in the prompts. Neither side could research other documents. Studio's provider prompt also restricts it to supplied context. A model instruction to investigate cannot supply a missing source. The controlled study below tests local retrieval. Web search, evidence ranking across conflicting sources and primary literature review remain unmeasured.
4. **Verification.** V4 sent checks in 27 sessions. On one physics problem it proposed a competing law that missed one of the two observations and saved prose without a check. On two repeats it subtracted two categories as disjoint before learning their overlap. Check all existing observations, then compute bounds across unresolved overlap before making a claim. A pass on one inequality cannot certify the rest of an argument.
5. **Saving.** A cold local replay alternated saved and temporary requests for 47 actual first writes. Medians were 16.2 and 11.3 ms, with a paired median difference of 5.0 ms. Temporary replies also serialize inline state, so this measures the difference between two paths. Pi's 203 tool result intervals had an 11 ms median. Moving disk I/O alone cannot close a gap measured in seconds. The [Pi integration](../../../integrations/pi/README.md) removes a model-issued save from ordinary advice. Model generation, round trips, startup and network delay remain confounded. Explicit updates still require confirmation.
6. **Revision and handoff.** Both sides did well when the entire conversation stayed in context and a memo was explicitly requested. Only one v4 run invoked compile. The interview reader saw the memo, not the durable workspace. Test the durable advantage separately by resuming after a long interruption with a changed upstream constraint and several dependent commitments.

## Component isolation

The first four [fixtures](component_cases.json) test a lattice measurement with calibration resets, discrete simulation budgets, aliasing on a ring and durable batching. Each has a decisive local project note. We ran one 160-word response per configuration and case, with the same model and a fresh session. Seven initial timeouts were replayed in fresh sessions. Counts include those replacements. The 40 blind grades are exploratory. Do not use these times for speed claims.

| Configuration | Full passes out of four |
|---|---:|
| Policy without the note or retrieval | 1 |
| Policy with the note in the prompt | 3 |
| Policy with optional file reading | 3 |
| Same plus explicit branch enumeration | 3 |
| Same plus mandatory read and reconcile | 4 |
| Same plus both directives | 3 |
| Same plus requested arithmetic comparison | 4 |
| Same plus mandatory compact note save | 2 |
| Grilling with file reading | 2 |
| v4 with file reading | 4 |

[Per-case scores](component_results.csv) show the four checks in fixture order. `retry` records replacement of an interrupted session, `network` records a provider error within the scored session, and `over` records exceeding the response limit. `checks` is the rubric result, independent of whether the assistant used a calculation tool.

Every file-enabled session read the note (32/32). The research directive had no remaining opportunity to increase retrieval frequency. The mandatory-read advantage over ordinary reading was one explicit request for two extra hours. Six answers found the correct 102-hour minimum but missed that requested action under strict grading. A named, authoritative file makes discovery easy. Removing the file measures the value of information, not the model's ability to find it. A future test should hide the relevant exception among obsolete summaries and measure whether the assistant selects the applicable source.

The checker arm made 13 comparisons, six rejected because `hard_bound` went in `kind` instead of `quality`. The study's abbreviated tool example contributed ambiguity. V4's lattice answer replaced a rejected combined save with prose and dropped all four checks. The menu exclusion field expected pairs of IDs. The updated schema and validation errors distinguish these cases. Never interpret a successful save as a receipt for all attempted checks.

## Harder proof tasks

Two further tasks used medium effort and a 320-word cap. The replica problem required a fixed upgrade plan and a lower bound across every possible placement. The minimum was 19 cost units. Grilling, v4 and the revised skill all earned full marks. The policy alone found the right value and a valid assignment but gave incorrect inequalities in its optimality proof. In particular it used 19 where the BC machine requires 16.5 and the AC machine requires 19.5. A witness and a proof of minimality need separate checks. One v4 result here followed a transport timeout and a fresh run.

The physics problem asked for the cheapest experiment that separates two finite-size laws under an uncertain gain, a size-specific error and an optional calibration. Only L=36 with calibration fits both constraints, costing 150 GPU-hours. Grilling and the policy alone both passed. The two Prospector configurations encountered connection timeouts. These trials are small mechanism probes. They cannot establish superiority.

## Priorities for the next comparison

1. Detect a decision-changing ambiguity before generating a recommendation. Try the extreme allowed overlaps, test rival laws against every old observation, and compute the smallest actionable relaxation. Score choice, witness, proof and completeness separately.
2. Use a cheap host-side evidence lookup when the decisive document is known. When sources conflict, require the applicable exception, supporting passage and the action it changes. Compare retrieval against the same evidence supplied directly. Measure authority selection and missed exceptions.
3. Make verified branches survive revisions. Compare identical advice with and without a complete outcome map, then change an upstream measurement with the original chat removed. Score affected and unaffected commitments separately.
4. Time the first visible useful answer, durable receipt and verified result separately. Repeat the experiment with only automatic capture toggled, preserving tool access, context and response budget. Require zero dropped writes before changing host defaults.

## Reproduce the deterministic controls

From the repository root with a v4 binary, run

```sh
python3 -B benchmarks/grill_me_eval/v4/check_components.py /path/to/prospector
python3 -B benchmarks/grill_me_eval/v4/reference_models.py
```

The first command compares actual correction behavior with and without named outcomes, and validates the owner fork from the skill. The second independently solves the last two fixtures using exact rational prediction bounds and enumeration of all 216 joint placement and read choices. Keep the scoring keys and reference models outside participant environments in any future trials. These published problems are now practice cases.
