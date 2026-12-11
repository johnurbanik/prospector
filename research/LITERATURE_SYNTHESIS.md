# Literature Synthesis for Prospector (2026 Redesign)

Grounded in the local corpus (`research/CORPUS_INDEX.md`: **140 full-text extracted PDFs** in `research/texts/` and `research/pdfs/`, plus **380 cataloged works** in `research/papers_catalog.json` across 10 tracks).

---

## 1. Non-Obvious Empirical & Mathematical Findings That Reshape the Design

### A. Active Elicitation & Multi-Turn Questioning with LLMs
- **In-Context LLM Belief Updating Breaks Over Multi-Turn Elicitation (`BED-LLM`, Choudhury et al., ICLR 2026 — `research/texts/2025_choudhury_bed_llm_intelligent_information_gathering_with_llms_and.txt`):**
  - Relying on raw LLM context $p_{\text{LLM}}(\theta; h_{t-1})$ (as `/grill-me` does) systematically degrades as history $h_{t-1}$ grows: frontier LLMs sample hypotheses *incompatible* with earlier answers and suffer *premature mode collapse*.
  - Furthermore, in LLMs $p_{\text{LLM}}(\theta)p_{\text{LLM}}(y;[\theta,x]) \neq p_{\text{LLM}}(y;x)p_{\text{LLM}}(\theta;[x,y])$.
  - **Fix:** Maintain an explicit external hypothesis/particle set $\Theta^{\text{cand}}$, filter out hypotheses incompatible with $h_{t-1}$ at every turn, retain surviving hypotheses across turns, and compute Expected Information Gain (EIG) in *answer space*: $H[\hat{p}(y;[h_{t-1},x])] - \frac{1}{N}\sum_n H[p_{\text{LLM}}(y;[\theta_n,x])]$. Across 20-Questions & preference tasks, this yields a **+37.4 percentage point** gain (more than doubling success in over half of tasks).
- **Neuro-Symbolic Feature + BOED Split (`OPEN`, Handa et al., 2024 — `research/texts/2024_handa_bayesian_preference_elicitation_with_language_models.txt`; `GATE`, Li et al., ICLR 2024 — `research/texts/2023_li_eliciting_human_preferences_with_language_models.txt`):**
  - LLMs excel at *proposing relevant domain features/dimensions* $\phi(x)$, *synthesizing boundary edge cases*, and *verbalizing queries*, while a deterministic Bayesian/Bradley-Terry solver should track weights and select highest-EIG queries.
- **When to Ask vs. When to Stop (`ClarifyGPT`, Mu et al., FSE 2024 — `research/texts/2024_mu_clarifygpt.txt`; `MINT`, Fang et al., 2026 — `research/texts/2026_fang_mint_minimal_information_neuro_symbolic_tree_for_object.txt`):**
  - Asking clarifying questions on unambiguous specs harms UX and degrades output (`GPT-Engineer` failure mode).
  - **Behavioral Divergence Test:** Sample $n$ candidate interpretations/plans and test them against concrete scenarios; only ask a question when candidate interpretations produce *divergent downstream observable outcomes* (`MINT`: stop expanding a knowledge-gap branch once remaining uncertainty has unitary impact on optimal action).
- **Indeterminacy & The Failure of Flat System-Prompt Steering (`Mind the Gap`, Mahajan et al., May 2026 — `research/texts/2026_mahajan_mind_the_gap_how_elicitation_protocols_shape_the_stated.txt`):**
  - Forced binary A/B choices fabricate fake preferences, yielding low Stated-vs-Revealed preference correlation ($\rho \approx 0.2$). Adding explicit **`Equal Preference` / `Depends`** options during stated elicitation jumps correlation to **$\rho \approx 0.7$**.
  - **Crucial for Piping Specs to Agents:** Injecting a flat list of 16 elicited values into a model's system prompt fails or *regresses* behavioral alignment (including on Claude models). Agent-consumable specs must therefore be compiled into **modular sub-specs + concrete behavioral acceptance scenarios/tests + hard veto constraints**, not long prose prompts.

---

