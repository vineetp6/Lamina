//! Raster image import bridge (Req 9.1, 23.4).
//!
//! The file is decoded by `lamina-raster`, cut into 256 px tiles that go to the in-memory blob
//! store, and one `ImportRaster` command adds the layer (one history step). The store is saved
//! with the document and also feeds the renderer's tile source.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};


use lamina_doc::import_raster;
use lamina_format::{Extras, MemBlobStore};
use lamina_raster::{channel_view, decode_image, source_mime, ChannelVisibility, TileKey, TiledImage, TILE_SIZE};
use lamina_render::{RasterTileSource, TilePixels};
use lamina_scene::kurbo::Affine;
use lamina_scene::{BlobRef, NodeKind, TileMeta};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::{file_stem, AppCore};
use crate::dto::{node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

/// Raster tiles of the open document, shared between the core and the renderer's tile source.
pub struct RasterShared {
    store: MemBlobStore,
    /// Level-0 size of each image id, needed to size edge tiles.
    sizes: HashMap<String, (u32, u32)>,
    /// Which colour channels the viewport shows (Req 25.4).
    pub(super) visibility: ChannelVisibility,
}

pub type SharedRaster = Arc<Mutex<RasterShared>>;

/// What an image import added.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ImportedImageDto {
    /// The new raster layer, now the selection.
    pub id: NodeIdDto,
    /// Layer name: the file name without its extension.
    pub name: String,
    /// File name with its extension, for messages.
    pub file_name: String,
    /// Pixel size of the file.
    pub width: u32,
    pub height: u32,
    /// Scale applied to fit the artboard; 1 when the image already fits.
    pub scale: f64,
}

impl RasterShared {
    fn new() -> std::result::Result<Self, lamina_format::FormatError> {
        Ok(Self { store: MemBlobStore::new()?, sizes: HashMap::new(), visibility: ChannelVisibility::default() })
    }
}

impl RasterShared {
    /// Stores bytes as a blob (used for masks and alpha channels).
    pub(super) fn put_bytes(&self, codec: &str, data: &[u8]) -> Result<BlobRef> {
        Ok(self.store.put_blob(codec, data)?)
    }

    /// The tile store and the level-0 sizes of its images (used by the retouch tools).
    pub(super) fn tiles_mut(&mut self) -> (&MemBlobStore, &mut HashMap<String, (u32, u32)>) {
        (&self.store, &mut self.sizes)
    }

    /// Pixels of a raster layer (tiles) or of an embedded encoded image (smart container), as
    /// straight RGBA for the PDF writer.
    pub(super) fn export_image(&self, blob: &BlobRef) -> Option<lamina_export::RasterImage> {
        if let Some(&(w, h)) = self.sizes.get(&blob.0) {
            let t = TiledImage::load(&self.store, &blob.0, w, h).ok()?;
            let base = t.level(0)?;
            return Some(lamina_export::RasterImage { width: base.width(), height: base.height(), rgba: base.rgba().to_vec() });
        }
        let img = decode_image(&self.get_bytes(blob)?).ok()?;
        Some(lamina_export::RasterImage { width: img.width(), height: img.height(), rgba: img.into_rgba() })
    }

    /// The bytes of a stored blob.
    pub(super) fn get_bytes(&self, id: &BlobRef) -> Option<Vec<u8>> {
        self.store.get_blob_data(id).ok().flatten()
    }
}

/// Creates an empty shared store.
pub fn new_shared() -> SharedRaster {
    // Creating tables in an in-memory SQLite database cannot fail short of memory exhaustion.
    Arc::new(Mutex::new(RasterShared::new().expect("in-memory blob store")))
}

/// Reads tiles for the renderer straight from the shared store. A tile is decoded the first
/// time it becomes visible (Req 9.2).
struct StoreSource(SharedRaster, Option<(BlobRef, lamina_raster::Mask)>);

impl RasterTileSource for StoreSource {
    fn tile(&mut self, image: &BlobRef, key: TileKey) -> Option<TilePixels> {
        let g = self.0.lock().ok()?;
        let (w, h) = *g.sizes.get(&image.0)?;
        let t = TiledImage::load_tile(&g.store, &image.0, w, h, key).ok()??;
        let t = if g.visibility == ChannelVisibility::default() { t } else { channel_view(&t, g.visibility).ok()? };
        Some(TilePixels { width: t.width(), height: t.height(), rgba: t.into_rgba() })
    }

    fn mask_tile(&mut self, mask: &BlobRef, key: TileKey, width: u32, height: u32) -> Option<Vec<u8>> {
        if self.1.as_ref().is_none_or(|(b, _)| b != mask) {
            let bytes = self.0.lock().ok()?.get_bytes(mask)?;
            self.1 = Some((mask.clone(), lamina_raster::Mask::decode(&bytes)?));
        }
        let m = &self.1.as_ref()?.1;
        let (mw, mh) = (m.width(), m.height());
        let (step, ox, oy) = (1u64 << key.level.min(31), u64::from(key.x) * u64::from(TILE_SIZE), u64::from(key.y) * u64::from(TILE_SIZE));
        let mut out = Vec::with_capacity(width as usize * height as usize);
        for j in 0..u64::from(height) {
            for i in 0..u64::from(width) {
                // Pixels outside the mask are fully unmasked, like the edge of a layer mask.
                let (x, y) = ((ox + i) * step, (oy + j) * step);
                out.push(if x < u64::from(mw) && y < u64::from(mh) { m.get(x as u32, y as u32) } else { 255 });
            }
        }
        Some(out)
    }
}

