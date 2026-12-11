# Prospector Engineering & Product Plan

This plan turns the 140-paper research synthesis (`research/LITERATURE_SYNTHESIS.md`) and architectural ADRs (`docs/adr/`) into an incremental, dogfoodable build sequence.

---

## Guiding Engineering Invariants

1. **Visual-First, Dual-Output, CLI-Secondary:** Primary UX is an interactive spatial canvas + active probe dock that compiles to **(a) a Human Domain Report** and **(b) a Modular Agent Execution Bundle**; the `prospector` CLI & MCP server provide headless automation and secondary consumption.
2. **Sub-20ms Deterministic Turn Spine:** All graph mutations, morphological pruning, conflict explanations, outranking, and STNU checks execute locally in `<20ms`; LLM calls only translate semantics, verbalize EIG-optimal probes, or run async background scouts.
3. **Progressive Formalization (`Shipman & Marshall 1999`):** Users never fill out rigid ontological forms. They jot rough notes, manipulate visual cards/buckets, or click expanded-choice probes; schema-constrained LLMs compile into formal `Clingo`/`Z3`/`CVXPY` structures behind the glass.
4. **Possibility Space Before Commitment Space (`Mohanani et al. 2019`; `Ritchey 2006`):** Keep early exploration in Set-Based *Ideas/Aspirations* framing and prune logical/empirical feasibility *before* applying normative preferences.
5. **Continuous Self-Improvement via the 140-Paper Corpus:** Every major Prospector subsystem after Phase 1 is specced, stress-tested, and refined by running Prospector itself grounded against `research/texts/`.

---

## Phase 0 — Research Foundation, Architecture & Core Skeleton (Current Commit)
- [x] Archive 2020 `twenty-q-dist` prototype cleanly under `legacy/2020-streamlit/`.
- [x] Harvest 380 papers and extract **140 full-text academic papers** (`research/texts/`, `research/CORPUS_INDEX.md`, `research/LITERATURE_SYNTHESIS.md`) spanning all 10 foundational and 2023–2026 neuro-symbolic/HCI tracks.
- [x] Author architectural specifications (`docs/ARCHITECTURE.md`, `docs/DOMAIN_PLAYBOOKS.md`) and ADRs (`0001-visual-ui-stack.md`, `0002-neurosymbolic-backend-ecosystem.md`).
- [x] Publish canonical JSON Schemas (`schemas/`) and declarative starter Domain Packs (`domains/research.toml`, `presentation-decks.toml`, `personal-introspection.toml`, `hardware-design.toml`).
- [x] Scaffold `prospector` Python 3.12+ (`uv`) core package (`src/prospector/`) with working, unit-tested implementations of:
  - Simonian Bordered Block-Diagonal `ProspectGraph` & 4-Tier `EpistemicValue` models
  - Ritchey Two-Stage Morphological Cross-Consistency pruning (Feasibility before Normativity)
  - Junker `QuickXplain` divide-and-conquer preferred minimal conflict finder ($O(k \log(n/k))$)
  - Bisdorff Ordinal Concordant Outranking with Indifference, Preference, and Veto thresholds
  - Morris STNU triangular Dynamic Controllability & squeezed-contingency detector
  - Dual `HumanReport` and Simonian-modular `AgentExecutionBundle` compilers + secondary `prospector` CLI.

---

## Phase 1 — Native C++/Rust Solver Hub Integration (`prospector[logic,probabilistic]`)
**Goal:** Wire industrial C++/Rust solver backends underneath the Phase 0 interfaces with `<15ms` end-to-end turn verification.

- [ ] **1.1 `Clingo` ASP Engine (`src/prospector/solvers/asp.py`):**
  - Encode Zwicky Morphological Fields + SBCE subsystem sets with `--enum-mode=brave` (all viable options) and `--enum-mode=cautious` (forced options).
  - Embed `ASPARTIX` encodings for Dung/Pollock defeasible argumentation (computing surviving claims under rebutting and undercutting defeaters).
