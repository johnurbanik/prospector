# Prospector Engineering & Product Plan

## General-purpose decision workflow

The current build extends the original roadmap below. The [decision guide](DECISIONS.md) describes the user experience. [ADR 0003](adr/0003-private-decisions.md) records the architecture.

| Phase | Work | Evidence to retain |
| --- | --- | --- |
| 1 | Evaluation foundation | Frozen briefs, correction controls, independent calculations and blind grading |
| 2 | Shared workspaces | Cross-process resume, atomic failure, stale writes and retry tests |
| 3 | Conversation | Outcome selection, decision loss, investigation and open versus settled owner choices |
| 4 | Verification | One assignment per reported total, 432 resource profiles and 987 limit interventions |
| 5 | Revisions | City, audio and research cases through correction, preview, adoption and undo |
| 6 | Experiments | Default-off execution, approval, cancellation, budgets, stale inputs and unavailable runtime |
| 7 | Studio and chat | Desktop and mobile browser journeys, plus Codex, Claude Code and Pi using the same workspaces |
| 8 | Handoff | Replays, import, compatibility and independent continuation |

Use the [verification record](VERIFICATION.md) to distinguish tested paths from release gates. Keep the classic entry points available. The [five-condition comparison](../benchmarks/grill_me_eval/v3/README.md) requires fresh owner tasks before drawing conclusions about switching tools.

## Original roadmap

This plan turns the 140-paper research synthesis (`research/LITERATURE_SYNTHESIS.md`) and locked architectural ADRs (`docs/adr/0001-visual-ui-stack.md`, `docs/adr/0002-neurosymbolic-backend-ecosystem.md`) into an incremental, dogfoodable build sequence for a **small, portable, open-source single-binary tool**.

---

## Guiding Engineering Invariants

1. **Small, Portable, Local-First Single Binary (`~10–15 MB`):** One Rust binary ships the unified neuro-symbolic solver core, local server, embedded Visual Studio web assets, MCP server, and secondary CLI—zero Python/C++ solver environments, zero cloud database.
2. **Unified Self-Contained Solver Core (`<5 ms` Turn Loop):** One unified `check_sat(assumptions)` constraint store + Dual-Newton Min-KL + Revised Simplex + Bisdorff + STNU/DSM in pure Rust, so cross-domain `QuickXplain` explains conflicts spanning Morphology, Arguments, Budgets, and Schedules in a single pass.
3. **Works With Existing LLM Subscriptions:** First-class **Subscription CLI Bridge** (`claude -p`, `codex exec`, `pi`, `gemini`) and **Native MCP Server** (`prospector mcp`), plus optional direct HTTP API keys. Standard JSON Schema + validate-and-repair—no local open-weights models required.
4. **Ephemeral Tunnel Multiplayer (`prospector share`):** Share `"Grill Us"`, team canvases, and SOKA blind-spot links via `cloudflared` / `ngrok` / `zrok` / Tailscale Funnel scoped capability URLs straight from your local binary.
5. **Continuous Self-Improvement via the 140-Paper Corpus:** Every major subsystem after Phase 1 is specced and stress-tested by dogfooding Prospector against `research/texts/`.

---

## Phase 0 — Research Foundation, Architecture & Rust Core Skeleton (Complete)
- [x] Harvest 470 papers and extract **168 full-text academic papers** (`research/texts/`, `research/CORPUS_INDEX.md`, `research/LITERATURE_SYNTHESIS.md`).
- [x] Lock `ADR-0001` (Embedded Canvas2D/TS Visual Studio + Ephemeral Tunnels) and `ADR-0002` (Unified Self-Contained Rust Solver Core + Subscription-First LLM Bridge).
- [x] Publish declarative starter Domain Packs (`domains/*.toml`) and canonical JSON Schemas (`schemas/`).
- [x] Scaffold compiling, unit-tested Rust Cargo workspace (`crates/prospector-core`, `crates/prospector-cli`) with baseline implementations of:
  - Simonian Bordered Block-Diagonal `ProspectGraph` & 4-Tier `Epistemic` types
  - Ritchey Two-Stage Morphological Cross-Consistency pruning (Feasibility before Normativity)
  - Junker `QuickXplain` preferred minimal conflict finder ($O(k \log(n/k))$)
  - Bisdorff Ordinal Concordant Outranking with Indifference, Preference, and Veto thresholds
  - Dual-Newton Min-KL belief solver with exact dual shadow prices
  - Morris STNU triangular Dynamic Controllability & squeezed-contingency detector
  - Dual `HumanReport` and Simonian-modular `AgentExecutionBundle` compilers + secondary CLI.

