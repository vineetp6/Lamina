//! Connector routing (Req 49.1, 49.2).
//!
//! A Connector node stores only its two anchors and its style. The geometry is derived here from
//! the current scene graph every time it is needed (in the render and resolve step), so a
//! connector follows its frames when they move and nothing stale is ever stored.
//!
//! * Each end is a frame edge midpoint, a named port or a free point.
//! * Elbow connectors leave each end along the edge normal and are routed around the bounds of
//!   the two frames with A* on a coarse grid. Every segment is horizontal or vertical.
//! * Curved connectors are one cubic whose control points lie along the edge normals.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use lamina_scene::kurbo::{BezPath, CubicBez, ParamCurve, Point, Rect, Shape, Vec2};
use lamina_scene::{ConnectorAnchor, ConnectorProps, ConnectorStyle, NodeId, NodeKind, SceneGraph};

use crate::page::page_size;

/// Clearance between a frame edge and the connector that runs around it, in world units.
pub const CLEARANCE: f64 = 16.0;
/// Edge sites of a frame: 0 top, 1 right, 2 bottom, 3 left.
pub const SITE_COUNT: u8 = 4;
/// Length of an arrowhead along the connector, in world units.
pub const ARROW_LENGTH: f64 = 12.0;
/// Width of an arrowhead across the connector, in world units.
pub const ARROW_WIDTH: f64 = 9.0;

/// Cost of a bend, in world units of path length.
const BEND_COST: f64 = 40.0;
/// Recursion limit when measuring groups.
const MAX_DEPTH: usize = 32;

/// A resolved connector end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Endpoint {
    /// Position in world space.
    pub point: Point,
    /// Unit axis-aligned direction pointing out of the frame. Zero for a free point.
    pub normal: Vec2,
    /// World bounds of the frame the end is attached to, which the route goes around.
    pub bounds: Option<Rect>,
}

/// Derived geometry of one connector.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectorGeometry {
    pub style: ConnectorStyle,
    /// Vertices: two for straight, the corners for elbow, the four cubic points for curved.
    pub points: Vec<Point>,
    /// The stroke outline of the connector centre line.
    pub path: BezPath,
    pub start: Point,
    pub end: Point,
    /// Unit direction the line leaves the start with.
    pub start_dir: Vec2,
    /// Unit direction the line arrives at the end with.
    pub end_dir: Vec2,
    /// Where the label sits, halfway along the line.
    pub label_at: Point,
}

/// World-space bounds of a node that a connector can attach to: Frames, Artboards, Pages and
/// vector paths, and groups and sections as the union of their children.
pub fn node_world_rect(g: &SceneGraph, id: NodeId) -> Option<Rect> {
    rect_in(g, id, 0)
}

fn rect_in(g: &SceneGraph, id: NodeId, depth: usize) -> Option<Rect> {
    if depth > MAX_DEPTH {
        return None;
    }
    let n = g.get(id)?;
    let world = g.world_transform(id);
    let local = match &n.kind {
        NodeKind::Frame { size, .. } | NodeKind::Artboard { size } => Rect::new(0.0, 0.0, size.width, size.height),
        NodeKind::Page { .. } => {
            let s = page_size(g, id);
            Rect::new(0.0, 0.0, s.width, s.height)
        }
        NodeKind::VectorPath { subpaths, .. } => {
            let mut path = BezPath::new();
            for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
            }
            let b = path.bounding_box();
            if path.elements().is_empty() || !b.is_finite() {
                return None;
            }
            b
        }
        NodeKind::Group | NodeKind::Section { .. } => {
            return n.children.iter().filter_map(|c| rect_in(g, *c, depth + 1)).reduce(|a, b| a.union(b));
        }
        _ => return None,
    };
    let r = world.transform_rect_bbox(local);
    r.is_finite().then_some(r)
}

fn side_normal(site: u8) -> Option<Vec2> {
    match site {
        0 => Some(Vec2::new(0.0, -1.0)),
        1 => Some(Vec2::new(1.0, 0.0)),
        2 => Some(Vec2::new(0.0, 1.0)),
        3 => Some(Vec2::new(-1.0, 0.0)),
        _ => None,
    }
}

