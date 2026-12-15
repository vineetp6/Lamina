# Requirements Document

## Introduction

Lamina is a local-first, GPU-accelerated 2D creative suite that unifies raster, vector and editorial layout in one scene graph and one file format (`.lamina`). This spec covers Phase 1 only: the GPU viewport (pan, zoom, rulers, pixel grid), the Unified Scene Graph, `.lamina` serialization with undo/redo history, the Quick Pen Tool, basic vector primitives, and SVG export. Boolean operations, appearance stacks, swatches, raster layers, masks, adjustments, multi-page layout and PDF export are out of scope and covered by later specs.

The assumed stack is a Rust core (scene graph, geometry, file format, rendering with wgpu and Vello) hosted by Tauri, with a TypeScript UI. The design phase confirms the stack, directory layout, scene graph data structures and the Quick Pen Bézier solver.

## Glossary

- **Lamina_App**: The desktop application comprising the Rust core and the TypeScript UI.
- **Viewport**: The GPU-rendered canvas area in which the Document is displayed and edited.
- **Renderer**: The Rust component that draws the Scene_Graph to the Viewport using wgpu and Vello.
- **Document**: An open Lamina project consisting of one Scene_Graph, assets and a Command_History.
- **Scene_Graph**: The hierarchical tree of Nodes belonging to a Document.
- **Node**: An element of the Scene_Graph. Phase 1 node types are Artboard, Group and Vector_Path.
- **Node_ID**: A stable, unique identifier of a Node within a Document.
- **Artboard**: A Node that defines a rectangular drawing area with a width, height and origin.
- **Group**: A Node that contains an ordered list of child Nodes and applies a shared transform.
- **Vector_Path**: A Node holding one or more subpaths made of Anchors and Segments, with a fill and a stroke.
- **Anchor**: A point on a Vector_Path with a position, a mode (Smooth or Corner) and optional tangent handles.
- **Segment**: A cubic Bézier curve or straight line between two consecutive Anchors.
- **Quick_Pen**: The curvature-first pen tool that creates and edits Vector_Paths without manual handle dragging.
- **Spline_Solver**: The Rust component that computes cubic Bézier control points for Anchors.
- **Direct_Selection_Tool**: The tool that selects and edits individual Anchors and tangent handles.
- **Primitive_Tools**: The tools that create rectangles, rounded rectangles, ellipses, polygons, stars and lines.
- **Lamina_File**: A `.lamina` archive containing the serialized Scene_Graph, binary assets and Command_History.
- **Command**: An undoable, serializable edit operation applied to a Document.
- **Command_History**: The ordered list of executed Commands with an undo/redo position.
- **SVG_Exporter**: The component that writes a Document or Artboard as an SVG file.
- **Pixel_Grid**: The overlay of one-pixel cells shown at high zoom levels.
- **Rulers**: The horizontal and vertical measurement strips along the Viewport edges.

## Requirements

### Requirement 1: GPU Viewport Navigation

**User Story:** As a designer, I want to pan and zoom a smooth GPU-rendered canvas, so that I can inspect artwork at any scale without lag.

#### Acceptance Criteria

1. THE Renderer SHALL draw the Scene_Graph to the Viewport using the GPU through wgpu.
2. WHEN the user scrolls the pointer wheel with the zoom modifier held, THE Viewport SHALL zoom centred on the pointer position.
3. WHEN the user drags with the pan gesture, THE Viewport SHALL translate the visible region by the pointer displacement.
4. THE Viewport SHALL support zoom levels from 1% to 25600%.
5. WHEN the zoom level changes, THE Renderer SHALL re-tessellate or re-rasterize vector content at the new scale so that curve edges remain smooth.
6. WHILE the user pans or zooms a Document of up to 10,000 Vector_Path Nodes, THE Renderer SHALL present frames at a rate of at least 60 frames per second on the reference test hardware.
7. IF the GPU device is lost or unavailable, THEN THE Renderer SHALL recreate the device or fall back to a software backend and display a notification to the user.

### Requirement 2: Rulers, Guides and Pixel Grid

**User Story:** As a designer, I want rulers and a pixel grid, so that I can position artwork precisely.

#### Acceptance Criteria

1. THE Viewport SHALL display Rulers along its top and left edges with tick marks that adapt to the current zoom level.
2. WHEN the user drags from a ruler into the Viewport, THE Lamina_App SHALL create a guide at the drop position.
3. WHERE the Pixel_Grid is enabled, WHILE the zoom level is 800% or greater, THE Renderer SHALL draw the Pixel_Grid aligned to whole document pixels.
4. WHEN the user toggles the Pixel_Grid, THE Lamina_App SHALL show or hide the Pixel_Grid immediately.
5. WHERE snapping is enabled, THE Lamina_App SHALL snap moved points to the Pixel_Grid, guides and Anchors within a snap distance of 6 screen pixels.

