//! lamina-scene: the Unified Scene Graph (arena, Node types, structural operations).
//!
//! Nodes live in an ordered arena keyed by [`NodeId`], a monotonically allocated
//! integer that never changes during a Node's life and can be restored exactly
//! when a removed subtree is put back (needed for undo).

use std::collections::BTreeMap;
use std::fmt;

use kurbo::{Affine, BezPath, ParamCurveNearest, Point, Rect, Shape, Size};
use lamina_geom::SubPath;
use serde::{Deserialize, Serialize};

mod adjustment;
mod annotation;
mod appearance;
mod cycles;
mod effects;
mod geometry_op;
mod model;
mod node_props;
mod pattern_fill;
mod proto;
mod purge;
mod resolved;
mod text;
mod types;
mod width_profile;

pub use kurbo;
pub use lamina_geom;
pub use adjustment::{
    identity_curve, AdjustmentKind, ColorRange, CurvePoint, GradientStop, Lut3d, SelectiveRange, MAX_LUT_SIZE,
};
pub use annotation::{Annotation, AnnotationId, AnnotationKind, AnnotationStatus};
pub use appearance::{effective_items, AppearanceItem, AppearanceStroke, ItemKind, ItemRef};
pub use cycles::{alias_would_cycle, find_alias_cycle, find_instance_cycle};
pub use effects::{FilterSpec, FrequencyPart, RadialKind, StrokeSide, StyleColor, StyleSpec, MAX_EFFECT_EXTENT};
pub use geometry_op::GeometryOp;
pub use model::*;
pub use node_props::{apply_node_property, format_hex_color, format_transform, parse_hex_color, validate_node_property, NODE_PROPERTIES};
pub use pattern_fill::PatternFill;
pub mod symbols;
mod production;
pub use production::{dieline_tag, dielines, is_production_layer, production_tag};
pub use proto::{Action, BinOp, Direction, Easing, Expr, OverlayPosition, ProtoValue, Transition, Trigger, VarType};
pub use purge::{purge_refs, purge_refs_with_worlds, restore_refs, PurgedRefs};
pub use resolved::{join_path, ResolvedNode};
pub use text::*;
pub use types::*;
pub use width_profile::{SavedWidthProfile, WidthProfileId};
mod slices;
pub use slices::{output_size, Slice, SliceFormat, SliceId, SliceOutput, SliceScale, SliceSource, BASE_DPI, MAX_OUTPUT_SIDE};

/// Stable, unique Node identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId(pub u64);

impl NodeId {
    /// Placeholder carried by a Node that has not been inserted yet.
    pub const UNASSIGNED: NodeId = NodeId(u64::MAX);
}

/// sRGB colour with alpha, components in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    pub color: Rgba,
    pub rule: FillRule,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub color: Rgba,
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
}