/// Midpoint of the edge `site` of `r`.
pub fn edge_midpoint(r: Rect, site: u8) -> Option<Point> {
    let c = r.center();
    match site {
        0 => Some(Point::new(c.x, r.y0)),
        1 => Some(Point::new(r.x1, c.y)),
        2 => Some(Point::new(c.x, r.y1)),
        3 => Some(Point::new(r.x0, c.y)),
        _ => None,
    }
}

/// The edge of `r` closest to `p`.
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

fn find_named(g: &SceneGraph, root: NodeId, name: &str) -> Option<NodeId> {
    let mut stack: Vec<NodeId> = g.get(root)?.children.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        let n = g.get(id)?;
        if n.name == name {
            return Some(id);
        }
        stack.extend(n.children.iter().rev().copied());
    }
    None
}

/// Whether `node` has a descendant called `name`, which makes `name` a usable port.
pub fn has_port(g: &SceneGraph, node: NodeId, name: &str) -> bool {
    find_named(g, node, name).is_some()
}

/// Resolves one anchor against the current graph. `None` when the node is gone or has no
/// bounds, or the site or port does not exist.
pub fn resolve_anchor(g: &SceneGraph, a: &ConnectorAnchor) -> Option<Endpoint> {
    match a {
        ConnectorAnchor::Point { x, y } => {
            (x.is_finite() && y.is_finite()).then(|| Endpoint { point: Point::new(*x, *y), normal: Vec2::ZERO, bounds: None })
        }
        ConnectorAnchor::Node { node, site } => {
            let r = node_world_rect(g, *node)?;
            Some(Endpoint { point: edge_midpoint(r, *site)?, normal: side_normal(*site)?, bounds: Some(r) })
        }
        ConnectorAnchor::Port { node, name } => {
            let owner = node_world_rect(g, *node)?;
            let port = node_world_rect(g, find_named(g, *node, name)?)?;
            let site = nearest_site(owner, port.center());
            Some(Endpoint { point: port.center(), normal: side_normal(site)?, bounds: Some(owner) })
        }
    }
}

fn unit(v: Vec2) -> Vec2 {
    let l = v.hypot();
    if l > 1e-9 {
        v / l
    } else {
        Vec2::ZERO
    }
}

// ---- Elbow routing --------------------------------------------------------------------------

/// Direction index: 0 up, 1 right, 2 down, 3 left, 4 none.
const NONE: usize = 4;

fn dir_of(v: Vec2) -> usize {
    if v.x.abs() < 1e-9 && v.y.abs() < 1e-9 {
        NONE
    } else if v.x.abs() >= v.y.abs() {
        if v.x > 0.0 {
            1
        } else {
            3
        }
    } else if v.y > 0.0 {
        2
    } else {
        0
    }
}

fn blocked_point(obstacles: &[Rect], p: Point) -> bool {
    obstacles.iter().any(|r| p.x > r.x0 + 1e-9 && p.x < r.x1 - 1e-9 && p.y > r.y0 + 1e-9 && p.y < r.y1 - 1e-9)
}

fn blocked_segment(obstacles: &[Rect], a: Point, b: Point) -> bool {
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
    obstacles.iter().any(|r| x1 > r.x0 + 1e-9 && x0 < r.x1 - 1e-9 && y1 > r.y0 + 1e-9 && y0 < r.y1 - 1e-9)
}

fn sorted_unique(mut v: Vec<f64>) -> Vec<f64> {
    v.retain(|x| x.is_finite());
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    v
}

