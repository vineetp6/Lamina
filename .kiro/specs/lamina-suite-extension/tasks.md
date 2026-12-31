# Implementation Plan: Lamina Suite Extension

## Overview

Work proceeds in the order of the six-phase plan. Each phase ends with a checkpoint and ships a working vertical slice. All logic crates are headless Rust and are tested with `cargo test`. Tasks marked with `*` are optional property or example tests and can be skipped for a faster first pass. Build on Windows with the GNU toolchain notes from the Phase 1 README if MSVC is unavailable, and keep target directories free of spaces.

## Tasks

- [x] 1. Phase 1 completion: Quick Pen and editor gaps
  - [x] 1.1 Implement de Casteljau insertion and healing delete in `lamina-geom`
    - Add `insert_anchor_at(path, seg, t)` with nearest-point projection (32 samples, then Newton refinement), t clamped to `[0.001, 0.999]`
    - Reuse `delete_anchors` for healing delete
    - _Requirements: 1.1, 1.2, 1.3, 2.1, 2.6_
  - [ ]* 1.2 Write property test for subdivision preserving the curve
    - **Property 1: Subdivision preserves the curve**
    - **Validates: Requirements 1.1, 1.2**
  - [ ]* 1.3 Write property test for healing delete continuity
    - **Property 2: Healing delete keeps continuity**
    - **Validates: Requirements 2.1**
  - [x] 1.4 Extend Quick Pen with segment hover, click insertion, resume, close and handle override
    - Add `InsertAnchor` command, endpoint resume and opposite-end close, Ctrl/Cmd drag to Independent, symmetric mode
    - Each action is one Command
    - _Requirements: 1.4, 1.5, 2.2, 2.3, 2.4, 2.5_
  - [ ]* 1.5 Write property test for symmetric handles
    - **Property 3: Symmetric handles**
    - **Validates: Requirements 2.5**
  - [x] 1.6 Implement smart guides and guide-aware snapping
    - Add `SmartGuides` (edge, centre and equal-spacing detection, 6 px threshold) to `lamina-editor`
    - Add bridge commands to set guides and pass them to the Snapper; add Alt distance measurements
    - _Requirements: 3.1, 3.2, 3.3, 3.4, 3.5, 34.4_
  - [ ]* 1.7 Write property test for smart guide detection
    - **Property 4: Smart guide detection**
    - **Validates: Requirements 3.1, 3.2, 34.4**
  - [x] 1.8 Add native dialogs and UI state fixes
    - Add the Tauri dialog plugin behind a `FileDialog` trait; replace typed paths for Open, Save As and Export
    - Make Undo and Redo return and emit `can_undo` and `can_redo`; add a style getter and show current fill and stroke
    - _Requirements: 4.1, 4.2, 4.3, 4.4, 4.5_
  - [x] 1.9 Implement extended primitives
    - Per-corner radii, squircle smoothing, arc, pie, spiral, Convert to Path command, live corner widget
    - _Requirements: 5.1, 5.2, 5.3, 5.4, 5.5, 5.6_
  - [ ]* 1.10 Write property test for primitive bounds
    - **Property 5: Primitive bounds**
    - **Validates: Requirements 5.1, 5.2**
  - [x] 1.11 Checkpoint: Phase 1 completion
    - Ensure all tests pass, ask the user if questions arise.

