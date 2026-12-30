//! Smart Animate (Req 47): matches layers of two frames by name path and interpolates them.
//!
//! [`snapshot`] reads the animatable state of every layer under a frame. [`smart_animate`]
//! turns two snapshots and a progress value into a list of [`NodeOverride`]s the renderer
//! applies on top of the document. Matched layers are overrides of the end frame's nodes;
//! layers that exist in only one frame fade out (start frame's nodes) or in (end frame's nodes).
//! The document is never changed.

use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};

use lamina_scene::{DocumentModel, NodeId, NodeKind, Rgba};

/// The animatable state of one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerState {
    /// Local translation in pixels.
    pub position: (f64, f64),
    /// Width and height. `None` for layers without an intrinsic size.
    pub size: Option<(f64, f64)>,
    pub opacity: f64,
    /// Radians, counter-clockwise positive in the transform's own space.
    pub rotation: f64,
    /// The scene model has no corner radius yet, so [`snapshot`] reports 0.
    pub corner_radius: f64,
    /// Solid fill colour. `None` for layers without one.
    pub fill: Option<Rgba>,
}

/// One layer under a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotLayer {
    pub node: NodeId,
    /// Layer names from the frame down, joined with `/`.
    pub path: String,
    pub state: LayerState,
}

/// Every layer below a frame, parents before children, siblings bottom to top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub layers: Vec<SnapshotLayer>,
}

/// The state to draw one node with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeOverride {
    pub node: NodeId,
    pub state: LayerState,
}

/// Reads the layers below `frame`. A missing frame gives an empty snapshot.
pub fn snapshot(m: &DocumentModel, frame: NodeId) -> Snapshot {
    let mut out = Snapshot::default();
    let Some(root) = m.graph.get(frame) else { return out };
    let mut stack: Vec<(NodeId, String)> = root.children.iter().rev().map(|c| (*c, String::new())).collect();
    while let Some((id, prefix)) = stack.pop() {
        let Some(n) = m.graph.get(id) else { continue };
        let path = if prefix.is_empty() { n.name.clone() } else { format!("{prefix}/{}", n.name) };
        let c = n.transform.as_coeffs();
        let size = match &n.kind {
            NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => Some((size.width, size.height)),
            _ => None,
        };
        let fill = match &n.kind {
            NodeKind::VectorPath { fill: Some(f), .. } => Some(f.color),
            _ => None,
        };
        out.layers.push(SnapshotLayer {
            node: id,
            path: path.clone(),
            state: LayerState {
                position: (c[4], c[5]),
                size,
                opacity: f64::from(n.opacity),
                rotation: c[1].atan2(c[0]),
                corner_radius: 0.0,
                fill,
            },
        });
        for child in n.children.iter().rev() {
            stack.push((*child, path.clone()));
        }
    }
    out
}

fn srgb_to_linear(v: f32) -> f64 {
    let v = f64::from(v);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f64) -> f32 {
    let v = v.clamp(0.0, 1.0);
    (if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) as f32
}

/// Interpolates two sRGB colours in linear light. Alpha is interpolated directly.
pub fn lerp_color(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let mix = |x: f32, y: f32| {
        let (lx, ly) = (srgb_to_linear(x), srgb_to_linear(y));
        linear_to_srgb(lx + (ly - lx) * t)
    };
    let alpha = f64::from(a.a) + (f64::from(b.a) - f64::from(a.a)) * t;
    Rgba::new(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), alpha.clamp(0.0, 1.0) as f32)
}

/// Interpolates by the shortest way around the circle.
fn lerp_angle(a: f64, b: f64, t: f64) -> f64 {
    let mut d = (b - a) % TAU;
    if d > PI {
        d -= TAU;
    } else if d < -PI {
        d += TAU;
    }
    a + d * t
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Interpolates two layer states. `t <= 0` gives exactly `a` and `t >= 1` exactly `b`. Optional
/// parts present on only one side stay on `a`'s value until the end.
pub fn lerp_state(a: &LayerState, b: &LayerState, t: f64) -> LayerState {
    if !t.is_finite() || t <= 0.0 {
        return *a;
    }
    if t >= 1.0 {
        return *b;
    }
    LayerState {
        position: (lerp(a.position.0, b.position.0, t), lerp(a.position.1, b.position.1, t)),
        size: match (a.size, b.size) {
            (Some(s), Some(e)) => Some((lerp(s.0, e.0, t), lerp(s.1, e.1, t))),
            (s, _) => s,
        },
        opacity: lerp(a.opacity, b.opacity, t),
        rotation: lerp_angle(a.rotation, b.rotation, t),
        corner_radius: lerp(a.corner_radius, b.corner_radius, t),
        fill: match (a.fill, b.fill) {
            (Some(s), Some(e)) => Some(lerp_color(s, e, t)),
            (s, _) => s,
        },
    }
}

/// Pairs layers by path. Layers sharing a path pair up in order of appearance.
fn index(s: &Snapshot) -> BTreeMap<(&str, usize), &SnapshotLayer> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for l in &s.layers {
        let k = seen.entry(l.path.as_str()).or_insert(0);
        out.insert((l.path.as_str(), *k), l);
        *k += 1;
    }
    out
}

