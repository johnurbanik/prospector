# Prospector Domain Playbooks

All starter domains run on the same underlying **Simonian Spec Graph + Neuro-Symbolic Solver Hub**, parameterized by declarative Domain Packs (`domains/*.toml`) and domain-specific output compilers.

---

## 1. Research (`domains/research.toml`)
*Scientific, biomedical, empirical, and technical ML/systems inquiry.*

- **Theoretical Backbone:** Platt (1964) / Ganusov (2016) *Strong Inference*; Toulmin (1958) Warrants; Pollock (1987) *Undercutting vs. Rebutting Defeaters*; Ritchey (2006) *Morphological Box*; `DoWhy` causal confounder checks.
- **Scout Hooks:** Local 140-paper corpus (`research/texts/` via `LanceDB`), arXiv/OpenAlex, `paperclip` CLI (biomedical literature, trials, NCBI GEO), local datasets/scripts.
- **Active Grill & Canvas Mechanics:**
  - Refuses single-hypothesis confirmation bias: forces at least $H_1, H_2$ (+ null/confounder model $H_0$).
  - Uses `cvc5` abduction + LLM translation to surface unspoken methodological **Warrants** (*"What has to be true about your assay/benchmark for metric M to imply mechanism H1?"*) and probes for **Undercutters**.
  - Builds a **Morphological Experiment Matrix** (`[Dataset/Assay × Control × Intervention × Readout Metric]`) and scores candidate experiments by **Hypothesis Elimination Power** (`BED-LLM` EIG over $\{H_0, H_1, H_2\}$ per dollar/day).
- **Compiled Outputs:**
  - *Human:* Pre-Registration / Strong-Inference Research Protocol, Hypothesis-Elimination Matrix, Statistical Power & Sample-Size Envelope.
  - *Agent:* Literature/data scout tasks, simulation/benchmark runner specs, falsification acceptance gates.

---

## 2. Presentation Decks (`domains/presentation-decks.toml`)
*Keynotes, technical architecture talks, board/fundraising pitches, research seminars.*

- **Theoretical Backbone:** Garner & Alley (2013) *Assertion–Evidence Slide Structure* ($N=110$ comprehension study); Barbara Minto *Pyramid Principle (SCQA)*; Riedl & Young (2010) *IPOCL Narrative Planning (`Fabula -> Sjuzet`)*; Toulmin argumentation.
- **Active Grill & Canvas Mechanics:**
  - **Audience Theory-of-Mind First:** Maps decision-makers in the room, their starting beliefs, incentives, and veto fears, plus the hard **Attention/Time Border** (e.g., `18 minutes`).
  - **Backward Causal-Link Planning:** Works backwards from the desired belief/action shift on the final slide (`Fabula` goal state) to verify every slide sits on an unbroken causal/argumentative chain.
  - **Morphological Framing Explorer:** Explores distinct rhetorical arcs (*Executive Answer-First* vs. *Empirical Mystery* vs. *Status-Quo Complication*) before locking slide sequence (`Sjuzet`).
  - **Automatic Backup-Slide Routing:** Every surfaced `Rebutter` or `Undercutter` objection that doesn't belong in the main time budget compiles directly into a linked **Appendix Q&A Backup Slide**.
- **Compiled Outputs:**
  - *Human:* **Assertion–Evidence Deck Storyboard** (every slide = 1 falsifiable full-sentence Assertion headline + Visual Evidence diagram/chart spec + non-redundant spoken track; exportable to Marp / Typst / HTML / PPTX).
  - *Agent:* Slide visual/chart generation packets with strict non-redundancy & signaling rubrics.

---

## 3. Personal Decisions & Introspection (`domains/personal-introspection.toml`)
*Life/career forks, clarifying personal philosophy & worldview, uncovering blind spots.*