- [x] 2. Unified scene graph v2 and `.lamina` format v2
  - [x] 2.1 Extend `lamina-scene` node kinds and document entities
    - Add the `NodeKind` variants, `Appearance`, `A11yMeta`, `TokenBinding`, mode override, mask reference and the document-level entity tables from the design
    - _Requirements: 6.1, 6.2, 6.3_
  - [x] 2.2 Implement reference purging and cycle checks
    - Add `PurgeRefs` inside delete Commands and cycle detection for reparent, instance, symbol and alias edits
    - _Requirements: 6.4, 6.5, 46.5_
  - [ ]* 2.3 Write property tests for reference purging and cycle rejection
    - **Property 6: No dangling references**
    - **Property 7: Cycle rejection**
    - **Validates: Requirements 6.4, 6.5, 46.5**
  - [x] 2.4 Implement the blob store, tiles table and schema v2 migration in `lamina-format`
    - BLAKE3 content addressing, `entities`, `blobs`, `asset_refs`, `tiles`, `snapshots` tables, v1 to v2 migration on a copy
    - _Requirements: 8.1, 8.2, 8.7_
  - [x] 2.5 Implement incremental save, snapshots and branches
    - Per-row revision counters, changed-rows-only saves, compaction, named Snapshots, restore as a new branch
    - _Requirements: 8.3, 8.4, 8.5, 8.6_
  - [ ]* 2.6 Write property tests for the file format
    - **Property 8: Document and snapshot round trip**
    - **Property 9: Deterministic save and blob deduplication**
    - **Property 10: Incremental save equals full save**
    - **Validates: Requirements 6.3, 8.1, 8.2, 8.3, 8.4, 8.5, 8.6, 28.3, 50.1, 52.3**
  - [x] 2.7 Add the optional `SyncProvider` trait and workspace preference
    - Default provider is none; persist the active Workspace; add a mock provider test
    - _Requirements: 7.2, 7.4, 8.8, 8.9_
  - [x] 2.8 Implement the tile pyramid, scratch cache and GPU tile eviction
    - 256 px tiles, lazy decode on a worker pool, LRU GPU cache, scratch path and quota prefs with temp-dir fallback
    - _Requirements: 9.1, 9.2, 9.3, 9.4, 9.5, 9.6_
  - [ ]* 2.9 Write property tests for tile coverage and cache eviction
    - **Property 11: Tile coverage**
    - **Property 12: Cache eviction**
    - **Validates: Requirements 9.1, 9.3, 9.5**
  - [x] 2.10 Add workspace switching to the UI
    - Five Workspaces with tool and panel sets over one Document; selection works in all of them
    - _Requirements: 7.1, 7.2, 7.3, 7.4_
  - [x] 2.11 Checkpoint: scene graph and file format v2
    - Ensure all tests pass, ask the user if questions arise.