### B. Calibrated vs. Relative Probabilities & Multicriteria Choice
- **The Uncertainty Communication Paradox (`Wallsten, Budescu, Zwick & Kemp 1993` — `research/texts/1993_wallsten_preferences_and_reasons_for_communicating_probabilistic.txt`):**
  - Across $N=442$ respondents, **65% prefer to *convey* their uncertainty verbally/qualitatively**, while **70% prefer to *receive* uncertainty numerically**. People switch to numbers only when stakes are high *and* data warrants precision (*"as precise as possible, no more precise than warranted"*).
- **Durability of Overprecision & Why Partition Allocation Beats Confidence Intervals (`Campbell & Moore 2026` — `research/texts/2023_soll_overconfidence_probability_distributions.txt`):**
  - Even under $1M cash stakes and high-stakes exams ($N=1,567$), humans remain severely overprecise (80–94% confidence vs. 66–84% accuracy). Confidence intervals (`[P10, P90]`) fail due to anchoring on a best guess, whereas **visual allocation across mutually exclusive competing possibilities (histogram/bucket allocation)** forces explicit consideration of alternative outcomes and substantially improves calibration.
- **Ordinal Concordant Outranking with Veto Thresholds (`Bisdorff 2004` — `research/texts/2004_bisdorff_concordant_outranking_with_multiple_criteria_of_ordinal.txt`):**
  - Exact cardinal criterion weights are cognitively unnatural and brittle to elicit. Extending Roy's ELECTRE outranking to **purely ordinal criterion significance + indifference/preference/veto thresholds ($q_j < p_j < v_j$)** yields a 3-valued truth logic (`true`, `false`, `undetermined/incomparable`) via distributional dominance—requiring *zero* fake numerical weights while preserving hard vetoes and genuine incomparability.

---

### C. Visual Sensemaking, Framing Effects, & Team Brainstorming (Post-Miro)
- **Visual Externalization of Dimensions Prevents Premature Fixation (`Luminate`, Suh et al., CHI 2024 — `research/texts/2024_suh_luminate.txt`):**
  - Even domain experts struggle to recall the orthogonal dimensions of their own problem space unassisted. Prompting an LLM to extract explicit dimensions/attributes *before* generating artifacts—and letting users pan/arrange on a 1D/2D dimensional canvas—prevents premature convergence.
- **Multilevel Abstraction & Tri-View Synchronization (`Sensecape`, Suh et al., UIST 2023 — `research/texts/2023_suh_sensecape.txt`; `Graphologue`, Jiang et al., UIST 2023 — `research/texts/2023_jiang_graphologue.txt`):**
  - Linear chat breaks the Russell et al. *Foraging $\leftrightarrow$ Sensemaking* loop. Effective visual LLM systems synchronize **Canvas/Diagram + Hierarchy/Outline + Grounded Text**, with semantic zoom and salience filtering so node-link views never degrade into hairballs.
- **Premature "Requirements" Framing Hurts Originality (`Mohanani, Turhan & Ralph, IEEE TSE 2019` — `research/texts/2019_mohanani_requirements_framing_affects_design_creativity.txt`):**
  - In two randomized controlled experiments ($N=42, N=34$), framing identical desiderata as formal **"Requirements"** or **"Prioritized Requirements"** increased practicality but **significantly reduced design originality** compared to framing them as **"Ideas/Desiderata"**.
  - **Design Rule:** Keep early canvas exploration in a lightweight *Ideas / Possibility Set* frame before transitioning into locked *Spec / Commitment* framing.
- **Separating Feasibility from Desirability in Morphological Fields (`Ritchey 2006` — `research/texts/2006_ritchey_morphological_analysis.txt`):**
  - Cross-Consistency Assessment (CCA) uses $O(k^2)$ pairwise checks to prune $10^5+$ combinatorial configurations into an interactive visual inference lab. **Crucial rule:** Evaluate *Logical* and *Empirical* consistency first, strictly excluding *Normative (preference)* judgments during initial pruning so viable unexpected designs aren't hidden prematurely.
- **The Illusion of Group Productivity in Synchronous Brainstorming (`Homma et al. 1995` / `Diehl & Stroebe 1987, 1991` — `research/texts/1995_homma_the_effects_of_misperception_of_performance_in_brainsto.txt`):**
  - Synchronous groups produce ~50% fewer ideas than nominal (async individual-first) groups due to production blocking and evaluation apprehension, yet **rate their own performance higher** ("illusion of group productivity") unless shown an explicit external coverage standard.

---

