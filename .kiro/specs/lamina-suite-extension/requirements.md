# Requirements Document

## Introduction

This spec extends the Phase 1 core (`lamina-phase1-core`) into the full Lamina suite: precision vector craft, non-destructive raster and mockups, editorial layout and prepress, UX/UI auto-layout with components and design tokens, interactive prototyping, accessibility audits, and colour management with developer handoff and production export. All features share one Scene_Graph and one `.lamina` file format, and are organised into five contextual Workspaces (Vector, Pixel, Layout, UI/Prototype, Inspect/Prepress).

The spec has two parts:

1. **Phase 1 completion (Requirements 1 to 5).** Items from the original Quick Pen and primitive brief that the Phase 1 implementation does not yet provide: on-path insertion by de Casteljau subdivision, endpoint resumption, handle-break override, smart guides, guide-aware snapping, native file dialogs, and the remaining primitives.
2. **Phases 2 to 6 (Requirements 6 to 46).** The remaining modules, delivered in the order of the phased plan in the project brief.

The existing stack is retained: a Rust core with wgpu and Vello rendering, hosted by Tauri 2 with a TypeScript UI. The design phase compares this against TypeScript with CanvasKit and WebGPU, and records the decision. Cloud services are never required. Real-time sync is an optional pluggable interface only. No trademarked swatch books or proprietary file formats are bundled.

## Glossary

- **Lamina_App**: The desktop application comprising the Rust core and the TypeScript UI.
- **Workspace**: One of five UI modes (Vector, Pixel, Layout, UI_Prototype, Inspect_Prepress) that expose different tools over the same Document.
- **Document**: An open Lamina project consisting of one Scene_Graph, assets, tokens and a Command_History.
- **Scene_Graph**: The hierarchical tree of Nodes belonging to a Document.
- **Node**: An element of the Scene_Graph, such as Page, Artboard, Frame, Group, Vector_Path, Raster_Layer, Text_Frame, Smart_Container, Adjustment_Layer, Component or Instance.
- **Renderer**: The Rust component that draws the Scene_Graph using wgpu and Vello.
- **Viewport**: The GPU-rendered canvas in which the Document is displayed and edited.
- **Vector_Path**: A Node holding subpaths made of Anchors and Segments.
- **Anchor**: A point on a Vector_Path with a position, a mode (Smooth, Corner or Independent) and tangent handles.
- **Segment**: A cubic Bézier curve or straight line between two consecutive Anchors.
- **Quick_Pen**: The curvature-first pen tool that creates and edits Vector_Paths.
- **Spline_Solver**: The Rust component that computes cubic Bézier control points for Anchors.
- **Direct_Selection_Tool**: The tool that edits individual Anchors and handles.
- **Primitive_Tools**: The tools that create rectangles, ellipses, arcs, pies, lines, polygons, stars and spirals.
- **Snapper**: The component that snaps moved points to the Pixel_Grid, guides, Anchors and smart guides.
- **Smart_Guides**: Temporary alignment and distance indicators shown between Nodes while moving.
- **Lamina_File**: A `.lamina` archive containing the serialized Scene_Graph, content-addressed binary blobs, snapshots and Command_History.
- **Blob_Store**: The part of the Lamina_File that stores binary assets keyed by content hash.
- **Snapshot**: A named, restorable version of a Document stored in a Lamina_File.
- **Command**: An undoable, serializable edit operation applied to a Document.
- **Command_History**: The ordered list of executed Commands with an undo and redo position.
- **Sync_Interface**: An optional pluggable interface for external real-time synchronisation of a Document.
- **Scratch_Cache**: The on-disk cache used for decoded tiles and large intermediates, with a configurable path and quota.
- **Tile_Pyramid**: A set of mipmapped tiles used to render large raster content.
- **Shape_Engine**: The component that performs Boolean operations on Vector_Paths.
- **Shape_Builder**: The tool that merges or punches regions of overlapping shapes by dragging.
- **Appearance_Stack**: The ordered list of fills, strokes and effects applied to a Node.
- **Width_Tool**: The tool that edits variable stroke width profiles along a path.
- **Blend_Tool**: The tool that interpolates between two or more paths.
- **Symbol**: A reusable vector definition with Instances that carry per-instance overrides.
- **Pattern_Editor**: The tool that edits seamless repeating tiles.
- **Warp_Tool**: The tool that applies envelope distort or mesh warp to artwork.
- **Perspective_Grid**: A perspective or isometric grid with plane-aware snapping.
- **Trace_Engine**: The component that converts a raster image into Vector_Paths.
- **Code_Generator**: The component that generates vector QR codes and barcodes.
- **Swatch**: A named colour stored in the Document and linked to the Nodes that use it.
- **Swatch_Book**: A collection of Swatches, including open Lab and CMYK spot books.
- **Recolor_Tool**: The tool that remaps palettes across selected artwork.
- **Raster_Layer**: A Node holding bitmap pixels stored as tiles.
- **Compositor**: The GPU component that blends layers with blend modes, masks and styles.
- **Layer_Mask**: A grayscale raster mask or a vector clipping mask attached to a Node.
- **Channels_Panel**: The panel that shows colour channels and stores alpha selections.
- **Smart_Container**: A Node that wraps an embedded or linked bitmap or sub-document with a Smart_Filter stack and a Perspective_Warp.
- **Perspective_Warp**: A quad or mesh transform that maps content onto a surface.
- **Adjustment_Layer**: A non-destructive Node that applies a colour adjustment to the layers below it.
- **Layer_Style**: A non-destructive effect such as drop shadow, glow, overlay, stroke or bevel.
- **Smart_Filter**: A non-destructive filter attached to a Node or Smart_Container.
- **Selection_Tools**: The Marquee, Lasso, Magic Wand, Colour Range and Quick Mask tools.
- **Brush_Engine**: The component that paints pressure-sensitive strokes with dynamics and tips.
- **Retouch_Tools**: Healing, Spot Healing, Clone Stamp, Liquify, Puppet Warp and Perspective Crop.
- **Inpainting_Hook**: A pluggable interface that calls a local or API-based inpainting provider.
- **Layout_Engine**: The component that manages Pages, Spreads, Parent_Pages, grids and text flow.
- **Page**: A Node that represents one page in a multi-page Document.
- **Spread**: A group of facing Pages.
- **Parent_Page**: A master template whose content cascades onto other Pages.
- **Typography_Engine**: The component that shapes and lays out text, including OpenType features and complex scripts.
- **Text_Frame**: A Node that contains text and may be threaded to other Text_Frames.
- **Style_System**: The cascading Paragraph, Character and Object Styles, including GREP styles.
- **Table_Engine**: The component that lays out and styles tables.
- **Data_Merge**: The feature that fills a template from CSV or JSON records.
- **Dieline**: A Node tagged as Cut, Crease, Perforation, Fold, Foil, Emboss or Spot_UV that does not print as artwork.
- **Prepress_Engine**: The component that performs overprint preview, ink separation and total area coverage analysis.
- **TAC**: Total area coverage, the sum of ink percentages at a point.
- **Preflight**: The live check of a Document against production rules.
- **Packager**: The component that bundles a Lamina_File, links and fonts into one archive.
- **Auto_Layout_Engine**: The component that resolves Flex and Grid Auto_Layout_Frames.
- **Auto_Layout_Frame**: A Frame whose children are positioned by Flex or Grid rules.
- **Constraint_Solver**: The component that resolves pin constraints when a Frame is resized.
- **Breakpoint**: A named viewport size used for responsive design.
- **Component**: A main definition from which Instances are created.
- **Instance**: A Node that references a Component and may carry overrides.
- **Variant_Matrix**: The table of property axes and values that defines the variants of a Component.
- **Token**: A typed design value that follows the W3C DTCG 2025.10 specification.
- **Token_Collection**: A group of Tokens with one or more Modes.
- **Mode**: A named set of Token values, such as Light or Dark.
- **Token_Exporter**: The component that writes Tokens as DTCG JSON, CSS, Tailwind, SwiftUI or Compose files.
- **Prototype_Engine**: The component that stores and runs interaction graphs.
- **Interaction**: A connection from a trigger on a Node to an action.
- **Play_Mode**: The standalone preview window that runs the Prototype_Engine.
- **Smart_Animate**: The transition that interpolates matching layers between two frames.
- **Connector**: An elbow or curved line anchored to Frames that re-routes when they move.
- **Section**: A labelled, collapsible container on the canvas.
- **Comment_Pin**: A threaded comment anchored to a Node or canvas position and stored in the Lamina_File.
- **Accessibility_Auditor**: The component that checks contrast, target size, structure and text scaling.
- **WCAG**: The Web Content Accessibility Guidelines, version 2.2.
- **CVD_Filter**: A colour vision deficiency simulation shader.
- **Colour_Manager**: The component that converts between sRGB, Display P3, CMYK and Lab with ICC profiles.
- **Inspect_Panel**: The read-only panel that shows measurements, Token names and code snippets.
- **Export_Engine**: The component that writes SVG, PDF, raster formats, Token files and packages.
- **Asset_Slice**: A named export region with one or more scale and format settings.