---

## Phase 1 — Unified 3-Kernel Rust Solver Core (`crates/prospector-core`)
**Goal:** Complete all three self-contained Rust kernels behind a single `WorkspaceSolver` engine with `<5ms` end-to-end turn latency and zero external solver dependencies.

- [ ] **1.1 Unified Constraint & Feasibility Engine (`CDCL + Linear Bounds`):**
  - Clause-learning finite-domain + linear-interval constraint solver (`check_sat(assumptions)`).
  - Unify Zwicky Morphological brave/cautious propagation, Dung/Pollock defeasible argumentation (`IN`/`OUT`/`UNDEC`), and Global Resource Borders ($\sum c_i x_i \le B$) into the same store.
  - Connect `QuickXplain` & Minimal Correction Subsets (MCS) directly to this unified store for single-pass cross-domain conflict explanations.
- [ ] **1.2 Epistemic & Preference Engine:**
  - Expand Dual-Newton Min-KL solver with soft Huber slacks and automatic shadow-price conflict attribution.
  - Implement compact pure-Rust Revised Simplex LP for Tier-3 Credal `[P_min, P_max]` envelopes and Boutilier Minimax Regret.
  - Implement `BED-LLM` particle filtering, Answer-Space EIG ranking, and `ClarifyGPT`/`MINT` Behavioral Divergence stopping.
- [ ] **1.3 Graph & Temporal Engine:**
  - Tarjan SCC cyclic coupling detection + min-cut Parnas volatility seam partitioning on Simonian DSMs.
  - Full Cairo–Hunsberger–Posenato polynomial STNU Dynamic Controllability propagation + conditional `WAIT` rule extraction.
  - Compact exact Variable Elimination for small Influence Diagrams ($N \le 30$) to score empirical spike Value of Information (VoI).

---

## Phase 2 — Subscription-First LLM Bridge, `/grill-me` Eval Harness, Personal Brain & Local Server
**Goal:** Connect Prospector to users' existing LLM subscriptions, prove measurable superiority over `/grill-me` via TDD benchmarking, add the hierarchical Personal Brain, and serve the local WebSocket/CRDT/MCP daemon.

- [x] **2.1 Subscription CLI Bridge & `/grill-me` Head-to-Head Eval Harness (`benchmarks/grill_me_eval/`):**
  - Subprocess drivers for `claude -p`, `codex exec`, `pi -p`, and `gemini` CLIs + optional direct Anthropic/OpenAI/Gemini/Ollama HTTP client.
  - Standard JSON Schema + 1-step deterministic validate-and-repair compiler turning rough user stickies/answers into valid `ProspectGraph` diffs.
  - Run automated head-to-head evals against a strong `/grill-me` baseline across all 4 starter domains measuring **Possibility Breadth**, **Cross-Domain Conflict Catch Rate**, **Turns to Behavioral Convergence**, and **Held-Out Boundary Scenario Accuracy** (`Mind the Gap`).
- [x] **2.2 Hierarchical Personal Brain (`~/.prospector/brain/`) & Opt-In Transcript Mining:**
  - Ancestor-only scoped TOML/Markdown memory tree (`root` $\to$ `life/*`, `work/*`, `side-projects/*`), full CRUD/move/forget CLI + Studio Brain Explorer, and local-redacted opt-in transcript mining (`claude`, `pi`, `codex`) with a human triage inbox.
