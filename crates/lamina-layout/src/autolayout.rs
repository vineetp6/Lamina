//! Flex and grid auto-layout (Req 41).
//!
//! A frame with an [`AutoLayout`] places its visible children. Sizes are solved bottom-up
//! (a `Hug` child asks for its content size, recursively) and positions top-down. Everything
//! here is derived: results are returned as [`FrameLayout`] values and are never written into
//! the scene graph.
//!
//! * Flow (horizontal or vertical): children are split into lines when `wrap` is on and the
//!   next child would exceed the available main size. Per line, `Fixed` and `Hug` children take
//!   their size and the free space is shared among `Fill` children by clamp-and-redistribute
//!   (water filling, at most one pass per child). When the minimum sizes do not fit, `Fill`
//!   children stay at their minimum and the frame is flagged as overflowing (Req 41.8).
//! * Grid: `Fixed` tracks keep their size, `Auto` tracks take the largest child, and `Fr`
//!   tracks share what is left in proportion to their factor.
//! * Absolute children leave the flow and are placed against the frame by their pins
//!   (Req 41.6).
//! * Paint order is by z-index, stable by child order (Req 41.5).
//!
//! [`LayoutEngine`] keeps results between solves and recomputes only frames marked dirty (and
//! their ancestors). The incremental result always equals a full [`solve_tree`].

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lamina_scene::kurbo::{Point, Rect, Shape, Size, Vec2};
use lamina_scene::{
    AbsolutePin, AutoLayout, AxisSizing, LayoutAlign, LayoutDirection, LayoutItem, Node, NodeId, NodeKind,
    SceneGraph, Sizing, Track,
};

const EPS: f64 = 1e-9;

/// Resolved position of one child, relative to its frame's origin.
#[derive(Clone, Debug, PartialEq)]
pub struct ChildLayout {
    pub id: NodeId,
    pub rect: Rect,
    /// Translation to apply on top of the child's own transform so that its bounding box lands on
    /// `rect`.
    pub delta: Vec2,
}

/// Resolved layout of one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameLayout {
    /// Size the layout was solved for.
    pub size: Size,
    /// Visible children, in child order.
    pub children: Vec<ChildLayout>,
    /// All children, bottom to top: z-index ascending, stable by child order.
    pub paint_order: Vec<NodeId>,
    /// The constraints could not be satisfied and minimum sizes were applied (Req 41.8).
    pub overflow: bool,
    /// Size of the flow content without padding.
    pub content: Size,
    /// Children that are frames with their own auto-layout, solved in turn.
    pub frame_children: Vec<NodeId>,
}

impl FrameLayout {
    pub fn child(&self, id: NodeId) -> Option<&ChildLayout> {
        self.children.iter().find(|c| c.id == id)
    }
}

#[derive(Clone)]
struct Item {
    id: NodeId,
    li: LayoutItem,
    /// Intrinsic size (bounding box in the parent's space).
    base: Size,
    origin: Point,
}

struct FlowOut {
    /// Index into the item slice, and the rectangle relative to the inner origin.
    rects: Vec<(usize, Rect)>,
    content: Size,
    overflow: bool,
}

fn main_cross(s: Size, horizontal: bool) -> (f64, f64) {
    if horizontal {
        (s.width, s.height)
    } else {
        (s.height, s.width)
    }
}

fn axes(li: &LayoutItem, horizontal: bool) -> (AxisSizing, AxisSizing) {
    if horizontal {
        (li.width, li.height)
    } else {
        (li.height, li.width)
    }
}

fn fixed_or_hug(a: &AxisSizing, base: f64) -> f64 {
    match a.mode {
        Sizing::Fixed(n) => a.clamp(n),
        Sizing::Hug | Sizing::Fill => a.clamp(base),
    }
}

/// Splits `free` over `limits` equally, clamping each to its limits and handing what a clamped
/// child cannot take to the others, until nothing changes. At most one pass per child.
fn distribute(limits: &[AxisSizing], free: f64) -> Vec<f64> {
    let n = limits.len();
    let mut size = vec![0.0; n];
    let mut frozen = vec![false; n];
    let mut rem = free;
    for _ in 0..=n {
        let live = frozen.iter().filter(|f| !**f).count();
        if live == 0 {
            break;
        }
        let share = rem / live as f64;
        let violation: f64 = (0..n).filter(|&i| !frozen[i]).map(|i| limits[i].clamp(share) - share).sum();
        if violation.abs() < EPS {
            for i in (0..n).filter(|&i| !frozen[i]) {
                size[i] = limits[i].clamp(share);
            }
            break;
        }
        for i in 0..n {
            if frozen[i] {
                continue;
            }
            let c = limits[i].clamp(share);
            if (violation > 0.0 && c > share) || (violation < 0.0 && c < share) {
                size[i] = c;
                frozen[i] = true;
                rem -= c;
            }
        }
    }
    size
}

