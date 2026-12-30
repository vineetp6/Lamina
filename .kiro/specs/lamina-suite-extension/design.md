# Design Document

## Overview

This design extends the Phase 1 core into the full Lamina suite. It adds new crates for each module, extends the Unified Scene Graph with new node kinds, and extends the `.lamina` file with a content-addressed blob store, snapshots and incremental saves. The Phase 1 crates (`lamina-geom`, `lamina-scene`, `lamina-doc`, `lamina-format`, `lamina-render`, `lamina-svg`, `lamina-editor`, `lamina-app`) stay and are extended in place.

### Key decisions

1. **Stack: keep Rust + wgpu + Vello, hosted by Tauri 2, with a TypeScript UI.** The comparison is below.
2. **One scene graph, one command bus.** Every edit, in every Workspace, is a serializable `Command`. Undo, redo, snapshots, comment anchoring and optional sync all depend on that.
3. **Headless-first.** Layout, tokens, prepress, accessibility, colour, Boolean, trace, typography and export are pure Rust crates with no GPU or Tauri dependency, so they are tested without a window.
4. **Derived data is never stored.** Resolved auto-layout, token-resolved values, Boolean results, shaped text and tile pyramids are caches rebuilt from the scene graph.
5. **Open formats only.** DTCG JSON, SVG, PDF/X, PDF/UA, `.cube`, ICC and CSV/JSON are read or written. No trademarked swatches, no closed formats.
6. **Pluggable edges.** Inpainting, sync, font discovery and the file dialog are traits with a default or "none" implementation. The app works with all of them absent.

### Stack comparison

| Dimension | Rust + wgpu + Vello (chosen) | TypeScript + CanvasKit/WebGPU + Tauri |
| --- | --- | --- |
| Reuse of Phase 1 | All 8 crates and 100+ tests carry over | Core would be rewritten |
| Headless testing | Native `cargo test`, no browser | Needs a browser or Node with WASM |
| Large raster and tiles | Direct memory control, explicit eviction | WASM heap limits, copy across JS boundary |
| Text shaping | `rustybuzz` or `harfbuzz` bindings, `skrifa`, `parley` | HarfBuzz in WASM, extra bundle |
| Vector and compute | Vello compute pipeline, custom WGSL passes | Skia GPU, fewer custom shader hooks |
| UI iteration speed | Slower for the core, UI stays TypeScript | Faster |
| Risk | Vello is young, API churn (pinned versions) | Skia is mature |

The deciding factors are reuse, headless testability and memory control for large rasters. The risk is Vello API churn, handled by pinning and by keeping all Vello use inside `lamina-render`.

### New and extended crates

| Crate | Status | Responsibility |
| --- | --- | --- |
| `lamina-geom` | extend | Subdivision, healing delete, Booleans, offset, variable width, blend, warp, trace, QR and barcode, extra primitives |
| `lamina-scene` | extend | New node kinds, assets, tokens, symbols, interactions as entities |
| `lamina-doc` | extend | New commands for every feature, snapshots, branches |
| `lamina-format` | extend | Blob store, incremental save, snapshots, schema v2 and migration |
| `lamina-color` | new | Colour spaces, ICC, gamut, swatch books, recolor, contrast |
| `lamina-raster` | new | Tiles, pyramid, scratch cache, blend modes, masks, adjustments, filters, brushes, retouch, selections |
| `lamina-text` | new | Shaping, layout, styles, GREP, threading, wrap, tables, TOC, footnotes |
| `lamina-layout` | new | Auto-layout, constraints, breakpoints, pages, spreads, grids |
| `lamina-system` | new | Components, variants, tokens (DTCG), token exporters |
| `lamina-proto` | new | Interaction graph, variables, motion, play runtime, connectors |
| `lamina-a11y` | new | Contrast, target size, CVD matrices, reading order, text-scale check |
| `lamina-prepress` | new | Overprint, separations, TAC, preflight, package |
| `lamina-export` | new | PDF/X, PDF/UA, raster formats, slices, code snippets (replaces and wraps `lamina-svg`) |
| `lamina-render` | extend | Compositor passes, CVD shaders, tile upload, eviction |
| `lamina-editor` | extend | New tools |
| `lamina-app` | extend | Bridge commands, workspaces, native dialogs |

Dependency rule: `lamina-geom` and `lamina-color` depend on nothing internal. `lamina-scene` depends on them. Feature crates depend on `lamina-scene` and `lamina-doc`. Only `lamina-render` uses wgpu. Only `lamina-app` uses Tauri.

## Architecture

```mermaid
flowchart TD
  UI[TypeScript UI: workspaces, panels] -->|typed commands| APP[lamina-app bridge]
  APP --> ED[lamina-editor tools]
  ED --> DOC[lamina-doc Commands + History]
  DOC --> SG[lamina-scene Scene Graph]
  SG --> LAY[lamina-layout]
  SG --> SYS[lamina-system tokens + components]
  SG --> TXT[lamina-text]
  SG --> RAS[lamina-raster]
  SG --> GEO[lamina-geom]
  SG --> PRO[lamina-proto]
  SG --> A11[lamina-a11y]
  SG --> PRE[lamina-prepress]
  SG --> EXP[lamina-export]
  DOC --> FMT[lamina-format .lamina]
  SG --> REN[lamina-render wgpu + Vello]
  RAS --> REN
  COL[lamina-color] --> RAS
  COL --> PRE
  COL --> EXP
```

### Resolve pipeline

On every committed Command the scene graph is marked dirty per node. Resolution runs in a fixed order so results are deterministic:

1. **Tokens and modes:** resolve bound properties for each node using the nearest ancestor mode.
2. **Components:** expand instances, applying overrides.
3. **Text:** shape and lay out text frames, threading, wrap.
4. **Auto-layout and constraints:** compute frame and child rectangles.
5. **Geometry:** Booleans, offsets, blends, warps, variable-width outlines.
6. **Render list:** build the Vello scene and compositor passes, culled to the viewport.

