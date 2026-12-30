# Prospector v4 decision comparison

These are benchmark scripts for Python 3.11+ with no package dependencies. Run from the repository root. Substitute `python.exe` on Windows. They do not call any model service.

## Rehearse

```sh
python3 -B -X utf8 -m unittest discover -s benchmarks/grill_me_eval/v4 -v
trial=benchmarks/grill_me_eval/v4/bench.py
dir="$HOME/prospector-rehearsal"
python3 -B -X utf8 "$trial" plan "$dir" --case tech-gap --model offline --seed 42
python3 -B -X utf8 "$trial" next "$dir" r0001
echo '{"text":"Practice","wall_s":9,"model_s":5,"read_s":1,"reply_s":2}' | python3 -B -X utf8 "$trial" record "$dir" r0001
python3 -B -X utf8 "$trial" report "$dir"
```

Use a new directory each time. Omit `--case` to schedule the 24 public examples. Six openings and six interviews each cover technical and general decisions. Technical prompts include discriminating finite-size gap laws, symmetry breaking and relaxation dynamics. Each independently shuffled block contains every case in each of five arms. Two repeats give 240 runs. Public cases always remain rehearsals.

## Collect independent evidence

Use the [v3 private case format and blinding procedure](../v3/README.md#register-new-owner-cases-privately). Register genuinely unseen decisions in advance outside the repository. Prefix IDs with `tech-` or `general-`. Screen for leaked or paraphrased cases yourself. The script checks only normalized opening equality. Record the candidate commit, build provenance, exact provider and effort, interface, timing procedure and uncertainty analysis before collection.

```sh
python3 -B -X utf8 "$trial" plan "$HOME/private/automated" --model "$MODEL" --effort medium --budget 900 --repeats 2 --holdout "$CASES" --v3 "$V3" --v4 "$V4" --grilling "$SKILL"
```

Run a separate schedule with fresh matched owners, independent cases, a fresh directory and `--human` for actual owner effort. Keep schedules, future prompts, grade keys and files outside subject environments. The operator verifies source revisions and which programs ran. The console pins file digests, the skill bytes and the model designation. It neither launches participants nor verifies operator testimony.

| Arm | Setup |
| --- | --- |
| grilling | Native /grill-me expansion at [558baad](https://github.com/mattpocock/skills/tree/558baad362af1352fb24c7998d758ba15ed8d581/skills/productivity/grilling) |
| v3 | Frozen Prospector at `c1f3bd82fc7a139e5ec4df4057d3dc539fe4615c` with its own conversation instructions and full replies |
| policy-only | [Candidate policy](policy.txt) alone with common tools |
| v4 | Same policy with the v4 checker and compact turns, expanding evidence as needed |
| grilling-plus-tool | Pinned grilling with the same v4 checker available |

Keep ordinary tools, provider, effort, documents, budgets and permissions identical. Follow the private schedule. Use a new session and store per run. Send only the current `next` message, then `record` its visible answer as above. Time total elapsed seconds including setup and tools, separately timing nonoverlapping model wait, owner reading and reply preparation. Exclude console administration. Use zero for absent intervals. For failures send only a status of `declined`, `timeout` or `missing`. After collection run `readers DIR`, distribute anonymous reader files separately and fill in each continuation from the memo and correction alone. Run `blind DIR` only after the continuations are complete. Independent graders fill every review grade using the hidden rubric. Run `report DIR` with the original registration files.

Both private cohorts must independently pass before drawing a comparative conclusion. Each requires at least six cases per domain and format, two repeats, every arm graded and all interview readers present. At least 90% of planned v4 runs must pass the entire rubric. V4 must stay within word limits with zero critical errors, unsupported claims or wrong commitments. Every v4 interview must recover after correction, isolate the hypothetical, reverse correctly and support independent continuation. Median total interview wall time must be at most 70% of v3 and 110% of grilling. In the human cohort median owner reading plus reply time must also be no higher than either comparator. Review matched cases and uncertainty separately before claiming an advantage.

## Isolate transport costs

```sh
python3 -B -X utf8 benchmarks/grill_me_eval/v4/measure.py "$V3" "$V4" --check
```

This command launches local binaries against temporary stores. Three repeats rotate the starting variant across frozen v3, full v4 and compact v4. Each executes decide, get, commit and undo on city, audio and study fixtures. It reports cold subprocess times, request bytes, result text bytes and full wire reply bytes. It compares statuses and check IDs across versions and also checks answer, warning, action, commitment, fact references, check summaries, limitations and reconstructed assumptions within v4. The independent payload gate requires at least 60% reduction in aggregate compact result text bytes against v3. Cold timings and synthetic responses cannot establish end-to-end speed or decision quality.