- **Theoretical Backbone:** Keeney (1992) *Value-Focused Thinking*; Rawlsian *Reflective Equilibrium*; Martin / Goldratt *Evaporating Cloud*; Bollich, Johannet & Vazire (2011) *SOKA (Self–Other Knowledge Asymmetry)*; Klein *CTA Critical Decision Method*; Mahajan et al. (2026) *Stated–Revealed Preference Protocol*.
- **Privacy Guarantee:** 100% local-first vault by default; zero cloud sync unless generating an explicit one-off SOKA mirror link.
- **Active Grill & Canvas Mechanics:**
  - **Concrete Dilemmas Over "Why Do I Feel X?":** Avoids Wilson's verbal-rationalization trap by probing concrete episodic memories (CTA) and vivid contextualized dilemmas (*Revealed Preferences*) alongside abstract principles (*Stated Preferences*), highlighting dissonances gently for Reflective Equilibrium.
  - **Value Laddering & Evaporating Clouds:** Ladders upward from narrow binary options ("Job A vs. Job B") to fundamental values to invent dominating third options, and unpacks chronic ambivalence into Goldratt conflict clouds to expose the hidden assumption keeping two core needs in conflict.
  - **Optional SOKA Close-Other Mirror:** For *high-observability or high-evaluativeness* traits where outsiders empirically outperform self-perception, generates an optional 4-question link for a trusted friend/partner and diffs their mental model against yours.
- **Compiled Outputs:**
  - *Human:* Longitudinal Personal Value & Worldview Map, Stated-vs-Revealed Tension Ledger, Decision Pre-Mortem & Tripwire Journal.

---

## 4. Hardware Design Projects (`domains/hardware-design.toml`)
*Embedded systems, mechatronics, sensors, consumer/industrial hardware revs.*

- **Theoretical Backbone:** Sobek, Ward & Liker / Raudberget (2012) *Set-Based Concurrent Engineering (SBCE)*; Simon (1962) *Near-Decomposability & Global Resource Borders*; Parnas (1972) *Volatility Hiding*; Steward/Eppinger *Design Structure Matrices (DSM)*; Ritchey (2006) *GMA*; Morris et al. (2001) *STNU Dynamic Controllability*.
- **Scout Hooks:** Component datasheets/PDFs, Octopart/distributor lead-time & BOM pricing tables, regulatory class checklists (FCC/CE/UL).
- **Active Grill & Canvas Mechanics:**
  - **Subsystem DSM & Seam Isolation:** Clusters electrical, mechanical, RF, power, thermal, and firmware choices; isolates high-volatility components behind defined electrical/mechanical seam budgets.
  - **Set-Based Morphological Pruning (`Clingo` + `Z3`):** Evaluates physical/electrical incompatibilities first (voltage rails, bus pins, peak current, thermal dissipation) while keeping *sets* of candidate components alive rather than picking a premature point-design winner.
  - **Multi-Budget Border Bars:** Live credal rollups for **Unit BOM ($)**, **Average/Peak Power (mW / battery days)**, **Mass/Volume**, and **Thermal margin**.
  - **STNU Lead-Time & Spin Risk Checker:** Distinguishes engineering tasks from contingent vendor/fab/tooling durations (`PCB fab + assembly: [12, 26] days`), flagging uncontrollable deadline squeezes and recommending upfront parallel de-risking (e.g., dual-footprint breakout boards).
- **Compiled Outputs:**
  - *Human:* Hardware System Architecture & Interface Control Doc (ICD), Set-Based Trade Matrix, Multi-Budget Rollup, STNU Critical-Path & Parallel-Prototype Schedule.
  - *Agent:* Subsystem schematic/firmware/CAD checklist packets, datasheet verification spikes, test-jig acceptance scenarios.

---

## 5. Team Brainstorming & Spec Co-Creation (Replacing Miro / Lucid)

- **Step 1 — Async Nominal-Group Divergence (4–6 min per person):** Each teammate interacts with their own local/browser canvas or rapid probe deck *before* seeing others' stickies—preventing synchronous production blocking and HiPPO anchoring (`Diehl & Stroebe 1987`; `Homma et al. 1995`).
- **Step 2 — Morphological Coverage Overlay:** Prospector merges team inputs onto a shared Simonian + Morphological canvas, explicitly illuminating **empty viable regions** nobody explored yet.
- **Step 3 — Seam & Crux Alignment:** Auto-highlights **Shared Bedrock** (skip debating!), **Priority/Veto Clashes** (resolved via Bisdorff ordinal outranking + Evaporating Clouds), and **Empirical Belief Cruxes** (dispatched as 1-click Scout or Spike tasks).
