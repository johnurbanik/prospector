# Prospector Studio (`apps/studio`)

This directory is the boundary for **Prospector's primary Visual Workspace** (local-first desktop + hosted zero-install multiplayer web), talking to the Python neuro-symbolic engine (`src/prospector/`) over typed WebSocket/JSON-RPC + binary CRDT sync (`Loro` / `Yjs`).

> **Stack Gate:** See [`docs/adr/0001-visual-ui-stack.md`](../../docs/adr/0001-visual-ui-stack.md) for the evaluation comparing **Hybrid Web Canvas (Canvas2D/WebGL + TypeScript/React HUD) + Tauri v2** (recommended) against **GPUI**, **Flutter**, and **Avalonia**.

## Core Synchronized Views (Phase 3 Spec)

1. **Multilevel Simonian Spatial Canvas (`Sensecape` + `Graphologue`):**
   - Renders `Module` containers with aggregate "single-thermometer" status badges, sparse cross-module `Seam` tension arcs, and pinned global `ResourceBorder` budget bars.
   - Explicit visual styling distinction between `PossibilitySpace` (divergent Set-Based exploration) and `CommitmentSpace` (locked interface contracts & vetoes).
2. **Clickable Zwicky Morphological Lab (`Luminate` + `Ritchey`):**
   - Interactive dimensional matrix driven by `<5ms` `Clingo` brave/cautious consequence propagation, separating *Logical/Empirical Incompatibility* from *Normative Preference* filtering.
3. **Active Probe & Tension Dock (`BED-LLM` + `Mind the Gap` + `Campbell & Moore`):**
   - Displays one highest-EIG probe card at a time with a VoI badge explaining *why* the probe matters.
   - Supports **Expanded Choice** (`A / B / Roughly Equal / Depends / I Don't Know -> Spike`), **Visual Bucket Allocation** (dragging relative mass across competing buckets rather than typing raw decimals), **`QuickXplain`** conflict relaxation sliders, and **Goldratt Evaporating Cloud** cards.
4. **Live Dual-Target Blueprint Preview:**
   - Instant side-by-side preview toggling between the **Human Domain Report** (e.g., live Assertion–Evidence slide deck storyboard) and the **Modular Agent Execution Bundle**.