- [ ] **2.3 Native MCP Server (`prospector mcp`) & Lightweight Local Corpus Scouts:**
  - Expose `prospect_init`, `prospect_next_probe`, `prospect_answer`, `prospect_check`, and `prospect_compile` over stdio MCP.
  - Embedded BM25/full-text scout over `research/texts/` (168 papers), local workspace files, and optional `paperclip`/web lookup—enforcing the **Scout-First Rule**.
- [ ] **2.4 Local HTTP/WS Server & Ephemeral Tunnel Manager (`prospector share`):**
  - Axum local server serving embedded UI assets, WebSocket + `Loro` CRDT sync, and 1-click ephemeral tunnel spawning (`cloudflared` / `ngrok` / `zrok` / Tailscale Funnel) with scoped capability tokens (`grill-us`, `canvas`, `soka`).

---

## Phase 3 — Embedded Visual Studio v1 (`apps/studio`)
**Goal:** Ship the fast, minimal Canvas2D/WebGL + TypeScript HUD compiled directly into the Rust binary.

- [ ] **3.1 Multilevel Simonian Spatial Canvas (`Sensecape` + `Graphologue`):**
  - 60–120fps pan/semantic-zoom Canvas2D/WebGL viewport showing Simonian Module containers ("one thermometer badge per room"), sparse cross-module Seam arcs, and pinned Global Resource Border bars.
  - Explicit *Possibility Space* $\to$ *Commitment Space* phase toggle.
- [ ] **3.2 Clickable Zwicky Morphological Lab (`Luminate` + `Ritchey`):**
  - Clicking/locking any option triggers `<5ms` Rust brave/cautious propagation, visually distinguishing logical/empirical elimination from normative preference.
- [ ] **3.3 Active Probe & Tension Dock:**
  - One high-EIG card at a time with VoI provenance badge, Expanded Choice (`A / B / RoughlyEqual / DependsOn / DeferToSpike`), Visual Bucket Allocation, `QuickXplain` conflict relaxation cards, and Goldratt Evaporating Clouds.
- [ ] **3.4 Live Tri-View Blueprint Pane:**
  - Synchronized live preview switching between the **Human Domain Report** and the **Modular Agent Execution Bundle** (with 1-click copy/pipe to Deck, Pi, Claude Code, or Codex).

---

## Phase 4 — Domain Compilers & Acid-Test Workflows
- [ ] **4.1 Presentation Decks:** Causal fabula-to-sjuzet check + live **Assertion–Evidence** slide storyboard (Marp / Typst / HTML export) + automatic undercutter-to-backup-slide routing.
- [ ] **4.2 Research Strong-Inference:** Multi-hypothesis elimination matrix, warrant/confounder auditor, `paperclip` + local PDF scout integration, pre-registration export.
- [ ] **4.3 Personal Introspection Vault + SOKA Tunnel:** Private local-only value & stated-vs-revealed map, personal Evaporating Clouds, and ephemeral blinded SOKA 4-question tunnel link for trusted close others.
- [ ] **4.4 Hardware SBCE & STNU Workbench:** Datasheet scout, electrical/mechanical cross-consistency library, live BOM/Power/Mass/Thermal borders, and STNU lead-time visualizer.

---

## Phase 5 — `"Grill Us"` Team Alignment & Offline Dogfooding Eval Harness
- [ ] **5.1 `"Grill Us"` Nominal-Group Tunnel Workflow:** 4-minute independent teammate prospecting over an ephemeral tunnel followed by automated **Graph Diffing** (Shared Bedrock vs. Priority/Veto Clashes vs. Empirical Belief Cruxes).
- [ ] **5.2 Offline Self-Improvement Evaluation Harness (`benchmarks/`):** Measure elicitation turn efficiency (`ClarifyGPT`/`BED-LLM`), Stated–Revealed alignment ($\rho$), and literature grounding against `research/texts/` using subscription/API eval runs—keeping zero ML bloat in the shipped binary.
