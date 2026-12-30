//! Connector and Section commands (Req 49). A Connector node keeps only its anchors, style and
//! label settings. Its geometry is derived from the frames it joins (see
//! `lamina_layout::connectors`), so these commands never store a route.

use lamina_layout::connectors::{has_port, node_world_rect, SITE_COUNT};
use lamina_scene::kurbo::Affine;
use lamina_scene::{ConnectorAnchor, ConnectorProps, ConnectorStyle, Node, NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_CREATE_CONNECTOR: u16 = 760;
pub const KIND_SET_CONNECTOR_ENDS: u16 = 761;
pub const KIND_SET_CONNECTOR_STYLE: u16 = 762;
pub const KIND_CREATE_SECTION: u16 = 763;
pub const KIND_SET_SECTION_COLLAPSED: u16 = 764;

fn invalid(msg: impl Into<String>) -> CommandError {
    CommandError::Invalid(msg.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

/// Checks that an anchor points at something that can be resolved now.
fn check_anchor(g: &SceneGraph, a: &ConnectorAnchor) -> Result<()> {
    match a {
        ConnectorAnchor::Point { x, y } if !(x.is_finite() && y.is_finite()) => Err(invalid("the connector point must be finite")),
        ConnectorAnchor::Point { .. } => Ok(()),
        ConnectorAnchor::Node { node, site } => {
            if *site >= SITE_COUNT {
                return Err(invalid("a frame edge site is 0 (top), 1 (right), 2 (bottom) or 3 (left)"));
            }
            check_attachable(g, *node)
        }
        ConnectorAnchor::Port { node, name } => {
            check_attachable(g, *node)?;
            if has_port(g, *node, name) {
                Ok(())
            } else {
                Err(invalid(format!("the frame has no port named {name}")))
            }
        }
    }
}

fn check_attachable(g: &SceneGraph, node: NodeId) -> Result<()> {
    let n = g.get(node).ok_or(CommandError::MissingNode(node))?;
    if matches!(n.kind, NodeKind::Connector { .. }) || node_world_rect(g, node).is_none() {
        return Err(invalid("a connector can attach to a frame, artboard, page, group or shape"));
    }
    Ok(())
}

fn connector_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut NodeKind> {
    match g.get_mut(id) {
        Some(n) if matches!(n.kind, NodeKind::Connector { .. }) => Ok(&mut n.kind),
        Some(_) => Err(invalid("the node is not a connector")),
        None => Err(CommandError::MissingNode(id)),
    }
}

/// Adds a connector at the end of the root. Connectors are top level so they can join frames
/// on different artboards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateConnector {
    pub from: ConnectorAnchor,
    pub to: ConnectorAnchor,
    pub style: ConnectorStyle,
    pub props: ConnectorProps,
    pub name: String,
    inserted: Option<NodeId>,
    removed: Option<SubtreeData>,
}

impl CreateConnector {
    pub fn new(from: ConnectorAnchor, to: ConnectorAnchor, style: ConnectorStyle) -> Self {
        Self { from, to, style, props: ConnectorProps::default(), name: "Connector".into(), inserted: None, removed: None }
    }

    /// The connector node once applied.
    pub fn connector(&self) -> Option<NodeId> {
        self.inserted
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for CreateConnector {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            g.restore(sub.into())?;
            self.removed = None;
            return Ok(());
        }
        check_anchor(g, &self.from)?;
        check_anchor(g, &self.to)?;
        let node = Node::new(
            self.name.clone(),
            NodeKind::Connector { from: self.from.clone(), to: self.to.clone(), style: self.style, props: self.props.clone() },
        );
        let at = g.get(g.root()).map_or(0, |r| r.children.len());
        self.inserted = Some(g.insert(g.root(), at, node)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.inserted.ok_or_else(not_applied)?;
        self.removed = Some(g.remove(id)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CREATE_CONNECTOR, self)
    }
}

/// Re-attaches one or both ends of a connector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetConnectorEnds {
    pub id: NodeId,
    pub from: Option<ConnectorAnchor>,
    pub to: Option<ConnectorAnchor>,
    old: Option<(ConnectorAnchor, ConnectorAnchor)>,
}

impl SetConnectorEnds {
    pub fn new(id: NodeId, from: Option<ConnectorAnchor>, to: Option<ConnectorAnchor>) -> Self {
        Self { id, from, to, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetConnectorEnds {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        for a in self.from.iter().chain(self.to.iter()) {
            check_anchor(g, a)?;
        }
        let NodeKind::Connector { from, to, .. } = connector_mut(g, self.id)? else { return Err(not_applied()) };
        let before = (from.clone(), to.clone());
        if let Some(a) = &self.from {
            *from = a.clone();
        }
        if let Some(a) = &self.to {
            *to = a.clone();
        }
        self.old = Some(before);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (of, ot) = self.old.clone().ok_or_else(not_applied)?;
        let NodeKind::Connector { from, to, .. } = connector_mut(g, self.id)? else { return Err(not_applied()) };
        *from = of;
        *to = ot;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_CONNECTOR_ENDS, self)
    }
}

/// Sets the routing style and, when given, the label and arrowheads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetConnectorStyle {
    pub id: NodeId,
    pub style: ConnectorStyle,
    pub props: Option<ConnectorProps>,
    old: Option<(ConnectorStyle, ConnectorProps)>,
}

impl SetConnectorStyle {
    pub fn new(id: NodeId, style: ConnectorStyle, props: Option<ConnectorProps>) -> Self {
        Self { id, style, props, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetConnectorStyle {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let NodeKind::Connector { style, props, .. } = connector_mut(g, self.id)? else { return Err(not_applied()) };
        let before = (*style, props.clone());
        *style = self.style;
        if let Some(p) = &self.props {
            *props = p.clone();
        }
        self.old = Some(before);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (os, op) = self.old.clone().ok_or_else(not_applied)?;
        let NodeKind::Connector { style, props, .. } = connector_mut(g, self.id)? else { return Err(not_applied()) };
        *style = os;
        *props = op;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_CONNECTOR_STYLE, self)
    }
}

/// Where a member was before it moved into a Section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Placement {
    id: NodeId,
    parent: NodeId,
    index: usize,
    transform: Affine,
}

/// Creates a labelled Section at the end of the root and moves `members` into it, keeping their
/// world position. Members must be nodes that may sit inside a container, so Artboards and
/// Pages stay where they are.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateSection {
    pub label: String,
    pub members: Vec<NodeId>,
    inserted: Option<NodeId>,
    placed: Vec<Placement>,
    removed: Option<SubtreeData>,
}

impl CreateSection {
    pub fn new(label: impl Into<String>, members: Vec<NodeId>) -> Self {
        Self { label: label.into(), members, inserted: None, placed: Vec::new(), removed: None }
    }

    /// The section node once applied.
    pub fn section(&self) -> Option<NodeId> {
        self.inserted
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }

    fn move_members(&mut self, g: &mut SceneGraph, section: NodeId) -> Result<()> {
        let mut placed: Vec<Placement> = Vec::new();
        for (i, id) in self.members.iter().enumerate() {
            let n = g.get(*id).ok_or(CommandError::MissingNode(*id))?;
            let parent = n.parent.ok_or_else(|| invalid("the root cannot join a section"))?;
            let index = g.get(parent).and_then(|p| p.children.iter().position(|c| c == id)).ok_or(CommandError::MissingNode(*id))?;
            placed.push(Placement { id: *id, parent, index, transform: n.transform });
            if let Err(e) = g.reparent(*id, section, i) {
                Self::put_back(g, &placed[..placed.len() - 1]);
                return Err(e.into());
            }
        }
        self.placed = placed;
        Ok(())
    }

    fn put_back(g: &mut SceneGraph, placed: &[Placement]) {
        for p in placed.iter().rev() {
            if g.reparent(p.id, p.parent, p.index).is_ok() {
                if let Some(n) = g.get_mut(p.id) {
                    n.transform = p.transform;
                }
            }
        }
    }
}

impl Command for CreateSection {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            // Redo: the section comes back with its members inside it.
            let section = self.inserted.ok_or_else(not_applied)?;
            g.restore(sub.into())?;
            if let Err(e) = self.move_members(g, section) {
                let _ = g.remove(section);
                return Err(e);
            }
            self.removed = None;
            return Ok(());
        }
        if self.label.trim().is_empty() {
            return Err(invalid("a section needs a label"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for m in &self.members {
            let n = g.get(*m).ok_or(CommandError::MissingNode(*m))?;
            if n.kind.is_top_level() {
                return Err(invalid("artboards, pages, sections and connectors cannot be moved into a section"));
            }
            if !seen.insert(*m) {
                return Err(invalid("a member is listed twice"));
            }
        }
        let at = g.get(g.root()).map_or(0, |r| r.children.len());
        let section = g.insert(g.root(), at, Node::new(self.label.clone(), NodeKind::Section { label: self.label.clone(), collapsed: false }))?;
        if let Err(e) = self.move_members(g, section) {
            let _ = g.remove(section);
            return Err(e);
        }
        self.inserted = Some(section);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let section = self.inserted.ok_or_else(not_applied)?;
        // Members go home first so the user's nodes are never lost with the section.
        Self::put_back(g, &self.placed);
        self.removed = Some(g.remove(section)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CREATE_SECTION, self)
    }
}

/// Collapses or expands a Section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetSectionCollapsed {
    pub id: NodeId,
    pub collapsed: bool,
    old: Option<bool>,
}

impl SetSectionCollapsed {
    pub fn new(id: NodeId, collapsed: bool) -> Self {
        Self { id, collapsed, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn section_flag(g: &mut SceneGraph, id: NodeId) -> Result<&mut bool> {
    match g.get_mut(id) {
        Some(Node { kind: NodeKind::Section { collapsed, .. }, .. }) => Ok(collapsed),
        Some(_) => Err(invalid("the node is not a section")),
        None => Err(CommandError::MissingNode(id)),
    }
}

impl Command for SetSectionCollapsed {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let flag = section_flag(g, self.id)?;
        self.old = Some(*flag);
        *flag = self.collapsed;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        *section_flag(g, self.id)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_SECTION_COLLAPSED, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_scene::kurbo::Size;

    fn frame_doc() -> (Document, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("a", Size::new(500.0, 500.0))).unwrap();
        let f = |d: &mut Document, x: f64| {
            let mut n = Node::new("f", NodeKind::Frame { size: Size::new(50.0, 50.0), clip: false, constraints: None, layout: None });
            n.transform = Affine::translate((x, 0.0));
            d.graph.insert(board, 0, n).unwrap()
        };
        let a = f(&mut d, 0.0);
        let b = f(&mut d, 200.0);
        (d, a, b)
    }

    #[test]
    fn connector_commands_round_trip_through_undo_and_records() {
        let (mut d, a, b) = frame_doc();
        let mut c = CreateConnector::new(
            ConnectorAnchor::Node { node: a, site: 1 },
            ConnectorAnchor::Node { node: b, site: 3 },
            ConnectorStyle::Elbow,
        );
        c.props.label = "next".into();
        d.execute(Box::new(c)).unwrap();
        let cid = *d.graph.get(d.graph.root()).unwrap().children.last().unwrap();
        let before = d.graph.get(cid).unwrap().clone();

        d.execute(Box::new(SetConnectorStyle::new(cid, ConnectorStyle::Curved, None))).unwrap();
        d.execute(Box::new(SetConnectorEnds::new(cid, None, Some(ConnectorAnchor::Point { x: 9.0, y: 9.0 })))).unwrap();
        let NodeKind::Connector { style, to, props, .. } = &d.graph.get(cid).unwrap().kind else { panic!() };
        assert_eq!((*style, to.clone(), props.label.as_str()), (ConnectorStyle::Curved, ConnectorAnchor::Point { x: 9.0, y: 9.0 }, "next"));
        d.undo().unwrap();
        d.undo().unwrap();
        assert_eq!(d.graph.get(cid).unwrap(), &before);
        d.undo().unwrap();
        assert!(d.graph.get(cid).is_none());
        d.redo().unwrap();
        assert_eq!(d.graph.get(cid).unwrap(), &before);

        let rec = Command::serialize(&SetConnectorStyle::new(cid, ConnectorStyle::Straight, None));
        assert_eq!(rec.kind, KIND_SET_CONNECTOR_STYLE);
        assert!(crate::deserialize_command(&rec).is_ok());
    }

    #[test]
    fn connector_rejects_bad_anchors() {
        let (mut d, a, _) = frame_doc();
        let bad_site = CreateConnector::new(ConnectorAnchor::Node { node: a, site: 4 }, ConnectorAnchor::Point { x: 0.0, y: 0.0 }, ConnectorStyle::Elbow);
        assert!(d.execute(Box::new(bad_site)).is_err());
        let bad_port = CreateConnector::new(ConnectorAnchor::Port { node: a, name: "x".into() }, ConnectorAnchor::Point { x: 0.0, y: 0.0 }, ConnectorStyle::Elbow);
        assert!(d.execute(Box::new(bad_port)).is_err());
        let gone = CreateConnector::new(ConnectorAnchor::Node { node: NodeId(9999), site: 0 }, ConnectorAnchor::Point { x: 0.0, y: 0.0 }, ConnectorStyle::Elbow);
        assert!(d.execute(Box::new(gone)).is_err());
    }

    #[test]
    fn section_groups_members_collapses_and_undoes() {
        let (mut d, a, b) = frame_doc();
        let board = d.graph.get(a).unwrap().parent.unwrap();
        let world_b = d.graph.world_transform(b);
        let cmd = CreateSection::new("Login flow", vec![a, b]);
        d.execute(Box::new(cmd)).unwrap();
        let sec = *d.graph.get(d.graph.root()).unwrap().children.last().unwrap();
        assert_eq!(d.graph.get(a).unwrap().parent, Some(sec));
        assert_eq!(d.graph.world_transform(b), world_b);

        d.execute(Box::new(SetSectionCollapsed::new(sec, true))).unwrap();
        assert!(d.graph.collapsed_section(sec));
        let rows = d.graph.layer_rows_collapsed();
        assert!(rows.iter().any(|r| r.id == sec && r.collapsed == Some(true)));
        assert!(rows.iter().all(|r| r.id != a && r.id != b));
        assert!(d.graph.layer_rows().iter().any(|r| r.id == a));
        d.undo().unwrap();
        assert!(!d.graph.collapsed_section(sec));

        d.undo().unwrap();
        assert!(d.graph.get(sec).is_none());
        assert_eq!(d.graph.get(a).unwrap().parent, Some(board));
        assert_eq!(d.graph.get(b).unwrap().parent, Some(board));
        assert_eq!(d.graph.world_transform(b), world_b);
        d.redo().unwrap();
        assert_eq!(d.graph.get(a).unwrap().parent, Some(sec));
    }

    #[test]
    fn section_rejects_artboards_and_blank_labels() {
        let (mut d, a, _) = frame_doc();
        let board = d.graph.get(a).unwrap().parent.unwrap();
        assert!(d.execute(Box::new(CreateSection::new("x", vec![board]))).is_err());
        assert!(d.execute(Box::new(CreateSection::new("  ", vec![a]))).is_err());
        assert_eq!(d.graph.get(a).unwrap().parent, Some(board));
    }
}
