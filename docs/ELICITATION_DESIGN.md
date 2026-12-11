# Prospector Visual Interaction & Active Elicitation Design

**Principle:** Possibility enumeration and visual sensemaking are ~80% of Prospector's user-perceived value; the unified Rust solver is the ~20% deterministic backbone that keeps the possibility space honest, catches silent cross-domain contradictions in `<5ms`, and prevents multi-turn LLM drift.

Prospector must **never feel like a 20-question quiz or rigid web form**. Multiple-choice cards reduce the human to a passive respondent. Instead, Prospector treats **every spatial manipulation on the canvas** as a high-bandwidth epistemic signal feeding the exact same `ProspectGraph` and `BED-LLM` hypothesis filter.

---

## 1. The Visual Interaction Grammar (8 Modalities Beyond Multiple-Choice)

Grounded in *Sensecape* (UIST '23), *Graphologue* (UIST '23), *Luminate* (CHI '24), *DirectGPT* (CHI '24), *Ritchey* (2006), *Bisdorff* (2004), *Raudberget SBCE* (2012), and *Campbell & Moore* (2026):

### 1.1 Freeform Spatial Dump $\to$ Ghost Crystallization (`Sensecape` + `DirectGPT`)
* **User Action:** Drop rough stickies, notes, PDFs, or screenshots onto an open canvas. Drag related stickies together to form a cluster; draw a line between clusters to link them.
* **System Response:** Behind the glass, the Subscription LLM Bridge proposes **ghost overlays**—grouping clusters into Simonian `Module` frames, labeling `Seam` contracts, or surfacing implied `ResourceBorder` caps. Clicking a ghost accepts it; ignoring it leaves it informal (*Shipman & Marshall 1999*).

### 1.2 2D Possibility Scatter & Frontier Painting (`Luminate` + `SBCE`)
* **User Action:** Plot surviving configurations on a live 2D tradeoff plane (user-selectable axes, e.g., *Unit Cost vs. Field Life*, *Boldness vs. Audience Risk*, *Novelty vs. Time-to-Evidence*).
  * **Lasso** a cluster $\to$ *"Explore deeper here"* (expands local morphological variants).
  * **Cross-out / Erase** a corner $\to$ compiles a hard veto or feasibility bound immediately.
  * **Star / Pin** points $\to$ marks Pareto anchors for downstream comparison.
* **Why It Beats Q&A:** One 2-second lasso stroke conveys more structural preference than 5 sequential binary questions—without premature single-point fixation.

### 1.3 Interactive Zwicky Morphological Lab (Live `<5ms` Ripple Matrix)
* **User Action:** Columns represent orthogonal design dimensions; cells represent concrete archetypes.
  * **Hover** any cell to preview its live ripple across the whole matrix (`<5ms` Rust constraint propagation):
    * *Dark hatch* = **Logically/Empirically impossible** (Ritchey Stage 1).
    * *Soft amber dim* = **Normatively disfavored** (Ritchey Stage 2—still clickable to revisit!).
    * *Solid accent outline* = **Cautiously forced** across all surviving designs.
  * **Click** to lock/unlock a driver; **drag to Veto Zone** to eliminate; click **`+ Wildcard`** to ask the LLM for an orthogonal/contrarian option in *that* column to break fixation (*Mohanani et al. 2019*).

### 1.4 Visual Bucket & Envelope Sculpting (`Campbell & Moore 2026`)
* **User Action:** Never force users to type `0.73` or fake Gaussian parameters.
  * **Bucket Stacking:** Drag visual mass across competing hypotheses or outcomes.
  * **Envelope Handles:** Pull `[P10, P50, P90]` handles along a physical axis (`$`, `mW`, `days`, `N`), pre-anchored by an async Scout's empirical base-rate pin.
* **System Response:** Our pure-Rust Dual-Newton Min-KL solver updates in `<0.2ms`. If two beliefs conflict, the exact **dual shadow prices** glow directly on the clashing buckets so the user sees *which* two assumptions are pulling against each other.

### 1.5 Tactile Resource Border Bars & Tension Springs (`QuickXplain` Made Visual)
* **User Action:** Global `ResourceBorder` budgets (`BOM $`, `Power mW`, `Talk Minutes`, `Calendar Days`) sit pinned along the canvas rim as stacked `[min, max]` interval bars against a draggable ceiling pin.
* **System Response:** Dragging the ceiling pin left immediately triggers unified cross-domain `QuickXplain`. If an overrun occurs, glowing **tension springs** connect the exact 2–3 minimal conflicting modules/decisions—offering 1-click **Minimal Correction Subsets (MCS)**: move the ceiling, swap one cheaper option, or open a Goldratt **Evaporating Cloud** to challenge the underlying assumption.

### 1.6 Priority Rails, Indifference Bands & 4-Zone Card Sorting (`Bisdorff` + `Mind the Gap`)
* **User Action:**
  * **Priority Rail:** Drag criteria onto a vertical rail. Items placed side-by-side share a **Tie / Indifference Band** (zero fake cardinal weights!); items dropped below the red **Veto Line** act as hard dealbreakers.
  * **4-Zone Scenario Sort:** Drag concrete boundary scenarios (`Kruchten +1`) into **`Must Hold` | `Nice to Have` | `Depends on Context` | `Investigate (Spike)`**.
