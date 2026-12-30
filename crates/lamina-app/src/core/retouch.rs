//! Retouching bridge (Req 32): Clone Stamp, Healing Brush, Spot Healing, Liquify, Puppet Warp,
//! Mesh Transform, Perspective Crop and the Inpainting hook.
//!
//! The target is the selected raster layer, else the first raster layer. The UI sends points in
//! world units; they are mapped into the layer's pixel space here. Each operation reads the
//! layer pixels, runs the pure function from `lamina_raster::retouch`, writes the result as new
//! tiles and records one `RetouchEdit` command (one undo step). The active pixel selection, when
//! it matches the layer, limits where an edit lands.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::sync::Arc;

use lamina_doc::retouch_cmd::{retouch_edit, ChangedTile};
use lamina_raster::retouch::{
    clone_stamp, extend_canvas, healing_brush, liquify_stroke, mesh_transform, perspective_crop, puppet_warp, spot_heal,
    BrushStroke, DisplacementGrid, InpaintRegistry, Inpainter, LiquifyMode, Pin, RetouchError, INPAINT_HINT,
};
use lamina_raster::{enforce_alpha_lock, image_id, RasterImage, Selection, TileStore, TiledImage, TILE_SIZE};
use lamina_raster::perspective::MeshWarp;
use lamina_scene::kurbo::{Affine, Point};
use lamina_scene::{BlobRef, NodeId, NodeKind, TileMeta};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};
use crate::warpgrid::PointDto;

type Result<T> = std::result::Result<T, BridgeError>;

/// Codec label of the small blob that names an edited image.
const RETOUCH_IMAGE_CODEC: &str = "raster/retouch";

#[derive(Default)]
pub(crate) struct RetouchState {
    inpaint: InpaintRegistry,
    liquify: Option<LiquifySession>,
}

/// A Liquify session keeps the original pixels and the displacement grid, so Reconstruct can
/// fade the warp back and every stroke is rendered from the original.
struct LiquifySession {
    node: NodeId,
    /// Image id the layer has after the last stroke. A different id (undo, other edit) ends the session.
    image: String,
    original: RasterImage,
    grid: DisplacementGrid,
}

/// Brush tools that copy pixels from a source point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum RetouchToolDto {
    CloneStamp,
    HealingBrush,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LiquifyModeDto {
    Push,
    Twirl,
    Pinch,
    Bloat,
    Reconstruct,
}

impl From<LiquifyModeDto> for LiquifyMode {
    fn from(m: LiquifyModeDto) -> Self {
        match m {
            LiquifyModeDto::Push => Self::Push,
            LiquifyModeDto::Twirl => Self::Twirl,
            LiquifyModeDto::Pinch => Self::Pinch,
            LiquifyModeDto::Bloat => Self::Bloat,
            LiquifyModeDto::Reconstruct => Self::Reconstruct,
        }
    }
}