## Requirements

### Requirement 1: On-Path Anchor Insertion

**User Story:** As a designer, I want to click a path segment to add an anchor without changing the shape, so that I can add editing points where I need them.

#### Acceptance Criteria

1. WHEN the user clicks a Segment of a Vector_Path with Quick_Pen, THE Quick_Pen SHALL insert an Anchor at the nearest point on that Segment using de Casteljau subdivision.
2. WHEN an Anchor is inserted by subdivision, THE Quick_Pen SHALL keep the rendered outline of the Vector_Path within 0.001 document units of the outline before insertion.
3. WHEN an Anchor is inserted into a straight Segment, THE Quick_Pen SHALL create two straight Segments.
4. WHEN the user hovers a Segment with Quick_Pen, THE Viewport SHALL highlight that Segment and show the insertion point.
5. WHEN an Anchor is inserted, THE Lamina_App SHALL record the insertion as one Command.

### Requirement 2: Healing Deletion, Resumption and Handle Override

**User Story:** As a designer, I want to delete nodes cleanly, continue open paths and break handles on demand, so that I can finish and refine curves quickly.

#### Acceptance Criteria

1. WHEN the user presses Delete or Backspace with an Anchor selected in Quick_Pen, THE Quick_Pen SHALL remove the Anchor and recompute the neighbouring tangents so the curve is continuous.
2. WHEN the user clicks the end Anchor of an open Vector_Path with Quick_Pen, THE Quick_Pen SHALL resume drawing from that Anchor.
3. WHEN the user clicks the opposite end Anchor of an open Vector_Path while drawing from one end, THE Quick_Pen SHALL close the Vector_Path.
4. WHILE the user holds Ctrl or Cmd and drags an Anchor with Quick_Pen, THE Quick_Pen SHALL expose that Anchor's handles for manual editing and set its mode to Independent.
5. WHERE the user selects symmetric handle mode, THE Quick_Pen SHALL keep both handles of the Anchor equal in length and opposite in direction.
6. IF deleting an Anchor would leave fewer than two Anchors, THEN THE Quick_Pen SHALL delete the Vector_Path Node.

### Requirement 3: Smart Guides and Guide-Aware Snapping

**User Story:** As a designer, I want alignment feedback and snapping to my guides, so that I can place objects precisely.

#### Acceptance Criteria

1. WHILE the user moves a Node, THE Lamina_App SHALL show Smart_Guides when the Node edges or centres align with another Node within 6 screen pixels.
2. WHILE the user moves a Node, THE Lamina_App SHALL show equal-spacing indicators when the gap to two neighbouring Nodes is equal.
3. WHEN the user creates, moves or deletes a guide, THE Lamina_App SHALL pass the guide to the Snapper in the Rust core.
4. WHERE the Snapper is enabled, THE Snapper SHALL snap to guides created in the UI.
5. WHEN the user holds Alt over a Node, THE Lamina_App SHALL show distance measurements to the hovered Node.

### Requirement 4: Native File Dialogs and Document Properties

**User Story:** As a user, I want native open and save dialogs, so that I do not have to type file paths.

#### Acceptance Criteria

1. WHEN the user chooses Open, Save As or Export, THE Lamina_App SHALL show the operating system file dialog.
2. WHEN the user chooses a file in the dialog, THE Lamina_App SHALL pass the selected path to the matching command.
3. WHEN the user cancels the dialog, THE Lamina_App SHALL leave the Document unchanged.
4. THE Lamina_App SHALL enable the Undo and Redo controls only when the Command_History has an operation to undo or redo.
5. WHEN the user selects a Node, THE Lamina_App SHALL show the current fill and stroke of the Node in the properties panel.

