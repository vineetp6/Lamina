//! Image Trace and Code Generator commands (Req 19, 20).
//!
//! * [`TraceImage`] adds one group holding a filled path per colour layer.
//! * [`CreateCode`] adds a Code node, a path whose geometry is derived from a [`CodeSpec`].
//! * [`SetCode`] regenerates a Code node after an edit. Invalid input is an error that leaves
//!   the previous code in place (Req 20.4).

use lamina_geom::codes::{generate, CodeKind, CodeSpec};
use lamina_geom::SubPath;
use lamina_scene::kurbo::Affine;
use lamina_scene::{Fill, FillRule, GeometryOp, Node, NodeId, NodeKind, Rgba, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_TRACE_IMAGE: u16 = 330;
pub const KIND_CREATE_CODE: u16 = 331;
pub const KIND_SET_CODE: u16 = 332;

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn black_fill() -> Fill {
    Fill { color: Rgba::BLACK, rule: FillRule::NonZero }
}

/// One traced colour layer, as produced by `lamina_geom::trace`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceLayerData {
    pub color: [u8; 3],
    pub paths: Vec<SubPath>,
}

/// Inserts the result of an Image Trace as a group of filled paths, darkest layer at the
/// bottom. `transform` maps pixel coordinates into the document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceImage {
    pub parent: NodeId,
    pub index: usize,
    pub name: String,
    pub layers: Vec<TraceLayerData>,
    pub transform: Affine,
    group: Option<NodeId>,
    removed: Option<SubtreeData>,
}

impl TraceImage {
    pub fn new(parent: NodeId, index: usize, name: impl Into<String>, layers: Vec<TraceLayerData>, transform: Affine) -> Self {
        Self { parent, index, name: name.into(), layers, transform, group: None, removed: None }
    }

    /// The group node once applied.
    pub fn group_id(&self) -> Option<NodeId> {
        self.group
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for TraceImage {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            g.restore(sub.into())?;
            self.removed = None;
            return Ok(());
        }
        if self.layers.is_empty() {
            return Err(CommandError::Invalid("the trace has no layers".into()));
        }
        if !self.transform.as_coeffs().iter().all(|c| c.is_finite()) {
            return Err(CommandError::Invalid("the trace transform is not finite".into()));
        }
        let mut group = Node::group(self.name.clone());
        group.transform = self.transform;
        let gid = g.insert(self.parent, self.index, group)?;
        for (i, layer) in self.layers.iter().enumerate() {
            let [r, gr, b] = layer.color;
            let fill = Fill {
                color: Rgba { r: f32::from(r) / 255.0, g: f32::from(gr) / 255.0, b: f32::from(b) / 255.0, a: 1.0 },
                rule: FillRule::EvenOdd,
            };
            let kind = NodeKind::VectorPath { subpaths: layer.paths.clone(), fill: Some(fill), stroke: None };
            let node = Node::new(format!("Trace {:02X}{:02X}{:02X}", r, gr, b), kind);
            if let Err(e) = g.insert(gid, i, node) {
                // Leave the graph as it was.
                g.remove(gid)?;
                return Err(e.into());
            }
        }
        self.group = Some(gid);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.group.ok_or_else(not_applied)?;
        self.removed = Some(g.remove(id)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_TRACE_IMAGE, self)
    }
}

fn code_name(kind: CodeKind) -> &'static str {
    match kind {
        CodeKind::Qr => "QR code",
        CodeKind::Code128 => "Code 128",
        CodeKind::Ean13 => "EAN-13",
        CodeKind::UpcA => "UPC-A",
    }
}

/// Inserts a Code node. Fails, adding nothing, when the text is invalid for the code type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateCode {
    pub parent: NodeId,
    pub index: usize,
    pub spec: CodeSpec,
    /// Placement of the new node.
    pub transform: Affine,
    node: Option<NodeId>,
    removed: Option<SubtreeData>,
}

impl CreateCode {
    pub fn new(parent: NodeId, index: usize, spec: CodeSpec) -> Self {
        Self { parent, index, spec, transform: Affine::IDENTITY, node: None, removed: None }
    }

    pub fn with_transform(mut self, transform: Affine) -> Self {
        self.transform = transform;
        self
    }

    /// The Code node once applied.
    pub fn node_id(&self) -> Option<NodeId> {
        self.node
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for CreateCode {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            g.restore(sub.into())?;
            self.removed = None;
            return Ok(());
        }
        let out = generate(&self.spec).map_err(|e| CommandError::Invalid(e.to_string()))?;
        let kind = NodeKind::VectorPath { subpaths: out.paths, fill: Some(black_fill()), stroke: None };
        let mut node = Node::new(code_name(self.spec.kind), kind);
        node.geometry_op = GeometryOp::Code { spec: self.spec.clone() };
        node.transform = self.transform;
        self.node = Some(g.insert(self.parent, self.index, node)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.node.ok_or_else(not_applied)?;
        self.removed = Some(g.remove(id)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CREATE_CODE, self)
    }
}

/// Regenerates a Code node from a new spec (text, type, error correction level, size).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetCode {
    pub id: NodeId,
    pub spec: CodeSpec,
    old: Option<(CodeSpec, Vec<SubPath>)>,
}

