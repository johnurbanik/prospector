# Prospector System Architecture

Prospector is a **visual-first neuro-symbolic sensemaking, decision, and specification compiler**. It replaces unstructured whiteboards (Miro/Lucid) and stateless chat interviews (`/grill-me`) with an interactive spatial workspace backed by deterministic formal solvers and active experimental design.

---

## 1. The Core Data Model: Simonian Bordered Block-Diagonal Spec Graph

Reading Herbert Simon's *The Architecture of Complexity* (1962, pp. 472–481), David Parnas's *Decomposing Systems into Modules* (1972), and Philippe Kruchten's *4+1 View Model* (1995) yields a precise structural invariant:

- Pure hierarchical outlines ("a child's face drawing," Simon p. 477) lose sparse cross-branch subpart couplings.
- Pure flat node-link boards (Miro/Lucid) degenerate into incomprehensible spaghetti hairballs (`Graphologue`, UIST 2023).
- Real complex plans and designs have a **Bordered Block-Diagonal Matrix** topology:

```text
          Module A   Module B   Module C  │ Global Resource Borders
        ┌──────────┬──────────┬──────────┬┼─────────────────────────┐
Mod A   │  Dense   │  Sparse  │    0     ││  BOM $, mW, Minutes,    │
        ├──────────┼──────────┼──────────┼┤  Calendar Days,         │
Mod B   │  Seam ε  │  Dense   │  Seam ε  ││  Risk / Sample Budget   │
        ├──────────┼──────────┼──────────┼┤                         │
Mod C   │    0     │  Seam ε  │  Dense   ││                         │
        ├──────────┴──────────┴──────────┼┼─────────────────────────┤
Borders │  Couples across every module   ││  Hard / Elastic Caps    │
        └────────────────────────────────┴┴─────────────────────────┘
```

### Primary Graph Primitives
1. **Workspace Phase (`PossibilitySpace` vs. `CommitmentSpace`):**
   - Grounded in Mohanani, Turhan & Ralph (IEEE TSE 2019): framing early desiderata as rigid `"Requirements"` induces **design fixation** and suppresses originality. Workspaces begin in `PossibilitySpace` (aspirations, dimensions, Set-Based envelopes) and explicitly transition modules into `CommitmentSpace` (locked seam contracts, vetoes, acceptance tests).
2. **`Module` (Parnas Responsibility & Volatility Boundary):**
   - Encapsulates a cohesive sub-assembly or high-volatility "secret" behind an explicit aggregate summary ("one thermometer per room," Simon p. 475).
3. **`Seam` (Off-Diagonal $\epsilon$-Coupling):**
   - Sparse typed interface contracts, cross-consistency constraints, or Goldratt **Tension / Evaporating Cloud** nodes linking two modules.
4. **`ResourceBorder` (Global Conservation Envelope):**
   - Additive or multiplicative budgets spanning all modules (`cost_usd`, `power_mw`, `mass_g`, `talk_minutes`, `sample_size_n`) tracked with credal intervals and elastic vs. hard ceilings.
5. **`MorphologicalField` (Zwicky Box + Two-Stage CCA):**
   - Orthogonal dimensions $D_1 \dots D_k$ with discrete options and pairwise cross-consistency rules partitioned strictly into **Feasibility (`Logical`, `Empirical`)** vs. **Desirability (`Normative`)** (`Ritchey 2006`).
6. **`ArgumentNode` (IBIS + Toulmin + Pollock Defeaters):**
   - `Issue` $\to$ `Position/Claim` $\leftarrow$ `Grounds (Evidence)` + **`Warrant` (Bridge Assumption)**, challenged by **`Rebutter`** (attacks claim) or **`Undercutter`** (attacks warrant).
7. **`TemporalLink` (STNU — Simple Temporal Network with Uncertainty):**
   - Distinguishes **`Requirement`** durations (agent-controlled) from **`Contingent`** durations (Nature/vendor-controlled `[min, max]`, e.g., PCB spin, IRB review, assay run) for polynomial Dynamic Controllability verification (`Morris, Muscettola & Vidal 2001`).
8. **`ScenarioTest` (`Kruchten +1` / `ClarifyGPT` Behavioral Probe):**
   - Concrete boundary cases (`Stimulus -> Context -> Expected Ruling/Outcome`) serving as unit tests for any software or non-software plan.

---

## 2. The 4-Tier Epistemic Scale Hierarchy

Grounded in Wallsten & Budescu (1993, *65% convey verbally / 70% receive numerically*), Campbell & Moore (2026, *visual bucket allocation cures high-stakes overprecision*), and Bisdorff (2004, *ordinal outranking without cardinal weights*):

- **Tier 0 — Crisp / Logical Compatibility:** Boolean / set relationships (`Compatible`, `Incompatible`, `Requires`).
- **Tier 1 — Ordinal & Luce Semi-Order:** Partial rankings ($A \succ_\delta B$, $A \sim_\delta B$ within indifference band, or `Incomparable`) + hard **Veto thresholds**.
- **Tier 2 — Relative Odds & Spohn Surprise Ranks ($\kappa$):** Workhorse uncertainty representation (~80% of probes). Log-odds ratios (`~1x`, `~3x`, `~10x`) and order-of-magnitude surprise ranks $\kappa \in \{0, 1, 2, 3\dots\}$ elicited via visual bucket allocation or expanded pairwise cards.
- **Tier 3 — Calibrated Physical & Credal Envelopes:** Lower/upper probability bands $[P_{\min}, P_{\max}]$ and physical quantiles $[P_{10}, P_{50}, P_{90}]$, anchored first by autonomous **Scout Agents** (datasheets, literature, telemetry, base rates) and adjusted relatively by the human.

