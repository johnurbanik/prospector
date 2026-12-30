# Verifying the decision workflow

Use the [decision guide](DECISIONS.md) to try a conversation. The checks below exercise different claims. An arithmetic replay can establish that a calculation follows from the stated inputs. It cannot establish that an assistant extracted the right quantities, that the owner accepts the tradeoff or that an experiment predicts real-world performance.

## Reproduce the checks

From the repository root on a machine with the locked dependencies available, run the following. Use your build coordinator when required.

```sh
cargo test --locked --no-fail-fast
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release -p prospector-cli
python -X utf8 -m unittest discover -s benchmarks/grill_me_eval/v3
python -X utf8 benchmarks/grill_me_eval/v3/check_binary.py target/release/prospector --schemas
```

Supply the actual path to the built binary, including `.exe` on Windows. The benchmark requires Python 3.11 or later. Only `--schemas` needs the optional `jsonschema` package. Prospector itself runs without Python.

| Check | Expected evidence |
| --- | --- |
| Joint allocation | Independent enumeration of 432 cap profiles and 987 one-limit interventions. A 274 KiB assignment passes both other ceilings. 273 KiB fails. 223 KiB is an independent lower bound. |
| First response | The fleet alarm needs counts of completions and strict exceedances. The display policy remains open. Concurrent edits can converge without resolving publication. The workshop cannot promise seven private slots in six. |
| City | At 500 MiB and 25 ms neither implementation passes. Previewing 29 ms permits compression with zero timing margin. Adoption persists, undo appends a revision and the earlier commitment remains inspectable. |
| Audio | Two overlapping masters plus disjoint rolling history and metadata need 36,703,232 bytes. At 32 MiB the shortfall is 3,148,800 bytes. Preserve accepted recordings and suspend readiness for additional requests. |
| Spin chain | Retract the invalid crossing and preserve the short upper limit of 41.5. Continuous coverage through 145 clears the strict boundary of 41.5 × 2^1.8. One sample at 145 and continuous coverage through 144.511 both leave it unresolved. |
| Tables | Seven plain-text inputs use local verification. The projector comparison retains 438 KiB guaranteed and 422 KiB conditional on at most 9 µs extra. A delay that cannot change the choice requires no measurement. |
| Persistence | Independent processes compete at a single revision. Stale edits, token conflicts, lock contention and failed replacement leave the valid state readable. Previews leave evidence, permissions and queues unchanged. |
| Experiments | Disabled, automatic, pending, approved, canceled, failed and stale runs have separate outcomes. In the eight-tick queue, 36 arrive, 32 complete, 2 drop and 2 remain. A portable copy keeps an inert report. |
| Compatibility | Legacy graph and session fixtures import to new workspaces. Reopen portable exports in a second store and replay every current check. Check both the earlier agent schema and the decision extension. |

## What was exercised locally

The following observations come from Windows development builds and synthetic decisions. Use the [scripted interview instructions](../benchmarks/grill_me_eval/v3/README.md) to run another sample. Models can produce different proposals across runs.

- **Studio** started on a blank screen in a real WebView2 browser. At desktop and phone widths the walkthrough covered typed and attached notes, explicit bulk intake, comparison, adoption, refresh, undo, evidence and export. A concurrent terminal edit caused the browser to reject a stale write and keep the draft on refresh. The expanded map could rename a goal and undo the change.
- **Chat hosts** used the installed shared skill and native MCP in Codex, Claude Code and Pi. Each started an independent decision about a 34 MiB working set, committed at 36 MiB, previewed 30 MiB and corrected the actual cap to 33 MiB. Each reopened its workspace with the earlier choice marked for review. Separate sessions in the other hosts challenged the plans, proposed an approval-gated queue test, approved the named run and compiled the results. Studio reopened a chat-created workspace.
- **Plain language** was tested separately from structured replay. All three providers derived the exact fleet alarm. A Claude Code audio interview produced replayable shortfalls at 32 and 35 MiB. A Pi interview withdrew a spin-chain conclusion and evaluated the continuous-history preview. Other attempts yielded prose without arithmetic, invalid evidence or a proposal that required adoption. A rejected proposal is a failed turn. A completed interview still needs inspection for mistaken scope, stale alternatives or omissions.
- **Fresh readers** received only an agent export in 16 independent, tool-disabled model sessions. They recovered the major recommendations across the cases, including the two projector bounds and the access-policy conflict. One reader rounded the strict spin-chain threshold down and suggested a negative verdict from a single group. The calculation now prints the unrounded expression and the mixed-outcome rule. Use the replay requests before relying on a reader's arithmetic.

## Small automated comparison

A diagnostic run compared five workflows using two unseen opening questions and one eight-turn revision interview per workflow. The openings concerned a numerical event detector and a community archive. The longer case involved offline exhibit playback, rollback and a changing memory ceiling. The 15 runs produced 50 responses. Each received up to 900 seconds. Synthetic owners supplied the same staged information. Pi used the same model (`openai-codex/gpt-6.2-sol`, low effort). The baseline used the original session workflow. The full workflow used the shared skill and decision MCP tool. The last arm could call only the comparison operation.

