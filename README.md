# Prospector

**Make a decision, check the tradeoff and revisit it when the evidence changes.**

Start with a question in your own words. Prospector keeps the options, evidence and your commitments together. A revised measurement can change the recommendation. A hypothetical stays separate until you adopt it.

## Try a decision

For a quick offline check, pipe `{"text":"Can 3 files at 8 MiB each plus a 2 MiB reserve fit in a 24 MiB budget?"}` to `prospector decision model --json -`. This reports a 2 MiB shortfall without saving. The [decision API](docs/DECISION_API.md) also covers verified option comparisons and searching named project files for evidence that could change your answer.

From a checkout with Rust and Cargo installed, build and start the local workspace.

```sh
cargo install --locked --path crates/prospector-cli
prospector doctor
prospector studio --open
```

See [installation and platform support](docs/INSTALL.md) for native packages, signing and release status. If the browser doesn't open, use the address printed in the terminal. Paste a brief or attach notes. Choose an authenticated Codex, Claude Code or Pi CLI for conversational advice. The selected provider receives the brief and relevant context. Local capture saves notes without a model.

In Studio, open **Decision** to [track a prediction](docs/CLAIMS.md). Link the evidence it depends on and record what actually happened. **History** keeps earlier observations available when the advice changes.

You can also use the terminal directly.

```sh
prospector decide "Our two writers can replace the same ending offline. How can we keep both versions and still publish one?"
```

For a reproducible example without a subscription, run this from the repository root.

```sh
prospector decision decide --json examples/decisions/audio.json
```

Use the returned workspace ID in Studio or replace `ID` in the commands below. The preview leaves the saved decision unchanged. The correction updates the memory check and preserves the priority of accepted recordings.

```sh
prospector decide --workspace ID "What if we had 32 MiB?"
prospector decide --workspace ID "The actual limit is 32 MiB."
prospector decide --workspace ID "Undo that change."
```

See the [decision guide](docs/DECISIONS.md) for an offline walkthrough, host installation, privacy controls and handoffs. The [shared skill](skills/prospector/SKILL.md) lets your current assistant conduct the conversation and call the same Rust checks. Active experiments are optional and off by default.

In a dedicated Pi chat, [enable background conversation notes](integrations/pi/README.md) with `pi -e ./integrations/pi/index.ts`. Ordinary advice can appear before the local note is saved. Use `/prospector-status` to check the last confirmed revision. Explicit decisions, corrections and checks still wait for confirmation. See the [component study](benchmarks/grill_me_eval/v4/COMPONENTS.md) for measured costs and limitations.

## What gets checked