Steps 3 and 4 can depend on each other (text size changes hug sizes, frame width changes text wrapping). They iterate to a fixed point with an iteration cap of 4. If no fixed point is reached the last result is used and the frame is flagged.

## Unified Scene Graph schema

```rust
pub struct NodeId(u64);

pub struct Node {
    pub id: NodeId,
    pub name: String,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub transform: Affine,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,           // layer opacity
    pub fill_opacity: f32,      // separate from opacity (Req 23.2)
    pub blend: BlendMode,
    pub mask: Option<MaskRef>,  // raster mask or vector clip (Req 24)
    pub appearance: Appearance, // fills, strokes, effects, layer styles (Req 12, 28)
    pub a11y: A11yMeta,         // alt, decorative, role (Req 52.3)
    pub bindings: Vec<TokenBinding>, // property path -> token id (Req 44.5)
    pub mode_override: Option<ModeRef>, // Req 44.4
    pub kind: NodeKind,
}

pub enum NodeKind {
    Page { spread: Option<SpreadId>, parent_page: Option<NodeId>, overrides: Vec<Override> },
    Artboard { size: Size },
    Frame { size: Size, clip: bool, constraints: Option<Pin>, layout: Option<AutoLayout> },
    Section { label: String, collapsed: bool },
    Group,
    VectorPath { subpaths: Vec<SubPath>, geometry: GeometryOp },
    RasterLayer { image: BlobRef, tiles: TileMeta, alpha_lock: bool },
    SmartContainer { content: ContentRef, filters: Vec<SmartFilter>, warp: Option<PerspectiveWarp> },
    Adjustment { kind: AdjustmentKind },
    TextFrame { story: StoryId, column: ColumnSpec, auto_size: AutoSize, thread_next: Option<NodeId> },
    Component { variants: VariantMatrix, props: Vec<PropDef>, slots: Vec<SlotDef> },
    Instance { component: NodeId, variant: VariantSel, overrides: Vec<Override>, prop_values: Vec<PropValue>, slots: Vec<SlotFill> },
    SymbolInstance { symbol: SymbolId, tint: Option<Rgba>, overrides: Vec<Override> },
    Connector { from: Anchor, to: Anchor, style: ConnectorStyle },
    Dieline { tag: DielineTag },
    Table { grid: TableGrid },
    CommentPin { /* stored as a separate entity, see below */ },
}

/// Non-destructive geometry. VectorPath.subpaths is always a valid cache.
pub enum GeometryOp {
    Plain,
    Boolean { op: BoolOp, sources: Vec<NodeId> },
    Blend { sources: Vec<NodeId>, steps: u32 },
    Warp { source: NodeId, mesh: WarpMesh },
    Offset { source: NodeId, distance: f64 },
    Trace { source: BlobRef, preset: TracePreset },
    Code { kind: CodeKind, text: String, ecc: EccLevel },
}
```

### Document-level entities

```rust
pub struct DocumentModel {
    pub graph: SceneGraph,
    pub assets: AssetTable,                 // BlobRef -> metadata, link path, hash
    pub swatches: Vec<Swatch>,
    pub symbols: Vec<SymbolDef>,
    pub token_collections: Vec<TokenCollection>,
    pub styles: StyleTable,                 // paragraph, character, object
    pub interactions: Vec<Interaction>,
    pub flows: Vec<Flow>,
    pub variables: Vec<ProtoVariable>,
    pub comments: Vec<CommentThread>,
    pub guides: Vec<Guide>,
    pub grids: GridSettings,                // margins, columns, baseline, perspective planes
    pub color: ColorSettings,               // working space, proof profile, intent
    pub prefs: DocPrefs,                    // scratch path and quota are app-level, not stored here
}
```

Entities refer to nodes by `NodeId` only. Deleting a node runs a `PurgeRefs` step inside the same Command so interactions, instances and bindings are removed or flagged (Req 6.4, 46.5, 50.4). Cycle checks run on every reparent, instance, symbol, alias and component-nesting edit (Req 6.5, 44.6).

## Quick Pen: solver and new operations

### Existing auto-smooth solver (Phase 1)

For a smooth anchor `P_i` with neighbours `P_{i-1}` and `P_{i+1}`, let `d1 = |P_i - P_{i-1}|`, `d2 = |P_{i+1} - P_i|`. The tangent direction is `t = u1 + u2` where `u1` and `u2` are unit vectors toward the neighbours, falling back to the single available direction at open ends. Handle lengths are `d1/3` and `d2/3`. Degenerate neighbours (closer than `1e-9`) give a zero handle, so output is always finite. The resulting curve is C1 at every smooth anchor. This is the centripetal-style rule already implemented and tested.

### On-path insertion (Req 1)

Given a segment with control points `P0, P1, P2, P3` and parameter `t` found by projecting the click onto the curve (coarse sampling of 32 points, then Newton refinement to `1e-6`):

```
Q0 = lerp(P0,P1,t)    Q1 = lerp(P1,P2,t)    Q2 = lerp(P2,P3,t)
R0 = lerp(Q0,Q1,t)    R1 = lerp(Q1,Q2,t)
S  = lerp(R0,R1,t)
left  = (P0, Q0, R0, S)
right = (S, R1, Q2, P3)
```

`S` becomes the new anchor with in-handle `R0 - S` and out-handle `R1 - S`, marked `Independent` so the solver does not move them. The two new cubics are the exact same curve, so the outline is unchanged (Req 1.2). For a straight segment, the new anchor lies on the line with zero handles (Req 1.3). `t` is clamped to `[0.001, 0.999]` to avoid duplicate anchors.

### Healing deletion (Req 2.1, 2.6)

Delete the anchor, mark the two former neighbours as needing a solve, and run `update_around` on each. If fewer than two anchors remain, the node is removed in the same Command. This reuses `delete_anchors` from Phase 1.

### Resume and close (Req 2.2, 2.3)

