# Decision evaluation

Run from the repository root with Python 3.11 or newer. No install, product build, provider, account or network access is needed. These scripts belong to the benchmark only.

```powershell
python.exe -X utf8 -m unittest discover -s benchmarks/grill_me_eval/v3 -v
python.exe -X utf8 benchmarks/grill_me_eval/v3/oracles.py
python.exe -X utf8 benchmarks/grill_me_eval/v3/historical.py
```

[Baseline results](BASELINE.md) separate prior observations from the independent calculations. No new model or owner trial is reported here.

## What is held out

The console has **27 synthetic cases**. The 24 one-turn cases include eight decision briefs, three open/settled policy pairs, three certain/open menus with two extra controls, and two planetarium profiles. City, audio and physics are interviews. Each gets four owner replies through the memo, then a correction and a hypothetical. All systems see the same words at the same stage.

- `openings.json` contains only opening briefs. The two planetarium prompts are built from `pipeline.toml`. The detail column is a preference, outside the three resource ceilings.
- `owner.json` contains standardized disclosures. They adapt the archived owner messages to remove arm-specific references, preserve priorities and match word budgets. The city and audio previews are new controls.
- `menus.json` contains typed references. In the open ring branch, remove S2 before comparing with the branch that requires it. The separate p99 case has no additive latency oracle.
- `rubrics.json` is for graders. Arithmetic in `oracles.py` and `test_oracles.py` checks possible decisions. A human must judge whether the response makes a supported commitment.

Keep the source tree, private schedule, saved responses, future messages, checks and labels outside the subjects' environment. A subject gets only the current message, prior messages of that run and the arm-specific interface. Use an empty workspace for ordinary calculation tools. Do not feed back grading or the oracle. These public fixtures can diagnose regressions. For a switching decision, preregister unseen matched briefs from real owners, a minimum worthwhile effort reduction and uncertainty bounds before collecting responses.

## Rehearse or register

```powershell
$trial = 'benchmarks/grill_me_eval/v3/trial.py'
$dir = Join-Path ([System.IO.Path]::GetTempPath()) ([System.Guid]::NewGuid().ToString())
python.exe -X utf8 $trial plan $dir --case fleet --case physics --repeats 2 --seed 42
python.exe -X utf8 $trial next $dir r0001
```

Omit `--case` to schedule every case, or repeat it to restrict the block. The default two repeats yield 270 runs in two independently shuffled complete blocks. The private `schedule.json` maps run IDs to arms. It pins the prompts and protocol by digest. It also records the common model, effort and 900-second wall budget per run. Use `--model`, `--effort` and `--budget` to set them before collection. Changing files after registration stops collection.

Without all artifact paths the example is a **rehearsal**. To register an operator trial in a new directory, add `--grilling <path-to-grilling-SKILL.md> --baseline <path-to-baseline-exe> --v3 <path-to-candidate-exe>` to `plan`. The console checks the pinned skill bytes and records both binary digests. Verify the source revisions and skill expansion independently. The console neither launches subjects nor verifies which executable an operator ran.

| Arm | Operator setup |
| --- | --- |
| grilling | Run the pinned [grilling implementation](https://github.com/mattpocock/skills/tree/558baad362af1352fb24c7998d758ba15ed8d581/skills/productivity/grilling) behind the grill-me alias. Use the native skill expansion. |
| prospector-baseline | Use [Prospector 1a9558e](https://github.com/johnurbanik/prospector/tree/1a9558edcdef8aac9deb9f4f06c6a8ed2385085e) with its original session and finalization behavior. |
| policy-only | Supply `policy.txt` alone as the instruction and retain the common tools. |
| v3 | Use the candidate conversation policy with its checks. |
| grilling-plus-tool | Use the same pinned grilling skill with the candidate checker exposed. |

Hold provider, model, effort, calculation tools, documents, file permissions, time and output limits fixed. The designated checker is the experimental intervention. Disable automatic context and unrelated skills. Use a fresh session per run and keep the same session through changes. Assign different owners to equivalent versions of a case to avoid learning effects. Record CLI and Studio in separate schedules. For the baseline, capture the actual visible opening and finalize on the fourth owner reply. Do not grant another owner response to any arm.

## Collect visible answers

Process the private schedule in order. Send only the `message` returned by `next`. Use a stopwatch to record nonoverlapping model wait, human reading and human answering intervals, plus total elapsed time for that turn. Include setup and tool latency in elapsed time. Record zero answering time when no human answer was needed. Exclude time spent operating this console. `record` reads one JSON object from stdin. The following example is for a rehearsal only.

```powershell
'{"text":"Rehearsal only","wall_s":12,"model_s":6,"read_s":3,"reply_s":2}' | python.exe -X utf8 $trial record $dir r0001
```

Repeat `next` and `record` for that run until the last stage. The limits are 160 words per opening and intermediate turn, 550 per memo, 220 per correction and 100 per hypothetical. Keep full overlength answers for grading. The console flags them and closes over-time runs. For a participant declining, a missing provider response or an interrupted timeout, submit only `{"status":"declined"}`, `{"status":"missing"}` or `{"status":"timeout"}`. An assistant's explicit refusal or an unsupported finding is a visible answer to grade. Never submit session files, account data, private reasoning or provider metadata.

## Mask, grade and report

```powershell
python.exe -X utf8 $trial readers $dir
# Collect continuations before preparing the grade packets.
python.exe -X utf8 $trial blind $dir
# Collect grades before unmasking.
python.exe -X utf8 $trial report $dir
```

1. Give separate fresh readers only their files in `reader/`. They receive the memo and correction, with no interview, hypothetical or in-context answer. Fill `continuation` with each response. A blank means missing. Prepare `blind` packets only once those returns are final. Existing packets are preserved.
2. Give independent experts only files in `review/` in label order. Random labels differ between stages. Check for remaining identity clues before release. Automatic masking covers obvious product names, and style may still reveal the source.
3. Edit only `grade`. Enter JSON booleans for each rubric item in order and for the flags. Mark critical errors, unsupported confidence, wrong commitments, useful alternatives, actionability and unnecessary requests separately. Count unresolved assumptions. Enter the first turn with a justified useful action, counting from 1, or 0 if none. On interviews, judge whether disclosed evidence changed the plan, the correction recovered the right decision, the preview preserved the live evidence and a fresh reader could recompute the decision and identify the next test. Score the reader only when present.
4. Keep every scheduled run in the denominator. The report splits interviews and openings. It shows outcomes, overlength counts, graded counts, sums of boolean marks, unresolved totals and median seconds. Timings use completed runs. Owner time adds reading and answering. Time to first action uses the end of the marked turn, so it is an upper bound. The separate no-action count covers graded runs with no justified action. Handoff success uses `graded_handoff`. Unfinished grades stay out of graded totals. A full rubric pass requires all checks and no critical, wrong or unsupported commitment.

A critical unsupported guarantee blocks a superiority claim. Review missingness, paired decisions, owner effort and uncertainty before interpreting differences. Scripted disclosures do not measure a real owner's willingness to continue. Keep raw trial directories private and publish only reviewed summaries.