- [Arithmetic and thresholds](docs/CALCULATIONS.md) keep source quantities, units and coverage visible.
- [Finite comparisons](docs/MENU_INTAKE.md) test complete configurations and show what would change the winning design.
- [Action selection](docs/REASONING.md) can preserve an unresolved owner choice even when the first step is clear.
- [Revisions](docs/DECISIONS.md#revise-a-decision) keep earlier evidence and flag commitments that need another look.

Prospector is a single local Rust binary with an embedded browser interface. The classic graph commands, domain packs and collaborative board remain available.

## How does Prospector compare with `/grill-me`?

Prospector’s clearest advantage was finding the best design under several interacting limits. For example, a polar lab had just **9 feasible designs out of 49,152** after a part was withdrawn. Prospector found the lightest one, the runner-up and the smallest useful increase to each budget.

| Two-turn decisions | Prospector | `/grill-me` | Judge preferred Prospector in both orders |
|---|---:|---:|---:|
| 8 designs with competing budgets and incompatible parts | 40/40 | 10.5/40 | 8 of 8 |
| 8 other problems including scheduling, spectroscopy and forecasting | 40/40 | 38/40 | 6 of 8 |

Each decision had five technical checks. An AI judge scored anonymous answers twice with the order reversed. Scores average those two readings. Independent enumeration also checked all 16 initial and revised design results. Counting only unambiguous optimal design choices, Prospector got 16 of 16 and `/grill-me` got 8.

We deliberately targeted weaknesses from earlier trials. Both workflows used the same model and local briefs in Pi. Prospector had its Rust decision tools. Neither workflow could use a shell, external calculator or subagents. The gap was much smaller on other tasks, including a [previous mixed trial](benchmarks/grill_me_eval/v6/README.md) that tied at 38/40. These tests don’t measure real interviews, long-term revisions or what a coding assistant could do with its own solver.

[Try the prompts without spoilers](benchmarks/grill_me_eval/v7/questions.md) · [Inspect transcripts, scoring and limitations](benchmarks/grill_me_eval/v7/README.md)

To reproduce the scores locally with Python 3.11 or later, run `python -B benchmarks/grill_me_eval/v7/verify.py` from the repository root.

## Repository Structure

```text
prospector/
├── Cargo.toml                                     # Rust workspace (single portable binary)
├── crates/
│   ├── prospector-core/                           # Unified self-contained 3-kernel solver & compilers
│   └── prospector-cli/                            # Local server, tunnel manager, MCP & secondary CLI
├── apps/studio/                                   # Embedded Canvas2D/WebGL + lightweight TS HUD boundary
├── domains/                                       # Declarative starter domain packs (*.toml)
├── schemas/                                       # Canonical JSON Schemas for .prospect graphs & bundles
├── docs/
│   ├── PLAN.md                                    # Phased engineering roadmap
│   ├── ARCHITECTURE.md                            # Graph algebra, 4-tier epistemic scale & turn loop
│   ├── DOMAIN_PLAYBOOKS.md                        # Research, Decks, Introspection, Hardware & Team modes
│   └── adr/
│       ├── 0001-visual-ui-stack.md                # Embedded Canvas2D/TS Studio + Ephemeral Tunnels
│       └── 0002-neurosymbolic-backend-ecosystem.md# Unified Rust Solver Core + Subscription-First LLMs
├── research/                                      # 168 full-text extracted papers + 470-paper catalog
│   ├── CORPUS_INDEX.md
│   ├── LITERATURE_SYNTHESIS.md
│   ├── papers_catalog.json
│   └── texts/                                     # Tracked full-text corpus for agent dogfooding
```

---

## Developer checks

```bash
# Run all unit tests across the unified Rust neuro-symbolic core
cargo test

# List the four starter domain packs
cargo run -p prospector-cli -- domains

# Run a built-in end-to-end demo compiling a Simonian hardware graph to Human & Agent targets
cargo run -p prospector-cli -- demo --target human
cargo run -p prospector-cli -- demo --target agent
```

---

## Documentation Index

- **[Decisions, revisions and host setup](./docs/DECISIONS.md)**
- **[ADR-0003 · Private decision workspaces](./docs/adr/0003-private-decisions.md)**

- **[Engineering & Product Plan (`docs/PLAN.md`)](./docs/PLAN.md)**
- **[System Architecture (`docs/ARCHITECTURE.md`)](./docs/ARCHITECTURE.md)**
- **[Visual Interaction & Active Elicitation (`docs/ELICITATION_DESIGN.md`)](./docs/ELICITATION_DESIGN.md)**
- **[Hierarchical Personal Memory ("The Brain") (`docs/MEMORY_BRAIN.md`)](./docs/MEMORY_BRAIN.md)**
- **[Domain Playbooks (`docs/DOMAIN_PLAYBOOKS.md`)](./docs/DOMAIN_PLAYBOOKS.md)**
- **[Agent & Contributor Guide (`AGENTS.md`)](./AGENTS.md)**
- **[ADR-0001: Visual UI Stack & Ephemeral Tunnels (`docs/adr/0001-visual-ui-stack.md`)](./docs/adr/0001-visual-ui-stack.md)**
- **[ADR-0002: Unified Rust Solver Core & Subscription-First LLMs (`docs/adr/0002-neurosymbolic-backend-ecosystem.md`)](./docs/adr/0002-neurosymbolic-backend-ecosystem.md)**
- **[Literature Synthesis (`research/LITERATURE_SYNTHESIS.md`)](./research/LITERATURE_SYNTHESIS.md)** & **[140-Paper Corpus Index (`research/CORPUS_INDEX.md`)](./research/CORPUS_INDEX.md)**