Clicking an end anchor of an open subpath sets that end as the active drawing end. The new anchors are appended to that end (or prepended, if it is the start). Clicking the opposite end closes the path and runs `solve_all`.

### Handle override and symmetry (Req 2.4, 2.5)

Ctrl or Cmd drag sets the anchor mode to `Independent` and moves one handle. With symmetric mode, the other handle is set to `anchor - (handle - anchor)`.

## Boolean and Shape Builder

Booleans use a robust path-boolean library (candidate: `i_overlay` or `geo` with flattening). Curves are flattened to a tolerance of `0.01` units, operated on as polygons with the even-odd or non-zero rule, then refit with the Schneider cubic fitter within `0.05` units so results stay editable. The Shape Builder computes the planar arrangement of the selected shapes (all faces), highlights faces under the drag, then unions the dragged faces or subtracts them with Alt. A non-destructive Boolean stores `GeometryOp::Boolean` and recomputes when a source changes (Req 10.2).

## Variable width, offset, blend

- **Variable width:** a list of `(t, width)` points sampled by arc length with monotone cubic (PCHIP) interpolation, so widths never overshoot. The outline is built by offsetting the flattened centreline by `Â±w/2` along the normal and joining with the stroke's cap and join. SVG export writes this outline as a filled path.
- **Offset path:** flatten, offset each edge, trim self-intersections, refit. Preview uses the same function.
- **Blend:** resample each path to the maximum anchor count by splitting the longest segments (de Casteljau), align start anchors by minimal summed distance, then linearly interpolate anchors, handles, stroke width and colour (in linear light) over `steps` values of `s = k/(steps+1)`.

## Warp, grids, trace, codes

- **Envelope and mesh warp:** a Coons-patch or bilinear mesh of `m Ã— n` control points. Each path anchor and handle is mapped by evaluating the patch at its `(u, v)`. Long segments are subdivided first so the warped curve stays accurate.
- **Perspective grid:** a homography `H` maps plane coordinates to the document. Snapping inverts `H` to plane space, snaps there, and maps back, so a point stays on its plane (Req 18.2).
- **Trace:** quantise or threshold, label connected regions, trace boundaries (Potrace-style), then simplify with the Schneider fitter, the same function as Simplify Path (Req 19.4).
- **QR and barcodes:** QR using a spec-conformant generator (candidate: `qrcode` crate), Code 128, EAN-13 and UPC-A written to the published encodings with check digits. Output is modules merged into paths.

## Colour system

- **Spaces:** colours are stored as `{space, components}`. Working maths happens in linear light for blending and in OKLab or CIELAB for interpolation and harmony.
- **sRGB â†” Display P3:** via linear matrices. CMYK â†” Lab uses an ICC profile through `lcms2` (or `moxcms`), with a built-in generic profile so the app works without any installed profile.
- **Gamut warning:** convert to the proof space, convert back, and flag a difference above `Î”E76 > 2`.
- **Swatch books:** shipped as open JSON with names we author (no trademarked names). Spot swatches store Lab D50 plus a CMYK fallback.
- **Recolor:** map the palette to OKLCH, rotate or move hues on the harmony wheel, and with contrast lock adjust lightness until each locked pair meets its original WCAG ratio (binary search on L, at most 20 steps).
- **Contrast:** WCAG relative luminance `L = 0.2126R + 0.7152G + 0.0722B` on linearised sRGB, ratio `(L1 + 0.05) / (L2 + 0.05)`. The lightness suggestion is a binary search over OKLCH `L` at fixed hue and chroma, reducing chroma if the target is unreachable.

## Raster engine

### Tiles and pyramid

Images are stored as 256Ã—256 tiles in the Blob Store (each tile is a blob, so edits write only changed tiles). A mipmap pyramid is generated lazily per level. The renderer requests the tile set for the visible rectangle and mip level `floor(log2(1/zoom))`. Decoding happens on a worker pool when a tile first becomes visible (Req 9.2).

### Memory and cache

```
GPU budget (configurable, default 50% VRAM)
  -> LRU of uploaded tiles, evict least recently used when over budget
Scratch cache (path + quota, set in app prefs)
  -> decoded tiles and intermediates, evict oldest first when over quota
  -> if path unwritable: error + use temp dir
```

### Compositor

The compositor renders to an offscreen tree in linear premultiplied RGBA16F. Each group renders to its own target when it has a non-Normal blend, mask, or style, otherwise it is flattened into its parent. Blend modes follow the W3C Compositing and Blending spec formulas. Masks multiply the group alpha. Layer styles run as separate passes (blur for shadow and glow, distance field for stroke, normal-based lighting for bevel). Adjustments are fragment passes: curves and LUTs use 1D and 3D textures, levels and HSL use uniforms, and the Color Lookup `.cube` file is parsed into a 3D texture with trilinear sampling.

### Filters

Gaussian blur is separable. Motion and radial blur use sampled kernels. Unsharp mask is `original + amount * (original - blurred)` with a threshold. High pass is `original - blurred + 0.5`. Film grain uses a seeded hash noise so output is deterministic. **Frequency separation** creates `low = gaussian(src, r)` and `high = src - low + 0.5` and sets the high layer to Linear Light blend, so the pair recombines to the source (Req 29.3).

### Brush, selection, retouch

- **Brush:** stamps are placed along the stroke at `spacing Ã— size` using arc-length steps. Size, opacity and flow take pressure through a response curve. Scatter and angle jitter use a seeded RNG per stroke so redo reproduces it. Without a pressure device, pressure is 1.
- **Selections:** a selection is an 8-bit mask. Magic wand uses a flood fill with per-channel tolerance. Colour range uses distance in Lab. Magnetic lasso uses a shortest path over an edge-cost map (Dijkstra).
- **Healing:** Poisson blending of the source patch into the target gradient field. **Clone** copies with an offset. **Liquify and puppet warp** use a displacement grid. **Perspective crop** uses a homography from the quad.
- **Inpainting hook:** trait `Inpainter { fn fill(&self, image, mask) -> Result<Image> }`. Default provider is `None`, which disables the commands.

