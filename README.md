# Prospector

**A visual-first neuro-symbolic workbench for sensemaking, decision-making, and specification compilation.**

Prospector began in 2020 as an Ought-inspired "Twenty Questions" belief-distribution solver ([`legacy/2020-streamlit/`](./legacy/2020-streamlit/)). Rethought for 2026, it bridges **60+ years of formal decision, design, and planning science** with **agentic scouting and Bayesian experimental design**—giving individuals and teams a principled visual alternative to both unstructured whiteboards (Miro/Lucid) and stateless chat interviews (`/grill-me`).

You start with a fuzzy goal—designing a hardware project, structuring a research study, architecting a high-stakes presentation deck, aligning a team spec, or clarifying a personal life decision. Prospector dispatches background scouts for empirical facts, externalizes the morphological and modular structure on a spatial canvas, asks only the highest-expected-information-gain questions one card at a time, catches hidden contradictions and resource overruns in `<20ms`, and compiles **both a Human Domain Report and a Modular Agent Execution Bundle**.

---

## Core Design Principles (Grounded in Our 140-Paper Corpus)

1. **Progressive Formalization Behind a Visual Canvas:** Humans jot rough stickies, manipulate visual buckets, or answer crisp comparative cards; schema-constrained LLMs compile inputs into formal logic, optimization, and temporal solvers behind the glass (*Shipman & Marshall 1999*; *Sensecape* & *Graphologue* UIST '23; *Luminate* CHI '24).
2. **Simonian Bordered Block-Diagonal Architecture:** Specs are organized into nearly decomposable modules exposing low-dimensional interface summaries ("one thermometer per room"), sparse cross-module tension seams, and global resource conservation borders (*Simon 1962*; *Parnas 1972*; *Kruchten 1995*).
3. **Possibility Space Before Commitment Space:** Early exploration stays in Set-Based *Ideas/Aspirations* framing (avoiding *requirements fixation*, *Mohanani et al. 2019*) and prunes logical/empirical incompatibilities strictly *before* applying normative preferences (*Ritchey 2006*; *Raudberget 2012 SBCE*).
4. **Neuro-Symbolic Active Elicitation (`BED-LLM` + Expanded Choice):** Instead of drifting in-context chat prompts, Prospector maintains an explicit consistency-filtered hypothesis set scored by answer-space Expected Information Gain (*Choudhury et al., ICLR 2026*), supports `Roughly Equal`, `Depends`, and `I Don't Know -> Spike` (*Mahajan et al. 2026*), and halts automatically once candidate plans stop diverging behaviorally (*ClarifyGPT*, *MINT*).
5. **Relative & Ordinal First, Cardinal Only Where Physics Demands It:** Respects the human uncertainty communication paradox (*Wallsten & Budescu 1993*) and cures high-stakes overprecision via visual bucket allocation (*Campbell & Moore 2026*) and zero-cardinal-weight ordinal outranking with vetoes (*Bisdorff 2004*) + `QuickXplain` conflict explanations (*Junker 2004*).
6. **Dual-Target Compilation (No Flat-Prompt Regression):** Outputs domain-native **Human Reports** (e.g., *Garner & Alley* Assertion–Evidence slide storyboards, Strong-Inference protocols, SBCE hardware ICDs, SOKA personal reflection maps) *and* **Simonian-Modular Agent Execution Bundles** with concrete acceptance scenarios.

---

## Repository Structure

```text
prospector/
├── docs/
│   ├── PLAN.md                                    # Phased engineering roadmap & self-improvement loop
│   ├── ARCHITECTURE.md                            # Graph algebra, 4-tier epistemic scale & turn loop
│   ├── DOMAIN_PLAYBOOKS.md                        # Research, Decks, Introspection, Hardware & Team modes
│   └── adr/
│       ├── 0001-visual-ui-stack.md                # Web Canvas + Tauri v2 vs. GPUI vs. Flutter vs. Avalonia
│       └── 0002-neurosymbolic-backend-ecosystem.md# Clingo, Z3, cvc5, Clarabel, pyAgrum, rustworkx, DSPy
├── domains/                                       # Declarative starter domain packs (*.toml)
├── schemas/                                       # Canonical JSON Schemas for .prospect graphs & agent bundles
├── src/prospector/                                # Python 3.12+ neuro-symbolic engine & secondary CLI
│   ├── epistemic.py                               # 4-tier epistemic scale & expanded-choice protocol
│   ├── models.py                                  # Simonian modules, seams, global borders & arguments
│   ├── morphology.py                              # Zwicky box + Ritchey 2-stage cross-consistency pruning
│   ├── compilers.py                               # Dual Human Report & Modular Agent Bundle compilers
│   └── solvers/                                   # QuickXplain, Bisdorff ordinal outranking, Morris STNU
├── apps/studio/                                   # Primary Visual Workspace boundary (local & hosted)
├── tests/                                         # Unit tests for core mathematical & graph primitives
├── research/                                      # 140 full-text extracted papers + 380-paper catalog
│   ├── CORPUS_INDEX.md
│   ├── LITERATURE_SYNTHESIS.md
│   ├── papers_catalog.json
│   └── texts/                                     # Tracked full-text corpus for agent dogfooding
└── legacy/2020-streamlit/                         # Archived Sept 2020 prototype (`twenty-q-dist`)
```

---

## Quickstart (Engine & Secondary CLI)

Requires Python 3.12+ (managed via [`uv`](https://docs.astral.sh/uv/) or standard `pip`):

```bash
# Run unit tests on the core epistemic & solver spine
PYTHONPATH=src python -m unittest discover -s tests -v

# List starter domain packs
PYTHONPATH=src python -m prospector.cli domains

# Export canonical JSON Schemas into schemas/
PYTHONPATH=src python -m prospector.cli export-schemas --out-dir schemas
```

To install the layered native C++/Rust neuro-symbolic solver extras (see [`ADR-0002`](./docs/adr/0002-neurosymbolic-backend-ecosystem.md)):

```bash
uv sync --extra logic --extra probabilistic --extra planning --extra ai --extra server --extra dev
```

---

## Documentation Index

- **[Engineering & Product Plan (`docs/PLAN.md`)](./docs/PLAN.md)**
- **[System Architecture (`docs/ARCHITECTURE.md`)](./docs/ARCHITECTURE.md)**
- **[Domain Playbooks (`docs/DOMAIN_PLAYBOOKS.md`)](./docs/DOMAIN_PLAYBOOKS.md)**
- **[ADR-0001: Visual UI Stack Evaluation (`docs/adr/0001-visual-ui-stack.md`)](./docs/adr/0001-visual-ui-stack.md)**
- **[ADR-0002: Neuro-Symbolic Backend Ecosystem (`docs/adr/0002-neurosymbolic-backend-ecosystem.md`)](./docs/adr/0002-neurosymbolic-backend-ecosystem.md)**
- **[Literature Synthesis (`research/LITERATURE_SYNTHESIS.md`)](./research/LITERATURE_SYNTHESIS.md)** & **[140-Paper Corpus Index (`research/CORPUS_INDEX.md`)](./research/CORPUS_INDEX.md)**
