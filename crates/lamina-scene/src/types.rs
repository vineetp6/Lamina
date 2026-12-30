//! Typed payloads for the extended node kinds and per-node metadata.
//!
//! Most payloads are deliberately small placeholders; later tasks flesh them out. They are
//! all serde-serialisable so files written with them round-trip.

use serde::{Deserialize, Serialize};

use crate::{NodeId, Rgba};

macro_rules! entity_id {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(pub u64);
    };
}
pub(crate) use entity_id;

entity_id!(
    /// Identifies a spread (facing pages) in a layout document.
    SpreadId
);
entity_id!(
    /// Identifies a text story (the text flowing through threaded frames).
    StoryId
);
entity_id!(
    /// Identifies a symbol definition.
    SymbolId
);
entity_id!(
    /// Identifies a design-token collection.
    TokenCollectionId
);
entity_id!(
    /// Identifies a single token within a collection.
    TokenId
);
entity_id!(
    /// Identifies a mode (e.g. light/dark) of a token collection.
    ModeId
);

/// Content-addressed blob reference (hex digest of the content).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BlobRef(pub String);

/// Layer blend mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// Appended last so the indices of existing variants in stored files do not change.
    LinearBurn,
}

/// What a node's mask refers to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MaskKind {
    /// Raster mask stored as a blob.
    Raster(BlobRef),
    /// Vector clip: another node whose shape clips this one.
    Vector(NodeId),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaskRef {
    pub kind: MaskKind,
    pub inverted: bool,
}

/// Selects one mode of a token collection for a subtree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeRef {
    pub collection: TokenCollectionId,
    pub mode: ModeId,
}

/// Binds a property path (e.g. `"fill.0.color"`) to a token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenBinding {
    pub property: String,
    pub token: TokenId,
}

/// Links a colour property of a node to a global swatch. Property paths: `fill` and `stroke`
/// (the vector path's own paint), `fills.N` and `strokes.N` (appearance entries).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwatchBinding {
    pub property: String,
    pub swatch: crate::SwatchId,
}

/// Accessibility metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct A11yMeta {
    pub alt: Option<String>,
    pub decorative: bool,
    pub role: Option<String>,
    /// Explicit reading order (Req 51). Lower comes first; nodes without one follow in
    /// geometric order.
    #[serde(default)]
    pub reading_order: Option<u32>,
    /// Explicit keyboard focus order (Req 52). Same rules as `reading_order`.
    #[serde(default)]
    pub focus_order: Option<u32>,
}

/// A non-destructive effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Effect {
    DropShadow { dx: f64, dy: f64, blur: f64, color: Rgba },
    LayerBlur { radius: f64 },
}

/// Named layer style entry (placeholder: name plus the effects it applies).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerStyle {
    pub name: String,
    pub effects: Vec<Effect>,
}

/// Fills, strokes, effects and layer styles of a node beyond the legacy `VectorPath` fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    pub fills: Vec<crate::Fill>,
    pub strokes: Vec<crate::AppearanceStroke>,
    pub effects: Vec<Effect>,
    pub layer_styles: Vec<LayerStyle>,
    /// Paint order of `fills` and `strokes`, bottom first. Empty means fills then strokes.
    #[serde(default)]
    pub order: Vec<crate::ItemRef>,
    /// Pattern fills (Req 15.4). They are painted above the fills and below the strokes.
    #[serde(default)]
    pub patterns: Vec<crate::PatternFill>,
    /// Raster Layer Styles (Req 28): Drop Shadow, glows, overlays, Stroke and Bevel.
    #[serde(default)]
    pub styles: Vec<crate::StyleSpec>,
}

/// Per-instance property override, addressed by path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Override {
    pub path: String,
    pub value: String,
}

/// Pin of one axis (Req 42). Horizontal: Start = Left, End = Right, Stretch = Left and
/// Right. Vertical: Start = Top, End = Bottom, Stretch = Top and Bottom. Center keeps
/// the child centred and Scale scales position and size with the parent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinMode {
    #[default]
    Start,
    End,
    Center,
    Stretch,
    Scale,
}

/// Resize constraints relative to the parent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub horizontal: PinMode,
    pub vertical: PinMode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutDirection {
    #[default]
    Horizontal,
    Vertical,
    /// Children are placed on explicit row and column tracks (Req 41.1).
    Grid,
}