/// A* over the grid lines. Returns the corner points from `from` to `to`, both included.
fn astar(obstacles: &[Rect], from: Point, to: Point, start_dir: usize, end_dir: usize) -> Option<Vec<Point>> {
    let mut xs = vec![from.x, to.x, (from.x + to.x) / 2.0];
    let mut ys = vec![from.y, to.y, (from.y + to.y) / 2.0];
    for r in obstacles {
        xs.extend([r.x0 - CLEARANCE, r.x1 + CLEARANCE]);
        ys.extend([r.y0 - CLEARANCE, r.y1 + CLEARANCE]);
    }
    let (xs, ys) = (sorted_unique(xs), sorted_unique(ys));
    let at = |p: Point, v: &[f64], pick: fn(Point) -> f64| v.iter().position(|x| (*x - pick(p)).abs() < 1e-9);
    let s = (at(from, &xs, |p| p.x)?, at(from, &ys, |p| p.y)?);
    let t = (at(to, &xs, |p| p.x)?, at(to, &ys, |p| p.y)?);
    let pt = |(i, j): (usize, usize)| Point::new(xs[i], ys[j]);
    // Costs in thousandths so the heap orders integers.
    let milli = |v: f64| (v * 1000.0).round() as i64;
    let h = |c: (usize, usize)| milli((pt(c) - pt(t)).hypot());

    type State = (usize, usize, usize);
    let mut best: HashMap<State, i64> = HashMap::new();
    let mut prev: HashMap<State, State> = HashMap::new();
    let mut heap: BinaryHeap<Reverse<(i64, i64, State)>> = BinaryHeap::new();
    let start: State = (s.0, s.1, start_dir);
    best.insert(start, 0);
    heap.push(Reverse((h(s), 0, start)));
    let mut goal: Option<State> = None;
    while let Some(Reverse((_, g, state))) = heap.pop() {
        if best.get(&state).is_some_and(|b| *b < g) {
            continue;
        }
        let (i, j, d) = state;
        if (i, j) == t {
            goal = Some(state);
            break;
        }
        let moves: [(isize, isize, usize); 4] = [(0, -1, 0), (1, 0, 1), (0, 1, 2), (-1, 0, 3)];
        for (dx, dy, nd) in moves {
            let (ni, nj) = (i as isize + dx, j as isize + dy);
            if ni < 0 || nj < 0 || ni as usize >= xs.len() || nj as usize >= ys.len() {
                continue;
            }
            let next = (ni as usize, nj as usize);
            let (a, b) = (pt((i, j)), pt(next));
            if blocked_segment(obstacles, a, b) || (blocked_point(obstacles, b) && next != t) {
                continue;
            }
            // Reversing on the spot is never useful.
            if d != NONE && (d + 2) % 4 == nd {
                continue;
            }
            let mut cost = (b - a).hypot();
            if d != NONE && d != nd {
                cost += BEND_COST;
            }
            if next == t && end_dir != NONE && end_dir != nd {
                cost += BEND_COST;
            }
            let ng = g + milli(cost);
            let ns = (next.0, next.1, nd);
            if best.get(&ns).is_none_or(|b| ng < *b) {
                best.insert(ns, ng);
                prev.insert(ns, state);
                heap.push(Reverse((ng + h(next), ng, ns)));
            }
        }
    }
    let mut cur = goal?;
    let mut cells = vec![(cur.0, cur.1)];
    while let Some(p) = prev.get(&cur) {
        cur = *p;
        cells.push((cur.0, cur.1));
    }
    cells.reverse();
    Some(cells.into_iter().map(pt).collect())
}

/// Removes repeated points and the middle point of straight runs.
fn simplify(points: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for p in points {
        if out.last().is_some_and(|l| (*l - p).hypot() < 1e-9) {
            continue;
        }
        while out.len() >= 2 {
            let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
            let same_x = (a.x - b.x).abs() < 1e-9 && (b.x - p.x).abs() < 1e-9;
            let same_y = (a.y - b.y).abs() < 1e-9 && (b.y - p.y).abs() < 1e-9;
            if same_x || same_y {
                out.pop();
            } else {
                break;
            }
        }
        out.push(p);
    }
    out
}

/// Z-shaped fallback: horizontal, vertical, horizontal through the middle.
fn z_route(a: Point, b: Point) -> Vec<Point> {
    let mx = (a.x + b.x) / 2.0;
    vec![a, Point::new(mx, a.y), Point::new(mx, b.y), b]
}