## Text and editorial layout

- **Shaping:** `rustybuzz` (HarfBuzz port) over `skrifa` fonts. Variable axes are passed as font variations. Bidi uses the Unicode bidi algorithm (`unicode-bidi`). Line breaking uses UAX #14. Hyphenation uses TeX patterns (`hyphenation`).
- **Layout:** Knuth-Plass optimal line breaking when justified, greedy otherwise. Optical margin alignment adds per-glyph protrusion. The baseline grid snaps each line's baseline to the next grid line.
- **Styles:** paragraph styles inherit through `based_on`. Resolution is `object < paragraph < character < local override`. **GREP styles** apply character styles to regex matches (`regex` crate) after paragraph styles.
- **Threading:** a story flows through `thread_next` frames and their columns in order. Overset is true when text remains after the last frame.
- **Text wrap:** each wrapping object gives an exclusion contour (bounding box or flattened path). Line boxes are split into the free intervals of the column minus exclusions.
- **TOC and footnotes:** TOC collects paragraphs with marked styles and their page numbers, iterating until page numbers stop changing (cap 3 passes). Footnotes reserve space at the bottom of the frame.
- **Tables:** column widths from fixed or auto sizing, row heights from content, repeating headers across frames.
- **Data merge:** a template with `{{field}}` placeholders plus records. One page or record per row. Missing fields give empty text and a report entry.
- **Link watcher:** `notify` crate watches linked files and sends a reload message.

## Auto-Layout constraint resolution

Auto-layout is solved per frame, bottom-up for sizes and top-down for positions.

### Sizing

For each child, the main-axis and cross-axis size is `Fixed(n)`, `Hug`, or `Fill`, each clamped to `[min, max]`.

```
resolve(frame, available):
  1. For each non-absolute child (in z-order independent flow order):
       hug children: size = intrinsic size (children resolved first, recursion)
       fixed children: size = n
  2. main_total = sum(main sizes of Fixed/Hug) + gaps + padding_main
  3. free = available_main - main_total
  4. If free > 0: distribute to Fill children equally, then re-clamp.
       Redistribute any leftover from clamped children to unclamped Fill children
       (repeat until no child changes, at most n iterations).
  5. If free < 0: shrink Fill children toward their min; if still negative, use min sizes,
       set frame.overflow = true. (Req 41.8)
  6. If wrap is on: break children into lines when the next child would exceed
       available_main; solve each line as above; cross size = sum of line cross sizes + gaps.
  7. Frame Hug size = content size + padding, clamped to [min, max].
```

### Positioning

Main-axis start is `padding_start`, plus alignment offset (`start`, `center`, `end`) or `space-between` spacing `free / (n - 1)` (for n = 1, start alignment). Cross-axis alignment is per line. Absolute-position children are excluded from the flow and placed by their pin to the frame (Req 41.6). Paint order uses z-index, stable by child order.

### Grid

Tracks are `fixed`, `fr` or `auto`. Fixed tracks take their size, auto tracks take the largest child, and `fr` tracks share the remainder in proportion. Children are placed by row and column span. Row gap and column gap are applied between tracks.

### Pin constraints

For each axis, with parent change `Î”` and the child's pins:

| Pin | Result |
| --- | --- |
| Start (Left/Top) | position unchanged, size unchanged |
| End (Right/Bottom) | position += Î” |
| Both | size += Î” |
| Centre | position += Î” / 2 |
| Scale | position and size multiplied by the parent's ratio |

The solver runs after parent resize and before auto-layout of the child's own children. Breakpoints are named frame sizes, and resizing a frame to a breakpoint runs the same solver.

## Components, variants, tokens

- **Instances** hold overrides keyed by `(path-in-component, property)`. Resolution copies the component subtree, applies the variant selection, then applies overrides. Reset removes the override entry. Nested instances resolve recursively with a depth limit of 32 and a cycle check.
- **Variant matrix:** axes `{State: [...], Size: [...], Tone: [...]}`. A variant is one value per axis, and each variant has its own subtree. Missing combinations are allowed and shown as gaps.
- **Properties:** Boolean toggles node visibility, Text replaces a text node's string, Instance Swap replaces a nested instance's component. **Slots** are named empty auto-layout frames in the component, and an instance stores `SlotFill` children inserted there.
- **Visual diff:** compare resolved subtree geometry and style before and after a component edit, and report changed node paths.
- **Tokens (DTCG 2025.10):** tokens are a tree of groups. A token has `$type`, `$value`, optional `$description`, and optional `$extensions`. Aliases use `{group.token}`. A group can `$extends` another group, and own tokens override inherited ones. Resolution is a depth-first alias walk with a visited set, so a cycle or missing target gives an error (Req 44.6). Each collection has modes, and each mode gives one value per token. A node resolves its mode from the nearest ancestor with `mode_override`.
- **Exporters:** DTCG JSON (round trip with the importer), CSS custom properties (`--group-token`), a Tailwind `theme.extend` object, a SwiftUI `Color` and `Font` extension, and Compose `Color.kt` plus Android `colors.xml`. Composite tokens are expanded per platform.

## Prototyping