/// Auto-layout settings of a frame (Req 41). Every field after `wrap` carries a serde default
/// so files written with the earlier four-field placeholder still open.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutoLayout {
    pub direction: LayoutDirection,
    /// Spacing between children along the flow, and the default for `row_gap` / `column_gap`.
    pub gap: f64,
    /// Uniform padding. Ignored when `padding_sides` is set.
    pub padding: f64,
    pub wrap: bool,
    /// Asymmetric padding.
    #[serde(default)]
    pub padding_sides: Option<Padding>,
    /// Space between rows (between wrapped lines of a horizontal flow, between children of a
    /// vertical flow, between grid rows). Falls back to `gap`.
    #[serde(default)]
    pub row_gap: Option<f64>,
    /// Space between columns. Falls back to `gap`.
    #[serde(default)]
    pub column_gap: Option<f64>,
    /// Placement along the flow when `space_between` is off.
    #[serde(default)]
    pub main_align: LayoutAlign,
    /// Placement across the flow, per line.
    #[serde(default)]
    pub cross_align: LayoutAlign,
    /// Spread the free main-axis space between children.
    #[serde(default)]
    pub space_between: bool,
    /// Grid column tracks (direction `Grid`).
    #[serde(default)]
    pub columns: Vec<Track>,
    /// Grid row tracks (direction `Grid`).
    #[serde(default)]
    pub rows: Vec<Track>,
}

impl AutoLayout {
    /// Effective padding.
    pub fn pad(&self) -> Padding {
        self.padding_sides.unwrap_or(Padding::uniform(self.padding))
    }
    pub fn row_gap(&self) -> f64 {
        self.row_gap.unwrap_or(self.gap)
    }
    pub fn column_gap(&self) -> f64 {
        self.column_gap.unwrap_or(self.gap)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Padding {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl Padding {
    pub const fn uniform(v: f64) -> Self {
        Self { top: v, right: v, bottom: v, left: v }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutAlign {
    #[default]
    Start,
    Center,
    End,
}

/// How a child is sized on one axis (Req 41.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Sizing {
    Fixed(f64),
    /// Size of the content.
    #[default]
    Hug,
    /// Share the free space of the parent.
    Fill,
}

/// Sizing of one axis with its limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AxisSizing {
    pub mode: Sizing,
    pub min: f64,
    /// `None` means unbounded.
    pub max: Option<f64>,
}

impl AxisSizing {
    pub fn new(mode: Sizing) -> Self {
        Self { mode, min: 0.0, max: None }
    }

    /// Clamps `v` to `[min, max]`.
    pub fn clamp(&self, v: f64) -> f64 {
        let hi = self.max.unwrap_or(f64::INFINITY).max(self.min);
        v.clamp(self.min, hi)
    }
}

/// Distances from the parent frame's edges that fix an absolutely positioned child (Req 41.6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AbsolutePin {
    pub left: Option<f64>,
    pub right: Option<f64>,
    pub top: Option<f64>,
    pub bottom: Option<f64>,
}

/// A grid track (Req 41.1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Track {
    Fixed(f64),
    /// Share of the remainder, in proportion to the factor.
    Fr(f64),
    /// Largest child in the track.
    Auto,
}

/// How a child takes part in its parent frame's auto-layout (Req 41). Stored on the child;
/// the resolved rectangle is derived and never stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutItem {
    pub width: AxisSizing,
    pub height: AxisSizing,
    /// `Some` removes the child from the flow.
    pub absolute: Option<AbsolutePin>,
    pub z_index: i32,
    /// Grid placement (zero-based) and spans.
    pub row: usize,
    pub column: usize,
    pub row_span: usize,
    pub column_span: usize,
    /// Pin constraints against the parent frame's resize (Req 42). Applies to children of frames
    /// without auto-layout. Falls back to NodeKind::Frame::constraints when None.
    #[serde(default)]
    pub pin: Option<Pin>,
    /// How a frame scrolls in Play Mode (Req 48.2). Read from the frame's own item.
    #[serde(default)]
    pub overflow: OverflowMode,
    /// How the node is placed while its scroll container scrolls in Play Mode (Req 48.2).
    #[serde(default)]
    pub position: PositionMode,
    /// Distances that a Sticky node keeps to its scroll container's edges and that a Fixed
    /// node keeps to the viewport. Not part of the auto-layout flow, unlike bsolute.
    #[serde(default)]
    pub inset: Option<AbsolutePin>,
}