- [x] 3. Phase 2: Brand vector craft and colour system
  - [x] 3.1 Implement Boolean operations in `lamina-geom`
    - Flatten, operate, refit with the Schneider fitter; Union, Subtract, Intersect, Exclude, Divide; non-destructive `GeometryOp::Boolean` and destructive mode as one Command
    - _Requirements: 10.1, 10.2, 10.3, 10.4, 10.5_
  - [ ]* 3.2 Write property test for Boolean identities
    - **Property 13: Boolean identities**
    - **Validates: Requirements 10.1**
  - [x] 3.3 Implement the Shape Builder tool
    - Planar arrangement of selected shapes, merge by drag, Alt to remove, one Command on release
    - _Requirements: 11.1, 11.2, 11.3, 11.4_
  - [x] 3.4 Implement the Appearance Stack
    - Ordered fills, strokes, effects; inside, centre and outside alignment; caps, joins, dashes, arrowheads; offset path; Expand Appearance; renderer support
    - _Requirements: 12.1, 12.2, 12.3, 12.4, 12.5, 12.6_
  - [ ]* 3.5 Write property tests for stroke alignment and offset
    - **Property 14: Inside stroke stays inside**
    - **Property 15: Offset distance**
    - **Validates: Requirements 12.2, 12.4**
  - [x] 3.6 Implement the Variable Width tool
    - PCHIP width profiles, outline generation, saved profiles, SVG export as filled outline
    - _Requirements: 13.1, 13.2, 13.3, 13.4, 13.5_
  - [ ]* 3.7 Write property test for width interpolation
    - **Property 16: Width interpolation is bounded**
    - **Validates: Requirements 13.3**
  - [x] 3.8 Implement Symbols, the Pattern Editor and the Blend tool
    - Symbol library with instances, overrides and reset; Grid, Brick and Hex tiles; blend with anchor resampling
    - _Requirements: 14.1, 14.2, 14.3, 14.4, 14.5, 15.1, 15.2, 15.3, 15.4, 16.1, 16.2, 16.3, 16.4, 16.5_
  - [ ]* 3.9 Write property tests for symbols, patterns and blends
    - **Property 17: Symbol instances track the definition**
    - **Property 18: Pattern periodicity**
    - **Property 19: Blend steps and endpoints**
    - **Validates: Requirements 14.2, 14.4, 15.3, 16.1, 16.2, 16.3, 16.5**
  - [x] 3.10 Implement envelope and mesh warp and Perspective Grids
    - Coons or bilinear mesh warp with expand and non-destructive modes; one, two, three-point and isometric grids with plane-aware snapping
    - _Requirements: 17.1, 17.2, 17.3, 17.4, 18.1, 18.2, 18.3, 18.4_
  - [ ]* 3.11 Write property test for plane snapping
    - **Property 20: Plane snapping**
    - **Validates: Requirements 18.2**
  - [x] 3.12 Implement Image Trace and the QR and barcode generator
    - Threshold and quantise, boundary tracing, shared Schneider simplification; QR, Code 128, EAN-13, UPC-A
    - _Requirements: 19.1, 19.2, 19.3, 19.4, 20.1, 20.2, 20.4, 20.5_
  - [ ]* 3.13 Write property tests for trace and QR
    - **Property 21: Trace fidelity**
    - **Property 22: QR round trip**
    - **Validates: Requirements 19.2, 20.3**
  - [x] 3.14 Create `lamina-color` with spaces, swatches and Recolor
    - sRGB, Display P3, CMYK, Lab and OKLab; open swatch books authored by us; spot swatches with Lab and CMYK fallback; linked Swatches; harmony wheel with contrast lock
    - _Requirements: 21.1, 21.2, 21.3, 21.4, 22.1, 22.2, 22.3, 22.4, 57.1_
  - [ ]* 3.15 Write property tests for swatches and recolor
    - **Property 23: Swatch binding**
    - **Property 24: Recolor**
    - **Validates: Requirements 21.1, 21.3, 22.2, 22.3**
  - [x] 3.16 Add Phase 2 UI panels and bridge commands
    - Boolean toolbar, appearance panel, symbols, patterns, swatches and recolor panels
    - _Requirements: 10.1, 12.1, 14.1, 21.1, 22.1_
  - [x] 3.17 Checkpoint: Phase 2
    - Ensure all tests pass, ask the user if questions arise.

