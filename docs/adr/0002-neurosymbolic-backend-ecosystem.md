# ADR-0002: Neuro-Symbolic Backend Ecosystem & Solver Architecture

- **Status:** Accepted for v0.1 Engine Skeleton
- **Date:** 2026-12-10
- **Context:** In September 2020, Prospector v0 (`legacy/2020-streamlit/`) attempted to combine `ProbLog` + `PySDD` + `Mystic` + `SciPy SLSQP` and hit severe expressiveness and solver-convergence walls. In 2026, our literature review (`research/LITERATURE_SYNTHESIS.md`) requires a backend that seamlessly bridges **LLM semantic compilation & active experimental design (`BED-LLM`, `OPEN`, `ClarifyGPT`)** with **deterministic formal solvers** across logic/morphology, mixed arithmetic budgets, credal/ordinal decision theory, argumentation, and temporal uncertainty.

---

## 1. Core Insight: Python Orchestrating Native C++/Rust Solver Kernels

Writing custom solvers from scratch in pure Rust or TypeScript would either re-implement decades of industrial solver engineering poorly or cut us off from half of the neuro-symbolic ecosystem. Conversely, **modern Python (3.12+, managed via `uv`) sits directly on top of the world's fastest C++ and Rust formal verification, optimization, probabilistic, and LLM libraries**:

- Nearly every heavy numerical/logical call crosses zero-copy or thin C/Rust FFI boundaries into compiled C++ or Rust kernels (`Clingo`, `Z3`, `cvc5`, `OR-Tools`, `Clarabel.rs`, `HiGHS`, `aGrUM`, `rustworkx`, `Loro`/`yrs`, `LanceDB`, `pydantic-core`), completing interactive turns in **`<2ms–15ms`**.
- Simultaneously, Python is the native home of **`DSPy`**, **`Outlines` / `Instructor` / `BAML`**, **`LiteLLM`**, and **`FastMCP`**—essential for our 140-paper dogfooding and self-improvement loops.

---

## 2. The Neuro-Symbolic Solver Routing Matrix

Rather than forcing one hammer (like 2020 `ProbLog`) onto every problem, Prospector routes each aspect of the **Simonian Bordered Block-Diagonal Spec Graph** to its exact mathematical solver:

| Reasoning Layer | Primary Library (Kernel) | Exact Mathematical Role in Prospector | Literature Grounding |
| :--- | :--- | :--- | :--- |
| **1. Morphological Box, SBCE Set Intersection, & Defeasible Argumentation** | **`clingo` (Potassco ASP, C++)** *(+ `clingo-wasm`)* | • **Brave (`--enum-mode=brave`) & Cautious (`--enum-mode=cautious`) consequences** compute all surviving viable options & forced choices across $10^5+$ Zwicky configurations in `<3ms`.<br>• **`ASPARTIX` ASP encodings** compute Dung Grounded/Preferred/Ideal extensions under Pollock **rebutting & undercutting defeaters** (`ASPIC+`). | Ritchey (2006) GMA;<br>Raudberget (2012) SBCE;<br>Pollock (1987); Dung (1995) |
| **2. Mixed Logical + Resource Borders, Preferred Conflicts, & Warrant Abduction** | **`z3-solver` (C++)**<br>**`cvc5` (C++)**<br>**`python-sat` (`PySAT`, C++)**<br>**`ortools` (`CP-SAT`, C++)** | • **`Z3` assumption-tracked assertions + Junker's `QuickXplain` wrapper** find preference-ordered Minimal Conflict Sets across mixed boolean choices and real/integer global budgets ($, mW, mass, minutes, days).<br>• **`PySAT` (`RC2` / `MARCO`)** enumerates Minimal Correction Subsets (relaxations).<br>• **`cvc5.getAbduct()`** performs formal **logical abduction** to surface unspoken **Toulmin Warrants** ($W$ s.t. $\Gamma \land W \models \psi$).<br>• **`CP-SAT`** solves discrete BOM/resource-constrained scheduling optimization in Commitment Phase. | Simon (1962) Bordered Block-Diagonal;<br>Junker (2004) `QuickXplain`;<br>Toulmin (1958) |
| **3. Credal Envelopes, Min-KL Updates, & Ordinal Outranking** | **`cvxpy` + `clarabel` (Rust) + `highs` (C++)** | • **`Clarabel` (Rust interior-point exponential-cone solver)** solves **Min-KL Relative Entropy** $D_{\text{KL}}(p \| q_{\text{outside}}) + \lambda \|D^2 \log p\|_2^2 + \sum w_k \xi_k$ globally in `<3ms`, returning **exact dual shadow prices** to pinpoint conflicting beliefs.<br>• **`HiGHS` LPs** compute lower/upper credal bounds $[P_{\min}, P_{\max}]$ and **Boutilier Minimax Regret**.<br>• **Bisdorff Ordinal Concordant Outranking** evaluates multi-criteria dominance with indifference/preference/veto thresholds ($q_j < p_j < v_j$) using *zero* cardinal weights. | 2020 Prospector redeemed;<br>Campbell & Moore (2026);<br>Bisdorff (2004);<br>Boutilier et al. (2006) |
| **4. Influence Diagrams, Causal Confounders, & Value of Information** | **`pyagrum` (`aGrUM`, C++)**<br>**`dowhy`** *(+ optional `numpyro`/`pyro-ppl`)* | • **`pyAgrum`** solves Multi-Utility **Influence Diagrams (LIMID)**, **Expected Value of Sample Information (EVSI)**, and **Credal Networks (`CredalNet`)**.<br>• **`DoWhy`** checks causal identifiability and flags unmeasured confounders (undercutting defeaters in Research mode). | Howard & Matheson;<br>Ganusov (2016) / Platt (1964) Strong Inference |
| **5. Simonian Decomposition (DSM) & Temporal Uncertainty (STNU / HTN)** | **`rustworkx` (Rust)**<br>**`unified-planning`** | • **`rustworkx`** runs Tarjan SCC (cyclic DSM design clusters), min-cut seam partitioning (Parnas volatility isolation), and **Morris/Cairo-Posenato STNU Dynamic Controllability** triangular reductions (flagging "squeezed" contingent vendor/fab lead times & deriving conditional `wait` rules).<br>• **`unified-planning`** verifies backward HTN goal-regression and `IPOCL`-style causal narrative links. | Simon (1962); Parnas (1972);<br>Morris, Muscettola & Vidal (2001);<br>Riedl & Young (2010) |
| **6. Active Elicitation (`BED-LLM`), Schema Compilation, Scouts, & Self-Improvement** | **`pydantic` v2 (Rust)**<br>**`instructor` / `outlines`**<br>**`litellm`**<br>**`dspy`**<br>**`lancedb` (Rust) + `duckdb`** | • **Schema-constrained NL $\to$ Graph/ASP/SMT compiler** removes Shipman & Marshall's manual formalization tax.<br>• **`BED-LLM` Particle Filter** maintains consistency-filtered hypotheses $\Theta^{\text{cand}}$ and scores candidate probes by **Answer-Space EIG** + **`ClarifyGPT` Behavioral Divergence**.<br>• **`LanceDB` + `DuckDB`** provide local hybrid BM25 + vector search across `research/texts/` and user vaults.<br>• **`DSPy`** optimizes translation/elicitation signatures in automated dogfooding loops. | Choudhury et al. (ICLR 2026) `BED-LLM`;<br>Handa et al. (2024) `OPEN`;<br>Mu et al. (FSE 2024) `ClarifyGPT`;<br>Mahajan et al. (2026) `Mind the Gap` |
| **7. Local-First + Hosted CRDT Sync & Multi-Transport API** | **`loro` / `pycrdt` (Rust)**<br>**`fastapi` + `fastmcp` + `typer`** | • Binary-compatible Rust CRDTs sync `.prospect` workspaces across local disk, Python solver engine, and browser/desktop UIs.<br>• Exposes WebSocket/REST for Studio UI, `typer`/`rich` for secondary CLI, and `FastMCP` for coding/research agents. | Local-first + Hosted Multiplayer |

---

## 3. Modular Dependency Isolation

To keep installation fast, lightweight, and portable across local dev and CI:
- **Core Kernel (`prospector` base):** `pydantic>=2.7`, `typer`, `rich`, `rustworkx`, `tomli`/`tomli-w` — installs in `<2 seconds`, includes pure-Python/Rust-graph implementations of the Spec Graph, 4-Tier Epistemic Algebra, Ritchey 2-Stage Cross-Consistency pruning, Junker `QuickXplain` generic divide-and-conquer driver, Bisdorff Ordinal Concordant Outranking with Vetoes, STNU triangular controllability checks, and Dual Compilers.
- **Layered Solver Extras in `pyproject.toml`:**
  - `prospector[logic]` $\to$ `clingo`, `z3-solver`, `python-sat`, `ortools` (`cvc5` optional)
  - `prospector[probabilistic]` $\to$ `numpy`, `scipy`, `cvxpy`, `clarabel`, `highs`, `pyagrum`
  - `prospector[planning]` $\to$ `unified-planning`
  - `prospector[ai]` $\to$ `litellm`, `instructor`, `dspy`, `lancedb`, `duckdb`
  - `prospector[server]` $\to$ `fastapi`, `uvicorn`, `websockets`, `fastmcp`, `pycrdt`
