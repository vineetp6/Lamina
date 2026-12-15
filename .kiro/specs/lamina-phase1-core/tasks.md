# Implementation Plan: Lamina Phase 1 (Core Canvas, Scene Graph and Quick Pen)

## Overview

Implementation language is Rust (workspace of crates) with a Tauri 2 shell and a TypeScript UI. The plan builds the headless crates first (geometry, scene, document, format, SVG), then the renderer, then the editor tools, then the app shell. Property tests use `proptest` with at least 100 cases and are marked optional.

## Notes

- Tasks marked with `*` are optional and can be skipped for a faster MVP.
- Each property test references its design property and the requirements it validates.
- Checkpoints are at the geometry, headless core and workspace boundaries.

## Tasks

- [x] 1. Scaffold the Cargo workspace and tooling
  - Create the workspace `Cargo.toml` and crates `lamina-geom`, `lamina-scene`, `lamina-doc`, `lamina-format`, `lamina-render`, `lamina-svg`, `lamina-editor`, `lamina-app`, plus the `ui/` folder (Vite, TypeScript) and `tests/`
  - Add dependencies: `kurbo`, `peniko`, `vello`, `wgpu`, `slotmap`, `serde`, `rmp-serde`, `rusqlite` (bundled), `proptest`, `insta`, `resvg`, `criterion`, `specta`
  - Add CI for Windows, macOS and Linux running `cargo test` and `cargo clippy`
  - _Requirements: 15.1, 15.2_

- [x] 2. Implement lamina-geom (spline solver, editing operations, primitives)
  - [x] 2.1 Implement geometry types and the auto-smooth spline solver
    - Define `Anchor`, `AnchorMode`, `SubPath` and `to_bez_path`
    - Implement `solve_all` and `update_around` using the chord-scaled tangent rule, with end-anchor, closed-path, Corner and degenerate-distance handling
    - _Requirements: 5.2, 5.3, 5.4, 5.5, 7.4_
  - [ ]* 2.2 Write property test for tangent continuity and finiteness
    - **Property 11: Spline solver produces finite, tangent-continuous curves**
    - **Validates: Requirements 5.2, 5.4, 5.5, 7.4**
  - [ ]* 2.3 Write property test for local versus full recompute
    - **Property 12: Local recompute equals full recompute**
    - **Validates: Requirements 5.3**
  - [x] 2.4 Implement preview segment, mode toggle and segment sculpting
    - Implement `preview_segment`, anchor mode toggle with handle recompute, line-to-cubic conversion and `sculpt` with neighbour handle adjustment
    - _Requirements: 6.1, 6.2, 6.4, 7.1, 7.3, 7.6, 8.2, 8.3, 8.4, 8.6_
  - [ ]* 2.5 Write property test for preview equals commit
    - **Property 13: Preview segment equals committed segment**
    - **Validates: Requirements 6.4**
  - [ ]* 2.6 Write property test for mode toggle involution
    - **Property 14: Anchor mode toggle is an involution**
    - **Validates: Requirements 7.1, 7.3, 7.6**
  - [ ]* 2.7 Write property test for sculpting
    - **Property 15: Sculpting passes through the cursor and keeps anchors fixed**
    - **Validates: Requirements 8.2, 8.3, 8.4**
  - [x] 2.8 Implement anchor align, delete-with-reconnect and simplify
    - Implement align along an axis, anchor deletion with reconnection (and path removal signal below two anchors), and tolerance-bounded simplify
    - _Requirements: 9.4, 9.5, 9.6, 9.7_
  - [ ]* 2.9 Write property test for align
    - **Property 16: Align places selected anchors on the axis**
    - **Validates: Requirements 9.4**
  - [ ]* 2.10 Write property test for simplify tolerance
    - **Property 17: Simplify respects the tolerance**
    - **Validates: Requirements 9.5**
  - [x] 2.11 Implement primitive generators
    - Rectangle, rounded rectangle with clamped radius, ellipse (four cubic arcs), polygon, star and line, with Shift constraint helpers
    - _Requirements: 10.1, 10.3, 10.4, 10.5_
  - [ ]* 2.12 Write property test for Shift constraint
    - **Property 18: Shift constraint yields squares and 45 degree lines**
    - **Validates: Requirements 10.3**
  - [ ]* 2.13 Write property test for corner radius clamping
    - **Property 19: Corner radius is clamped**
    - **Validates: Requirements 10.4**
  - [ ]* 2.14 Write property test for ellipse approximation error
    - **Property 20: Ellipse approximation error is bounded**
    - **Validates: Requirements 10.5**