### Requirement 5: Extended Shape Primitives

**User Story:** As a designer, I want complete shape primitives with live corner controls, so that I can build brand geometry without drawing by hand.

#### Acceptance Criteria

1. THE Primitive_Tools SHALL create rectangles with an independent radius for each corner.
2. WHERE smooth corners are enabled for a rectangle, THE Primitive_Tools SHALL generate squircle corners with a smoothing value from 0 to 1.
3. THE Primitive_Tools SHALL create ellipses, arcs, pies, lines, polygons, stars and spirals.
4. WHEN the user drags a live corner widget, THE Viewport SHALL update the corner radius in real time.
5. WHEN the user chooses Convert to Path, THE Lamina_App SHALL replace the primitive with an equivalent Vector_Path in one Command.
6. THE Spiral primitive SHALL expose turns, decay and start radius parameters.

### Requirement 6: Extended Scene Graph Node Types

**User Story:** As a designer, I want one scene graph that holds every kind of content, so that vector, raster, layout and UI objects coexist on one canvas.

#### Acceptance Criteria

1. THE Scene_Graph SHALL support Page, Artboard, Frame, Auto_Layout_Frame, Section, Group, Vector_Path, Raster_Layer, Smart_Container, Adjustment_Layer, Text_Frame, Component and Instance Node types.
2. THE Scene_Graph SHALL allow Nodes of different types to coexist on the same Artboard or Page.
3. THE Scene_Graph SHALL store linked Document assets, Tokens, Symbols and Interactions as first-class entities with stable identifiers.
4. WHEN a Node is deleted, THE Scene_Graph SHALL remove or flag every reference to it from Interactions, Instances and Token bindings.
5. IF an edit would create a reference cycle, THEN THE Scene_Graph SHALL reject the edit and leave the Document unchanged.

### Requirement 7: Workspaces

**User Story:** As a designer, I want contextual workspaces over the same document, so that I see the tools I need for each kind of work.

#### Acceptance Criteria

1. THE Lamina_App SHALL provide the Vector, Pixel, Layout, UI_Prototype and Inspect_Prepress Workspaces.
2. WHEN the user switches Workspace, THE Lamina_App SHALL change the visible tools and panels without changing the Document.
3. THE Lamina_App SHALL allow every Node type to be selected and viewed in every Workspace.
4. WHEN the Lamina_App restarts, THE Lamina_App SHALL restore the last active Workspace.

### Requirement 8: Extended Local File Format

**User Story:** As a designer, I want a self-contained, versioned file, so that my work is portable and recoverable without any cloud service.

#### Acceptance Criteria

1. THE Lamina_File SHALL store binary assets in the Blob_Store keyed by content hash.
2. WHEN the same binary content is added more than once, THE Blob_Store SHALL store one copy.
3. WHEN the user saves a Document, THE Lamina_App SHALL write only changed Nodes and new blobs.
4. WHEN the user creates a Snapshot, THE Lamina_App SHALL store the Scene_Graph state under a name and timestamp.
5. WHEN the user restores a Snapshot, THE Lamina_App SHALL load the stored state as a new branch without deleting the current state.
6. THE Lamina_File SHALL be deterministic: saving the same Document twice SHALL produce identical bytes, excluding Snapshot timestamps.
7. IF a Lamina_File was written by a newer format version, THEN THE Lamina_App SHALL refuse to open it and report the required version.
8. THE Lamina_App SHALL run without any network connection or account.
9. WHERE a Sync_Interface provider is installed, THE Lamina_App SHALL send and receive Commands through the Sync_Interface.

### Requirement 9: Large Canvas Memory Management

**User Story:** As a designer, I want large high-resolution files to stay stable, so that the app does not run out of memory.

#### Acceptance Criteria

1. THE Renderer SHALL draw Raster_Layers from a Tile_Pyramid with mipmap levels.
2. THE Lamina_App SHALL decode raster assets lazily when a tile first becomes visible.
3. WHEN GPU texture memory exceeds the configured budget, THE Renderer SHALL evict least recently used tiles.
4. THE Lamina_App SHALL let the user set the Scratch_Cache path and a quota in megabytes.
5. IF the Scratch_Cache reaches its quota, THEN THE Lamina_App SHALL evict the oldest entries before writing new ones.
6. IF the Scratch_Cache path is unwritable, THEN THE Lamina_App SHALL show an error and use the system temporary folder.

### Requirement 10: Boolean Operations

**User Story:** As a designer, I want to combine shapes with Boolean operations, so that I can build complex forms from simple ones.

#### Acceptance Criteria

1. THE Shape_Engine SHALL provide Union, Subtract, Intersect, Exclude and Divide.
2. WHERE non-destructive mode is selected, THE Shape_Engine SHALL keep the source Nodes and recompute the result when they change.
3. WHERE destructive mode is selected, THE Shape_Engine SHALL replace the source Nodes with the result Vector_Path.
4. WHEN a Boolean operation finishes, THE Lamina_App SHALL record it as one Command.
5. IF a Boolean operation produces an empty result, THEN THE Shape_Engine SHALL report an empty result and leave the source Nodes unchanged.

### Requirement 11: Shape Builder Tool

**User Story:** As a designer, I want to drag across overlapping regions to merge or remove them, so that I can build shapes interactively.

#### Acceptance Criteria

1. WHEN the user drags across regions of overlapping selected shapes with the Shape_Builder, THE Shape_Builder SHALL merge those regions into one shape.
2. WHEN the user holds Alt and clicks or drags regions, THE Shape_Builder SHALL remove those regions.
3. WHILE the user drags, THE Viewport SHALL highlight the regions that will be merged.
4. WHEN the user releases the pointer, THE Lamina_App SHALL apply the result as one Command.

### Requirement 12: Appearance Stack

**User Story:** As a designer, I want multiple fills and strokes on one object, so that I can build rich styling non-destructively.

#### Acceptance Criteria

1. THE Appearance_Stack SHALL hold any number of ordered fills, strokes and effects.
2. THE Appearance_Stack SHALL support stroke alignment of inside, centre and outside.
3. THE Appearance_Stack SHALL support caps, joins, dashes and arrowheads on strokes.
4. WHEN the user chooses Offset Path, THE Lamina_App SHALL show a live offset preview and create the offset Vector_Path when confirmed.
5. WHEN the user chooses Expand Appearance, THE Lamina_App SHALL convert the Appearance_Stack into plain Vector_Paths that render identically.
6. WHEN the user reorders an item in the Appearance_Stack, THE Renderer SHALL redraw the Node with the new order.

