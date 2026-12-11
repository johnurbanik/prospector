# ADR-0002: Unified Self-Contained Rust Solver Core & Subscription-First LLM Layer

- **Status:** Accepted
- **Date:** 2026-04-12
- **Context:** Prospector must be a **very small, fast, portable open-source local install** (`~10–15 MB` single binary, zero Python/C++ environment setup) that works directly with **users' existing LLM subscriptions** (Claude, ChatGPT/Codex, Gemini, Pi) rather than requiring local open-weights models or extra API billing.

---

## Decision

1. **Unified Self-Contained Rust Solver Core (`crates/prospector-core`):** Instead of bundling a 1.5–2.5 GB Python/C++ zoo of 10 disconnected solvers (`clingo`, `z3`, `cvc5`, `ortools`, `cvxpy`, `pyagrum`, `dowhy`, `lancedb`, `dspy`), we implement **one unified, cleanly layered neuro-symbolic engine directly in Rust** tailored to human-scale specification and decision problems.
2. **Subscription-First LLM Bridge (Zero Local-Model Requirement):** Prospector connects to LLMs via:
   - **Subscription CLI Bridge:** Pipe compact JSON-Schema prompts directly to the user's authenticated local CLI (`claude -p`, `codex exec`, `pi`, `gemini`).
   - **Native MCP Server (`prospector mcp`):** Let Claude Desktop, Claude Code, Pi, Codex, or Cursor drive scouts and elicitation while Prospector provides the live visual studio and deterministic solver.
   - **Optional Direct HTTP APIs:** Lightweight built-in HTTP client for users who prefer Anthropic, OpenAI, Gemini, OpenRouter, or Ollama keys.
3. **Standard JSON Schema + Validate-and-Repair:** Replace local-only logit masking (`outlines`) and Python wrappers (`instructor`) with standard JSON Schema structured outputs + a compact built-in validate-and-repair loop against Prospector's canonical schemas.

---

## Why One Unified Rust Core Beats a 10-Solver Zoo

| Dimension | 10-Solver Python/C++ Zoo | Unified Self-Contained Rust Core (Chosen) |
| :--- | :--- | :--- |
| **Install Footprint** | ~1.5–2.5 GB wheels + Python runtime + OS-specific C++ builds | **~10–15 MB single portable binary** (Windows/macOS/Linux, zero runtime deps) |
| **Cross-Domain Conflicts (`QuickXplain`)** | Fractured across `clingo`, `z3`, and `rustworkx`—cannot explain a conflict spanning Morphology + BOM Budget + Schedule in one pass | **One unified `check_sat(assumptions)` constraint store**—`QuickXplain` natively explains conflicts crossing Morphology, Arguments, Resource Borders, and STNU deadlines |
| **Human-Scale Latency** | Translation overhead across 5 ASTs + Python startup (~1–2s) | **`<1–5 ms` per turn**; binary boots in `<20 ms` |
| **WASM / Browser Portability** | Impossible for `z3`/`ortools`/`pyagrum` | `prospector-core` compiles cleanly to both native and WASM |

---

## The Three Unified Algebraic Kernels (Implemented in Rust)

Human-scale sensemaking graphs (3–15 Simonian modules, 5–25 decision dimensions, 2–8 resource borders, 10–80 arguments, 5–40 STNU milestones, 50–1,000 belief particles) collapse cleanly into **three self-contained Rust kernels**:

### Kernel 1: Unified Constraint & Feasibility Core (`CDCL + Linear Bounds + Difference Constraints`)
* **Unifies:**
  * Zwicky Morphological Box & Toyota SBCE feasibility-first (`brave` / `cautious`) pruning (*Ritchey 2006*; *Raudberget 2012*).
  * Dung / Pollock defeasible argumentation (`IN` / `OUT` / `UNDEC` clauses for claims, warrants, rebutters, and undercutters).
  * Global additive Resource Borders ($\sum c_i x_i \le B$ for BOM `$`, power `mW`, mass `g`, slide time `min`, budget).
  * **Unified `QuickXplain`** (*Junker 2004*) & Minimal Correction Subsets (MCS) over assumption-tracked constraints.
  * **Toulmin Warrant Abduction:** LLM proposes candidate missing warrants; Kernel 1 verifies entailment and minimizes them deterministically.

### Kernel 2: Epistemic & Preference Core
* **Dual-Newton Min-KL / MaxEnt Updating (~80 lines):** Solves discrete Min-KL $D_{\text{KL}}(p \| q_{\text{outside}})$ subject to user quantile/moment constraints via unconstrained Fenchel dual damped Newton in `<0.2 ms`—returning **exact dual shadow prices** that pinpoint conflicting beliefs.
* **Small Revised Simplex LP (~250 lines):** Computes Tier-3 **Credal `[P_min, P_max]` envelopes** and **Boutilier Minimax Regret** without external C++ LP libraries.
* **Bisdorff (2004) Ordinal Concordant Outranking (~60 lines):** Exact polyhedral extreme-point check over ordinal priority ranks with indifference ($q$), preference ($p$), and hard veto ($v$) thresholds—zero fake numerical weights.
* **`BED-LLM` Answer-Space EIG & Behavioral Stopping (~60 lines):** Computes $H(A) - \mathbb{E}[H(A|H)]$ over the consistency-filtered hypothesis set and halts probing when candidate plans stop diverging behaviorally.

### Kernel 3: Graph & Temporal Core
* **Simonian DSM Partitioner:** Tarjan Strongly Connected Components (detecting hidden cyclic coupling) and min-cut seam extraction (*Simon 1962*; *Parnas 1972*).
* **STNU Dynamic Controllability:** Morris (2001) / RUL2018 edge-relaxation rules distinguishing controllable `Requirement` links from Nature-controlled `Contingent` links, catching squeezed schedules and deriving conditional `WAIT` execution rules.
* **Small Influence Diagram / Value of Information (VoI):** Exact variable elimination over compact chance/decision/utility DAGs ($N \le 30$) to tell users which spike experiment has the highest VoI.

---

## Optional Escape Hatch (Zero Penalty to Default Install)

All kernels sit behind a clean internal `FeasibilityOracle` trait. If a power user ever loads an industrial 10,000-variable hardware BOM, an **optional external solver plugin** (invoking `z3`/`clingo`/`ortools` over subprocess JSON/MCP) can attach without ever bloating the default open-source install. Likewise, offline prompt optimization harnesses live strictly in dev tooling, never inside the shipped binary.
