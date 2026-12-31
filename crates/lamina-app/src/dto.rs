//! Types that cross the Tauri bridge. They derive `specta::Type`, so `bindings.ts` is
//! generated from them (Requirement 15.3).
//!
//! Node ids are plain `u32` (a JavaScript `number`) because `specta-typescript` rejects 64-bit
//! integers. [`node_id_out`] fails instead of truncating if an id ever exceeds `u32::MAX`.

use lamina_editor::{InputEvent, Key, Modifiers, PrimitiveKind};
use lamina_render::{Axis, RulerTick};
use lamina_scene::kurbo::Point;
use lamina_scene::{BlendMode, Cap, Fill, FillRule, Join, LayerKind, LayerRow, NodeId, Rgba, Stroke};
use lamina_svg::SvgOptions;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::error::BridgeError;

/// Node identifier as seen by the UI.
pub type NodeIdDto = u32;

pub fn node_id_out(id: NodeId) -> Result<NodeIdDto, BridgeError> {
    u32::try_from(id.0).map_err(|_| BridgeError::internal(format!("node id {} does not fit the UI id range", id.0)))
}

pub fn node_id_in(id: NodeIdDto) -> NodeId {
    NodeId(u64::from(id))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ModifiersDto {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl From<ModifiersDto> for Modifiers {
    fn from(m: ModifiersDto) -> Self {
        Modifiers { shift: m.shift, alt: m.alt, ctrl: m.ctrl }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind")]
pub enum KeyDto {
    Escape,
    Enter,
    Delete,
    /// A printable key. Only the first character is used.
    Char { value: String },
}

impl KeyDto {
    fn to_key(&self) -> Option<Key> {
        match self {
            KeyDto::Escape => Some(Key::Escape),
            KeyDto::Enter => Some(Key::Enter),
            KeyDto::Delete => Some(Key::Delete),
            KeyDto::Char { value } => value.chars().next().map(|c| Key::Char(c.to_ascii_lowercase())),
        }
    }
}

/// Pointer positions are in screen pixels; the bridge converts them with the current viewport.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind")]
pub enum InputEventDto {
    Down { x: f64, y: f64, mods: ModifiersDto },
    Move { x: f64, y: f64, mods: ModifiersDto },
    Up { x: f64, y: f64, mods: ModifiersDto },
    DoubleClick { x: f64, y: f64, mods: ModifiersDto },
    Key { key: KeyDto, mods: ModifiersDto },
}

impl InputEventDto {
    /// Converts to an editor event. `to_world` maps screen to world coordinates. Returns `None`
    /// for a key that carries no character, and for non-finite coordinates.
    pub fn to_editor(&self, to_world: impl Fn(Point) -> Point) -> Option<InputEvent> {
        let pt = |x: f64, y: f64| (x.is_finite() && y.is_finite()).then(|| to_world(Point::new(x, y)));
        Some(match self {
            InputEventDto::Down { x, y, mods } => InputEvent::Down { pos: pt(*x, *y)?, mods: (*mods).into() },
            InputEventDto::Move { x, y, mods } => InputEvent::Move { pos: pt(*x, *y)?, mods: (*mods).into() },
            InputEventDto::Up { x, y, mods } => InputEvent::Up { pos: pt(*x, *y)?, mods: (*mods).into() },
            InputEventDto::DoubleClick { x, y, mods } => {
                InputEvent::DoubleClick { pos: pt(*x, *y)?, mods: (*mods).into() }
            }
            InputEventDto::Key { key, mods } => InputEvent::Key { key: key.to_key()?, mods: (*mods).into() },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ToolDto {
    Select,
    QuickPen,
    DirectSelection,
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Polygon,
    Star,
    Line,
    /// Frame tool (Req 41). A drag creates a Frame under the Artboard.
    Frame,
    /// Variable Width tool (Req 13). Drives WidthTool in the core.
    Width,
    /// Shape Builder (Req 11). The UI overlay drives it through its own commands.
    ShapeBuilder,
    /// Envelope and mesh warp (Req 17). The UI panel drives it through the warp commands.
    Warp,
    /// Text tool (Req 35). A click creates a text frame; editing goes through the text commands.
    Text,
}

impl ToolDto {
    pub fn primitive(self) -> Option<PrimitiveKind> {
        Some(match self {
            ToolDto::Rectangle => PrimitiveKind::Rectangle,
            ToolDto::RoundedRectangle => PrimitiveKind::RoundedRectangle,
            ToolDto::Ellipse => PrimitiveKind::Ellipse,
            ToolDto::Polygon => PrimitiveKind::Polygon,
            ToolDto::Star => PrimitiveKind::Star,
            ToolDto::Line => PrimitiveKind::Line,
            ToolDto::Frame => PrimitiveKind::Frame,
            _ => return None,
        })
    }
}

/// Live corner widget state (Req 5.4): the last created rectangle in screen pixels and its
/// effective corner radii (top-left, top-right, bottom-right, bottom-left) in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CornerWidgetDto {
    pub visible: bool,
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    pub radii: [f64; 4],
}

impl CornerWidgetDto {
    pub const HIDDEN: Self = Self { visible: false, x0: 0.0, y0: 0.0, x1: 0.0, y1: 0.0, radii: [0.0; 4] };
}

/// Quick Pen hover feedback in world coordinates (Req 1.4): the segment under the cursor
/// (cubic control points `p0..p3` as x/y pairs), the point where a click inserts an anchor, and
/// the selected anchor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct PenOverlayDto {
    pub segment: Option<[f64; 8]>,
    pub insert_x: f64,
    pub insert_y: f64,
    pub anchor: Option<[f64; 2]>,
}

/// Camera state. `width` and `height` are the canvas size in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ViewportDto {
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LayerRowDto {
    pub id: NodeIdDto,
    pub depth: u32,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub kind: LayerKindDto,
    /// For a Section: whether it is collapsed. Null for other rows.
    pub collapsed: Option<bool>,
}

/// Kind of a layers panel row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LayerKindDto {
    Raster,
    Adjustment,
    SmartContainer,
    Group,
    Vector,
    Other,
    Artboard,
    Page,
    Frame,
    Section,
    Text,
    Component,
    Instance,
    Symbol,
    Connector,
    Table,
    Dieline,
}

impl From<LayerKind> for LayerKindDto {
    fn from(k: LayerKind) -> Self {
        match k {
            LayerKind::Raster => Self::Raster,
            LayerKind::Adjustment => Self::Adjustment,
            LayerKind::SmartContainer => Self::SmartContainer,
            LayerKind::Group => Self::Group,
            LayerKind::Vector => Self::Vector,
            LayerKind::Other => Self::Other,
            LayerKind::Artboard => Self::Artboard,
            LayerKind::Page => Self::Page,
            LayerKind::Frame => Self::Frame,
            LayerKind::Section => Self::Section,
            LayerKind::Text => Self::Text,
            LayerKind::Component => Self::Component,
            LayerKind::Instance => Self::Instance,
            LayerKind::Symbol => Self::Symbol,
            LayerKind::Connector => Self::Connector,
            LayerKind::Table => Self::Table,
            LayerKind::Dieline => Self::Dieline,
        }
    }
}

impl LayerRowDto {
    pub fn from_row(r: &LayerRow) -> Result<Self, BridgeError> {
        Ok(Self {
            id: node_id_out(r.id)?,
            depth: u32::try_from(r.depth).unwrap_or(u32::MAX),
            name: r.name.clone(),
            visible: r.visible,
            locked: r.locked,
            kind: r.kind.into(),
            collapsed: r.collapsed,
        })
    }
}

/// sRGB colour, components in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RgbaDto {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl RgbaDto {
    fn validated(self) -> Result<Rgba, BridgeError> {
        let ok = [self.r, self.g, self.b, self.a].iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c));
        if ok {
            Ok(Rgba::new(self.r, self.g, self.b, self.a))
        } else {
            Err(BridgeError::invalid("colour components must be finite and within 0..=1"))
        }
    }
}

impl From<Rgba> for RgbaDto {
    fn from(c: Rgba) -> Self {
        Self { r: c.r, g: c.g, b: c.b, a: c.a }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FillDto {
    pub color: RgbaDto,
    pub even_odd: bool,
}

impl FillDto {
    pub fn into_fill(self) -> Result<Fill, BridgeError> {
        Ok(Fill {
            color: self.color.validated()?,
            rule: if self.even_odd { FillRule::EvenOdd } else { FillRule::NonZero },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CapDto {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum JoinDto {
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct StrokeDto {
    pub color: RgbaDto,
    pub width: f64,
    pub cap: CapDto,
    pub join: JoinDto,
    pub miter_limit: f64,
}

impl StrokeDto {
    pub fn into_stroke(self) -> Result<Stroke, BridgeError> {
        if !(self.width.is_finite() && self.width >= 0.0) {
            return Err(BridgeError::invalid("stroke width must be finite and not negative"));
        }
        if !(self.miter_limit.is_finite() && self.miter_limit >= 1.0) {
            return Err(BridgeError::invalid("miter limit must be finite and at least 1"));
        }
        Ok(Stroke {
            color: self.color.validated()?,
            width: self.width,
            cap: match self.cap {
                CapDto::Butt => Cap::Butt,
                CapDto::Round => Cap::Round,
                CapDto::Square => Cap::Square,
            },
            join: match self.join {
                JoinDto::Miter => Join::Miter,
                JoinDto::Round => Join::Round,
                JoinDto::Bevel => Join::Bevel,
            },
            miter_limit: self.miter_limit,
        })
    }
}

/// One property edit for `set_node_property`. `None` removes a fill or stroke.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind")]
pub enum NodePropertyDto {
    Visible { value: bool },
    Locked { value: bool },
    Fill { value: Option<FillDto> },
    Stroke { value: Option<StrokeDto> },
    Opacity { value: f32 },
    FillOpacity { value: f32 },
    Blend { value: BlendModeDto },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SvgOptionsDto {
    pub minify: bool,
    /// Decimal places, `0..=6`.
    pub precision: u8,
    pub pixel_snap: bool,
    /// Node names become sanitised, unique id attributes.
    pub preserve_ids: bool,
    /// Text is written as filled glyph outlines instead of <text>.
    pub outline_text: bool,
}

impl From<SvgOptionsDto> for SvgOptions {
    fn from(o: SvgOptionsDto) -> Self {
        SvgOptions { minify: o.minify, precision: o.precision, pixel_snap: o.pixel_snap, preserve_ids: o.preserve_ids, outline_text: o.outline_text }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AxisDto {
    Horizontal,
    Vertical,
}

impl From<AxisDto> for Axis {
    fn from(a: AxisDto) -> Self {
        match a {
            AxisDto::Horizontal => Axis::Horizontal,
            AxisDto::Vertical => Axis::Vertical,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RulerTickDto {
    pub world: f64,
    pub screen: f64,
    pub major: bool,
}

impl From<RulerTick> for RulerTickDto {
    fn from(t: RulerTick) -> Self {
        Self { world: t.world, screen: t.screen, major: t.major }
    }
}

/// A named snapshot stored in the document file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SnapshotDto {
    pub id: i32,
    pub name: String,
    /// Seconds since the Unix epoch.
    pub created_at: f64,
    pub parent: Option<i32>,
}

impl From<&lamina_format::SnapshotInfo> for SnapshotDto {
    fn from(s: &lamina_format::SnapshotInfo) -> Self {
        Self {
            id: i32::try_from(s.id).unwrap_or(i32::MAX),
            name: s.name.clone(),
            created_at: s.created_at as f64,
            parent: s.parent.map(|p| i32::try_from(p).unwrap_or(i32::MAX)),
        }
    }
}

/// Summary of the open document, returned by new, open and restore.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DocumentInfoDto {
    pub name: String,
    pub path: Option<String>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// What Undo and Redo report: whether a step ran, and what is still available (Req 4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HistoryStateDto {
    pub changed: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Current fill and stroke of a node (Req 4.5). `styled` is false for nodes that cannot have
/// a fill or stroke, such as Artboards and groups.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct NodeStyleDto {
    pub styled: bool,
    pub fill: Option<FillDto>,
    pub stroke: Option<StrokeDto>,
    /// Layer opacity,  ..=1.
    pub opacity: f32,
    /// Fill opacity,  ..=1, separate from the layer opacity.
    pub fill_opacity: f32,
    pub blend: BlendModeDto,
}

/// Layer blend mode (Req 23.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BlendModeDto {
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
    LinearBurn,
}

macro_rules! blend_map {
    ($($v:ident),*) => {
        impl From<BlendModeDto> for BlendMode {
            fn from(b: BlendModeDto) -> Self { match b { $(BlendModeDto::$v => BlendMode::$v),* } }
        }
        impl From<BlendMode> for BlendModeDto {
            fn from(b: BlendMode) -> Self { match b { $(BlendMode::$v => BlendModeDto::$v),* } }
        }
    };
}
blend_map!(
    Normal, Multiply, Screen, Overlay, Darken, Lighten, ColorDodge, ColorBurn, HardLight, SoftLight, Difference,
    Exclusion, Hue, Saturation, Color, Luminosity, LinearBurn
);

impl From<Fill> for FillDto {
    fn from(f: Fill) -> Self {
        Self { color: f.color.into(), even_odd: f.rule == FillRule::EvenOdd }
    }
}

impl From<Stroke> for StrokeDto {
    fn from(s: Stroke) -> Self {
        Self {
            color: s.color.into(),
            width: s.width,
            cap: match s.cap {
                Cap::Butt => CapDto::Butt,
                Cap::Round => CapDto::Round,
                Cap::Square => CapDto::Square,
            },
            join: match s.join {
                Join::Miter => JoinDto::Miter,
                Join::Round => JoinDto::Round,
                Join::Bevel => JoinDto::Bevel,
            },
            miter_limit: s.miter_limit,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum NotificationLevel {
    Info,
    Warning,
    Error,
}