/// Orthogonal route from `from` to `to`, going around both frames. Every segment of the result
/// is horizontal or vertical.
pub fn route_elbow(from: &Endpoint, to: &Endpoint) -> Vec<Point> {
    let a = from.point + from.normal * CLEARANCE;
    let b = to.point + to.normal * CLEARANCE;
    let obstacles: Vec<Rect> = from.bounds.iter().chain(to.bounds.iter()).copied().collect();
    let end_dir = dir_of(-to.normal);
    let middle = astar(&obstacles, a, b, dir_of(from.normal), end_dir).unwrap_or_else(|| z_route(a, b));
    let mut pts = vec![from.point];
    pts.extend(middle);
    pts.push(to.point);
    let pts = simplify(pts);
    // A free point or an inside point can leave a diagonal in odd cases. Make it orthogonal.
    orthogonalize(pts)
}

/// Inserts a corner wherever two neighbours differ in both x and y.
fn orthogonalize(pts: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(pts.len());
    for p in pts {
        if let Some(l) = out.last().copied() {
            if (l.x - p.x).abs() > 1e-9 && (l.y - p.y).abs() > 1e-9 {
                out.push(Point::new(p.x, l.y));
            }
        }
        out.push(p);
    }
    simplify(out)
}

/// Whether every segment is horizontal or vertical.
pub fn is_orthogonal(points: &[Point]) -> bool {
    points.windows(2).all(|w| (w[0].x - w[1].x).abs() < 1e-6 || (w[0].y - w[1].y).abs() < 1e-6)
}

// ---- Curved routing -------------------------------------------------------------------------

/// Cubic from `from` to `to` with control points along the edge normals. A free end leans
/// toward the other end.
pub fn route_curve(from: &Endpoint, to: &Endpoint) -> [Point; 4] {
    let chord = to.point - from.point;
    let reach = (chord.hypot() * 0.5).max(CLEARANCE * 2.0);
    let n0 = if from.normal == Vec2::ZERO { unit(chord) } else { from.normal };
    let n1 = if to.normal == Vec2::ZERO { unit(-chord) } else { to.normal };
    [from.point, from.point + n0 * reach, to.point + n1 * reach, to.point]
}

fn polyline_midpoint(points: &[Point]) -> Point {
    let total: f64 = points.windows(2).map(|w| (w[1] - w[0]).hypot()).sum();
    let mut left = total / 2.0;
    for w in points.windows(2) {
        let l = (w[1] - w[0]).hypot();
        if left <= l && l > 0.0 {
            return w[0].lerp(w[1], left / l);
        }
        left -= l;
    }
    points.last().copied().unwrap_or(Point::ORIGIN)
}

/// Routes a connector between two resolved ends.
pub fn route(style: ConnectorStyle, from: &Endpoint, to: &Endpoint) -> ConnectorGeometry {
    match style {
        ConnectorStyle::Curved => {
            let c = route_curve(from, to);
            let cubic = CubicBez::new(c[0], c[1], c[2], c[3]);
            let mut path = BezPath::new();
            path.move_to(c[0]);
            path.curve_to(c[1], c[2], c[3]);
            let tangent = |p: Point, q: Point| {
                let t = unit(q - p);
                if t == Vec2::ZERO {
                    unit(c[3] - c[0])
                } else {
                    t
                }
            };
            ConnectorGeometry {
                style,
                points: c.to_vec(),
                path,
                start: c[0],
                end: c[3],
                start_dir: tangent(c[0], c[1]),
                end_dir: tangent(c[2], c[3]),
                label_at: cubic.eval(0.5),
            }
        }
        ConnectorStyle::Elbow | ConnectorStyle::Straight => {
            let pts = if style == ConnectorStyle::Elbow { route_elbow(from, to) } else { vec![from.point, to.point] };
            polyline(style, pts)
        }
    }
}

fn polyline(style: ConnectorStyle, pts: Vec<Point>) -> ConnectorGeometry {
    let mut path = BezPath::new();
    if let Some(first) = pts.first() {
        path.move_to(*first);
        for p in &pts[1..] {
            path.line_to(*p);
        }
    }
    let first = pts.first().copied().unwrap_or(Point::ORIGIN);
    let last = pts.last().copied().unwrap_or(Point::ORIGIN);
    let start_dir = pts.get(1).map_or(Vec2::ZERO, |p| unit(*p - first));
    let end_dir = if pts.len() >= 2 { unit(last - pts[pts.len() - 2]) } else { Vec2::ZERO };
    ConnectorGeometry { style, label_at: polyline_midpoint(&pts), points: pts, path, start: first, end: last, start_dir, end_dir }
}