impl SetCode {
    pub fn new(id: NodeId, spec: CodeSpec) -> Self {
        Self { id, spec, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn code_node_mut(g: &mut SceneGraph, id: NodeId) -> Result<(&mut GeometryOp, &mut Vec<SubPath>)> {
    let node = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    match (&mut node.geometry_op, &mut node.kind) {
        (op @ GeometryOp::Code { .. }, NodeKind::VectorPath { subpaths, .. }) => Ok((op, subpaths)),
        _ => Err(CommandError::Invalid("node is not a code".into())),
    }
}

impl Command for SetCode {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        // Generate before touching the node so invalid input keeps the previous code.
        let out = generate(&self.spec).map_err(|e| CommandError::Invalid(e.to_string()))?;
        let (op, subpaths) = code_node_mut(g, self.id)?;
        let GeometryOp::Code { spec: old_spec } = std::mem::replace(op, GeometryOp::Code { spec: self.spec.clone() }) else {
            return Err(CommandError::Invalid("node is not a code".into()));
        };
        let old_paths = std::mem::replace(subpaths, out.paths);
        self.old = Some((old_spec, old_paths));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (spec, paths) = self.old.clone().ok_or_else(not_applied)?;
        let (op, subpaths) = code_node_mut(g, self.id)?;
        *op = GeometryOp::Code { spec };
        *subpaths = paths;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_CODE, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deserialize_command, Document};
    use lamina_geom::codes::EccLevel;
    use lamina_geom::trace::{trace, TracePreset};
    use lamina_scene::kurbo::Size;

    fn doc() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        (d, board)
    }

    fn paths_of(d: &Document, id: NodeId) -> Vec<SubPath> {
        match &d.graph.get(id).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => subpaths.clone(),
            _ => panic!("not a path"),
        }
    }

    #[test]
    fn trace_is_one_undoable_command() {
        let (mut d, board) = doc();
        let mut rgba = vec![255u8; 16 * 16 * 4];
        for y in 4..12 {
            for x in 4..12 {
                rgba[(y * 16 + x) * 4..][..3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let layers = trace(16, 16, &rgba, TracePreset::Monochrome { threshold: 128 }).unwrap();
        let data = layers.into_iter().map(|l| TraceLayerData { color: l.color, paths: l.paths }).collect();
        let before = d.graph.get(board).unwrap().clone();
        d.execute(Box::new(TraceImage::new(board, 0, "Trace", data, Affine::scale(2.0)))).unwrap();
        let group = d.graph.get(board).unwrap().children[0];
        let kids = d.graph.get(group).unwrap().children.clone();
        assert_eq!(kids.len(), 1);
        assert!(matches!(d.graph.get(kids[0]).unwrap().kind, NodeKind::VectorPath { fill: Some(_), .. }));
        d.undo().unwrap();
        assert_eq!(d.graph.get(board).unwrap(), &before);
        d.redo().unwrap();
        assert_eq!(d.graph.get(board).unwrap().children, vec![group]);
        assert!(d.execute(Box::new(TraceImage::new(board, 0, "Trace", vec![], Affine::IDENTITY))).is_err());
    }

    #[test]
    fn code_regenerates_and_keeps_previous_on_invalid_input() {
        let (mut d, board) = doc();
        d.execute(Box::new(CreateCode::new(board, 0, CodeSpec::new(CodeKind::Qr, "first")))).unwrap();
        let id = d.graph.get(board).unwrap().children[0];
        let first = paths_of(&d, id);
        assert!(!first.is_empty());

        d.execute(Box::new(SetCode::new(id, CodeSpec::new(CodeKind::Qr, "second text").with_ecc(EccLevel::H)))).unwrap();
        let second = paths_of(&d, id);
        assert_ne!(first, second);
        assert!(matches!(&d.graph.get(id).unwrap().geometry_op, GeometryOp::Code { spec } if spec.text == "second text"));

        // EAN-13 rejects letters. The node keeps its geometry and history gets no entry.
        let depth = d.history.done().len();
        let bad = SetCode::new(id, CodeSpec::new(CodeKind::Ean13, "abc"));
        assert!(d.execute(Box::new(bad)).is_err());
        assert_eq!(paths_of(&d, id), second);
        assert_eq!(d.history.done().len(), depth);

        d.undo().unwrap();
        assert_eq!(paths_of(&d, id), first);
        d.undo().unwrap();
        assert!(d.graph.get(board).unwrap().children.is_empty());
        d.redo().unwrap();
        assert_eq!(paths_of(&d, id), first);
        assert!(d.execute(Box::new(CreateCode::new(board, 0, CodeSpec::new(CodeKind::UpcA, "12")))).is_err());
    }

    #[test]
    fn records_round_trip() {
        let cmd = SetCode::new(NodeId(5), CodeSpec::new(CodeKind::Code128, "abc"));
        let rec = Command::serialize(&cmd);
        assert_eq!(rec.kind, KIND_SET_CODE);
        assert!(deserialize_command(&rec).is_ok());
        assert!(deserialize_command(&Command::serialize(&CreateCode::new(NodeId(1), 0, CodeSpec::new(CodeKind::Qr, "x")))).is_ok());
        assert!(deserialize_command(&Command::serialize(&TraceImage::new(NodeId(1), 0, "t", vec![], Affine::IDENTITY))).is_ok());
    }
}
