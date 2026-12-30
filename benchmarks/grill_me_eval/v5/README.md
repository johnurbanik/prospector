# Six technical decisions after a correction

Prospector at `c292b30` earned more favorable conversation reviews. The pinned grilling skill covered more of the predefined technical checklist. Both reached the same main revised action on all six cases. This pilot does not establish superiority.

[Evidence](pilot.json) includes both answers per session, source records, questions, reference criteria, timings, tool actions and all 24 grading responses. Run `python benchmarks/grill_me_eval/v5/score.py` to recalculate. These cases are now public rehearsals.

| Case | Prospector /5 | Grilling /5 | Conversation | Final answer only |
|---|---:|---:|---|---|
| Cryostat echo | 5 | 4 | Prospector | Tie |
| Log migration | 5 | 5 | Prospector | Prospector |
| FPGA architecture | 2.5 | 4 | Prospector | Prospector |
| Ranking experiment | 4 | 4 | Prospector | Prospector |
| Shared antenna | 3 | 4 | Split | Grilling |
| Finite-size lifetime | 5 | 5 | Prospector | Prospector |
| Total | 24.5 | 26 | | |

## Method

Six synthetic cases with fixed updates, one fresh Pi session per workflow per case, shuffled with seed 3927. Each saw the same brief via read, the same two turns and a requested ceiling of 200 words per answer. Every answer met the ceiling by whitespace count. Both used openai-codex/gpt-6.2-sol at low effort on Windows. The Prospector arm loaded the checkout skill, Pi routing extension and MCP via the debug test binary. The other loaded the grilling skill pinned by v3 at 558baad. Neither had subagents. This limits how fully grilling can carry out its fact-finding instructions. The owner update was fixed regardless of questions. No human effort was measured.

A tool-free Claude CLI judge (default model, exact alias unresolved) saw anonymous A/B answers, brief, updates and key. Each pair ran twice with reversed order in separate invocations. Style remained visible. The primary score averages the two counts of fully met criteria, accepting equivalent reasoning. Preference was assessed separately. Split means the preferred workflow changed with order. The judge often criticized the grilling question format. After seeing those results we ran an exploratory second review using only the revised answers and asking the judge to ignore style. Both orders agreed in every second review. Neither repeated grading nor reversing the labels adds independent cases.

The paired score differences sum to −1.5 out of 30. An exploratory two-sided exact sign flip gives p = 0.75. Six authored cases and one generation per arm give little precision. Criteria include explicit explanation and coverage, so a correct recommendation can miss several points. Median total words per two-turn conversation were 293 vs 278.5 and median elapsed times 24.87 vs 23.02 seconds respectively. Elapsed time includes startup and tools under concurrent load. No speed claim follows.

## What changed the result

- On migration, Prospector quantified the original 40-record shortfall and the revised minimum rate. On the lifetime experiment it made joint falsification observable by explaining when to continue after the first cutoff.
- On FPGA selection, Prospector omitted feasible alternatives in the first answer. Both missed explicitly excluding A/Y after the cap changed. On the antenna, neither isolated B's seven-minute requirement against its own six-minute usable window. Grilling explicitly eliminated deferring C.
- All twelve sessions read the brief. Prospector called model once on migration and got an unsupported-model miss. It called compare once on the echo problem with text and response_format instead of a structured calculation. The service rejected the request. No verified calculation, investigate call or persisted dependency revision contributed to these answers. The second turn tested conversational updating. The comparison cannot isolate the causal effect of routing, the skill or the engine.

Next test a direct path from option tables to checked comparisons, with a specific repair prompt for invalid requests. Require the selected plan, closest legal rival and reason for excluding the tempting alternative. Measure successful verification and decision changes on fresh cases alongside full-dialogue preference.