fn align_offset(a: LayoutAlign, free: f64) -> f64 {
    match a {
        LayoutAlign::Start => 0.0,
        LayoutAlign::Center => free / 2.0,
        LayoutAlign::End => free,
    }
}

/// Flow (row or column) solver. `avail` is the inner (width, height); `None` on an axis means
/// the frame hugs its content there.
fn flow(items: &[Item], al: &AutoLayout, avail: (Option<f64>, Option<f64>)) -> FlowOut {
    let horizontal = al.direction != LayoutDirection::Vertical;
    let (am, ac) = if horizontal { avail } else { (avail.1, avail.0) };
    let (gm, gc) = if horizontal { (al.column_gap(), al.row_gap()) } else { (al.row_gap(), al.column_gap()) };
    let mut out = FlowOut { rects: Vec::new(), content: Size::ZERO, overflow: false };

    // Main-axis hint per child, used for line breaking: Fill counts at its minimum.
    let hint = |it: &Item| {
        let (m, _) = axes(&it.li, horizontal);
        let (bm, _) = main_cross(it.base, horizontal);
        match m.mode {
            Sizing::Fill => m.clamp(0.0),
            _ => fixed_or_hug(&m, bm),
        }
    };
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.0;
    for (i, it) in items.iter().enumerate() {
        let h = hint(it);
        let breaks = match (al.wrap, am, lines.last()) {
            (true, Some(a), Some(l)) => used + gm + h > a + EPS && !l.is_empty(),
            _ => false,
        };
        if lines.is_empty() || breaks {
            lines.push(vec![i]);
            used = h;
        } else {
            lines.last_mut().expect("non-empty").push(i);
            used += gm + h;
        }
    }

    let mut cross_cursor = 0.0;
    let mut content_main: f64 = 0.0;
    let mut tallest_child: f64 = 0.0;
    for (li, line) in lines.iter().enumerate() {
        let n = line.len();
        let gaps = gm * (n - 1) as f64;
        let mut sizes: Vec<f64> = line.iter().map(|&i| hint(&items[i])).collect();
        let fills: Vec<usize> = (0..n).filter(|&k| axes(&items[line[k]].li, horizontal).0.mode == Sizing::Fill).collect();
        if let Some(a) = am {
            let fixed: f64 = (0..n).filter(|k| !fills.contains(k)).map(|k| sizes[k]).sum();
            let limits: Vec<AxisSizing> = fills.iter().map(|&k| axes(&items[line[k]].li, horizontal).0).collect();
            for (&k, s) in fills.iter().zip(distribute(&limits, a - fixed - gaps)) {
                sizes[k] = s;
            }
        } else {
            for &k in &fills {
                let it = &items[line[k]];
                sizes[k] = axes(&it.li, horizontal).0.clamp(main_cross(it.base, horizontal).0);
            }
        }
        let total: f64 = sizes.iter().sum::<f64>() + gaps;
        let free = am.map_or(0.0, |a| a - total);
        if free < -EPS {
            out.overflow = true;
        }
        content_main = content_main.max(total);

        let (start, step) = if al.space_between && n > 1 && free > 0.0 {
            (0.0, gm + free / (n - 1) as f64)
        } else {
            (align_offset(al.main_align, free.max(0.0)), gm)
        };

        // Cross sizes. Fill children take the line's cross size.
        let cross_of = |k: usize| {
            let it = &items[line[k]];
            let (_, c) = axes(&it.li, horizontal);
            (c, main_cross(it.base, horizontal).1)
        };
        let natural = (0..n)
            .map(|k| {
                let (c, base) = cross_of(k);
                if c.mode == Sizing::Fill { c.clamp(base) } else { fixed_or_hug(&c, base) }
            })
            .fold(0.0, f64::max);
        let line_cross = match (al.wrap, ac) {
            (false, Some(a)) => a,
            _ => natural,
        };
        let mut pos = start;
        for (k, &i) in line.iter().enumerate() {
            let (c, base) = cross_of(k);
            let cs = if c.mode == Sizing::Fill { c.clamp(line_cross) } else { fixed_or_hug(&c, base) };
            if cs > line_cross + EPS {
                out.overflow = true;
            }
            tallest_child = tallest_child.max(cs);
            let co = cross_cursor + align_offset(al.cross_align, (line_cross - cs).max(0.0));
            let rect = if horizontal {
                Rect::new(pos, co, pos + sizes[k], co + cs)
            } else {
                Rect::new(co, pos, co + cs, pos + sizes[k])
            };
            out.rects.push((i, rect));
            pos += sizes[k] + step;
        }
        cross_cursor += line_cross + if li + 1 < lines.len() { gc } else { 0.0 };
    }
    if let Some(a) = ac {
        if cross_cursor > a + EPS {
            out.overflow = true;
        }
    }
    let (w, h) = if horizontal { (content_main, cross_cursor) } else { (cross_cursor, content_main) };
    out.content = Size::new(w, h);
    out
}