- **Model:** `Interaction { source: NodeId, trigger, conditions, actions: Vec<Action>, transition }`. Variables are typed `bool | number | string`. Conditions are a small expression tree (`==, !=, <, >, &&, ||, !`) so there is no scripting engine to secure.
- **Runtime:** a deterministic state machine. State is `(current_frame, overlay_stack, variable_values, variant_selection, scroll_positions)`. Each event is matched to interactions, conditions evaluated, and actions applied in order.
- **Smart Animate:** match layers between the two frames by name path. For each matched pair, interpolate position, size, opacity, rotation, corner radius and fill (in linear light) with the easing curve. Unmatched layers fade in or out.
- **Easing:** cubic-BÃ©zier solved by Newton iteration on `x(t)` then `y(t)`. Springs use a damped harmonic oscillator `x(t) = 1 - e^{-Î¶Ï‰t}(cos(Ï‰_d t) + (Î¶Ï‰/Ï‰_d) sin(Ï‰_d t))` for `Î¶ < 1`, with the critically damped and over-damped forms for `Î¶ â‰¥ 1`.
- **Connectors:** each end anchors to a frame edge midpoint or a named port. Elbow connectors route with orthogonal segments around the two frames' bounds using A* on a coarse grid. Curved connectors use a cubic with control points along the edge normals.
- **Play Mode:** a second Tauri window that runs the runtime and renders using the same renderer, with fit or fill scaling and optional bezel images.
- **Comments:** stored in the Lamina_File, anchored to `(NodeId, local offset)` or a canvas point. Orphaned pins keep their last world position.

## Accessibility

- **CVD:** 3Ã—3 matrices applied in linear RGB. Protanopia, deuteranopia and tritanopia use the Machado et al. severity 1.0 matrices. Achromatopsia uses luminance `0.2126R + 0.7152G + 0.0722B` in all channels. Applied as a final full-screen pass, never written to the Document.
- **Target size:** for each interactive node, size in CSS pixels is `size Ã— css_per_unit`. Level AA 2.5.8 passes if the size is at least 24Ã—24, or if a 24 px circle centred on its bounding box does not intersect any other target's circle (spacing exception). AAA 2.5.5 uses 44Ã—44, and the mobile check uses 48 dp.
- **Reading and focus order:** explicit order, else top-to-bottom then left-to-right in the writing direction. The same order feeds the PDF/UA structure tree.
- **Text-scale stress:** re-run text layout at 200% font size and report frames whose text overflows or whose auto-layout became overflowing.

## Prepress

- **Separations:** each ink (C, M, Y, K, and each spot) is a plane at 8 or 16 bits. Overprint preview combines planes with a multiply for overprinting objects and knockout for others.
- **TAC:** per pixel sum of C+M+Y+K. Areas above the limit (default 300%) are highlighted by a heat-map pass.
- **Preflight rules** are independent checks, each producing `{rule, severity, node, message}`: overset text, missing font, broken link, effective PPI below 300 (`image_px / (placed_size_in_inches)`), spot colour conflict (same name with different values), registration colour in text, rich black in body text.
- **Package:** a folder or zip with the `.lamina`, linked files, fonts (skipping fonts whose licence flag forbids embedding), and a report.

## Export

- **PDF writer:** a PDF 1.7 writer producing vector content, ICC OutputIntent, spot colours as Separation colour spaces, trim and bleed boxes, and marks. **PDF/X-1a** requires CMYK and spot only, no transparency (flatten) and all fonts embedded. **PDF/X-4** allows live transparency and ICC-based colour. The validator checks these rules and lists violations before writing (Req 55.4).
- **PDF/UA:** a structure tree (`StructTreeRoot`) built from the reading order, `Alt` on figures, `Artifact` for decorative nodes, `Lang`, `Title` and marked content. UA-1 and UA-2 differ in the target identification metadata and some structure rules, set by a profile.
- **Raster export:** render the slice to a texture at the scale, encode with `image`, `webp` and `ravif` encoders.
- **SVG:** extend the Phase 1 exporter with pixel-aligned output, ID preservation, outlined text, variable-width outlines and the appearance stack.
- **CSS and JSON animation:** state and keyframe export from prototype transitions.

## Components and Interfaces

```rust
// lamina-doc
pub trait Command { fn apply(&mut self, g: &mut DocumentModel) -> Result<(), CommandError>;
                    fn revert(&mut self, g: &mut DocumentModel) -> Result<(), CommandError>;
                    fn serialize(&self) -> CommandRecord; }

// lamina-geom
pub fn insert_anchor_at(path: &mut SubPath, seg: usize, t: f64) -> Result<usize, GeomError>;
pub fn boolean(a: &[SubPath], b: &[SubPath], op: BoolOp, rule: FillRule) -> Vec<SubPath>;
pub fn offset(path: &SubPath, d: f64, join: Join) -> Vec<SubPath>;
pub fn blend(a: &SubPath, b: &SubPath, steps: u32) -> Vec<SubPath>;

// lamina-layout
pub fn resolve_layout(g: &SceneGraph, frame: NodeId, avail: Size) -> LayoutResult;
pub fn apply_pins(g: &SceneGraph, parent: NodeId, old: Size, new: Size) -> Vec<(NodeId, Rect)>;

// lamina-system
pub fn resolve_token(c: &TokenCollection, id: TokenId, mode: ModeId) -> Result<TokenValue, TokenError>;
pub fn import_dtcg(json: &str) -> Result<TokenCollection, DtcgError>;
pub fn export_dtcg(c: &TokenCollection) -> String;

// lamina-color
pub fn contrast_ratio(fg: Rgb, bg: Rgb) -> f64;
pub fn suggest_lightness(fg: Rgb, bg: Rgb, target: f64) -> Option<Rgb>;

// lamina-export
pub trait Inpainter { fn fill(&self, img: &Image, mask: &Mask) -> Result<Image, InpaintError>; }
pub trait SyncProvider { fn send(&self, cmd: &CommandRecord); fn poll(&self) -> Vec<CommandRecord>; }
pub trait FileDialog { fn open(&self) -> Option<PathBuf>; fn save(&self, default: &Path) -> Option<PathBuf>; }
```

## Data Models

SQLite, extending v1. Migration `v1 â†’ v2` runs on a copy, as in Phase 1.