### Requirement 13: Variable Width Strokes

**User Story:** As a designer, I want strokes whose width changes along the path, so that I can create calligraphic and tapered lines.

#### Acceptance Criteria

1. WHEN the user drags on a path with the Width_Tool, THE Width_Tool SHALL add a width point at that position.
2. WHEN the user drags a width point, THE Renderer SHALL update the stroke outline in real time.
3. THE Width_Tool SHALL interpolate widths smoothly between width points.
4. WHEN the user saves a width profile, THE Lamina_App SHALL make it available to other paths.
5. THE SVG_Exporter SHALL export a variable-width stroke as a filled outline path.

### Requirement 14: Symbols

**User Story:** As a designer, I want reusable vector symbols, so that I can update many copies at once.

#### Acceptance Criteria

1. WHEN the user creates a Symbol from selected Nodes, THE Lamina_App SHALL add the definition to the Symbol library and replace the selection with an Instance.
2. WHEN the user edits a Symbol definition, THE Lamina_App SHALL update every Instance.
3. THE Lamina_App SHALL let each Instance override transform and tint.
4. WHEN the user chooses Reset Overrides, THE Lamina_App SHALL restore the Instance to the definition.
5. IF the user deletes a Symbol that has Instances, THEN THE Lamina_App SHALL ask whether to detach or delete the Instances.

### Requirement 15: Seamless Pattern Editor

**User Story:** As a designer, I want to design repeating tiles, so that I can create textures and backgrounds.

#### Acceptance Criteria

1. THE Pattern_Editor SHALL support Grid, Brick by Row, Brick by Column and Hex tile layouts.
2. WHILE the user edits a tile, THE Viewport SHALL show the repeated pattern live.
3. THE Pattern_Editor SHALL produce tiles that repeat without visible seams.
4. WHEN the user applies a pattern, THE Lamina_App SHALL store it as a fill in the Appearance_Stack.

### Requirement 16: Blend Tool

**User Story:** As a designer, I want to blend between shapes, so that I can create smooth transitions of form and colour.

#### Acceptance Criteria

1. WHEN the user selects two or more paths and applies the Blend_Tool, THE Blend_Tool SHALL create intermediate paths between them.
2. THE Blend_Tool SHALL interpolate geometry, stroke width, spacing and colour.
3. WHERE the user sets a step count, THE Blend_Tool SHALL create that number of intermediate steps.
4. WHEN a source path changes, THE Blend_Tool SHALL recompute the blend.
5. IF the paths have different anchor counts, THEN THE Blend_Tool SHALL resample them to matching anchor counts before interpolation.

### Requirement 17: Envelope and Mesh Warp

**User Story:** As a designer, I want to distort artwork with an envelope or mesh, so that I can bend shapes to a form.

#### Acceptance Criteria

1. THE Warp_Tool SHALL provide preset envelope warps and a user-defined mesh.
2. WHEN the user drags a mesh control point, THE Viewport SHALL show the distorted artwork in real time.
3. WHEN the user chooses Expand, THE Warp_Tool SHALL convert the distorted artwork into plain Vector_Paths.
4. WHERE the warp is non-destructive, THE Lamina_App SHALL keep the original artwork editable.

### Requirement 18: Perspective and Isometric Grids

**User Story:** As a designer, I want perspective and isometric grids, so that I can draw objects in consistent 3D space.

#### Acceptance Criteria

1. THE Perspective_Grid SHALL provide one-point, two-point and three-point perspective and an isometric grid.
2. WHILE the user draws or moves a Node on a grid plane, THE Snapper SHALL keep the Node on that plane.
3. WHEN the user switches the active plane, THE Lamina_App SHALL apply later edits to the new plane.
4. WHEN the user toggles the Perspective_Grid, THE Viewport SHALL show or hide it immediately.

### Requirement 19: Image Trace

**User Story:** As a designer, I want to convert a bitmap to vectors, so that I can reuse logos and sketches.

#### Acceptance Criteria

1. THE Trace_Engine SHALL provide monochrome, posterized and logo presets.
2. WHEN the user runs the Trace_Engine on an image, THE Trace_Engine SHALL create Vector_Paths that approximate the image within the preset's tolerance.
3. WHEN the user changes a preset parameter, THE Viewport SHALL update the trace preview.
4. THE Trace_Engine SHALL simplify the resulting paths using the same fitting algorithm as the Quick_Pen Simplify Path operation.

### Requirement 20: QR Code and Barcode Generator

**User Story:** As a designer, I want to generate scannable codes as vectors, so that I can place them in print and UI work.

#### Acceptance Criteria

1. THE Code_Generator SHALL create QR codes and Code 128, EAN-13 and UPC-A barcodes as Vector_Paths.
2. WHEN the user edits the encoded text, THE Code_Generator SHALL regenerate the code.
3. THE Code_Generator SHALL create QR codes that a standard reader decodes to the encoded text.
4. IF the input is invalid for the chosen barcode type, THEN THE Code_Generator SHALL show an error and keep the previous code.
5. WHERE the user selects an error correction level, THE Code_Generator SHALL apply that level to the QR code.

### Requirement 21: Global Swatches and Open Swatch Books

**User Story:** As a designer, I want linked swatches, so that changing a colour updates everything that uses it.

#### Acceptance Criteria

1. WHEN the user edits a Swatch, THE Lamina_App SHALL update every Node bound to that Swatch.
2. THE Lamina_App SHALL include open Lab and CMYK spot Swatch_Books that use no trademarked names.
3. THE Lamina_App SHALL import and export Swatch_Books in an open format.
4. WHERE a Swatch is a spot colour, THE Lamina_App SHALL store its Lab value and a CMYK fallback.

### Requirement 22: Recolor Harmony

**User Story:** As a designer, I want to remap a palette across artwork, so that I can explore colour options quickly.

#### Acceptance Criteria

1. WHEN the user selects artwork and opens the Recolor_Tool, THE Recolor_Tool SHALL list the colours used.
2. WHEN the user moves a colour on the harmony wheel, THE Recolor_Tool SHALL remap the matching colours across the selection.
3. WHERE contrast lock is enabled, THE Recolor_Tool SHALL keep contrast ratios between colour pairs at or above their original values.
4. WHEN the user applies the recolor, THE Lamina_App SHALL record it as one Command.