/// Geometry of the Connector node `id`, derived from the current graph. `None` when `id` is not
/// a connector or an end cannot be resolved (for example its frame was deleted).
pub fn connector_geometry(g: &SceneGraph, id: NodeId) -> Option<ConnectorGeometry> {
    let n = g.get(id)?;
    let NodeKind::Connector { from, to, style, .. } = &n.kind else { return None };
    Some(route(*style, &resolve_anchor(g, from)?, &resolve_anchor(g, to)?))
}

/// Triangular arrowhead with its tip at `tip`, pointing along `dir`.
pub fn arrow_head(tip: Point, dir: Vec2) -> BezPath {
    let d = unit(dir);
    let d = if d == Vec2::ZERO { Vec2::new(1.0, 0.0) } else { d };
    let side = Vec2::new(-d.y, d.x) * (ARROW_WIDTH / 2.0);
    let back = tip - d * ARROW_LENGTH;
    let mut p = BezPath::new();
    p.move_to(tip);
    p.line_to(back + side);
    p.line_to(back - side);
    p.close_path();
    p
}

/// Arrowheads of a connector: at the start (pointing out of the line start) and at the end.
pub fn arrow_heads(geo: &ConnectorGeometry, props: &ConnectorProps) -> Vec<BezPath> {
    let mut out = Vec::new();
    if props.arrow_start {
        out.push(arrow_head(geo.start, -geo.start_dir));
    }
    if props.arrow_end {
        out.push(arrow_head(geo.end, geo.end_dir));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::Node;

    fn frame(g: &mut SceneGraph, x: f64, y: f64, w: f64, h: f64) -> NodeId {
        let mut n = Node::new("f", NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((x, y));
        let board = g.insert(g.root(), g.get(g.root()).map_or(0, |r| r.children.len()), Node::artboard("a", Size::new(10.0, 10.0))).unwrap();
        g.insert(board, 0, n).unwrap()
    }

    fn on_edge(r: Rect, p: Point) -> bool {
        let inside_x = p.x >= r.x0 - 1e-6 && p.x <= r.x1 + 1e-6;
        let inside_y = p.y >= r.y0 - 1e-6 && p.y <= r.y1 + 1e-6;
        inside_x && inside_y && ((p.x - r.x0).abs() < 1e-6 || (p.x - r.x1).abs() < 1e-6 || (p.y - r.y0).abs() < 1e-6 || (p.y - r.y1).abs() < 1e-6)
    }

    #[test]
    fn elbow_is_orthogonal_and_ends_on_edges() {
        let mut g = SceneGraph::new();
        let a = frame(&mut g, 0.0, 0.0, 100.0, 60.0);
        let b = frame(&mut g, 300.0, 200.0, 80.0, 80.0);
        for (sa, sb) in [(1, 3), (2, 0), (0, 2), (3, 1), (1, 1), (0, 0)] {
            let from = resolve_anchor(&g, &ConnectorAnchor::Node { node: a, site: sa }).unwrap();
            let to = resolve_anchor(&g, &ConnectorAnchor::Node { node: b, site: sb }).unwrap();
            let geo = route(ConnectorStyle::Elbow, &from, &to);
            assert!(is_orthogonal(&geo.points), "{sa}->{sb}: {:?}", geo.points);
            assert!(on_edge(from.bounds.unwrap(), geo.start));
            assert!(on_edge(to.bounds.unwrap(), geo.end));
        }
    }

    #[test]
    fn elbow_goes_around_the_frame_instead_of_through_it() {
        let mut g = SceneGraph::new();
        let a = frame(&mut g, 0.0, 0.0, 100.0, 100.0);
        let b = frame(&mut g, 200.0, 0.0, 100.0, 100.0);
        // Right edge of A to the right edge of B: the line has to loop around B.
        let from = resolve_anchor(&g, &ConnectorAnchor::Node { node: a, site: 1 }).unwrap();
        let to = resolve_anchor(&g, &ConnectorAnchor::Node { node: b, site: 1 }).unwrap();
        let geo = route(ConnectorStyle::Elbow, &from, &to);
        let rb = to.bounds.unwrap();
        for w in geo.points.windows(2) {
            assert!(!blocked_segment(&[rb], w[0], w[1]), "segment crosses B: {:?}", geo.points);
        }
    }

    #[test]
    fn route_follows_a_moved_frame() {
        let mut g = SceneGraph::new();
        let a = frame(&mut g, 0.0, 0.0, 100.0, 60.0);
        let b = frame(&mut g, 300.0, 0.0, 100.0, 60.0);
        let c = g.insert(g.root(), 2, Node::new("c", NodeKind::Connector {
            from: ConnectorAnchor::Node { node: a, site: 1 },
            to: ConnectorAnchor::Node { node: b, site: 3 },
            style: ConnectorStyle::Elbow,
            props: ConnectorProps::default(),
        }))
        .unwrap();
        let before = connector_geometry(&g, c).unwrap();
        g.get_mut(b).unwrap().transform = Affine::translate((300.0, 150.0));
        let after = connector_geometry(&g, c).unwrap();
        assert_ne!(before.end, after.end);
        assert_eq!(after.end, Point::new(300.0, 180.0));
        assert!(is_orthogonal(&after.points));
        // A deleted frame leaves the connector unresolved rather than stale.
        g.remove(b).unwrap();
        assert!(connector_geometry(&g, c).is_none());
    }

    #[test]
    fn curve_leaves_along_the_normals() {
        let mut g = SceneGraph::new();
        let a = frame(&mut g, 0.0, 0.0, 100.0, 60.0);
        let b = frame(&mut g, 300.0, 100.0, 100.0, 60.0);
        let from = resolve_anchor(&g, &ConnectorAnchor::Node { node: a, site: 1 }).unwrap();
        let to = resolve_anchor(&g, &ConnectorAnchor::Node { node: b, site: 3 }).unwrap();
        let geo = route(ConnectorStyle::Curved, &from, &to);
        assert_eq!(geo.points.len(), 4);
        assert_eq!(geo.points[1].y, geo.points[0].y);
        assert!(geo.points[1].x > geo.points[0].x);
        assert_eq!(geo.points[2].y, geo.points[3].y);
        assert!(geo.points[2].x < geo.points[3].x);
    }

    #[test]
    fn free_end_and_port_resolve() {
        let mut g = SceneGraph::new();
        let a = frame(&mut g, 0.0, 0.0, 100.0, 100.0);
        let mut port = Node::new("out", NodeKind::Frame { size: Size::new(10.0, 10.0), clip: false, constraints: None, layout: None });
        port.transform = Affine::translate((90.0, 45.0));
        g.insert(a, 0, port).unwrap();
        let e = resolve_anchor(&g, &ConnectorAnchor::Port { node: a, name: "out".into() }).unwrap();
        assert_eq!(e.point, Point::new(95.0, 50.0));
        assert_eq!(e.normal, Vec2::new(1.0, 0.0));
        assert!(resolve_anchor(&g, &ConnectorAnchor::Port { node: a, name: "nope".into() }).is_none());
        let free = resolve_anchor(&g, &ConnectorAnchor::Point { x: 400.0, y: 10.0 }).unwrap();
        let geo = route(ConnectorStyle::Elbow, &e, &free);
        assert!(is_orthogonal(&geo.points));
        assert_eq!(geo.end, Point::new(400.0, 10.0));
    }

    #[test]
    fn arrowhead_points_along_the_line() {
        let head = arrow_head(Point::new(10.0, 0.0), Vec2::new(1.0, 0.0));
        let b = head.bounding_box();
        assert!((b.x1 - 10.0).abs() < 1e-9 && (b.x0 - (10.0 - ARROW_LENGTH)).abs() < 1e-9);
    }
}