- [x] 3. Checkpoint: geometry crate
  - Ensure all tests in `lamina-geom` pass, ask the user if questions arise.

- [x] 4. Implement lamina-scene (Unified Scene Graph)
  - [x] 4.1 Implement the arena, Node types and structural operations
    - Define `NodeId`, `Node`, `NodeKind`, `Fill`, `Stroke`, `SceneGraph`
    - Implement `insert` at a z-index, `reparent` with world-transform preservation and cycle rejection, and `remove`
    - _Requirements: 3.1, 3.2, 3.3, 3.4, 3.5, 3.6, 12.1, 12.2, 12.4, 12.5_
  - [ ]* 4.2 Write property test for structural invariants
    - **Property 4: Scene graph structural invariants**
    - **Validates: Requirements 3.1, 3.2, 3.4, 3.6**
  - [x] 4.3 Implement world transforms, hit-testing, rect queries and layer rows
    - Implement `world_transform`, `hit_test` (skipping hidden and locked Nodes), `nodes_in_rect` and `layer_rows`
    - _Requirements: 3.7, 3.8, 3.9, 3.10, 3.11, 11.1, 11.2_
  - [ ]* 4.4 Write property test for group transforms
    - **Property 6: Group transforms do not alter child local geometry**
    - **Validates: Requirements 3.7**
  - [ ]* 4.5 Write property test for hit-test
    - **Property 7: Hit-test returns the topmost eligible node**
    - **Validates: Requirements 3.8, 3.10, 11.1**
  - [ ]* 4.6 Write property test for marquee selection
    - **Property 21: Marquee selects exactly the intersecting unlocked nodes**
    - **Validates: Requirements 11.2**
  - [ ]* 4.7 Write example tests for the layers model and locked or hidden Nodes
    - _Requirements: 3.9, 3.10, 3.11_

- [x] 5. Implement lamina-doc (Commands and History)
  - [x] 5.1 Implement `Command`, `History` and `Document`
    - Implement `execute`, `undo`, `redo`, redo-branch discard and failure-leaves-graph-unchanged behaviour
    - _Requirements: 4.1, 4.2, 4.3, 4.4, 4.7_
  - [x] 5.2 Implement the command set with serialization records
    - `InsertNode`, `RemoveNode`, `Reparent`, `SetTransform`, `SetPathGeometry`, `SetAnchorMode`, `SetStyle`, `SetVisibility`, `SetLocked`, `Group`, `Ungroup`, `Composite` for gestures
    - _Requirements: 4.5, 4.6, 7.5, 8.5, 10.2, 11.4, 11.5, 11.6_
  - [ ]* 5.3 Write property test for undo and redo round trip
    - **Property 9: Command undo and redo round trip**
    - **Validates: Requirements 4.2, 4.3, 4.7**
  - [ ]* 5.4 Write property test for reparent, group and ungroup world transforms
    - **Property 5: Reparent, group and ungroup preserve world transforms**
    - **Validates: Requirements 3.5, 11.6**
  - [ ]* 5.5 Write example tests for redo-branch discard and gesture grouping
    - _Requirements: 4.4, 4.5_

- [x] 6. Implement lamina-format (`.lamina` container)
  - [x] 6.1 Implement save and open with the SQLite schema
    - Deterministic ordered writes with no timestamps, temp file plus `fsync` plus atomic rename, version check and integrity check
    - _Requirements: 13.1, 13.2, 13.3, 13.4, 13.5, 13.6_
  - [x] 6.2 Implement migrations, error types and autosave recovery
    - Migration chain, `FormatError` variants, recovery file writer on a 30 second timer, and recovery detection on launch
    - _Requirements: 13.6, 13.7, 13.8, 13.9_
  - [ ]* 6.3 Write property test for document and history round trip
    - **Property 10: Document and history serialization round trip**
    - **Validates: Requirements 4.6, 13.4**
  - [ ]* 6.4 Write property test for deterministic saving
    - **Property 22: Saving is deterministic**
    - **Validates: Requirements 13.3**
  - [ ]* 6.5 Write property test for malformed file handling
    - **Property 23: Malformed files never open silently**
    - **Validates: Requirements 13.6**
  - [ ]* 6.6 Write example tests for atomic write fault injection, migration fixtures and autosave recovery
    - _Requirements: 13.5, 13.7, 13.8, 13.9_

