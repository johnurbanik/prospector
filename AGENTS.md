# AGENTS.md — Prospector Coding & Orchestration Guide

Welcome to **Prospector**: a small, portable, open-source, visual-first neuro-symbolic workbench for sensemaking, decision-making, and specification compilation.

Read these documents before making architectural changes:
- [`docs/PLAN.md`](./docs/PLAN.md) — Phased roadmap
- [`docs/ARCHITECTURE.md`](./docs/ARCHITECTURE.md) — Simonian graph model, 4-tier epistemic scale, turn loop
- [`docs/ELICITATION_DESIGN.md`](./docs/ELICITATION_DESIGN.md) — Visual interaction grammar & active elicitation engine
- [`docs/adr/0001-visual-ui-stack.md`](./docs/adr/0001-visual-ui-stack.md) — Embedded Canvas2D/TS Visual Studio + Ephemeral Tunnels
- [`docs/adr/0002-neurosymbolic-backend-ecosystem.md`](./docs/adr/0002-neurosymbolic-backend-ecosystem.md) — Unified Rust Solver Core + Subscription-First LLM Layer
- [`research/LITERATURE_SYNTHESIS.md`](./research/LITERATURE_SYNTHESIS.md) & [`research/CORPUS_INDEX.md`](./research/CORPUS_INDEX.md) — 140 tracked full-text papers for grounding & dogfooding

---

## Non-Negotiable Architectural Invariants

1. **Small, Portable, Local-First Open-Source Single Binary:**
   - Prospector is NOT a hosted multi-tenant SaaS platform. Multiplayer (`"Grill Us"`, team canvases, SOKA links) uses **ephemeral tunnels** (`cloudflared` / `ngrok` / `zrok` / Tailscale Funnel) with scoped capability tokens served straight from the local Rust binary.
   - Keep `crates/prospector-core` **zero-external-solver-dependency** (pure Rust, minimal crates like `serde`/`toml`). Never introduce Python, Z3, Clingo, OR-Tools, or multi-hundred-MB native solver dependencies into the core binary.
2. **Unified Self-Contained Solver Core:**
   - All formal reasoning lives behind unified Rust kernels in `crates/prospector-core/src/solvers/` so cross-domain `QuickXplain` explains conflicts across Morphology, Arguments, Resource Borders, and STNU schedules in a single pass (`<5ms`).
3. **Subscription-First LLM Layer (No Local-Model Requirement):**
   - Never require local open-weights models or logit-masking (`outlines`) at runtime.
   - Support users' existing LLM subscriptions first (**CLI subprocess bridge** for `claude`, `codex`, `pi`, `gemini` + **native MCP server**), plus optional direct HTTP APIs using standard JSON Schema + 1-step validate-and-repair.
4. **Visual-First Beyond Multiple-Choice:**
   - The UI (`apps/studio`) is a Canvas2D/WebGL spatial canvas + lightweight TypeScript HUD embedded in the binary. Treat spatial direct manipulation (lasso/brush scatter, clickable Zwicky matrix, visual bucket sculpting, draggable resource borders, priority rails) as primary; expanded-choice probe cards are a non-blocking accelerator.
5. **Research Corpus Discipline:**
   - `research/texts/` (140 full-text `.txt` papers) is intentionally tracked in git for agent grounding and self-improvement loops.
   - `research/pdfs/` is `.gitignore`d (255 MB binary cache) — never force-add PDFs.
   - `legacy/2020-streamlit/` is archived historical reference — do not modify it.

---

## Development & Verification Commands

```bash
# Run all unit & integration tests (must pass with zero warnings)
cargo test

# Lint check (must be clean)
cargo clippy --all-targets

# Verify CLI smoke commands
cargo run -p prospector-cli -- domains
cargo run -p prospector-cli -- demo --target human
cargo run -p prospector-cli -- demo --target agent
```

---

## Multi-Agent Workflow Conventions

- **Fresh Context Window Per New Slice:** Start a **fresh agent session** for each distinct new slice of work (new feature/phase), while allowing follow-up verification rounds on the same PR to stay in the existing reviewer session (`t1cz` already holds the red-team findings).
- **Never edit files from two agents simultaneously in the same worktree** without explicit file ownership partitioning.
- **Orchestrator pattern:** Implementation agents (e.g., Pi + `openrouter/meta/muse-ember-1.1:free` at `max`) implement and run `cargo test` / `cargo clippy`, then message the orchestrator back without committing. A separate fresh review agent (e.g., Claude Code Opus 5.5) performs an adversarial red-team + binary dogfood review before PR creation.
- **Reliable `deck msg send` Callback (Windows / Claude Code subshells):** Claude Code bash subshells may omit `python` and `hc` from `PATH`. Always invoke `deck` with explicit `PATH`:
  ```sh
  PATH="/c/Users/jurbanik/.local/bin:/c/Users/jurbanik/AppData/Local/Programs/herdr-core:/c/Python314:$PATH" deck msg send <target-term> "<summary>" --deliver
  ```
- **Keep PRs focused by phase** (one phase per branch/PR into `master`).