- [x] 4. Phase 3: Raster compositing, retouching and mockups
  - [x] 4.1 Create `lamina-raster` with tiled raster layers
    - Tile storage in the blob store, `RasterLayer` node, import PNG, JPG, WebP
    - _Requirements: 9.1, 9.2, 23.4_
  - [x] 4.2 Implement the GPU compositor
    - Offscreen RGBA16F targets, 15 blend modes, opacity and fill opacity, nested groups, alpha lock
    - _Requirements: 23.1, 23.2, 23.3, 23.4, 23.5_
  - [ ]* 4.3 Write property tests for blend modes, alpha lock and group flattening
    - **Property 25: Blend mode formulas**
    - **Property 26: Alpha lock and mask isolation**
    - **Property 27: Group flattening**
    - **Validates: Requirements 23.1, 23.3, 23.4, 24.3**
  - [x] 4.4 Implement masks and the Channels panel
    - Paintable raster masks, vector clipping masks, Refine Edge with feather and hair detection, save and load alpha channels
    - _Requirements: 24.1, 24.2, 24.3, 24.4, 24.5, 25.1, 25.2, 25.3, 25.4_
  - [ ]* 4.5 Write property test for channel round trip
    - **Property 28: Channel round trip**
    - **Validates: Requirements 25.2, 25.3**
  - [x] 4.6 Implement Smart Containers and perspective mockups
    - Embedded and linked content, filter stack, quad and mesh warp, content swap, sub-document editing, missing link placeholder
    - _Requirements: 26.1, 26.2, 26.3, 26.4, 26.5_
  - [ ]* 4.7 Write property test for content swap
    - **Property 29: Smart Container content swap**
    - **Validates: Requirements 26.3**
  - [x] 4.8 Implement Adjustment Layers
    - Curves, Levels, HSL, Selective Colour, Exposure, Black and White, `.cube` LUT parser, Gradient Map, mask support
    - _Requirements: 27.1, 27.2, 27.3, 27.4_
  - [ ]* 4.9 Write property test for adjustments
    - **Property 30: Adjustment identity and mask**
    - **Validates: Requirements 27.1, 27.3, 27.4**
  - [x] 4.10 Implement Layer Styles and Smart Filters
    - Shadow, glow, overlay, stroke, bevel; Gaussian, motion, radial blur, Unsharp Mask, Smart Sharpen, High Pass, Film Grain; Frequency Separation; CSS export of style parameters
    - _Requirements: 28.1, 28.2, 28.3, 28.4, 29.1, 29.2, 29.3, 29.4_
  - [ ]* 4.11 Write property test for frequency separation and source immutability
    - **Property 31: Frequency separation recombines**
    - **Validates: Requirements 29.3, 29.4**
  - [x] 4.12 Implement selection tools
    - Marquee, Lasso, Polygonal and Magnetic Lasso, Magic Wand, Colour Range, Luminance Range, Quick Mask, add and subtract
    - _Requirements: 30.1, 30.2, 30.3, 30.4_
  - [ ]* 4.13 Write property test for the magic wand and selection algebra
    - **Property 32: Magic wand and selection algebra**
    - **Validates: Requirements 30.2, 30.4**
  - [x] 4.14 Implement the Brush Engine and tone tools
    - Pressure dynamics, spacing, scatter, jitter, custom tips and import hook, Eraser, Dodge, Burn, Sponge, Smudge, one Command per stroke
    - _Requirements: 31.1, 31.2, 31.3, 31.4, 31.5, 31.6_
  - [ ]* 4.15 Write property test for brush dynamics
    - **Property 33: Brush dynamics**
    - **Validates: Requirements 31.1, 31.2**
  - [x] 4.16 Implement retouching tools and the Inpainting hook
    - Healing, Spot Healing, Clone, Liquify, Puppet Warp, Mesh Transform, Perspective Crop, `Inpainter` trait with none default
    - _Requirements: 32.1, 32.2, 32.3, 32.4, 32.5, 32.6_
  - [ ]* 4.17 Write property test for perspective crop
    - **Property 34: Perspective crop corners**
    - **Validates: Requirements 32.3**
  - [x] 4.18 Add Pixel workspace UI and golden-image tests
    - Layers, masks, adjustments, styles, brush and selection panels; CPU reference comparisons for compositor and filters
    - _Requirements: 23.5, 27.2, 29.2_
  - [x] 4.19 Checkpoint: Phase 3
    - Ensure all tests pass, ask the user if questions arise.