- [x] 7. Implement lamina-svg (exporter)
  - [x] 7.1 Implement `export_artboard`
    - viewBox from Artboard bounds, group transforms, path elements with fill, stroke and fill rule, hidden Node skipping, minify, precision and pixel snapping
    - _Requirements: 3.11, 14.1, 14.2, 14.3, 14.4, 14.5, 14.6_
  - [x] 7.2 Implement atomic SVG file writing
    - Write to a temp file in the destination folder then rename, with cleanup on failure
    - _Requirements: 14.8_
  - [ ]* 7.3 Write property test for SVG geometry round trip
    - **Property 24: SVG geometry round trip**
    - **Validates: Requirements 14.1, 14.2**
  - [ ]* 7.4 Write property test for minification
    - **Property 25: Minification preserves rendering**
    - **Validates: Requirements 14.4**
  - [ ]* 7.5 Write property test for precision and pixel snapping
    - **Property 26: Precision and pixel snapping rules**
    - **Validates: Requirements 14.5, 14.6**
  - [ ]* 7.6 Write property test for hidden node exclusion
    - **Property 8: Hidden nodes are excluded from output**
    - **Validates: Requirements 3.11**
  - [ ]* 7.7 Write example test for unwritable destination
    - _Requirements: 14.8_

- [x] 8. Checkpoint: headless core
  - Ensure all tests in `lamina-scene`, `lamina-doc`, `lamina-format` and `lamina-svg` pass, ask the user if questions arise.

- [x] 9. Implement lamina-render (viewport and Vello renderer)
  - [x] 9.1 Implement the `Viewport` camera
    - `zoom_at` with clamp to 1%..25600%, `pan_by`, `to_world`
    - _Requirements: 1.2, 1.3, 1.4_
  - [ ]* 9.2 Write property test for zoom anchoring and clamping
    - **Property 1: Zoom keeps the pointer anchored and clamped**
    - **Validates: Requirements 1.2, 1.4**
  - [ ]* 9.3 Write property test for pan round trip
    - **Property 2: Pan round trip**
    - **Validates: Requirements 1.3**
  - [x] 9.4 Implement the Vello scene builder, culling, pixel grid and ruler ticks
    - Build `vello::Scene` from the graph with viewport culling and per-Node path caches, grid at 800% and above, `ruler_ticks`, and preview overlay drawing for Quick Pen
    - _Requirements: 1.5, 1.6, 2.1, 2.3, 2.4, 3.11, 6.1, 12.3_
  - [x] 9.5 Implement the wgpu renderer with device-loss recovery
    - Surface setup, frame rendering, device recreation and software fallback with a notification event
    - _Requirements: 1.1, 1.7_