/// One Clone Stamp or Healing stroke, in world units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RetouchStrokeDto {
    pub points: Vec<PointDto>,
    /// The source point that corresponds to the first stroke point (set with Alt-click).
    pub source: PointDto,
    pub radius: f64,
    pub hardness: f64,
    pub opacity: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PinDto {
    pub from: PointDto,
    pub to: PointDto,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RetouchResultDto {
    pub node: NodeIdDto,
    /// Pixel size of the layer after the edit.
    pub width: u32,
    pub height: u32,
}

/// The layer the retouch tools work on, with its corners in world units (TL, TR, BR, BL).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RetouchTargetDto {
    pub node: NodeIdDto,
    pub width: u32,
    pub height: u32,
    pub corners: Vec<PointDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InpaintStatusDto {
    pub available: bool,
    pub provider: Option<String>,
    pub providers: Vec<String>,
    /// How to configure a provider. Shown when `available` is false.
    pub hint: String,
}

struct Target {
    id: NodeId,
    image: String,
    width: u32,
    height: u32,
    to_world: Affine,
    alpha_lock: bool,
}

fn r_err(e: RetouchError) -> BridgeError {
    BridgeError::invalid(e.0)
}

fn point(p: Affine, x: f64, y: f64) -> (f64, f64) {
    let q = p * Point::new(x, y);
    (q.x, q.y)
}

impl Target {
    /// Maps world points into layer pixels.
    fn inverse(&self) -> Result<(Affine, f64)> {
        let scale = self.to_world.determinant().abs().sqrt();
        if !(scale.is_finite() && scale > 1e-9) {
            return Err(BridgeError::invalid("the layer has a degenerate transform"));
        }
        Ok((self.to_world.inverse(), scale))
    }
}

impl AppCore {
    /// Makes an inpainting provider available (called at startup by whoever embeds a local model).
    pub fn register_inpainter(&mut self, provider: Arc<dyn Inpainter>) {
        self.retouch.inpaint.register(provider);
    }

    /// Chooses the active inpainting provider by name. Returns false when it is not registered.
    pub fn set_inpainter(&mut self, name: &str) -> bool {
        self.retouch.inpaint.set_active(name)
    }

    /// Whether inpainting can run, and how to enable it when it cannot (Req 32.5).
    pub fn inpaint_status(&self) -> InpaintStatusDto {
        let r = &self.retouch.inpaint;
        InpaintStatusDto {
            available: r.is_available(),
            provider: r.active_name().map(str::to_string),
            providers: r.provider_names(),
            hint: INPAINT_HINT.to_string(),
        }
    }

    fn retouch_world(&self, id: NodeId) -> Option<Affine> {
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

    fn retouch_target(&self) -> Result<Target> {
        let g = &self.doc.graph;
        let is_raster = |id: NodeId| matches!(g.get(id).map(|n| &n.kind), Some(NodeKind::RasterLayer { .. }));
        let id = self
            .current_selection()
            .into_iter()
            .find(|&i| is_raster(i))
            .or_else(|| g.iter().find(|n| matches!(n.kind, NodeKind::RasterLayer { .. })).map(|n| n.id))
            .ok_or_else(|| BridgeError::invalid("retouching needs a raster layer; import an image first"))?;
        let Some(NodeKind::RasterLayer { image, tiles, alpha_lock }) = g.get(id).map(|n| &n.kind) else {
            return Err(BridgeError::internal("the target is not a raster layer"));
        };
        let to_world = self.retouch_world(id).unwrap_or(Affine::IDENTITY);
        Ok(Target { id, image: image.0.clone(), width: tiles.width, height: tiles.height, to_world, alpha_lock: *alpha_lock })
    }

    fn retouch_image(&self, t: &Target) -> Result<RasterImage> {
        let px = self.raster_pixels(&t.image, t.width, t.height)?;
        RasterImage::from_rgba(t.width, t.height, px).map_err(|e| BridgeError::new(ErrorCode::File, e.to_string()))
    }

    fn retouch_selection(&self, t: &Target) -> Option<Selection> {
        self.active_selection().filter(|s| s.width() == t.width && s.height() == t.height).cloned()
    }

    /// Writes `after` as new tiles and records one `RetouchEdit`. Returns the new image id, or
    /// `None` when nothing changed.
    fn retouch_commit(
        &mut self,
        t: &Target,
        label: &str,
        before: &RasterImage,
        mut after: RasterImage,
        shift: (u32, u32),
    ) -> Result<(RetouchResultDto, Option<String>)> {
        if t.alpha_lock && after.width() == before.width() && after.height() == before.height() {
            let (w, h) = (after.width(), after.height());
            let mut px = after.into_rgba();
            enforce_alpha_lock(before.rgba(), &mut px);
            after = RasterImage::from_rgba(w, h, px).map_err(|e| BridgeError::internal(e.to_string()))?;
        }
        let (w, h) = (after.width(), after.height());
        let result = RetouchResultDto { node: node_id_out(t.id)?, width: w, height: h };
        if (w, h) == (t.width, t.height) && after.rgba() == before.rgba() {
            return Ok((result, None));
        }
        let id = image_id(&after);
        let tiled = TiledImage::new(after);
        let (image, changed) = {
            let mut shared = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
            let (store, sizes) = shared.tiles_mut();
            let blob = store.put_blob(RETOUCH_IMAGE_CODEC, id.as_bytes())?;
            let same_size = (w, h) == (t.width, t.height);
            let mut changed = Vec::new();
            for key in tiled.tile_keys() {
                let Some(tile) = tiled.tile(key) else { continue };
                let hash = store.put_tile(&blob.0, key, tile.rgba()).map_err(|e| BridgeError::new(ErrorCode::File, e.to_string()))?;
                if key.level == 0 {
                    let old = if same_size { store.get_tile(&t.image, key).ok().flatten() } else { None };
                    if old.as_deref() != Some(tile.rgba()) {
                        changed.push(ChangedTile { x: key.x, y: key.y, tile: BlobRef(hash) });
                    }
                }
            }
            sizes.insert(blob.0.clone(), (w, h));
            (blob, changed)
        };
        let meta = TileMeta { width: w, height: h, tile_size: TILE_SIZE };
        let new_id = image.0.clone();
        let marker = self.marker();
        let run = self.doc.execute(Box::new(retouch_edit(t.id, label, image, meta, shift, changed)));
        self.after_edit(marker);
        run?;
        Ok((result, Some(new_id)))
    }

    /// The layer the tools will edit, with its corners in world units.
    pub fn retouch_target_info(&self) -> Result<RetouchTargetDto> {
        let t = self.retouch_target()?;
        let (w, h) = (f64::from(t.width), f64::from(t.height));
        let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]
            .iter()
            .map(|&(x, y)| {
                let p = point(t.to_world, x, y);
                PointDto { x: p.0, y: p.1 }
            })
            .collect();
        Ok(RetouchTargetDto { node: node_id_out(t.id)?, width: t.width, height: t.height, corners })
    }

    /// Clone Stamp or Healing Brush stroke.
    pub fn retouch_stroke(&mut self, tool: RetouchToolDto, s: &RetouchStrokeDto) -> Result<RetouchResultDto> {
        self.retouch.liquify = None;
        let t = self.retouch_target()?;
        let (inv, scale) = t.inverse()?;
        let img = self.retouch_image(&t)?;
        let sel = self.retouch_selection(&t);
        let points: Vec<(f64, f64)> = s.points.iter().map(|p| point(inv, p.x, p.y)).collect();
        let first = *points.first().ok_or_else(|| BridgeError::invalid("a stroke needs at least one point"))?;
        let src = point(inv, s.source.x, s.source.y);
        let offset = (src.0 - first.0, src.1 - first.1);
        let stroke = BrushStroke { points, radius: s.radius / scale, hardness: s.hardness, opacity: s.opacity };
        let (out, label) = match tool {
            RetouchToolDto::CloneStamp => (clone_stamp(&img, &stroke, offset, sel.as_ref()), "Clone Stamp"),
            RetouchToolDto::HealingBrush => (healing_brush(&img, &stroke, offset, sel.as_ref()), "Healing Brush"),
        };
        Ok(self.retouch_commit(&t, label, &img, out.map_err(r_err)?, (0, 0))?.0)
    }

    /// Spot Healing at a world point; the source is found automatically.
    pub fn retouch_spot_heal(&mut self, at: PointDto, radius: f64) -> Result<RetouchResultDto> {
        self.retouch.liquify = None;
        let t = self.retouch_target()?;
        let (inv, scale) = t.inverse()?;
        let img = self.retouch_image(&t)?;
        let sel = self.retouch_selection(&t);
        let out = spot_heal(&img, point(inv, at.x, at.y), radius / scale, sel.as_ref()).map_err(r_err)?;
        Ok(self.retouch_commit(&t, "Spot Healing", &img, out, (0, 0))?.0)
    }

    /// One Liquify stroke. Strokes on the same layer share a displacement grid until
    /// [`retouch_liquify_end`](Self::retouch_liquify_end) or any other edit.
    pub fn retouch_liquify(&mut self, mode: LiquifyModeDto, points: &[PointDto], radius: f64, strength: f64) -> Result<RetouchResultDto> {
        let t = self.retouch_target()?;
        let (inv, scale) = t.inverse()?;
        let sel = self.retouch_selection(&t);
        let reuse = self.retouch.liquify.as_ref().is_some_and(|s| s.node == t.id && s.image == t.image);
        if !reuse {
            let original = self.retouch_image(&t)?;
            let grid = DisplacementGrid::for_image(t.width, t.height).map_err(r_err)?;
            self.retouch.liquify = Some(LiquifySession { node: t.id, image: t.image.clone(), original, grid });
        }
        let pts: Vec<(f64, f64)> = points.iter().map(|p| point(inv, p.x, p.y)).collect();
        let Some(session) = self.retouch.liquify.as_mut() else { return Err(BridgeError::internal("no liquify session")) };
        // Work on a copy so a rejected stroke leaves the session as it was.
        let mut grid = session.grid.clone();
        liquify_stroke(&mut grid, mode.into(), &pts, radius / scale, strength).map_err(r_err)?;
        let warped = grid.apply(&session.original).map_err(r_err)?;
        let before = self.retouch_image(&t)?;
        let out = match &sel {
            Some(s) => blend_selection(&before, warped, s).map_err(r_err)?,
            None => warped,
        };
        let (result, new_id) = self.retouch_commit(&t, "Liquify", &before, out, (0, 0))?;
        if let Some(s) = self.retouch.liquify.as_mut() {
            s.grid = grid;
            if let Some(id) = new_id {
                s.image = id;
            }
        }
        Ok(result)
    }

    /// Ends the Liquify session, so the next stroke starts from the current pixels.
    pub fn retouch_liquify_end(&mut self) {
        self.retouch.liquify = None;
    }

    /// Puppet Warp from pin moves (world units).
    pub fn retouch_puppet_warp(&mut self, pins: &[PinDto]) -> Result<RetouchResultDto> {
        self.retouch.liquify = None;
        let t = self.retouch_target()?;
        let (inv, _) = t.inverse()?;
        let img = self.retouch_image(&t)?;
        let sel = self.retouch_selection(&t);
        let pins: Vec<Pin> = pins.iter().map(|p| Pin { from: point(inv, p.from.x, p.from.y), to: point(inv, p.to.x, p.to.y) }).collect();
        let out = puppet_warp(&img, &pins, sel.as_ref()).map_err(r_err)?;
        Ok(self.retouch_commit(&t, "Puppet Warp", &img, out, (0, 0))?.0)
    }

    /// Mesh Transform. `points` is the destination of a `(cols + 1) x (rows + 1)` grid laid over
    /// the layer, row by row, in world units.
    pub fn retouch_mesh_transform(&mut self, cols: u32, rows: u32, points: &[PointDto]) -> Result<RetouchResultDto> {
        self.retouch.liquify = None;
        let t = self.retouch_target()?;
        let (inv, _) = t.inverse()?;
        let img = self.retouch_image(&t)?;
        let sel = self.retouch_selection(&t);
        let mesh = MeshWarp { cols, rows, points: points.iter().map(|p| point(inv, p.x, p.y)).collect() };
        let out = mesh_transform(&img, &mesh, sel.as_ref()).map_err(r_err)?;
        Ok(self.retouch_commit(&t, "Mesh Transform", &img, out, (0, 0))?.0)
    }

    /// Perspective Crop: rectifies the quad (TL, TR, BR, BL, world units) into the layer.
    pub fn retouch_perspective_crop(&mut self, quad: &[PointDto]) -> Result<RetouchResultDto> {
        self.retouch.liquify = None;
        let t = self.retouch_target()?;
        let (inv, _) = t.inverse()?;
        let img = self.retouch_image(&t)?;
        let q: Vec<(f64, f64)> = quad.iter().map(|p| point(inv, p.x, p.y)).collect();
        let q: [(f64, f64); 4] = q.try_into().map_err(|_| BridgeError::invalid("a perspective crop needs exactly four corners"))?;
        let out = perspective_crop(&img, q).map_err(r_err)?;
        Ok(self.retouch_commit(&t, "Perspective Crop", &img, out, (0, 0))?.0)
    }

    fn require_inpainter(&self) -> Result<()> {
        if self.retouch.inpaint.is_available() {
            Ok(())
        } else {
            Err(BridgeError::invalid(INPAINT_HINT))
        }
    }

    /// Object removal: fills the active selection with the Inpainting provider (Req 32.4).
    pub fn inpaint_remove(&mut self) -> Result<RetouchResultDto> {
        self.require_inpainter()?;
        self.retouch.liquify = None;
        let t = self.retouch_target()?;
        let img = self.retouch_image(&t)?;
        let sel = self
            .retouch_selection(&t)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BridgeError::invalid("select the object to remove first"))?;
        let out = self.retouch.inpaint.fill(&img, &sel).map_err(|e| BridgeError::invalid(e.to_string()))?;
        Ok(self.retouch_commit(&t, "Remove Object", &img, out, (0, 0))?.0)
    }

    /// Canvas extension: grows the layer by the margins (pixels) and has the provider fill the new area.
    pub fn inpaint_extend(&mut self, left: u32, top: u32, right: u32, bottom: u32) -> Result<RetouchResultDto> {
        self.require_inpainter()?;
        self.retouch.liquify = None;
        let t = self.retouch_target()?;
        let img = self.retouch_image(&t)?;
        let (big, mask) = extend_canvas(&img, left, top, right, bottom).map_err(r_err)?;
        let out = self.retouch.inpaint.fill(&big, &mask).map_err(|e| BridgeError::invalid(e.to_string()))?;
        Ok(self.retouch_commit(&t, "Extend Canvas", &img, out, (left, top))?.0)
    }
}

