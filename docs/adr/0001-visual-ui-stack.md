# ADR-0001: Visual Workspace UI Stack Selection

- **Status:** Proposed (Open for sign-off before scaffolding `apps/studio`)
- **Date:** 2026-12-10
- **Context:** Prospector is a **visual-first** specification, decision, and sensemaking workbench (with a secondary CLI and dual compilation into Human Reports and Agent Execution Bundles). It supports **both local-first private vaults and hosted multiplayer team sessions** as a semantic alternative to Miro/Lucid and stateless `/grill-me` interviews.

---

## 1. Hard Architectural Drivers (ATAM Quality Attributes)

1. **Dual Local-First Desktop + Zero-Install Hosted URLs:**
   - Personal introspection vaults and repo-coupled specs must run 100% locally on disk with fast startup and offline privacy.
   - Multiplayer `"Grill Us"` links, Miro-replacement team boards, and Vazire SOKA "close-other mirror" probes (4-minute async links sent to a co-founder, research collaborator, hardware vendor, or close friend) **must open instantly in a browser URL with zero binary install**, including on mobile/tablets.
2. **60–120fps Multilevel Spatial Canvas:**
   - Must support semantic zoom, Simonian module containers, sparse off-diagonal seam connectors, clickable Zwicky morphological matrices, and visual bucket allocation (`Sensecape`, `Graphologue`, `Luminate`) at 500–5,000 elements without frame drops.
3. **Rich Typography, Math, Charts, & Slide Storyboards:**
   - Crisp selectable text, KaTeX/Markdown for research protocols, interactive credal distribution charts, and live **Assertion–Evidence** slide storyboard previews (`Garner & Alley 2013`).
4. **High-Velocity Agentic Dogfooding & Self-Improvement Loops:**
   - Coding agents (Pi, Claude Code, Codex, Herdr Deck) must be able to run, inspect accessibility trees, click, screenshot (via `herdr-webview` / Playwright), and iterate on UI features autonomously with fast hot-reload feedback.
5. **Clean Decoupling from the Neuro-Symbolic Backend (ADR-0002):**
   - Communicates with `prospector-engine` via typed JSON-RPC / WebSockets and binary CRDT sync (`Loro` / `Yjs`), keeping all solver logic out of the UI layer.

---

## 2. Comparison of Candidate Visual UI Stacks

| Dimension | **Option A (Recommended): Hybrid Web Canvas (Canvas2D/WebGL + TypeScript/React HUD) + Tauri v2 Desktop** | **Option B: GPUI (Rust — Zed UI)** | **Option C: Flutter (Dart — Impeller / Skia)** | **Option D: Avalonia (.NET / C# / Skia)** |
| :--- | :--- | :--- | :--- | :--- |
| **Zero-Install Hosted URLs (`"Grill Us"` / SOKA / Team Canvas)** | **Excellent** (`<300ms` native browser load, deep links, mobile-ready) | **Blocker** (No browser target; requires building and maintaining a second web app) | **Fair** (`skwasm`/CanvasKit ~8–15MB payload; non-native browser text/copy/accessibility) | **Weak** (`Avalonia.Browser` WASM loads ~20–35MB .NET+Skia runtime; sluggish cold link click) |
| **Infinite Spatial Canvas Performance** | **Excellent *with* Canvas2D/WebGL viewport** (PixiJS / custom 2D canvas + R-tree culling; *do not* use pure DOM nodes) | **Exceptional** (120fps native `wgpu` shaders, lowest input latency) | **Very Good** (`CustomPainter` on Impeller/Skia handles custom 2D canvases smoothly) | **Moderate** (Great enterprise docking/grids; custom infinite canvas requires raw Skia work) |
| **Local-First Desktop Footprint** | **Very Good** (Tauri v2 ~8–12MB binary using OS WebView2/WebKit + local engine sidecar) | **Exceptional** (Single native GPU binary, Zed-class feel) | **Good** (~25MB native desktop bundle, custom scroll/text physics) | **Very Good** (Mature Windows/macOS/Linux native desktop shell) |
| **Slide Previews, Rich Docs, Math & Charts** | **Exceptional** (Native CSS/SVG/HTML, Typst-WASM/Marp slide decks, KaTeX, D3/Visx) | **Hard** (Rich text editing, charts, math, and slide layout must be built from low-level primitives) | **Moderate** (Good custom charts, weaker document/slide publishing ecosystem) | **Moderate** (Strong data grids, weaker publishing/slide ecosystem) |
| **CRDT & Schema Parity with Python Engine** | **Seamless** (`Pydantic v2 -> OpenAPI/TS` codegen + native `loro-crdt` / `yjs` parity with Python `loro` / `pycrdt`) | **Good** (JSON-RPC + `yrs`/`loro` Rust crates over local IPC/WS) | **Moderate** (JSON/OpenAPI codegen + FFI bridge for `loro`/`yrs`) | **Moderate** (OpenAPI codegen; weaker native CRDT parity) |
| **Agentic UI Dogfooding & Automation** | **Exceptional** (`herdr-webview` / `deck-browser` / Playwright DOM + AX inspection, instant HMR) | **Hard** (Fast-churning Zed crate APIs, slower Rust UI recompile loop, smaller LLM training prior) | **Moderate** (Semantics tree works, extra SDK toolchain overhead) | **Moderate** (Windows UIA works well; weaker web parity) |

---

## 3. Addressing the Legitimate Critique of "TypeScript/React"

Skepticism toward TypeScript/React for a visual Miro-class tool is completely justified **when apps render thousands of canvas cards and connectors as React DOM elements inside Electron**:
- Naive React DOM spatial canvases stutter past ~300 nodes due to browser layout/paint thrashing.
- Electron bundles ship 150MB+ binaries and idle at 500MB–1GB RAM.

Option A avoids both failure modes explicitly:
1. **Canvas/WebGL Spatial Scene, Reactive HUD Overlay (The Figma / Excalidraw / tldraw Pattern):**
   - The 2D spatial workspace (Simonian module boundaries, off-diagonal tension arcs, semantic zoom LODs) renders on a hardware-accelerated Canvas2D/WebGL viewport backed by an R-tree spatial index—keeping pan/zoom locked at 60–120fps even with thousands of items.
   - React (or lightweight signals) renders *only* the active focused card overlays and surrounding HUD panels (the **Active Probe & Tension Dock**, the **Clickable Zwicky Box**, and the **Live Blueprint/Slide Preview**).
2. **Tauri v2 / `herdr-webview` Instead of Electron:**
   - Uses the OS-native webview (`WebView2` on Windows, `WebKit` on macOS) for a ~10MB desktop app while running the exact same frontend bundle on hosted multiplayer URLs.

### When to Pick GPUI or Flutter Instead
- **Pick GPUI (Option B)** *only if* we decide Prospector Studio is strictly a desktop power-tool and restrict hosted web URLs to a minimal form-only responder (sacrificing browser-based multiplayer canvas collaboration).
- **Pick Flutter (Option C)** *only if* native iPad/tablet freehand pencil sketching becomes more central than keyboard/card/diagram interaction, rich document/slide rendering, and instant web link cold-loads.
