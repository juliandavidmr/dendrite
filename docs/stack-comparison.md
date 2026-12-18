# Technology Stack Comparison & Performance Budgets

This document evaluates the six candidate architectures against the confirmed product decisions ([docs/discovery.md](./discovery.md)): local SQLite storage, cross-note reactive Dependency Graph with cycle detection, two-tier proactivity, declarative UI primitives, pluggable AI providers (including Desktop CLI adapters), and Desktop + Web parity.

## 1. Architecture Comparison Matrix

| Criterion | 1. Rust Core + Tauri v2 + WASM + TS Web UI *(Recommended)* | 2. Rust Core + Shared Web Frontend (Browser/PWA-first) | 3. Bun + TS + Standalone Executables | 4. Rust Core + Bun + TS | 5. Pure Rust UI (Dioxus / Leptos) | 6. GPU Native Rust (GPUI / Iced / Slint) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Real Performance** | Native Rust core on Desktop; WASM Worker on Web; OS WebView for UI. | WASM Worker on Web; no native OS process unless wrapped. | Fast JS/JSC runtime; GC pauses possible under heavy graph work. | Fast Rust core + fast Bun host, but extra FFI/IPC hops. | Fast Rust logic; Dioxus/Leptos still render to DOM/WebView (unless Blitz). | Highest ceiling (120 FPS GPU shaders, zero DOM overhead). |
| **Resource Consumption** | **50–150+ MB RAM** baseline (OS WebView); low idle CPU. | Browser tab RAM (depends on host browser). | ~80–90+ MB binary + extra webview/browser process required for GUI. | High complexity: Rust + Bun runtime + UI webview process. | WebView mode: same 50–150+ MB RAM. Blitz (alpha): much lower. | Lowest RAM (tens of MB) and lowest idle power. |
| **Cold Startup** | Fast (~200–500 ms typical, OS WebView dependent). | Instant in open browser; network/cache dependent on cold load. | Fast CLI start (`--bytecode`), but no built-in GUI window. | Slower: boots Bun + loads Rust native lib + boots UI shell. | Fast (~200–500 ms WebView; <100 ms native Blitz). | Near-instant (<100 ms native). |
| **Distribution Size** | **2–10 MB** base binary (reuses OS WebView). | Web bundle only (few MB incl. WASM + SQLite WASM). | **~80–90+ MB** baseline (`bun build --compile` bundles JSC + ICU). | Large (Bun runtime + Rust binary + UI shell). | **<5–10 MB** (Dioxus Desktop / Leptos + Tauri). | Small-to-medium (~10–25 MB native + shaders). |
| **Cross-Platform Parity** | Desktop (macOS/Win/Linux) + Web (WASM) + Mobile path (Tauri v2). | Web everywhere, but **blocks Desktop CLI adapters** (`claude`/`codex`) & Phase 2 Bash. | Desktop server/CLI only; **cannot run Bun in browser** (requires separate web build). | Desktop-heavy; Bun cannot run in browser. | Desktop + Web (WASM). Blitz is desktop/alpha. | Desktop native + experimental/canvas WASM (GPUI). |
| **Code Reuse (Core)** | **High**: 1 Rust core crate → native (Tauri) + WASM (Web). | **High** for Web, none for native OS features. | **Medium**: TS logic reusable in Web, but SQLite/CLI/FS diverge. | **High** for core, duplicated glue (NAPI/FFI vs. WASM). | **Maximum**: 100% Rust for core + UI. | **Maximum**: 100% Rust for core + UI. |
| **Text Editor Ecosystem** | **Best-in-class**: CodeMirror 6 / ProseMirror (IME, selections, inline widgets, accessibility). | **Best-in-class**: CodeMirror 6 / ProseMirror. | Depends on whatever web frontend is paired with it. | Depends on web frontend. | **Weak**: wrapping JS editors from Rust adds awkward interop; Blitz text editing is early. | **Hard**: must build or deeply customize rich-text/IME/selection/accessibility on canvas. |
| **AI & CLI Adapters** | Native Rust spawns `claude`/`codex`/`opencode` & HTTP on Desktop; HTTP BYOK on Web. | **Limited**: Browser cannot spawn local CLI binaries; CORS limits local Ollama. | Good CLI spawning on Desktop, none on Web. | Good CLI spawning on Desktop, redundant with Rust. | Same as Option 1 on Desktop (via Tauri/native Rust). | Native CLI spawning on Desktop; HTTP on Web. |
| **Dynamic Declarative UI** | Trivial: map declarative View Spec JSON to typed web components (Svelte/Solid/React). | Same as Option 1. | Same as Option 1 (in separate frontend). | Same as Option 1. | Good in Leptos/Dioxus, slower UI iteration than TS/CSS ecosystem. | Custom widget library required for charts, tables, forms, accessibility. |
| **Security & Isolation** | Strong: Tauri v2 granular capability ACL + declarative View Specs (no arbitrary JS). | Browser sandbox only. | Full OS access if Bun runs locally; no built-in capability ACL. | Larger attack surface (two runtimes + FFI). | Strong (Rust memory safety + Tauri ACL if used). | Strong (Rust memory safety, no JS runtime). |
| **DX & MVP Speed** | **High**: TS + CodeMirror 6 for UI velocity; Rust for core engine. | High for Web, blocked on Desktop features. | Fast for JS devs, but you still have to bolt on a GUI shell. | **Low**: maintaining 3 layers (Rust + Bun + Web UI) slows everything down. | **Medium-Low**: slower UI/editor iteration, WASM compile cycles. | **Low for MVP**: pre-1.0 APIs, custom text editor/accessibility work. |
| **Maturity & Maintenance** | **High**: Tauri v2, CodeMirror 6, SQLite, Rust WASM are production-proven. | High, but cannot fulfill Desktop CLI/Bash goals. | Bun GUI ecosystem is non-existent; `--trim` is experimental. | Unnecessary runtime duplication (Bun adds no value over Rust). | Dioxus WebView & Leptos are solid; Blitz native is **alpha**. | GPUI is **pre-1.0** with frequent breaking changes; web canvas lacks native DOM/a11y. |