- [x] 5. Phase 4: Editorial layout, typography and prepress
  - [x] 5.1 Create `lamina-layout` page model
    - Spreads, free artboards, Parent Pages with overrides, page and section numbering, margins, columns, gutters, row grids, baseline grid
    - _Requirements: 33.1, 33.2, 33.3, 33.4, 33.5, 34.1, 34.2, 34.3_
  - [ ]* 5.2 Write property tests for pages and grids
    - **Property 35: Parent page cascade**
    - **Property 36: Grid geometry and baseline snap**
    - **Validates: Requirements 33.2, 33.3, 33.4, 33.5, 34.1, 34.3**
  - [x] 5.3 Create `lamina-text` shaping and layout
    - rustybuzz and skrifa, variable axes, OpenType features, bidi, Indic shaping, Knuth-Plass justification, hyphenation, optical margins, drop caps, point, area and path text, outlines
    - _Requirements: 35.1, 35.2, 35.3, 36.1, 36.2, 36.3, 36.4, 36.6, 36.7_
  - [x] 5.4 Implement styles, threading, wrap, TOC and footnotes
    - Paragraph, Character and Object Styles, GREP styles, threaded frames, text wrap, TOC, footnotes and endnotes, overset indicator, Glyph Picker
    - _Requirements: 35.4, 36.5, 37.1, 37.2, 37.3, 37.4, 37.5, 37.6, 37.7_
  - [ ]* 5.5 Write property tests for text
    - **Property 37: Text flow**
    - **Property 38: Style resolution and GREP**
    - **Property 39: Text wrap exclusion**
    - **Validates: Requirements 35.4, 36.6, 37.1, 37.2, 37.4, 37.5**
  - [x] 5.6 Implement tables, Data Merge and link watching
    - Styled tables with repeating headers, CSV and JSON merge, file watcher for linked assets
    - _Requirements: 38.1, 38.2, 38.3, 38.4, 38.5_
  - [ ]* 5.7 Write property test for data merge
    - **Property 40: Data merge**
    - **Validates: Requirements 38.3, 38.5**
  - [x] 5.8 Implement the brand guidelines generator and Dielines
    - Generator pages from swatches, tokens, styles and logo symbols; Dieline tags excluded from artwork
    - _Requirements: 39.1, 39.2, 39.3_
  - [ ]* 5.9 Write property test for production layer exclusion
    - **Property 41: Production layers excluded**
    - **Validates: Requirements 39.3**
  - [x] 5.10 Create `lamina-prepress`
    - Overprint preview, separations, TAC heat map, registration and rich-black checks, Preflight rules, Package with font licence handling
    - _Requirements: 40.1, 40.2, 40.3, 40.4, 40.5, 40.6_
  - [ ]* 5.11 Write property test for TAC and preflight maths
    - **Property 42: TAC and preflight maths**
    - **Validates: Requirements 40.2, 40.4**
  - [x] 5.12 Create `lamina-export` PDF writer
    - PDF 1.7 writer, PDF/X-1a and PDF/X-4 validation, trim, bleed and marks, spot colour layers for Dielines, tagged PDF for PDF/UA-1 and PDF/UA-2, font embedding
    - _Requirements: 39.4, 55.1, 55.2, 55.3, 55.4, 55.5_
  - [x] 5.13 Add Layout and Inspect/Prepress workspace UI
    - Page panel, parent pages, text panels, preflight panel, separations view, package dialog
    - _Requirements: 7.1, 33.1, 40.4, 40.5_
  - [x] 5.14 Checkpoint: Phase 4
    - Ensure all tests pass, ask the user if questions arise.