- [x] 10. Implement lamina-editor (tools and snapping)
  - [x] 10.1 Implement the snapper
    - Snap to pixel grid, guides and anchors within 6 screen pixels
    - _Requirements: 2.2, 2.5_
  - [ ]* 10.2 Write property test for snapping
    - **Property 3: Snapping stays within the threshold**
    - **Validates: Requirements 2.5**
  - [x] 10.3 Implement the input state machine and Select tool
    - Click and marquee selection, move, scale and rotate handles with single-Command gestures, group and ungroup, locked Node handling
    - _Requirements: 3.10, 11.1, 11.2, 11.3, 11.4, 11.5, 11.6_
  - [x] 10.4 Implement the Quick Pen tool
    - Click to add Smooth anchor, Alt-click Corner anchor, double-click and Alt-click toggle, close path on first anchor, Enter or Escape commit, live preview, segment sculpt gesture, single-Command commits
    - _Requirements: 5.1, 5.6, 5.7, 5.8, 6.1, 6.2, 6.5, 7.1, 7.2, 7.3, 7.5, 8.1, 8.5_
  - [x] 10.5 Implement the Direct Selection tool
    - Anchor and handle display, independent handle drag, symmetric drag modifier, align, delete and simplify commands, primitive-to-path conversion
    - _Requirements: 9.1, 9.2, 9.3, 9.4, 9.5, 9.6, 9.7, 10.6_
  - [x] 10.6 Implement the primitive tools
    - Drag preview and single-Command creation for rectangle, rounded rectangle, ellipse, polygon, star and line, with Shift constraint and corner radius
    - _Requirements: 10.1, 10.2, 10.3, 10.4_
  - [ ]* 10.7 Write example tests for tool state machines
    - Click, double-click, Alt-click, close path, Escape discard, Enter commit, sculpt gesture, primitive creation, handle drag
    - _Requirements: 5.1, 5.6, 5.7, 5.8, 6.5, 7.2, 7.3, 8.1, 8.6, 9.2, 9.3, 10.1, 10.6_

- [x] 11. Implement lamina-app (Tauri shell and TypeScript UI)
  - [x] 11.1 Implement the typed Tauri command bridge
    - Commands and events listed in the design, with `specta` generated TypeScript types and wgpu surface hosting
    - _Requirements: 15.1, 15.2, 15.3_
  - [x] 11.2 Implement the UI shell
    - Tool bar, layers panel from `get_layers`, properties panel for fill and stroke, rulers from `ruler_ticks`, guide creation by ruler drag, pixel grid toggle, zoom and pan input
    - _Requirements: 1.2, 1.3, 2.1, 2.2, 2.4, 3.9, 12.1, 12.2, 12.3_
  - [x] 11.3 Wire document lifecycle
    - New Document with one default Artboard, open, save, autosave timer, restore recovery prompt, undo and redo shortcuts, error toasts
    - _Requirements: 4.2, 4.3, 13.1, 13.4, 13.8, 13.9, 15.5_
  - [x] 11.4 Wire SVG export
    - Export dialog with minify, precision and pixel snap options, and error display
    - _Requirements: 14.1, 14.4, 14.5, 14.6, 14.8_

- [x] 12. Integration and performance tests
  - [x] 12.1 Add golden-image and rendering comparison tests
    - Compare Vello output with `resvg` rendering of exported SVG within 2 percent per-pixel difference, and simulate GPU device loss
    - _Requirements: 1.5, 1.7, 14.7_
  - [x] 12.2 Add criterion benchmarks
    - 10,000-node frame time, 500-anchor preview latency under 16 ms, and first-frame time on open
    - _Requirements: 1.6, 6.3, 15.4_

- [x] 13. Final checkpoint
  - Ensure all tests pass across the workspace, ask the user if questions arise.

## Task Dependency Graph

```json
{
"waves": [
  { "id": 0, "tasks": ["1"] },
  { "id": 1, "tasks": ["2.1"] },
  { "id": 2, "tasks": ["2.2", "2.3", "2.4", "2.8", "2.11", "4.1"] },
  { "id": 3, "tasks": ["2.5", "2.6", "2.7", "2.9", "2.10", "2.12", "2.13", "2.14", "4.2", "4.3", "9.1", "10.1"] },
  { "id": 4, "tasks": ["3", "4.4", "4.5", "4.6", "4.7", "5.1", "7.1", "9.2", "9.3", "9.4", "10.2"] },
  { "id": 5, "tasks": ["5.2", "7.2", "7.3", "7.4", "7.5", "7.6", "7.7", "9.5"] },
  { "id": 6, "tasks": ["5.3", "5.4", "5.5", "6.1", "10.3"] },
  { "id": 7, "tasks": ["6.2", "6.3", "6.4", "6.5", "6.6", "10.4", "10.5", "10.6"] },
  { "id": 8, "tasks": ["8", "10.7", "11.1"] },
  { "id": 9, "tasks": ["11.2", "11.3", "11.4"] },
  { "id": 10, "tasks": ["12.1", "12.2"] },
  { "id": 11, "tasks": ["13"] }
]
}
```