---

## 2. Challenging the Rust Core Assumption

Before locking in Rust, we must ask: **Is a pure TypeScript core (running in a Web Worker) + Tauri v2 shell objectively better for the MVP?**

- **Case for TS Core + Tauri v2 shell:** Zero JS↔WASM boundary friction, fastest MVP iteration, native integration with CodeMirror 6 document state, and Tauri's Rust layer stays thin (only SQLite, HTTP/AI proxy, and Desktop CLI spawning).
- **Case for Rust Core (Native + WASM):** Single deterministic engine for incremental parsing, cross-note Dependency Graph (cycle detection across thousands of notes), expression DSL evaluation, and SQLite queries with zero GC pauses and strong type/memory safety across both Desktop and Web.
- **Critical trap to avoid with Rust:** Sending the entire note string across Tauri IPC (JSON) or JS↔WASM on every keystroke will **destroy** typing latency. The boundary MUST be designed around **incremental edits (offset/range diffs)** and **asynchronous channels/Workers**, keeping the editor's typing loop 100% on the UI thread without waiting for Rust/WASM.

---

## 3. Verified Facts vs. Known Limitations vs. Benchmark Assumptions

### Demonstrated Capabilities (Verified via Official Documentation)
- **Tauri v2:** Base desktop binary of 2–10 MB; granular capability-based ACL security; custom URI-scheme protocols and streaming channels for binary/large payloads.
- **SQLite WASM + OPFS:** Persistent local SQLite in browsers is officially supported via Origin Private File System (OPFS) inside a Web Worker.
- **Bun (`bun build --compile`):** Compiles JS/TS into standalone CLI/server binaries (~80–90+ MB baseline); `--bytecode` speeds cold start at the expense of larger binaries; `--trim` is experimental.
- **Dioxus:** `dioxus-desktop` (WebView) is production-ready; `dioxus-native` (Blitz) is experimental/alpha.
- **GPUI (`zed-industries/gpui`) + `gpui-component`:** Spun out from Zed as a standalone Apache-2.0 crate on crates.io with official WebAssembly support (`gpui_web` via WebGPU with WebGL2 fallback; single-threaded on stable Rust, multithreaded on nightly). `gpui-component` provides a production multiline text/code editor (selection, IME, syntax) and declarative UI controls (tables, charts, sliders, buttons, selects, checkboxes).
- **WordCraft (`storytold/wordcraft`):** Pure-Rust word processor (Desktop + CLI + Web WASM) built on `egui`/`eframe` + `wgpu`/`winit` with a strict layered Cargo workspace (`crates/*`, `apps/*`, `xtask`). Notably, it maintains **custom forks of `egui` and `winit`** and its own text layout/shaping engine rather than relying on stock `egui::TextEdit`.