/// Overrides for progress `t` (0 to 1) between two frames.
///
/// - Matched layers become overrides of the end frame's node with interpolated state. At
///   `t = 0` the state equals the start layer and at `t = 1` the end layer.
/// - Layers only in the end frame fade in: opacity is `end * t`.
/// - Layers only in the start frame fade out: opacity is `start * (1 - t)`.
///
/// The result is ordered start-only layers first, then the end frame's layers in order.
pub fn smart_animate(start: &Snapshot, end: &Snapshot, t: f64) -> Vec<NodeOverride> {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 1.0 };
    let (si, ei) = (index(start), index(end));
    let mut out = Vec::new();
    for (k, s) in &si {
        if !ei.contains_key(k) {
            out.push(NodeOverride { node: s.node, state: LayerState { opacity: s.state.opacity * (1.0 - t), ..s.state } });
        }
    }
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &end.layers {
        let n = seen.entry(e.path.as_str()).or_insert(0);
        let key = (e.path.as_str(), *n);
        *n += 1;
        let state = match si.get(&key) {
            Some(s) => lerp_state(&s.state, &e.state, t),
            None => LayerState { opacity: e.state.opacity * t, ..e.state },
        };
        out.push(NodeOverride { node: e.node, state });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::{Fill, FillRule, Node};

    fn path_node(name: &str, color: Rgba) -> Node {
        Node::new(name, NodeKind::VectorPath { subpaths: vec![], fill: Some(Fill { color, rule: FillRule::NonZero }), stroke: None })
    }

    struct Fix {
        m: DocumentModel,
        a: NodeId,
        b: NodeId,
        a_btn: NodeId,
        b_btn: NodeId,
        a_only: NodeId,
        b_only: NodeId,
    }

    fn fix() -> Fix {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let a = m.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let b = m.graph.insert(root, 1, Node::artboard("B", Size::new(100.0, 100.0))).unwrap();
        let a_grp = m.graph.insert(a, 0, Node::group("card")).unwrap();
        let b_grp = m.graph.insert(b, 0, Node::group("card")).unwrap();
        let a_btn = m.graph.insert(a_grp, 0, path_node("btn", Rgba::new(1.0, 0.0, 0.0, 1.0))).unwrap();
        let b_btn = m.graph.insert(b_grp, 0, path_node("btn", Rgba::new(0.0, 0.0, 1.0, 1.0))).unwrap();
        let a_only = m.graph.insert(a, 1, Node::group("old")).unwrap();
        let b_only = m.graph.insert(b, 1, Node::group("new")).unwrap();
        m.graph.get_mut(a_btn).unwrap().transform = Affine::translate((10.0, 20.0)) * Affine::rotate(0.5);
        m.graph.get_mut(a_btn).unwrap().opacity = 0.2;
        m.graph.get_mut(b_btn).unwrap().transform = Affine::translate((110.0, 220.0)) * Affine::rotate(-0.5);
        m.graph.get_mut(b_btn).unwrap().opacity = 1.0;
        Fix { m, a, b, a_btn, b_btn, a_only, b_only }
    }

    fn find(o: &[NodeOverride], n: NodeId) -> LayerState {
        o.iter().find(|x| x.node == n).unwrap().state
    }

    #[test]
    fn snapshot_builds_name_paths() {
        let f = fix();
        let s = snapshot(&f.m, f.a);
        let paths: Vec<&str> = s.layers.iter().map(|l| l.path.as_str()).collect();
        assert_eq!(paths, ["card", "card/btn", "old"]);
        assert!(snapshot(&f.m, NodeId(9999)).layers.is_empty());
    }

    #[test]
    fn endpoints_equal_start_and_end_states() {
        let f = fix();
        let (s, e) = (snapshot(&f.m, f.a), snapshot(&f.m, f.b));
        let at0 = smart_animate(&s, &e, 0.0);
        let at1 = smart_animate(&s, &e, 1.0);
        let start_btn = s.layers.iter().find(|l| l.node == f.a_btn).unwrap().state;
        let end_btn = e.layers.iter().find(|l| l.node == f.b_btn).unwrap().state;
        assert_eq!(find(&at0, f.b_btn), start_btn);
        assert_eq!(find(&at1, f.b_btn), end_btn);
    }

    #[test]
    fn midpoint_interpolates_position_opacity_and_rotation() {
        let f = fix();
        let (s, e) = (snapshot(&f.m, f.a), snapshot(&f.m, f.b));
        let mid = find(&smart_animate(&s, &e, 0.5), f.b_btn);
        assert!((mid.position.0 - 60.0).abs() < 1e-9 && (mid.position.1 - 120.0).abs() < 1e-9);
        assert!((mid.opacity - 0.6).abs() < 1e-6);
        assert!(mid.rotation.abs() < 1e-9);
    }

    #[test]
    fn rotation_takes_the_shortest_way() {
        let (a, b) = (3.0, -3.0);
        // The short way from 3 to -3 passes through pi, not 0.
        let mid = lerp_angle(a, b, 0.5);
        assert!((mid.abs() - PI).abs() < 1e-9);
    }

    #[test]
    fn colour_mixes_in_linear_light() {
        let mid = lerp_color(Rgba::new(0.0, 0.0, 0.0, 1.0), Rgba::new(1.0, 1.0, 1.0, 1.0), 0.5);
        // Half linear light is sRGB 0.735, not 0.5.
        assert!((mid.r - 0.735).abs() < 0.002, "{}", mid.r);
        assert_eq!(lerp_color(Rgba::BLACK, Rgba::new(1.0, 1.0, 1.0, 1.0), 0.0), Rgba::BLACK);
    }

    #[test]
    fn unmatched_layers_fade() {
        let f = fix();
        let (s, e) = (snapshot(&f.m, f.a), snapshot(&f.m, f.b));
        let o0 = smart_animate(&s, &e, 0.0);
        assert_eq!(find(&o0, f.b_only).opacity, 0.0);
        assert_eq!(find(&o0, f.a_only).opacity, 1.0);
        let o1 = smart_animate(&s, &e, 1.0);
        assert_eq!(find(&o1, f.b_only).opacity, 1.0);
        assert_eq!(find(&o1, f.a_only).opacity, 0.0);
        let half = smart_animate(&s, &e, 0.5);
        assert_eq!(find(&half, f.b_only).opacity, 0.5);
        assert_eq!(find(&half, f.a_only).opacity, 0.5);
    }

    #[test]
    fn duplicate_names_pair_in_order() {
        let mut f = fix();
        let a2 = f.m.graph.insert(f.a, 2, Node::group("dup")).unwrap();
        let a3 = f.m.graph.insert(f.a, 3, Node::group("dup")).unwrap();
        let b2 = f.m.graph.insert(f.b, 2, Node::group("dup")).unwrap();
        f.m.graph.get_mut(a2).unwrap().opacity = 0.0;
        f.m.graph.get_mut(a3).unwrap().opacity = 1.0;
        let (s, e) = (snapshot(&f.m, f.a), snapshot(&f.m, f.b));
        // The first dup pairs with the first dup. The second has no partner and fades out.
        assert_eq!(find(&smart_animate(&s, &e, 0.0), b2).opacity, 0.0);
        assert_eq!(find(&smart_animate(&s, &e, 1.0), a3).opacity, 0.0);
    }

    #[test]
    fn size_and_corner_radius_interpolate() {
        let mut a = LayerState { position: (0.0, 0.0), size: None, opacity: 1.0, rotation: 0.0, corner_radius: 0.0, fill: None };
        let mut b = a;
        a.size = Some((10.0, 20.0));
        b.size = Some((30.0, 60.0));
        b.corner_radius = 8.0;
        let m = lerp_state(&a, &b, 0.5);
        assert_eq!(m.size, Some((20.0, 40.0)));
        assert_eq!(m.corner_radius, 4.0);
    }
}
