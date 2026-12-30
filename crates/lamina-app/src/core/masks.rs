//! Masks and the Channels panel bridge (Req 24, 25).
//!
//! Raster masks are 8-bit `lamina_raster::Mask` values kept as blobs in the shared store, so the
//! layer's own tiles are never touched. Each brush stroke or Refine Edge swaps the blob through
//! one `PaintMask` command (one undo step). Alpha channels belong to the open document and are
//! held in a `ChannelTable`. They are not part of the undo history. They are saved in the
//! document file as one `alpha_channels` entity, with their mask blobs in the blob store.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::masks::{attach_mask, paint_mask, AlphaChannelEntry, ChannelCommand, ChannelTable, DeleteChannel, SaveAlphaChannel};
use lamina_raster::{
    paint_mask_stroke, BrushParams, ChannelVisibility, Mask, RasterImage, RefineParams, Selection, StrokePoint, MASK_CODEC,
};
use lamina_scene::{BlobRef, MaskKind, MaskRef, NodeId, NodeKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;
use crate::events::BridgeEvent;
use crate::warpgrid::PointDto;

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest mask side accepted for groups, which have no pixel size of their own.
const MAX_SIDE: f64 = 16384.0;

#[derive(Default)]
pub(crate) struct MaskState {
    pub(super) channels: ChannelTable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum MaskKindDto {
    Raster,
    Vector,
}

/// The mask of one node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MaskInfoDto {
    pub node: NodeIdDto,
    pub kind: MaskKindDto,
    /// The clipping path of a vector mask.
    pub clip: Option<NodeIdDto>,
    pub inverted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ChannelKindDto {
    Red,
    Green,
    Blue,
    Cyan,
    Magenta,
    Yellow,
    Black,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ColorChannelDto {
    pub kind: ChannelKindDto,
    pub name: String,
    /// Whether the viewport shows it. CMYK channels are view-only and always shown.
    pub visible: bool,
}

/// One brush stroke on a raster mask: 255 reveals, 0 hides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct MaskStrokeDto {
    pub points: Vec<PointDto>,
    pub radius: f64,
    pub hardness: f64,
    pub value: u8,
    pub opacity: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AlphaChannelDto {
    pub id: NodeIdDto,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChannelsDto {
    pub color: Vec<ColorChannelDto>,
    pub alpha: Vec<AlphaChannelDto>,
}

fn mask_info(node: NodeId, m: &MaskRef) -> Result<MaskInfoDto> {
    let (kind, clip) = match &m.kind {
        MaskKind::Raster(_) => (MaskKindDto::Raster, None),
        MaskKind::Vector(c) => (MaskKindDto::Vector, Some(node_id_out(*c)?)),
    };
    Ok(MaskInfoDto { node: node_id_out(node)?, kind, clip, inverted: m.inverted })
}

fn to_id(id: u64) -> Result<NodeIdDto> {
    u32::try_from(id).map_err(|_| BridgeError::internal("channel id is out of range"))
}

impl AppCore {
    /// The mask of `node`, if it has one.
    pub fn mask_get(&self, node: NodeIdDto) -> Result<Option<MaskInfoDto>> {
        let id = node_id_in(node);
        let n = self.doc.graph.get(id).ok_or_else(|| BridgeError::invalid("no such node"))?;
        n.mask.as_ref().map(|m| mask_info(id, m)).transpose()
    }

    /// Pixel size a new mask on `node` needs.
    fn mask_size(&self, id: NodeId) -> Result<(u32, u32)> {
        let g = &self.doc.graph;
        match g.get(id).map(|n| &n.kind) {
            Some(NodeKind::RasterLayer { tiles, .. }) => Ok((tiles.width, tiles.height)),
            Some(NodeKind::Group) => {
                let size = g
                    .get(g.root())
                    .and_then(|r| r.children.first().copied())
                    .and_then(|a| match g.get(a).map(|n| &n.kind) {
                        Some(NodeKind::Artboard { size }) => Some(*size),
                        _ => None,
                    })
                    .ok_or_else(|| BridgeError::invalid("the document has no artboard"))?;
                // Bounded and finite, so the casts cannot overflow.
                let (w, h) = (size.width.ceil().clamp(1.0, MAX_SIDE) as u32, size.height.ceil().clamp(1.0, MAX_SIDE) as u32);
                Ok((w, h))
            }
            Some(_) => Err(BridgeError::invalid("a layer mask needs a raster layer or a group")),
            None => Err(BridgeError::invalid("no such node")),
        }
    }

    pub(super) fn store_mask(&self, m: &Mask) -> Result<BlobRef> {
        let g = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
        g.put_bytes(MASK_CODEC, &m.encode())
    }

    pub(super) fn load_mask(&self, blob: &BlobRef) -> Result<Mask> {
        let g = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
        g.get_bytes(blob)
            .and_then(|b| Mask::decode(&b))
            .ok_or_else(|| BridgeError::invalid("the mask data is missing or damaged"))
    }

    pub(super) fn raster_mask_blob(&self, id: NodeId) -> Result<BlobRef> {
        match self.doc.graph.get(id).ok_or_else(|| BridgeError::invalid("no such node"))?.mask.as_ref() {
            Some(MaskRef { kind: MaskKind::Raster(b), .. }) => Ok(b.clone()),
            _ => Err(BridgeError::invalid("the node has no raster mask")),
        }
    }

    pub(super) fn run_mask_edit(&mut self, cmd: Box<dyn lamina_doc::Command>) -> Result<()> {
        let before = self.marker();
        let result = self.doc.execute(cmd);
        self.after_edit(before);
        Ok(result?)
    }

    /// Adds a raster mask to a raster layer or group. It reveals everything, hides everything
    /// when `hide_all`, or starts from the active selection when `from_selection` and the
    /// selection matches the layer size.
    pub fn mask_add(&mut self, node: NodeIdDto, from_selection: bool, hide_all: bool) -> Result<MaskInfoDto> {
        let id = node_id_in(node);
        let (w, h) = self.mask_size(id)?;
        let selected = if from_selection {
            self.active_selection().filter(|s| s.width() == w && s.height() == h).map(|s| s.data().to_vec())
        } else {
            None
        };
        let mask = match selected {
            Some(data) => Mask::from_bytes(w, h, &data),
            None => Mask::new(w, h, if hide_all { 0 } else { 255 }),
        }
        .map_err(|e| BridgeError::invalid(e.to_string()))?;
        let blob = self.store_mask(&mask)?;
        let m = MaskRef { kind: MaskKind::Raster(blob), inverted: false };
        self.run_mask_edit(Box::new(attach_mask(id, Some(m.clone()))))?;
        mask_info(id, &m)
    }

    /// Uses a path as the clipping mask of `node`.
    pub fn mask_set_clip(&mut self, node: NodeIdDto, clip: NodeIdDto, inverted: bool) -> Result<MaskInfoDto> {
        let id = node_id_in(node);
        let m = MaskRef { kind: MaskKind::Vector(node_id_in(clip)), inverted };
        self.run_mask_edit(Box::new(attach_mask(id, Some(m.clone()))))?;
        mask_info(id, &m)
    }

    /// Removes the mask of `node`. The mask data stays in the store.
    pub fn mask_remove(&mut self, node: NodeIdDto) -> Result<()> {
        self.run_mask_edit(Box::new(attach_mask(node_id_in(node), None)))
    }

    /// Flips whether the mask hides or shows its area.
    pub fn mask_set_inverted(&mut self, node: NodeIdDto, inverted: bool) -> Result<MaskInfoDto> {
        let id = node_id_in(node);
        let mut m = self
            .doc
            .graph
            .get(id)
            .and_then(|n| n.mask.clone())
            .ok_or_else(|| BridgeError::invalid("the node has no mask"))?;
        m.inverted = inverted;
        self.run_mask_edit(Box::new(attach_mask(id, Some(m.clone()))))?;
        mask_info(id, &m)
    }

    /// Paints one brush stroke on the raster mask: `value` 255 reveals, 0 hides. Points are in
    /// mask pixels. The whole stroke is one undo step and the layer pixels are not changed.
    pub fn mask_paint(&mut self, node: NodeIdDto, stroke: &MaskStrokeDto) -> Result<()> {
        let MaskStrokeDto { points, radius, hardness, value, opacity } = stroke;
        let (radius, hardness, value, opacity) = (*radius, *hardness, *value, *opacity);
        if points.is_empty() || !(radius.is_finite() && radius > 0.0) {
            return Err(BridgeError::invalid("a stroke needs points and a positive radius"));
        }
        let id = node_id_in(node);
        let mut mask = self.load_mask(&self.raster_mask_blob(id)?)?;
        // The same stamps and coverage as the Brush Engine paints layers with (Req 31).
        let pts: Vec<StrokePoint> = points.iter().map(|p| StrokePoint::no_device(p.x as f32, p.y as f32)).collect();
        let params = BrushParams {
            size: (radius * 2.0) as f32,
            hardness: hardness as f32,
            opacity: opacity as f32,
            ..BrushParams::default()
        };
        paint_mask_stroke(&mut mask, &pts, &params, value, 0).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let blob = self.store_mask(&mask)?;
        self.run_mask_edit(Box::new(paint_mask(id, blob)))
    }

    /// Refine Edge: softens the mask edge by `feather` pixels. With `edge_detail` the layer
    /// pixels guide the filter so fine structures such as hair survive.
    pub fn mask_refine(&mut self, node: NodeIdDto, feather: f64, edge_detail: bool) -> Result<()> {
        if !(feather.is_finite() && feather >= 0.0) {
            return Err(BridgeError::invalid("the feather radius must be zero or more"));
        }
        let id = node_id_in(node);
        let mask = self.load_mask(&self.raster_mask_blob(id)?)?;
        let guide: Option<RasterImage> = match self.doc.graph.get(id).map(|n| &n.kind) {
            Some(NodeKind::RasterLayer { image, tiles, .. }) if edge_detail => {
                let px = self.raster_pixels(&image.0, tiles.width, tiles.height)?;
                RasterImage::from_rgba(tiles.width, tiles.height, px).ok()
            }
            _ => None,
        };
        let refined = mask.refine_edge(RefineParams { feather: feather as f32, edge_detail }, guide.as_ref());
        let blob = self.store_mask(&refined)?;
        self.run_mask_edit(Box::new(paint_mask(id, blob)))
    }

    // ----- channels -----------------------------------------------------------------------

    /// The channels the panel lists. The CMYK rows are included only when `cmyk` is set (the
    /// document is in CMYK).
    pub fn channels_get(&self, cmyk: bool) -> Result<ChannelsDto> {
        let vis = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?.visibility;
        let mut color = vec![
            ColorChannelDto { kind: ChannelKindDto::Red, name: "Red".into(), visible: vis.red },
            ColorChannelDto { kind: ChannelKindDto::Green, name: "Green".into(), visible: vis.green },
            ColorChannelDto { kind: ChannelKindDto::Blue, name: "Blue".into(), visible: vis.blue },
        ];
        if cmyk {
            for (kind, name) in [
                (ChannelKindDto::Cyan, "Cyan"),
                (ChannelKindDto::Magenta, "Magenta"),
                (ChannelKindDto::Yellow, "Yellow"),
                (ChannelKindDto::Black, "Black"),
            ] {
                color.push(ColorChannelDto { kind, name: name.into(), visible: true });
            }
        }
        let alpha = self
            .masks
            .channels
            .channels
            .iter()
            .map(|c| Ok(AlphaChannelDto { id: to_id(c.id)?, name: c.name.clone() }))
            .collect::<Result<Vec<_>>>()?;
        Ok(ChannelsDto { color, alpha })
    }

    /// Shows or hides one of the red, green and blue channels in the viewport (Req 25.4).
    pub fn channel_set_visible(&mut self, kind: ChannelKindDto, visible: bool) -> Result<ChannelsDto> {
        {
            let mut g = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
            let mut v: ChannelVisibility = g.visibility;
            match kind {
                ChannelKindDto::Red => v.red = visible,
                ChannelKindDto::Green => v.green = visible,
                ChannelKindDto::Blue => v.blue = visible,
                _ => return Err(BridgeError::invalid("only the red, green and blue channels can be toggled")),
            }
            g.visibility = v;
        }
        // A fresh tile source drops tiles cached with the old visibility.
        self.attach_raster_source();
        self.events.push(BridgeEvent::LayersChanged);
        self.channels_get(false)
    }

    /// Stores the active selection as an alpha channel (Req 25.2).
    pub fn channel_save_selection(&mut self, name: &str) -> Result<AlphaChannelDto> {
        let sel = self.active_selection().ok_or_else(|| BridgeError::invalid("there is no selection to save"))?;
        let mask = Mask::from_bytes(sel.width(), sel.height(), sel.data()).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let blob = self.store_mask(&mask)?;
        let mut cmd = SaveAlphaChannel::new(name, blob);
        cmd.apply(&mut self.masks.channels)?;
        self.set_dirty(true);
        let id = cmd.id().ok_or_else(|| BridgeError::internal("the channel has no id"))?;
        Ok(AlphaChannelDto { id: to_id(id)?, name: name.trim().to_owned() })
    }

    /// Makes an alpha channel the active selection, exactly as it was saved (Req 25.3).
    pub fn channel_load(&mut self, id: NodeIdDto) -> Result<()> {
        let entry: AlphaChannelEntry = self
            .masks
            .channels
            .get(u64::from(id))
            .cloned()
            .ok_or_else(|| BridgeError::invalid("no such channel"))?;
        let mask = self.load_mask(&entry.blob)?;
        let sel = Selection::from_mask(mask.width(), mask.height(), mask.to_bytes()).map_err(|e| BridgeError::invalid(e.to_string()))?;
        // The selection belongs to the layer whose size it matches, else to the artboard.
        let layer = self.doc.graph.iter().find_map(|n| match &n.kind {
            NodeKind::RasterLayer { tiles, .. } if tiles.width == mask.width() && tiles.height == mask.height() => Some(n.id),
            _ => None,
        });
        self.set_active_selection(layer, Some(sel));
        Ok(())
    }

    /// Deletes an alpha channel.
    pub fn channel_delete(&mut self, id: NodeIdDto) -> Result<()> {
        DeleteChannel::new(u64::from(id)).apply(&mut self.masks.channels)?;
        self.set_dirty(true);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};

    fn with_layer() -> (AppCore, NodeIdDto, std::path::PathBuf) {
        let px: Vec<u8> = (0..20u32).flat_map(|_| (0..40u32).flat_map(|x| if x < 20 { [200, 0, 0, 255] } else { [0, 0, 200, 255] })).collect();
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(&px, 40, 20, ExtendedColorType::Rgba8).unwrap();
        let p = {
            // A unique name per call: tests run in parallel and each removes its file.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::env::temp_dir().join(format!("lamina-app-masks-{}-{n}.png", std::process::id()))
        };
        std::fs::write(&p, out).unwrap();
        let mut c = AppCore::new();
        let id = c.import_image(p.to_str().unwrap()).unwrap();
        (c, id, p)
    }

    #[test]
    fn painting_a_mask_is_one_undo_step_and_leaves_pixels_alone() {
        let (mut c, id, p) = with_layer();
        let image = match &c.doc.graph.get(node_id_in(id)).unwrap().kind {
            NodeKind::RasterLayer { image, .. } => image.0.clone(),
            _ => unreachable!(),
        };
        let pixels = c.raster_pixels(&image, 40, 20).unwrap();
        let info = c.mask_add(id, false, false).unwrap();
        assert_eq!(info.kind, MaskKindDto::Raster);
        let steps = c.doc.history.done().len();
        c.mask_paint(id, &MaskStrokeDto { points: vec![PointDto { x: 5.0, y: 10.0 }, PointDto { x: 15.0, y: 10.0 }], radius: 3.0, hardness: 1.0, value: 0, opacity: 1.0 }).unwrap();
        assert_eq!(c.doc.history.done().len(), steps + 1);
        let m = c.load_mask(&c.raster_mask_blob(node_id_in(id)).unwrap()).unwrap();
        assert_eq!((m.get(10, 10), m.get(30, 10)), (0, 255));
        assert_eq!(c.raster_pixels(&image, 40, 20).unwrap(), pixels);
        c.mask_refine(id, 2.0, true).unwrap();
        c.doc.undo().unwrap();
        c.doc.undo().unwrap();
        let m = c.load_mask(&c.raster_mask_blob(node_id_in(id)).unwrap()).unwrap();
        assert_eq!(m.get(10, 10), 255);
        assert!(c.mask_paint(id, &MaskStrokeDto { points: vec![], radius: 3.0, hardness: 1.0, value: 0, opacity: 1.0 }).is_err());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn alpha_channels_survive_save_and_open() {
        let (mut c, id, p) = with_layer();
        let mut data = Selection::empty(40, 20).data().to_vec();
        data[45] = 200;
        c.set_active_selection(Some(node_id_in(id)), Some(Selection::from_mask(40, 20, data).unwrap()));
        let ch = c.channel_save_selection("Sky").unwrap();
        let file = std::env::temp_dir().join(format!("lamina-alpha-{}.lamina", std::process::id()));
        c.save_document(file.to_str()).unwrap();
        c.open_document(file.to_str().unwrap()).unwrap();
        let alpha = c.channels_get(false).unwrap().alpha;
        assert_eq!(alpha.len(), 1);
        assert_eq!(alpha[0].name, "Sky");
        c.channel_load(ch.id).unwrap();
        assert!(c.active_selection().is_some());
        let _ = std::fs::remove_file(file);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn a_saved_selection_loads_back_exactly_and_channels_can_be_deleted() {
        let (mut c, id, p) = with_layer();
        let mut sel = Selection::empty(40, 20);
        let mut data = sel.data().to_vec();
        data[45] = 200;
        data[46] = 17;
        sel = Selection::from_mask(40, 20, data).unwrap();
        c.set_active_selection(Some(node_id_in(id)), Some(sel.clone()));
        let ch = c.channel_save_selection("Sky").unwrap();
        assert!(c.channel_save_selection("  ").is_err());
        c.set_active_selection(None, None);
        assert!(c.active_selection().is_none());
        c.channel_load(ch.id).unwrap();
        assert_eq!(c.active_selection().unwrap(), &sel);
        assert_eq!(c.channels_get(false).unwrap().alpha.len(), 1);
        assert_eq!(c.channels_get(true).unwrap().color.len(), 7);
        c.channel_delete(ch.id).unwrap();
        assert!(c.channel_load(ch.id).is_err());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn toggling_a_channel_updates_visibility() {
        let (mut c, _id, p) = with_layer();
        let r = c.channel_set_visible(ChannelKindDto::Red, false).unwrap();
        assert!(!r.color[0].visible && r.color[1].visible);
        assert!(c.channel_set_visible(ChannelKindDto::Cyan, false).is_err());
        let _ = std::fs::remove_file(p);
    }
}