### Requirement 23: Layers and Blend Modes

**User Story:** As a designer, I want layers with blend modes, so that I can composite images non-destructively.

#### Acceptance Criteria

1. THE Compositor SHALL support the blend modes Normal, Multiply, Screen, Overlay, Soft Light, Hard Light, Color Dodge, Color Burn, Linear Burn, Difference, Exclusion, Hue, Saturation, Color and Luminosity.
2. THE Compositor SHALL support layer opacity and fill opacity as separate values.
3. WHERE alpha lock is enabled on a Raster_Layer, THE Brush_Engine SHALL leave the layer's alpha unchanged.
4. THE Compositor SHALL render nested layer groups.
5. WHEN the user changes a blend mode, THE Viewport SHALL update the composite in real time.

### Requirement 24: Layer Masks and Clipping Masks

**User Story:** As a designer, I want masks, so that I can hide parts of a layer without erasing them.

#### Acceptance Criteria

1. THE Lamina_App SHALL attach a paintable grayscale Layer_Mask to a Raster_Layer or group.
2. THE Lamina_App SHALL use a Vector_Path as a clipping mask for other Nodes.
3. WHEN the user paints on a Layer_Mask, THE Compositor SHALL change layer visibility without altering layer pixels.
4. WHEN the user applies Refine Edge with feather, THE Lamina_App SHALL soften the mask edge by the chosen radius.
5. WHERE the user enables hair detection in Refine Edge, THE Lamina_App SHALL preserve fine edge detail.

### Requirement 25: Channels Panel

**User Story:** As a designer, I want to inspect channels and save selections, so that I can build precise masks.

#### Acceptance Criteria

1. THE Channels_Panel SHALL show the RGB channels and, WHERE the Document is in CMYK, the CMYK channels.
2. WHEN the user saves a selection, THE Channels_Panel SHALL store it as an alpha channel in the Document.
3. WHEN the user loads an alpha channel, THE Lamina_App SHALL make it the active selection.
4. WHEN the user toggles a channel, THE Viewport SHALL show or hide that channel.

### Requirement 26: Smart Containers and Perspective Mockups

**User Story:** As a designer, I want to place artwork into a mockup and swap it later, so that I can present designs on packaging and devices.

#### Acceptance Criteria

1. THE Smart_Container SHALL hold an embedded or linked bitmap or sub-document at its native resolution.
2. THE Smart_Container SHALL support a Smart_Filter stack and a Perspective_Warp.
3. WHEN the user replaces the content of a Smart_Container, THE Lamina_App SHALL keep the Perspective_Warp, Smart_Filters and lighting.
4. WHEN the user edits a sub-document of a Smart_Container, THE Lamina_App SHALL update the mockup.
5. IF a linked file of a Smart_Container is missing, THEN THE Lamina_App SHALL show a placeholder and flag the Node in Preflight.

### Requirement 27: Adjustment Layers

**User Story:** As a designer, I want non-destructive colour adjustments, so that I can grade images and change my mind later.

#### Acceptance Criteria

1. THE Adjustment_Layer SHALL support Curves (RGB and per channel), Levels, Hue/Saturation/Lightness, Selective Colour, Exposure, Black and White, Color Lookup using `.cube` 3D LUT files, and Gradient Maps.
2. WHEN the user changes an adjustment parameter, THE Compositor SHALL update the result on the GPU in real time.
3. WHERE an Adjustment_Layer has a Layer_Mask, THE Compositor SHALL apply the adjustment only where the mask is visible.
4. IF a `.cube` file is malformed, THEN THE Lamina_App SHALL reject it and show an error.

### Requirement 28: Layer Styles

**User Story:** As a designer, I want stackable layer effects, so that I can add depth to vector and raster layers.

#### Acceptance Criteria

1. THE Layer_Style SHALL support Drop Shadow, Inner Shadow, Outer Glow, Inner Glow, Colour Overlay, Gradient Overlay, Stroke and Bevel and Emboss.
2. THE Lamina_App SHALL apply Layer_Styles to both vector and raster Nodes.
3. THE Lamina_App SHALL keep Layer_Styles editable after saving and reopening a Document.
4. WHEN the user exports CSS for a Node, THE Export_Engine SHALL write the CSS equivalents of its shadow and overlay parameters.

### Requirement 29: Smart Filters

**User Story:** As a designer, I want filters that stay editable, so that I can retouch without losing detail.

#### Acceptance Criteria

1. THE Smart_Filter SHALL support Gaussian Blur, Motion Blur, Radial Blur, Unsharp Mask, Smart Sharpen, High Pass and Film Grain.
2. WHEN the user edits a Smart_Filter parameter, THE Viewport SHALL update the result in real time.
3. WHEN the user chooses Frequency Separation, THE Lamina_App SHALL create a low-frequency and a high-frequency layer pair that recombine to the original image.
4. THE Lamina_App SHALL keep the source pixels of the filtered Node unchanged.

### Requirement 30: Selections

**User Story:** As a designer, I want selection tools, so that I can isolate regions of an image.

#### Acceptance Criteria

1. THE Selection_Tools SHALL provide Marquee, Lasso, Polygonal Lasso, Magnetic Lasso, Magic Wand, Colour Range, Luminance Range and Quick Mask.
2. WHEN the user clicks with the Magic Wand, THE Selection_Tools SHALL select contiguous pixels within the set tolerance.
3. WHILE Quick Mask is active, THE Viewport SHALL show the unselected area with a colour overlay.
4. WHEN the user holds Shift or Alt, THE Selection_Tools SHALL add to or subtract from the current selection.

### Requirement 31: Brush Engine

**User Story:** As an illustrator, I want pressure-sensitive brushes, so that I can paint naturally.

#### Acceptance Criteria

1. THE Brush_Engine SHALL vary size, opacity and flow with pen pressure.
2. THE Brush_Engine SHALL support spacing, scatter and angle jitter.
3. THE Brush_Engine SHALL support custom tip stamps imported through an import hook.
4. THE Lamina_App SHALL provide Eraser, Dodge, Burn, Sponge and Smudge tools.
5. WHERE no pressure device is present, THE Brush_Engine SHALL use constant pressure.
6. WHEN the user paints, THE Lamina_App SHALL record each stroke as one Command.

### Requirement 32: Retouching Tools

**User Story:** As a retoucher, I want healing, cloning and warping tools, so that I can correct images.

#### Acceptance Criteria