- [x] 6. Phase 5: UX auto-layout, components and design tokens
  - [x] 6.1 Implement the Auto-Layout engine in `lamina-layout`
    - Flex and Grid, gap, padding, alignment, space-between, wrap, hug, fill, fixed, min and max, z-index, absolute positioning, overflow flag, incremental recompute
    - _Requirements: 41.1, 41.2, 41.3, 41.4, 41.5, 41.6, 41.7, 41.8_
  - [ ]* 6.2 Write property tests for auto-layout
    - **Property 43: Auto-layout invariants**
    - **Property 44: Incremental layout equals full layout**
    - **Validates: Requirements 41.2, 41.3, 41.4, 41.5, 41.6, 41.7, 41.8**
  - [x] 6.3 Implement pin constraints and breakpoints
    - Eight pin modes, resize propagation, default Breakpoints, live resize
    - _Requirements: 42.1, 42.2, 42.3, 42.4_
  - [ ]* 6.4 Write property test for pin constraints
    - **Property 45: Pin constraints**
    - **Validates: Requirements 42.1, 42.2**
  - [x] 6.5 Create `lamina-system` components
    - Main Components, Instances with overrides and reset, nested instances, Variant Matrix, Boolean, Text and Instance Swap properties, slots, visual diff
    - _Requirements: 43.1, 43.2, 43.3, 43.4, 43.5, 43.6, 43.7_
  - [ ]* 6.6 Write property test for instance resolution
    - **Property 46: Instance resolution**
    - **Validates: Requirements 43.1, 43.3, 43.7**
  - [x] 6.7 Implement W3C DTCG 2025.10 tokens and modes
    - Token tree, aliases, `$extends`, composite types, collections with Modes, mode override on frames, bindings
    - _Requirements: 44.1, 44.2, 44.3, 44.4, 44.5, 44.6_
  - [ ]* 6.8 Write property test for token resolution
    - **Property 47: Token resolution**
    - **Validates: Requirements 44.4, 44.5, 44.6**
  - [x] 6.9 Implement token import and export
    - DTCG import and export, CSS custom properties, Tailwind config, SwiftUI, Compose and Android XML, error location reporting
    - _Requirements: 45.1, 45.2, 45.3, 45.4, 45.5_
  - [ ]* 6.10 Write property test for the DTCG round trip
    - **Property 48: DTCG round trip**
    - **Validates: Requirements 45.1, 45.2, 45.4, 45.5**
  - [x] 6.11 Add UI workspace panels
    - Auto-layout inspector, constraints widget, component library, variant table, token manager and mode switcher
    - _Requirements: 41.1, 42.3, 43.4, 44.3_
  - [x] 6.12 Checkpoint: Phase 5
    - Ensure all tests pass, ask the user if questions arise.

- [x] 7. Phase 6: Prototyping, accessibility, inspect and export
  - [x] 7.1 Create `lamina-proto` interaction model and runtime
    - Interactions, triggers, actions, variables, expression evaluator, deterministic state machine, flows
    - _Requirements: 46.1, 46.2, 46.3, 46.4, 46.5_
  - [ ]* 7.2 Write property test for expressions and easing
    - **Property 49: Prototype expressions and motion**
    - **Validates: Requirements 46.4, 47.2, 47.3**
  - [x] 7.3 Implement transitions, Smart Animate and easing
    - Instant, Dissolve, Slide, Push, Smart Animate by layer name, cubic-Bézier and spring easing
    - _Requirements: 47.1, 47.2, 47.3, 47.4_
  - [x] 7.4 Implement Play Mode
    - Second Tauri window, scroll containers, sticky and fixed layers, bezels, fit and fill scaling, no document change
    - _Requirements: 48.1, 48.2, 48.3, 48.4, 48.5_
  - [x] 7.5 Implement Connectors, Sections, Wireframe Mode and review comments
    - Elbow and curved routing, labelled Sections, skeleton mode, Comment Pins with threads and JSON export
    - _Requirements: 49.1, 49.2, 49.3, 49.4, 50.1, 50.2, 50.3, 50.4_
  - [ ]* 7.6 Write property test for connector routing
    - **Property 50: Connector routing**
    - **Validates: Requirements 49.1, 49.2**
  - [x] 7.7 Create `lamina-a11y`
    - WCAG contrast with lightness suggestion, non-text contrast, target size checks, CVD matrices and shader, alt text, ARIA role, reading and focus order, 200% text-scale stress
    - _Requirements: 51.1, 51.2, 51.3, 51.4, 51.5, 51.6, 52.1, 52.2, 52.3, 52.4, 52.5_
  - [ ]* 7.8 Write property tests for accessibility
    - **Property 51: WCAG contrast**
    - **Property 52: Target size**
    - **Property 53: Colour vision simulation**
    - **Validates: Requirements 51.1, 51.3, 51.4, 51.5, 51.6, 52.1**
  - [x] 7.9 Implement colour management
    - Display P3 and CMYK working spaces, ICC soft-proofing with a built-in generic profile, gamut warning, rendering intents
    - _Requirements: 53.1, 53.2, 53.3, 53.4_
  - [ ]* 7.10 Write property test for colour space round trip and gamut
    - **Property 54: Colour space round trip and gamut**
    - **Validates: Requirements 53.1, 53.3**
  - [x] 7.11 Implement Inspect Mode
    - Read-only panel, Alt redlines, Token names, CSS Flexbox and Grid, Tailwind, SVG and easing snippets, annotations and spec pins
    - _Requirements: 54.1, 54.2, 54.3, 54.4, 54.5, 54.6_
  - [x] 7.12 Implement digital export
    - Asset Slices at 1x, 2x, 3x and custom size in PNG, JPG, WebP and AVIF, pixel-aligned SVG with IDs and outlined text, CSS and JSON animation, File > Package
    - _Requirements: 56.1, 56.2, 56.3, 56.4, 56.5_
  - [ ]* 7.13 Write property test for export dimensions
    - **Property 55: Export dimensions**
    - **Validates: Requirements 56.1, 56.2**
  - [x] 7.14 Add job runner with progress and cancellation
    - Worker pool with cancel tokens and progress channel for Trace, Package, Data Merge and exports
    - _Requirements: 58.4, 58.5_
  - [ ]* 7.15 Write property test for cancellation
    - **Property 56: Cancellation**
    - **Validates: Requirements 58.5**
  - [x] 7.16 Add open-format checks and performance benchmarks
    - Test shipped swatch and font names for trademarks; read and write SVG, PDF and DTCG; criterion benchmarks for frame time with 10k nodes at 60 and 120 Hz targets, layout of 1k frames, compositor updates under 50 ms
    - _Requirements: 57.1, 57.2, 57.3, 58.1, 58.2, 58.3_
  - [x] 7.17 Final checkpoint
    - Ensure all tests pass, ask the user if questions arise.