/// Sizes the tracks of one grid axis and returns their sizes.
fn size_tracks(
    spec: &[Track],
    spans: &[(usize, usize, f64)],
    gap: f64,
    avail: Option<f64>,
    overflow: &mut bool,
) -> Vec<f64> {
    let need = spans.iter().map(|s| s.0 + s.1).max().unwrap_or(0).max(spec.len());
    let tracks: Vec<Track> = (0..need).map(|i| spec.get(i).copied().unwrap_or(Track::Auto)).collect();
    let mut size: Vec<f64> = tracks.iter().map(|t| if let Track::Fixed(n) = t { n.max(0.0) } else { 0.0 }).collect();
    let factor = |i: usize| if let Track::Fr(f) = tracks[i] { f.max(0.0) } else { 0.0 };
    let mut unit: f64 = 0.0;
    let mut by_span: Vec<&(usize, usize, f64)> = spans.iter().collect();
    by_span.sort_by_key(|s| s.1);
    for &&(start, span, s) in &by_span {
        let range = start..start + span;
        if span == 1 {
            match tracks[start] {
                Track::Auto => size[start] = size[start].max(s),
                Track::Fr(f) if f > 0.0 => unit = unit.max(s / f),
                _ => {}
            }
        } else {
            let have: f64 = size[range.clone()].iter().sum::<f64>() + gap * (span - 1) as f64;
            let autos: Vec<usize> = range.filter(|&i| tracks[i] == Track::Auto).collect();
            if s > have && !autos.is_empty() {
                let add = (s - have) / autos.len() as f64;
                for i in autos {
                    size[i] += add;
                }
            }
        }
    }
    let fr_total: f64 = (0..need).map(factor).sum();
    let gaps = gap * need.saturating_sub(1) as f64;
    if fr_total > 0.0 {
        let share = match avail {
            Some(a) => {
                let rest = a - size.iter().sum::<f64>() - gaps;
                if rest < -EPS {
                    *overflow = true;
                }
                rest.max(0.0) / fr_total
            }
            None => unit,
        };
        for (i, s) in size.iter_mut().enumerate() {
            if factor(i) > 0.0 {
                *s = share * factor(i);
            }
        }
    }
    if avail.is_some_and(|a| size.iter().sum::<f64>() + gaps > a + EPS) {
        *overflow = true;
    }
    size
}

fn track_starts(size: &[f64], gap: f64) -> Vec<f64> {
    let mut at = 0.0;
    size.iter()
        .map(|s| {
            let p = at;
            at += s + gap;
            p
        })
        .collect()
}