| Table | Purpose |
| --- | --- |
| `meta` | format version, app version, root id, history position, doc name |
| `nodes` | one row per node, MessagePack body, `rev` column for incremental save |
| `entities` | swatches, symbols, tokens, styles, interactions, flows, variables, comments, guides, grids, colour settings (kind + id + body) |
| `blobs` | `hash` (BLAKE3) primary key, `size`, `codec`, `data` |
| `asset_refs` | node or entity â†’ blob hash, link path, last seen mtime |
| `tiles` | `(blob_hash, level, x, y)` â†’ tile blob hash |
| `snapshots` | `id`, `name`, `created_at`, `parent`, `root_ref`, `nodes_ref` |
| `history` | command records with sequence numbers |

**Incremental save:** each node and entity has a revision counter that increments on change. A save writes rows whose `rev` is greater than the last saved `rev`, adds new blobs, and deletes removed rows, in one transaction. A full rewrite (compaction) is available and is what the deterministic test uses.

**Determinism:** rows are written in primary-key order, blobs in hash order, and MessagePack maps in sorted key order. Snapshot timestamps are the only non-deterministic field and are excluded from the determinism check (Req 8.6).

**Snapshots:** a snapshot stores `(node_id â†’ rev)` pairs plus entity revs by reference to a per-revision row store. Restoring creates a new branch pointing at the snapshot's state, so the current branch is untouched (Req 8.5).

## Error handling

| Area | Condition | Behaviour |
| --- | --- | --- |
| Commands | Validation fails | Graph unchanged, `CommandError` returned, nothing added to history |
| Composite | A member fails | Revert members already applied |
| Booleans, trace, warp | Empty or degenerate result | Report, keep sources |
| Tokens | Missing alias, cycle | Error with token path, keep previous value |
| DTCG import | Invalid JSON or schema | Reject with line and path of first error |
| Layout | Constraints unsatisfiable | Use minimum sizes, flag frame `overflow` |
| Layout | No fixed point in 4 iterations | Use last result, flag frame |
| Fonts | Missing | Fallback font, Preflight flag |
| Links | Missing file | Placeholder and Preflight flag |
| `.cube` | Malformed | Reject with line number |
| Barcode | Invalid input | Error, keep previous code |
| Scratch cache | Path unwritable | Error, fall back to temp dir |
| Scratch cache | Quota reached | Evict oldest entries |
| GPU | Device lost | Recreate or software fallback (Phase 1) |
| PDF/X | Rule violation | List violations, do not write |
| Export | Destination unwritable | Error, existing file unchanged (atomic write) |
| Long jobs | Cancelled | Stop, discard partial results, Document unchanged |
| Inpainting | No provider | Commands disabled with setup hint |
| File open | Newer format | Refuse and report required version |

Long jobs (trace, package, data merge, export) run on a worker with a cancel token and a progress channel. Results are applied as one Command on completion.

## Testing strategy

Property-based testing (`proptest`, at least 100 cases per property) fits the pure logic: geometry, solvers, resolvers, parsers and serializers, colour maths and file round trips. Other behaviour uses the strategies below.

| Area | Strategy |
| --- | --- |
| Geometry, layout, tokens, colour, text layout, a11y, prepress maths | Property-based tests, plus example tests for edges |
| Serializers and parsers (DTCG, `.cube`, `.lamina`, CSV, SwiftUI/CSS output) | Round-trip properties, malformed-input properties |
| Compositor, filters, brushes, warp | Golden-image tests against a CPU reference, tolerance 2% of pixels over 32/255 |
| Rendering, panels, workspaces, Play Mode window | Example and manual tests, UI smoke tests |
| PDF/X and PDF/UA | Example tests with fixture documents, structural validation with an external validator in CI where available (veraPDF) |
| Barcodes and QR | Decode with an independent decoder crate in tests |
| Integration | End-to-end tests of open, edit, save, reopen, export for each workspace |
| Performance | Criterion benchmarks for frame time (10k nodes), layout (1k frames), raster composite, tile decode, save of 10k nodes |
| Fonts and scripts | Fixture strings in Arabic, Hebrew, Devanagari, with expected glyph clusters |

Library: `proptest` for Rust. UI code uses `vitest` and `fast-check` for pure TypeScript logic if any is added.

### Traceability

| Requirements | Section |
| --- | --- |
| 1, 2 | Quick Pen: solver and new operations |
| 3, 4, 7 | Components (editor, app), Architecture |
| 5, 10, 11, 13, 16 | Boolean and Shape Builder, Variable width, offset, blend, Components |
| 6, 8 | Unified Scene Graph schema, Data models |
| 9, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32 | Raster engine |
| 12 | Scene Graph schema (Appearance), Variable width, offset, blend |
| 14, 15 | Scene Graph schema (SymbolInstance, patterns), Data models |
| 17, 18, 19, 20 | Warp, grids, trace, codes |
| 21, 22, 53 | Colour system |
| 33, 34, 35, 36, 37, 38, 39 | Text and editorial layout, Prepress |
| 40, 55, 56 | Prepress, Export |
| 41, 42 | Auto-Layout constraint resolution |
| 43, 44, 45 | Components, variants, tokens |
| 46, 47, 48, 49, 50 | Prototyping |
| 51, 52 | Accessibility |
| 54 | Export (code snippets), Components and interfaces |
| 57, 58 | Key decisions, Testing strategy |


## Correctness Properties

A property is a statement that must hold for all valid inputs. Each property below is checked by a property-based test with at least 100 generated cases. Properties that restate a round trip or invariant of an earlier property are merged.

### Property 1: Subdivision preserves the curve
For any cubic Segment and any `t` in `[0.001, 0.999]`, inserting an Anchor at `t` yields two cubics whose sampled points lie within 0.001 units of the original curve, and the new Anchor lies on the original curve.
**Validates: Requirements 1.1, 1.2**

### Property 2: Healing delete keeps continuity
For any path and any deleted Smooth Anchor, the two neighbouring Smooth Anchors have collinear handles afterwards, and all control points are finite.
**Validates: Requirements 2.1**

### Property 3: Symmetric handles
For any Anchor in symmetric mode and any handle drag, the opposite handle equals the reflection of the dragged handle through the Anchor.
**Validates: Requirements 2.5**