- [x] 8. Post-release fixes found by running the app
  - [x] 8.1 Make the editor viewport actually show the document
    - The main window renders to a wgpu surface on the window, but the WebView2 covers it, so the canvas stays black and imported images, artboards and shapes are invisible. Render the editor viewport offscreen (as Play Mode and the view effects already do) and paint the frames on a canvas in the page
    - Keep pan, zoom, rulers, overlays and the pixel grid working; render at devicePixelRatio; coalesce frames so dragging stays smooth
    - Fix the status bar showing "No document" while the title shows "Untitled"
    - _Requirements: 1.1, 1.2, 1.3, 1.5_
  - [x] 8.2 Save As and export for all image formats
    - Save As offers .lamina plus PNG, JPG, WebP, AVIF and SVG (and PDF), choosing the export path from the file extension in the dialog; image formats export the active artboard (or the selection) at a chosen scale using the existing slice exporter
    - Import image must show the result on canvas (fit to the artboard or viewport) and select the new layer
    - _Requirements: 4.1, 4.2, 56.1_
  - [x] 8.3 Clean up the right-hand panels and swatch list
    - Opening a document or importing an image must not add duplicate "Lamina Lab ..." global swatches; the swatch list should only show the document's own swatches, with the built-in books listed separately
    - Fix the cramped panel layout (names wrapping in narrow columns, horizontal scrollbar), make panels collapsible, and show only the panels that belong to the active workspace (Layout currently shows Vector-workspace swatch panels)
    - _Requirements: 7.2, 21.1, 21.2_
  - [x] 8.4 Checkpoint: post-release fixes
    - Ensure all tests pass, ask the user if questions arise.
- [x] 9. Toolbar and layout polish from the second run
  - [x] 9.1 Fix the toolbar overflow and layer labels
    - The toolbar is wider than the window: the file buttons (Import image, New, Open, Save, Undo, Redo, Export) and the document title are pushed off the right edge and cannot be reached, and the workspace buttons are tall wrapped blocks. Restructure into a two-row header: row 1 holds the app menu strip with workspace tabs on the left and the file and history buttons plus the document title pinned on the right (always visible, never pushed out); row 2 holds the tools for the active workspace, wrapping or scrolling horizontally with small overflow arrows, never hiding the file buttons
    - Move the Boolean buttons (Union, Subtract, Intersect, Exclude, Divide, Keep sources) out of the main toolbar into the Properties area or a compact group shown only when two or more shapes are selected
    - Show the real node kind in the Layers panel (Artboard, Group, Path, Text, Frame, Raster ...) instead of "Grp" for an Artboard
    - Check the layout at 1024x600, 1280x720 and 1920x1080 window widths
    - _Requirements: 7.1, 7.2_
