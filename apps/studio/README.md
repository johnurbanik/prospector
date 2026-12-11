# Prospector Visual Studio (`apps/studio`)

This directory is the boundary for Prospector's primary **Visual-First Spatial Workspace** (see [`docs/adr/0001-visual-ui-stack.md`](../../docs/adr/0001-visual-ui-stack.md)).

## Architectural Contract

- **Embedded Inside the Single Portable Binary:** Built to compact static assets (`Canvas2D/WebGL` spatial viewport + lightweight TypeScript HUD) and embedded directly inside `prospector-cli` so running `prospector` opens the Studio locally in `<20ms` with zero extra runtime install.
- **100% Shared Local & Tunnel Multiplayer UI:** When you run `prospector share`, collaborators opening your ephemeral `cloudflared` / `ngrok` / `zrok` / Tailscale capability link get the exact same Studio UI (scoped to `grill-us`, `canvas`, or `soka`) directly in their browser.
- **Thin Presentation Client:** All formal reasoning (`CDCL + Linear Bounds`, `QuickXplain`, `Dual-Newton Min-KL`, `Bisdorff Outranking`, `STNU`, `DSM`) executes in `crates/prospector-core`. The Studio communicates strictly via typed JSON-RPC / WebSocket events and binary `Loro` CRDT deltas.

## Planned Tri-View Layout (Phase 3)

1. **Simonian Spatial Canvas (Center — Canvas2D/WebGL):**
   - Multilevel semantic zoom (`Sensecape` / `Graphologue`): macro Simonian Modules showing aggregate "thermometer" summaries, sparse off-diagonal Seams & Goldratt Tension Clouds, and pinned Global Resource Borders (`BOM $`, `mW`, `minutes`, `days`).
   - Explicit visual toggle between **Possibility Space** (divergent Set-Based exploration) and **Commitment Space** (locked interface contracts & vetoes).
2. **Active Elicitation & Morphological Dock (Left / Floating):**
   - One high-EIG Probe Card at a time with Expanded Choice (`A / B / RoughlyEqual / DependsOn / DeferToSpike`), Visual Bucket Allocation, `QuickXplain` minimal conflict relaxation cards, and the Clickable Zwicky Cross-Consistency Matrix.
3. **Live Dual-Target Preview (Right):**
   - Synchronized toggle between the domain-native **Human Report** (e.g., live Assertion–Evidence slide storyboard) and the **Modular Agent Execution Bundle** ready to pipe to Deck, Pi, Claude Code, or Codex.