### Property 4: Smart guide detection
For any two rectangles and moved position, a guide is reported on an axis if and only if the corresponding edges or centres differ by at most the threshold.
**Validates: Requirements 3.1, 3.2, 34.4**

### Property 5: Primitive bounds
For any rectangle with per-corner radii and any smoothing value in `[0, 1]`, the generated path is finite, lies within the rectangle bounds, and each corner radius is clamped to half the shorter side.
**Validates: Requirements 5.1, 5.2**

### Property 6: No dangling references
For any scene with Interactions, Instances, Token bindings and comments, after a Node is deleted no Interaction or Instance refers to it, and bindings and comments are removed or flagged.
**Validates: Requirements 6.4, 46.5**

### Property 7: Cycle rejection
For any reparent, instance, symbol or component edit that would create a cycle, the edit is rejected and the Document is unchanged.
**Validates: Requirements 6.5**

### Property 8: Document and snapshot round trip
For any Document including blobs, entities, comments, Layer_Styles and accessibility metadata, saving then opening yields an equal Document. For any Snapshot, restoring it yields a state equal to the stored state, and the previous branch is unchanged.
**Validates: Requirements 8.4, 8.5, 28.3, 50.1, 52.3, 6.3**

### Property 9: Deterministic save and blob deduplication
Saving the same Document twice produces identical bytes, excluding Snapshot timestamps. Adding identical content any number of times stores exactly one blob.
**Validates: Requirements 8.1, 8.2, 8.6**

### Property 10: Incremental save equals full save
For any sequence of edits followed by an incremental save, opening the file yields the same Document as opening a full save of the final state.
**Validates: Requirements 8.3**

### Property 11: Tile coverage
For any visible rectangle and zoom, the requested tiles at the chosen mip level cover the rectangle and no tile outside it plus a one-tile margin is requested.
**Validates: Requirements 9.1**

### Property 12: Cache eviction
For any sequence of inserts and accesses, after each insert the total size is at most the budget (GPU cache) or the quota (scratch cache), and the evicted entries are the least recently used (GPU) or oldest (scratch) entries, matching a reference model.
**Validates: Requirements 9.3, 9.5**

### Property 13: Boolean identities
For any two simple polygons, `area(union) = area(a) + area(b) - area(intersect)`, `area(subtract) = area(a) - area(intersect)`, and `area(exclude) = area(union) - area(intersect)`, within tolerance.
**Validates: Requirements 10.1**

### Property 14: Inside stroke stays inside
For any closed path and stroke width, an inside-aligned stroke outline lies within the path's fill region within tolerance.
**Validates: Requirements 12.2**

### Property 15: Offset distance
For any convex path and distance `d`, every point of the offset path is at distance `|d|` from the original within tolerance.
**Validates: Requirements 12.4**

### Property 16: Width interpolation is bounded
For any width profile, the interpolated width at any position lies between the minimum and maximum of its neighbouring width points.
**Validates: Requirements 13.3**

### Property 17: Symbol instances track the definition
For any Symbol definition and any Instance without overrides, the resolved geometry equals the definition geometry under the Instance transform. After Reset Overrides, any Instance equals this.
**Validates: Requirements 14.2, 14.4**

### Property 18: Pattern periodicity
For any pattern layout and tile, the generated geometry is invariant under translation by the tile period.
**Validates: Requirements 15.3**

### Property 19: Blend steps and endpoints
For any two paths and step count `n`, the Blend yields `n` intermediate paths, interpolation at 0 and 1 reproduces the source geometry, and resampling gives matching anchor counts without changing the outline beyond tolerance.
**Validates: Requirements 16.1, 16.2, 16.3, 16.5**

### Property 20: Plane snapping
For any point and active Perspective_Grid plane, the snapped point maps through the inverse homography onto the plane lattice.
**Validates: Requirements 18.2**

### Property 21: Trace fidelity
For any generated filled shape rasterised to an image, tracing and re-rasterising differs from the source in at most the preset's tolerance fraction of pixels.
**Validates: Requirements 19.2**

### Property 22: QR round trip
For any valid input text and error correction level, decoding the generated QR code with an independent decoder returns the text.
**Validates: Requirements 20.3**

### Property 23: Swatch binding
For any set of Nodes bound to a Swatch, after editing the Swatch every bound Node resolves to the new colour. Exporting then importing a Swatch_Book yields an equal book.
**Validates: Requirements 21.1, 21.3**

### Property 24: Recolor
For any palette and harmony move, colours that were equal before remain equal after. With contrast lock, every locked pair keeps a contrast ratio at least its original ratio, or the nearest achievable one.
**Validates: Requirements 22.2, 22.3**

### Property 25: Blend mode formulas
For any source and backdrop colours and any blend mode, the result matches the W3C compositing formula. Normal returns the source, and Multiply with white backdrop returns the source.
**Validates: Requirements 23.1**

### Property 26: Alpha lock and mask isolation
For any brush stroke on a layer with alpha lock the alpha channel is unchanged. For any paint on a Layer_Mask the layer pixels are unchanged.
**Validates: Requirements 23.3, 24.3**

### Property 27: Group flattening
For any nested groups with Normal blend and opacity 1, compositing the nested tree equals compositing the flattened layer list.
**Validates: Requirements 23.4**

### Property 28: Channel round trip
For any selection, saving it as an alpha channel and loading it yields the same selection.
**Validates: Requirements 25.2, 25.3**

### Property 29: Smart Container content swap
For any Smart_Container, replacing its content leaves its filter stack and Perspective_Warp equal to the originals.
**Validates: Requirements 26.3**

### Property 30: Adjustment identity and mask
For any adjustment at its identity parameters the output equals the input. For any mask, pixels where the mask is zero equal the input. Any malformed `.cube` file is rejected.
**Validates: Requirements 27.1, 27.3, 27.4**

