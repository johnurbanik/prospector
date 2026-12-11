# Prospector vs. `/grill-me` Head-to-Head Evaluation Harness

This harness measures whether Prospector's **visual/morphological possibility enumeration + unified neuro-symbolic solver + `BED-LLM` EIG questioning** beats a strong conversational `/grill-me` prompt on the **exact same base model** and **same human turn budget**.

## Methodology (Grounded in `Mind the Gap`, `BED-LLM`, & `ClarifyGPT`)

Each scenario (`scenarios/*.json`) defines a realistic simulated user across one of Prospector's 4 starter domains:
1. **`hardware_sensor.json`** — Outdoor environmental LoRa/BLE sensor node (hidden BOM + cold-temp chemistry + PCB fab STNU squeeze).
2. **`research_study.json`** — Empirical evaluation study (hidden confounder / Toulmin warrant + sample-size power border + IRB contingent lead time).
3. **`exec_deck.json`** — High-stakes executive technical strategy deck (hidden skeptical CFO undercutter + 15-minute hard talk-time border + causal narrative gap).
4. **`personal_career.json`** — Personal career / sabbatical decision (hidden stated-vs-revealed value tension + Goldratt Evaporating Cloud + partner SOKA blind spot).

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
```

`--system both` runs `/grill-me` and `prospector` back-to-back per scenario, then an independent LLM judge (same provider/model) scores the final spec on all 4 metrics above and prints a scorecard with per-metric deltas. `--no-judge` falls back to the deterministic keyword-coverage scorer, as does the offline `--provider mock` plumbing path (fast, no network; the prospector binary is auto-built if missing, or pass `--binary <path>` / `PROSPECTOR_BIN`).

The prospector driver speaks the binary's session protocol: `prospector session init --domain <id> --goal <text> --provider <...> --out <state.json>` emits the first solver-ranked probe card as JSON; each `session step --state <state.json> --answer <text> --provider <...>` converts the simulated user's answer to a graph diff, re-runs the unified solver, and emits the next highest-EIG probe (or a `stop` status on behavioral-divergence convergence); `session finalize --target both` compiles the dual human/agent specification used as the judged final spec.
