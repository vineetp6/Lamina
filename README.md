# Lamina

Lamina is a desktop vector-graphics editor. It has a Rust core, a GPU renderer built on Vello and wgpu, and a TypeScript user interface hosted in a Tauri 2 window.

> **Status: Phase 6 (prototyping, accessibility, colour management, inspect and export), version 0.1.0.** The Rust crates, tests and UI code for Phases 1 to 6 are written. The Rust workspace tests pass (1,018 tests), clippy is clean and the UI builds. **Nothing has been run in a live window**: the desktop app, the GPU surface and every UI panel are untested by hand. See [Known limitations](#known-limitations) before you rely on it.

## Contents

1. [Features](#features)
2. [Architecture](#architecture)
3. [Install and run on Windows 11](#install-and-run-on-windows-11)
4. [Using the editor](#using-the-editor)
5. [Testing and quality checks](#testing-and-quality-checks)
6. [Benchmarks](#benchmarks)
7. [Project layout](#project-layout)
8. [The `.lamina` file format](#the-lamina-file-format)
9. [CI](#ci)
10. [Troubleshooting](#troubleshooting)
11. [Known limitations](#known-limitations)
12. [License](#license)

## Features

- **Drawing tools**
  - Select tool: click, Shift-click, marquee, move, scale, rotate, group (Ctrl+G) and ungroup (Ctrl+Shift+G).
  - Quick Pen: click for a smooth anchor, Alt-click for a corner anchor, click the first anchor to close. Smooth anchors get automatic tangent handles.
  - Direct Selection: edit anchors and handles, align, simplify, and delete anchors with reconnect.
  - Primitive tools: rectangle, rounded rectangle, ellipse, polygon, star and line. Shift constrains to a square or to 45° steps.
- **Suite extension:** boolean operations and Shape Builder, variable-width strokes, appearance stack, pattern and blend, symbols, warp and grids, trace and codes, smart guides, swatches and recolor, raster image loading, and workspaces. Each has a core module and a UI panel.
- **Raster and compositing (Phase 3)**
  - **Raster layers:** PNG, JPEG and WebP import into 256 px tiles with mip levels. Only visible tiles are decoded and uploaded, under an LRU budget for GPU residency.
  - **Compositor:** 15 blend modes plus layer opacity and fill opacity. Linear Burn is approximate on the GPU, because Vello has no exact equivalent. The CPU reference is exact.
  - **Masks:** raster masks with brush painting, feather and Refine Edge, and vector clip masks. Adjustment layers honor a raster mask on their node.
  - **Channels:** R, G, B and CMYK channel views, channel visibility, and alpha channels that store a selection and load it back exactly. Alpha channels are saved in the `.lamina` file.
  - **Smart Containers:** bitmap content with non-destructive perspective warp and live filters.
  - **Adjustments:** non-destructive adjustment layers (levels, exposure, invert and more) with `.cube` 3D LUT import. They run on the CPU per visible tile.
  - **Styles and filters:** layer styles and a filter set (blur, sharpen, frequency separation and others).
  - **Selections:** rectangular, elliptical, lasso, magic wand and quick selection, with grow, shrink, feather and invert.
  - **Brush engine:** pressure and spacing aware brush, eraser, alpha lock and selection clipping, with one undo step per stroke.
  - **Retouch:** clone, heal, liquify, mesh transform, perspective crop, and an Inpainting hook. The hook is a registry where an inpainter can be plugged in. No model ships with Lamina.
- **Layout and prepress (Phase 4)**
  - **Pages:** multi-page documents with spreads, parent pages, and margin, column, baseline and document grids.
  - **Text engine and fonts:** shaping, line breaking and hyphenation in `lamina-text`, with installed fonts discovered through a global font registry.
  - **Styles and GREP:** paragraph and character styles, plus GREP styles that apply a character style to matching text.
  - **Frames:** text threading across frames, text wrap around objects, a table of contents built from heading styles, and footnotes and endnotes.
  - **Tables:** cell content, spans, and header and footer rows.
  - **Data merge:** fields from CSV or JSON data fill text and image placeholders to produce merged records.
  - **Link watching:** linked files are watched on disk. A changed file reloads its Smart Container after a short delay.
  - **Brand guidelines:** a generated sheet of swatches, type and clear-space rules.
  - **Prepress:** dielines as named spot layers, ink separations, overprint, total area coverage (TAC) limits, a preflight report and a package command that collects the document, linked files and fonts.
  - **PDF export:** standard PDF, PDF/X-1a and PDF/X-4, with optional PDF/UA-1 or PDF/UA-2 tagging. Bleed, printer's marks and dielines are options. Output intents use generated ICC profiles. A profile rule that fails is returned as a list of violations and nothing is written.
- **Scene model:** artboards, groups and vector paths in one scene graph, with fill and stroke styles, visibility and locking.
- **Undo and redo:** every edit is a command, and one gesture is one undo step.
- **Snapping:** whole-pixel grid, guides and anchors, with a 6-pixel screen threshold.
- **Rendering:** Vello on wgpu, with culling, a pixel grid at 800% zoom and above, and rulers. The editor draws each frame offscreen and the page paints the returned pixels on a `<canvas>`; there is no window surface under the web view. Without a GPU adapter, or with `LAMINA_NO_GPU` set, frames use a CPU path that does not draw raster layers, smart containers, tables, effects, overlays or the pixel grid. If the GPU device is lost, the renderer recreates it, falling back to a software adapter if needed.
- **Files:** the `.lamina` container is a SQLite database. Saves are atomic, with a 30-second autosave recovery file.
- **SVG export:** per artboard, with minify, decimal precision (0 to 6) and pixel-snap options.

- **UX, components and design tokens (Phase 5)**
  - **Auto-layout:** Flex and Grid auto-layout on Frames, with a Frame tool (drag on the artboard to create one Frame as a single undoable step).
  - **Constraints:** pin constraints and breakpoints, so Frames resize with their parent.
  - **Components:** components with variants, properties, slots, overrides and a visual diff between a component and its instances.
  - **Design tokens:** W3C DTCG 2025.10 tokens with modes and bindings from node properties to tokens, plus DTCG import and export.
  - **Code export:** tokens export as CSS, Tailwind, SwiftUI, Compose and Android XML.
  - **Export of instances:** PDF and SVG export draw resolved Instances and token-bound values, not the raw component subtree.

- **Prototyping, accessibility, colour and handoff (Phase 6)**
  - **Interaction graph (`lamina-proto`):** an interaction has a source node, a trigger, optional conditions, ordered actions and a transition. Triggers are click, hover, press, drag, key, gamepad button, after-delay, scroll threshold, mouse enter and mouse leave. Actions are navigate, open, swap and close overlay, change variant, scroll to anchor, back, open URL and set variable. Variables are typed (true/false, number, text). Conditions are a small expression tree with no scripting engine behind it, and only `http` and `https` URLs are accepted.
  - **Interaction authoring (UI / Prototype workspace):** with the connect tool on, drag from a node to a frame to create a Click that navigates there. Each interaction can then be edited (trigger, conditions, actions, transition), and the panel lists variables and flows with start points. Every edit is one undoable command that is validated first.
  - **Motion:** Dissolve, Slide in, Slide out, Push and Smart Animate, which interpolates layers with matching name paths. Easing is linear, ease, ease in, ease out, ease in out, cubic Bezier, or a damped spring whose duration comes from its settling time.
  - **Play Mode:** a separate window that runs on a snapshot of the document, so closing it leaves the document unchanged. It supports scroll containers, sticky and fixed layers, device bezels and fit or fill scaling, and it runs interactions and updates variables.
  - **Connectors and sections:** elbow, curved and straight connectors that re-route when their frames move, and labelled collapsible sections. **Wireframe mode** is a view option.
  - **Review comments:** threaded comment pins stored in the `.lamina` file.
  - **Accessibility (`lamina-a11y`):** WCAG 2.2 audits for text contrast (AA or AAA), non-text contrast, target size (24 px, optionally 44 px and 48 dp), missing alt text, missing accessible names and duplicate order values. Issues come with one-click fixes where one exists. Alt text, the decorative flag, ARIA role, reading order and focus order are stored on each node.
  - **View-only accessibility tools:** colour vision simulation (protanopia, deuteranopia, tritanopia, achromatopsia) and a numbered reading or focus order overlay.
  - **Text-scale stress test:** flags text that is clipped or breaks its layout at 200% text size.
  - **Colour management:** working spaces sRGB, Display P3 and CMYK, a proof profile (built in or an ICC file chosen in a dialog), rendering intent and black point compensation. Soft proof and a gamut warning show the viewport as the proof profile would reproduce it. Both are view-only.
  - **Inspect Mode (`lamina-inspect`):** read-only measurements with distance redlines, token names shown in place of raw values, and snippets for CSS, Flexbox, Grid, Tailwind, SVG and motion (cubic-bezier, `@keyframes`, `transition` and spring). Annotations and spec pins on frames are undoable.
  - **Asset Slices:** named export regions at 1x, 2x, 3x, a custom DPI or a width, in PNG, JPG, WebP and AVIF.
  - **Animation export:** prototype transitions export as CSS keyframes or JSON.
  - **Job runner:** SVG, PDF, slice, package, trace, token and other long exports run in the background with progress and cancellation. A cancelled job leaves the document unchanged.
## Architecture

The core crates are headless. They have no GPU or Tauri dependency, so they can be tested without a window.

| Crate | Role |
| --- | --- |
| `lamina-geom` | Anchors, sub-paths, auto-smooth spline solver, sculpting, align, simplify, primitive generators, plus boolean, arrangement, stroke, width, pattern, blend, warp, grid, symbol, trace, fit and codes modules |
| `lamina-scene` | Scene graph (arena of nodes), transforms, hit-testing, rectangle queries, layer rows |
| `lamina-doc` | `Command`, `History` and `Document`, plus the command set and group and ungroup |
| `lamina-format` | `.lamina` save and open, migrations, autosave and recovery |
| `lamina-raster` | Raster image loading, tiled images and mip pyramids, LRU cache and scratch files, plus mask, selection, channels, brush, alpha lock, adjust, `.cube` LUT, filters, styles, retouch and smart container modules |
| `lamina-color` | Color spaces, swatches, contrast and recolor, ICC profiles, rendering intents, black point compensation, soft proof and gamut check |
| `lamina-svg` | SVG export and atomic file writing |
| `lamina-editor` | Input events, Select, Quick Pen, Direct Selection and primitive tools, Shape Builder, smart guides, plane snap, width tool, snapper |
| `lamina-render` | `Viewport` camera, Vello scene builder, overlays, raster tile drawing, compositor, adjustments, effects, mockup (Smart Container) drawing, prototype and Play Mode drawing, the accessibility view and soft-proof post-passes, an offscreen renderer, wgpu renderer (this is the only crate that uses the GPU) |
| `lamina-layout` | Pages, spreads, parent pages, grids, baseline grid, text frame threading and wrap, tables, table of contents, notes and data merge |
| `lamina-text` | Text shaping, line breaking, hyphenation, character and paragraph styles, GREP styles and the global font registry |
| `lamina-prepress` | Separations, overprint, total area coverage, preflight and packaging |
| `lamina-export` | PDF writer: Standard, PDF/X-1a, PDF/X-4, PDF/UA-1 and PDF/UA-2, with generated ICC profiles, plus Asset Slice encoding (PNG, JPG, WebP, AVIF) and CSS and JSON animation export |
| `lamina-system` | Components, variants, properties, slots, instance resolution, visual diff, design tokens with modes and bindings, DTCG import and export, code export, and the export flattening of Instances |
| `lamina-proto` | Prototype runtime: expression checker and evaluator, easing and springs, transition timelines and compositing, Smart Animate, and the interaction runtime that Play Mode drives |
| `lamina-a11y` | Accessibility audit: contrast, target size, alt text and accessible names, reading and focus order, text-scale stress test, colour vision simulation, and one-click `Fix` values |
| `lamina-inspect` | Inspect Mode: redlines and measurements, token view, CSS, Flexbox, Grid, Tailwind, SVG and motion snippets, and annotation pins |
| `lamina-app` | Tauri shell and a typed command bridge to the UI |

The UI lives in `ui/` (Vite and TypeScript). `ui/src/bindings.ts` is generated from the Rust types. Do not edit it by hand.

## Install and run on Windows 11

These steps assume a clean Windows 11 machine. Run all commands in **PowerShell**.

### Step 1. Check your hardware and Windows

- Windows 11 (any current build), 64-bit.
- A GPU with a current driver is recommended. Update it through Windows Update or your GPU vendor. Without a usable GPU, Lamina falls back to a software adapter, which is slow.
- About 10 GB of free disk space. The Rust build output is large.

### Step 2. Install Git

```powershell
winget install --id Git.Git -e
```

Close and reopen PowerShell afterwards.

### Step 3. Install the C++ build tools (MSVC)

Rust on Windows needs the Microsoft C++ linker. Tauri and the bundled SQLite build also need a C compiler.

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

This installs the "Desktop development with C++" workload. It is a large download. Restart your PC if the installer asks you to.

### Step 4. Install WebView2

Tauri uses the Microsoft Edge WebView2 runtime. It is already included in Windows 11. If you removed it, install it:

```powershell
winget install --id Microsoft.EdgeWebView2Runtime -e
```

### Step 5. Install Rust

```powershell
winget install --id Rustlang.Rustup -e
```

Close and reopen PowerShell, then check:

```powershell
rustup default stable
rustc --version
cargo --version
```

The workspace needs **Rust 1.89 or newer** (`rust-version = 1.89`). The repository's `rust-toolchain.toml` selects the `stable` channel with the `clippy` and `rustfmt` components, and rustup installs them for you on the first build.

Make sure you use the **MSVC** toolchain (the default on Windows):

```powershell
rustup show
```

The active toolchain should end in `-pc-windows-msvc`.

### Step 6. Install Node.js

The UI needs Node.js 22 (the version CI uses) and npm.

```powershell
winget install --id OpenJS.NodeJS.LTS -e
```

Close and reopen PowerShell, then check:

```powershell
node --version
npm --version
```

### Step 7. Get the source code

```powershell
git clone <your-repository-url> Lamina
cd Lamina
```

Replace `<your-repository-url>` with the URL of your repository. If you already have the folder, `cd` into it.

> **Tip:** keep the project in a path **without spaces** if you can, for example `C:\dev\Lamina`. The Tauri build script runs `windres` on the GNU toolchain and it fails on paths with spaces. The MSVC toolchain handles spaces, but a short path avoids surprises.

### Step 8. Install the UI dependencies

```powershell
cd ui
npm install
cd ..
```

### Step 9. Build the project

```powershell
cargo build --workspace
```

The first build downloads and compiles many crates (Tauri, wgpu, Vello, SQLite). Expect 10 to 30 minutes. Later builds are much faster.

### Step 10. Run the app in development mode

`tauri.conf.json` points the window at the Vite dev server (`http://localhost:5173`) and does not start it for you. Use **two PowerShell windows**.

**Window 1: start the UI dev server**

```powershell
cd ui
npm run dev
```

Leave it running. It should print `Local: http://localhost:5173/`.

**Window 2: start the desktop app**

```powershell
cd <path-to>\Lamina
cargo run -p lamina-app
```

A 1440 × 900 window titled **Lamina** should open and load the UI from the dev server.

If you start the app before the dev server, the window will be blank. Start Vite first, then restart the app.

### Step 11. Build a release installer (optional)

A packaged build embeds the UI, so it needs the production UI build and the Tauri CLI.

```powershell
# 1. Build the UI into ui/dist
cd ui
npm run build
cd ..

# 2. Install the Tauri CLI once
cargo install tauri-cli --version "^2" --locked

# 3. Build and bundle
cd crates\lamina-app
cargo tauri build
```

Installers (MSI and NSIS) are written under `target\release\bundle\`. The bundle targets are set to `all` in `tauri.conf.json`. The MSI needs the WiX toolset, which the Tauri CLI downloads automatically.

> This packaging path has not been tested on this project yet. If `cargo tauri build` fails, use the development steps above and open an issue with the error output.

### Updating later

```powershell
git pull
cd ui; npm install; cd ..
cargo build --workspace
```

## Using the editor

On first launch you get a new untitled document with one default artboard.

### Toolbar

New, Open, Save, Undo, Redo, Export SVG, tool buttons, and a pixel-grid toggle.

### Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| Ctrl+N | New document |
| Ctrl+O | Open document |
| Ctrl+S | Save |
| Ctrl+Shift+S | Save as |
| Ctrl+0 | Fit all Artboards in the view |
| Ctrl+1 | Zoom to 100% |
| Ctrl+Z | Undo |
| Ctrl+Shift+Z or Ctrl+Y | Redo |
| Ctrl+Shift+E | Export SVG |
| Ctrl+G | Group selection |
| Ctrl+Shift+G | Ungroup |
| Delete | Delete selected anchors (Direct Selection tool) |
| Enter or Escape | Finish the current Quick Pen path |
| Escape | Cancel a drag or a gesture in progress |

On macOS and Linux, use Cmd or Ctrl as appropriate. Shortcuts are ignored while a text field has focus.

### Viewport

- **Zoom:** Ctrl (or Cmd) + mouse wheel, anchored at the pointer. Range is 1% to 25,600%.
- **Scroll:** mouse wheel.
- **Pan:** middle mouse button drag, or Space + drag.
- **Fit and 100%:** Ctrl+0 fits all Artboards, Ctrl+1 sets zoom to 100%.
- **Pixel grid:** appears at 800% zoom and above when the toggle is on.
- **Guides:** drag from a ruler into the canvas. Double-click a guide to remove it.

### Drawing with the Quick Pen

1. Select the Quick Pen tool.
2. Click to add smooth anchors. The handles are computed for you.
3. Hold Alt while clicking to add a corner anchor.
4. Double-click or Alt-click an existing anchor to switch it between smooth and corner.
5. Click the first anchor (with three or more anchors) to close the path, or press Enter to finish an open path.

### Saving and opening files

Open, Save As and Export use native file dialogs.

**Save As formats:** `.lamina` (the document), PNG, JPEG, WebP (lossless only), AVIF, SVG and PDF. Only `.lamina` changes the document path and clears the unsaved state. An image, SVG or PDF is an export: the file is written, but the document keeps its path and its unsaved state.

### Panels and layout

The side panels are collapsible. Layers and Properties start open and the rest start collapsed. The state is remembered between launches. Click a panel title to open or close it. **Reset layout**, at the bottom of the side column, restores the default open and closed state.

If the app closes before you save, it offers to restore the autosave recovery file on the next launch.

### Exporting SVG

1. Press Ctrl+Shift+E or click **Export SVG**.
2. Pick the destination in the save dialog. `.svg` is added if missing.
3. Choose **Minify**, **Precision** (0 to 6 decimals) and **Pixel snap**.
4. Click Export. If the write fails, the error appears in the dialog and your document is unchanged.

Hidden nodes are not exported. The export is written to a temporary file and then renamed, so a failed export never leaves a partial file.

### Prototyping, accessibility and colour

These panels belong to workspaces. Switch workspace with the buttons in the tool bar.

- **Interactions** (UI / Prototype workspace). Click **Connect tool**, drag from a node to a frame, and release. A Click interaction that navigates to that frame appears in the list. Open it to change the trigger, add conditions, add actions or pick a transition and easing, then click **Save**. Add variables and flows (named start points) in the same panel. Start **Play** from the tool bar to try the prototype in a separate window.
- **Accessibility** (Vector and Inspect / Prepress workspaces). Choose a contrast level and the target-size options, then click **Run audit**. **Fix** applies the suggested change as one undoable step. The selection editor sets alt text, the decorative flag, role, reading order and focus order. The colour vision menu and the order overlay change the view only.
- **Colour management** (Vector and Inspect / Prepress workspaces). Pick the working space, a proof profile (a built-in one, or **ICC file...** to choose a file), the intent and black point compensation. These settings are saved with the document. **Soft proof** and **Gamut warning** are view-only switches.
- **Inspect** (Inspect / Prepress workspace). Select a node to read its measurements, token names and code snippets. Annotations and spec pins are added from the same panel.

The colour vision simulation, order overlay, soft proof and gamut warning are drawn by the backend into an offscreen copy of the viewport and shown over the canvas. They never change the document, and exports and saved files do not include them.

## Testing and quality checks

Run these from the repository root.

```powershell
# All Rust tests
cargo test --workspace

# Lints (CI fails on any warning)
cargo clippy --workspace --all-targets -- -D warnings

# UI type check and production build
cd ui
npm run typecheck
npm run build
```

Test counts at the last full run (1,018 in total, all passing): `lamina-a11y` 20, `lamina-app` 163, `lamina-color` 33, `lamina-doc` 137, `lamina-editor` 65, `lamina-export` 27 unit plus 8 open-format tests, `lamina-format` 26, `lamina-geom` 98, `lamina-inspect` 11 unit plus 11 snippet tests, `lamina-layout` 30, `lamina-prepress` 14, `lamina-proto` 41, `lamina-raster` 97, `lamina-render` 81 unit plus 5 golden-image and 5 golden-compositing tests, `lamina-scene` 34, `lamina-svg` 15, `lamina-system` 17 unit plus 8 component and 16 token tests, `lamina-text` 35 unit plus 21 layout tests. `cargo clippy --workspace --all-targets -- -D warnings` and `npm run build` in `ui/` are clean.

Notes:

- The golden-image tests compare Vello output with `resvg` rendering of the exported SVG. They need a wgpu adapter and print `SKIPPED: no wgpu adapter available` when none exists.
- **`LAMINA_NO_GPU`:** set this environment variable (any value) to skip GPU device creation, so rendering, export and Play Mode use the CPU paths and GPU-only tests skip. CI sets it, because GitHub runners have no GPU. To run the same way locally: `$env:LAMINA_NO_GPU = "1"; cargo test --workspace`. Run once without it to check the real GPU path.
- Tests in `lamina-app` that set or depend on `LAMINA_NO_GPU` or create a GPU device take a shared lock (`gpu_guard` in `crates/lamina-app/src/lib.rs`), so the variable cannot change under a test that is rendering.
- `lamina-app` has a test that fails if `ui/src/bindings.ts` is out of date. To regenerate the file:

  ```powershell
  $env:LAMINA_UPDATE_BINDINGS = "1"
  cargo test -p lamina-app
  Remove-Item Env:LAMINA_UPDATE_BINDINGS
  ```

- The optional property-based tests listed in the spec (56 properties in `design.md`) are **not written**. Existing tests are unit tests plus a few small property tests.
- No UI test exists. The TypeScript is checked by the compiler only.

## Benchmarks

```powershell
cargo bench -p lamina-render --bench frame
cargo bench -p lamina-format --bench open
cargo bench -p lamina-layout --bench layout
cargo bench -p lamina-raster --bench update
```

Add `-- --quick` for a short run. Release-style builds are large, so use a separate target directory and delete it afterwards: `$env:CARGO_PROFILE_BENCH_DEBUG="0"; cargo bench ... --target-dir C:\lamina-bench-target`.

### Performance

Quick results (`-- --quick`, debug info off, one Windows machine). Frame and layout rows are CPU-side only; GPU time is not included. Benchmarks that have a budget also print a `budget ...: median ... ms` line to stderr.

| Benchmark | Result | Budget |
| --- | --- | --- |
| `frame_10k_nodes_warm` | about 7.4 ms (median of 15 runs 6.6 to 8.5 ms) | 16.6 ms (60 Hz) met, 8.3 ms (120 Hz) borderline |
| `frame_1k_autolayout_1k_instances_warm` (about 7,000 nodes) | about 10.4 ms | 16.6 ms (60 Hz) |
| `first_frame_10k_nodes_cold` | about 16.1 ms | 2 s combined with open |
| `open_10k_nodes` | about 86 ms | 2 s combined with scene build |
| `save_10k_nodes` | about 108 ms | none |
| `layout_1k_autolayout_frames_full_solve` | about 7.6 ms | none |
| `layout_1k_autolayout_frames_one_dirty` | about 0.9 ms | none |
| `tile_decode_256px` | about 7.6 us | none |
| `preview_500_anchors_frame` | about 0.04 ms | 16 ms |
| `update_2048/adjustment_hue_saturation` (2048x2048, CPU) | about 128 ms | 50 ms, not met |
| `update_2048/adjustment_levels` (CPU) | about 530 ms | 50 ms, not met |
| `update_2048/layer_styles` (CPU) | about 1.1 s | 50 ms, not met |
| `update_2048/filter_gaussian_blur_r4` (CPU) | about 2.2 s | 50 ms, not met |
| `update_2048/filter_unsharp_mask` (CPU) | about 610 ms | 50 ms, not met |

The 50 ms parameter-update budget (Req 58) is for the GPU compositor. The CPU reference paths in `lamina-raster` exist for correctness and export, run single-threaded, and miss it on a full 2048x2048 layer, so no timing assertion is made for them. The adjustment rows also include cloning the 64 MB pixel buffer on each run.

The 120 Hz row varies between runs around the 8.3 ms budget, so it is reported and not asserted.

What this table does not show:

- **Req 58.3 is not met by the CPU path.** Every CPU reference adjustment, style and filter row above is over the 50 ms budget on a 2048x2048 layer. The GPU compositor path that is meant to meet it has **not been benchmarked**.
- **No GPU time is measured.** The frame rows time scene building on the CPU. Real frame rate in a window is unknown.
- **Phase 6 has no benchmark of its own.** Play Mode drawing, the colour vision and soft-proof passes, and the interaction runtime are not timed. The view-effects frame is a full offscreen render plus a CPU pass per request, so it will be slower than the canvas.
- The numbers were measured before Phase 6 landed and were not re-run for this release.

## Project layout

```text
Lamina/
├── Cargo.toml              Workspace and pinned dependency versions
├── rust-toolchain.toml     Stable toolchain with clippy and rustfmt
├── crates/
│   ├── lamina-geom/
│   ├── lamina-scene/
│   ├── lamina-doc/
│   ├── lamina-format/      benches/open.rs
│   ├── lamina-render/      benches/frame.rs, tests/golden.rs
│   ├── lamina-svg/
│   ├── lamina-raster/
│   ├── lamina-color/
│   ├── lamina-editor/
│   ├── lamina-layout/
│   ├── lamina-text/
│   ├── lamina-prepress/
│   ├── lamina-export/
│   ├── lamina-system/
│   ├── lamina-proto/       Prototype runtime and transitions
│   ├── lamina-a11y/        Accessibility audit
│   ├── lamina-inspect/     Inspect Mode
│   └── lamina-app/         Tauri shell: tauri.conf.json, capabilities/, icons/
├── ui/                     Vite + TypeScript front end
│   └── src/                shell, toolbar, layers, properties, viewport, rulers, lifecycle, export, pdfexport, pages, text, tables, datamerge, brand, preflight, separations, package, boolean, appearance, patternblend, symbols, warp, trace, swatches, recolor, shapebuilder, smartguides, workspaces, interactions, a11y, colour, viewfx, play, inspect, connectors, sections, comments, slices, jobs
├── tests/                  Placeholder for cross-crate tests
├── .github/workflows/ci.yml
└── .kiro/specs/            Requirements, design and task list
```

## The `.lamina` file format

- A SQLite database with application id `LAMN` and `user_version` 1, a 4096-byte page size and `journal_mode=DELETE`.
- Tables: `meta`, `nodes` (MessagePack bodies, ordered by id), `entities` (swatches, styles, symbols, alpha channels and other document-level records), `blobs` and `tiles` (raster tiles, masks and alpha channel data, keyed by BLAKE3 hash) and `history` (the undo and redo stack, so undo works after reopening).
- Saving is deterministic. The same document gives the same bytes. No timestamps are stored.
- Saving writes `<file>.tmp`, syncs it, then renames it over the target. A failed save leaves the old file untouched.
- Opening checks the application id, `integrity_check`, the format version and the node data. A newer file version is rejected with a clear error. An older version is migrated on a temporary copy, and the original file is never changed.
- Autosave writes `<file>.recovery` every 30 seconds while the document has unsaved changes. A never-saved document uses `untitled.lamina.recovery` in the app data folder (`recovery` subfolder).

## CI

`.github/workflows/ci.yml` runs on pushes to `main` and on pull requests:

CI is Windows only, because the app targets Windows 11. There is one job on `windows-latest` with `LAMINA_NO_GPU=1` set (the runners have no GPU). It uses Node 22 and runs, in order:

- `npm ci` and `npm run build` in `ui/` (the Tauri build embeds `ui/dist`).
- `cargo test --workspace`.
- `cargo clippy --workspace --all-targets -- -D warnings`.

## Troubleshooting

| Problem | Fix |
| --- | --- |
| `link.exe not found` | Install the C++ build tools (Step 3), restart PowerShell, and make sure `rustup show` lists the MSVC toolchain. |
| `error: linker ... Invalid bfd target` or `windres` errors | You are on the GNU toolchain with a 32-bit MinGW. Switch to MSVC: `rustup default stable-x86_64-pc-windows-msvc`. |
| `windres` fails on a path with spaces | Move the project to a path without spaces, or set `--target-dir` to a path without spaces, for example `cargo build --target-dir C:\lamina-target`. |
| The app window is blank or shows a connection error | The Vite dev server is not running. Start `npm run dev` in `ui/` first, then restart `cargo run -p lamina-app`. |
| `Port 5173 is already in use` | Close the other process using 5173. The Tauri config expects exactly that port. |
| `rustc` is older than 1.89 | Run `rustup update stable`. |
| `specta`, `tauri-specta` or `specta-typescript` version errors | These are pinned with `=`. Do not run `cargo update` on them. Bump `specta`, `tauri-specta` and `specta-typescript` together. |
| The bindings test fails with a stale `bindings.ts` | Regenerate it as shown under [Testing](#testing-and-quality-checks). |
| Rendering is very slow, or the canvas lacks raster layers, tables or overlays | No GPU adapter was found (or `LAMINA_NO_GPU` is set), so frames are drawn on the CPU. Update your GPU driver and clear the variable. |
| Antivirus slows or blocks the first build | Exclude the project folder and `%USERPROFILE%\.cargo` from real-time scanning. |

## Known limitations

- **Not launched end to end.** The Rust and UI code compile and their tests pass. The desktop app itself, including the window surface, has not been run by hand.
- **CPU fallback frames.** When no GPU adapter is available (or `LAMINA_NO_GPU` is set), the editor frame is drawn on the CPU. That path draws the canvas colour, Artboard fills and vector content only. Raster layers, smart containers, tables, effects, overlays and the pixel grid are not drawn.
- **Packaging.** `cargo tauri build` has not been tried. The Tauri build on macOS and Linux and the CI workflow have not run yet.
- **Raster limits.** Adjustments, masks on adjustments and filters run on the CPU per visible tile, so very large zoomed-out views of adjusted layers are slower than a GPU pass would be. Linear Burn is approximate on the GPU. Vector content is not affected by adjustment layers. Vector masks on adjustment layers are ignored.
- **Properties panel** applies values to the whole selection and does not show the current style of the selected node.
- **Simplify** removes anchors and re-solves handles. It does not refit curves by least squares, so the result is less compact than the design describes.
- **Sculpting** turns the two end anchors of the sculpted segment to `Independent` so later solves keep the handles.
- **Locked groups** block selection of their children. The spec does not say either way.
- **Layers panel** lists the topmost node first.
- **Scene arena** uses a `BTreeMap` with a counter instead of `slotmap`, because undo needs stable ids that can be re-inserted. `peniko` and `slotmap` are listed in `lamina-scene` but unused, and cargo warns about them.
- **Separations** are drawn by a CPU rasteriser, so large documents separate slowly.
- **PDF/X-1a** rejects a document that uses transparency and lists the offending nodes. It does not flatten transparency.
- **PDF/UA-2** is written on a PDF 1.x file structure, not on PDF 2.0.
- **Spot colours:** swatches have no spot flag. Spot inks come from Dielines only.
- **Components and tokens cannot be renamed or deleted.** There is no rename or delete command for either yet.
- **Override paths use node names.** An override is keyed by the names of the nodes along its path, so renaming a node inside a component detaches its overrides.
- **Alias tokens export as a path.** A token that holds Alias(TokenId) is written to DTCG and code targets as a reference path, so it follows the target's name, not its id.
- **Node ids** cross the bridge as 32-bit integers because the TypeScript exporter rejects 64-bit ones.

### Phase 6 limitations

- **Nothing has been run in a live window.** Play Mode, interaction authoring, the accessibility and colour panels, Inspect Mode and the job tray have only been exercised through Rust tests and the TypeScript compiler. Expect UI bugs on first launch.
- **Req 58.3 (50 ms updates) is not met by the CPU path.** CPU reference adjustment, style and filter paths exceed the 50 ms budget on a 2048x2048 layer. The GPU compositor path is unbenchmarked, so it is not known whether it meets the budget.
- **View effects are not GPU shaders.** The colour vision simulation, soft proof and gamut warning run on the CPU over an offscreen copy of the viewport. That copy is drawn at logical resolution, so it looks soft on high-DPI displays, and it is redrawn on each camera or document change. The spec asks for the colour vision filter on the GPU.
- **Lossy WebP is unavailable.** The bundled encoder writes lossless WebP only, and a lossy WebP slice is rejected with an error.
- **Animation export** writes CSS keyframes and JSON only. There is no video or GIF export.
- **PDF/X-1a rejects transparency.** It lists the offending nodes and writes nothing. It does not flatten.
- **PDF/UA-2** is written on a PDF 1.x file structure, not PDF 2.0.
- **No SVG or PDF import.** SVG, PDF/X and PDF/UA are written, and DTCG JSON is read and written, but SVG and PDF files cannot be opened.
- **Interaction editor limits.** Conditions are shown as `variable op value`. A condition or a set-variable expression that does not fit that shape (possible in a hand-made file) is kept on edit but cannot be seen or changed in the panel. A flow can be added but not renamed or removed.
- **One-click accessibility fixes** cover text and fill or stroke colour, minimum size of a frame, and the decorative flag. A target that is not a frame must be resized by hand. A text colour fix sets one colour over the whole text.
- **CMYK soft proof** uses a generic built-in CMYK profile unless you pick an ICC file. Without a real press profile the preview is an approximation.
- **Property tests not written.** The optional property tests (56 properties in `design.md`) are not written.

## License

Dual licensed under MIT or Apache-2.0, as set in `Cargo.toml`. Add the `LICENSE-MIT` and `LICENSE-APACHE` files to the repository root if they are not there yet.

## Download a Windows build (GitHub Actions)

The `Release (Windows)` workflow (`.github/workflows/release-windows.yml`) builds the app on a Windows runner, so you do not need Rust or Node installed.

1. Push the repository to GitHub, then open **Actions > Release (Windows) > Run workflow**. A build takes roughly 20 to 40 minutes.
2. When it finishes, open the run and download the **lamina-windows-x64** artifact. It contains:
   - `Lamina-<version>-portable-x64.zip`: unzip and run `Lamina.exe`. No installation.
   - `Lamina_<version>_x64-setup.exe`: NSIS installer.
   - `Lamina_<version>_x64_en-US.msi`: MSI installer.
   - `SHA256SUMS.txt`: checksums.
3. To attach the files to a draft GitHub Release, push a tag (`git tag v0.1.0; git push origin v0.1.0`) or tick **create_release** and enter a tag when running the workflow by hand.

The builds are not code-signed, so Windows SmartScreen may show "Windows protected your PC". Choose **More info > Run anyway**. The app needs the Microsoft Edge WebView2 runtime, which Windows 11 includes.

This workflow has not been run yet. If a step fails, the run log shows which one.