### Property 31: Frequency separation recombines
For any image and radius, combining the low and high layers reproduces the image within 1/255 per channel, and the filtered Node's source pixels are unchanged by any Smart_Filter.
**Validates: Requirements 29.3, 29.4**

### Property 32: Magic wand and selection algebra
For any image, seed and tolerance, every selected pixel is connected to the seed and within the tolerance. Adding and subtracting selections equals set union and difference.
**Validates: Requirements 30.2, 30.4**

### Property 33: Brush dynamics
For any pressure curve, size, opacity and flow are non-decreasing in pressure. Stamps are placed at the configured spacing along the stroke, and the same seed reproduces the same stroke.
**Validates: Requirements 31.1, 31.2**

### Property 34: Perspective crop corners
For any non-degenerate quad, the homography maps the four quad corners to the four output rectangle corners.
**Validates: Requirements 32.3**

### Property 35: Parent page cascade
For any Parent_Page and Pages that use it, each Page resolves to the Parent_Page items plus its own, overrides survive Parent_Page edits, and the page number of Page `i` equals `i` plus the start offset.
**Validates: Requirements 33.2, 33.3, 33.4, 33.5**

### Property 36: Grid geometry and baseline snap
For any margin, column and gutter settings, columns plus gutters sum to the content width. A snapped baseline equals the offset plus an integer multiple of the line spacing.
**Validates: Requirements 34.1, 34.3**

### Property 37: Text flow
For any story and frame chain, the concatenated text across frames equals the story text, overset is true if and only if text remains after the last frame, and justified lines other than the last fill the column width.
**Validates: Requirements 35.4, 36.6, 37.4**

### Property 38: Style resolution and GREP
For any style hierarchy, the resolved value follows the precedence object, paragraph, character, local override. For any pattern and text, exactly the regex matches receive the GREP style.
**Validates: Requirements 37.1, 37.2**

### Property 39: Text wrap exclusion
For any wrapping contour and text, no laid-out line box intersects the exclusion region.
**Validates: Requirements 37.5**

### Property 40: Data merge
For any template and records, the merge produces one output per record, and missing fields produce empty text and one report entry each.
**Validates: Requirements 38.3, 38.5**

### Property 41: Production layers excluded
For any Document, exporting artwork with Dieline Nodes present equals exporting the same Document without them.
**Validates: Requirements 39.3**

### Property 42: TAC and preflight maths
For any pixel, TAC equals the sum of its ink percentages and is flagged if and only if it exceeds the limit. Effective PPI equals image pixels divided by placed inches.
**Validates: Requirements 40.2, 40.4**

### Property 43: Auto-layout invariants
For any frame, children and constraints: every child size is within its minimum and maximum; with wrap no line exceeds the available main size unless a single child does; gaps between flow children equal the gap setting; paint order is sorted by z-index and stable; adding an absolutely positioned child does not change the other children; and when constraints cannot be met, children take their minimum sizes and the frame is flagged.
**Validates: Requirements 41.2, 41.3, 41.4, 41.5, 41.6, 41.8**

### Property 44: Incremental layout equals full layout
For any frame tree and any change, incremental recomputation equals a full recomputation.
**Validates: Requirements 41.7**

### Property 45: Pin constraints
For any parent resize `Î”` and pin, Start leaves position unchanged, End moves position by `Î”`, Both grows size by `Î”`, Centre moves position by `Î”/2`, and Scale multiplies by the parent ratio.
**Validates: Requirements 42.1, 42.2**

### Property 46: Instance resolution
For any Component and Instance, the resolved Instance equals the Component subtree with the variant and overrides applied. Resetting an override equals having none. Diffing two identical trees is empty.
**Validates: Requirements 43.1, 43.3, 43.7**

### Property 47: Token resolution
For any Token collection, a Node bound to a Token resolves to the value of the active Mode, the binding survives value changes, and any missing alias or cycle is reported with the previous value kept.
**Validates: Requirements 44.4, 44.5, 44.6**

### Property 48: DTCG round trip
For any valid Token_Collection, importing the exported DTCG 2025.10 JSON yields an equal collection. For any malformed JSON the import is rejected with the location of the first error.
**Validates: Requirements 45.1, 45.2, 45.4, 45.5**

### Property 49: Prototype expressions and motion
For any expression and variable values, evaluation matches a reference evaluator. For any pair of frames, Smart Animate at 0 equals the start state and at 1 the end state. For any cubic-BÃ©zier with control x in `[0, 1]`, easing is monotone with `f(0) = 0` and `f(1) = 1`.
**Validates: Requirements 46.4, 47.2, 47.3**

### Property 50: Connector routing
For any two Frames and moves, connector endpoints lie on the Frame edges after re-routing, and every elbow Connector segment is horizontal or vertical.
**Validates: Requirements 49.1, 49.2**

### Property 51: WCAG contrast
For any two colours, the contrast ratio is symmetric, between 1 and 21, and 21 for black on white. For any failing pair, the suggested colour has the same hue and meets the target, or none is returned if unreachable.
**Validates: Requirements 51.1, 51.3**

### Property 52: Target size
For any control size and neighbours, the AA, AAA and mobile checks flag a control if and only if it is below the size and the spacing exception does not apply, matching a reference implementation.
**Validates: Requirements 51.4, 51.5, 51.6**

### Property 53: Colour vision simulation
For any gray input every CVD matrix returns the input, and Achromatopsia returns equal channels for any input.
**Validates: Requirements 52.1**

### Property 54: Colour space round trip and gamut
For any in-gamut colour, converting sRGB to Display P3 and back returns the original within tolerance. In-gamut colours are never flagged out of gamut.
**Validates: Requirements 53.1, 53.3**

### Property 55: Export dimensions
For any slice, scale and format, the exported image dimensions equal the slice size times the scale rounded to whole pixels, and pixel-aligned SVG coordinates are on the pixel grid.
**Validates: Requirements 56.1, 56.2**

### Property 56: Cancellation
For any long operation cancelled at any point, the Document is unchanged.
**Validates: Requirements 58.5**