## Task Dependency Graph

```json
{
  "waves": [
    { "id": 0, "tasks": ["1.1", "1.6", "1.8", "1.9"] },
    { "id": 1, "tasks": ["1.2", "1.3", "1.4", "1.7", "1.10"] },
    { "id": 2, "tasks": ["1.5"] },
    { "id": 3, "tasks": ["1.11"] },
    { "id": 4, "tasks": ["2.1"] },
    { "id": 5, "tasks": ["2.2", "2.4", "2.7", "2.10"] },
    { "id": 6, "tasks": ["2.3", "2.5", "2.8"] },
    { "id": 7, "tasks": ["2.6", "2.9"] },
    { "id": 8, "tasks": ["2.11"] },
    { "id": 9, "tasks": ["3.1", "3.4", "3.6", "3.8", "3.10", "3.12", "3.14"] },
    { "id": 10, "tasks": ["3.2", "3.3", "3.5", "3.7", "3.9", "3.11", "3.13", "3.15"] },
    { "id": 11, "tasks": ["3.16"] },
    { "id": 12, "tasks": ["3.17"] },
    { "id": 13, "tasks": ["4.1"] },
    { "id": 14, "tasks": ["4.2"] },
    { "id": 15, "tasks": ["4.3", "4.4", "4.6", "4.8", "4.10", "4.12", "4.14", "4.16"] },
    { "id": 16, "tasks": ["4.5", "4.7", "4.9", "4.11", "4.13", "4.15", "4.17", "4.18"] },
    { "id": 17, "tasks": ["4.19"] },
    { "id": 18, "tasks": ["5.1", "5.3"] },
    { "id": 19, "tasks": ["5.2", "5.4", "5.6", "5.8", "5.10"] },
    { "id": 20, "tasks": ["5.5", "5.7", "5.9", "5.11", "5.12", "5.13"] },
    { "id": 21, "tasks": ["5.14"] },
    { "id": 22, "tasks": ["6.1", "6.5", "6.7"] },
    { "id": 23, "tasks": ["6.2", "6.3", "6.6", "6.8", "6.9"] },
    { "id": 24, "tasks": ["6.4", "6.10", "6.11"] },
    { "id": 25, "tasks": ["6.12"] },
    { "id": 26, "tasks": ["7.1", "7.7", "7.9", "7.14"] },
    { "id": 27, "tasks": ["7.2", "7.3", "7.4", "7.5", "7.8", "7.10", "7.11", "7.12", "7.15"] },
    { "id": 28, "tasks": ["7.6", "7.13", "7.16"] },
    { "id": 29, "tasks": ["7.17"] },
    { "id": 30, "tasks": ["8.1", "8.2", "8.3"] },
    { "id": 31, "tasks": ["8.4"] },
    { "id": 32, "tasks": ["9.1"] }
  ]
}
```

## Notes

- Tasks marked with `*` are optional property tests and can be skipped for a faster first pass.
- Each property test cites the property number from `design.md` and the requirements it validates.
- Checkpoint tasks (1.11, 2.11, 3.17, 4.19, 5.14, 6.12, 7.17) mark the end of each phase and are run after the tasks that precede them.
- Headless crates must not depend on wgpu or Tauri. Only `lamina-render` uses wgpu and only `lamina-app` uses Tauri.
- Optional provider interfaces (`SyncProvider`, `Inpainter`, `FileDialog`) must default to a working "none" implementation so the app runs with no network or cloud service.



