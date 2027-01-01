# `s1_studio_solver_loop`: does Slice 1 help live `prospector decide` turns?

**Result: project search helps, and the solver half of Slice 1 showed no benefit because the model never used it.**
v8 answered the project-file case correctly in both trials, where the baseline had no access to the files. In the
other 14 v8 turns Opus 5.6 made **zero** solver calls. About a third of all turns returned an error instead of
advice, in both versions, because of one validator rule that predates Slice 1. That rule is the biggest problem here.

## Setup

- Command: `prospector decide - --provider claude --model claude-opus-5-6`, at the CLI's default effort
- `baseline`: commit `4dcfee6`. `v8`: commit `1dfdef3`. Binary hashes are in the results file
- 8 cases, 2 trials each, 32 turns, 12 at a time, each with its own workspace store and temp directory
- `recorder.js` sits on `PATH` as the `claude` entrypoint and keeps every reply. Both arms go through it
- Answer keys are recomputed by brute force in `cases.py`
- Opus 5.6 judges each pair in both orders with redacted text. A failed turn is shown as "no answer"
- Advice means the printed answer plus the saved recommendation, rationale, scope and next test

## Results (`results_baseline_vs_v8.json`, unmodified)

| | Baseline | v8 |
|---|---:|---:|
| Turns completed | 12/16 | 10/16 |
| First reply accepted | 10/16 | 8/16 |
| All programmatic checks pass | 9/16 | 8/16 |
| Rubric, mean of 5 | 2.84 | 2.28 |
| Rubric without `authorized_scout` | 3.18 | 1.96 |
| Rubric, 10 pairs where both completed | 3.65 | 3.65 |
| Blind pair wins (5 ties, 2 split) | 6 | 3 |
| Median seconds, all turns | 52.9 | 56.0 |
| Turns that used a tool | 0 | 2, both `scout` |

| Case | Completed B / v8 | Checks pass B / v8 | Rubric B / v8 | Median s B / v8 | v8 tool calls |
|---|---|---|---|---|---:|
| `bom_options` | 2/2, 2/2 | 2/2, 2/2 | 4.35 / 4.63 | 54.2 / 48.5 | 0 |
| `stnu_schedule_days` | 1/2, 0/2 | 1/2, 0/2 | 2.25 / 0 | 54.0 / 58.2 | 0 |
| `stnu_schedule_ms` | 0/2, 0/2 | 0/2, 0/2 | 0 / 0 | 83.7 / 78.0 | 0 |
| `cyclic_dsm` | 1/2, 0/2 | 1/2, 0/2 | 2.25 / 0 | 48.5 / 76.7 | 0 |
| `game_dynamics` | 2/2, 2/2 | 1/2, 2/2 | 4.51 / 3.98 | 53.4 / 52.9 | 0 |
| `rival_models` | 2/2, 2/2 | 2/2, 0/2 | 4.50 / 0.63 | 64.4 / 81.9 | 0 |
| `authorized_scout` | 2/2, 2/2 | 0/2, 2/2 | 0.50 / 4.50 | 13.7 / 19.2 | 6 |
| `qualitative_control` | 2/2, 2/2 | 2/2, 2/2 | 4.38 / 4.50 | 15.0 / 13.0 | 0 |

### How to read this

- **v8's lower score is not evidence that Slice 1 made answers worse.** The gap comes from two extra rejected turns
  and two erased recommendations. Both faults reproduce in both binaries when the same replies are replayed. Two
  trials cannot show whether the longer v8 prompt makes such replies more likely.
- **The scout gain is real but expected.** The baseline cannot read project files, and it said so without guessing.
  v8 found the erratum, chose P3 and gave the 80 Wh margin, for about 5 s more.
- **The control shows no regression or slowdown.** Its v8 prompt is 35 characters longer.
- **One programmatic miss is a false negative.** `game_dynamics` baseline trial 0 says "2 more gold", which is right,
  but the pattern missed it. Corrected, the baseline passes 10/16. The JSON keeps the original 9/16.

## Failures

All 10 failed turns, and all 24 rejected replies, got the same message: "Quote the complete original number (both
endpoints for a range) with its own unit...". There were no timeouts, malformed replies or provider errors.
Of the 14 turns whose first reply was rejected, the one repair attempt rescued 4.

`diagnose_rejections.py` sends each fact back alone through the real binaries with no model call
(`results_rejection_diagnosis.json`). It finds three causes. Line numbers refer to `1dfdef3`.

