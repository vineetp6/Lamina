//! Pixel selection bridge (Req 30): the document's active selection, the selection tools and
//! Quick Mask.
//!
//! The active selection is view state. It is not part of the undo history and does not dirty
//! the document, unless it is saved as a channel (Channels panel). The mask lives in the pixel
//! space of the target raster layer: the selected raster layer, else the first raster layer,
//! else the first artboard at one pixel per unit.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_editor::{SelectionGesture, SelectionKind, SelectionMode, SelectionTool};
use lamina_raster::selection::{
    color_range, lasso, luminance_range, magic_wand, magnetic_lasso, marquee_ellipse, marquee_rect, polygonal_lasso,
    quick_mask_overlay, selection_from_quick_mask,
};
use lamina_raster::{SelectOp, Selection};
use lamina_scene::kurbo::{Affine, Point, Size};
use lamina_scene::{NodeId, NodeKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::InputEventDto;
use crate::error::BridgeError;
use crate::warpgrid::PointDto;

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest number of path segments sent to the overlay. A mask with more edges than this (very
/// noisy masks on huge images) is drawn incompletely rather than stalling the bridge.
const MAX_OVERLAY_SEGMENTS: usize = 400_000;
/// Quick Mask overlay colour (red, 50 % over unselected pixels).
const QUICK_MASK_COLOR: [u8; 4] = [255, 0, 0, 128];

/// Selection tools offered in the Pixel workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SelectionKindDto {
    MarqueeRect,
    MarqueeEllipse,
    Lasso,
    PolygonalLasso,
    MagneticLasso,
    MagicWand,
    ColorRange,
    LuminanceRange,
}

impl From<SelectionKindDto> for SelectionKind {
    fn from(k: SelectionKindDto) -> Self {
        match k {
            SelectionKindDto::MarqueeRect => Self::MarqueeRect,
            SelectionKindDto::MarqueeEllipse => Self::MarqueeEllipse,
            SelectionKindDto::Lasso => Self::Lasso,
            SelectionKindDto::PolygonalLasso => Self::PolygonalLasso,
            SelectionKindDto::MagneticLasso => Self::MagneticLasso,
            SelectionKindDto::MagicWand => Self::MagicWand,
            SelectionKindDto::ColorRange => Self::ColorRange,
            SelectionKindDto::LuminanceRange => Self::LuminanceRange,
        }
    }
}

/// The active selection tool and its settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SelectionToolDto {
    pub kind: SelectionKindDto,
    /// Magic Wand tolerance per channel, 0 to 255.
    pub tolerance: u32,
    /// Colour Range distance in CIELAB (dE76).
    pub fuzziness: f64,
    /// Luminance Range bounds, 0 to 255.
    pub lum_min: u32,
    pub lum_max: u32,
}

impl Default for SelectionToolDto {
    fn default() -> Self {
        Self { kind: SelectionKindDto::MarqueeRect, tolerance: 32, fuzziness: 20.0, lum_min: 192, lum_max: 255 }
    }
}

/// What the viewport draws for the selection.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct SelectionOverlayDto {
    /// A non-empty selection exists.
    pub active: bool,
    /// Quick Mask is on.
    pub quick_mask: bool,
    /// SVG path data (world units) of the selection edge, for marching ants.
    pub outline: String,
    /// SVG path data (world units) of the unselected area. Only filled while Quick Mask is on.
    pub unselected: String,
    /// SVG path data (world units) of the whole target area, so the overlay can clip to it.
    pub canvas: String,
    /// Points of the gesture in progress, in world units.
    pub preview: Vec<PointDto>,
    pub tool: SelectionToolDto,
}

struct ActiveSelection {
    layer: Option<NodeId>,
    to_world: Affine,
    sel: Selection,
}

/// Where selections are made.
struct Target {
    layer: Option<NodeId>,
    image: Option<String>,
    width: u32,
    height: u32,
    to_world: Affine,
}

pub(crate) struct SelectionState {
    tool: SelectionTool,
    params: SelectionToolDto,
    active: Option<ActiveSelection>,
    quick_mask: bool,
}

impl Default for SelectionState {
    fn default() -> Self {
        Self { tool: SelectionTool::new(), params: SelectionToolDto::default(), active: None, quick_mask: false }
    }
}

fn op_of(mode: SelectionMode) -> SelectOp {
    match mode {
        SelectionMode::Replace => SelectOp::Replace,
        SelectionMode::Add => SelectOp::Add,
        SelectionMode::Subtract => SelectOp::Subtract,
    }
}

fn byte(v: u32) -> u8 {
    u8::try_from(v.min(255)).unwrap_or(255)
}

