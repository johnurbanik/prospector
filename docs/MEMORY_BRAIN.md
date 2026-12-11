# Prospector Hierarchical Personal Memory ("The Brain")

Prospector can be used by the same person across radically different domains—personal health, deciding what to eat for dinner, work architecture, research, and weekend hardware projects. Starting every session from a blank slate forces repetitive Turn-0 questioning and misses the longitudinal value of genuine self-knowledge.

Conversely, dumping a flat list of everything a user has ever said into every prompt causes **context bleed** (work risk tolerances choking a fun weekend project) and **LLM alignment regression** (*Mahajan et al. 2026* showed flat preference lists beyond ~6–16 items degrade consistency).

Prospector therefore models cross-session memory as a **private, local-first, inspectable Simonian Hierarchy** (`~/.prospector/brain/`), where only the active ancestor path is loaded into a session.

---

## 1. Hierarchical Topology (Scoped Inheritance)

Each person maintains a plain-text local tree (TOML/Markdown files) mirroring Simon's nearly decomposable hierarchy:

```text
~/.prospector/brain/<person>/
├── root.toml                       # Cross-cutting interaction style & calibration priors
├── life/
│   ├── health.toml                 # Health goals, constraints, baselines, medical/injury vetoes
│   └── food-dinner.toml            # Dietary vetoes, weeknight time borders, flavor archetypes
├── work/
│   ├── engineering.toml            # Architecture principles, stack preferences, quality bars
│   └── stakeholders.toml           # Recurring audience/team archetypes (for decks & specs)
└── side-projects/
    ├── hardware.toml               # Tools on bench, favorite MCUs/vendors, BOM comfort zone
    └── writing-decks.toml          # Preferred narrative structure, Assertion-Evidence defaults
```

When a new workspace starts under `side-projects/hardware`, Prospector loads **only the ancestor chain**:
`root.toml` $\to$ `side-projects/_scope.toml` $\to$ `side-projects/hardware.toml` (typically **5–10 compact priors total**). Dinner preferences and work compliance rules never enter context.

### What Lives in Each Scope Node?
1. **Hard Vetoes & Capabilities** (e.g., *"peanut allergy"*, *"owns 3D printer & hot-air rework station"*, *"no cloud SaaS lock-in"*).
2. **Ordinal Priorities & Default Borders** (e.g., *"weeknight dinner <= 30 min"*, *"side project BOM <= $50"*).
3. **Recurring Archetypes / Preferred Morphological Dimensions** (seeds the Zwicky box on Turn 0 with dimensions you actually care about).
4. **Empirical Calibration Priors** (e.g., *"hardware lead-time estimates historically 1.5x optimistic"* $\to$ automatically widens default STNU upper bounds).
5. **Interaction Preferences (Root)** (e.g., *"prefers visual buckets & 3x/10x odds; concise probes; hates 20-question quizzes"*).

---

## 2. Five Strict Guardrails

1. **Soft Priors, Never Silent Locks:**
   - Memory seeds the initial prior, default resource borders, and starting morphological dimensions—skipping obvious Turn-0 questions—but **never silently locks a decision**.
   - Active priors appear as visible **Memory Chips** at the top of the canvas (e.g., `Using Hardware prior: BOM <= $50 [Ignore for this session]`) so you can override any inherited assumption in one click.
2. **Explicit Promotion (No Creepy Auto-Scraping):**
   - At the end of a session, Prospector proposes **1–3 concise Memory Deltas** (e.g., *"Promote to `life/food-dinner`: prefer high-protein <25 min meals on weekdays?"*) for one-click approval. Users can also inspect, edit, or delete any file directly as plain TOML/Markdown.
3. **Stated-vs-Revealed Longitudinal Reflection:**
   - Every memory entry records provenance (session ID, date, stated vs. revealed). Over time, Prospector can gently surface contradictions for **Personal Introspection** (*"Across 4 sessions you stated 'keep under 1 weekend', but chose the deeper architecture every time—want to adjust your prior?"*).
4. **Decay & Staleness Hygiene:**
   - Soft preferences carry recency timestamps so stale habits naturally lose weight unless re-confirmed, while explicit hard vetoes (allergies, physical constraints) remain pinned until edited.
5. **Zero Leakage Over Ephemeral Tunnels:**
   - Personal Brain files **never** leave the local disk and are **never** exposed over `prospector share` tunnels (`grill-us`, `canvas`, `soka`). Only the specific workspace graph is shared.

---

## 3. How the Brain Improves Turn-0 Question Seeding & Enumeration

- **Skip the Obvious:** Known vetoes and capabilities prune dead branches *before* the first probe card is ever generated.
- **Sharper Wildcards:** Knowing your usual defaults lets the `+ Wildcard` generator propose genuinely *contrarian* options relative to *your* habits (breaking personal fixation, not just generic fixation).
- **Zero-Friction Micro-Sessions:** For lightweight everyday uses (*"What should I make for dinner in 20 minutes?"*), the `food-dinner` scope pre-loads your pantry/dietary/time borders so Prospector immediately shows a 4-option visual scatter or 1-card tradeoff instead of a 10-question interview.

---

## 4. Cold-Start Bootstrap: Opt-In Local Agent Transcript Mining

Many users already have rich local coding and thinking histories on disk (e.g., Claude Code `~/.claude/projects/`, Pi `~/.pi/agent/sessions/`, Codex `~/.codex/sessions/`). Rather than starting from an empty Brain, Prospector offers an **opt-in local transcript miner**:

```bash
prospector brain mine --sources claude,pi,codex --since 60d --dry-run
```

### How Mining Works Safely
1. **Local Redaction First:** Before any text is summarized by your subscription LLM, a deterministic local filter strips API keys, tokens, credentials, and excluded directories/projects.
2. **Scoped Extraction With Revealed-Preference Tagging:** Extracts recurring architectural principles, hardware/bench tools, interaction preferences, and recurring tradeoff patterns—classifying each candidate into a proposed hierarchy node (`root`, `work/engineering`, `side-projects/*`, etc.) and marking whether it was **stated explicitly** or **revealed repeatedly by actions**, along with source session provenance.
3. **Human Triage Queue (Never Silent Writes):** Candidates land in a **Review Inbox** (in the Visual Studio or CLI) where you **Approve**, **Edit**, **Re-scope**, or **Reject** each item before it enters your Brain.

---

## 5. Inspecting & Modifying Memories (Full User Control)

The Brain is a transparent, user-owned artifact—never an opaque black box:

### In the Visual Studio (Brain Explorer)
- **Inline Edit & Veto Toggle:** Click any memory to edit its wording, physical bound, or switch between *Soft Prior* and *Hard Veto*.
- **Drag-to-Rescope:** Drag a memory up to `root` (applies everywhere), down into a narrower sub-scope (e.g., `side-projects/hardware`), or across branches.
- **Session Override vs. Permanent Edit:** Clicking an active Memory Chip inside a workspace offers both `[Ignore for this session]` and `[Edit / Forget permanently]`.
- **Conflict & Staleness View:** Highlights stated-vs-revealed tensions and aging soft priors for 1-click refresh, merge, or archive.

### Via CLI & Plain Files
- `prospector brain list [scope]` — inspect active priors & provenance
- `prospector brain edit <id>` / `prospector brain move <id> <target-scope>` / `prospector brain forget <id>`
- `prospector brain mine --sources claude,pi,codex [--since 60d]`
- **Direct File Editing:** Because every scope is plain local TOML/Markdown (`~/.prospector/brain/<person>/`), users can edit, version-control, or wipe any branch directly with their own editor or git.
