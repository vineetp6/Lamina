//! Brush stroke command (Req 31.6, 23.3).
//!
//! Pixels live in the blob store as tiles filed under an image id, and the renderer caches tiles
//! by that id. A stroke therefore writes its result under a new image id, and [`PaintStroke`]
//! switches the layer from the old id to the new one, so redo and undo are exact and the viewport
//! refreshes. The command also records the level-0 tiles the stroke changed, before and after
//! (`TileDelta`), so the edit can be inspected, serialised, or rebuilt in a store that lost the
//! new image. One stroke is one command, so it is one undo step.

use lamina_scene::{BlobRef, NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::diff::{DiffEdit, GraphOp};
use crate::{CommandError, Result};

pub const KIND_PAINT_STROKE: u16 = 500;

/// One level-0 tile changed by a stroke. `x` and `y` are tile coordinates; `before` and `after`
/// are the straight-alpha RGBA8 pixels of the tile (edge tiles are smaller than 256 px).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileDelta {
    pub x: u32,
    pub y: u32,
    pub before: Vec<u8>,
    pub after: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaintStrokeOp {
    pub node: NodeId,
    /// Image id the layer has before the stroke.
    pub before: BlobRef,
    /// Image id holding the pixels after the stroke.
    pub after: BlobRef,
    /// Tiles the stroke changed.
    pub tiles: Vec<TileDelta>,
}

/// One brush stroke on a raster layer.
pub type PaintStroke = DiffEdit<PaintStrokeOp>;

/// Builds the command for a stroke on `node`. The tiles of `after` must already be in the store.
pub fn paint_stroke(node: NodeId, before: BlobRef, after: BlobRef, tiles: Vec<TileDelta>) -> PaintStroke {
    DiffEdit::new(PaintStrokeOp { node, before, after, tiles })
}

impl GraphOp for PaintStrokeOp {
    const KIND: u16 = KIND_PAINT_STROKE;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        let bad = |s: &str| CommandError::Invalid(s.into());
        if self.after.0.is_empty() || self.after == self.before {
            return Err(bad("a stroke needs a new image id"));
        }
        if self.tiles.is_empty() {
            return Err(bad("a stroke must change at least one tile"));
        }
        let node = g.get_mut(self.node).ok_or(CommandError::MissingNode(self.node))?;
        match &mut node.kind {
            NodeKind::RasterLayer { image, .. } if *image == self.before => *image = self.after.clone(),
            NodeKind::RasterLayer { .. } => return Err(bad("the layer changed since the stroke started")),
            _ => return Err(bad("brush strokes need a raster layer")),
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document};
    use lamina_scene::kurbo::Size;
    use lamina_scene::{Node, TileMeta};

    fn doc_with_layer() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let kind = NodeKind::RasterLayer {
            image: BlobRef("old".into()),
            tiles: TileMeta { width: 10, height: 10, tile_size: 256 },
            alpha_lock: true,
        };
        let id = d.graph.insert(ab, 0, Node::new("L", kind)).unwrap();
        (d, id)
    }

    fn delta() -> Vec<TileDelta> {
        vec![TileDelta { x: 0, y: 0, before: vec![0; 400], after: vec![255; 400] }]
    }

    fn image_of(d: &Document, id: NodeId) -> BlobRef {
        match &d.graph.get(id).unwrap().kind {
            NodeKind::RasterLayer { image, .. } => image.clone(),
            _ => panic!("not raster"),
        }
    }

    #[test]
    fn one_stroke_is_one_undo_step_that_restores_exactly() {
        let (mut d, id) = doc_with_layer();
        let original = d.graph.clone();
        d.execute(Box::new(paint_stroke(id, BlobRef("old".into()), BlobRef("new".into()), delta()))).unwrap();
        assert_eq!(d.history.done().len(), 1);
        assert_eq!(image_of(&d, id), BlobRef("new".into()));
        // Alpha lock and size are untouched.
        assert!(matches!(d.graph.get(id).unwrap().kind, NodeKind::RasterLayer { alpha_lock: true, .. }));
        assert!(d.undo().unwrap());
        assert_eq!(image_of(&d, id), BlobRef("old".into()));
        assert_eq!(d.graph.get(id), original.get(id));
        assert!(d.redo().unwrap());
        assert_eq!(image_of(&d, id), BlobRef("new".into()));
    }

    #[test]
    fn record_round_trips_with_the_tile_deltas() {
        let (mut d, id) = doc_with_layer();
        let mut cmd = paint_stroke(id, BlobRef("old".into()), BlobRef("new".into()), delta());
        cmd.apply(&mut d.graph).unwrap();
        let copy = PaintStroke::from_record(&cmd.serialize()).unwrap();
        assert_eq!(copy.op.tiles, delta());
    }

    #[test]
    fn invalid_strokes_change_nothing() {
        let (mut d, id) = doc_with_layer();
        let ab = d.graph.get(id).unwrap().parent.unwrap();
        let before = d.graph.clone();
        for cmd in [
            paint_stroke(id, BlobRef("old".into()), BlobRef("old".into()), delta()),
            paint_stroke(id, BlobRef("old".into()), BlobRef(String::new()), delta()),
            paint_stroke(id, BlobRef("old".into()), BlobRef("new".into()), vec![]),
            paint_stroke(id, BlobRef("stale".into()), BlobRef("new".into()), delta()),
            paint_stroke(ab, BlobRef("old".into()), BlobRef("new".into()), delta()),
            paint_stroke(NodeId(999), BlobRef("old".into()), BlobRef("new".into()), delta()),
        ] {
            assert!(d.execute(Box::new(cmd)).is_err());
        }
        assert_eq!(d.graph.iter().cloned().collect::<Vec<_>>(), before.iter().cloned().collect::<Vec<_>>());
        assert!(d.history.done().is_empty());
    }
}
