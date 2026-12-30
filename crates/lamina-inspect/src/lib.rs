//! lamina-inspect: the headless core of Inspect Mode (Req 54).
//!
//! Inspect is read-only. Everything here takes a [`DocumentModel`] by shared reference and
//! returns derived data; the only edits Inspect makes are annotations, which are
//! `ModelCommand`s in `lamina-doc`.
//!
//! * [`measure`]: distance redlines between two nodes and measurement pins between two points.
//! * [`tokens_view`]: the token path of every bound property, shown instead of the raw value.
//! * [`css`], [`layout_css`], [`tailwind`], [`svg`]: code snippets for a node.
//! * [`motion`]: cubic-bezier, `@keyframes`, `transition` and spring snippets from the
//!   prototype interactions of a node.
//! * [`annotations`]: spec pins with their position on the canvas.
//!
//! [`inspect_node`] runs all of them and returns one [`InspectReport`].

pub mod annotations;
pub mod css;
pub mod geom;
pub mod layout_css;
pub mod measure;
pub mod motion;
pub mod svg;
pub mod tailwind;
pub mod tokens_view;

use std::fmt;

use lamina_scene::{DocumentModel, NodeId};

pub use annotations::{all_pins, pins_in, AnnotationPin};
pub use css::Decl;
pub use geom::Resolved;
pub use measure::{measure_nodes, point_pin, Axis, Measurements, PointPin, Redline, RedlineKind};
pub use motion::{motion_specs, MotionSpec, SpringSpec};
pub use tokens_view::{property_rows, token_rows, PropertyRow, TokenRow};

/// Why a node could not be inspected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectError {
    MissingNode(NodeId),
    /// The node has no box (for example an empty group).
    NoBounds(NodeId),
    /// The snippet does not exist for this kind of node.
    Unsupported(String),
}

impl fmt::Display for InspectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InspectError::MissingNode(id) => write!(f, "node {} does not exist", id.0),
            InspectError::NoBounds(id) => write!(f, "node {} has no size", id.0),
            InspectError::Unsupported(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for InspectError {}

pub type Result<T> = std::result::Result<T, InspectError>;

/// Everything the Inspect panel shows for one node.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectReport {
    pub node: NodeId,
    pub name: String,
    /// World-space box: `x`, `y`, `width`, `height`.
    pub rect: [f64; 4],
    pub properties: Vec<PropertyRow>,
    pub tokens: Vec<TokenRow>,
    pub css: String,
    /// Flexbox or Grid rules for the children, when the node is an auto-layout frame.
    pub layout_css: Option<String>,
    pub tailwind: String,
    /// `None` when the node cannot be exported as SVG; see `svg_error`.
    pub svg: Option<String>,
    pub svg_error: Option<String>,
    pub motion: Vec<MotionSpec>,
    pub annotations: Vec<AnnotationPin>,
    /// Token bindings that could not be resolved.
    pub token_errors: Vec<String>,
}

/// Builds the full report for `id`.
pub fn inspect_node(model: &DocumentModel, id: NodeId) -> Result<InspectReport> {
    let resolved = geom::resolve(model);
    let node = model.graph.get(id).ok_or(InspectError::MissingNode(id))?;
    let rect = geom::world_rect(&resolved.graph, id).ok_or(InspectError::NoBounds(id))?;
    let decls = css::node_decls(model, &resolved, id)?;
    let (svg, svg_error) = match svg::node_svg(&resolved, id) {
        Ok(s) => (Some(s), None),
        Err(e) => (None, Some(e.to_string())),
    };
    Ok(InspectReport {
        node: id,
        name: node.name.clone(),
        rect: [rect.x0, rect.y0, rect.width(), rect.height()],
        properties: property_rows(model, &resolved, id),
        tokens: token_rows(model, id),
        css: css::render_css(&css::class_name(&node.name), &decls),
        layout_css: layout_css::layout_snippet(model, &resolved, id),
        tailwind: tailwind::classes(&decls),
        svg,
        svg_error,
        motion: motion_specs(model, id),
        annotations: pins_in(model, &resolved, id),
        token_errors: resolved.token_errors.iter().filter(|(n, _)| *n == id).map(|(_, e)| e.clone()).collect(),
    })
}