### Expanded-Choice Probe Protocol (`Mind the Gap`, Mahajan et al. 2026)
Every comparative probe permits five first-class responses—never forcing binary fabrication:
1. `PreferA` (with optional relative strength: slight / ~3× / ~10× / absolute veto)
2. `PreferB` (with optional relative strength)
3. `RoughlyEqual` (filters weak signal noise; boosts Stated–Revealed $\rho$ from $\sim 0.2 \to 0.7$)
4. `DependsOn` (splits a conditional context branch or surfaces a hidden dimension)
5. `DeferToSpike` (*"I genuinely don't know"* $\to$ compiles into an autonomous Scout query or empirical spike task while preserving both contingent branches!)

---

## 3. Neuro-Symbolic Turn Loop (`<5ms` Unified Rust Spine + Subscription-First LLM Bridge)

```text
User Input (Canvas manipulation, Sticky dump, or Probe Card click)
   │
   ▼
[1. Schema-Constrained Semantic Bridge (Subscription CLI / MCP / Optional HTTP API)]
   │  Translates informal text/edits into typed ProspectGraph diffs via JSON Schema
   │  + 1-step deterministic validate-and-repair (no local models required!)
   ▼
[2. Unified Self-Contained Rust Solver Core (<1–5ms, Zero External Solver Deps)]
   ├─ Kernel 1 (CDCL + Linear Bounds): Brave/Cautious morphology, Dung/Pollock arguments,
   │            Global Resource Borders, & unified cross-domain QuickXplain conflicts
   ├─ Kernel 2 (Epistemic & Preference): Dual-Newton Min-KL (exact conflict shadow prices),
   │            Revised Simplex Credal [P_min, P_max] bounds, Bisdorff Ordinal Outranking,
   │            & BED-LLM Answer-Space EIG
   └─ Kernel 3 (Graph & Temporal): Simonian DSM Tarjan SCCs, Parnas seam cuts,
                STNU Dynamic Controllability wait-rules, & compact Influence Diagram VoI
   │
   ▼
[3. Active Elicitation & Scout Router (BED-LLM + ClarifyGPT + MINT)]
   ├─ Filter hypothesis particle set Θ_cand against full interaction history h_t
   ├─ Check Behavioral Divergence across candidate compiled plans (Stop if unitary!)
   ├─ Route look-up-able unknowns to Async Background Scouts (local corpus, web, repo, paperclip)
   └─ Score human-only cruxes by Answer-Space EIG / CognitiveCost -> stage next Visual Probe Card
```

---

## 4. Dual-Target Compilation (Avoiding System-Prompt Regression)

Mahajan et al. (May 2026) demonstrated that stuffing 16+ elicited preferences/rules into a flat system prompt fails or *regresses* LLM behavioral consistency. Therefore, Prospector compiles locked graphs into two distinct targets:

1. **Human Domain Report (`HumanReport`):**
   - Tailored per domain pack: Strong-Inference Research Protocol, Assertion–Evidence Slide Storyboard (Marp/Typst/HTML/PPTX), Hardware SBCE Architecture & Multi-Budget/STNU Report, or Personal Reflective Equilibrium & SOKA Blind-Spot Map.
2. **Modular Agent Execution Bundle (`AgentExecutionBundle`):**
   - Decomposed along **Simonian seams** so each sub-agent receives *only* its local module scope (`3–5` local constraints + seam interface contract + resource slice), accompanied by **executable `ScenarioTest` acceptance rubrics**, **hard Veto invariants**, and **explicit Spike Tasks** for unresolved `DeferToSpike` nodes.

---

## 5. Local-First Open-Source Storage & Ephemeral Tunnel Multiplayer

- **Local Vault (`.prospect/`):** Plain git-friendly JSON/TOML + Markdown projections paired with a local binary CRDT log (`Loro`) and a lightweight local full-text/BM25 index over `research/texts/` and user documents. Personal introspection vaults remain 100% local and private by default—no cloud database ever stores your data.
- **Ephemeral Tunnel Multiplayer (`prospector share`):** Instead of a hosted SaaS platform, sharing spawns an ephemeral tunnel (`cloudflared`, `ngrok`, `zrok`, or Tailscale Funnel) with a short-lived **scoped capability URL** served directly from the local Rust binary. Guests open the exact same embedded Visual Studio in any browser (zero install) for:
  1. **Async Nominal-Group Divergence (`--mode grill-us`)** (teammates prospect independently for 4 minutes before seeing each other's stickies—eliminating Diehl & Stroebe production blocking and Homma's *illusion of group productivity*),
  2. **Collaborative Spatial Canvas & Graph Diffing (`--mode canvas`)** (separating shared bedrock from value clashes and empirical belief cruxes), and
  3. **SOKA Close-Other Mirror Links (`--mode soka`)** (blinded 4-question browser cards for trusted peers on observable/evaluative personal blind spots).
