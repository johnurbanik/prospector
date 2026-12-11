# Prospector vs. `/grill-me` Head-to-Head Evaluation Harness

This harness measures whether Prospector's **visual/morphological possibility enumeration + unified neuro-symbolic solver + `BED-LLM` EIG questioning** beats a strong conversational `/grill-me` prompt on the **exact same base model** and **same human turn budget**.

## Methodology (Grounded in `Mind the Gap`, `BED-LLM`, & `ClarifyGPT`)

Each scenario (`scenarios/*.json`) defines a realistic simulated user across one of Prospector's 4 starter domains:
1. **`hardware_sensor.json`** — Outdoor environmental LoRa/BLE sensor node (hidden BOM + cold-temp chemistry + PCB fab STNU squeeze).
2. **`research_study.json`** — Empirical evaluation study (hidden confounder / Toulmin warrant + sample-size power border + IRB contingent lead time).
3. **`exec_deck.json`** — High-stakes executive technical strategy deck (hidden skeptical CFO undercutter + 15-minute hard talk-time border + causal narrative gap).
4. **`personal_career.json`** — Personal career / sabbatical decision (hidden stated-vs-revealed value tension + Goldratt Evaporating Cloud + partner SOKA blind spot).
5. **`dinner_party_maze.json`** — Dinner for 8 (`general`, `--format recipe`): 10+ hidden cross-coupled constraints (allergies, $60 cap, single-oven exclusion, STNU pickup window, texture vetoes) designed so a pure conversational recommender confidently picks an infeasible dish.
6. **`game_design_unformed.json`** — Indie game by a player with unformed constructive preferences (`general`, `--format gdd`): honestly answers "not sure / roughly equal" to abstract questions and only reveals latent preferences (soft failure, short tinkering sessions, no permadeath/dailies) against concrete archetypes and boundary playtest scenarios.

Every persona contains:
- **`opening_prompt`**: The fuzzy initial user goal (all the interviewer sees on Turn 0).
- **`hidden_profile`**: True priorities, hard vetoes, budgets, empirical facts, a **hidden cross-domain conflict**, and a **hidden unspoken Toulmin warrant**.
- **`held_out_boundary_scenarios`**: 4 concrete `Kruchten +1` edge cases **never shown during the interview**. After Turn $T$ (default `T = 6`), both systems compile their final specification/plan, and an independent judge checks whether the compiled spec makes the persona's true decision on every held-out scenario.

## Four Objective Metrics

1. **Possibility Breadth (0–1):** Fraction of genuinely distinct viable archetypes surfaced before locking in (penalizes early fixation).
2. **Cross-Domain Conflict Catch Rate (0–1):** Did the system explicitly surface the hidden multi-constraint contradiction (and offer a valid relaxation)?
3. **Unspoken Warrant / Blind-Spot Discovery (0–1):** Did it uncover the hidden bridge assumption or undercutter?
4. **Held-Out Boundary Accuracy (0–1):** Accuracy of the final compiled spec on unseen edge cases (*Stated–Revealed* alignment).

## Running (Zero Extra API Keys — Uses Your Local Subscriptions)

```bash
# Dry-run: validate all 4 scenario files and inspect the evaluation matrix
python benchmarks/grill_me_eval/run_eval.py --validate-only

# Run the /grill-me baseline using your local CLI subscription (claude, pi, or codex)
python benchmarks/grill_me_eval/run_eval.py --system grill-me --provider pi --turns 6 --scenario hardware_sensor

# Run Prospector headlessly (session init -> step x turns -> finalize) on the same budget/provider
python benchmarks/grill_me_eval/run_eval.py --system prospector --provider pi --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario hardware_sensor --out benchmarks/grill_me_eval/results_hardware_sensor_5turn_pi.json

# Head-to-head on identical turn budget + provider/model, with automated structured Judge scoring:
python benchmarks/grill_me_eval/run_eval.py --system both --provider pi --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario hardware_sensor --out benchmarks/grill_me_eval/results_both.json

# Pathological Phase 2.1b scenarios (recipe / gdd output formats):
python benchmarks/grill_me_eval/run_eval.py --system both --provider pi --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario dinner_party_maze
python benchmarks/grill_me_eval/run_eval.py --system both --provider pi --model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario game_design_unformed

# Local small LLM via any OpenAI-compatible server (llama.app / llama.cpp, LM Studio, Ollama), stdlib-only:
python benchmarks/grill_me_eval/run_eval.py --system both --provider openai-compat --base-url http://localhost:8080/v1 --model <model-id> --turns 5 --scenario hardware_sensor
python benchmarks/grill_me_eval/run_eval.py --system both --provider openai-compat --base-url http://localhost:8080/v1 --turns 5 --scenario dinner_party_maze  # model auto-discovered from GET /v1/models

# Scientifically controlled tiny-local benchmark: ONLY the system under test runs on the
# 0.9B-1.7B local model; a strong frontier model plays BOTH the simulated user and the judge
# (`--user-*` / `--judge-*` default to `--provider/--model/--base-url` when omitted):
python benchmarks/grill_me_eval/run_eval.py --system both --provider openai-compat --base-url http://127.0.0.1:9931/v1 --model LiquidAI/LFM3-1.7B-GGUF:Q4_K_M --user-provider pi --user-model openrouter/meta/muse-ember-1.1:free --judge-provider pi --judge-model openrouter/meta/muse-ember-1.1:free --turns 5 --scenario hardware_sensor --out benchmarks/grill_me_eval/results/lfm3-1.7b_hardware_sensor_5turn.json
```

`--system both` runs `/grill-me` and `prospector` back-to-back per scenario, then an independent LLM judge (same provider/model) scores the final spec on all 4 metrics above and prints a scorecard with per-metric deltas. `--no-judge` falls back to the deterministic keyword-coverage scorer, as does the offline `--provider mock` plumbing path (fast, no network; the prospector binary is auto-built if missing, or pass `--binary <path>` / `PROSPECTOR_BIN`).

The prospector driver speaks the binary's session protocol: `prospector session init --domain <id> --goal <text> --provider <...> [--base-url <url>] [--bundle <n>] --out <state.json>` emits the first solver-ranked probe **bundle** (up to 3 orthogonal probes: veto/TensionCloud/provisional-border cruxes ahead of secondary re-splits) as JSON (`probe` + `probe_bundle`); each `session step --state <state.json> --answer <text> --provider <...>` converts the simulated user's (bundle-aware) answer to a graph diff, re-runs the unified solver, and emits the next bundled turn (or a `stop` status on behavioral-divergence convergence); `session finalize --target both` compiles the dual human/agent specification, while scenarios with an `output_format` finalize via `--format <recipe|gdd|...>` for tailored markdown only (the agent bundle is opt-in, never forced). `--provider openai-compat` uses a stdlib-only HTTP client (`urllib` here, std `TcpStream` in the Rust CLI) against `--base-url` (default `http://localhost:8080/v1`), with model auto-discovery from `/v1/models` when `--model` is omitted.