### Known Limitations
- **OS WebView RAM floor (Tauri / Dioxus WebView):** Even with a 5 MB binary, launching an OS WebView (WebKit/WebView2) consumes **~50–150+ MB RAM** at baseline. True <50 MB RAM requires a pure native GPU renderer (GPUI/egui/Iced/Slint).
- **Canvas-rendered WASM trade-off (GPUI, egui, Iced):** Rendering to an HTML `<canvas>` on Web bypasses the DOM. Desktop browsers work well (WebGPU/WebGL2), but web screen-reader accessibility, browser extensions, font fallback (must bundle fonts in WASM), and mobile browser virtual keyboards/IME are significantly weaker than DOM-based UIs.
- **SQLite WASM OPFS constraints:** Synchronous OPFS handles (`createSyncAccessHandle`) are forbidden on the main thread (must run in a dedicated Web Worker). Standard `opfs` VFS requires `COOP`/`COEP` headers (`SharedArrayBuffer`); `opfs-sahpool` avoids those headers with single-worker/tab locking trade-offs. Incognito/private mode may restrict or wipe OPFS.
- **Web vs. Desktop asymmetry:** Browsers cannot spawn local CLI tools (`claude`, `codex`, `opencode`) or native `bash` (Phase 2).

---

## 4. Pure-Rust Single-Language Native Comparison

Evaluating 100% Rust (or near-100% Rust) architectures that eliminate the JS/TS layer, WebView RAM tax, and JS↔Rust IPC boundary:

| Criterion | A. GPUI + `gpui-component` *(Best Pure-Rust Fit)* | B. `egui` / `eframe` + `wgpu` *(WordCraft pattern)* | C. `Iced` + `cosmic-text` | D. `Slint` |
| :--- | :--- | :--- | :--- | :--- |
| **Languages** | **100% Rust** | **100% Rust** | **100% Rust** | Rust + `.slint` DSL (2 languages) |
| **UI Paradigm** | Retained + GPU-accelerated flexbox/Tailwind-like styling | Immediate-mode (rebuilds UI each frame) | Retained (Elm Architecture) | Declarative `.slint` markup |
| **Text Editor & Inline Annotations** | **Strongest native base**: built for Zed; `gpui-component` has multiline editor, IME, selections. Inline annotations built on GPUI text layout. | **Hard on stock `egui`**: `TextEdit` is basic; WordCraft had to fork `egui`/`winit` and write a custom text layout engine. | Built-in `text_editor` (`cosmic-text`), but embedding custom inline widgets/annotations is rigid. | Basic `TextEdit` + Markdown display; no rich editable document widget out of the box. |
| **Dynamic Declarative UI (D6)** | Strong: `gpui-component` ships tables, charts, sliders, selects, checkboxes, buttons. | Very easy to map View Specs dynamically in immediate-mode, but looks like a dev tool unless heavily styled. | Solid basic controls; smaller catalog for charts/complex tables. | Good standard widgets, but dynamic runtime-generated UI trees are less natural in compiled `.slint` files. |
| **Desktop Performance & RAM** | **Elite**: 120 FPS, <100 ms start, ~30–60 MB RAM. | Fast native GPU rendering, low RAM (~30–60 MB), but continuous layout in immediate-mode can spike CPU on large docs if not cached. | Fast GPU rendering, low RAM (~30–60 MB). | Very low RAM, fast native rendering. |
| **Web (WASM) Support** | Official `gpui_web` (WebGPU + WebGL2 fallback, `<canvas>`). | Mature `eframe` web target (WebGL/WebGPU, `<canvas>`). | Supported (`wgpu` on `<canvas>`); must bundle fonts manually for `cosmic-text`. | Supported (WASM), good accessibility. |
| **Web Canvas Limitations** | Single canvas: weaker web a11y & mobile virtual keyboards. | Weak web a11y; buggy IME candidate positioning & mobile keyboards on stock `egui`. | Spotty web IME/mobile keyboards; async clipboard friction. | Better a11y/IME than raw canvas toolkits. |
| **License & Maturity** | Apache-2.0; fast-moving API (younger ecosystem than web). | MIT/Apache-2.0; mature for tools, requires custom forks for rich word processors. | MIT; steady, deliberate evolution. | Triple-licensed (GPLv3 / Royalty-Free with attribution / Commercial). |