impl Stroke {
    pub fn new(color: Rgba, width: f64) -> Self {
        Self { color, width, cap: Cap::Butt, join: Join::Miter, miter_limit: 4.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    Artboard { size: Size },
    Group,
    VectorPath {
        subpaths: Vec<SubPath>,
        fill: Option<Fill>,
        stroke: Option<Stroke>,
    },
    Page { spread: Option<SpreadId>, parent_page: Option<NodeId>, overrides: Vec<Override> },
    Frame { size: Size, clip: bool, constraints: Option<Pin>, layout: Option<AutoLayout> },
    Section { label: String, collapsed: bool },
    RasterLayer { image: BlobRef, tiles: TileMeta, alpha_lock: bool },
    SmartContainer { content: ContentRef, filters: Vec<SmartFilter>, warp: Option<PerspectiveWarp> },
    Adjustment { kind: AdjustmentKind },
    TextFrame { story: StoryId, column: ColumnSpec, auto_size: AutoSize, thread_next: Option<NodeId> },
    Component { variants: VariantMatrix, props: Vec<PropDef>, slots: Vec<SlotDef> },
    Instance {
        component: NodeId,
        variant: VariantSel,
        overrides: Vec<Override>,
        prop_values: Vec<PropValue>,
        slots: Vec<SlotFill>,
    },
    SymbolInstance { symbol: SymbolId, tint: Option<Rgba>, overrides: Vec<Override> },
    Connector { from: ConnectorAnchor, to: ConnectorAnchor, style: ConnectorStyle, #[serde(default)] props: ConnectorProps },
    Dieline { tag: DielineTag },
    Table { grid: TableGrid },
}

impl NodeKind {
    /// Whether Nodes of this kind may have children.
    pub fn is_container(&self) -> bool {
        matches!(
            self,
            NodeKind::Artboard { .. }
                | NodeKind::Group
                | NodeKind::Page { .. }
                | NodeKind::Frame { .. }
                | NodeKind::Section { .. }
                | NodeKind::Component { .. }
                | NodeKind::Instance { .. }
                | NodeKind::Dieline { .. }
        )
    }

    /// Whether Nodes of this kind live directly under the root (and nowhere else).
    pub fn is_top_level(&self) -> bool {
        matches!(self, NodeKind::Artboard { .. } | NodeKind::Page { .. } | NodeKind::Section { .. } | NodeKind::Connector { .. })
    }
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
    /// Local transform (relative to the parent).
    pub transform: Affine,
    pub visible: bool,
    pub locked: bool,
    pub parent: Option<NodeId>,
    /// Z-order, bottom to top.
    pub children: Vec<NodeId>,
    // Fields below were added in schema v2. They come last and carry serde defaults so
    // v1 files (which lack them) still open.
    /// Layer opacity, `0.0..=1.0`.
    #[serde(default = "one")]
    pub opacity: f32,
    /// Fill opacity, separate from layer opacity.
    #[serde(default = "one")]
    pub fill_opacity: f32,
    #[serde(default)]
    pub blend: BlendMode,
    #[serde(default)]
    pub mask: Option<MaskRef>,
    #[serde(default)]
    pub appearance: Appearance,
    #[serde(default)]
    pub a11y: A11yMeta,
    #[serde(default)]
    pub bindings: Vec<TokenBinding>,
    #[serde(default)]
    pub mode_override: Option<ModeRef>,
    #[serde(default)]
    pub swatch_bindings: Vec<SwatchBinding>,
    /// Variable-width stroke profile (Req 13). When set on a Vector_Path with a stroke, the
    /// stroke is drawn and exported as a filled outline.
    #[serde(default)]
    pub width_profile: Option<lamina_geom::width::WidthProfile>,
    /// How this Vector_Path's geometry is derived (Req 10.2). `Plain` for hand-made paths.
    #[serde(default)]
    pub geometry_op: GeometryOp,
    /// Story text of a TextFrame (Req 35). None for every other kind.
    #[serde(default)]
    pub text: Option<TextContent>,
    /// How text of other frames wraps around this node (Req 37.5).
    #[serde(default)]
    pub text_wrap: TextWrap,
    /// Overprint flags for this node's fill and stroke (Req 40.1). Default: knockout.
    #[serde(default)]
    pub overprint: Overprint,
    /// Participation in the parent frame's auto-layout (Req 41).
    #[serde(default)]
    pub layout_item: LayoutItem,
}

impl Node {
    /// Create a detached Node. `id`, `parent` and `children` are set by the graph.
    pub fn new(name: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            id: NodeId::UNASSIGNED,
            name: name.into(),
            kind,
            transform: Affine::IDENTITY,
            visible: true,
            locked: false,
            parent: None,
            children: Vec::new(),
            opacity: 1.0,
            fill_opacity: 1.0,
            blend: BlendMode::Normal,
            mask: None,
            appearance: Appearance::default(),
            a11y: A11yMeta::default(),
            bindings: Vec::new(),
            mode_override: None,
            swatch_bindings: Vec::new(),
            width_profile: None,
            geometry_op: GeometryOp::Plain,
            text: None,
            text_wrap: TextWrap::default(),
            overprint: Overprint::default(),
            layout_item: LayoutItem::default(),
        }
    }

    pub fn artboard(name: impl Into<String>, size: Size) -> Self {
        Self::new(name, NodeKind::Artboard { size })
    }

    pub fn group(name: impl Into<String>) -> Self {
        Self::new(name, NodeKind::Group)
    }

    pub fn vector_path(name: impl Into<String>, subpaths: Vec<SubPath>) -> Self {
        Self::new(name, NodeKind::VectorPath { subpaths, fill: None, stroke: None })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneError {
    /// The referenced Node does not exist.
    MissingNode(NodeId),
    /// The index is beyond the end of the sibling list.
    IndexOutOfRange { index: usize, len: usize },
    /// The operation would make a Node a descendant of itself.
    Cycle,
    /// The target parent cannot hold children (e.g. a Vector_Path).
    NotAContainer(NodeId),
    /// The root cannot be moved, removed or replaced.
    RootImmutable,
    /// Only Artboards may be children of the root, and Artboards may only be children of the root.
    InvalidParentKind,
    /// A Node supplied for insertion already has children or an assigned parent.
    NotDetached,
    /// A restored Node's id is already in use.
    DuplicateId(NodeId),
    /// A Subtree being restored is malformed.
    MalformedSubtree,
    /// A transform contains a non-finite or non-invertible value.
    InvalidTransform,
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SceneError::MissingNode(id) => write!(f, "node {} does not exist", id.0),
            SceneError::IndexOutOfRange { index, len } => {
                write!(f, "index {index} out of range for {len} children")
            }
            SceneError::Cycle => write!(f, "operation would make a node its own descendant"),
            SceneError::NotAContainer(id) => write!(f, "node {} cannot have children", id.0),
            SceneError::RootImmutable => write!(f, "the root node cannot be moved or removed"),
            SceneError::InvalidParentKind => {
                write!(f, "artboards belong directly under the root, other nodes below artboards or groups")
            }
            SceneError::NotDetached => write!(f, "node to insert must have no parent or children"),
            SceneError::DuplicateId(id) => write!(f, "node id {} is already in use", id.0),
            SceneError::MalformedSubtree => write!(f, "subtree is malformed"),
            SceneError::InvalidTransform => write!(f, "transform is not finite and invertible"),
        }
    }
}

impl std::error::Error for SceneError {}

pub type Result<T> = std::result::Result<T, SceneError>;

/// A subtree detached by [`SceneGraph::remove`], sufficient to restore it exactly.
#[derive(Clone, Debug, PartialEq)]
pub struct Subtree {
    /// Parent the subtree was attached to.
    pub parent: NodeId,
    /// Sibling index it occupied.
    pub index: usize,
    /// Nodes in pre-order; the first is the subtree root.
    pub nodes: Vec<Node>,
}

impl Subtree {
    pub fn root_id(&self) -> NodeId {
        self.nodes[0].id
    }
}

/// Kind of a layers panel row, used to pick its icon (Req 23.5, 29.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    Raster,
    Adjustment,
    SmartContainer,
    Group,
    Vector,
    Other,
    Artboard,
    Page,
    Frame,
    Section,
    Text,
    Component,
    Instance,
    Symbol,
    Connector,
    Table,
    Dieline,
}

impl LayerKind {
    pub fn of(kind: &NodeKind) -> Self {
        match kind {
            NodeKind::RasterLayer { .. } => Self::Raster,
            NodeKind::Adjustment { .. } => Self::Adjustment,
            NodeKind::SmartContainer { .. } => Self::SmartContainer,
            NodeKind::Group => Self::Group,
            NodeKind::Artboard { .. } => Self::Artboard,
            NodeKind::Frame { .. } => Self::Frame,
            NodeKind::Section { .. } => Self::Section,
            NodeKind::Page { .. } => Self::Page,
            NodeKind::VectorPath { .. } => Self::Vector,
            NodeKind::TextFrame { .. } => Self::Text,
            NodeKind::Component { .. } => Self::Component,
            NodeKind::Instance { .. } => Self::Instance,
            NodeKind::SymbolInstance { .. } => Self::Symbol,
            NodeKind::Connector { .. } => Self::Connector,
            NodeKind::Table { .. } => Self::Table,
            NodeKind::Dieline { .. } => Self::Dieline,
        }
    }
}

fn section_collapsed(kind: &NodeKind) -> Option<bool> {
    match kind {
        NodeKind::Section { collapsed, .. } => Some(*collapsed),
        _ => None,
    }
}

/// One row of the layers panel model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerRow {
    pub id: NodeId,
    /// Nesting depth; Artboards are 0.
    pub depth: usize,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub kind: LayerKind,
    /// For a Section: whether it is collapsed.
    pub collapsed: Option<bool>,
}