fn grid(items: &[Item], al: &AutoLayout, avail: (Option<f64>, Option<f64>)) -> FlowOut {
    let mut overflow = false;
    let extent = |it: &Item, col: bool| {
        let (a, b) = if col { (it.li.width, it.base.width) } else { (it.li.height, it.base.height) };
        fixed_or_hug(&a, b)
    };
    let col_spans: Vec<_> = items.iter().map(|it| (it.li.column, it.li.column_span.max(1), extent(it, true))).collect();
    let row_spans: Vec<_> = items.iter().map(|it| (it.li.row, it.li.row_span.max(1), extent(it, false))).collect();
    let (gc, gr) = (al.column_gap(), al.row_gap());
    let cols = size_tracks(&al.columns, &col_spans, gc, avail.0, &mut overflow);
    let rows = size_tracks(&al.rows, &row_spans, gr, avail.1, &mut overflow);
    let (cx, ry) = (track_starts(&cols, gc), track_starts(&rows, gr));
    let mut rects = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let (c, cs) = (it.li.column, it.li.column_span.max(1));
        let (r, rs) = (it.li.row, it.li.row_span.max(1));
        let cell_w = cx[c + cs - 1] + cols[c + cs - 1] - cx[c];
        let cell_h = ry[r + rs - 1] + rows[r + rs - 1] - ry[r];
        let size = |a: &AxisSizing, base: f64, cell: f64| if a.mode == Sizing::Fill { a.clamp(cell) } else { fixed_or_hug(a, base) };
        let (w, h) = (size(&it.li.width, it.base.width, cell_w), size(&it.li.height, it.base.height, cell_h));
        if w > cell_w + EPS || h > cell_h + EPS {
            overflow = true;
        }
        let x = cx[c] + align_offset(al.main_align, (cell_w - w).max(0.0));
        let y = ry[r] + align_offset(al.cross_align, (cell_h - h).max(0.0));
        rects.push((i, Rect::new(x, y, x + w, y + h)));
    }
    let total = |s: &[f64], gap: f64| s.iter().sum::<f64>() + gap * s.len().saturating_sub(1) as f64;
    FlowOut { rects, content: Size::new(total(&cols, gc), total(&rows, gr)), overflow }
}

/// Places an absolutely positioned child on one axis: `(start, length)`.
fn absolute_axis(a: &AxisSizing, base: f64, start: Option<f64>, end: Option<f64>, total: f64) -> (f64, f64) {
    if let (Some(s), Some(e)) = (start, end) {
        if !matches!(a.mode, Sizing::Fixed(_)) {
            return (s, a.clamp((total - s - e).max(0.0)));
        }
    }
    let len = match a.mode {
        Sizing::Fixed(n) => a.clamp(n),
        Sizing::Hug => a.clamp(base),
        Sizing::Fill => a.clamp((total - start.unwrap_or(0.0) - end.unwrap_or(0.0)).max(0.0)),
    };
    (start.or_else(|| end.map(|e| total - e - len)).unwrap_or(0.0), len)
}

fn absolute_rect(it: &Item, pin: &AbsolutePin, frame: Size) -> Rect {
    let (x, w) = absolute_axis(&it.li.width, it.base.width, pin.left, pin.right, frame.width);
    let (y, h) = absolute_axis(&it.li.height, it.base.height, pin.top, pin.bottom, frame.height);
    Rect::new(x, y, x + w, y + h)
}

/// Intrinsic-size cache plus the graph. Intrinsic sizes depend only on a node's subtree.
struct Ctx<'a> {
    g: &'a SceneGraph,
    bounds: &'a mut HashMap<NodeId, Rect>,
}