* **System Response:** Dropping a scenario into `Depends on Context` automatically prompts for the missing context variable (discovering a hidden morphological dimension); dropping into `Investigate (Spike)` dispatches an async background Scout or compiles a `SpikeTask`.

### 1.7 Semantic Zoom (Macro Thermometer $\to$ Meso Arguments $\to$ Micro Artifacts)
* **Macro Zoom:** Only Simonian Modules (each showing its single aggregate "thermometer" contract badge), sparse Seam arcs, and DSM cyclic coupling warnings.
* **Meso Zoom:** Modules expand to show Decision nodes, Toulmin Argument chains (`Claim` $\leftarrow$ `Grounds` + glowing unspoken **`Warrant`** bridges + Pollock **`Undercutter`** pins), and STNU contingent timeline bars.
* **Micro Zoom:** Inline editing of domain-native artifacts (Assertion–Evidence slide previews, datasheet excerpts, experiment protocols).

### 1.8 Bidirectional Domain-Native Canvas Surfaces
* **Presentation Decks:** Horizontal Assertion–Evidence slide storyboard where dragging an **Undercutter** pin into the *Backup Slides* tray automatically updates the argument graph and talk-time border.
* **Hardware Design:** Draggable STNU contingent vendor lead-time bars (e.g., *PCB Fab 10–24d*) that visually sprout conditional `WAIT` gates when a downstream task squeezes Nature's window.
* **Research:** Clickable Platt Strong-Inference matrix (*Hypothesis $\times$ Crucial Experiment*) marking which observable outcome falsifies which theory.
* **Personal Introspection:** Toggleable **SOKA Ghost Overlay** showing where a trusted close-other's blinded 4-question mirror diverges from your self-placed Priority Rail.

---

## 2. The Active Elicitation Engine (When the User *Wants* the Next Sharp Question)

Multiple-choice / expanded-choice cards live in a non-blocking **Active Probe Dock**—an accelerator alongside direct canvas manipulation, never a modal cage.

### 2.1 Scout-First Rule
Before staging *any* human probe, Prospector classifies unknowns:
- **Empirical / Lookup Unknowns** (datasheets, prior art, codebase structure, base rates) $\to$ dispatched to async **Background Scouts** (local repo, `research/texts/` corpus, web/`paperclip`).
- **Human-Only Cruxes** (values, risk tolerance, audience intent, unspoken assumptions, 1-way strategic doors) $\to$ eligible for the Active Probe Dock.

### 2.2 Five Typed Epistemic Moves (Scored by `BED-LLM` EIG / Cognitive Cost)
Instead of a generic *"what should I ask next?"* prompt, the Subscription LLM Bridge generates candidate moves across five typed strategies, and the Rust `eig` kernel ranks them by $\text{EIG}_{\text{answer}}(q) / \text{CognitiveCost}(q)$:

1. **Space-Splitter:** Bisects the surviving morphological space or resolves an irreversible 1-way door.
2. **Hidden-Warrant Probe (Toulmin/Pollock):** Surfaces an unspoken assumption linking `Grounds` to `Claim` and asks what breaks if it fails.
3. **Expanded-Choice Tradeoff (`Mind the Gap`):** Contrasts two concrete options/scenarios with all five first-class exits (`PreferA`, `PreferB`, `RoughlyEqual`, `DependsOn`, `DeferToSpike`).
4. **Tension / Evaporating Cloud Probe (triggered by `QuickXplain`):** Presents the minimal irreducible conflict and asks which assumption or ceiling bends.
5. **Behavioral Boundary Scenario (`Kruchten +1` / `ClarifyGPT`):** Presents a concrete edge case where two surviving candidate plans produce *different* actions.

### 2.3 Anti-Anchoring & Visible VoI Provenance
* **1-Way Value/Strategy Doors:** Ban single-option recommendations; show balanced contrasting archetypes.
* **VoI Provenance Pill:** Every probe card displays a 1-line rationale grounded in the solver (e.g., *"Splits 12 surviving designs in half & resolves $30 BOM tail risk"*).
* **Behavioral Divergence Stopper (`ClarifyGPT` / `MINT`):** Stop suggesting probes for a module the moment all surviving hypotheses compile to equivalent plans.

---

## 3. Measuring Elicitation Quality (Headless Eval Harness)

To avoid tuning enumeration and questioning by gut feel, Phase 2 includes an offline evaluation harness (`benchmarks/elicitation_eval/`) using simulated user personas (hidden true values, hidden budgets, hidden blind spots across all 4 starter domains) comparing Prospector against a strong `/grill-me` baseline on:
1. **Possibility Breadth:** Does it surface non-obvious viable configurations before converging, or fixate on the first frame?
2. **Turns to Behavioral Convergence:** Fewer, higher-VoI interactions to reach the right compiled plan.
3. **Stated–Revealed Alignment ($\rho$):** Accuracy of the compiled plan on held-out boundary scenarios (`Mind the Gap`).
4. **Scout Discipline:** Zero wasted human questions on facts discoverable from local files or the corpus.
