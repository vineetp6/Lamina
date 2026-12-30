//! Raster import command (Req 9.1, 23.4). The pixels live in the blob store as 256 px tiles;
//! this command only adds the `RasterLayer` node that points at them, so it is one undoable,
//! serialisable graph edit and `lamina-doc` needs no image code.

use lamina_scene::kurbo::Affine;
use lamina_scene::{BlobRef, Node, NodeId, NodeKind, SceneGraph, TileMeta};
use serde::{Deserialize, Serialize};

use crate::diff::{DiffEdit, GraphOp};
use crate::{CommandError, Result};

pub const KIND_IMPORT_RASTER: u16 = 350;

/// Tile edge length in pixels. Matches `lamina_raster::TILE_SIZE`.
pub const RASTER_TILE_SIZE: u32 = 256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportRasterOp {
    pub parent: NodeId,
    pub index: usize,
    pub name: String,
    /// Id of the tiled image in the blob store.
    pub image: BlobRef,
    pub tiles: TileMeta,
    pub transform: Affine,
}

/// Adds a raster layer under `parent` at `index`. After applying, `created()` is `[layer]`.
pub type ImportRaster = DiffEdit<ImportRasterOp>;

/// Builds the import command. `image` is the id returned by `TiledImage::id`, and `tiles`
/// carries the level-0 size.
pub fn import_raster(
    parent: NodeId,
    index: usize,
    name: impl Into<String>,
    image: BlobRef,
    tiles: TileMeta,
    transform: Affine,
) -> ImportRaster {
    DiffEdit::new(ImportRasterOp { parent, index, name: name.into(), image, tiles, transform })
}

impl GraphOp for ImportRasterOp {
    const KIND: u16 = KIND_IMPORT_RASTER;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        let bad = |s: &str| CommandError::Invalid(s.into());
        if self.tiles.width == 0 || self.tiles.height == 0 {
            return Err(bad("a raster layer needs a non-zero size"));
        }
        if self.tiles.tile_size != RASTER_TILE_SIZE {
            return Err(bad("raster tiles must be 256 px"));
        }
        if self.image.0.is_empty() {
            return Err(bad("a raster layer needs an image reference"));
        }
        if !self.transform.as_coeffs().iter().all(|c| c.is_finite()) {
            return Err(bad("the transform must be finite"));
        }
        if g.get(self.parent).is_none() {
            return Err(CommandError::MissingNode(self.parent));
        }
        let mut node = Node::new(
            self.name.clone(),
            NodeKind::RasterLayer { image: self.image.clone(), tiles: self.tiles, alpha_lock: false },
        );
        node.transform = self.transform;
        Ok(vec![g.insert(self.parent, self.index, node)?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document};
    use lamina_scene::kurbo::Size;

    fn meta(w: u32, h: u32) -> TileMeta {
        TileMeta { width: w, height: h, tile_size: RASTER_TILE_SIZE }
    }

    #[test]
    fn imports_undoes_and_round_trips_through_a_record() {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let before = d.graph.iter().count();
        let mut cmd = import_raster(ab, 0, "photo", BlobRef("abc".into()), meta(600, 400), Affine::translate((5.0, 6.0)));
        cmd.apply(&mut d.graph).unwrap();
        let id = cmd.created()[0];
        let n = d.graph.get(id).unwrap();
        assert_eq!(n.kind, NodeKind::RasterLayer { image: BlobRef("abc".into()), tiles: meta(600, 400), alpha_lock: false });
        assert_eq!(n.transform, Affine::translate((5.0, 6.0)));
        cmd.revert(&mut d.graph).unwrap();
        assert_eq!(d.graph.iter().count(), before);
        let mut copy = ImportRaster::from_record(&cmd.serialize()).unwrap();
        copy.apply(&mut d.graph).unwrap();
        assert!(d.graph.get(id).is_some());
        assert!(crate::deserialize_command(&cmd.serialize()).is_ok());
    }

    #[test]
    fn invalid_input_changes_nothing() {
        let mut d = Document::new();
        let root = d.graph.root();
        let before = d.graph.iter().count();
        let id = BlobRef("x".into());
        for cmd in [
            import_raster(root, 0, "a", id.clone(), meta(0, 5), Affine::IDENTITY),
            import_raster(root, 0, "a", id.clone(), TileMeta { width: 5, height: 5, tile_size: 64 }, Affine::IDENTITY),
            import_raster(root, 0, "a", BlobRef(String::new()), meta(5, 5), Affine::IDENTITY),
            import_raster(NodeId(999), 0, "a", id.clone(), meta(5, 5), Affine::IDENTITY),
        ] {
            let mut cmd = cmd;
            assert!(cmd.apply(&mut d.graph).is_err());
        }
        assert_eq!(d.graph.iter().count(), before);
    }
}
