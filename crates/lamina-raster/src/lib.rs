//! lamina-raster: headless raster engine. This module set covers Requirement 9 (large canvas: the tile pyramid, lazy tile decode, the LRU residency cache and the
//! disk scratch cache. It has no GPU or Tauri dependencies.

pub mod adjust;
pub mod alpha_lock;
pub mod brush;
pub mod filters;
pub mod spec;
pub mod styles;
pub mod cube;
pub mod channels;
pub mod import;
pub mod loader;
pub mod mask;
pub mod lru;
pub mod perspective;
pub mod pyramid;
pub mod retouch;
pub mod scratch;
pub mod selection;
pub mod smart_container;
pub mod store;
pub mod tiled;

pub use alpha_lock::{alpha_locked_over, enforce_alpha_lock};
pub use brush::{
    paint_mask_stroke, paint_rgba, paint_stroke, place_stamps, BrushError, BrushKind, BrushParams, PngGrayscaleImporter,
    PressureCurve, PressureResponse, Stamp, StrokePoint, Tip, TipError, TipImporter, TipStamp,
};
pub use loader::{TileDecoder, TileLoader};
pub use lru::LruCache;
pub use pyramid::{mip_level, visible_tiles, PixelRect, TileKey, TILE_SIZE};
pub use scratch::{ScratchCache, ScratchError};
pub use import::{decode_image, source_mime, ImportError, MAX_DIMENSION};
pub use store::{MemTileStore, StoreError, TileStore};
pub use tiled::{image_id, RasterError, RasterImage, TiledImage};
pub use channels::{extract_channel, channel_view, load_selection, rgb_to_cmyk, save_selection, AlphaChannel, Channel, ChannelVisibility};
pub use mask::{Mask, RefineParams, MASK_CODEC};
pub use selection::{Selection, SelectOp, SelectionError};