### Requirement 3: Unified Scene Graph

**User Story:** As a designer, I want all artwork stored in one hierarchical tree, so that every object can be organised and edited in a single document.

#### Acceptance Criteria

1. THE Scene_Graph SHALL contain exactly one root Node from which all other Nodes descend.
2. THE Scene_Graph SHALL assign each Node a Node_ID that is unique within the Document and unchanged for the life of the Node.
3. THE Scene_Graph SHALL support Artboard, Group and Vector_Path Node types.
4. WHEN a Node is added to a Group or Artboard, THE Scene_Graph SHALL insert the Node at the requested z-order index among its siblings.
5. WHEN a Node is reparented, THE Scene_Graph SHALL preserve the Node's world-space position by adjusting its local transform.
6. IF an operation would make a Node a descendant of itself, THEN THE Scene_Graph SHALL reject the operation and leave the tree unchanged.
7. WHEN a Group is transformed, THE Scene_Graph SHALL apply the transform to all descendant Nodes in world space without modifying the descendants' local geometry.
8. THE Scene_Graph SHALL provide hit-testing that returns the topmost Node under a given point within a given tolerance.
9. THE Scene_Graph SHALL provide a layers panel model listing Nodes in hierarchical z-order with name, visibility and lock state.
10. WHILE a Node is locked, THE Lamina_App SHALL prevent selection and editing of the Node from the Viewport.
11. WHILE a Node is hidden, THE Renderer SHALL omit the Node and its descendants from drawing and from SVG export.

### Requirement 4: Command History and Undo/Redo

**User Story:** As a designer, I want unlimited undo and redo, so that I can experiment without fear of losing work.

#### Acceptance Criteria

1. THE Lamina_App SHALL apply every change to the Scene_Graph through a Command.
2. WHEN the user invokes undo, THE Lamina_App SHALL revert the most recent applied Command and restore the previous Scene_Graph state.
3. WHEN the user invokes redo after an undo, THE Lamina_App SHALL reapply the most recently undone Command.
4. WHEN a new Command is executed while the Command_History position is not at the end, THE Command_History SHALL discard the undone Commands that follow the position.
5. WHEN a continuous gesture such as a drag finishes, THE Command_History SHALL record the gesture as a single Command.
6. THE Command_History SHALL serialize into the Lamina_File and restore on load.
7. IF a Command fails during execution, THEN THE Lamina_App SHALL leave the Scene_Graph unchanged and report the error to the user.

### Requirement 5: Quick Pen Point Placement and Auto-Smoothing

**User Story:** As a designer, I want to click to place points and get smooth curves automatically, so that I can draw organic shapes without dragging handles.

#### Acceptance Criteria

1. WHEN the user single-clicks in the Viewport with Quick_Pen active, THE Quick_Pen SHALL place a Smooth Anchor at the clicked position.
2. WHEN a Smooth Anchor is placed or moved, THE Spline_Solver SHALL compute its tangent handles so that adjoining cubic Bézier Segments are tangent-continuous (G1) at the Anchor, meaning the incoming and outgoing handles are collinear.
3. WHEN an Anchor is added to or removed from a path, THE Spline_Solver SHALL recompute handles only for the affected Anchor and its immediate neighbours.
4. THE Spline_Solver SHALL produce control points that are finite numbers for every sequence of distinct Anchor positions.
5. IF two consecutive Anchors share the same position, THEN THE Spline_Solver SHALL treat the Segment between them as degenerate and produce a zero-length Segment without numeric error.
6. WHEN the user clicks on the first Anchor of an open path with at least three Anchors, THE Quick_Pen SHALL close the path.
7. WHEN the user presses Enter or Escape, or selects another tool, THE Quick_Pen SHALL finish the current open path and commit it as one Command.
8. WHEN the path is committed, THE Quick_Pen SHALL create a Vector_Path Node in the active Artboard or Group.

### Requirement 6: Quick Pen Live Preview

**User Story:** As a designer, I want to see the next curve before I click, so that I can place points accurately.

#### Acceptance Criteria

1. WHILE Quick_Pen is active and a path has at least one Anchor, THE Renderer SHALL draw a preview Segment from the last Anchor to the cursor position.
2. WHILE the cursor moves, THE Spline_Solver SHALL recompute the preview Segment and the adjusted handles of the last Anchor on each pointer event.
3. WHILE the preview is shown, THE Lamina_App SHALL complete preview computation and redraw within 16 milliseconds per pointer event for paths of up to 500 Anchors.
4. WHEN the user commits a point, THE Quick_Pen SHALL produce a final Segment identical to the preview Segment shown at the cursor position at that moment.
5. WHEN the user presses Escape during preview with no committed Anchors, THE Quick_Pen SHALL discard the preview without creating a Node.

