# Lamina

Lamina is a desktop vector-graphics editor. It has a Rust core, a GPU renderer built on Vello and wgpu, and a TypeScript user interface hosted in a Tauri 2 window.

> **Status: Phase 1 core, version 0.1.0.** The Rust crates, tests and UI code are written and pass their tests. The desktop window has **not been launched end to end yet**. See [Known limitations](#known-limitations) before you rely on it.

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
- **Scene model:** artboards, groups and vector paths in one scene graph, with fill and stroke styles, visibility and locking.
- **Undo and redo:** every edit is a command, and one gesture is one undo step.
- **Snapping:** whole-pixel grid, guides and anchors, with a 6-pixel screen threshold.
- **Rendering:** Vello on wgpu, with culling, a pixel grid at 800% zoom and above, and rulers. If the GPU device is lost, the renderer recreates it, falling back to a software adapter if needed.
- **Files:** the `.lamina` container is a SQLite database. Saves are atomic, with a 30-second autosave recovery file.
- **SVG export:** per artboard, with minify, decimal precision (0 to 6) and pixel-snap options.

## Architecture

The core crates are headless. They have no GPU or Tauri dependency, so they can be tested without a window.

| Crate | Role |
| --- | --- |
| `lamina-geom` | Anchors, sub-paths, auto-smooth spline solver, sculpting, align, simplify, primitive generators |
| `lamina-scene` | Scene graph (arena of nodes), transforms, hit-testing, rectangle queries, layer rows |
| `lamina-doc` | `Command`, `History` and `Document`, plus the command set and group and ungroup |
| `lamina-format` | `.lamina` save and open, migrations, autosave and recovery |
| `lamina-svg` | SVG export and atomic file writing |
| `lamina-editor` | Input events, Select, Quick Pen, Direct Selection and primitive tools, snapper |
| `lamina-render` | `Viewport` camera, Vello scene builder, overlays, wgpu renderer (this is the only crate that uses the GPU) |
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
- **Pixel grid:** appears at 800% zoom and above when the toggle is on.
- **Guides:** drag from a ruler into the canvas. Double-click a guide to remove it.

### Drawing with the Quick Pen

1. Select the Quick Pen tool.
2. Click to add smooth anchors. The handles are computed for you.
3. Hold Alt while clicking to add a corner anchor.
4. Double-click or Alt-click an existing anchor to switch it between smooth and corner.
5. Click the first anchor (with three or more anchors) to close the path, or press Enter to finish an open path.

### Saving and opening files

Open and Save As use a **text field where you type the file path**, for example `C:\Users\you\Documents\logo.lamina`. There is no native file picker yet.

If the app closes before you save, it offers to restore the autosave recovery file on the next launch.

### Exporting SVG

1. Press Ctrl+Shift+E or click **Export SVG**.
2. Type the destination path. `.svg` is added if missing.
3. Choose **Minify**, **Precision** (0 to 6 decimals) and **Pixel snap**.
4. Click Export. If the write fails, the error appears in the dialog and your document is unchanged.

Hidden nodes are not exported. The export is written to a temporary file and then renamed, so a failed export never leaves a partial file.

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

Test counts at the last full run: `lamina-app` 14, `lamina-doc` 10, `lamina-editor` 34, `lamina-format` 12, `lamina-geom` 24, `lamina-render` 21 unit plus 5 golden-image tests, `lamina-scene` 12, `lamina-svg` 9.

Notes:

- The golden-image tests compare Vello output with `resvg` rendering of the exported SVG. They need a wgpu adapter and print `SKIPPED: no wgpu adapter available` when none exists.
- `lamina-app` has a test that fails if `ui/src/bindings.ts` is out of date. To regenerate the file:

  ```powershell
  $env:LAMINA_UPDATE_BINDINGS = "1"
  cargo test -p lamina-app
  Remove-Item Env:LAMINA_UPDATE_BINDINGS
  ```

- The optional property-based tests listed in the spec are not written yet. Existing tests are unit tests plus a few small property tests.

## Benchmarks

```powershell
cargo bench -p lamina-render --bench frame
cargo bench -p lamina-format --bench open
```

Add `-- --quick` for a short run. The last quick results were CPU-side only:

| Benchmark | Result | Budget |
| --- | --- | --- |
| `frame_10k_nodes_warm` | about 4.9 ms | 16.6 ms (60 fps) |
| `first_frame_10k_nodes_cold` | about 13.9 ms | 2 s combined with open |
| `open_10k_nodes` | about 76.7 ms | 2 s combined with scene build |
| `preview_500_anchors_frame` | about 0.105 ms | 16 ms |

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
│   ├── lamina-editor/
│   └── lamina-app/         Tauri shell: tauri.conf.json, capabilities/, icons/
├── ui/                     Vite + TypeScript front end
│   └── src/                shell, toolbar, layers, properties, viewport, rulers, lifecycle, export
├── tests/                  Placeholder for cross-crate tests
├── .github/workflows/ci.yml
└── .kiro/specs/            Requirements, design and task list
```

## The `.lamina` file format

- A SQLite database with application id `LAMN` and `user_version` 1, a 4096-byte page size and `journal_mode=DELETE`.
- Tables: `meta`, `nodes` (MessagePack bodies, ordered by id), `assets` (empty for now) and `history` (the undo and redo stack, so undo works after reopening).
- Saving is deterministic. The same document gives the same bytes. No timestamps are stored.
- Saving writes `<file>.tmp`, syncs it, then renames it over the target. A failed save leaves the old file untouched.
- Opening checks the application id, `integrity_check`, the format version and the node data. A newer file version is rejected with a clear error. An older version is migrated on a temporary copy, and the original file is never changed.
- Autosave writes `<file>.recovery` every 30 seconds while the document has unsaved changes. A never-saved document uses `untitled.lamina.recovery` in the app data folder (`recovery` subfolder).

## CI

`.github/workflows/ci.yml` runs on pushes to `main` and on pull requests:

- **Rust job** on Windows, macOS and Linux: `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`. Linux installs the webkit, GTK and Vulkan packages that Tauri needs.
- **UI job** on Linux with Node 22: `npm install` and `npm run typecheck`.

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
| Rendering is very slow | No GPU adapter was found, so the software fallback is in use. Update your GPU driver. |
| Antivirus slows or blocks the first build | Exclude the project folder and `%USERPROFILE%\.cargo` from real-time scanning. |

## Known limitations

- **Not launched end to end.** The Rust and UI code compile and their tests pass. The desktop app itself, including the window surface, has not been run by hand.
- **GPU surface.** The wgpu surface is attached to the main window under the web view and the canvas is transparent. This may need a child window.
- **Packaging.** `cargo tauri build` has not been tried. The Tauri build on macOS and Linux and the CI workflow have not run yet.
- **No native dialogs.** Open, Save As and Export use a typed file path because the Tauri dialog plugin is not added.
- **Guides are UI-only.** The Rust snapper cannot see guides yet.
- **Properties panel** applies values to the whole selection and does not show the current style of the selected node.
- **Undo and Redo buttons** are always enabled.
- **Simplify** removes anchors and re-solves handles. It does not refit curves by least squares, so the result is less compact than the design describes.
- **Sculpting** turns the two end anchors of the sculpted segment to `Independent` so later solves keep the handles.
- **Locked groups** block selection of their children. The spec does not say either way.
- **Layers panel** lists the topmost node first.
- **Scene arena** uses a `BTreeMap` with a counter instead of `slotmap`, because undo needs stable ids that can be re-inserted. `peniko` and `slotmap` are listed in `lamina-scene` but unused, and cargo warns about them.
- **Node ids** cross the bridge as 32-bit integers because the TypeScript exporter rejects 64-bit ones.

## License

Dual licensed under MIT or Apache-2.0, as set in `Cargo.toml`. Add the `LICENSE-MIT` and `LICENSE-APACHE` files to the repository root if they are not there yet.