/// GPU residency budget for raster tiles.
const GPU_TILE_BUDGET: usize = 256 * 1024 * 1024;

/// Connects another scene builder (an export job's) to the shared tile store.
pub(super) fn attach_raster_to(builder: &mut lamina_render::SceneBuilder, raster: &SharedRaster) {
    builder.set_raster_source(Box::new(StoreSource(Arc::clone(raster), None)), GPU_TILE_BUDGET);
}

fn invalid_file(e: std::io::Error, path: &Path) -> BridgeError {
    BridgeError::new(ErrorCode::File, format!("could not read {}: {e}", path.display()))
}

impl AppCore {
    /// Connects the renderer to the shared tile store. Called whenever the scene builder is
    /// replaced.
    pub(super) fn attach_raster_source(&mut self) {
        self.builder.set_raster_source(Box::new(StoreSource(Arc::clone(&self.raster), None)), GPU_TILE_BUDGET);
    }

    /// Replaces the stored tiles with those of a document file (or empties the store) and
    /// records the size of every raster layer in the open document.
    pub(super) fn reset_raster(&mut self, extras: Option<&Extras>) {
        self.masks = Default::default();
        if let Some(e) = extras {
            self.masks.channels = e.entities.alpha_channels.clone();
        }
        let Ok(mut g) = self.raster.lock() else { return };
        g.visibility = ChannelVisibility::default();
        let (blobs, tiles) = extras.map_or((&[][..], &[][..]), |e| (&e.blobs[..], &e.tiles[..]));
        if let Err(e) = g.store.load(blobs, tiles) {
            eprintln!("lamina: could not load raster tiles: {e}");
        }
        g.sizes.clear();
        for n in self.doc.graph.iter() {
            if let NodeKind::RasterLayer { image, tiles, .. } = &n.kind {
                g.sizes.insert(image.0.clone(), (tiles.width, tiles.height));
            }
        }
    }

    /// Blobs and tiles to write with the document.
    pub(super) fn raster_extras(&self) -> Result<Extras> {
        let g = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
        let (blobs, tiles) = g.store.export()?;
        let mut extras = Extras { blobs, tiles, ..Extras::default() };
        extras.entities = self.entities_for_save();
        extras.entities.alpha_channels = self.masks.channels.clone();
        Ok(extras)
    }

    /// Full-resolution straight-alpha RGBA8 pixels of a stored raster image (used by the
    /// selection tools).
    pub(super) fn raster_pixels(&self, image: &str, width: u32, height: u32) -> Result<Vec<u8>> {
        let g = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
        let tiled = TiledImage::load(&g.store, image, width, height).map_err(|e| BridgeError::new(ErrorCode::File, e.to_string()))?;
        tiled.level(0).map(|l| l.rgba().to_vec()).ok_or_else(|| BridgeError::internal("raster image has no pixels"))
    }

    /// Imports a PNG, JPEG or WebP file as a raster layer at the top-left of the first
    /// artboard, scaled down to fit it when larger. Returns the new layer.
    pub fn import_image(&mut self, path: &str) -> Result<NodeIdDto> {
        self.import_image_report(path).map(|r| r.id)
    }