/// Keeps `before` where the selection is empty and `edited` where it is full.
fn blend_selection(before: &RasterImage, edited: RasterImage, sel: &Selection) -> std::result::Result<RasterImage, RetouchError> {
    let (w, h) = (before.width(), before.height());
    let mut out = edited.into_rgba();
    for y in 0..h {
        for x in 0..w {
            let s = u32::from(sel.get(x, y));
            if s == 255 {
                continue;
            }
            let (b, i) = (before.pixel(x, y), (y as usize * w as usize + x as usize) * 4);
            for k in 0..4 {
                let e = u32::from(out[i + k]);
                out[i + k] = ((u32::from(b[k]) * (255 - s) + e * s + 127) / 255) as u8;
            }
        }
    }
    RasterImage::from_rgba(w, h, out).map_err(|e| RetouchError(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    use lamina_raster::retouch::InpaintError;

    fn layer_core(name: &str) -> (AppCore, std::path::PathBuf) {
        let (w, h) = (64u32, 48u32);
        let px: Vec<u8> = (0..w * h).flat_map(|i| if i % w < 32 { [200, 30, 30, 255] } else { [30, 30, 200, 255] }).collect();
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(&px, w, h, ExtendedColorType::Rgba8).unwrap();
        let p = std::env::temp_dir().join(format!("lamina-app-retouch-{}-{name}.png", std::process::id()));
        std::fs::write(&p, out).unwrap();
        let mut c = AppCore::new();
        c.import_image(p.to_str().unwrap()).unwrap();
        (c, p)
    }

    fn image_of(c: &AppCore) -> RasterImage {
        let t = c.retouch_target().unwrap();
        c.retouch_image(&t).unwrap()
    }

    fn pt(x: f64, y: f64) -> PointDto {
        PointDto { x, y }
    }

    struct Gray;
    impl Inpainter for Gray {
        fn name(&self) -> &str {
            "gray"
        }
        fn fill(&self, image: &RasterImage, _mask: &Selection) -> std::result::Result<RasterImage, InpaintError> {
            RasterImage::from_rgba(image.width(), image.height(), vec![128; image.rgba().len()]).map_err(|e| InpaintError::Failed(e.to_string()))
        }
    }

    #[test]
    fn clone_is_one_undoable_command_that_changes_only_the_brushed_pixels() {
        let (mut c, p) = layer_core("clone");
        let before = image_of(&c);
        let done = c.doc.history.done().len();
        let stroke = RetouchStrokeDto { points: vec![pt(10.0, 10.0)], source: pt(50.0, 10.0), radius: 3.0, hardness: 1.0, opacity: 1.0 };
        let r = c.retouch_stroke(RetouchToolDto::CloneStamp, &stroke).unwrap();
        assert_eq!((r.width, r.height), (64, 48));
        assert_eq!(c.doc.history.done().len(), done + 1);
        let after = image_of(&c);
        // The layer is scaled by 1 (fits the artboard), so world and layer pixels agree.
        assert_eq!(after.pixel(10, 10), [30, 30, 200, 255]);
        assert_eq!(after.pixel(40, 40), before.pixel(40, 40));
        c.doc.undo().unwrap();
        assert_eq!(image_of(&c), before);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn perspective_crop_and_liquify_session() {
        let (mut c, p) = layer_core("crop");
        let quad = [pt(16.0, 0.0), pt(48.0, 0.0), pt(48.0, 24.0), pt(16.0, 24.0)];
        let r = c.retouch_perspective_crop(&quad).unwrap();
        assert_eq!((r.width, r.height), (32, 24));
        assert_eq!(image_of(&c).pixel(5, 5), [200, 30, 30, 255]);
        c.retouch_liquify(LiquifyModeDto::Push, &[pt(5.0, 12.0), pt(25.0, 12.0)], 8.0, 1.0).unwrap();
        let pushed = image_of(&c);
        c.retouch_liquify(LiquifyModeDto::Reconstruct, &[pt(15.0, 12.0)], 30.0, 1.0).unwrap();
        assert_ne!(image_of(&c), pushed);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn inpainting_is_disabled_until_a_provider_is_registered() {
        let (mut c, p) = layer_core("inpaint");
        let s = c.inpaint_status();
        assert!(!s.available && s.hint.contains("register_inpainter"));
        let e = c.inpaint_extend(8, 0, 0, 0).unwrap_err();
        assert!(e.message.contains("no provider"));
        c.register_inpainter(Arc::new(Gray));
        assert!(c.inpaint_status().available);
        assert!(c.inpaint_remove().is_err(), "needs a selection");
        let r = c.inpaint_extend(8, 4, 0, 0).unwrap();
        assert_eq!((r.width, r.height), (72, 52));
        let img = image_of(&c);
        assert_eq!(img.pixel(0, 0), [128, 128, 128, 128]);
        assert_eq!(img.pixel(8, 4), [200, 30, 30, 255]);
        let _ = std::fs::remove_file(p);
    }
}