/// How a frame treats content larger than itself in Play Mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverflowMode {
    /// Content is shown as is.
    #[default]
    Visible,
    /// Clips the content and scrolls it vertically.
    ScrollY,
    /// Clips the content and scrolls it horizontally.
    ScrollX,
    /// Clips the content and scrolls it in both directions.
    ScrollBoth,
}

impl OverflowMode {
    pub fn scrolls_x(self) -> bool {
        matches!(self, OverflowMode::ScrollX | OverflowMode::ScrollBoth)
    }

    pub fn scrolls_y(self) -> bool {
        matches!(self, OverflowMode::ScrollY | OverflowMode::ScrollBoth)
    }

    pub fn scrolls(self) -> bool {
        self != OverflowMode::Visible
    }
}

/// How a node is positioned inside a scroll container in Play Mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PositionMode {
    /// Scrolls with the content.
    #[default]
    Static,
    /// Scrolls with the content until it reaches its inset from the container's edge, then
    /// stays there (headers and footers).
    Sticky,
    /// Stays at its inset from the viewport edges whatever the scroll offsets.
    Fixed,
}

impl Default for LayoutItem {
    fn default() -> Self {
        Self {
            width: AxisSizing::default(),
            height: AxisSizing::default(),
            absolute: None,
            z_index: 0,
            row: 0,
            column: 0,
            row_span: 1,
            column_span: 1,
            pin: None,
            overflow: OverflowMode::Visible,
            position: PositionMode::Static,
            inset: None,
        }
    }
}

/// Tile layout of a raster layer (placeholder).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileMeta {
    pub width: u32,
    pub height: u32,
    pub tile_size: u32,
}

impl Default for TileMeta {
    fn default() -> Self {
        Self { width: 0, height: 0, tile_size: 256 }
    }
}

/// What a smart container wraps.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentRef {
    #[default]
    Empty,
    /// Embedded bitmap, stored as a blob.
    Blob(BlobRef),
    /// Sub-document: another node of this document, drawn live.
    Node(NodeId),
    /// Bitmap linked by file path. A missing file shows a placeholder (Req 26.5).
    Linked(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartFilter {
    pub name: String,
    pub enabled: bool,
    /// Parameters (Req 29). `None` for filters that carry only a name.
    #[serde(default)]
    pub spec: Option<crate::FilterSpec>,
}

/// Four-corner perspective warp (placeholder).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveWarp {
    pub corners: [(f64, f64); 4],
}

// `AdjustmentKind` lives in `adjustment.rs`.

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnSpec {
    pub count: u32,
    pub gutter: f64,
}