### Requirement 7: Corner and Smooth Anchor Toggling

**User Story:** As a designer, I want to switch points between sharp corners and smooth curves, so that I can mix curved and angular segments.

#### Acceptance Criteria

1. WHEN the user double-clicks an Anchor with Quick_Pen active, THE Quick_Pen SHALL toggle the Anchor between Smooth and Corner modes.
2. WHEN the user clicks while holding the Alt (Option) modifier with Quick_Pen active, THE Quick_Pen SHALL place the new Anchor in Corner mode.
3. WHEN the user clicks an existing Anchor while holding the Alt (Option) modifier, THE Quick_Pen SHALL toggle that Anchor between Smooth and Corner modes.
4. WHILE an Anchor is in Corner mode, THE Spline_Solver SHALL set that Anchor's adjoining handles to zero length so the Segments meet at a cusp.
5. WHEN an Anchor changes mode, THE Lamina_App SHALL record the change as a single Command.
6. WHEN an Anchor returns from Corner to Smooth mode, THE Spline_Solver SHALL recompute its handles using the auto-smooth rule.

### Requirement 8: Direct Segment Sculpting

**User Story:** As a designer, I want to drag a curve segment to bend it, so that I can shape paths organically.

#### Acceptance Criteria

1. WHEN the user presses on a Segment of the selected Vector_Path with Quick_Pen active, THE Quick_Pen SHALL begin a sculpt gesture on that Segment.
2. WHILE a sculpt gesture is active, THE Quick_Pen SHALL adjust the Segment so that its curve passes through the cursor position at the grabbed curve parameter.
3. WHILE a sculpt gesture is active, THE Spline_Solver SHALL recompute the adjacent tangent handles of the neighbouring Anchors that are in Smooth mode.
4. WHILE a sculpt gesture is active, THE Spline_Solver SHALL leave the positions of all Anchors unchanged.
5. WHEN the sculpt gesture ends, THE Lamina_App SHALL record the result as a single Command.
6. IF a Segment is a straight line between two Corner Anchors, THEN THE Quick_Pen SHALL convert the Segment to a cubic Bézier before sculpting.

### Requirement 9: Node Editing and Classic Pen Handoff

**User Story:** As a designer, I want to break handles, align and simplify nodes, so that I can finish paths with precision.

#### Acceptance Criteria

1. WHEN the user activates the Direct_Selection_Tool on a Vector_Path, THE Lamina_App SHALL display all Anchors and tangent handles of the path.
2. WHEN the user drags a tangent handle with the Direct_Selection_Tool, THE Lamina_App SHALL move only that handle and mark the Anchor as having independent handles.
3. WHEN the user holds a modifier while dragging a handle, THE Lamina_App SHALL move both handles of the Anchor symmetrically.
4. WHEN the user selects multiple Anchors and invokes align, THE Lamina_App SHALL align the Anchors along the chosen axis.
5. WHEN the user invokes simplify on a Vector_Path, THE Lamina_App SHALL remove redundant Anchors so that the simplified curve deviates from the original by no more than the configured tolerance.
6. WHEN the user presses Delete with Anchors selected, THE Lamina_App SHALL remove the Anchors and reconnect neighbouring Anchors.
7. IF deleting Anchors would leave a Vector_Path with fewer than two Anchors, THEN THE Lamina_App SHALL delete the Vector_Path Node.

### Requirement 10: Basic Vector Primitives

**User Story:** As a designer, I want standard shape tools, so that I can build geometric artwork quickly.

#### Acceptance Criteria

1. THE Primitive_Tools SHALL create rectangle, rounded rectangle, ellipse, polygon, star and line Vector_Path Nodes.
2. WHEN the user drags with a Primitive_Tool, THE Lamina_App SHALL show a live preview of the shape and create the Node on release as a single Command.
3. WHEN the user holds the Shift modifier while dragging, THE Primitive_Tools SHALL constrain the shape to equal width and height or to 45-degree line angles.
4. WHERE the corner radius is set on a rectangle, THE Primitive_Tools SHALL apply the radius to every corner, clamped to half of the shorter side.
5. THE Primitive_Tools SHALL generate ellipses as cubic Bézier approximations with a maximum radial error of 0.1 percent of the radius.
6. WHEN the user edits a Vector_Path from a primitive with the Direct_Selection_Tool, THE Lamina_App SHALL convert the primitive to an editable Anchor path.

### Requirement 11: Selection and Transformation

**User Story:** As a designer, I want to select, move, scale and rotate objects, so that I can arrange artwork.

#### Acceptance Criteria