### Key Takeaway on the WordCraft Pattern
`storytold/wordcraft` proves that a serious pure-Rust Desktop + Web document app with a strict layered Cargo workspace (`crates/*`, `apps/*`, `xtask`) is viable. However, copying its **`egui` + `winit` fork** approach forces us to build and maintain a custom text-shaping/editing engine—too heavy for a lean notes MVP. **`GPUI` + `gpui-component`** gives us the same 100% Rust, zero-WebView, zero-IPC, layered Cargo workspace architecture, while starting from a text-first GPU engine and a component library already built for editors and rich controls.

### Assumptions Requiring Benchmarking (Spike Before Full Build)
1. **Editor spike (if GPUI):** Typing latency (p99), IME behavior, and custom Inline Annotation rendering inside a 50 KB note using `GPUI` + `gpui-component` on Desktop and `gpui_web`.
2. **Cross-note Dependency Graph:** Dirty-flag propagation time on a synthetic corpus of 5,000 notes with 50,000 edges.
3. **SQLite parity:** Native `rusqlite` vs. SQLite WASM (`opfs-sahpool` vs. `opfs`) FTS5 search latency on 5,000 notes.
4. **Baseline footprint:** Cold-start time, idle RAM, and Web WASM + font bundle size.

---

## 5. Proposed Quantifiable Performance Budgets (Selected Stack: GPUI + Rust Core)

| Metric | Target Budget (Desktop Native) | Target Budget (Web WASM) | Reproducible Benchmark |
| :--- | :--- | :--- | :--- |
| **Cold start to interactive cursor** | < 150 ms (p95) | < 1,200 ms (cached) | Automated launch timer to first editor focus event on a 1,000-note DB. |
| **Keystroke-to-paint latency** | < 4 ms (p99) | < 10 ms (p99) | Synthetic typing burst (120 WPM) in a 50 KB note with 20 active Inline Annotations. |
| **Deterministic Inline Annotation update** | < 8 ms (< 1 frame @ 120 Hz) | < 16 ms (1 frame @ 60 Hz) | Measure edit event → Rust incremental parse + eval → GPUI annotation render. |
| **Cross-note dirty invalidation** | < 10 ms | < 20 ms | Mutate root node in a 5,000-note graph (depth 10, 500 downstream nodes); measure dirty-mark pass. |
| **Full-text search (FTS5)** | < 15 ms (p95) | < 50 ms (p95) | Prefix + phrase queries against 5,000 notes (~25 MB text). |
| **Idle RAM (1,000 notes loaded)** | < 60 MB (RSS) | < 150 MB (tab heap + WASM) | Measure resident set size (RSS) 30 s after opening a 1,000-note DB. |
| **Idle CPU** | < 0.5% | < 0.5% | Sample CPU over 60 s with no user input and no pending AI jobs. |
| **Desktop binary / Web bundle size** | < 20 MB | < 5 MB gzipped (WASM + bundled fonts) | Release build with Cargo LTO + `opt-level = "z"`. |