impl Ctx<'_> {
    /// Bounding box in the parent's space of the node as it would be drawn without being
    /// positioned by its parent's layout.
    fn bounds(&mut self, id: NodeId) -> Rect {
        if let Some(r) = self.bounds.get(&id) {
            return *r;
        }
        let Some(n) = self.g.get(id) else { return Rect::ZERO };
        let local = match &n.kind {
            NodeKind::Frame { layout: Some(al), .. } => {
                let c = self.content(n, al);
                let p = al.pad();
                Rect::new(0.0, 0.0, c.width + p.left + p.right, c.height + p.top + p.bottom)
            }
            NodeKind::Frame { size, .. } | NodeKind::Artboard { size } => Rect::new(0.0, 0.0, size.width, size.height),
            NodeKind::VectorPath { subpaths, .. } => {
                let mut path = lamina_scene::kurbo::BezPath::new();
                for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                    path.extend(lamina_scene::lamina_geom::to_bez_path(sp).elements().iter().copied());
                }
                if path.elements().is_empty() { Rect::ZERO } else { path.bounding_box() }
            }
            _ => {
                let mut acc: Option<Rect> = None;
                for c in &n.children {
                    if self.g.get(*c).is_some_and(|c| c.visible) {
                        let b = self.bounds(*c);
                        acc = Some(acc.map_or(b, |a| a.union(b)));
                    }
                }
                acc.unwrap_or(Rect::ZERO)
            }
        };
        let r = if local.is_finite() { n.transform.transform_rect_bbox(local) } else { Rect::ZERO };
        self.bounds.insert(id, r);
        r
    }

    /// Flow items (in the flow) and absolute items of a frame.
    fn items(&mut self, n: &Node) -> (Vec<Item>, Vec<Item>) {
        let (mut flow_items, mut abs) = (Vec::new(), Vec::new());
        for &c in &n.children {
            let Some(cn) = self.g.get(c).filter(|c| c.visible) else { continue };
            let b = self.bounds(c);
            let item = Item { id: c, li: cn.layout_item.clone(), base: b.size(), origin: b.origin() };
            if item.li.absolute.is_some() {
                abs.push(item);
            } else {
                flow_items.push(item);
            }
        }
        (flow_items, abs)
    }

    /// Content size (without padding) when the frame hugs on both axes.
    fn content(&mut self, n: &Node, al: &AutoLayout) -> Size {
        let (items, _) = self.items(n);
        solve_flow(&items, al, (None, None)).content
    }

    fn layout(&mut self, id: NodeId, given: Size) -> Option<FrameLayout> {
        let n = self.g.get(id)?;
        let NodeKind::Frame { layout: Some(al), .. } = &n.kind else { return None };
        let p = al.pad();
        let inner = ((given.width - p.left - p.right).max(0.0), (given.height - p.top - p.bottom).max(0.0));
        let (items, abs) = self.items(n);
        let out = solve_flow(&items, al, (Some(inner.0), Some(inner.1)));
        let mut by_id: HashMap<NodeId, ChildLayout> = HashMap::new();
        for (i, r) in &out.rects {
            let it = &items[*i];
            let rect = *r + Vec2::new(p.left, p.top);
            by_id.insert(it.id, ChildLayout { id: it.id, rect, delta: rect.origin() - it.origin });
        }
        for it in &abs {
            let pin = it.li.absolute.expect("absolute item");
            let rect = absolute_rect(it, &pin, given);
            by_id.insert(it.id, ChildLayout { id: it.id, rect, delta: rect.origin() - it.origin });
        }
        let children: Vec<ChildLayout> = n.children.iter().filter_map(|c| by_id.remove(c)).collect();
        let mut paint_order = n.children.clone();
        paint_order.sort_by_key(|c| self.g.get(*c).map_or(0, |c| c.layout_item.z_index));
        let frame_children = children
            .iter()
            .filter(|c| matches!(self.g.get(c.id).map(|c| &c.kind), Some(NodeKind::Frame { layout: Some(_), .. })))
            .map(|c| c.id)
            .collect();
        Some(FrameLayout { size: given, children, paint_order, overflow: out.overflow, content: out.content, frame_children })
    }
}

fn solve_flow(items: &[Item], al: &AutoLayout, avail: (Option<f64>, Option<f64>)) -> FlowOut {
    if al.direction == LayoutDirection::Grid {
        grid(items, al, avail)
    } else {
        flow(items, al, avail)
    }
}

/// Resolves one frame at `given` size, without recursing into child frames. `None` when `id` is
/// not a frame with an auto-layout.
pub fn layout_frame(g: &SceneGraph, id: NodeId, given: Size) -> Option<FrameLayout> {
    Ctx { g, bounds: &mut HashMap::new() }.layout(id, given)
}

/// Resolves `root` at its own size and every nested auto-layout frame at the size its parent
/// gave it.
pub fn solve_tree(g: &SceneGraph, root: NodeId) -> BTreeMap<NodeId, FrameLayout> {
    let mut engine = LayoutEngine::new();
    engine.solve(g, root);
    engine.frames.into_iter().map(|(k, (_, v))| (k, v)).collect()
}

/// The size a top-level auto-layout frame is solved at.
fn own_size(g: &SceneGraph, id: NodeId) -> Option<Size> {
    match &g.get(id)?.kind {
        NodeKind::Frame { size, layout: Some(_), .. } => Some(*size),
        _ => None,
    }
}

/// Keeps resolved layouts between solves and recomputes only what changed.
#[derive(Default)]
pub struct LayoutEngine {
    frames: BTreeMap<NodeId, (Size, FrameLayout)>,
    dirty: BTreeSet<NodeId>,
    bounds: HashMap<NodeId, Rect>,
}