1. WHEN the user clicks a Node in the Viewport, THE Lamina_App SHALL select the topmost unlocked Node under the pointer.
2. WHEN the user drags a marquee in empty space, THE Lamina_App SHALL select all unlocked Nodes intersecting the marquee.
3. WHEN the user drags a selection handle, THE Lamina_App SHALL scale or rotate the selection about the appropriate origin.
4. WHEN the user finishes moving, scaling or rotating a selection, THE Lamina_App SHALL record the transform as a single Command.
5. WHEN the user groups the selection, THE Scene_Graph SHALL create a Group containing the selected Nodes at the z-order position of the topmost selected Node.
6. WHEN the user ungroups a Group, THE Scene_Graph SHALL move its children to the parent of the Group with world-space positions preserved.

### Requirement 12: Basic Fill and Stroke

**User Story:** As a designer, I want to set a fill and stroke on vector shapes, so that my drawings have visible appearance.

#### Acceptance Criteria

1. THE Vector_Path SHALL hold one fill (solid colour or none) and one stroke (solid colour or none) in Phase 1.
2. THE Vector_Path stroke SHALL support a width, cap style (butt, round, square), join style (miter, round, bevel) and miter limit.
3. WHEN the user changes a fill or stroke property, THE Renderer SHALL redraw the affected Node in the next frame.
4. THE Vector_Path fill SHALL support non-zero and even-odd fill rules.
5. THE Lamina_App SHALL store colours in sRGB with an alpha channel in Phase 1.

### Requirement 13: Lamina File Format

**User Story:** As a designer, I want to save my work to a single self-contained file, so that I own my data and can reopen it anywhere.

#### Acceptance Criteria

1. WHEN the user saves a Document, THE Lamina_App SHALL write a Lamina_File containing the Scene_Graph, binary assets, Command_History and a format version number.
2. THE Lamina_File SHALL be self-contained and SHALL NOT require network access to open.
3. THE Lamina_App SHALL serialize an unchanged Document to byte-identical Lamina_File contents on repeated saves.
4. WHEN the user opens a Lamina_File, THE Lamina_App SHALL restore a Scene_Graph equal to the one that was saved, including Node_IDs and z-order.
5. WHEN the user saves, THE Lamina_App SHALL write the file atomically so that a failure during the write leaves the previous file intact.
6. IF a Lamina_File is corrupt or has an unsupported newer format version, THEN THE Lamina_App SHALL refuse to open it and display an error that identifies the reason.
7. WHEN the user opens a Lamina_File with an older supported format version, THE Lamina_App SHALL migrate it to the current in-memory schema.
8. WHILE a Document has unsaved changes, THE Lamina_App SHALL write an autosave recovery file at an interval of 60 seconds or less.
9. IF the application terminates unexpectedly, THEN THE Lamina_App SHALL offer to restore the latest autosave recovery file on next launch.

### Requirement 14: SVG Export

**User Story:** As a designer, I want to export artwork as clean SVG, so that I can use it in digital and UI workflows.

#### Acceptance Criteria

1. WHEN the user exports an Artboard to SVG, THE SVG_Exporter SHALL write an SVG whose viewBox equals the Artboard bounds.
2. THE SVG_Exporter SHALL write each visible Vector_Path as an SVG path element with its fill, stroke and fill rule.
3. THE SVG_Exporter SHALL write each visible Group as an SVG group element with its transform.
4. WHERE minification is enabled, THE SVG_Exporter SHALL omit whitespace, default attribute values and unused definitions.
5. WHERE Pixel_Grid snapping is enabled, THE SVG_Exporter SHALL round coordinates to the nearest 0.5 pixel for Nodes aligned to the Pixel_Grid.
6. THE SVG_Exporter SHALL write coordinates with a configurable decimal precision of 0 to 6 places.
7. WHEN the exported SVG is rendered by a conforming SVG renderer, THE SVG_Exporter output SHALL match the Viewport rendering of the Artboard within a per-pixel difference tolerance of 2 percent.
8. IF the export destination is not writable, THEN THE SVG_Exporter SHALL abort the export and display an error without producing a partial file.

### Requirement 15: Application Shell and Local-First Operation

**User Story:** As a designer, I want a fast desktop app that works offline, so that I can work anywhere without an account.

#### Acceptance Criteria

1. THE Lamina_App SHALL run on Windows, macOS and Linux as a Tauri desktop application.
2. THE Lamina_App SHALL operate without network access or user accounts.
3. THE Lamina_App SHALL expose the Rust core to the TypeScript UI through a typed command interface.
4. WHEN the user opens a Document of up to 10,000 Nodes, THE Lamina_App SHALL display the first rendered frame within 2 seconds on the reference test hardware.
5. WHEN the user invokes New Document, THE Lamina_App SHALL create a Document containing one default Artboard.
