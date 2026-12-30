//! Derived geometry shared by the checks: world rectangles with auto-layout applied, the
//! paint order, and the colour of what lies behind a point.

use std::collections::BTreeMap;

use lamina_layout::{solve_tree, FrameLayout};
use lamina_scene::kurbo::{Affine, BezPath, Point, Rect, Shape};
use lamina_scene::{
    effective_items, AppearanceItem, DocumentModel, Node, NodeId, NodeKind, Rgba, SceneGraph, TextMode,
};
use lamina_text::layout::{layout_text, FrameSpec, TextLayout};
use lamina_text::styles::resolve_content;
use lamina_text::global_fonts;

/// Nesting depth after which the traversal stops, as a guard against corrupt graphs.
const MAX_DEPTH: usize = 256;

/// What a painted node puts on the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    /// A solid colour, alpha already multiplied by the opacity of the node and its ancestors.
    Solid(Rgba),
    /// A bitmap. Its colour at a point is not known.
    Image,
}

/// One painted shape, in paint order.
#[derive(Clone, Debug)]
pub struct Painted {
    pub node: NodeId,
    /// Position in the paint sequence of the whole document.
    pub index: usize,
    pub shape: BezPath,
    pub paint: Paint,
}

/// What lies behind a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Backdrop {
    Color(Rgba),
    /// An image lies behind the point, so its colour is unknown.
    Image,
}

/// Geometry of a text frame as laid out.
#[derive(Clone, Debug)]
pub struct TextExtent {
    /// The frame rectangle in the node's local space.
    pub frame: Rect,
    /// The rectangle of the laid-out lines in the node's local space.
    pub ink: Rect,
    pub overset: bool,
}

/// Everything the checks need to know about the document's geometry.
#[derive(Clone, Debug)]
pub struct SceneInfo {
    /// World bounding box of every visible node.
    pub boxes: BTreeMap<NodeId, Rect>,
    /// World transform of every visible node (auto-layout applied).
    pub world: BTreeMap<NodeId, Affine>,
    /// Visit position of every visible node, in paint order.
    pub index: BTreeMap<NodeId, usize>,
    /// Opacity of the node multiplied by that of its ancestors.
    pub opacity: BTreeMap<NodeId, f32>,
    /// Painted shapes in paint order.
    pub painted: Vec<Painted>,
    /// The colour the canvas shows where nothing is painted.
    pub canvas: Rgba,
}

/// Solves every auto-layout frame of the graph.
pub fn solve_all(g: &SceneGraph) -> BTreeMap<NodeId, FrameLayout> {
    fn walk(g: &SceneGraph, id: NodeId, out: &mut BTreeMap<NodeId, FrameLayout>, depth: usize) {
        let Some(n) = g.get(id) else { return };
        if depth > MAX_DEPTH {
            return;
        }
        if matches!(n.kind, NodeKind::Frame { layout: Some(_), .. }) && !out.contains_key(&id) {
            out.extend(solve_tree(g, id));
        }
        for c in &n.children {
            walk(g, *c, out, depth + 1);
        }
    }
    let mut out = BTreeMap::new();
    walk(g, g.root(), &mut out, 0);
    out
}

/// Lays out a text frame node of `model`. `None` when the node holds no text.
pub fn layout_of(model: &DocumentModel, node: &Node, scale: f64) -> Option<TextLayout> {
    let NodeKind::TextFrame { column, auto_size, .. } = &node.kind else { return None };
    let content = node.text.as_ref()?;
    let mut resolved = resolve_content(&model.styles, content);
    if (scale - 1.0).abs() > f64::EPSILON {
        scale_text(&mut resolved, scale);
    }
    Some(layout_text(global_fonts(), &resolved, &FrameSpec { columns: *column, auto_size: *auto_size }))
}

/// Multiplies every font size, the leading and the paragraph spacing by `factor`.
pub fn scale_text(content: &mut lamina_scene::TextContent, factor: f64) {
    content.base.size *= factor;
    for r in &mut content.runs {
        if let Some(s) = r.patch.size.as_mut() {
            *s *= factor;
        }
    }
    if let Some(l) = content.paragraph.leading.as_mut() {
        *l *= factor;
    }
    content.paragraph.space_after *= factor;
}

