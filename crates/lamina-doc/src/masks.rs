//! Masks and alpha channels (Req 24, 25).
//!
//! Pixels live in the blob store, so these commands only move references. [`AttachMask`] sets or
//! clears a node's `MaskRef` (a raster mask blob or a vector clip). [`PaintMask`] swaps the mask
//! blob of a raster mask, so one whole brush stroke is one undo step and the layer's own pixels
//! are never touched. Alpha channels belong to the document rather than to a node, so
//! [`SaveAlphaChannel`] and [`DeleteChannel`] edit a [`ChannelTable`] through [`ChannelCommand`].

use lamina_scene::{BlobRef, MaskKind, MaskRef, NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::diff::{DiffEdit, GraphOp};
use crate::{CommandError, Result};

pub const KIND_ATTACH_MASK: u16 = 380;
pub const KIND_PAINT_MASK: u16 = 381;

fn bad(s: &str) -> CommandError {
    CommandError::Invalid(s.into())
}

/// Sets (`Some`) or removes (`None`) the mask of `node`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttachMaskOp {
    pub node: NodeId,
    pub mask: Option<MaskRef>,
}

pub type AttachMask = DiffEdit<AttachMaskOp>;

pub fn attach_mask(node: NodeId, mask: Option<MaskRef>) -> AttachMask {
    DiffEdit::new(AttachMaskOp { node, mask })
}

impl GraphOp for AttachMaskOp {
    const KIND: u16 = KIND_ATTACH_MASK;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        if self.node == g.root() {
            return Err(bad("the document root cannot have a mask"));
        }
        let kind = g.get(self.node).ok_or(CommandError::MissingNode(self.node))?.kind.clone();
        match self.mask.as_ref().map(|m| &m.kind) {
            None => {}
            Some(MaskKind::Raster(blob)) => {
                if blob.0.is_empty() {
                    return Err(bad("a raster mask needs a blob reference"));
                }
                if !matches!(kind, NodeKind::RasterLayer { .. } | NodeKind::Group) {
                    return Err(bad("a raster mask can only be attached to a raster layer or a group"));
                }
            }
            Some(MaskKind::Vector(clip)) => {
                let target = g.get(*clip).ok_or(CommandError::MissingNode(*clip))?;
                if !matches!(target.kind, NodeKind::VectorPath { .. }) {
                    return Err(bad("a clipping mask must be a vector path"));
                }
                if g.is_ancestor_or_self(self.node, *clip) {
                    return Err(bad("a node cannot be clipped by itself or by its own content"));
                }
                if target.mask.as_ref().is_some_and(|m| m.kind == MaskKind::Vector(self.node)) {
                    return Err(bad("the two nodes would clip each other"));
                }
            }
        }
        g.get_mut(self.node).ok_or(CommandError::MissingNode(self.node))?.mask = self.mask.clone();
        Ok(Vec::new())
    }
}

/// Replaces the blob of the raster mask on `node` with the result of one brush stroke.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaintMaskOp {
    pub node: NodeId,
    pub blob: BlobRef,
}

pub type PaintMask = DiffEdit<PaintMaskOp>;

pub fn paint_mask(node: NodeId, blob: BlobRef) -> PaintMask {
    DiffEdit::new(PaintMaskOp { node, blob })
}

impl GraphOp for PaintMaskOp {
    const KIND: u16 = KIND_PAINT_MASK;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        if self.blob.0.is_empty() {
            return Err(bad("a painted mask needs a blob reference"));
        }
        let node = g.get_mut(self.node).ok_or(CommandError::MissingNode(self.node))?;
        match node.mask.as_mut() {
            Some(MaskRef { kind: MaskKind::Raster(b), .. }) => *b = self.blob.clone(),
            _ => return Err(bad("the node has no raster mask to paint on")),
        }
        Ok(Vec::new())
    }
}

/// One saved selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlphaChannelEntry {
    pub id: u64,
    pub name: String,
    /// Encoded `lamina_raster::Mask` in the blob store.
    pub blob: BlobRef,
}

/// The alpha channels of a document, in the order they were saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelTable {
    pub channels: Vec<AlphaChannelEntry>,
    next_id: u64,
}

impl ChannelTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: u64) -> Option<&AlphaChannelEntry> {
        self.channels.iter().find(|c| c.id == id)
    }
}

/// An undoable edit of a [`ChannelTable`], with the same contract as `Command`: an `Err` leaves
/// the table unchanged.
pub trait ChannelCommand: Send {
    fn apply(&mut self, t: &mut ChannelTable) -> Result<()>;
    fn revert(&mut self, t: &mut ChannelTable) -> Result<()>;
}

/// Stores a selection as an alpha channel (Req 25.2). After `apply`, `id()` names it.
pub struct SaveAlphaChannel {
    name: String,
    blob: BlobRef,
    id: Option<u64>,
}

impl SaveAlphaChannel {
    pub fn new(name: impl Into<String>, blob: BlobRef) -> Self {
        Self { name: name.into(), blob, id: None }
    }

    pub fn id(&self) -> Option<u64> {
        self.id
    }
}

impl ChannelCommand for SaveAlphaChannel {
    fn apply(&mut self, t: &mut ChannelTable) -> Result<()> {
        if self.name.trim().is_empty() || self.name.chars().count() > 200 {
            return Err(bad("a channel name must be 1 to 200 characters"));
        }
        if self.blob.0.is_empty() {
            return Err(bad("a channel needs a blob reference"));
        }
        // Redo reuses the id, so later commands that name it stay valid.
        let id = self.id.unwrap_or_else(|| {
            t.next_id = t.next_id.max(1);
            t.next_id
        });
        if t.get(id).is_some() {
            return Err(bad("the channel already exists"));
        }
        t.next_id = t.next_id.max(id + 1);
        t.channels.push(AlphaChannelEntry { id, name: self.name.trim().to_owned(), blob: self.blob.clone() });
        self.id = Some(id);
        Ok(())
    }