/// World-space outline of the sub-paths, or `None` if empty or the result is not finite.
fn world_bez_path(subpaths: &[SubPath], world: Affine) -> Option<BezPath> {
    let mut path = BezPath::new();
    for sp in subpaths {
        if sp.anchors.is_empty() {
            continue;
        }
        path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
    }
    if path.elements().is_empty() || !world.as_coeffs().iter().all(|c| c.is_finite()) {
        return None;
    }
    let path = world * path;
    path.is_finite().then_some(path)
}

/// Minimum distance from `p` to the outline.
fn path_distance(path: &BezPath, p: Point) -> f64 {
    path.segments()
        .map(|s| s.nearest(p, 1e-6).distance_sq)
        .fold(f64::INFINITY, f64::min)
        .sqrt()
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneGraph {
    nodes: BTreeMap<NodeId, Node>,
    root: NodeId,
    next_id: u64,
}

impl Default for SceneGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneGraph {
    /// Create a graph containing only the invisible root container.
    pub fn new() -> Self {
        let root = NodeId(0);
        let mut node = Node::group("Root");
        node.id = root;
        let mut nodes = BTreeMap::new();
        nodes.insert(root, node);
        Self { nodes, root, next_id: 1 }
    }

    pub fn root(&self) -> NodeId {
        self.root
    }

    /// The next id the graph would allocate (persisted so reopened graphs compare equal).
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Rebuild a graph from stored Nodes, e.g. when opening a file. Fails with a description
    /// if the Nodes violate the structural invariants (see [`validate`](Self::validate)).
    pub fn from_parts(nodes: Vec<Node>, root: NodeId, next_id: u64) -> std::result::Result<Self, String> {
        let mut map = BTreeMap::new();
        for n in nodes {
            let id = n.id;
            if map.insert(id, n).is_some() {
                return Err(format!("duplicate node id {}", id.0));
            }
        }
        let max = map.keys().next_back().map_or(0, |k| k.0);
        if next_id <= max {
            return Err("next id is not above the highest node id".into());
        }
        let g = Self { nodes: map, root, next_id };
        g.validate()?;
        Ok(g)
    }

    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    /// Mutable access to a Node. Structural fields (`id`, `parent`, `children`) must not be changed.
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(&id)
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Always false: the root exists.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// All Nodes in id order.
    pub fn iter(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }

    /// Whether `ancestor` is `id` or one of its ancestors.
    pub fn is_ancestor_or_self(&self, ancestor: NodeId, id: NodeId) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            cur = self.nodes.get(&c).and_then(|n| n.parent);
        }
        false
    }

    fn check_parent_kind(&self, parent: NodeId, child_kind: &NodeKind) -> Result<()> {
        let p = self.nodes.get(&parent).ok_or(SceneError::MissingNode(parent))?;
        if !p.kind.is_container() {
            return Err(SceneError::NotAContainer(parent));
        }
        let under_root = parent == self.root;
        if under_root != child_kind.is_top_level() {
            return Err(SceneError::InvalidParentKind);
        }
        Ok(())
    }

    /// Insert a detached Node under `parent` at sibling `index`. Returns the new id.
    pub fn insert(&mut self, parent: NodeId, index: usize, mut node: Node) -> Result<NodeId> {
        if node.parent.is_some() || !node.children.is_empty() {
            return Err(SceneError::NotDetached);
        }
        if !node.transform.as_coeffs().iter().all(|c| c.is_finite()) {
            return Err(SceneError::InvalidTransform);
        }
        self.check_parent_kind(parent, &node.kind)?;
        let len = self.nodes[&parent].children.len();
        if index > len {
            return Err(SceneError::IndexOutOfRange { index, len });
        }
        let id = NodeId(self.next_id);
        self.next_id += 1;
        node.id = id;
        node.parent = Some(parent);
        self.nodes.insert(id, node);
        self.nodes.get_mut(&parent).expect("checked").children.insert(index, id);
        Ok(id)
    }

    /// Product of local transforms from the root down to `id`. Identity if `id` is missing.
    pub fn world_transform(&self, id: NodeId) -> Affine {
        let mut m = Affine::IDENTITY;
        let mut cur = self.nodes.get(&id);
        while let Some(n) = cur {
            m = n.transform * m;
            cur = n.parent.and_then(|p| self.nodes.get(&p));
        }
        m
    }

    /// Topmost selectable Vector_Path whose fill, or whose stroke outline, lies within
    /// `tolerance` (world units) of `p`. Hidden Nodes and their descendants are skipped;
    /// locked Nodes and their descendants are not selectable.
    pub fn hit_test(&self, p: Point, tolerance: f64) -> Option<NodeId> {
        let tol = tolerance.max(0.0);
        self.hit_in(self.root, Affine::IDENTITY, p, tol)
    }

    fn hit_in(&self, id: NodeId, parent_world: Affine, p: Point, tol: f64) -> Option<NodeId> {
        let n = self.nodes.get(&id)?;
        if !n.visible || n.locked {
            return None;
        }
        let world = parent_world * n.transform;
        for c in n.children.iter().rev() {
            if let Some(hit) = self.hit_in(*c, world, p, tol) {
                return Some(hit);
            }
        }
        if let NodeKind::VectorPath { subpaths, fill, stroke } = &n.kind {
            if fill.is_none() && stroke.is_none() {
                return None;
            }
            let path = world_bez_path(subpaths, world)?;
            let half = stroke.map_or(0.0, |s| s.width.max(0.0) * 0.5 * world.determinant().abs().sqrt());
            if let Some(f) = fill {
                let w = path.winding(p);
                let inside = match f.rule {
                    FillRule::NonZero => w != 0,
                    FillRule::EvenOdd => w % 2 != 0,
                };
                if inside {
                    return Some(id);
                }
            }
            if path_distance(&path, p) <= half + tol {
                return Some(id);
            }
        }
        None
    }

    /// Selectable Vector_Paths whose world-space bounds (including half the stroke width)
    /// intersect `r`, in paint order (bottom to top). Hidden and locked Nodes are skipped.
    pub fn nodes_in_rect(&self, r: Rect) -> Vec<NodeId> {
        let r = r.abs();
        let mut out = Vec::new();
        self.rect_in(self.root, Affine::IDENTITY, r, &mut out);
        out
    }

    fn rect_in(&self, id: NodeId, parent_world: Affine, r: Rect, out: &mut Vec<NodeId>) {
        let Some(n) = self.nodes.get(&id) else { return };
        if !n.visible || n.locked {
            return;
        }
        let world = parent_world * n.transform;
        if let NodeKind::VectorPath { subpaths, stroke, .. } = &n.kind {
            if let Some(path) = world_bez_path(subpaths, world) {
                let half = stroke.map_or(0.0, |s| s.width.max(0.0) * 0.5 * world.determinant().abs().sqrt());
                let b = path.bounding_box().inflate(half, half);
                if b.x0 <= r.x1 && b.x1 >= r.x0 && b.y0 <= r.y1 && b.y1 >= r.y0 {
                    out.push(id);
                }
            }
        }
        for c in &n.children {
            self.rect_in(*c, world, r, out);
        }
    }

    /// Layers panel model: every Node below the root in hierarchical order, with the
    /// topmost sibling first (panel order). Artboards have depth 0.
    pub fn layer_rows(&self) -> Vec<LayerRow> {
        let mut out = Vec::new();
        let mut stack: Vec<(NodeId, usize)> =
            self.nodes[&self.root].children.iter().map(|c| (*c, 0)).collect();
        while let Some((id, depth)) = stack.pop() {
            let n = &self.nodes[&id];
            out.push(LayerRow {
                id,
                depth,
                name: n.name.clone(),
                visible: n.visible,
                locked: n.locked,
                kind: LayerKind::of(&n.kind),
                collapsed: section_collapsed(&n.kind),
            });
            // Push bottom-first so the topmost child pops first.
            stack.extend(n.children.iter().map(|c| (*c, depth + 1)));
        }
        out
    }

    /// Layers panel rows like [layer_rows](Self::layer_rows), without the descendants of collapsed
    /// Sections (Req 49.3). A collapsed Section still has its own row.
    pub fn layer_rows_collapsed(&self) -> Vec<LayerRow> {
        let mut hidden: std::collections::BTreeSet<NodeId> = std::collections::BTreeSet::new();
        for r in self.layer_rows() {
            let parent = self.nodes[&r.id].parent;
            let under_hidden = parent.is_some_and(|p| hidden.contains(&p) || self.collapsed_section(p));
            if under_hidden {
                hidden.insert(r.id);
            }
        }
        self.layer_rows().into_iter().filter(|r| !hidden.contains(&r.id)).collect()
    }

    /// Whether `id` is a collapsed user Section. Internal Sections (symbol library, layout
    /// settings) carry an `a11y.role` and are never treated as collapsed here.
    pub fn collapsed_section(&self, id: NodeId) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.a11y.role.is_none() && section_collapsed(&n.kind) == Some(true))
    }

    /// Move `id` under `new_parent` at `index` (interpreted after `id` is detached from its
    /// current position), keeping its world transform. On error the graph is unchanged.
    pub fn reparent(&mut self, id: NodeId, new_parent: NodeId, index: usize) -> Result<()> {
        if id == self.root {
            return Err(SceneError::RootImmutable);
        }
        let node = self.nodes.get(&id).ok_or(SceneError::MissingNode(id))?;
        if !self.nodes.contains_key(&new_parent) {
            return Err(SceneError::MissingNode(new_parent));
        }
        if self.is_ancestor_or_self(id, new_parent) {
            return Err(SceneError::Cycle);
        }
        self.check_parent_kind(new_parent, &node.kind)?;

        let old_parent = node.parent.expect("non-root has parent");
        let mut len = self.nodes[&new_parent].children.len();
        if old_parent == new_parent {
            len -= 1;
        }
        if index > len {
            return Err(SceneError::IndexOutOfRange { index, len });
        }
        let world = self.world_transform(id);
        let inv_parent = self.world_transform(new_parent).inverse();
        let local = inv_parent * world;
        if !local.as_coeffs().iter().all(|c| c.is_finite()) {
            return Err(SceneError::InvalidTransform);
        }

        let siblings = &mut self.nodes.get_mut(&old_parent).expect("parent exists").children;
        siblings.retain(|c| *c != id);
        self.nodes.get_mut(&new_parent).expect("checked").children.insert(index, id);
        let n = self.nodes.get_mut(&id).expect("checked");
        n.parent = Some(new_parent);
        n.transform = local;
        Ok(())
    }

    /// Remove `id` and all its descendants, returning them for restoration.
    pub fn remove(&mut self, id: NodeId) -> Result<Subtree> {
        if id == self.root {
            return Err(SceneError::RootImmutable);
        }
        let parent = self.nodes.get(&id).ok_or(SceneError::MissingNode(id))?.parent.expect("non-root");
        let index = self.nodes[&parent]
            .children
            .iter()
            .position(|c| *c == id)
            .expect("child listed in parent");
        self.nodes.get_mut(&parent).expect("exists").children.remove(index);

        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            let node = self.nodes.remove(&cur).expect("descendant exists");
            stack.extend(node.children.iter().rev().copied());
            out.push(node);
        }
        Ok(Subtree { parent, index, nodes: out })
    }

    /// Put a subtree returned by [`remove`](Self::remove) back with its original ids.
    /// On error the graph is unchanged.
    pub fn restore(&mut self, subtree: Subtree) -> Result<()> {
        let Some(top) = subtree.nodes.first() else {
            return Err(SceneError::MalformedSubtree);
        };
        self.check_parent_kind(subtree.parent, &top.kind)?;
        let len = self.nodes[&subtree.parent].children.len();
        if subtree.index > len {
            return Err(SceneError::IndexOutOfRange { index: subtree.index, len });
        }
        let mut seen = std::collections::BTreeSet::new();
        for n in &subtree.nodes {
            if self.nodes.contains_key(&n.id) || !seen.insert(n.id) {
                return Err(SceneError::DuplicateId(n.id));
            }
        }
        if top.parent != Some(subtree.parent) {
            return Err(SceneError::MalformedSubtree);
        }
        for n in &subtree.nodes {
            if n.children.iter().any(|c| !seen.contains(c)) {
                return Err(SceneError::MalformedSubtree);
            }
        }
        let top_id = top.id;
        for n in subtree.nodes {
            self.next_id = self.next_id.max(n.id.0.saturating_add(1));
            self.nodes.insert(n.id, n);
        }
        self.nodes
            .get_mut(&subtree.parent)
            .expect("checked")
            .children
            .insert(subtree.index, top_id);
        Ok(())
    }

    /// Check structural invariants (Property 4). Returns a description of the first violation.
    pub fn validate(&self) -> std::result::Result<(), String> {
        let root = self.nodes.get(&self.root).ok_or("missing root")?;
        if root.parent.is_some() {
            return Err("root has a parent".into());
        }
        let mut reachable = 0usize;
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            reachable += 1;
            if reachable > self.nodes.len() {
                return Err("cycle in child lists".into());
            }
            let n = self.nodes.get(&id).ok_or("dangling child id")?;
            if n.id != id {
                return Err("node id does not match its key".into());
            }
            if !n.kind.is_container() && !n.children.is_empty() {
                return Err("non-container has children".into());
            }
            for c in &n.children {
                let child = self.nodes.get(c).ok_or("dangling child id")?;
                if child.parent != Some(id) {
                    return Err("child does not point back to parent".into());
                }
                stack.push(*c);
            }
        }
        if reachable != self.nodes.len() {
            return Err("unreachable nodes".into());
        }
        for n in self.nodes.values() {
            if n.id != self.root && n.parent.is_none() {
                return Err("non-root without parent".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Vec2;
    use proptest::prelude::*;

    fn ab(g: &mut SceneGraph) -> NodeId {
        g.insert(g.root(), 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap()
    }

    /// The v1 Node layout, used to check that v1 files still decode.
    #[derive(Serialize)]
    struct NodeV1 {
        id: NodeId,
        name: String,
        kind: NodeKind,
        transform: Affine,
        visible: bool,
        locked: bool,
        parent: Option<NodeId>,
        children: Vec<NodeId>,
    }

    #[test]
    fn v1_node_decodes_with_defaults() {
        let v1 = NodeV1 {
            id: NodeId(3),
            name: "g".into(),
            kind: NodeKind::Group,
            transform: Affine::IDENTITY,
            visible: true,
            locked: false,
            parent: Some(NodeId(0)),
            children: vec![],
        };
        let bytes = rmp_serde::to_vec(&v1).unwrap();
        let n: Node = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!((n.opacity, n.fill_opacity, n.blend), (1.0, 1.0, BlendMode::Normal));
        assert!(n.mask.is_none() && n.bindings.is_empty() && n.mode_override.is_none());
    }

    #[test]
    fn extended_nodes_round_trip_and_nest() {
        let mut n = Node::new("t", NodeKind::Dieline { tag: DielineTag::Crease });
        n.opacity = 0.5;
        n.bindings.push(TokenBinding { property: "fill".into(), token: TokenId(2) });
        let back: Node = rmp_serde::from_slice(&rmp_serde::to_vec(&n).unwrap()).unwrap();
        assert_eq!(back, n);

        let mut g = SceneGraph::new();
        let page = g
            .insert(g.root(), 0, Node::new("p", NodeKind::Page { spread: None, parent_page: None, overrides: vec![] }))
            .unwrap();
        let frame = g
            .insert(
                page,
                0,
                Node::new("f", NodeKind::Frame { size: Size::new(10.0, 10.0), clip: true, constraints: None, layout: None }),
            )
            .unwrap();
        g.insert(frame, 0, Node::vector_path("v", vec![])).unwrap();
        g.insert(page, 1, Node::new("d", NodeKind::Dieline { tag: DielineTag::Cut })).unwrap();
        assert!(g.insert(page, 2, Node::group("x")).is_ok());
        let d = g.layer_rows().iter().find(|r| r.name == "d").unwrap().id;
        // A Dieline layer holds the production geometry; a vector path is a leaf.
        let line = g.insert(d, 0, Node::vector_path("cut line", vec![])).unwrap();
        assert_eq!(g.insert(line, 0, Node::group("bad")), Err(SceneError::NotAContainer(line)));
        g.validate().unwrap();
    }

    #[test]
    fn model_allocates_unique_entity_ids() {
        let mut m = DocumentModel::new();
        let a = m.add_swatch("red", Rgba::new(1.0, 0.0, 0.0, 1.0));
        let b = m.add_guide(GuideAxis::Vertical, 10.0, None);
        assert_ne!(a.0, b.0);
        m.set_next_entity_id(1);
        assert!(m.alloc_entity_id() > b.0);
    }

    #[test]
    fn insert_respects_index_and_assigns_unique_ids() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let x = g.insert(a, 0, Node::group("x")).unwrap();
        let y = g.insert(a, 0, Node::group("y")).unwrap();
        let z = g.insert(a, 1, Node::group("z")).unwrap();
        assert_eq!(g.get(a).unwrap().children, vec![y, z, x]);
        assert!(x != y && y != z);
        assert_eq!(
            g.insert(a, 9, Node::group("bad")),
            Err(SceneError::IndexOutOfRange { index: 9, len: 3 })
        );
        g.validate().unwrap();
    }

    #[test]
    fn kind_rules() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let p = g.insert(a, 0, Node::vector_path("p", vec![])).unwrap();
        assert_eq!(g.insert(p, 0, Node::group("g")), Err(SceneError::NotAContainer(p)));
        assert_eq!(g.insert(g.root(), 0, Node::group("g")), Err(SceneError::InvalidParentKind));
        assert_eq!(
            g.insert(a, 0, Node::artboard("b", Size::new(1.0, 1.0))),
            Err(SceneError::InvalidParentKind)
        );
    }

    #[test]
    fn reparent_keeps_world_transform_and_rejects_cycles() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let mut n1 = Node::group("g1");
        n1.transform = Affine::translate(Vec2::new(10.0, 5.0)) * Affine::scale(2.0);
        let g1 = g.insert(a, 0, n1).unwrap();
        let mut n2 = Node::group("g2");
        n2.transform = Affine::rotate(0.5);
        let g2 = g.insert(a, 1, n2).unwrap();
        let mut leaf = Node::vector_path("p", vec![]);
        leaf.transform = Affine::translate(Vec2::new(3.0, 4.0));
        let p = g.insert(g1, 0, leaf).unwrap();

        let before = g.world_transform(p).as_coeffs();
        g.reparent(p, g2, 0).unwrap();
        let after = g.world_transform(p).as_coeffs();
        for (b, a) in before.iter().zip(after.iter()) {
            assert!((b - a).abs() < 1e-9);
        }
        assert_eq!(g.get(p).unwrap().parent, Some(g2));

        let inner = g.insert(g2, 1, Node::group("inner")).unwrap();
        let snapshot = g.clone();
        assert_eq!(g.reparent(g1, g1, 0), Err(SceneError::Cycle));
        assert_eq!(g.reparent(g2, inner, 0), Err(SceneError::Cycle));
        assert_eq!(g, snapshot);
    }

    #[test]
    fn reparent_within_same_parent_reorders() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let x = g.insert(a, 0, Node::group("x")).unwrap();
        let y = g.insert(a, 1, Node::group("y")).unwrap();
        let z = g.insert(a, 2, Node::group("z")).unwrap();
        g.reparent(x, a, 2).unwrap();
        assert_eq!(g.get(a).unwrap().children, vec![y, z, x]);
        assert!(g.reparent(x, a, 3).is_err());
        g.validate().unwrap();
    }

    #[test]
    fn root_is_immutable() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        assert_eq!(g.remove(g.root()), Err(SceneError::RootImmutable));
        assert_eq!(g.reparent(g.root(), a, 0), Err(SceneError::RootImmutable));
    }

    #[test]
    fn remove_and_restore_round_trip() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let x = g.insert(a, 0, Node::group("x")).unwrap();
        let _y = g.insert(a, 1, Node::group("y")).unwrap();
        let _c = g.insert(x, 0, Node::vector_path("c", vec![])).unwrap();
        let snapshot = g.clone();
        let sub = g.remove(x).unwrap();
        assert_eq!(sub.nodes.len(), 2);
        assert!(!g.contains(x));
        g.validate().unwrap();
        g.restore(sub).unwrap();
        assert_eq!(g, snapshot);
    }

    fn square(g: &mut SceneGraph, parent: NodeId, x: f64, name: &str) -> NodeId {
        use lamina_geom::Anchor;
        let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let sp = SubPath::new(pts.iter().map(|(a, b)| Anchor::corner(Point::new(*a, *b))).collect(), true);
        let mut n = Node::vector_path(name, vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::BLACK, rule: FillRule::NonZero });
        }
        n.transform = Affine::translate(Vec2::new(x, 0.0));
        let at = g.get(parent).unwrap().children.len();
        g.insert(parent, at, n).unwrap()
    }

    #[test]
    fn hit_test_topmost_skips_hidden_and_locked() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let lower = square(&mut g, a, 0.0, "lower");
        let upper = square(&mut g, a, 5.0, "upper");
        let p = Point::new(7.0, 5.0);
        assert_eq!(g.hit_test(p, 0.0), Some(upper));
        g.get_mut(upper).unwrap().locked = true;
        assert_eq!(g.hit_test(p, 0.0), Some(lower));
        g.get_mut(upper).unwrap().locked = false;
        g.get_mut(upper).unwrap().visible = false;
        assert_eq!(g.hit_test(p, 0.0), Some(lower));
        assert_eq!(g.hit_test(Point::new(-1.0, 5.0), 0.5), None);
        assert_eq!(g.hit_test(Point::new(-0.4, 5.0), 0.5), Some(lower));
    }

    #[test]
    fn hit_test_respects_group_transform_and_hidden_group() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let grp = g.insert(a, 0, Node::group("g")).unwrap();
        g.get_mut(grp).unwrap().transform = Affine::translate(Vec2::new(100.0, 0.0));
        let s = square(&mut g, grp, 0.0, "s");
        assert_eq!(g.hit_test(Point::new(105.0, 5.0), 0.0), Some(s));
        g.get_mut(grp).unwrap().visible = false;
        assert_eq!(g.hit_test(Point::new(105.0, 5.0), 0.0), None);
    }

    #[test]
    fn rect_query_excludes_locked_and_hidden() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let s1 = square(&mut g, a, 0.0, "s1");
        let s2 = square(&mut g, a, 20.0, "s2");
        let s3 = square(&mut g, a, 40.0, "s3");
        let r = Rect::new(5.0, 2.0, 45.0, 3.0);
        assert_eq!(g.nodes_in_rect(r), vec![s1, s2, s3]);
        g.get_mut(s2).unwrap().locked = true;
        g.get_mut(s3).unwrap().visible = false;
        assert_eq!(g.nodes_in_rect(r), vec![s1]);
        assert!(g.nodes_in_rect(Rect::new(12.0, 0.0, 15.0, 10.0)).is_empty());
    }

    #[test]
    fn layer_rows_are_hierarchical_topmost_first() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let grp = g.insert(a, 0, Node::group("g")).unwrap();
        let c1 = square(&mut g, grp, 0.0, "c1");
        let c2 = square(&mut g, grp, 0.0, "c2");
        let top = square(&mut g, a, 0.0, "top");
        g.get_mut(c1).unwrap().locked = true;
        g.get_mut(top).unwrap().visible = false;
        let rows = g.layer_rows();
        let ids: Vec<_> = rows.iter().map(|r| (r.id, r.depth)).collect();
        assert_eq!(ids, vec![(a, 0), (top, 1), (grp, 1), (c2, 2), (c1, 2)]);
        assert!(!rows[1].visible && rows[4].locked && rows[0].name == "A");
    }

    #[test]
    fn ids_are_not_reused_after_remove() {
        let mut g = SceneGraph::new();
        let a = ab(&mut g);
        let x = g.insert(a, 0, Node::group("x")).unwrap();
        g.remove(x).unwrap();
        let y = g.insert(a, 0, Node::group("y")).unwrap();
        assert_ne!(x, y);
    }

    proptest! {
        // Feature: lamina-phase1-core, Property 4 (smoke; full property is task 4.2)
        #[test]
        fn random_ops_keep_invariants(ops in proptest::collection::vec((0u8..3, 0usize..8, 0usize..8, 0usize..4), 0..60)) {
            let mut g = SceneGraph::new();
            let a = ab(&mut g);
            let mut ids = vec![a];
            for (op, i, j, idx) in ops {
                let s = ids[i % ids.len()];
                let t = ids[j % ids.len()];
                let before = g.clone();
                match op {
                    0 => { if let Ok(id) = g.insert(t, idx, Node::group("n")) { ids.push(id); } else { prop_assert_eq!(&g, &before); } }
                    1 => { if g.reparent(s, t, idx).is_err() { prop_assert_eq!(&g, &before); } }
                    _ => { if s != a { if let Ok(sub) = g.remove(s) { ids.retain(|x| !sub.nodes.iter().any(|n| n.id == *x)); } } }
                }
                prop_assert!(g.validate().is_ok());
            }
        }
    }
}