1. THE Retouch_Tools SHALL provide Healing Brush, Spot Healing, Clone Stamp, Liquify, Puppet Warp, Mesh Transform and Perspective Crop.
2. WHEN the user paints with the Healing Brush, THE Retouch_Tools SHALL blend the source texture with the target tone and colour.
3. WHEN the user applies Perspective Crop, THE Retouch_Tools SHALL output a rectified image of the chosen quad.
4. WHEN the user requests object removal or canvas extension, THE Lamina_App SHALL call the Inpainting_Hook.
5. IF no Inpainting_Hook provider is configured, THEN THE Lamina_App SHALL disable the inpainting commands and show how to configure one.
6. THE Lamina_App SHALL work without any cloud service.

### Requirement 33: Pages, Spreads and Parent Pages

**User Story:** As an editorial designer, I want multi-page documents with master pages, so that I can build books and brochures.

#### Acceptance Criteria

1. THE Layout_Engine SHALL support facing-page Spreads and free-form Artboards in the same Document.
2. THE Layout_Engine SHALL apply Parent_Page content to every Page that uses it.
3. THE Layout_Engine SHALL support automatic page numbers and section markers.
4. WHEN the user edits a Parent_Page, THE Layout_Engine SHALL update every Page that uses it.
5. WHERE a Page overrides a Parent_Page item, THE Layout_Engine SHALL keep the override when the Parent_Page changes.

### Requirement 34: Layout Grids

**User Story:** As an editorial designer, I want margins, columns and baseline grids, so that I can keep type and layout consistent.

#### Acceptance Criteria

1. THE Layout_Engine SHALL support margins, columns, gutters and modular row grids.
2. THE Layout_Engine SHALL support a document baseline grid with a start offset and line spacing.
3. WHERE snap to baseline is enabled, THE Snapper SHALL snap text baselines to the baseline grid.
4. WHILE the user moves a Node, THE Lamina_App SHALL show distance distribution indicators.

### Requirement 35: Text Modes

**User Story:** As a designer, I want flexible text containers, so that I can set type in any shape.

#### Acceptance Criteria

1. THE Typography_Engine SHALL support point text, area text and type on a path.
2. THE Typography_Engine SHALL support vertical alignment, justification and auto-sizing frames.
3. WHEN the user chooses Convert to Outlines, THE Typography_Engine SHALL replace the text with Vector_Paths that render identically.
4. IF the text overflows its Text_Frame, THEN THE Lamina_App SHALL show an overset indicator.

### Requirement 36: OpenType and Complex Scripts

**User Story:** As a typographer, I want full OpenType control and correct shaping for all scripts, so that I can set text accurately.

#### Acceptance Criteria

1. THE Typography_Engine SHALL support variable font axes for weight, width, slant and optical size.
2. THE Typography_Engine SHALL support ligatures, stylistic sets, small caps, oldstyle and tabular figures.
3. THE Typography_Engine SHALL support kerning, tracking, baseline shift, optical margin alignment and drop caps.
4. THE Typography_Engine SHALL shape right-to-left and complex Indic scripts using a HarfBuzz-class shaper.
5. THE Lamina_App SHALL provide a Glyph Picker for the selected font.
6. THE Typography_Engine SHALL support hyphenation and justification controls.
7. IF a font is missing, THEN THE Lamina_App SHALL substitute a fallback font and flag the Text_Frame in Preflight.

### Requirement 37: Styles, Threading and Text Wrap

**User Story:** As an editorial designer, I want styles and linked text frames, so that long documents stay consistent.

#### Acceptance Criteria

1. THE Style_System SHALL provide cascading Paragraph, Character and Object Styles.
2. THE Style_System SHALL apply nested GREP styles that match text by pattern.
3. WHEN the user edits a style, THE Style_System SHALL update all text that uses it.
4. THE Layout_Engine SHALL thread text across Text_Frames, columns and Pages.
5. THE Layout_Engine SHALL wrap text around a bounding box or a vector contour.
6. THE Layout_Engine SHALL generate a Table of Contents from marked paragraph styles.
7. THE Layout_Engine SHALL support footnotes and endnotes.

### Requirement 38: Tables and Data Merge

**User Story:** As a designer, I want styled tables and data-driven templates, so that I can produce catalogs and certificates in bulk.

#### Acceptance Criteria

1. THE Table_Engine SHALL support repeating header rows, cell padding, borders and cell styles.
2. WHEN the user imports a CSV or JSON file, THE Data_Merge SHALL map its fields to placeholders in the template.
3. WHEN the user runs Data_Merge, THE Data_Merge SHALL produce one output page or record per data row.
4. WHEN a linked external file changes on disk, THE Lamina_App SHALL update the linked asset.
5. IF a data field is missing in a row, THEN THE Data_Merge SHALL leave that placeholder empty and report the row.

### Requirement 39: Brand Guidelines and Dielines

**User Story:** As a brand designer, I want automatic spec sheets and production layers, so that I can deliver guidelines and packaging files.

#### Acceptance Criteria

1. WHEN the user runs the brand guidelines generator, THE Lamina_App SHALL create pages from the active Swatches, Tokens, text styles and logo Symbols.
2. THE Lamina_App SHALL tag a layer as Cut, Crease, Perforation, Fold, Foil, Emboss or Spot_UV.
3. THE Dieline tags SHALL keep production layers out of normal artwork export.
4. THE Export_Engine SHALL write each Dieline tag as a separate spot colour layer in print PDF.

### Requirement 40: Overprint, Separations and Preflight

**User Story:** As a prepress operator, I want overprint, ink and preflight checks, so that files print correctly.

#### Acceptance Criteria

1. THE Prepress_Engine SHALL provide an Overprint Preview and per-ink Separations.
2. WHEN the TAC at a point exceeds the configured limit, THE Prepress_Engine SHALL highlight that area. The default limit SHALL be 300%.
3. THE Prepress_Engine SHALL flag registration colour and rich black used in body text.
4. THE Preflight SHALL report overset text, missing fonts, broken links, images with effective resolution below 300 PPI, and spot colour conflicts.
5. WHEN the user chooses Package, THE Packager SHALL bundle the Lamina_File, linked files and used fonts into one folder or archive.
6. WHERE a font licence forbids embedding, THE Packager SHALL omit the font and list it in the report.

### Requirement 41: Flex and Grid Auto-Layout

**User Story:** As a UI designer, I want frames that lay out their children automatically, so that designs respond to content.

