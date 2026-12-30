//! Brush Engine bridge (Req 31, 23.3): Brush, Eraser, Dodge, Burn, Sponge and Smudge on the
//! selected raster layer, or on its raster mask.
//!
//! The UI configures the brush once ([`AppCore::brush_configure`]) and then streams pointer
//! events ([`AppCore::brush_event`]). `lamina_editor::BrushTool` collects the stroke with its pen
//! pressure. When the pointer is released the stroke is painted by `lamina_raster::brush` and
//! recorded as one command (one undo step): a `PaintStroke` for a layer, or the existing
//! `PaintMask` for a mask. Sizes from the UI are in world units and are converted to layer
//! pixels. The active pixel selection, when it matches the layer, limits where a stroke lands.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::sync::Arc;

use lamina_doc::brush_cmd::{paint_stroke, TileDelta};
use lamina_doc::masks::paint_mask;
use lamina_editor::{BrushGesture, BrushTool, BrushToolKind, InputEvent, Modifiers, PressureEvent};
use lamina_raster::{
    image_id, paint_mask_stroke, paint_rgba, BrushKind, BrushParams, PngGrayscaleImporter, PressureCurve, PressureResponse,
    RasterImage, StrokePoint, Tip, TileStore, TiledImage, TipImporter, TipStamp, TILE_SIZE,
};
use lamina_scene::kurbo::{Affine, Point};
use lamina_scene::{BlobRef, NodeId, NodeKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

/// Codec label of the small blob that names a painted image.
const BRUSH_IMAGE_CODEC: &str = "raster/brush";

#[derive(Default)]
pub(crate) struct BrushState {
    tool: BrushTool,
    settings: Option<BrushSettingsDto>,
    /// `Some((node, value))` paints on the raster mask of `node` toward `value`.
    mask: Option<(NodeId, u8)>,
    tip: Option<Arc<TipStamp>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BrushKindDto {
    Brush,
    Eraser,
    Dodge,
    Burn,
    Sponge,
    Smudge,
}

impl From<BrushKindDto> for BrushToolKind {
    fn from(k: BrushKindDto) -> Self {
        match k {
            BrushKindDto::Brush => Self::Brush,
            BrushKindDto::Eraser => Self::Eraser,
            BrushKindDto::Dodge => Self::Dodge,
            BrushKindDto::Burn => Self::Burn,
            BrushKindDto::Sponge => Self::Sponge,
            BrushKindDto::Smudge => Self::Smudge,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BrushTipDto {
    Round,
    Hard,
    Soft,
    /// The tip loaded with `brush_import_tip`.
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BrushColorDto {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BrushSettingsDto {
    pub kind: BrushKindDto,
    pub tip: BrushTipDto,
    /// Diameter in world units.
    pub size: f64,
    /// `0..=1`.
    pub hardness: f64,
    /// `0..=1`.
    pub opacity: f64,
    /// `0..=1`.
    pub flow: f64,
    /// Distance between stamps as a fraction of the size.
    pub spacing: f64,
    /// Random offset of each stamp as a fraction of the size.
    pub scatter: f64,
    /// Base tip angle in degrees.
    pub angle: f64,
    /// Random angle per stamp, `0..=180` degrees.
    pub angle_jitter: f64,
    pub color: BrushColorDto,
    /// Sponge: saturate when true, desaturate when false.
    pub saturate: bool,
    pub pressure_size: bool,
    pub pressure_opacity: bool,
    pub pressure_flow: bool,
    /// Factor at zero pressure for the properties that follow pressure, `0..=1`.
    pub pressure_min: f64,
    /// Response curve exponent: 1 is linear, above 1 needs more pressure.
    pub pressure_gamma: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BrushPhaseDto {
    Down,
    Move,
    Up,
}

/// A pointer event in screen pixels. `pressure` is `null` for a device without pressure.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BrushEventDto {
    pub phase: BrushPhaseDto,
    pub x: f64,
    pub y: f64,
    pub pressure: Option<f64>,
}

/// What a finished stroke changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BrushResultDto {
    pub node: NodeIdDto,
    /// Tiles of the layer that changed. Always 0 for a mask.
    pub tiles_changed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BrushTipInfoDto {
    pub width: u32,
    pub height: u32,
}

fn num(v: f64, what: &str) -> Result<f32> {
    if v.is_finite() {
        Ok(v as f32)
    } else {
        Err(BridgeError::invalid(format!("{what} must be a number")))
    }
}

fn response(on: bool, s: &BrushSettingsDto) -> Result<PressureResponse> {
    if !on {
        return Ok(PressureResponse::FIXED);
    }
    Ok(PressureResponse::new(PressureCurve::Power(num(s.pressure_gamma, "the pressure curve")?), num(s.pressure_min, "the pressure minimum")?))
}

fn world_transform(g: &lamina_scene::SceneGraph, id: NodeId) -> Option<Affine> {
    let mut t = Affine::IDENTITY;
    let mut cur = Some(id);
    while let Some(c) = cur {
        let n = g.get(c)?;
        t = n.transform * t;
        cur = n.parent;
    }
    Some(t)
}

/// Inverse of a layer-to-world transform and its uniform scale.
fn inverse_with_scale(to_world: Affine) -> Result<(Affine, f64)> {
    let scale = to_world.determinant().abs().sqrt();
    if !(scale.is_finite() && scale > 1e-9) {
        return Err(BridgeError::invalid("the layer has a degenerate transform"));
    }
    Ok((to_world.inverse(), scale))
}

impl AppCore {
    /// Loads a PNG as the custom brush tip (Req 31.3). Dark pixels paint.
    pub fn brush_import_tip(&mut self, path: &str) -> Result<BrushTipInfoDto> {
        let bytes = std::fs::read(path).map_err(|e| BridgeError::new(ErrorCode::File, format!("could not read {path}: {e}")))?;
        let tip = PngGrayscaleImporter.import(&bytes).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let info = BrushTipInfoDto { width: tip.width(), height: tip.height() };
        self.brush.tip = Some(Arc::new(tip));
        Ok(info)
    }

    /// Sets the brush used by the next strokes. With `mask`, strokes paint the raster mask of
    /// that node toward `mask_value` (255 reveals, 0 hides) instead of the layer. An unfinished
    /// stroke is dropped when the tool changes.
    pub fn brush_configure(&mut self, settings: BrushSettingsDto, mask: Option<NodeIdDto>, mask_value: u8) -> Result<()> {
        // Validate now so a bad setting is reported when it is set, not at the end of a stroke.
        self.brush_params(&settings, settings.kind.into(), 1.0, false)?;
        let kind: BrushToolKind = settings.kind.into();
        if self.brush.tool.kind() != kind {
            self.brush.tool.set_kind(kind);
        }
        self.brush.mask = mask.map(|n| (node_id_in(n), mask_value));
        self.brush.settings = Some(settings);
        Ok(())
    }

    /// Feeds one pointer event. Returns the result when the stroke finished and was painted.
    pub fn brush_event(&mut self, ev: &BrushEventDto) -> Result<Option<BrushResultDto>> {
        if !(ev.x.is_finite() && ev.y.is_finite()) {
            return Err(BridgeError::invalid("pointer positions must be finite"));
        }
        if self.brush.settings.is_none() {
            return Err(BridgeError::invalid("choose a brush before painting"));
        }
        let pos = self.viewport.to_world(Point::new(ev.x, ev.y));
        let mods = Modifiers::NONE;
        let event = match ev.phase {
            BrushPhaseDto::Down => InputEvent::Down { pos, mods },
            BrushPhaseDto::Move => InputEvent::Move { pos, mods },
            BrushPhaseDto::Up => InputEvent::Up { pos, mods },
        };
        // A device without pressure reports none (or a non-finite value): constant pressure 1.
        let pressure = ev.pressure.filter(|p| p.is_finite()).map_or(1.0, |p| p.clamp(0.0, 1.0) as f32);
        match self.brush.tool.pressure_event(PressureEvent::new(event, pressure)) {
            Some(g) => self.brush_paint(&g).map(Some),
            None => Ok(None),
        }
    }

    /// Drops an unfinished stroke.
    pub fn brush_cancel(&mut self) {
        self.brush.tool.cancel();
    }

    fn brush_params(&self, s: &BrushSettingsDto, kind: BrushToolKind, scale: f64, alpha_lock: bool) -> Result<BrushParams> {
        let kind = match kind {
            BrushToolKind::Brush => BrushKind::Paint { color: [s.color.r, s.color.g, s.color.b] },
            BrushToolKind::Eraser => BrushKind::Eraser,
            BrushToolKind::Dodge => BrushKind::Dodge,
            BrushToolKind::Burn => BrushKind::Burn,
            BrushToolKind::Sponge => BrushKind::Sponge { saturate: s.saturate },
            BrushToolKind::Smudge => BrushKind::Smudge,
        };
        let tip = match s.tip {
            BrushTipDto::Round => Tip::Round,
            BrushTipDto::Hard => Tip::Hard,
            BrushTipDto::Soft => Tip::Soft,
            BrushTipDto::Custom => Tip::Custom(
                self.brush.tip.clone().ok_or_else(|| BridgeError::invalid("import a custom tip first"))?,
            ),
        };
        Ok(BrushParams {
            kind,
            tip,
            size: num(s.size / scale, "the size")?,
            hardness: num(s.hardness, "the hardness")?,
            opacity: num(s.opacity, "the opacity")?,
            flow: num(s.flow, "the flow")?,
            spacing: num(s.spacing, "the spacing")?,
            scatter: num(s.scatter, "the scatter")?,
            angle: num(s.angle, "the angle")?,
            angle_jitter: num(s.angle_jitter, "the angle jitter")?,
            size_response: response(s.pressure_size, s)?,
            opacity_response: response(s.pressure_opacity, s)?,
            flow_response: response(s.pressure_flow, s)?,
            alpha_lock,
        })
    }

    fn brush_paint(&mut self, g: &BrushGesture) -> Result<BrushResultDto> {
        let settings = self.brush.settings.clone().ok_or_else(|| BridgeError::invalid("choose a brush before painting"))?;
        match self.brush.mask {
            Some((node, value)) => self.brush_paint_mask(node, value, &settings, g),
            None => self.brush_paint_layer(&settings, g),
        }
    }

    fn brush_paint_mask(&mut self, node: NodeId, value: u8, s: &BrushSettingsDto, g: &BrushGesture) -> Result<BrushResultDto> {
        let to_world = world_transform(&self.doc.graph, node).ok_or_else(|| BridgeError::invalid("no such node"))?;
        let (inv, scale) = inverse_with_scale(to_world)?;
        let params = self.brush_params(s, g.kind, scale, false)?;
        let mut mask = self.load_mask(&self.raster_mask_blob(node)?)?;
        let pts = layer_points(g, inv);
        paint_mask_stroke(&mut mask, &pts, &params, value, g.seed).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let blob = self.store_mask(&mask)?;
        self.run_mask_edit(Box::new(paint_mask(node, blob)))?;
        Ok(BrushResultDto { node: node_id_out(node)?, tiles_changed: 0 })
    }

    fn brush_paint_layer(&mut self, s: &BrushSettingsDto, g: &BrushGesture) -> Result<BrushResultDto> {
        let graph = &self.doc.graph;
        let is_raster = |id: NodeId| matches!(graph.get(id).map(|n| &n.kind), Some(NodeKind::RasterLayer { .. }));
        let id = self
            .current_selection()
            .into_iter()
            .find(|&i| is_raster(i))
            .or_else(|| graph.iter().find(|n| matches!(n.kind, NodeKind::RasterLayer { .. })).map(|n| n.id))
            .ok_or_else(|| BridgeError::invalid("painting needs a raster layer; import an image first"))?;
        let Some(NodeKind::RasterLayer { image, tiles, alpha_lock }) = graph.get(id).map(|n| &n.kind) else {
            return Err(BridgeError::internal("the target is not a raster layer"));
        };
        let (image, w, h, alpha_lock) = (image.clone(), tiles.width, tiles.height, *alpha_lock);
        let (inv, scale) = inverse_with_scale(world_transform(graph, id).unwrap_or(Affine::IDENTITY))?;
        let params = self.brush_params(s, g.kind, scale, alpha_lock)?;

        let before = self.raster_pixels(&image.0, w, h)?;
        let mut after = before.clone();
        let pts = layer_points(g, inv);
        let rect = paint_rgba(&mut after, w, h, &pts, &params, g.seed).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let result = |n: u32| -> Result<BrushResultDto> { Ok(BrushResultDto { node: node_id_out(id)?, tiles_changed: n }) };
        let Some((rx, ry, rw, rh)) = rect else { return result(0) };

        if let Some(sel) = self.active_selection().filter(|sel| sel.width() == w && sel.height() == h) {
            limit_to_selection(&before, &mut after, w, (rx, ry, rw, rh), sel.data());
        }

        let before_img = RasterImage::from_rgba(w, h, before).map_err(|e| BridgeError::internal(e.to_string()))?;
        let after_img = RasterImage::from_rgba(w, h, after).map_err(|e| BridgeError::internal(e.to_string()))?;
        let deltas = changed_tiles(&before_img, &after_img, (rx, ry, rw, rh));
        if deltas.is_empty() {
            return result(0);
        }

        let new_id = image_id(&after_img);
        let tiled = TiledImage::new(after_img);
        let blob = {
            let mut shared = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
            let (store, sizes) = shared.tiles_mut();
            let blob = store.put_blob(BRUSH_IMAGE_CODEC, new_id.as_bytes())?;
            for key in tiled.tile_keys() {
                if let Some(tile) = tiled.tile(key) {
                    store.put_tile(&blob.0, key, tile.rgba()).map_err(|e| BridgeError::new(ErrorCode::File, e.to_string()))?;
                }
            }
            sizes.insert(blob.0.clone(), (w, h));
            blob
        };
        let count = deltas.len() as u32;
        let marker = self.marker();
        let run = self.doc.execute(Box::new(paint_stroke(id, BlobRef(image.0), blob, deltas)));
        self.after_edit(marker);
        run?;
        result(count)
    }
}

/// Stroke samples mapped from world units into layer pixels.
fn layer_points(g: &BrushGesture, inv: Affine) -> Vec<StrokePoint> {
    g.samples
        .iter()
        .map(|s| {
            let p = inv * s.pos;
            StrokePoint::new(p.x as f32, p.y as f32, s.pressure)
        })
        .collect()
}

/// Blends `after` back toward `before` where the selection is partial, inside `rect`.
fn limit_to_selection(before: &[u8], after: &mut [u8], width: u32, rect: (u32, u32, u32, u32), sel: &[u8]) {
    let (rx, ry, rw, rh) = rect;
    for y in ry..ry + rh {
        for x in rx..rx + rw {
            let k = u32::from(sel[y as usize * width as usize + x as usize]);
            if k == 255 {
                continue;
            }
            let i = (y as usize * width as usize + x as usize) * 4;
            for c in 0..4 {
                let (b, a) = (i32::from(before[i + c]), i32::from(after[i + c]));
                after[i + c] = (b + ((a - b) * k as i32 + if a >= b { 127 } else { -127 }) / 255) as u8;
            }
        }
    }
}

/// Level-0 tiles inside `rect` whose pixels differ, with their pixels before and after.
fn changed_tiles(before: &RasterImage, after: &RasterImage, rect: (u32, u32, u32, u32)) -> Vec<TileDelta> {
    let (rx, ry, rw, rh) = rect;
    let mut out = Vec::new();
    for ty in ry / TILE_SIZE..=(ry + rh - 1) / TILE_SIZE {
        for tx in rx / TILE_SIZE..=(rx + rw - 1) / TILE_SIZE {
            let (x, y) = (tx * TILE_SIZE, ty * TILE_SIZE);
            let (w, h) = (TILE_SIZE.min(before.width() - x), TILE_SIZE.min(before.height() - y));
            let (Ok(b), Ok(a)) = (before.crop(x, y, w, h), after.crop(x, y, w, h)) else { continue };
            if a != b {
                out.push(TileDelta { x: tx, y: ty, before: b.into_rgba(), after: a.into_rgba() });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    use lamina_scene::NodeKind;

    fn png(name: &str, w: u32, h: u32, px: impl Fn(u32, u32) -> [u8; 4]) -> std::path::PathBuf {
        let data: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| px(x, y)).collect();
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(&data, w, h, ExtendedColorType::Rgba8).unwrap();
        let p = std::env::temp_dir().join(format!("lamina-app-brush-{}-{name}.png", std::process::id()));
        std::fs::write(&p, out).unwrap();
        p
    }

    fn settings(kind: BrushKindDto) -> BrushSettingsDto {
        BrushSettingsDto {
            kind,
            tip: BrushTipDto::Hard,
            size: 10.0,
            hardness: 1.0,
            opacity: 1.0,
            flow: 1.0,
            spacing: 0.25,
            scatter: 0.0,
            angle: 0.0,
            angle_jitter: 0.0,
            color: BrushColorDto { r: 255, g: 0, b: 0 },
            saturate: true,
            pressure_size: false,
            pressure_opacity: false,
            pressure_flow: false,
            pressure_min: 0.0,
            pressure_gamma: 1.0,
        }
    }

    fn stroke(c: &mut AppCore, from: (f64, f64), to: (f64, f64), pressure: Option<f64>) -> Option<BrushResultDto> {
        let mut at = |phase, p: (f64, f64)| {
            let s = c.viewport.to_screen(Point::new(p.0, p.1));
            c.brush_event(&BrushEventDto { phase, x: s.x, y: s.y, pressure }).unwrap()
        };
        at(BrushPhaseDto::Down, from);
        at(BrushPhaseDto::Move, ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0));
        at(BrushPhaseDto::Up, to)
    }

    fn layer(c: &AppCore) -> (NodeId, String) {
        c.doc
            .graph
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::RasterLayer { image, .. } => Some((n.id, image.0.clone())),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn a_stroke_is_one_undo_step_that_restores_the_pixels_exactly() {
        let p = png("undo", 300, 40, |_, _| [255, 255, 255, 255]);
        let mut c = AppCore::new();
        c.import_image(p.to_str().unwrap()).unwrap();
        let (id, image) = layer(&c);
        let before = c.raster_pixels(&image, 300, 40).unwrap();
        c.brush_configure(settings(BrushKindDto::Brush), None, 255).unwrap();
        let steps = c.doc.history.done().len();
        let r = stroke(&mut c, (20.0, 20.0), (280.0, 20.0), None).unwrap();
        assert_eq!(r.tiles_changed, 2); // the stroke crosses the tile boundary at x = 256
        assert_eq!(c.doc.history.done().len(), steps + 1);
        let (_, painted) = layer(&c);
        let after = c.raster_pixels(&painted, 300, 40).unwrap();
        assert_eq!(&after[(20 * 300 + 150) * 4..][..4], &[255, 0, 0, 255]);
        assert_eq!(&after[..4], &[255, 255, 255, 255]);
        assert!(c.doc.undo().unwrap());
        let (_, restored) = layer(&c);
        assert_eq!(c.raster_pixels(&restored, 300, 40).unwrap(), before);
        assert!(c.doc.redo().unwrap());
        assert_eq!(layer(&c), (id, painted));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn alpha_lock_selection_and_errors_are_honoured() {
        let p = png("lock", 60, 20, |x, _| [0, 0, 0, if x < 30 { 255 } else { 0 }]);
        let mut c = AppCore::new();
        c.import_image(p.to_str().unwrap()).unwrap();
        let (id, _) = layer(&c);
        // Lock the layer's alpha by editing the node directly.
        if let Some(NodeKind::RasterLayer { alpha_lock, .. }) = c.doc.graph.get_mut(id).map(|n| &mut n.kind) {
            *alpha_lock = true;
        }
        assert!(c.brush_event(&BrushEventDto { phase: BrushPhaseDto::Down, x: 1.0, y: 1.0, pressure: None }).is_err());
        let mut s = settings(BrushKindDto::Brush);
        s.size = 20.0;
        c.brush_configure(s, None, 255).unwrap();
        stroke(&mut c, (20.0, 10.0), (50.0, 10.0), Some(0.8)).unwrap();
        let (_, painted) = layer(&c);
        let px = c.raster_pixels(&painted, 60, 20).unwrap();
        assert!(px.chunks(4).enumerate().all(|(i, q)| q[3] == if i % 60 < 30 { 255 } else { 0 }));
        assert_eq!(&px[(10 * 60 + 25) * 4..][..4], &[255, 0, 0, 255]);

        let mut bad = settings(BrushKindDto::Brush);
        bad.tip = BrushTipDto::Custom;
        assert!(c.brush_configure(bad, None, 255).is_err());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn the_brush_paints_a_selected_mask_and_leaves_the_layer() {
        let p = png("mask", 60, 20, |_, _| [10, 20, 30, 255]);
        let mut c = AppCore::new();
        let node = c.import_image(p.to_str().unwrap()).unwrap();
        let (_, image) = layer(&c);
        let pixels = c.raster_pixels(&image, 60, 20).unwrap();
        c.mask_add(node, false, false).unwrap();
        c.brush_configure(settings(BrushKindDto::Brush), Some(node), 0).unwrap();
        let steps = c.doc.history.done().len();
        stroke(&mut c, (10.0, 10.0), (40.0, 10.0), None).unwrap();
        assert_eq!(c.doc.history.done().len(), steps + 1);
        let m = c.load_mask(&c.raster_mask_blob(node_id_in(node)).unwrap()).unwrap();
        assert_eq!((m.get(25, 10), m.get(55, 10)), (0, 255));
        let (_, still) = layer(&c);
        assert_eq!(c.raster_pixels(&still, 60, 20).unwrap(), pixels);
        c.doc.undo().unwrap();
        let m = c.load_mask(&c.raster_mask_blob(node_id_in(node)).unwrap()).unwrap();
        assert_eq!(m.get(25, 10), 255);
        let _ = std::fs::remove_file(p);
    }
}