- [ ] **1.2 `Z3` (+ optional `cvc5`) Mixed Budget & Abduction Engine (`src/prospector/solvers/smt.py`):**
  - Connect `QuickXplain` driver to incremental `z3.Solver` assumption literals across mixed boolean choices and real/integer `ResourceBorder` sums (BOM $, mW, mass, minutes, days).
  - Add optional `cvc5.getAbduct()` hook to synthesize candidate unspoken Toulmin Warrants when `Grounds` do not entail `Claim`.
- [ ] **1.3 `CVXPY` + `Clarabel` + `HiGHS` Credal & Min-KL Engine (`src/prospector/solvers/credal.py`):**
  - Redeem 2020 Prospector's PDF solver: exponential-cone Min-KL $D_{\text{KL}}(p \| q_{\text{outside}})$ + log-density smoothness + Huber slacks with exact dual shadow-price conflict attribution.
  - Fast `HiGHS` linear programs for credal `[P_min, P_max]` envelopes and Boutilier Minimax Regret stopping checks.
- [ ] **1.4 `rustworkx` DSM & Full STNU Engine (`src/prospector/solvers/graph_stnu.py`):**
  - Tarjan SCC cyclic cluster detection + min-cut Parnas volatility seam suggestions.
  - Full Cairo–Hunsberger–Posenato polynomial STNU Dynamic Controllability propagation + conditional `wait` rule extraction.

---

## Phase 2 — Neuro-Symbolic Bridge, `BED-LLM` Scheduler & Corpus Scouts (`prospector[ai,server]`)
**Goal:** Remove all manual formalization friction and outperform stateless `/grill-me` by >2× on multi-turn information efficiency.

- [ ] **2.1 Progressive-Formalization Semantic Compiler:**
  - Schema-constrained (`Pydantic v2` + `Instructor`/`Outlines`) translator turning freeform canvas stickies, document drops, and natural-language answers into graph diffs + `Clingo`/`Z3` constraints.
- [ ] **2.2 `BED-LLM` Particle Filter & Answer-Space EIG Scheduler:**
  - Maintain explicit consistency-filtered hypothesis set $\Theta^{\text{cand}}$ across turns (`Choudhury et al., ICLR 2026`).
  - Rank candidate probes by $\text{EIG}_{\text{answer}}(q) / \text{CognitiveCost}(q)$ with anti-anchoring modality selection (ban single-answer recommendations on 1-way value/strategy doors; require expanded choices `A / B / RoughlyEqual / DependsOn / DeferToSpike`).
  - Implement `ClarifyGPT` / `MINT` **Behavioral Divergence Stopper**: halt questioning on a module once all surviving $\theta \in \Theta^{\text{cand}}$ induce equivalent compiled plans.
- [ ] **2.3 Async Scout Framework & Local Corpus Index:**
  - Embed `LanceDB` + `DuckDB` hybrid search over `research/texts/` (our 140 full-text papers), local repo/vault files, web search, and `paperclip` CLI.
  - Enforce **Scout-First Rule**: any empirical unknown resolvable by a scout is dispatched asynchronously in the background rather than asked to the human.
- [ ] **2.4 Local Daemon, WebSocket/CRDT Sync (`pycrdt`/`Loro`), & `FastMCP` Server:**
  - Expose live graph state + solver diagnostics over WebSockets for the Visual Studio and MCP tools (`prospect_init`, `prospect_next_probe`, `prospect_answer`, `prospect_compile`) for coding/research agents.

---

## Phase 3 — Visual Studio v1 (`apps/studio`)
**Goal:** Finalize ADR-0001 UI sign-off (default recommendation: **Canvas2D/WebGL spatial viewport + TypeScript/React HUD + Tauri v2 Desktop & Hosted Web**) and ship the core visual loop.

