# ADR-0001: Visual UI Stack & Local-First Ephemeral Tunnel Delivery

- **Status:** Accepted
- **Date:** 2026-04-12
- **Context:** Prospector is a **visual-first, open-source, small and portable local tool** (not a hosted multi-tenant SaaS platform). Users run it locally on private `.prospect` files (often inside git repos), and occasionally share a live multiplayer session (**"Grill Us"**, Miro-style team whiteboard, or **SOKA** close-other blind-spot mirror) via an **ephemeral tunnel** (`cloudflared`, `ngrok`, `zrok`, or Tailscale Funnel) with zero-install browser links.

---

## Decision

1. **Primary UI Rendering Stack:** **Hardware-Accelerated Canvas2D/WebGL Spatial Surface + Lightweight TypeScript/React (or Preact/Solid) HUD**, compiled to static assets and **embedded directly inside the single portable Rust binary**.
2. **Local Delivery:** Running `prospector` starts the local Rust server in `<20ms` and opens the Studio in the user's browser (with an optional thin OS-native WebView wrapper via `wry`/Tauri later for users who want a standalone desktop window—never Electron).
3. **Multiplayer Delivery (No Hosted SaaS Required):** `prospector share` spawns an ephemeral tunnel (`cloudflared tunnel --url`, `ngrok`, `zrok`, or Tailscale Funnel) and mints a short-lived **scoped capability URL** (`https://<ephemeral>/s/<token>`). Collaborators join in any desktop or mobile browser with zero install; when the host closes the session, the tunnel evaporates and all state remains strictly on local disk.

---

## Why This Beats Native-Only Toolkits (GPUI, Avalonia, Flutter)

| Stack | Local Feel | Zero-Install Tunnel Guests | Binary Size & Portability | Verdict |
| :--- | :--- | :--- | :--- | :--- |
| **Embedded Canvas2D/WebGL + Lightweight TS HUD (Chosen)** | 60–120fps spatial canvas (Figma/tldraw split; zero DOM thrash on graph nodes) | **100% shared UI**—local user and tunneled collaborators run the exact same embedded web bundle | **~10–15 MB single Rust binary** (static assets compiled in) | **Winner** |
| **GPUI (Rust / Zed)** | Best-in-class 120fps native `wgpu` | **Blocked:** No browser target—would force building and maintaining a *second* web UI for tunnel guests | Small native binary, but unstable internal Zed APIs | Rejected as primary |
| **Avalonia (.NET / Skia)** | Solid desktop controls | Heavy (~25–35 MB `.NET+Skia` WASM cold load over tunnels); poor native text/a11y in browser | Requires .NET runtime or large self-contained bundle | Rejected |
| **Flutter (Dart / Impeller)** | Great 2D canvas + mobile | ~10–15 MB `skwasm` web payload; weak HTML/CSS/KaTeX slide & report rendering; adds Dart toolchain | Larger bundle + third language | Rejected |

---

## Key Architectural Rules

1. **No DOM Graph Thrash:** Simonian modules, seam arcs, and semantic-zoom levels render on a **Canvas2D/WebGL viewport with R-tree culling**. The TS/React layer renders *only* overlay HUD chrome (the Active Probe Dock, Clickable Zwicky Matrix, and Assertion–Evidence / Spec Preview).
2. **Scoped Capability Links Over Tunnels:**
   - `--mode grill-us`: Guests see only the async elicitation probe queue + live convergence summary.
   - `--mode soka`: Close-other sees only the blinded personality/priority mirror prompts (never the host's private journal).
   - `--mode canvas`: Full collaborative spatial canvas synced over WebSockets + CRDT (`loro`).
3. **Strict Decoupling:** All solver math, graph validation, and compilation live in `crates/prospector-core`. The UI communicates solely via typed JSON-RPC / WebSocket events and binary CRDT deltas.