impl Default for ColumnSpec {
    fn default() -> Self {
        Self { count: 1, gutter: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoSize {
    #[default]
    Fixed,
    Height,
    WidthAndHeight,
}

/// Component variant matrix: property name to its allowed values.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantMatrix {
    pub axes: Vec<(String, Vec<String>)>,
    /// One entry per defined combination (Req 43.4). Combinations without an entry are gaps.
    #[serde(default)]
    pub variants: Vec<VariantDef>,
}

/// One cell of the Variant Matrix: a value per axis and the subtree that variant draws.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantDef {
    pub selection: Vec<(String, String)>,
    /// A child of the Component whose own children are the variant's content.
    pub root: NodeId,
}

/// Kind of a Component property (Req 43.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PropKind {
    /// Toggles the visibility of the target node. Values `"true"` and `"false"`.
    Boolean,
    /// Replaces the string of the target text node.
    #[default]
    Text,
    /// Replaces the component of the target nested Instance. The value is a Component node id.
    InstanceSwap,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropDef {
    pub name: String,
    pub default: String,
    #[serde(default)]
    pub kind: PropKind,
    /// Path (inside the Component's content) of the node the property controls.
    #[serde(default)]
    pub target: String,
}

/// Separates the node path from the property name in an Instance [`Override`] key.
pub const OVERRIDE_SEP: char = '\u{1f}';

/// Key of an Instance override: `(path-in-component, property)` packed into `Override::path`.
pub fn override_key(path: &str, property: &str) -> String {
    format!("{path}{OVERRIDE_SEP}{property}")
}

/// Split an [`override_key`] back into `(path, property)`.
pub fn split_override_key(key: &str) -> Option<(&str, &str)> {
    key.rsplit_once(OVERRIDE_SEP)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotDef {
    pub name: String,
}

/// Selected value per variant axis.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantSel {
    pub selection: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropValue {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotFill {
    pub slot: String,
    pub content: Option<NodeId>,
}

/// One end of a connector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ConnectorAnchor {
    /// A free point in world space.
    Point { x: f64, y: f64 },
    /// A frame edge midpoint. `site` is 0 top, 1 right, 2 bottom, 3 left.
    Node { node: NodeId, site: u8 },
    /// A named port: the descendant of `node` called `name`.
    Port { node: NodeId, name: String },
}

/// Appearance of a connector: label and arrowheads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectorProps {
    pub label: String,
    pub arrow_start: bool,
    pub arrow_end: bool,
}

impl Default for ConnectorProps {
    fn default() -> Self {
        Self { label: String::new(), arrow_start: false, arrow_end: true }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectorStyle {
    #[default]
    Straight,
    Elbow,
    Curved,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DielineTag {
    #[default]
    Cut,
    Crease,
    Perforation,
    Fold,
    Foil,
    Emboss,
    SpotUv,
}

impl DielineTag {
    /// Every tag, in the order a tag picker lists them (Req 39.2).
    pub const ALL: [DielineTag; 7] = [
        DielineTag::Cut,
        DielineTag::Crease,
        DielineTag::Perforation,
        DielineTag::Fold,
        DielineTag::Foil,
        DielineTag::Emboss,
        DielineTag::SpotUv,
    ];

    /// Separation name used for the spot colour layer in print output (Req 39.4).
    pub fn name(self) -> &'static str {
        match self {
            DielineTag::Cut => "Cut",
            DielineTag::Crease => "Crease",
            DielineTag::Perforation => "Perforation",
            DielineTag::Fold => "Fold",
            DielineTag::Foil => "Foil",
            DielineTag::Emboss => "Emboss",
            DielineTag::SpotUv => "Spot UV",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableGrid {
    pub rows: u32,
    pub columns: u32,
    /// Cell text, row-major (`rows * columns` entries).
    pub cells: Vec<String>,
    /// Sizing, padding, borders and header rows (Req 38.1).
    #[serde(default)]
    pub style: TableStyle,
    /// Per-cell overrides, row-major. Missing entries use the default cell style.
    #[serde(default)]
    pub cell_styles: Vec<CellStyle>,
}

/// Width of one table column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ColumnWidth {
    /// Sized from the widest cell content.
    #[default]
    Auto,
    Fixed(f64),
}

/// Border lines of a table.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableBorder {
    pub color: Rgba,
    pub width: f64,
}

/// Table-wide styling.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableStyle {
    /// Per-column widths. Missing entries are `Auto`.
    pub columns: Vec<ColumnWidth>,
    /// Space between a cell edge and its text, on every side.
    pub padding: f64,
    pub border: Option<TableBorder>,
    /// Leading rows that repeat at the top of every frame the table flows into.
    pub header_rows: u32,
    pub font_family: String,
    pub font_size: f64,
}

impl Default for TableStyle {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            padding: 4.0,
            border: Some(TableBorder { color: Rgba::BLACK, width: 1.0 }),
            header_rows: 0,
            font_family: String::new(),
            font_size: 12.0,
        }
    }
}

/// Style of one table cell.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CellStyle {
    pub fill: Option<Rgba>,
    pub text_color: Rgba,
    pub align: crate::TextAlign,
}

impl Default for CellStyle {
    fn default() -> Self {
        Self { fill: None, text_color: Rgba::BLACK, align: crate::TextAlign::Left }
    }
}

/// Overprint flags for a node's own fill and stroke (Req 40.1). alse means knockout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overprint {
    #[serde(default)]
    pub fill: bool,
    #[serde(default)]
    pub stroke: bool,
}