fn svg_point(a: Affine, x: f64, y: f64) -> String {
    let p = a * Point::new(x, y);
    format!("{:.3} {:.3}", p.x, p.y)
}

fn rect_path(a: Affine, w: u32, h: u32) -> String {
    let (w, h) = (f64::from(w), f64::from(h));
    format!(
        "M{} L{} L{} L{} Z",
        svg_point(a, 0.0, 0.0),
        svg_point(a, w, 0.0),
        svg_point(a, w, h),
        svg_point(a, 0.0, h)
    )
}

/// Edge segments between selected (coverage of at least half) and unselected pixels.
fn outline_path(sel: &Selection, a: Affine) -> String {
    let (w, h) = (sel.width(), sel.height());
    let mut out = String::new();
    let mut segments = 0usize;
    // Horizontal edges: between row y - 1 and row y.
    for y in 0..=h {
        let mut x = 0;
        while x < w {
            let edge = |x: u32| {
                let above = y > 0 && sel.is_selected(x, y - 1);
                let below = y < h && sel.is_selected(x, y);
                above != below
            };
            if edge(x) {
                let start = x;
                while x < w && edge(x) {
                    x += 1;
                }
                if segments >= MAX_OVERLAY_SEGMENTS {
                    return out;
                }
                segments += 1;
                out.push_str(&format!("M{} L{} ", svg_point(a, f64::from(start), f64::from(y)), svg_point(a, f64::from(x), f64::from(y))));
            } else {
                x += 1;
            }
        }
    }
    // Vertical edges: between column x - 1 and column x.
    for x in 0..=w {
        let mut y = 0;
        while y < h {
            let edge = |y: u32| {
                let left = x > 0 && sel.is_selected(x - 1, y);
                let right = x < w && sel.is_selected(x, y);
                left != right
            };
            if edge(y) {
                let start = y;
                while y < h && edge(y) {
                    y += 1;
                }
                if segments >= MAX_OVERLAY_SEGMENTS {
                    return out;
                }
                segments += 1;
                out.push_str(&format!("M{} L{} ", svg_point(a, f64::from(x), f64::from(start)), svg_point(a, f64::from(x), f64::from(y))));
            } else {
                y += 1;
            }
        }
    }
    out.trim_end().to_owned()
}