impl LayoutEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that `id` changed (size, sizing, layout, children, visibility, transform). The
    /// node and its ancestors are recomputed on the next [`solve`](Self::solve). Call it also
    /// for the former parent when a child is removed or moved.
    pub fn mark_dirty(&mut self, g: &SceneGraph, id: NodeId) {
        let mut at = Some(id);
        while let Some(i) = at {
            self.bounds.remove(&i);
            let node = g.get(i);
            if node.is_some_and(|n| matches!(n.kind, NodeKind::Frame { layout: Some(_), .. })) {
                self.dirty.insert(i);
            }
            at = node.and_then(|n| n.parent);
        }
    }

    /// Forgets every cached result.
    pub fn invalidate_all(&mut self) {
        self.frames.clear();
        self.dirty.clear();
        self.bounds.clear();
    }

    /// The resolved layout of a frame, after a [`solve`](Self::solve) that reached it.
    pub fn layout(&self, id: NodeId) -> Option<&FrameLayout> {
        self.frames.get(&id).map(|(_, l)| l)
    }

    /// Solves the tree under `root` (a Frame with an auto-layout), reusing results of frames that
    /// are clean and were solved at the same size. Returns `false` when `root` is not such a frame.
    pub fn solve(&mut self, g: &SceneGraph, root: NodeId) -> bool {
        let Some(size) = own_size(g, root) else { return false };
        self.visit(g, root, size);
        self.frames.retain(|id, _| g.get(*id).is_some());
        true
    }

    fn visit(&mut self, g: &SceneGraph, id: NodeId, given: Size) {
        if !self.dirty.contains(&id) && self.frames.get(&id).is_some_and(|(s, _)| *s == given) {
            return;
        }
        let Some(layout) = Ctx { g, bounds: &mut self.bounds }.layout(id, given) else { return };
        if let Some((_, old)) = self.frames.get(&id) {
            let stale: Vec<NodeId> =
                old.frame_children.iter().filter(|c| !layout.frame_children.contains(c)).copied().collect();
            for s in stale {
                self.forget(s);
            }
        }
        let next: Vec<(NodeId, Size)> = layout
            .frame_children
            .iter()
            .filter_map(|c| layout.child(*c).map(|cl| (*c, cl.rect.size())))
            .collect();
        self.dirty.remove(&id);
        self.frames.insert(id, (given, layout));
        for (c, size) in next {
            self.visit(g, c, size);
        }
    }

    fn forget(&mut self, id: NodeId) {
        if let Some((_, l)) = self.frames.remove(&id) {
            for c in l.frame_children {
                self.forget(c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{Node, Padding};

    fn frame(g: &mut SceneGraph, parent: NodeId, w: f64, h: f64, al: Option<AutoLayout>) -> NodeId {
        let n = Node::new("f", NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: al });
        g.insert(parent, 0, n).unwrap()
    }

    fn boxed(g: &mut SceneGraph, parent: NodeId, w: f64, h: f64) -> NodeId {
        let id = frame(g, parent, w, h, None);
        let n = g.get_mut(id).unwrap();
        n.layout_item.width = AxisSizing::new(Sizing::Fixed(w));
        n.layout_item.height = AxisSizing::new(Sizing::Fixed(h));
        // `insert(.., 0, ..)` puts new children first; keep creation order instead.
        let p = g.get_mut(parent).unwrap();
        p.children.retain(|c| *c != id);
        p.children.push(id);
        id
    }

    fn setup(al: AutoLayout, w: f64, h: f64) -> (SceneGraph, NodeId) {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(1000.0, 1000.0))).unwrap();
        let f = frame(&mut g, board, w, h, Some(al));
        (g, f)
    }

    fn fill_w(g: &mut SceneGraph, id: NodeId, min: f64, max: Option<f64>) {
        g.get_mut(id).unwrap().layout_item.width = AxisSizing { mode: Sizing::Fill, min, max };
    }

    fn rect(l: &FrameLayout, id: NodeId) -> Rect {
        l.child(id).unwrap().rect
    }

    #[test]
    fn row_with_gap_padding_and_alignment() {
        let al = AutoLayout { gap: 10.0, padding_sides: Some(Padding { top: 1.0, right: 2.0, bottom: 3.0, left: 4.0 }), ..Default::default() };
        let (mut g, f) = setup(al, 200.0, 100.0);
        let a = boxed(&mut g, f, 30.0, 20.0);
        let b = boxed(&mut g, f, 50.0, 40.0);
        let l = layout_frame(&g, f, Size::new(200.0, 100.0)).unwrap();
        assert_eq!(rect(&l, a), Rect::new(4.0, 1.0, 34.0, 21.0));
        assert_eq!(rect(&l, b), Rect::new(44.0, 1.0, 94.0, 41.0));
        assert!(!l.overflow);

        if let NodeKind::Frame { layout: Some(al), .. } = &mut g.get_mut(f).unwrap().kind {
            al.cross_align = LayoutAlign::End;
            al.main_align = LayoutAlign::End;
        }
        let l = layout_frame(&g, f, Size::new(200.0, 100.0)).unwrap();
        // inner width 194, used 90 -> start offset 104 (+4 padding); inner height 96 -> end.
        assert_eq!(rect(&l, b), Rect::new(148.0, 57.0, 198.0, 97.0));
        assert_eq!(rect(&l, a).y1, 97.0);
    }

    #[test]
    fn fill_children_share_free_space_with_clamp_and_redistribute() {
        let al = AutoLayout { gap: 0.0, ..Default::default() };
        let (mut g, f) = setup(al, 100.0, 10.0);
        let (a, b, c) = (boxed(&mut g, f, 0.0, 10.0), boxed(&mut g, f, 0.0, 10.0), boxed(&mut g, f, 20.0, 10.0));
        fill_w(&mut g, a, 0.0, Some(10.0));
        fill_w(&mut g, b, 0.0, None);
        let _ = c;
        let l = layout_frame(&g, f, Size::new(100.0, 10.0)).unwrap();
        // free = 80: a is capped at 10, b takes the rest (70).
        assert_eq!(rect(&l, a).width(), 10.0);
        assert_eq!(rect(&l, b).width(), 70.0);
        assert_eq!(rect(&l, c).x0, 80.0);
    }

    #[test]
    fn unsatisfiable_constraints_use_minimum_and_flag_overflow() {
        let (mut g, f) = setup(AutoLayout::default(), 50.0, 10.0);
        let a = boxed(&mut g, f, 0.0, 10.0);
        let b = boxed(&mut g, f, 40.0, 10.0);
        fill_w(&mut g, a, 30.0, None);
        let l = layout_frame(&g, f, Size::new(50.0, 10.0)).unwrap();
        assert!(l.overflow);
        assert_eq!(rect(&l, a).width(), 30.0);
        assert_eq!(rect(&l, b).x0, 30.0);
    }

    #[test]
    fn space_between_and_single_child() {
        let al = AutoLayout { space_between: true, ..Default::default() };
        let (mut g, f) = setup(al, 100.0, 10.0);
        let a = boxed(&mut g, f, 10.0, 10.0);
        let l = layout_frame(&g, f, Size::new(100.0, 10.0)).unwrap();
        assert_eq!(rect(&l, a).x0, 0.0);
        let b = boxed(&mut g, f, 10.0, 10.0);
        let c = boxed(&mut g, f, 10.0, 10.0);
        let l = layout_frame(&g, f, Size::new(100.0, 10.0)).unwrap();
        assert_eq!((rect(&l, a).x0, rect(&l, b).x0, rect(&l, c).x0), (0.0, 45.0, 90.0));
    }

    #[test]
    fn wrap_breaks_lines_and_aligns_cross_per_line() {
        let al = AutoLayout { wrap: true, gap: 5.0, cross_align: LayoutAlign::Center, ..Default::default() };
        let (mut g, f) = setup(al, 70.0, 100.0);
        let a = boxed(&mut g, f, 30.0, 10.0);
        let b = boxed(&mut g, f, 30.0, 20.0);
        let c = boxed(&mut g, f, 30.0, 10.0);
        let l = layout_frame(&g, f, Size::new(70.0, 100.0)).unwrap();
        assert_eq!(rect(&l, a), Rect::new(0.0, 5.0, 30.0, 15.0));
        assert_eq!(rect(&l, b), Rect::new(35.0, 0.0, 65.0, 20.0));
        assert_eq!(rect(&l, c), Rect::new(0.0, 25.0, 30.0, 35.0));
        assert_eq!(l.content, Size::new(65.0, 35.0));
    }

    #[test]
    fn hug_recursion_sizes_nested_frame_from_content() {
        let outer = AutoLayout { padding: 5.0, ..Default::default() };
        let (mut g, f) = setup(outer, 300.0, 300.0);
        let inner = frame(&mut g, f, 1.0, 1.0, Some(AutoLayout { gap: 4.0, direction: LayoutDirection::Vertical, ..Default::default() }));
        let a = boxed(&mut g, inner, 20.0, 10.0);
        let _b = boxed(&mut g, inner, 30.0, 10.0);
        let tree = solve_tree(&g, f);
        assert_eq!(rect(&tree[&f], inner), Rect::new(5.0, 5.0, 35.0, 29.0));
        assert_eq!(rect(&tree[&inner], a), Rect::new(0.0, 0.0, 20.0, 10.0));
    }

    #[test]
    fn absolute_children_leave_the_flow_and_z_index_orders_paint() {
        let (mut g, f) = setup(AutoLayout::default(), 100.0, 50.0);
        let a = boxed(&mut g, f, 10.0, 10.0);
        let abs = boxed(&mut g, f, 20.0, 20.0);
        let b = boxed(&mut g, f, 10.0, 10.0);
        g.get_mut(abs).unwrap().layout_item.absolute = Some(AbsolutePin { right: Some(5.0), bottom: Some(5.0), ..Default::default() });
        g.get_mut(abs).unwrap().layout_item.z_index = 2;
        g.get_mut(a).unwrap().layout_item.z_index = 2;
        let l = layout_frame(&g, f, Size::new(100.0, 50.0)).unwrap();
        assert_eq!(rect(&l, b).x0, 10.0);
        assert_eq!(rect(&l, abs), Rect::new(75.0, 25.0, 95.0, 45.0));
        assert_eq!(l.paint_order, vec![b, a, abs]);
    }

    #[test]
    fn grid_tracks_fixed_auto_fr_and_spans() {
        let al = AutoLayout {
            direction: LayoutDirection::Grid,
            column_gap: Some(10.0),
            row_gap: Some(2.0),
            columns: vec![Track::Fixed(40.0), Track::Auto, Track::Fr(1.0), Track::Fr(3.0)],
            rows: vec![Track::Auto, Track::Fixed(20.0)],
            ..Default::default()
        };
        let (mut g, f) = setup(al, 300.0, 100.0);
        let a = boxed(&mut g, f, 10.0, 15.0);
        let b = boxed(&mut g, f, 25.0, 5.0);
        let c = boxed(&mut g, f, 10.0, 10.0);
        g.get_mut(b).unwrap().layout_item.column = 1;
        g.get_mut(c).unwrap().layout_item.row = 1;
        g.get_mut(c).unwrap().layout_item.column = 1;
        g.get_mut(c).unwrap().layout_item.column_span = 3;
        let l = layout_frame(&g, f, Size::new(300.0, 100.0)).unwrap();
        // Fixed 40, auto 25, gaps 30 -> 205 left for fr: 51.25 and 153.75.
        assert_eq!(rect(&l, a), Rect::new(0.0, 0.0, 10.0, 15.0));
        assert_eq!(rect(&l, b), Rect::new(50.0, 0.0, 75.0, 5.0));
        assert_eq!(rect(&l, c).origin(), Point::new(50.0, 17.0));
        assert!(!l.overflow);
        assert_eq!(l.content.width, 40.0 + 25.0 + 51.25 + 153.75 + 30.0);
    }

    #[test]
    fn incremental_solve_equals_full_solve() {
        let (mut g, f) = setup(AutoLayout { gap: 3.0, ..Default::default() }, 200.0, 100.0);
        let inner = frame(&mut g, f, 1.0, 1.0, Some(AutoLayout { direction: LayoutDirection::Vertical, ..Default::default() }));
        let a = boxed(&mut g, inner, 20.0, 10.0);
        let b = boxed(&mut g, f, 15.0, 15.0);
        let mut e = LayoutEngine::new();
        assert!(e.solve(&g, f));
        // Change a deep child: hug size of `inner` and the position of `b` change.
        g.get_mut(a).unwrap().layout_item.width = AxisSizing::new(Sizing::Fixed(60.0));
        e.mark_dirty(&g, a);
        e.solve(&g, f);
        let full = solve_tree(&g, f);
        assert_eq!(e.layout(f), full.get(&f));
        assert_eq!(e.layout(inner), full.get(&inner));
        assert_eq!(rect(e.layout(f).unwrap(), b).x0, 60.0 + 3.0);
        // Remove a child.
        g.remove(b).unwrap();
        e.mark_dirty(&g, f);
        e.solve(&g, f);
        assert_eq!(e.layout(f), solve_tree(&g, f).get(&f));
    }

    #[test]
    fn results_are_not_stored_in_the_graph() {
        let (mut g, f) = setup(AutoLayout::default(), 100.0, 50.0);
        let a = boxed(&mut g, f, 10.0, 10.0);
        let before = g.clone();
        let _ = solve_tree(&g, f);
        assert_eq!(g, before);
        assert!(g.get(a).is_some());
    }
}
