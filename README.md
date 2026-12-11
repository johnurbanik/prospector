# Prospector

**Think through hard problems visually—then turn them into plans humans and AI agents can actually execute.**

Prospector is a small, portable, local-first open-source workbench for anyone trying to turn a fuzzy goal into a solid plan: designing a hardware project, structuring a research study, building a high-stakes presentation deck, aligning a team spec, or working through a big personal decision.

It runs locally on your machine using your **existing AI subscriptions** (Claude, ChatGPT/Codex, Gemini, or Pi—no cloud platform or extra API billing required), and opens a temporary browser link whenever you want teammates or a trusted friend to weigh in.

---

## Why Prospector Works Better Than `/grill-me` (or a Blank Whiteboard)

If you've ever used a `/grill-me` chat prompt to plan a project—or stared at a messy Miro board—you've probably hit the same walls. Here is how Prospector fixes them:

1. **You see the whole board, not a scrolling wall of chat:** In a long AI chat, your decisions, budgets, and tradeoffs get buried 30 messages up. Prospector puts your options, constraints, and tensions on a visual canvas where you can **click, drag, lasso, and cross out ideas directly**—not just answer a 20-question quiz.
2. **It widens your options *before* locking you in:** Standard AI chats latch onto the first plausible idea and drill down inside that box. Prospector maps out genuinely distinct approaches upfront (including unconventional wildcards) and keeps what's *physically possible* separate from what you *currently prefer*.
3. **Fewer, sharper questions—and no forced false choices:** Every question explains *why* it matters right now and always lets you say **"roughly equal," "it depends on X,"** or **"I don't know—go investigate."** Prospector looks up factual details itself rather than quizzing you, and automatically stops asking once remaining details stop changing the plan.
4. **It catches silent contradictions across your plan:** Humans and LLMs alike lose track when a choice made early on quietly breaks your budget, timeline, or an unspoken assumption later. Prospector's built-in reasoning engine spots the exact 2–3 things colliding and shows you the smallest change that resolves the clash.
5. **It outputs two clean artifacts, not one messy chat summary:**
   - **For humans:** A crisp, domain-native blueprint (an Assertion–Evidence slide storyboard, a falsification-driven research protocol, a hardware BOM/schedule spec, or a personal decision map).
   - **For AI agents:** A cleanly partitioned, modular execution bundle with concrete edge-case acceptance tests—ready to hand straight to Claude Code, Codex, or Pi.
6. **Private by default, multiplayer in one click:** Your files and optional personal memory stay in plain text on your own disk. When you want team alignment or outside feedback, `prospector share` opens an ephemeral tunnel (`cloudflared` / `ngrok` / `zrok` / Tailscale) with a zero-install browser link that disappears when you close the session.

---

## Under the Hood (For Engineers & Researchers)

- **Small, Single Portable Rust Binary:** Self-contained pure-Rust constraint, optimization, and temporal reasoning kernels (`crates/prospector-core`)—no multi-gigabyte Python/C++ solver setup.
- **Subscription-First AI Bridge:** Connects to your authenticated local CLIs (`claude`, `codex`, `pi`, `gemini`) or runs as an MCP server, with optional direct HTTP APIs.
- **Research-Grounded:** Built on a tracked corpus of **168 full-text papers** across decision analysis, morphological design, visual sensemaking, active elicitation, and systems architecture ([`research/LITERATURE_SYNTHESIS.md`](./research/LITERATURE_SYNTHESIS.md)).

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
├── research/                                      # 168 full-text extracted papers + 470-paper catalog
│   ├── CORPUS_INDEX.md
│   ├── LITERATURE_SYNTHESIS.md
│   ├── papers_catalog.json
│   └── texts/                                     # Tracked full-text corpus for agent dogfooding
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
