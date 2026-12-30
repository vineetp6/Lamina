//! Warp commands (Req 17.3, 17.4).
//!
//! * [`WarpExpand`] replaces a path's geometry with the warped plain paths.
//! * [`WarpLive`] is the non-destructive warp: the source stays in the document, hidden and
//!   editable, and a new path node holds the warped result. Undo removes the result and
//!   restores the source's visibility.

use lamina_geom::warp::{default_max_seg_len, warp_paths, WarpMesh};
use lamina_geom::SubPath;
use lamina_scene::{Node, NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_WARP_EXPAND: u16 = 310;
pub const KIND_WARP_LIVE: u16 = 311;

fn source_paths(g: &SceneGraph, id: NodeId) -> Result<Vec<SubPath>> {
    match &g.get(id).ok_or(CommandError::MissingNode(id))?.kind {
        NodeKind::VectorPath { subpaths, .. } => Ok(subpaths.clone()),
        _ => Err(CommandError::Invalid("node is not a vector path".into())),
    }
}

fn warped(paths: &[SubPath], mesh: &WarpMesh, max_seg: Option<f64>) -> Result<Vec<SubPath>> {
    let seg = max_seg.unwrap_or_else(|| default_max_seg_len(mesh));
    warp_paths(paths, mesh, seg).map_err(|e| CommandError::Invalid(e.to_string()))
}

/// Expand: the node's geometry becomes the warped plain paths.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarpExpand {
    pub id: NodeId,
    pub mesh: WarpMesh,
    pub max_seg_len: Option<f64>,
    old: Option<Vec<SubPath>>,
}

impl WarpExpand {
    pub fn new(id: NodeId, mesh: WarpMesh) -> Self {
        Self { id, mesh, max_seg_len: None, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn set_subpaths(g: &mut SceneGraph, id: NodeId, paths: Vec<SubPath>) -> Result<()> {
    match &mut g.get_mut(id).ok_or(CommandError::MissingNode(id))?.kind {
        NodeKind::VectorPath { subpaths, .. } => {
            *subpaths = paths;
            Ok(())
        }
        _ => Err(CommandError::Invalid("node is not a vector path".into())),
    }
}

impl Command for WarpExpand {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let before = source_paths(g, self.id)?;
        let out = warped(&before, &self.mesh, self.max_seg_len)?;
        set_subpaths(g, self.id, out)?;
        self.old = Some(before);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        set_subpaths(g, self.id, old)
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_WARP_EXPAND, self)
    }
}

/// Non-destructive warp: adds a result node above `source` and hides the source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarpLive {
    pub source: NodeId,
    pub mesh: WarpMesh,
    pub max_seg_len: Option<f64>,
    /// The result node, set by `apply`.
    pub result: Option<NodeId>,
    was_visible: bool,
}

impl WarpLive {
    pub fn new(source: NodeId, mesh: WarpMesh) -> Self {
        Self { source, mesh, max_seg_len: None, result: None, was_visible: true }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for WarpLive {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let paths = source_paths(g, self.source)?;
        let out = warped(&paths, &self.mesh, self.max_seg_len)?;
        let src = g.get(self.source).ok_or(CommandError::MissingNode(self.source))?;
        let parent = src.parent.ok_or_else(|| CommandError::Invalid("source has no parent".into()))?;
        let index = g.get(parent).and_then(|p| p.children.iter().position(|c| *c == self.source)).map_or(0, |i| i + 1);
        let mut node = src.clone();
        node.name = format!("{} (warp)", src.name);
        node.kind = match &src.kind {
            NodeKind::VectorPath { fill, stroke, .. } => {
                NodeKind::VectorPath { subpaths: out, fill: *fill, stroke: *stroke }
            }
            _ => return Err(CommandError::Invalid("node is not a vector path".into())),
        };
        node.children.clear();
        let was_visible = src.visible;
        let id = g.insert(parent, index, Node { id: NodeId::UNASSIGNED, parent: None, ..node })?;
        if let Some(s) = g.get_mut(self.source) {
            s.visible = false;
        }
        self.was_visible = was_visible;
        self.result = Some(id);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.result.ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        g.remove(id)?;
        if let Some(s) = g.get_mut(self.source) {
            s.visible = self.was_visible;
        }
        self.result = None;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_WARP_LIVE, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_geom::warp::{EnvelopePreset, WarpMesh};
    use lamina_geom::Anchor;
    use lamina_scene::kurbo::{Point, Rect, Size};

    fn setup() -> (Document, NodeId, WarpMesh, Vec<SubPath>) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        let sp = SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(100.0, 0.0)),
                Anchor::corner(Point::new(100.0, 50.0)),
                Anchor::corner(Point::new(0.0, 50.0)),
            ],
            true,
        );
        let id = d.graph.insert(board, 0, Node::vector_path("P", vec![sp.clone()])).unwrap();
        let mesh = WarpMesh::preset(Rect::new(0.0, 0.0, 100.0, 50.0), EnvelopePreset::Wave, 1.0).unwrap();
        (d, id, mesh, vec![sp])
    }

    #[test]
    fn expand_is_one_undoable_command() {
        let (mut d, id, mesh, orig) = setup();
        d.execute(Box::new(WarpExpand::new(id, mesh))).unwrap();
        assert_eq!(d.history.done().len(), 1);
        let paths = |d: &Document| source_paths(&d.graph, id).unwrap();
        assert!(paths(&d)[0].anchors.len() > 4);
        let rec = d.history.done()[0].serialize();
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert_eq!(paths(&d), orig);
    }

    #[test]
    fn live_warp_keeps_the_source_and_undoes_cleanly() {
        let (mut d, id, mesh, orig) = setup();
        let mut cmd = WarpLive::new(id, mesh);
        cmd.apply(&mut d.graph).unwrap();
        let result = cmd.result.unwrap();
        assert_eq!(source_paths(&d.graph, id).unwrap(), orig);
        assert!(!d.graph.get(id).unwrap().visible);
        assert!(source_paths(&d.graph, result).unwrap()[0].anchors.len() > 4);
        cmd.revert(&mut d.graph).unwrap();
        assert!(d.graph.get(result).is_none());
        assert!(d.graph.get(id).unwrap().visible);
        assert!(crate::deserialize_command(&Command::serialize(&cmd)).is_ok());
    }

    #[test]
    fn non_path_and_bad_mesh_fail() {
        let (mut d, id, mut mesh, _) = setup();
        let root = d.graph.root();
        assert!(WarpExpand::new(root, mesh.clone()).apply(&mut d.graph).is_err());
        mesh.points.pop();
        assert!(WarpExpand::new(id, mesh).apply(&mut d.graph).is_err());
    }
}
