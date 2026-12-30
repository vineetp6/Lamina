//! Connectors, Sections and Wireframe Mode bridge (Req 49).
//!
//! Connector geometry is never stored or sent as a route: the renderer derives it from the
//! frames on every frame. The list below only reports the anchors, the style and where the
//! label sits, which is derived here the same way.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::connector_cmd::{CreateConnector, CreateSection, SetConnectorEnds, SetConnectorStyle, SetSectionCollapsed};
use lamina_doc::Command;
use lamina_layout::connectors::{connector_geometry, node_world_rect};
use lamina_scene::kurbo::{Point, Rect};
use lamina_scene::{ConnectorAnchor, ConnectorProps, ConnectorStyle, NodeKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// One end of a connector. `site` is 0 top, 1 right, 2 bottom, 3 left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum ConnectorAnchorDto {
    Point { x: f64, y: f64 },
    Node { node: NodeIdDto, site: u8 },
    Port { node: NodeIdDto, name: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ConnectorStyleDto {
    Straight,
    Elbow,
    Curved,
}

impl From<ConnectorStyleDto> for ConnectorStyle {
    fn from(s: ConnectorStyleDto) -> Self {
        match s {
            ConnectorStyleDto::Straight => Self::Straight,
            ConnectorStyleDto::Elbow => Self::Elbow,
            ConnectorStyleDto::Curved => Self::Curved,
        }
    }
}

impl From<ConnectorStyle> for ConnectorStyleDto {
    fn from(s: ConnectorStyle) -> Self {
        match s {
            ConnectorStyle::Straight => Self::Straight,
            ConnectorStyle::Elbow => Self::Elbow,
            ConnectorStyle::Curved => Self::Curved,
        }
    }
}

fn anchor_in(a: ConnectorAnchorDto) -> ConnectorAnchor {
    match a {
        ConnectorAnchorDto::Point { x, y } => ConnectorAnchor::Point { x, y },
        ConnectorAnchorDto::Node { node, site } => ConnectorAnchor::Node { node: node_id_in(node), site },
        ConnectorAnchorDto::Port { node, name } => ConnectorAnchor::Port { node: node_id_in(node), name },
    }
}

fn anchor_out(a: &ConnectorAnchor) -> Result<ConnectorAnchorDto> {
    Ok(match a {
        ConnectorAnchor::Point { x, y } => ConnectorAnchorDto::Point { x: *x, y: *y },
        ConnectorAnchor::Node { node, site } => ConnectorAnchorDto::Node { node: node_id_out(*node)?, site: *site },
        ConnectorAnchor::Port { node, name } => ConnectorAnchorDto::Port { node: node_id_out(*node)?, name: name.clone() },
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ConnectorDto {
    pub id: NodeIdDto,
    pub name: String,
    pub from: ConnectorAnchorDto,
    pub to: ConnectorAnchorDto,
    pub style: ConnectorStyleDto,
    pub label: String,
    pub arrow_start: bool,
    pub arrow_end: bool,
    /// Whether both ends currently resolve. An unresolved connector is not drawn.
    pub resolved: bool,
    /// World position of the label, when resolved.
    pub label_at: Option<[f64; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SectionBoxDto {
    pub id: NodeIdDto,
    pub label: String,
    pub collapsed: bool,
    /// World bounds `[x, y, width, height]` of the section content, when it has any.
    pub bounds: Option<[f64; 4]>,
    pub children: u32,
}

/// Node kinds a connector end can be dropped on.
fn is_frame_like(k: &NodeKind) -> bool {
    matches!(k, NodeKind::Frame { .. } | NodeKind::Artboard { .. } | NodeKind::Page { .. })
}

/// Nearest edge of `r` to `p`: 0 top, 1 right, 2 bottom, 3 left.
fn nearest_site(r: Rect, p: Point) -> u8 {
    let d = [(p.y - r.y0).abs(), (p.x - r.x1).abs(), (p.y - r.y1).abs(), (p.x - r.x0).abs()];
    let mut best = 0;
    for (i, v) in d.iter().enumerate() {
        if *v < d[best] {
            best = i;
        }
    }
    best as u8
}

impl AppCore {
    fn run_graph_cmd(&mut self, cmd: Box<dyn Command>) -> Result<()> {
        let before = self.marker();
        let result = self.doc.execute(cmd);
        self.after_edit(before);
        result.map_err(Into::into)
    }

    /// The frame-like node under the world point and its edge midpoint nearest to it. The
    /// smallest frame wins, so a frame inside a frame is found first. `tolerance` widens each
    /// frame so the edge itself is easy to hit.
    pub fn connector_anchor_at(&self, x: f64, y: f64, tolerance: f64) -> Result<Option<ConnectorAnchorDto>> {
        if !x.is_finite() || !y.is_finite() || !tolerance.is_finite() {
            return Err(BridgeError::invalid("the point must be finite"));
        }
        let p = Point::new(x, y);
        let tol = tolerance.max(0.0);
        let hit = self
            .doc
            .graph
            .iter()
            .filter(|n| n.visible && is_frame_like(&n.kind))
            .filter_map(|n| node_world_rect(&self.doc.graph, n.id).map(|r| (n.id, r)))
            .filter(|(_, r)| r.inflate(tol, tol).contains(p))
            .min_by(|a, b| (a.1.area()).total_cmp(&b.1.area()));
        match hit {
            Some((id, r)) => Ok(Some(ConnectorAnchorDto::Node { node: node_id_out(id)?, site: nearest_site(r, p) })),
            None => Ok(None),
        }
    }

    /// Joins two ends with a connector.
    pub fn connector_create(&mut self, from: ConnectorAnchorDto, to: ConnectorAnchorDto, style: ConnectorStyleDto) -> Result<NodeIdDto> {
        let cmd = CreateConnector::new(anchor_in(from), anchor_in(to), style.into());
        // Read the id back after the command has run.
        let (probe, out) = super::model::Probe::new(cmd, CreateConnector::connector);
        self.run_graph_cmd(Box::new(probe))?;
        let id = super::model::take(&out).flatten().ok_or_else(|| BridgeError::internal("the connector was not created"))?;
        node_id_out(id)
    }

    /// Re-attaches one or both ends.
    pub fn connector_set_ends(&mut self, id: NodeIdDto, from: Option<ConnectorAnchorDto>, to: Option<ConnectorAnchorDto>) -> Result<()> {
        self.run_graph_cmd(Box::new(SetConnectorEnds::new(node_id_in(id), from.map(anchor_in), to.map(anchor_in))))
    }

    /// Sets the style and, for each value given, the label and arrowheads.
    pub fn connector_set_style(
        &mut self,
        id: NodeIdDto,
        style: ConnectorStyleDto,
        label: Option<String>,
        arrow_start: Option<bool>,
        arrow_end: Option<bool>,
    ) -> Result<()> {
        let nid = node_id_in(id);
        let current = match self.doc.graph.get(nid).map(|n| &n.kind) {
            Some(NodeKind::Connector { props, .. }) => props.clone(),
            Some(_) => return Err(BridgeError::invalid("the node is not a connector")),
            None => return Err(BridgeError::invalid("the connector does not exist")),
        };
        let props = ConnectorProps {
            label: label.unwrap_or(current.label),
            arrow_start: arrow_start.unwrap_or(current.arrow_start),
            arrow_end: arrow_end.unwrap_or(current.arrow_end),
        };
        self.run_graph_cmd(Box::new(SetConnectorStyle::new(nid, style.into(), Some(props))))
    }

    /// Every connector with its anchors and settings.
    pub fn connectors_list(&self) -> Result<Vec<ConnectorDto>> {
        let g = &self.doc.graph;
        let mut out = Vec::new();
        for n in g.iter() {
            let NodeKind::Connector { from, to, style, props } = &n.kind else { continue };
            let geo = connector_geometry(g, n.id);
            out.push(ConnectorDto {
                id: node_id_out(n.id)?,
                name: n.name.clone(),
                from: anchor_out(from)?,
                to: anchor_out(to)?,
                style: (*style).into(),
                label: props.label.clone(),
                arrow_start: props.arrow_start,
                arrow_end: props.arrow_end,
                resolved: geo.is_some(),
                label_at: geo.map(|g| [g.label_at.x, g.label_at.y]),
            });
        }
        Ok(out)
    }

    /// Creates a Section holding `members`.
    pub fn section_create(&mut self, label: String, members: Vec<NodeIdDto>) -> Result<NodeIdDto> {
        let cmd = CreateSection::new(label, members.into_iter().map(node_id_in).collect());
        let (probe, out) = super::model::Probe::new(cmd, CreateSection::section);
        self.run_graph_cmd(Box::new(probe))?;
        let id = super::model::take(&out).flatten().ok_or_else(|| BridgeError::internal("the section was not created"))?;
        node_id_out(id)
    }

    /// Collapses or expands a Section.
    pub fn section_set_collapsed(&mut self, id: NodeIdDto, collapsed: bool) -> Result<()> {
        self.run_graph_cmd(Box::new(SetSectionCollapsed::new(node_id_in(id), collapsed)))
    }

    /// Every user Section with its label, state and world bounds.
    pub fn sections_list(&self) -> Result<Vec<SectionBoxDto>> {
        let g = &self.doc.graph;
        let mut out = Vec::new();
        for n in g.iter() {
            let NodeKind::Section { label, collapsed } = &n.kind else { continue };
            // Sections with a role are internal (symbol library, layout settings).
            if n.a11y.role.is_some() {
                continue;
            }
            out.push(SectionBoxDto {
                id: node_id_out(n.id)?,
                label: label.clone(),
                collapsed: *collapsed,
                bounds: node_world_rect(g, n.id).map(|r| [r.x0, r.y0, r.width(), r.height()]),
                children: u32::try_from(n.children.len()).unwrap_or(u32::MAX),
            });
        }
        Ok(out)
    }

    /// Turns Wireframe Mode on or off. A view option: the document is not touched.
    pub fn set_wireframe(&mut self, enabled: bool) {
        self.builder.set_wireframe(enabled);
    }

    pub fn wireframe(&self) -> bool {
        self.builder.wireframe()
    }

    /// Sets up the viewport builder for prototyping features.
    pub(super) fn init_prototype_view(&mut self) {
        self.builder.set_honor_collapsed(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::Node;

    fn frame(c: &mut AppCore, x: f64) -> NodeIdDto {
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut n = Node::new("f", NodeKind::Frame { size: Size::new(100.0, 60.0), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((x, 100.0));
        let id = c.doc.graph.insert(board, 0, n).unwrap();
        node_id_out(id).unwrap()
    }

    #[test]
    fn connector_follows_a_moved_frame_and_undoes() {
        let mut c = AppCore::new();
        let (a, b) = (frame(&mut c, 0.0), frame(&mut c, 400.0));
        let id = c
            .connector_create(
                ConnectorAnchorDto::Node { node: a, site: 1 },
                ConnectorAnchorDto::Node { node: b, site: 3 },
                ConnectorStyleDto::Elbow,
            )
            .unwrap();
        let first = c.connectors_list().unwrap().remove(0);
        assert!(first.resolved && first.id == id);
        c.doc.graph.get_mut(node_id_in(b)).unwrap().transform = Affine::translate((400.0, 300.0));
        let moved = c.connectors_list().unwrap().remove(0);
        assert_ne!(first.label_at, moved.label_at, "the label follows the frames");

        c.connector_set_style(id, ConnectorStyleDto::Curved, Some("go".into()), None, Some(false)).unwrap();
        let s = c.connectors_list().unwrap().remove(0);
        assert_eq!((s.style, s.label.as_str(), s.arrow_end), (ConnectorStyleDto::Curved, "go", false));
        c.undo_any().unwrap();
        assert_eq!(c.connectors_list().unwrap()[0].style, ConnectorStyleDto::Elbow);
        c.undo_any().unwrap();
        assert!(c.connectors_list().unwrap().is_empty());
    }

    #[test]
    fn anchor_at_picks_the_smallest_frame_and_nearest_edge() {
        let mut c = AppCore::new();
        let a = frame(&mut c, 0.0);
        let hit = c.connector_anchor_at(99.0, 130.0, 4.0).unwrap();
        assert_eq!(hit, Some(ConnectorAnchorDto::Node { node: a, site: 1 }));
        assert!(c.connector_anchor_at(5000.0, 5000.0, 4.0).unwrap().is_none());
    }

    #[test]
    fn sections_collapse_hide_layers_and_wireframe_is_a_view_option() {
        let mut c = AppCore::new();
        let a = frame(&mut c, 0.0);
        let sec = c.section_create("Flow".into(), vec![a]).unwrap();
        c.section_set_collapsed(sec, true).unwrap();
        let rows = c.get_layers().unwrap();
        assert!(rows.iter().any(|r| r.id == sec && r.collapsed == Some(true)));
        assert!(rows.iter().all(|r| r.id != a));
        let list = c.sections_list().unwrap();
        assert_eq!((list[0].label.as_str(), list[0].collapsed, list[0].children), ("Flow", true, 1));
        assert!(list[0].bounds.is_some());

        let before = c.doc.graph.clone();
        c.set_wireframe(true);
        assert!(c.wireframe());
        assert_eq!(c.doc.graph, before);
    }
}