    /// Same as [`import_image`](Self::import_image), and also selects the new layer and says
    /// what was imported. The layer, its scale and the selection are one history step: undo
    /// removes the layer.
    pub fn import_image_report(&mut self, path: &str) -> Result<ImportedImageDto> {
        let path = Path::new(path);
        let bytes = std::fs::read(path).map_err(|e| invalid_file(e, path))?;
        let image = decode_image(&bytes).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let (w, h) = (image.width(), image.height());

        let g = &self.doc.graph;
        let parent = g
            .get(g.root())
            .and_then(|r| r.children.first().copied())
            .ok_or_else(|| BridgeError::invalid("the document has no artboard"))?;
        let fit = match g.get(parent).map(|n| &n.kind) {
            Some(NodeKind::Artboard { size }) => (size.width / f64::from(w)).min(size.height / f64::from(h)).min(1.0),
            _ => 1.0,
        };
        let index = g.get(parent).map_or(0, |n| n.children.len());

        let mut tiled = TiledImage::new(image);
        // The original file is the image blob. Its tiles are filed under its hash.
        let id = {
            let mut shared = self.raster.lock().map_err(|_| BridgeError::internal("raster store is unavailable"))?;
            let id = shared.store.put_blob(source_mime(&bytes), &bytes)?.0;
            tiled.persist(&shared.store, &id).map_err(|e| BridgeError::new(ErrorCode::File, e.to_string()))?;
            shared.sizes.insert(id.clone(), (w, h));
            id
        };

        let name = Some(file_stem(path)).filter(|s| !s.is_empty()).unwrap_or_else(|| "Image".into());
        let meta = TileMeta { width: w, height: h, tile_size: TILE_SIZE };
        let before = self.marker();
        let result = self.doc.execute(Box::new(import_raster(parent, index, name.clone(), BlobRef(id), meta, Affine::scale(fit))));
        self.after_edit(before);
        result?;
        let layer = self.doc.graph.get(parent).and_then(|n| n.children.get(index).copied());
        let layer = layer.ok_or_else(|| BridgeError::internal("raster layer was not inserted"))?;
        let id = node_id_out(layer)?;
        self.select_nodes(&[id])?;
        let file_name = path.file_name().map_or_else(|| name.clone(), |f| f.to_string_lossy().into_owned());
        Ok(ImportedImageDto { id, name, file_name, width: w, height: h, scale: fit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::node_id_in;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};

    fn write_png(name: &str, w: u32, h: u32) -> std::path::PathBuf {
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 200) as u8, 10, 20, 255]).collect();
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(&px, w, h, ExtendedColorType::Rgba8).unwrap();
        let p = std::env::temp_dir().join(format!("lamina-app-raster-{}-{name}.png", std::process::id()));
        std::fs::write(&p, out).unwrap();
        p
    }

    #[test]
    fn import_selects_the_layer_names_it_after_the_file_and_reports_the_size() {
        let mut c = AppCore::new();
        let p = write_png("photo", 3000, 1500);
        let r = c.import_image_report(p.to_str().unwrap()).unwrap();
        assert_eq!((r.width, r.height), (3000, 1500));
        assert!(r.name.contains("photo") && r.file_name.ends_with("photo.png"), "{r:?}");
        assert!((r.scale - 0.64).abs() < 1e-9);
        assert_eq!(c.select.selection(), [node_id_in(r.id)]);
        assert_eq!(c.doc.graph.get(node_id_in(r.id)).unwrap().name, r.name);
        assert!(c.undo_any().unwrap());
        assert!(c.doc.graph.get(node_id_in(r.id)).is_none());
        let bad = std::env::temp_dir().join(format!("lamina-app-raster-{}-bad.png", std::process::id()));
        std::fs::write(&bad, b"not an image").unwrap();
        assert!(!c.import_image_report(bad.to_str().unwrap()).unwrap_err().message.is_empty());
    }

    #[test]
    fn import_adds_one_undoable_layer_with_tiles_in_the_store() {
        let mut c = AppCore::new();
        let p = write_png("big", 3000, 1500);
        let id = c.import_image(p.to_str().unwrap()).unwrap();
        let n = c.doc.graph.get(node_id_in(id)).unwrap();
        let NodeKind::RasterLayer { image, tiles, alpha_lock } = &n.kind else { panic!("not a raster layer") };
        assert_eq!((tiles.width, tiles.height, tiles.tile_size, *alpha_lock), (3000, 1500, 256, false));
        // Larger than the 1920x1080 artboard, so it is scaled to fit.
        assert!((n.transform.as_coeffs()[0] - 0.64).abs() < 1e-9);
        let (blobs, entries) = {
            let g = c.raster.lock().unwrap();
            g.store.export().unwrap()
        };
        assert!(!blobs.is_empty() && entries.iter().all(|t| t.image == *image));
        assert!(entries.iter().any(|t| t.level == 0 && t.x == 11 && t.y == 5)); // 12 x 6 tiles
        assert!(c.is_dirty());
        assert!(c.doc.history.can_undo());
        c.doc.undo().unwrap();
        assert!(c.doc.graph.get(node_id_in(id)).is_none());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn tiles_survive_save_and_open() {
        let mut c = AppCore::new();
        let img = write_png("save", 600, 300);
        c.import_image(img.to_str().unwrap()).unwrap();
        let file = std::env::temp_dir().join(format!("lamina-app-raster-{}.lamina", std::process::id()));
        c.save_document(Some(file.to_str().unwrap())).unwrap();

        let mut d = AppCore::new();
        d.open_document(file.to_str().unwrap()).unwrap();
        let layer = d.doc.graph.iter().find_map(|n| match &n.kind {
            NodeKind::RasterLayer { image, tiles, .. } => Some((image.clone(), *tiles)),
            _ => None,
        });
        let (image, tiles) = layer.expect("raster layer restored");
        let g = d.raster.lock().unwrap();
        let back = TiledImage::load(&g.store, &image.0, tiles.width, tiles.height).unwrap();
        assert_eq!((back.width(), back.height()), (600, 300));
        let _ = std::fs::remove_file(img);
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn bad_files_are_rejected_without_touching_the_document() {
        let mut c = AppCore::new();
        let before = c.doc.graph.iter().count();
        assert!(c.import_image("does-not-exist.png").is_err());
        let p = std::env::temp_dir().join(format!("lamina-app-raster-{}-bad.png", std::process::id()));
        std::fs::write(&p, b"nope").unwrap();
        let e = c.import_image(p.to_str().unwrap()).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
        assert_eq!(c.doc.graph.iter().count(), before);
        let _ = std::fs::remove_file(p);
    }
}
