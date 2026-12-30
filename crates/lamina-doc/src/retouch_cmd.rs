//! Retouch edit command (Req 32). Every retouching operation (Clone Stamp, Healing, Liquify,
//! Puppet Warp, Mesh Transform, Perspective Crop, inpainting) is one [`RetouchEdit`].
//!
//! The edited pixels are written as tiles under a new image id in the blob store, next to the
//! old ones, so the command only swaps the layer's image reference (and size, for operations
//! that change it). The tiles that differ from the previous image are listed in `changed`.
//! Undo points the layer back at the old image, which is never modified.

use lamina_scene::kurbo::Affine;
use lamina_scene::{BlobRef, MaskKind, NodeId, NodeKind, SceneGraph, TileMeta};
use serde::{Deserialize, Serialize};

use crate::diff::{DiffEdit, GraphOp};
use crate::raster_import::RASTER_TILE_SIZE;
use crate::{CommandError, Result};

pub const KIND_RETOUCH_EDIT: u16 = 530;

fn bad(s: &str) -> CommandError {
    CommandError::Invalid(s.into())
}

/// A level-0 tile whose pixels differ from the image before the edit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedTile {
    pub x: u32,
    pub y: u32,
    /// Content hash of the new tile.
    pub tile: BlobRef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetouchEditOp {
    pub node: NodeId,
    /// Name of the tool, for history display.
    pub label: String,
    /// The edited image, as stored in the blob store.
    pub image: BlobRef,
    pub tiles: TileMeta,
    /// How far the layer origin moved inside the old image (canvas extension to the left or
    /// top). The node transform is adjusted so the old content stays where it was.
    pub origin_shift: (u32, u32),
    pub changed: Vec<ChangedTile>,
}

/// Replaces the pixels of a raster layer with an edited image.
pub type RetouchEdit = DiffEdit<RetouchEditOp>;

pub fn retouch_edit(
    node: NodeId,
    label: impl Into<String>,
    image: BlobRef,
    tiles: TileMeta,
    origin_shift: (u32, u32),
    changed: Vec<ChangedTile>,
) -> RetouchEdit {
    DiffEdit::new(RetouchEditOp { node, label: label.into(), image, tiles, origin_shift, changed })
}

impl GraphOp for RetouchEditOp {
    const KIND: u16 = KIND_RETOUCH_EDIT;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        if self.image.0.is_empty() {
            return Err(bad("a retouched layer needs an image reference"));
        }
        if self.tiles.width == 0 || self.tiles.height == 0 || self.tiles.tile_size != RASTER_TILE_SIZE {
            return Err(bad("the edited image needs a non-zero size and 256 px tiles"));
        }
        let cols = self.tiles.width.div_ceil(RASTER_TILE_SIZE);
        let rows = self.tiles.height.div_ceil(RASTER_TILE_SIZE);
        if self.changed.iter().any(|t| t.x >= cols || t.y >= rows) {
            return Err(bad("a changed tile lies outside the image"));
        }
        let node = g.get_mut(self.node).ok_or(CommandError::MissingNode(self.node))?;
        let NodeKind::RasterLayer { image, tiles, .. } = &mut node.kind else {
            return Err(bad("only raster layers can be retouched"));
        };
        let resized = tiles.width != self.tiles.width || tiles.height != self.tiles.height;
        if resized && matches!(node.mask.as_ref().map(|m| &m.kind), Some(MaskKind::Raster(_))) {
            return Err(bad("remove the layer mask before changing the layer size"));
        }
        *image = self.image.clone();
        *tiles = self.tiles;
        if self.origin_shift != (0, 0) {
            let shift = Affine::translate((-f64::from(self.origin_shift.0), -f64::from(self.origin_shift.1)));
            node.transform *= shift;
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deserialize_command, Command, Document};
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;

    fn doc() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let meta = TileMeta { width: 300, height: 100, tile_size: 256 };
        let layer = d
            .graph
            .insert(board, 0, Node::new("L", NodeKind::RasterLayer { image: BlobRef("old".into()), tiles: meta, alpha_lock: false }))
            .unwrap();
        (d, layer)
    }

    fn cmd(layer: NodeId, shift: (u32, u32), w: u32) -> RetouchEdit {
        let meta = TileMeta { width: w, height: 100, tile_size: 256 };
        retouch_edit(layer, "Clone Stamp", BlobRef("new".into()), meta, shift, vec![ChangedTile { x: 1, y: 0, tile: BlobRef("t".into()) }])
    }

    #[test]
    fn edit_swaps_the_image_and_undo_restores_it() {
        let (mut d, layer) = doc();
        let before = d.graph.get(layer).unwrap().clone();
        d.execute(Box::new(cmd(layer, (0, 0), 300))).unwrap();
        assert!(matches!(&d.graph.get(layer).unwrap().kind, NodeKind::RasterLayer { image, .. } if image.0 == "new"));
        d.undo().unwrap();
        assert_eq!(d.graph.get(layer).unwrap(), &before);
        d.redo().unwrap();
        let rec = Command::serialize(&cmd(layer, (0, 0), 300));
        assert_eq!(deserialize_command(&rec).unwrap().serialize(), rec);
    }

    #[test]
    fn origin_shift_moves_the_transform_and_bad_input_changes_nothing() {
        let (mut d, layer) = doc();
        d.execute(Box::new(cmd(layer, (20, 0), 320))).unwrap();
        assert_eq!(d.graph.get(layer).unwrap().transform.translation().x, -20.0);
        let (mut d, layer) = doc();
        let before = d.graph.get(layer).unwrap().clone();
        assert!(d.execute(Box::new(cmd(layer, (0, 0), 0))).is_err());
        let board = d.graph.get(layer).unwrap().parent.unwrap();
        assert!(d.execute(Box::new(cmd(board, (0, 0), 300))).is_err());
        let mut far = cmd(layer, (0, 0), 300);
        far.op.changed[0].x = 9;
        assert!(d.execute(Box::new(far)).is_err());
        assert_eq!(d.graph.get(layer).unwrap(), &before);
    }
}