#### Acceptance Criteria

1. THE Auto_Layout_Engine SHALL support horizontal, vertical and grid directions.
2. THE Auto_Layout_Engine SHALL support gap, row gap, column gap, asymmetric padding, alignment and space-between.
3. THE Auto_Layout_Engine SHALL support wrap.
4. THE Auto_Layout_Engine SHALL support hug, fill and fixed sizing with minimum and maximum width and height.
5. THE Auto_Layout_Engine SHALL support z-index stacking.
6. WHERE a child is set to absolute position, THE Auto_Layout_Engine SHALL exclude it from the flow and position it relative to the frame.
7. WHEN a child changes size or is added or removed, THE Auto_Layout_Engine SHALL recompute the layout in the same frame.
8. IF the constraints cannot be satisfied, THEN THE Auto_Layout_Engine SHALL apply minimum sizes and mark the frame as overflowing.

### Requirement 42: Pin Constraints and Breakpoints

**User Story:** As a UI designer, I want pin constraints and breakpoints, so that I can design responsive screens.

#### Acceptance Criteria

1. THE Constraint_Solver SHALL support Left, Right, Left and Right, Top, Bottom, Top and Bottom, Centre and Scale pinning.
2. WHEN a parent Frame is resized, THE Constraint_Solver SHALL reposition and resize its children according to their pins.
3. THE Lamina_App SHALL provide default Breakpoints of 360, 390, 768, 1280 and 1440 pixels.
4. WHEN the user resizes a Frame live, THE Viewport SHALL show the responsive layout in real time.

### Requirement 43: Components, Variants and Properties

**User Story:** As a UI designer, I want reusable components with variants and properties, so that I can build a design system.

#### Acceptance Criteria

1. WHEN the user edits a main Component, THE Lamina_App SHALL update every Instance.
2. THE Lamina_App SHALL support nested Instances.
3. WHEN the user chooses Reset Override, THE Lamina_App SHALL restore that property of the Instance to the main Component.
4. THE Variant_Matrix SHALL support multiple axes such as State, Size and Tone.
5. THE Component SHALL expose Boolean, Text and Instance Swap properties.
6. THE Component SHALL support content Slots that accept arbitrary Auto_Layout_Frame children without detaching the Instance.
7. WHEN a main Component changes, THE Lamina_App SHALL show a visual diff of the change.

### Requirement 44: Design Tokens and Modes

**User Story:** As a design-system owner, I want typed tokens with modes, so that I can switch themes on any frame.

#### Acceptance Criteria

1. THE Token SHALL follow the W3C DTCG 2025.10 fields `$type`, `$value`, `$description` and group `$extends`.
2. THE Token SHALL support the types color, dimension, fontFamily, fontWeight, cubicBezier, typography, shadow, border, gradient, strokeStyle and transition.
3. THE Token_Collection SHALL support multiple Modes.
4. WHEN the user sets a Mode on a Frame or Section, THE Lamina_App SHALL update all Nodes bound to Tokens inside it.
5. WHEN the user binds a Node property to a Token, THE Lamina_App SHALL keep the binding after the Token value changes.
6. IF a Token alias refers to a missing Token or forms a cycle, THEN THE Lamina_App SHALL report an error and keep the previous value.

### Requirement 45: Token Import and Export

**User Story:** As a developer, I want tokens in my platform's format, so that design and code stay in sync.

#### Acceptance Criteria

1. WHEN the user imports a DTCG `.tokens.json` file, THE Token_Exporter SHALL create the matching Tokens.
2. THE Token_Exporter SHALL export Tokens as DTCG 2025.10 JSON.
3. THE Token_Exporter SHALL export CSS custom properties, a Tailwind config, SwiftUI files and Jetpack Compose or Android XML files.
4. FOR ALL valid Token_Collections, importing the exported DTCG JSON SHALL produce an equivalent Token_Collection.
5. IF an imported file is not valid DTCG JSON, THEN THE Token_Exporter SHALL reject it with the location of the first error.

### Requirement 46: Interaction Graph

**User Story:** As a UX designer, I want to connect frames with interactions, so that I can prototype flows.

#### Acceptance Criteria

1. WHEN the user drags from a Node to a Frame, THE Prototype_Engine SHALL create an Interaction.
2. THE Prototype_Engine SHALL support the triggers On Click, On Hover, On Press, On Drag, On Key, On Gamepad, After Delay, On Scroll Threshold, Mouse Enter and Mouse Leave.
3. THE Prototype_Engine SHALL support the actions Navigate To, Open Overlay, Close Overlay, Swap Overlay, Change Variant, Scroll To Anchor, Back and Open External URL.
4. THE Prototype_Engine SHALL support boolean, number and string variables with conditional logic.
5. WHEN a Node with Interactions is deleted, THE Prototype_Engine SHALL remove those Interactions.

### Requirement 47: Motion and Smart Animate

**User Story:** As a UX designer, I want animated transitions, so that prototypes feel real.

#### Acceptance Criteria

1. THE Prototype_Engine SHALL support Instant, Dissolve, Slide and Push transitions.
2. THE Smart_Animate SHALL interpolate matching layer names across position, size, opacity, rotation, corner radius and fill.
3. THE Prototype_Engine SHALL support cubic-Bézier and spring easing.
4. WHERE a layer exists in only one frame, THE Smart_Animate SHALL fade it in or out.

### Requirement 48: Play Mode

**User Story:** As a UX designer, I want to run the prototype in a preview window, so that I can test the flow.

#### Acceptance Criteria

1. WHEN the user starts Play_Mode, THE Lamina_App SHALL open a separate preview window at the selected flow start.
2. THE Play_Mode SHALL support scroll containers, sticky headers and footers, and fixed positioned layers.
3. THE Play_Mode SHALL show optional device bezels and support fit and fill scaling.
4. WHILE Play_Mode runs, THE Play_Mode SHALL execute Interactions and update variables.
5. WHEN the user closes Play_Mode, THE Lamina_App SHALL leave the Document unchanged.

### Requirement 49: Connectors, Sections and Wireframe Mode

**User Story:** As a UX designer, I want flow diagrams and low-fidelity views, so that I can plan structure before visuals.

#### Acceptance Criteria

1. THE Connector SHALL attach to Frame edges and re-route when connected Frames move.
2. THE Connector SHALL support elbow and curved styles.
3. THE Lamina_App SHALL provide collapsible labelled Sections.
4. WHEN the user turns on Wireframe Mode, THE Renderer SHALL hide photographic content and show placeholders.