### D. Architecture of Complexity, Constraints, Temporal Uncertainty, & Domain Compilers
- **Simon (1962) *The Architecture of Complexity* (`research/texts/simon_1962_architecture_of_complexity.txt`):**
  1. **Clicking Safe / Local Stability Cues (p. 472):** Intermediate verifiable sub-assemblies collapse search from $100^{10}$ to $10 \times 50$.
  2. **Bordered Block-Diagonal Structure (pp. 474–475):** Nearly decomposable rooms interact only via low-dimensional aggregate summaries ("one thermometer per room"), *plus* global shared resource/consumption subsystems (budget, power, slide time) touching all blocks.
  3. **Outlines Drop Off-Diagonal $\epsilon$-Links (p. 477):** Hierarchical outlines lose cross-branch subpart interactions ("child's face drawing vs. trained artist"). Visual specs must pair hierarchy with sparse off-diagonal coupling links.
  4. **State Descriptions (Blueprints/Tests) $\leftrightarrow$ Process Descriptions (Recipes/Plans) (pp. 479–481):** Problem solving is continual translation between State and Process descriptions, often expressed most economically as differential operators on a known precedent.
- **Information Hiding by Decision Volatility (`Parnas 1972` — `research/texts/1972_parnas_decomposing_systems_into_modules.txt`) & Concurrent Views Bound by Scenarios (`Kruchten 1995` — `research/texts/1995_kruchten_the_4_1_view_model_of_architecture.txt`):**
  - Never decompose specs by chronological steps first; decompose to **encapsulate volatile/uncertain decisions behind stable interfaces**, and bind structural/process/resource views together with concrete `+1` scenarios (and ATAM sensitivity/tradeoff points, `2000_kazman_atam.txt`).
- **Set-Based Concurrent Engineering for Hardware (`Raudberget 2012` — `research/texts/2012_raudberget_industrial_experiences_of_set_based_concurrent_engineer.txt`):**
  - Traditional point-based decision matrices prematurely select risky technologies on paper scores; SBCE (*Map design space $\to$ Integrate by intersection of subsystem feasibility envelopes $\to$ Establish feasibility before commitment*) improves cost, innovation, and physical parameter mastery.
- **Preferred Conflict Explanations without Cardinal Weights (`QuickXplain`, Junker AAAI 2004 — `research/texts/2004_junker_quickxplain.txt`):**
  - Separates immutable background $B$ from relaxable user requirements $C$ ordered only by a partial order $\prec$, finding preferred minimal conflicts (each a single strongly connected component) in $O(k \log(n/k))$ checks.
- **Dynamic Controllability under Contingent Durations (`Morris, Muscettola & Vidal, IJCAI 2001` — `research/texts/2001_morris_dynamic_control_of_plans_with_temporal_uncertainty.txt`):**
  - Separates agent-controlled durations from Nature-controlled contingent durations (e.g., PCB fab spin, assay turnaround, review cycle) and derives polynomial-time triangular wait/precondition reductions—flagging plans that implicitly "squeeze" uncontrollable durations.
- **Assertion-Evidence Slides + Intentional Causal-Link Narrative (`Garner & Alley 2013` — `research/texts/2013_garner_how_the_design_of_presentation_slides_affects_audience_.txt`; `Riedl & Young 2010` — `research/texts/2010_riedl_narrative_planning_balancing_plot_and_character.txt`):**
  - Topic-phrase + bullet slides obscure causal connections and create misconceptions ($N=110$ experiment). Compiling causal/intentional narrative chains (`Fabula -> Sjuzet`) into **Assertion-Evidence slides** (falsifiable sentence assertion + visual evidence + non-redundant narration) significantly improves comprehension and delayed recall.
- **Self-Other Knowledge Asymmetry in Introspection (`Bollich, Johannet & Vazire 2011` — `research/texts/2011_bollich_in_search_of_our_true_selves_feedback_as_a_path_to_self.txt`; `Okoli et al. 2014 CTA` — `research/texts/2014_okoli_eliciting_experts_knowledge_in_emergency_response_organ.txt`):**
  - Solo verbal introspection often fails or reinforces rationalizations; guided episode/incident probes (CTA Critical Cue Inventory), longitudinal behavioral records, and external feedback from close others on *observable/evaluative* traits (Vazire's SOKA quadrants) are required to overcome personal blind spots.