/// Frame and line extents of a text frame, in local space.
pub fn text_extent(model: &DocumentModel, node: &Node, scale: f64) -> Option<TextExtent> {
    let layout = layout_of(model, node, scale)?;
    let NodeKind::TextFrame { auto_size, .. } = &node.kind else { return None };
    let mut ink: Option<Rect> = None;
    for l in layout.lines.iter().filter(|l| l.visible) {
        let r = Rect::new(l.x, l.top, l.x + l.width, l.top + l.height);
        ink = Some(ink.map_or(r, |a| a.union(r)));
    }
    let area = match node.text.as_ref().map(|t| &t.mode) {
        Some(TextMode::Area { size }) => Some(*size),
        _ => None,
    };
    let size = match (area, auto_size) {
        (Some(s), lamina_scene::AutoSize::Fixed) => s,
        _ => layout.size,
    };
    let frame = Rect::new(0.0, 0.0, size.width, size.height);
    Some(TextExtent { frame, ink: ink.unwrap_or(frame), overset: layout.overset })
}

fn paint_of(node: &Node) -> Vec<Rgba> {
    let (fill, stroke) = match &node.kind {
        NodeKind::VectorPath { fill, stroke, .. } => (*fill, *stroke),
        _ => (None, None),
    };
    effective_items(fill, stroke, &node.appearance)
        .into_iter()
        .filter_map(|i| match i {
            AppearanceItem::Fill(f) => Some(f.color),
            AppearanceItem::Stroke(_) => None,
        })
        .collect()
}

/// Fill and stroke colours of a node, in paint order, tagged with whether they are strokes.
pub fn paint_colors(node: &Node) -> Vec<(Rgba, bool)> {
    let (fill, stroke) = match &node.kind {
        NodeKind::VectorPath { fill, stroke, .. } => (*fill, *stroke),
        _ => (None, None),
    };
    effective_items(fill, stroke, &node.appearance)
        .into_iter()
        .map(|i| match i {
            AppearanceItem::Fill(f) => (f.color, false),
            AppearanceItem::Stroke(s) => (s.stroke.color, true),
        })
        .collect()
}

struct Walker<'a> {
    model: &'a DocumentModel,
    layouts: BTreeMap<NodeId, FrameLayout>,
    info: SceneInfo,
    counter: usize,
}