### Requirement 50: Review Comments

**User Story:** As a reviewer, I want to leave comments on the design, so that feedback stays with the file.

#### Acceptance Criteria

1. WHEN the user places a Comment_Pin, THE Lamina_App SHALL anchor it to the Node or canvas position and store it in the Lamina_File.
2. THE Comment_Pin SHALL support threaded replies, Open and Resolved status, and mention tags.
3. WHEN the user exports comments, THE Export_Engine SHALL write them as JSON.
4. IF the anchored Node is deleted, THEN THE Lamina_App SHALL keep the Comment_Pin at its last position and mark it as orphaned.

### Requirement 51: Contrast and Target Size Audits

**User Story:** As an accessibility specialist, I want live checks against WCAG 2.2, so that I can fix problems early.

#### Acceptance Criteria

1. WHEN the user selects text and its background, THE Accessibility_Auditor SHALL compute the WCAG contrast ratio and show AA and AAA results.
2. THE Accessibility_Auditor SHALL check non-text UI components against the 3:1 contrast threshold.
3. WHEN a contrast check fails, THE Accessibility_Auditor SHALL suggest a lightness change that keeps hue and meets the threshold.
4. THE Accessibility_Auditor SHALL flag interactive controls smaller than 24 by 24 CSS pixels unless the spacing exception applies.
5. WHERE the AAA option is on, THE Accessibility_Auditor SHALL flag controls smaller than 44 by 44 CSS pixels.
6. WHERE the mobile option is on, THE Accessibility_Auditor SHALL flag controls smaller than 48 by 48 dp.

### Requirement 52: Colour Vision, Semantics and Text Scale

**User Story:** As an inclusive designer, I want to simulate vision differences and check structure, so that my designs work for everyone.

#### Acceptance Criteria

1. THE CVD_Filter SHALL simulate Protanopia, Deuteranopia, Tritanopia and Achromatopsia on the GPU.
2. WHEN the user turns on a CVD_Filter, THE Viewport SHALL apply it without changing the Document.
3. THE Lamina_App SHALL store alt text, decorative marking and ARIA role on each Node.
4. THE Viewport SHALL show Focus Order and Reading Order overlays.
5. WHEN the user turns on the 200% Text-Scale preview, THE Accessibility_Auditor SHALL flag clipped text and broken layout wrapping.

### Requirement 53: Colour Management

**User Story:** As a print and screen designer, I want accurate colour, so that the output matches my intent.

#### Acceptance Criteria

1. THE Colour_Manager SHALL support sRGB, Display P3 and CMYK colour spaces.
2. WHEN the user selects an ICC profile for soft-proofing, THE Colour_Manager SHALL show the Viewport as that profile would reproduce it.
3. WHEN a colour is outside the target gamut, THE Colour_Manager SHALL show an out-of-gamut warning.
4. THE Colour_Manager SHALL convert between spaces with the chosen rendering intent.

### Requirement 54: Developer Inspect Mode

**User Story:** As a developer, I want to read specs and copy code from a design, so that I can build it accurately.

#### Acceptance Criteria

1. THE Inspect_Panel SHALL be read-only.
2. WHEN the user hovers with Alt, THE Inspect_Panel SHALL show distance redlines.
3. WHERE a property is bound to a Token, THE Inspect_Panel SHALL show the Token name instead of the raw value.
4. THE Inspect_Panel SHALL generate CSS Flexbox and Grid, Tailwind CSS and SVG snippets.
5. THE Inspect_Panel SHALL generate cubic-bezier, CSS keyframe and spring snippets from Interactions.
6. THE Lamina_App SHALL support annotations and spec pins on Frames.

### Requirement 55: PDF Export

**User Story:** As a print designer and accessibility owner, I want press-ready and accessible PDFs, so that I can deliver final files.

#### Acceptance Criteria

1. THE Export_Engine SHALL export PDF/X-1a, PDF/X-4 and standard multi-page PDF.
2. WHERE the user selects print marks, THE Export_Engine SHALL add trim, bleed, registration and crop marks.
3. THE Export_Engine SHALL export tagged PDF that targets PDF/UA-1 and PDF/UA-2 using reading order and alt text.
4. IF a PDF/X rule is violated by the Document, THEN THE Export_Engine SHALL list each violation and not write the file.
5. THE Export_Engine SHALL embed fonts where the font licence allows.

### Requirement 56: Digital Asset Export and Token Packages

**User Story:** As a designer, I want to export slices and packages for digital delivery, so that engineers receive production-ready assets.

#### Acceptance Criteria

1. THE Export_Engine SHALL export Asset_Slices at 1x, 2x, 3x or custom DPI or width in PNG, JPG, WebP and AVIF.
2. THE Export_Engine SHALL export minified, pixel-aligned SVG with optional ID preservation and optional outlined text.
3. WHERE the user selects animation export, THE Export_Engine SHALL write basic state and keyframe animation as CSS or JSON.
4. WHEN the user chooses File > Package, THE Export_Engine SHALL write an archive of the Lamina_File, assets, fonts and Token files.
5. IF the destination is unwritable, THEN THE Export_Engine SHALL show an error and leave existing files unchanged.

### Requirement 57: Open Ecosystem

**User Story:** As a user, I want open formats and no proprietary lock-in, so that my work stays portable.

#### Acceptance Criteria

1. THE Lamina_App SHALL NOT bundle trademarked swatch books or proprietary file formats.
2. THE Lamina_App SHALL read and write SVG, PDF/X, PDF/UA and W3C DTCG JSON.
3. THE Lamina_App SHALL use its own product and tool names.

### Requirement 58: Rendering Performance

**User Story:** As a designer, I want a fast canvas even with the added features, so that editing stays smooth.

#### Acceptance Criteria

1. WHILE the user pans or zooms a Document of up to 10,000 Nodes, THE Renderer SHALL present frames at 60 frames per second or higher on the reference test hardware.
2. WHERE the display refresh rate is 120 Hz, THE Renderer SHALL target 120 frames per second.
3. WHEN the user changes an adjustment, style or filter parameter, THE Compositor SHALL update the preview within 50 ms.
4. WHILE a long operation such as Trace, Package or Data_Merge runs, THE Lamina_App SHALL keep the UI responsive and show progress.
5. WHEN the user cancels a long operation, THE Lamina_App SHALL stop it and leave the Document unchanged.