    fn revert(&mut self, t: &mut ChannelTable) -> Result<()> {
        let id = self.id.ok_or_else(|| bad("command has not been applied"))?;
        let at = t.channels.iter().position(|c| c.id == id).ok_or_else(|| bad("the channel no longer exists"))?;
        t.channels.remove(at);
        Ok(())
    }
}

/// Deletes an alpha channel. Undo puts it back at the same position.
pub struct DeleteChannel {
    id: u64,
    saved: Option<(usize, AlphaChannelEntry)>,
}

impl DeleteChannel {
    pub fn new(id: u64) -> Self {
        Self { id, saved: None }
    }
}

impl ChannelCommand for DeleteChannel {
    fn apply(&mut self, t: &mut ChannelTable) -> Result<()> {
        let at = t.channels.iter().position(|c| c.id == self.id).ok_or_else(|| bad("no such channel"))?;
        self.saved = Some((at, t.channels.remove(at)));
        Ok(())
    }

    fn revert(&mut self, t: &mut ChannelTable) -> Result<()> {
        let (at, entry) = self.saved.take().ok_or_else(|| bad("command has not been applied"))?;
        if t.get(entry.id).is_some() {
            self.saved = Some((at, entry));
            return Err(bad("the channel already exists"));
        }
        t.channels.insert(at.min(t.channels.len()), entry);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{Node, TileMeta};

    fn setup() -> (Document, NodeId, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let layer = d
            .graph
            .insert(
                ab,
                0,
                Node::new(
                    "photo",
                    NodeKind::RasterLayer {
                        image: BlobRef("img".into()),
                        tiles: TileMeta { width: 10, height: 10, tile_size: 256 },
                        alpha_lock: false,
                    },
                ),
            )
            .unwrap();
        let shape = d.graph.insert(ab, 1, Node::vector_path("clip", vec![])).unwrap();
        (d, ab, layer, shape)
    }

    fn raster_mask(b: &str) -> MaskRef {
        MaskRef { kind: MaskKind::Raster(BlobRef(b.into())), inverted: false }
    }

    #[test]
    fn attach_paint_undo_and_serialise() {
        let (mut d, _ab, layer, _) = setup();
        let node_before = d.graph.get(layer).unwrap().clone();
        d.execute(Box::new(attach_mask(layer, Some(raster_mask("m1"))))).unwrap();
        d.execute(Box::new(paint_mask(layer, BlobRef("m2".into())))).unwrap();
        let n = d.graph.get(layer).unwrap();
        assert_eq!(n.mask, Some(raster_mask("m2")));
        assert_eq!(n.kind, node_before.kind, "painting leaves the layer pixels reference alone");
        let rec = d.history.done()[1].serialize();
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert_eq!(d.graph.get(layer).unwrap().mask, Some(raster_mask("m1")));
        d.undo().unwrap();
        assert_eq!(d.graph.get(layer).unwrap(), &node_before);
    }

    #[test]
    fn vector_clip_rules() {
        let (mut d, ab, layer, shape) = setup();
        let clip = |t: NodeId| Some(MaskRef { kind: MaskKind::Vector(t), inverted: true });
        d.execute(Box::new(attach_mask(layer, clip(shape)))).unwrap();
        assert!(d.execute(Box::new(attach_mask(shape, clip(layer)))).is_err(), "layer is not a path");
        assert!(d.execute(Box::new(attach_mask(layer, clip(layer)))).is_err());
        assert!(d.execute(Box::new(attach_mask(ab, clip(layer)))).is_err());
        assert!(d.execute(Box::new(attach_mask(layer, clip(NodeId(999))))).is_err());
        assert!(d.execute(Box::new(attach_mask(shape, Some(raster_mask("x"))))).is_err(), "paths take no raster mask");
        assert!(d.execute(Box::new(paint_mask(layer, BlobRef("x".into())))).is_err(), "a clip is not paintable");
        assert!(d.execute(Box::new(attach_mask(d.graph.root(), None))).is_err());
        d.execute(Box::new(attach_mask(layer, None))).unwrap();
        assert!(d.graph.get(layer).unwrap().mask.is_none());
    }

    #[test]
    fn channels_save_delete_and_undo() {
        let mut t = ChannelTable::new();
        let mut a = SaveAlphaChannel::new("Sky", BlobRef("b1".into()));
        a.apply(&mut t).unwrap();
        let mut b = SaveAlphaChannel::new("Tree", BlobRef("b2".into()));
        b.apply(&mut t).unwrap();
        assert_eq!((a.id(), b.id()), (Some(1), Some(2)));
        let mut del = DeleteChannel::new(1);
        del.apply(&mut t).unwrap();
        assert_eq!(t.channels.len(), 1);
        del.revert(&mut t).unwrap();
        assert_eq!(t.channels[0].name, "Sky");
        b.revert(&mut t).unwrap();
        a.revert(&mut t).unwrap();
        assert!(t.channels.is_empty());
        a.apply(&mut t).unwrap();
        assert_eq!(a.id(), Some(1));
        assert!(SaveAlphaChannel::new("  ", BlobRef("b".into())).apply(&mut t).is_err());
        assert!(DeleteChannel::new(9).apply(&mut t).is_err());
    }
}