A separate tool-disabled Claude session continued each memo after a correction. Fresh sessions graded the masked packets. The table counts complete rubrics including all required revision outcomes. Times are elapsed seconds to the first response judged useful. Each opening entry is the median of just two observations.

| Workflow | Complete rubrics | Openings | Interview | Whole interview |
| --- | ---: | ---: | ---: | ---: |
| Pinned grilling skill | 1/3 | 11.3 | 7.8 | 78.0 |
| Prospector at `1a9558e` | 0/3 | Neither | 63.7 | 185.7 |
| Conversation policy alone | 2/3 | 12.8 | 9.2 | 77.0 |
| Full development build | 2/3 | 14.5 | 13.7 | 161.2 |
| Grilling with comparison access | 1/3 | 11.9 | 8.0 | 87.0 |

Every independent reader could recover the corrected decision. The full build missed the difference between detecting an event and bounding its first occurrence. Its longer interview included two rejected tool calls and extra calculations after a hypothetical was marked as an unsupported assumption. The revised skill explains how to save a correction and recommendation together and how to type an input supplied for a preview.

These measurements describe an earlier development binary (`a2f03f19d9b6`, SHA-256 prefix) and pinned grilling skill (`558baad`). Tool availability does not imply tool use. Grilling called the comparison tool only during the longer case. The single trial per case, machine contention, different workflow overhead and model grading limit interpretation. Owner reading and response time were unmeasured. Retire these cases from future blind comparisons.

## Second automated comparison

A second diagnostic used the same five workflows and settings with six new synthetic decisions per workflow. Four were single responses on frequency aliasing, index migration, bilingual readings and a constrained instrument design. The two eight-turn interviews covered telescope cadence and access to a private study room. The operator fixed the briefs and scoring criteria before scheduling the runs. Each interview included a memo, a real correction, a hypothetical and a reversal.

The runs yielded 98 answers out of 100 scheduled turns. The subscription provider blocked the baseline request during the study-room preview, leaving that interview with six answers and no grade. The missing answer does not establish a reasoning error. Nine fresh readers worked from the masked memo and correction alone. Separate tool-disabled Claude sessions graded the 29 complete runs. A complete rubric requires every substantive criterion. Interviews also require successful correction, preview, reversal and a usable handoff.

| Workflow | Complete openings | Complete interviews | Reader succeeded | Opening time | First useful interview action | Whole interview |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Pinned grilling skill | 1/4 | 1/2 | 1/2 | 10.5 s | 13.2 s | 82.6 s |
| Prospector at `1a9558e` | 0/4 | 1/1 graded | 1/1 | No useful opening | 135.4 s | 250.5 s |
| Conversation policy alone | 3/4 | 1/2 | 1/2 | 13.1 s | 8.8 s | 89.7 s |
| Full development build | 4/4 | 2/2 | 2/2 | 16.4 s | 12.9 s | 139.1 s |
| Grilling with comparison access | 1/4 | 2/2 | 2/2 | 16.6 s | 14.5 s | 83.4 s |

Times are medians over graded runs. Opening time measures time to a useful action. The full build used SHA-256 prefix `21ab79e7e680` and the scheduler used seed `52183`. Each run had a 900-second budget. The experiment measured elapsed time, including tool and provider overhead. The operator supplied the staged replies with zero simulated reading and writing time.

No grader marked a critical decision error in any completed run. All completed interviews recovered from the correction, preserved the hypothetical and handled the reversal. The differences included missing demonstrations, omitted alternatives and details lost during handoff. For instance, a study-room memo left out a minimum acceptable duration. The receiving reader proposed shorter visits that violated it. Demanding a concrete example of a failed index migration also separated two otherwise similar answers.

In both full-workflow interviews the final workspace reached revision 7, retained the earlier commitment for review and preserved the preview as a separate operation. Both also spent a tool retry on an integer coefficient. Reopening the saved states showed another limitation of scoring chat alone. The packing comparison was separate from its saved recommendation. The study-room host recorded several computed totals as supplied inputs. Those totals could become stale if the underlying gaps changed. The current calculator accepts explicitly reported [fixed factors](CALCULATIONS.md) in products and divisions. The updated skill asks the host to save the comparison and to express totals in terms of their original inputs. These measurements predate both changes.

These are diagnostics on a small, retired case set. Rubric judgments are sensitive to wording. The full workflow took longer, especially over repeated turns. The study cannot estimate time saved by a real owner or establish comparative superiority.

## Remaining release evidence

The [container runner](LOCAL_EXPERIMENTS.md) was exercised with simulated engine responses and an unavailable local runtime. The ignored `live_local_docker_sandbox` test needs a local Linux Docker engine and a specifically approved image. No image was pulled. Run that test with the approved image ID in `PROSPECTOR_TEST_IMAGE_ID` before relying on the adapter on a new machine.

The primary decision entry points are `studio`, `decide` and the shared chat skill. Classic `serve`, `share`, `session`, graph compilation and the earlier MCP tools remain available. A release decision and a change to existing defaults require acceptance of the full workflow.

Keep the [five-condition trial](../benchmarks/grill_me_eval/v3/README.md) separate from these diagnostics. Use unseen cases, real owners, comparable permissions and effort, masked continuation tasks and independent grading. Record missing runs. No human usability result or comparative advantage over `/grill-me` follows from these checks.