- [ ] **3.1 Multilevel Simonian Spatial Canvas (`Sensecape` + `Graphologue`):**
  - Smooth 60–120fps pan/semantic-zoom viewport showing Simonian Module containers ("one aggregate thermometer badge per module"), sparse cross-module Seam arcs, and pinned Global Resource Border bars.
  - Explicit visual phase toggle: *Possibility Space* (divergent/set-based styling) $\to$ *Commitment Space* (locked contracts & checks).
- [ ] **3.2 Clickable Zwicky Morphological Lab (`Luminate` + `Ritchey`):**
  - Interactive dimensional matrix where clicking/locking any option runs `<5ms` `Clingo` brave/cautious propagation, greying out logically/empirically incompatible cells separately from normatively disfavored cells.
- [ ] **3.3 Active Probe & Tension Dock:**
  - One high-EIG card at a time with VoI provenance badge (*"Why ask this? Unlocks 3 downstream nodes & shifts BOM P90 by $18"*).
  - Native widgets for: Expanded Choice (`A / B / Equal / Depends / Spike`), Visual Bucket Allocation (drag mass across competing buckets—no raw `0.73` typing!), `QuickXplain` conflict relaxation sliders, and Goldratt Evaporating Cloud assumption cards.
- [ ] **3.4 Live Tri-View Blueprint Pane:**
  - Real-time synchronized preview toggling between the **Human Domain Report** (e.g., live Assertion–Evidence slide storyboard) and the **Modular Agent Execution Bundle** (with 1-click pipe to Deck / Pi / Claude Code / Codex).

---

## Phase 4 — Domain Compilers & Acid-Test Workflows
**Goal:** Ship polished end-to-end compilers and visual widgets for the four starter domains.

- [ ] **4.1 Presentation Deck Compiler:** Fabula-to-Sjuzet causal checker + live **Assertion–Evidence** slide renderer (Marp / Typst / HTML / PPTX export) + automatic undercutter-to-backup-slide routing.
- [ ] **4.2 Research Strong-Inference Workbench:** Multi-hypothesis elimination matrix, `cvc5`/LLM warrant & confounder auditor, `paperclip` + local PDF scout integration, pre-registration & power-envelope export.
- [ ] **4.3 Personal Introspection Private Vault + SOKA Mirror:** Longitudinal local-only value & stated-vs-revealed tension map, Evaporating Cloud builder for personal dilemmas, and optional 1-off encrypted SOKA 4-question link generator for trusted close others.
- [ ] **4.4 Hardware SBCE & STNU Workbench:** Datasheet ingestion scout, electrical/mechanical cross-consistency library, live BOM/Power/Mass/Thermal border bars, and STNU contingent lead-time schedule visualizer.

---

## Phase 5 — Hosted Multiplayer (`"Grill Us"`) & `DSPy` Self-Improvement Loops
**Goal:** Replace synchronous Miro/Lucid groupthink for teams and close the autonomous self-improvement loop.

- [ ] **5.1 Hosted CRDT Relay & `"Grill Us"` Alignment Workflow:**
  - Shareable zero-install URLs running 4-minute independent nominal-group divergence sessions per teammate, followed by automated **Graph Diffing** (Shared Bedrock vs. Priority/Veto Clashes vs. Empirical Belief Cruxes) on the shared spatial canvas.
- [ ] **5.2 `DSPy` + 140-Paper Dogfooding Self-Improvement Loop:**
  - Build an automated evaluation harness (`benchmarks/elicitation_eval/`) measuring:
    1. Question efficiency (turns to collapse behavioral divergence, `ClarifyGPT`/`BED-LLM`),
    2. Stated–Revealed alignment ($\rho$ under simulated & human holdout dilemmas, `Mind the Gap`),
    3. Solver translation fidelity (zero invalid `Clingo`/`Z3` AST emissions), and
    4. Literature audit score (grounding design decisions against `research/texts/`).
  - Use `DSPy` (`MIPROv2`/`GEPA`) + Prospector's own Agent Execution Bundles to iteratively optimize Prospector's probe synthesis and semantic compilation modules.