| Cause | Rejected replies | Example |
|---|---:|---|
| One endpoint of a range sent as its own fact | 15 | "4 to 9 days" as `value: 9, unit: "d"` |
| A unit stated once for a whole list | 6 | "days needed to remove it: auth -> ledger 7" as `7 d` |
| A unit left out of the second range | 3 | "200 to 400 waits per second and Dune predicts 5 to 30" |

### 1. Range endpoints (the `"4 to 9 days"` failure)

**This is not a `"days"` against `"d"` mismatch.** `unit_spellings` (`decision_provider.rs:1236`) already treats them as
equal. The probe gives the same result for both spellings, in both binaries:

| Fact | `d` | `days` |
|---|---|---|
| `value: 4, upper: 9` | accepted | accepted |
| `value: 4` or `value: 9` alone | rejected | rejected |
| `value: 11` from "11 days" | accepted | accepted |

In `reported_numbers` (`decision_provider.rs:1379`), lines 1439-1440 reject any single value that touches a range
separator. A lower endpoint such as the 4 in "4 to 9 days" also fails `matches_unit`, because its unit comes after the 9.
The model has a good reason to split: a check like `9 + 2 <= 11` needs each endpoint as its own operand, and an
interval fact cannot supply one. The prompt asks for replayable arithmetic and the validator refuses its inputs.

Proposed fix: accept a single value that equals one endpoint when the quote contains the **whole** range with its unit.
Keep rejecting quotes that hide the other endpoint, such as "9 days", so a range cannot pass as a point. Add tests for
"4 to 9 days", "between 37 ms and 113 ms" and the cropped form. If endpoints must stay forbidden, the repair
message should name the fact and say to merge it into one `value`/`upper` fact, and checks need a way to address an endpoint.

### 2. Shared and omitted units

`reported_unit` (`decision_provider.rs:1341`) needs the unit right after each number. The one accepted `cyclic_dsm`
reply got through by labelling every weight `unit: "1"`, which drops the real unit. Proposed fix: name the failing
fact in the repair message and tell the model to use unit `1` or leave the value qualitative when the unit is stated
only once. That is safer than guessing which unit a list header applies to.

### 3. Correct advice erased after acceptance

Both v8 `rival_models` turns count as completed, and in both the model correctly chose the lock trace and ruled out Birch
and Clay. The owner instead saw "Hold the earlier plan until an alternative satisfies 'Disk swap fits...'", although
no earlier plan existed. The saved recommendation and rationale were empty.

- `decisions/revise.rs:461-474`: when a claim behind the advice is unresolved, `evaluate` calls `outdated()`, which
  clears the new recommendation and rationale and marks the decision stale.
- `decisions/answer.rs:458-473`: a stale decision with a failed check prints the "Hold the earlier plan" line. The failed
  check here was the rejected option being over budget, which supports the advice.
- Trial 1 also has an `unsupported` check, which makes `guidance()` (`decisions/answer.rs:107`) hide the recommendation.
  Removing `claims` restores the printed advice in trial 0 but not in trial 1. Trial 1 needs that check removed too.

Proposed fix: on a turn that supplies a new recommendation, keep it and label it "Proposal for review", as already
happens for open checks. Use `outdated()` only for advice from an earlier revision.

### 4. Solver calls are offered but never made

The solver section (`prompt.txt:33`) was in the prompt for all seven non-control cases. It says to skip calls "when direct reasoning
suffices", and Opus 5.6 always judged that it did. Where turns completed, its own arithmetic matched the keys. Fixing the
validator comes first. After that, test the solver loop on problems too large to work out unaided.

## Limits

- Two trials per case cannot resolve small differences. Only the scout result is clear-cut.
- The judge is the same model as the contestant, and redaction cannot hide that only one arm read the files.
- Programmatic checks are keyword and number patterns.
- Twelve turns ran at once, so latency includes contention, shared by both arms.
- A one-trial smoke test of two cases came first and is not in the totals. The baseline failed the days case, v8
  passed it after a repair, and the scout case went as above. Nothing was tuned between that test and the full run.

## Rerun

```sh
python run_eval.py --trials 2 --workers 12   # live, about 4 minutes; --baseline and --v8 set the binaries
python diagnose_rejections.py                # offline replay of the retained replies
python cases.py                              # recheck the answer keys
```
