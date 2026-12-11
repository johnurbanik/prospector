# Prospector

**A small, portable, open-source neuro-symbolic workbench for visual sensemaking, decision-making, and specification compilation.**

Prospector began in 2020 as an Ought-inspired "Twenty Questions" belief-distribution solver ([`legacy/2020-streamlit/`](./legacy/2020-streamlit/)). Rethought for 2026, it bridges **60+ years of formal decision, design, and planning science** with **existing LLM subscriptions and a unified self-contained Rust solver core**—giving individuals and teams a principled, local-first visual alternative to both unstructured whiteboards (Miro/Lucid) and stateless chat interviews (`/grill-me`).

You start with a fuzzy goal—designing a hardware project, structuring a research study, architecting a high-stakes presentation deck, aligning a team spec, or clarifying a personal life decision. Prospector runs locally on your machine, connects to your existing LLM subscription (via CLI bridge or MCP—no local GPU or extra API key required), externalizes the modular and morphological structure on a spatial canvas, asks only the highest-expected-information-gain questions one card at a time, catches hidden cross-domain contradictions in `<5ms`, and compiles **both a Human Domain Report and a Modular Agent Execution Bundle**. When you want multiplayer (**"Grill Us"**, team canvas, or **SOKA** blind-spot feedback), `prospector share` opens an ephemeral tunnel (`cloudflared` / `ngrok` / `zrok` / Tailscale) with a zero-install browser link—no hosted SaaS database ever holds your data.

---

## Core Design Principles (Grounded in Our 140-Paper Corpus)

1. **Unified Self-Contained Neuro-Symbolic Core (No 2 GB Solver Zoo):** One compact Rust engine (`crates/prospector-core`) unifies discrete/linear constraints + `QuickXplain`, Dual-Newton Min-KL + Credal LP + Bisdorff Ordinal Outranking + `BED-LLM` EIG, and Simonian DSM + STNU Dynamic Controllability—delivering `<5ms` cross-domain conflict explanations in a single portable binary.
2. **Subscription-First LLM Bridge:** Works with users' existing **Claude, ChatGPT/Codex, Gemini, or Pi** subscriptions via CLI subprocess bridge and native MCP server (plus optional direct HTTP APIs), using standard JSON Schema validate-and-repair instead of local-only logit masking.
3. **Simonian Bordered Block-Diagonal Architecture:** Organizes specs into nearly decomposable modules exposing low-dimensional interface summaries ("one thermometer per room"), sparse cross-module tension seams, and global resource conservation borders (*Simon 1962*; *Parnas 1972*; *Kruchten 1995*).
4. **Possibility Space Before Commitment Space:** Keeps early exploration in Set-Based *Ideas/Aspirations* framing (avoiding *requirements fixation*, *Mohanani et al. 2019*) and prunes logical/empirical incompatibilities strictly *before* applying normative preferences (*Ritchey 2006*; *Raudberget 2012 SBCE*).
5. **Relative & Ordinal First, Expanded Choice Always:** Respects the human uncertainty communication paradox (*Wallsten & Budescu 1993*), supports `RoughlyEqual`, `DependsOn`, and `DeferToSpike` (*Mahajan et al. 2026*), cures high-stakes overprecision via visual bucket allocation (*Campbell & Moore 2026*), and avoids fake numerical weights (*Bisdorff 2004*).
6. **Dual-Target Compilation:** Compiles to domain-native **Human Reports** (Assertion–Evidence slide storyboards, Strong-Inference protocols, SBCE hardware ICDs, SOKA reflection maps) *and* **Simonian-Modular Agent Execution Bundles** with concrete acceptance scenarios.

---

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
├── research/                                      # 140 full-text extracted papers + 380-paper catalog
│   ├── CORPUS_INDEX.md
│   ├── LITERATURE_SYNTHESIS.md
│   ├── papers_catalog.json
│   └── texts/                                     # Tracked full-text corpus for agent dogfooding
└── legacy/2020-streamlit/                         # Archived Sept 2020 prototype (`twenty-q-dist`)
```

---

## Quickstart (Rust Core & Secondary CLI)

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

- **[Engineering & Product Plan (`docs/PLAN.md`)](./docs/PLAN.md)**
- **[System Architecture (`docs/ARCHITECTURE.md`)](./docs/ARCHITECTURE.md)**
- **[Visual Interaction & Active Elicitation (`docs/ELICITATION_DESIGN.md`)](./docs/ELICITATION_DESIGN.md)**
- **[Hierarchical Personal Memory ("The Brain") (`docs/MEMORY_BRAIN.md`)](./docs/MEMORY_BRAIN.md)**
- **[Domain Playbooks (`docs/DOMAIN_PLAYBOOKS.md`)](./docs/DOMAIN_PLAYBOOKS.md)**
- **[Agent & Contributor Guide (`AGENTS.md`)](./AGENTS.md)**
- **[ADR-0001: Visual UI Stack & Ephemeral Tunnels (`docs/adr/0001-visual-ui-stack.md`)](./docs/adr/0001-visual-ui-stack.md)**
- **[ADR-0002: Unified Rust Solver Core & Subscription-First LLMs (`docs/adr/0002-neurosymbolic-backend-ecosystem.md`)](./docs/adr/0002-neurosymbolic-backend-ecosystem.md)**
- **[Literature Synthesis (`research/LITERATURE_SYNTHESIS.md`)](./research/LITERATURE_SYNTHESIS.md)** & **[140-Paper Corpus Index (`research/CORPUS_INDEX.md`)](./research/CORPUS_INDEX.md)**