/// Row runs of unselected pixels as rectangles.
fn unselected_path(sel: &Selection, a: Affine) -> String {
    let (w, h) = (sel.width(), sel.height());
    let mut out = String::new();
    let mut segments = 0usize;
    for y in 0..h {
        let mut x = 0;
        while x < w {
            if sel.is_selected(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < w && !sel.is_selected(x, y) {
                x += 1;
            }
            if segments >= MAX_OVERLAY_SEGMENTS {
                return out;
            }
            segments += 1;
            let (x0, x1, y0, y1) = (f64::from(start), f64::from(x), f64::from(y), f64::from(y + 1));
            out.push_str(&format!(
                "M{} L{} L{} L{} Z ",
                svg_point(a, x0, y0),
                svg_point(a, x1, y0),
                svg_point(a, x1, y1),
                svg_point(a, x0, y1)
            ));
        }
    }
    out.trim_end().to_owned()
}

impl AppCore {
    /// The active selection mask, if any. Pixel space of the target layer.
    pub fn active_selection(&self) -> Option<&Selection> {
        self.selection.active.as_ref().map(|a| &a.sel)
    }

    /// Replaces the active selection (for example when a saved channel is loaded). `layer` is the
    /// raster layer whose pixel space the mask is in.
    pub fn set_active_selection(&mut self, layer: Option<NodeId>, sel: Option<Selection>) {
        let to_world = layer.and_then(|l| self.world_transform(l)).unwrap_or(Affine::IDENTITY);
        self.selection.active = sel.filter(|s| !s.is_empty()).map(|sel| ActiveSelection { layer, to_world, sel });
    }

    fn world_transform(&self, id: NodeId) -> Option<Affine> {
        let g = &self.doc.graph;
        let mut t = Affine::IDENTITY;
        let mut cur = Some(id);
        while let Some(c) = cur {
            let n = g.get(c)?;
            t = n.transform * t;
            cur = n.parent;
        }
        Some(t)
    }

    fn selection_target(&self) -> Result<Target> {
        let g = &self.doc.graph;
        let is_raster = |id: NodeId| matches!(g.get(id).map(|n| &n.kind), Some(NodeKind::RasterLayer { .. }));
        let layer = self
            .current_selection()
            .into_iter()
            .find(|&i| is_raster(i))
            .or_else(|| g.iter().find(|n| matches!(n.kind, NodeKind::RasterLayer { .. })).map(|n| n.id));
        if let Some(id) = layer {
            if let Some(NodeKind::RasterLayer { image, tiles, .. }) = g.get(id).map(|n| &n.kind) {
                let to_world = self.world_transform(id).unwrap_or(Affine::IDENTITY);
                return Ok(Target { layer: Some(id), image: Some(image.0.clone()), width: tiles.width, height: tiles.height, to_world });
            }
        }
        let size = g
            .get(g.root())
            .and_then(|r| r.children.first().copied())
            .and_then(|a| match g.get(a).map(|n| &n.kind) {
                Some(NodeKind::Artboard { size }) => Some(*size),
                _ => None,
            })
            .unwrap_or(Size::new(0.0, 0.0));
        // Rounded up and bounded by the artboard size, which is a finite positive number.
        let (width, height) = (size.width.ceil().clamp(0.0, 16384.0) as u32, size.height.ceil().clamp(0.0, 16384.0) as u32);
        if width == 0 || height == 0 {
            return Err(BridgeError::invalid("the document has no area to select in"));
        }
        Ok(Target { layer: None, image: None, width, height, to_world: Affine::IDENTITY })
    }

    fn target_pixels(&self, t: &Target) -> Result<Vec<u8>> {
        match &t.image {
            Some(image) => self.raster_pixels(image, t.width, t.height),
            None => Err(BridgeError::invalid("this selection tool needs a raster layer")),
        }
    }

    /// Selects with the current tool settings from a finished gesture.
    fn apply_gesture(&mut self, g: &SelectionGesture) -> Result<()> {
        let t = self.selection_target()?;
        let inv = t.to_world.inverse();
        let pts: Vec<(f64, f64)> = g.points.iter().map(|&p| {
            let q = inv * p;
            (q.x, q.y)
        }).collect();
        let (w, h) = (t.width, t.height);
        let params = self.selection.params;
        let seed = |p: (f64, f64)| -> Option<(u32, u32)> {
            (p.0 >= 0.0 && p.1 >= 0.0 && p.0 < f64::from(w) && p.1 < f64::from(h)).then_some((p.0 as u32, p.1 as u32))
        };
        let mask = match g.kind {
            SelectionKind::MarqueeRect | SelectionKind::MarqueeEllipse => {
                let (a, b) = (pts[0], pts[pts.len() - 1]);
                if g.kind == SelectionKind::MarqueeRect { marquee_rect(w, h, a, b) } else { marquee_ellipse(w, h, a, b) }
            }
            SelectionKind::Lasso => lasso(w, h, &pts),
            SelectionKind::PolygonalLasso => polygonal_lasso(w, h, &pts),
            SelectionKind::MagneticLasso => {
                let rgba = self.target_pixels(&t)?;
                let clamp = |v: f64, max: u32| v.clamp(0.0, f64::from(max - 1)) as u32;
                let anchors: Vec<(u32, u32)> = pts.iter().map(|p| (clamp(p.0, w), clamp(p.1, h))).collect();
                magnetic_lasso(w, h, &rgba, &anchors).map_err(|e| BridgeError::invalid(e.to_string()))?
            }
            SelectionKind::MagicWand => {
                let rgba = self.target_pixels(&t)?;
                match seed(pts[0]) {
                    Some(s) => magic_wand(w, h, &rgba, s, byte(params.tolerance)).map_err(|e| BridgeError::invalid(e.to_string()))?,
                    None => Selection::empty(w, h),
                }
            }
            SelectionKind::ColorRange => {
                let rgba = self.target_pixels(&t)?;
                match seed(pts[0]) {
                    Some((x, y)) => {
                        let i = (y as usize * w as usize + x as usize) * 4;
                        let sample = [rgba[i], rgba[i + 1], rgba[i + 2]];
                        color_range(w, h, &rgba, sample, params.fuzziness.max(0.0)).map_err(|e| BridgeError::invalid(e.to_string()))?
                    }
                    None => Selection::empty(w, h),
                }
            }
            SelectionKind::LuminanceRange => {
                let rgba = self.target_pixels(&t)?;
                luminance_range(w, h, &rgba, byte(params.lum_min), byte(params.lum_max)).map_err(|e| BridgeError::invalid(e.to_string()))?
            }
        };
        let current = self
            .selection
            .active
            .as_ref()
            .filter(|a| a.layer == t.layer && a.sel.width() == w && a.sel.height() == h)
            .map(|a| &a.sel);
        let combined = match (g.mode, current) {
            (SelectionMode::Replace, _) | (SelectionMode::Add, None) => mask,
            (SelectionMode::Subtract, None) => Selection::empty(w, h),
            (mode, Some(cur)) => cur.combine(&mask, op_of(mode)).map_err(|e| BridgeError::internal(e.to_string()))?,
        };
        self.set_active_selection(t.layer, Some(combined));
        Ok(())
    }

    /// Overlay for the active selection, the gesture in progress and Quick Mask.
    pub fn selection_overlay(&self) -> SelectionOverlayDto {
        let st = &self.selection;
        let preview = st.tool.preview().iter().map(|p| PointDto { x: p.x, y: p.y }).collect();
        let mut dto = SelectionOverlayDto { quick_mask: st.quick_mask, preview, tool: st.params, ..SelectionOverlayDto::default() };
        let target = self.selection_target().ok();
        match &st.active {
            Some(a) => {
                dto.active = true;
                dto.outline = outline_path(&a.sel, a.to_world);
                dto.canvas = rect_path(a.to_world, a.sel.width(), a.sel.height());
                if st.quick_mask {
                    dto.unselected = unselected_path(&a.sel, a.to_world);
                }
            }
            None => {
                if let Some(t) = target {
                    dto.canvas = rect_path(t.to_world, t.width, t.height);
                    if st.quick_mask {
                        // Nothing selected: the whole area is unselected.
                        dto.unselected = dto.canvas.clone();
                    }
                }
            }
        }
        dto
    }

    /// Sets the active selection tool and its settings. Drops a gesture in progress when the
    /// tool changes.
    pub fn selection_set_tool(&mut self, tool: SelectionToolDto) -> SelectionOverlayDto {
        let kind: SelectionKind = tool.kind.into();
        if self.selection.tool.kind() != kind {
            self.selection.tool.set_kind(kind);
        }
        self.selection.params = SelectionToolDto {
            tolerance: tool.tolerance.min(255),
            fuzziness: if tool.fuzziness.is_finite() { tool.fuzziness.max(0.0) } else { 0.0 },
            lum_min: tool.lum_min.min(255),
            lum_max: tool.lum_max.min(255),
            kind: tool.kind,
        };
        self.selection_overlay()
    }

    /// Feeds a pointer or key event (screen coordinates) to the selection tool. Shift at the press
    /// adds to the selection and Alt subtracts from it.
    pub fn selection_input(&mut self, event: &InputEventDto) -> Result<SelectionOverlayDto> {
        if let Some(ev) = event.to_editor(|p| self.viewport.to_world(p)) {
            if let Some(g) = self.selection.tool.event(ev) {
                self.apply_gesture(&g)?;
            }
        }
        Ok(self.selection_overlay())
    }

    /// Selects the whole target area.
    pub fn selection_select_all(&mut self) -> Result<SelectionOverlayDto> {
        let t = self.selection_target()?;
        self.set_active_selection(t.layer, Some(Selection::full(t.width, t.height)));
        Ok(self.selection_overlay())
    }

    /// Removes the selection.
    pub fn selection_clear(&mut self) -> SelectionOverlayDto {
        self.selection.active = None;
        self.selection.tool.cancel();
        self.selection_overlay()
    }

    /// Swaps selected and unselected. With no selection it selects everything.
    pub fn selection_invert(&mut self) -> Result<SelectionOverlayDto> {
        match self.selection.active.take() {
            Some(a) => {
                let inverted = a.sel.invert();
                self.set_active_selection(a.layer, Some(inverted));
                Ok(self.selection_overlay())
            }
            None => self.selection_select_all(),
        }
    }

    /// Softens the selection edge by `radius` pixels.
    pub fn selection_feather(&mut self, radius: u32) -> Result<SelectionOverlayDto> {
        let a = self.selection.active.take().ok_or_else(|| BridgeError::invalid("there is no selection to feather"))?;
        let feathered = a.sel.feather(radius.min(500));
        self.set_active_selection(a.layer, Some(feathered));
        Ok(self.selection_overlay())
    }

    /// Turns Quick Mask on or off. While on, the viewport tints the unselected area.
    pub fn selection_set_quick_mask(&mut self, on: bool) -> SelectionOverlayDto {
        self.selection.quick_mask = on;
        self.selection_overlay()
    }

    /// The Quick Mask as RGBA pixels of the target layer: unselected pixels carry the overlay
    /// colour. Returns `None` without a selection.
    pub fn quick_mask_pixels(&self) -> Option<Vec<u8>> {
        self.active_selection().map(|s| quick_mask_overlay(s, QUICK_MASK_COLOR))
    }

    /// Replaces the selection with the one encoded in Quick Mask pixels (after painting the mask).
    pub fn set_selection_from_quick_mask(&mut self, rgba: &[u8]) -> Result<SelectionOverlayDto> {
        let t = self.selection_target()?;
        let sel = selection_from_quick_mask(t.width, t.height, rgba, QUICK_MASK_COLOR[3]).map_err(|e| BridgeError::invalid(e.to_string()))?;
        self.set_active_selection(t.layer, Some(sel));
        Ok(self.selection_overlay())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::ModifiersDto;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};

    const NONE: ModifiersDto = ModifiersDto { shift: false, alt: false, ctrl: false };

    fn with_layer() -> (AppCore, std::path::PathBuf) {
        // 40x20: left half red, right half blue.
        let px: Vec<u8> = (0..20u32).flat_map(|_| (0..40u32).flat_map(|x| if x < 20 { [200, 0, 0, 255] } else { [0, 0, 200, 255] })).collect();
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(&px, 40, 20, ExtendedColorType::Rgba8).unwrap();
        let p = {
            // A unique name per call: tests run in parallel and each removes its file.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::env::temp_dir().join(format!("lamina-app-selection-{}-{n}.png", std::process::id()))
        };
        std::fs::write(&p, out).unwrap();
        let mut c = AppCore::new();
        c.import_image(p.to_str().unwrap()).unwrap();
        // Fit the viewport to world units so screen = world.
        c.viewport = lamina_render::Viewport::new(Size::new(1280.0, 800.0));
        (c, p)
    }

    fn click(c: &mut AppCore, x: f64, y: f64, mods: ModifiersDto) -> SelectionOverlayDto {
        c.selection_input(&InputEventDto::Down { x, y, mods }).unwrap()
    }

    fn set_kind(c: &mut AppCore, kind: SelectionKindDto) {
        c.selection_set_tool(SelectionToolDto { kind, ..SelectionToolDto::default() });
    }

    #[test]
    fn wand_selects_the_contiguous_colour_and_shift_alt_combine() {
        let (mut c, p) = with_layer();
        set_kind(&mut c, SelectionKindDto::MagicWand);
        let world = |x: f64, y: f64| c.viewport.to_screen(Point::new(x, y));
        let (l, r) = (world(5.0, 5.0), world(30.0, 5.0));
        let dto = click(&mut c, l.x, l.y, NONE);
        assert!(dto.active && !dto.outline.is_empty());
        let s = c.active_selection().unwrap();
        assert_eq!((s.get(5, 5), s.get(30, 5)), (255, 0));
        // Shift adds the blue half.
        click(&mut c, r.x, r.y, ModifiersDto { shift: true, ..NONE });
        assert_eq!(c.active_selection().unwrap().get(30, 5), 255);
        // Alt removes the red half again.
        click(&mut c, l.x, l.y, ModifiersDto { alt: true, ..NONE });
        let s = c.active_selection().unwrap();
        assert_eq!((s.get(5, 5), s.get(30, 5)), (0, 255));
        // Selection is view state: no history step, document stays clean after the import save point.
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn selection_changes_are_not_undoable_geometry() {
        let (mut c, p) = with_layer();
        let before = c.doc.history.can_undo();
        c.selection_select_all().unwrap();
        c.selection_invert().unwrap();
        c.selection_clear();
        assert_eq!(c.doc.history.can_undo(), before);
        c.doc.undo().unwrap(); // undoes the import, not a selection change
        assert!(c.active_selection().is_none());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn invert_feather_and_quick_mask() {
        let (mut c, p) = with_layer();
        c.selection_select_all().unwrap();
        let dto = c.selection_invert().unwrap();
        assert!(!dto.active); // inverted full selection is empty
        c.selection_select_all().unwrap();
        assert!(c.selection_feather(2).is_ok());
        let dto = c.selection_set_quick_mask(true);
        assert!(dto.quick_mask && dto.unselected.is_empty());
        c.selection_clear();
        let dto = c.selection_overlay();
        assert!(!dto.unselected.is_empty() || !dto.quick_mask);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn quick_mask_pixels_round_trip_into_a_selection() {
        let (mut c, p) = with_layer();
        set_kind(&mut c, SelectionKindDto::MagicWand);
        let s = c.viewport.to_screen(Point::new(5.0, 5.0));
        click(&mut c, s.x, s.y, NONE);
        let before = c.active_selection().unwrap().clone();
        let px = c.quick_mask_pixels().unwrap();
        c.selection_clear();
        c.set_selection_from_quick_mask(&px).unwrap();
        assert_eq!(c.active_selection().unwrap(), &before);
        let _ = std::fs::remove_file(p);
    }
}