impl Walker<'_> {
    fn own_rect(&self, node: &Node) -> Option<Rect> {
        match &node.kind {
            NodeKind::Frame { size, .. } | NodeKind::Artboard { size } => Some(Rect::new(0.0, 0.0, size.width, size.height)),
            NodeKind::VectorPath { subpaths, .. } => {
                let mut path = BezPath::new();
                for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                    path.extend(lamina_scene::lamina_geom::to_bez_path(sp).elements().iter().copied());
                }
                (!path.elements().is_empty()).then(|| path.bounding_box())
            }
            NodeKind::TextFrame { .. } => text_extent(self.model, node, 1.0).map(|e| e.frame),
            NodeKind::RasterLayer { tiles, .. } => {
                Some(Rect::new(0.0, 0.0, f64::from(tiles.width), f64::from(tiles.height)))
            }
            _ => None,
        }
    }

    fn visit(&mut self, id: NodeId, parent_world: Affine, parent_opacity: f32, delta: Option<lamina_scene::kurbo::Vec2>, depth: usize) -> Option<Rect> {
        let node = self.model.graph.get(id)?;
        if !node.visible || depth > MAX_DEPTH {
            return None;
        }
        let local = delta.map_or(node.transform, |d| Affine::translate(d) * node.transform);
        let world = parent_world * local;
        if !world.as_coeffs().iter().all(|c| c.is_finite()) {
            return None;
        }
        let opacity = parent_opacity * node.opacity;
        self.counter += 1;
        let index = self.counter;
        self.info.index.insert(id, index);
        self.info.world.insert(id, world);
        self.info.opacity.insert(id, opacity);

        let own = self.own_rect(node);
        // Paint of the node itself.
        if let Some(r) = own {
            match &node.kind {
                NodeKind::RasterLayer { .. } => self.info.painted.push(Painted {
                    node: id,
                    index,
                    shape: world * r.to_path(0.1),
                    paint: Paint::Image,
                }),
                NodeKind::VectorPath { subpaths, .. } => {
                    let mut path = BezPath::new();
                    for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                        path.extend(lamina_scene::lamina_geom::to_bez_path(sp).elements().iter().copied());
                    }
                    let shape = world * path;
                    for c in paint_of(node) {
                        let a = c.a * opacity * node.fill_opacity;
                        self.info.painted.push(Painted { node: id, index, shape: shape.clone(), paint: Paint::Solid(Rgba::new(c.r, c.g, c.b, a)) });
                    }
                }
                _ => {
                    let shape = world * r.to_path(0.1);
                    for c in paint_of(node) {
                        let a = c.a * opacity * node.fill_opacity;
                        self.info.painted.push(Painted { node: id, index, shape: shape.clone(), paint: Paint::Solid(Rgba::new(c.r, c.g, c.b, a)) });
                    }
                }
            }
        }

        let children: Vec<NodeId> = match self.layouts.get(&id) {
            Some(fl) => fl.paint_order.clone(),
            None => node.children.clone(),
        };
        let is_frame_layout = matches!(node.kind, NodeKind::Frame { layout: Some(_), .. });
        let mut acc = own.map(|r| world.transform_rect_bbox(r));
        let keep_own_only = matches!(node.kind, NodeKind::Frame { .. } | NodeKind::Artboard { .. });
        for c in children {
            let d = if is_frame_layout { self.layouts.get(&id).and_then(|fl| fl.child(c)).map(|cl| cl.delta) } else { None };
            if let Some(r) = self.visit(c, world, opacity, d, depth + 1) {
                if !keep_own_only || acc.is_none() {
                    acc = Some(acc.map_or(r, |a| a.union(r)));
                }
            }
        }
        if let Some(r) = acc.filter(|r| r.is_finite()) {
            self.info.boxes.insert(id, r);
            return Some(r);
        }
        None
    }
}

impl SceneInfo {
    fn empty(canvas: Rgba) -> Self {
        Self { boxes: BTreeMap::new(), world: BTreeMap::new(), index: BTreeMap::new(), opacity: BTreeMap::new(), painted: Vec::new(), canvas }
    }

    /// Computes the geometry of `model`. `canvas` is the colour shown where nothing is painted.
    pub fn new(model: &DocumentModel, canvas: Rgba) -> Self {
        let layouts = solve_all(&model.graph);
        let mut w = Walker { model, layouts, info: SceneInfo::empty(canvas), counter: 0 };
        let root = model.graph.root();
        w.visit(root, Affine::IDENTITY, 1.0, None, 0);
        w.info
    }

    /// The colour behind `p`, from everything painted before `before` (a visit index).
    pub fn backdrop_at(&self, p: Point, before: usize) -> Backdrop {
        let mut state = Backdrop::Color(self.canvas);
        for it in self.painted.iter().filter(|x| x.index < before) {
            if !it.shape.contains(p) {
                continue;
            }
            match it.paint {
                Paint::Image => state = Backdrop::Image,
                Paint::Solid(c) => {
                    state = match state {
                        Backdrop::Image => Backdrop::Image,
                        Backdrop::Color(b) => Backdrop::Color(over(c, b)),
                    }
                }
            }
        }
        state
    }

    /// Nearest ancestor of `id` for which `pred` holds.
    pub fn ancestor_where(&self, g: &SceneGraph, id: NodeId, pred: impl Fn(&Node) -> bool) -> Option<NodeId> {
        let mut cur = g.get(id)?.parent;
        while let Some(c) = cur {
            let n = g.get(c)?;
            if pred(n) {
                return Some(c);
            }
            cur = n.parent;
        }
        None
    }
}

/// `src` composited over an opaque `dst`, in gamma-encoded sRGB, as a browser does.
pub fn over(src: Rgba, dst: Rgba) -> Rgba {
    let a = src.a.clamp(0.0, 1.0);
    Rgba::new(
        src.r * a + dst.r * (1.0 - a),
        src.g * a + dst.g * (1.0 - a),
        src.b * a + dst.b * (1.0 - a),
        1.0,
    )
}
