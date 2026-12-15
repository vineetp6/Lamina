//! Types that cross the Tauri bridge. They derive `specta::Type`, so `bindings.ts` is
//! generated from them (Requirement 15.3).
//!
//! Node ids are plain `u32` (a JavaScript `number`) because `specta-typescript` rejects 64-bit
//! integers. [`node_id_out`] fails instead of truncating if an id ever exceeds `u32::MAX`.

use lamina_editor::{InputEvent, Key, Modifiers, PrimitiveKind};
use lamina_render::{Axis, RulerTick};
use lamina_scene::kurbo::Point;
use lamina_scene::{Cap, Fill, FillRule, Join, LayerRow, NodeId, Rgba, Stroke};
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
            _ => return None,
        })
    }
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
}

impl LayerRowDto {
    pub fn from_row(r: &LayerRow) -> Result<Self, BridgeError> {
        Ok(Self {
            id: node_id_out(r.id)?,
            depth: u32::try_from(r.depth).unwrap_or(u32::MAX),
            name: r.name.clone(),
            visible: r.visible,
            locked: r.locked,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SvgOptionsDto {
    pub minify: bool,
    /// Decimal places, `0..=6`.
    pub precision: u8,
    pub pixel_snap: bool,
}

impl From<SvgOptionsDto> for SvgOptions {
    fn from(o: SvgOptionsDto) -> Self {
        SvgOptions { minify: o.minify, precision: o.precision, pixel_snap: o.pixel_snap }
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

/// Summary of the open document, returned by new, open and restore.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DocumentInfoDto {
    pub name: String,
    pub path: Option<String>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum NotificationLevel {
    Info,
    Warning,
    Error,
}
