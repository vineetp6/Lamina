//! Blend commands (Req 16).
//!
//! A blend is a group node with `GeometryOp::Blend`. Its children are the intermediate paths
//! between consecutive sources, each with its own interpolated stroke width and colour (in
//! linear light). The sources stay where they are. [`recompute_blends`] refreshes the children
//! after a source changes (Req 16.4). Paths with different anchor counts are resampled by
//! `lamina_geom::blend` (Req 16.5).

use lamina_geom::blend::{blend_spaced, lerp, lerp_color_linear, step_params, BlendSpacing, MAX_STEPS};
use lamina_geom::symbol::transform_subpaths;
use lamina_geom::SubPath;
use lamina_scene::{Fill, GeometryOp, Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke};
use serde::{Deserialize, Serialize};

use crate::diff::{DiffEdit, GraphOp};
use crate::{CommandError, Result};

pub const KIND_BLEND_EDIT: u16 = 341;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BlendOp {
    /// Creates a blend group above the topmost source. Created ids: `[group]`.
    Create { sources: Vec<NodeId>, steps: u32, spacing: BlendSpacing, name: String },
    /// Changes the step count and spacing of an existing blend.
    SetParams { id: NodeId, steps: u32, spacing: BlendSpacing },
}

pub type BlendEdit = DiffEdit<BlendOp>;

/// Blend `sources` (two or more paths with one parent) with `steps` paths between each pair.
pub fn create_blend(sources: Vec<NodeId>, steps: u32, spacing: BlendSpacing) -> BlendEdit {
    DiffEdit::new(BlendOp::Create { sources, steps, spacing, name: "Blend".into() })
}

pub fn set_blend_params(id: NodeId, steps: u32, spacing: BlendSpacing) -> BlendEdit {
    DiffEdit::new(BlendOp::SetParams { id, steps, spacing })
}

fn invalid(s: impl Into<String>) -> CommandError {
    CommandError::Invalid(s.into())
}

/// One intermediate path: geometry in the parent space and its paint.
struct Step {
    subpaths: Vec<SubPath>,
    fill: Option<Fill>,
    stroke: Option<Stroke>,
}

/// Fill and stroke of a source: the legacy fields, else the first fill and stroke of its stack.
fn paint_of(n: &Node) -> (Option<Fill>, Option<Stroke>) {
    let NodeKind::VectorPath { fill, stroke, .. } = &n.kind else { return (None, None) };
    let fill = fill.or_else(|| n.appearance.fills.first().copied());
    let stroke = stroke.or_else(|| n.appearance.strokes.first().map(|s| s.stroke));
    (fill, stroke)
}

fn mix(a: Rgba, b: Rgba, s: f64) -> Rgba {
    let c = lerp_color_linear([a.r, a.g, a.b, a.a], [b.r, b.g, b.b, b.a], s);
    Rgba::new(c[0], c[1], c[2], c[3])
}

fn mix_paint(a: (Option<Fill>, Option<Stroke>), b: (Option<Fill>, Option<Stroke>), s: f64) -> (Option<Fill>, Option<Stroke>) {
    let fill = match (a.0, b.0) {
        (Some(x), Some(y)) => Some(Fill { color: mix(x.color, y.color, s), rule: x.rule }),
        (x, y) => x.or(y),
    };
    let stroke = match (a.1, b.1) {
        (Some(x), Some(y)) => Some(Stroke {
            color: mix(x.color, y.color, s),
            width: lerp(x.width, y.width, s),
            miter_limit: lerp(x.miter_limit, y.miter_limit, s).max(1.0),
            ..x
        }),
        (x, y) => x.or(y),
    };
    (fill, stroke)
}

/// Geometry of a source in its parent's space.
fn source_geometry(g: &SceneGraph, id: NodeId) -> Result<(NodeId, Vec<SubPath>)> {
    let n = g.get(id).ok_or(CommandError::MissingNode(id))?;
    let NodeKind::VectorPath { subpaths, .. } = &n.kind else {
        return Err(invalid("blend sources must be vector paths"));
    };
    let parent = n.parent.ok_or_else(|| invalid("the root cannot be a blend source"))?;
    let sps: Vec<SubPath> = transform_subpaths(n.transform, subpaths).into_iter().filter(|s| !s.anchors.is_empty()).collect();
    if sps.is_empty() {
        return Err(invalid("a blend source has no geometry"));
    }
    Ok((parent, sps))
}

/// The intermediate paths for `sources`: `steps` between each consecutive pair.
fn compute(g: &SceneGraph, sources: &[NodeId], steps: u32, spacing: BlendSpacing) -> Result<Vec<Step>> {
    let mut geoms = Vec::with_capacity(sources.len());
    for id in sources {
        geoms.push(source_geometry(g, *id)?.1);
    }
    let params = step_params(steps.min(MAX_STEPS), spacing);
    let mut out = Vec::new();
    for (pair, ids) in geoms.windows(2).zip(sources.windows(2)) {
        let (a, b) = (&pair[0], &pair[1]);
        let n = a.len().min(b.len());
        // blended[k][j] is step j of subpath pair k.
        let blended: Vec<Vec<SubPath>> = (0..n).map(|k| blend_spaced(&a[k], &b[k], steps, spacing)).collect();
        let pa = paint_of(g.get(ids[0]).ok_or(CommandError::MissingNode(ids[0]))?);
        let pb = paint_of(g.get(ids[1]).ok_or(CommandError::MissingNode(ids[1]))?);
        for (j, s) in params.iter().enumerate() {
            let (fill, stroke) = mix_paint(pa, pb, *s);
            out.push(Step { subpaths: blended.iter().map(|b| b[j].clone()).collect(), fill, stroke });
        }
    }
    Ok(out)
}

/// Brings the children of blend group `id` in line with `steps`. Updates children in place when
/// the count matches. Returns whether anything changed.
fn rebuild(g: &mut SceneGraph, id: NodeId, steps: Vec<Step>) -> Result<bool> {
    let kids = g.get(id).ok_or(CommandError::MissingNode(id))?.children.clone();
    if kids.len() != steps.len() {
        for k in kids {
            g.remove(k)?;
        }
        for (i, s) in steps.into_iter().enumerate() {
            let node = Node::new(format!("Blend step {}", i + 1), NodeKind::VectorPath { subpaths: s.subpaths, fill: s.fill, stroke: s.stroke });
            g.insert(id, i, node)?;
        }
        return Ok(true);
    }
    let mut changed = false;
    for (k, s) in kids.into_iter().zip(steps) {
        let n = g.get_mut(k).ok_or(CommandError::MissingNode(k))?;
        let fresh = NodeKind::VectorPath { subpaths: s.subpaths, fill: s.fill, stroke: s.stroke };
        if n.kind != fresh {
            n.kind = fresh;
            changed = true;
        }
    }
    Ok(changed)
}

fn check_steps(steps: u32) -> Result<()> {
    if (1..=MAX_STEPS).contains(&steps) {
        Ok(())
    } else {
        Err(invalid(format!("steps must be between 1 and {MAX_STEPS}")))
    }
}

fn create(g: &mut SceneGraph, sources: &[NodeId], steps: u32, spacing: BlendSpacing, name: &str) -> Result<Vec<NodeId>> {
    check_steps(steps)?;
    if sources.len() < 2 {
        return Err(invalid("a blend needs at least two paths"));
    }
    let mut parent = None;
    let mut top = 0;
    for (i, id) in sources.iter().enumerate() {
        if sources[..i].contains(id) {
            return Err(invalid("duplicate blend source"));
        }
        let (p, _) = source_geometry(g, *id)?;
        if *parent.get_or_insert(p) != p {
            return Err(invalid("blend sources must share a parent"));
        }
        let idx = g.get(p).and_then(|n| n.children.iter().position(|c| c == id)).ok_or(CommandError::MissingNode(*id))?;
        top = top.max(idx);
    }
    let parent = parent.ok_or_else(|| invalid("no blend sources"))?;
    let result = compute(g, sources, steps, spacing)?;
    let mut grp = Node::group(name);
    grp.geometry_op = GeometryOp::Blend { sources: sources.to_vec(), steps, spacing };
    let grp = g.insert(parent, top + 1, grp)?;
    rebuild(g, grp, result)?;
    Ok(vec![grp])
}

fn set_params(g: &mut SceneGraph, id: NodeId, steps: u32, spacing: BlendSpacing) -> Result<Vec<NodeId>> {
    check_steps(steps)?;
    let n = g.get(id).ok_or(CommandError::MissingNode(id))?;
    let GeometryOp::Blend { sources, .. } = n.geometry_op.clone() else {
        return Err(invalid("node is not a blend"));
    };
    let result = compute(g, &sources, steps, spacing)?;
    g.get_mut(id).ok_or(CommandError::MissingNode(id))?.geometry_op = GeometryOp::Blend { sources, steps, spacing };
    rebuild(g, id, result)?;
    Ok(vec![])
}

impl GraphOp for BlendOp {
    const KIND: u16 = KIND_BLEND_EDIT;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        match self {
            BlendOp::Create { sources, steps, spacing, name } => create(g, sources, *steps, *spacing, name),
            BlendOp::SetParams { id, steps, spacing } => set_params(g, *id, *steps, *spacing),
        }
    }
}

/// Recomputes one blend group from its sources. Returns `Ok(true)` if its children changed. A
/// blend whose sources are missing or have no geometry is left as it was.
pub fn recompute_blend(g: &mut SceneGraph, id: NodeId) -> Result<bool> {
    let n = g.get(id).ok_or(CommandError::MissingNode(id))?;
    let GeometryOp::Blend { sources, steps, spacing } = n.geometry_op.clone() else {
        return Ok(false);
    };
    let Ok(result) = compute(g, &sources, steps, spacing) else { return Ok(false) };
    rebuild(g, id, result)
}

/// Recomputes every blend in the graph. Returns the groups whose children changed. Blends whose
/// sources are other blends' results settle within a few passes.
pub fn recompute_blends(g: &mut SceneGraph) -> Vec<NodeId> {
    let ids: Vec<NodeId> = g.iter().filter(|n| matches!(n.geometry_op, GeometryOp::Blend { .. })).map(|n| n.id).collect();
    let mut changed = Vec::new();
    for _ in 0..ids.len().max(1) {
        let mut any = false;
        for id in &ids {
            if matches!(recompute_blend(g, *id), Ok(true)) {
                any = true;
                if !changed.contains(id) {
                    changed.push(*id);
                }
            }
        }
        if !any {
            break;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document};
    use lamina_geom::kurbo::{Affine, Rect, Size};
    use lamina_geom::primitives;

    fn path(name: &str, sp: SubPath, color: Rgba, width: f64) -> Node {
        Node::new(name, NodeKind::VectorPath { subpaths: vec![sp], fill: Some(Fill { color, rule: Default::default() }), stroke: Some(Stroke::new(color, width)) })
    }

    fn setup() -> (Document, NodeId, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        let a = d.graph.insert(ab, 0, path("a", primitives::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Rgba::new(0.0, 0.0, 0.0, 1.0), 2.0)).unwrap();
        let tri = SubPath::new(
            [(50.0, 0.0), (60.0, 0.0), (55.0, 8.0)].iter().map(|(x, y)| lamina_geom::Anchor::corner(lamina_geom::kurbo::Point::new(*x, *y))).collect(),
            true,
        );
        let b = d.graph.insert(ab, 1, path("b", tri, Rgba::new(1.0, 1.0, 1.0, 1.0), 6.0)).unwrap();
        (d, ab, a, b)
    }

    #[test]
    fn creates_the_requested_steps_with_interpolated_paint() {
        let (mut d, ab, a, b) = setup();
        let mut cmd = create_blend(vec![a, b], 3, BlendSpacing::Even);
        cmd.apply(&mut d.graph).unwrap();
        let grp = cmd.created()[0];
        let kids = d.graph.get(grp).unwrap().children.clone();
        assert_eq!(kids.len(), 3);
        assert_eq!(d.graph.get(ab).unwrap().children, vec![a, b, grp]);
        let widths: Vec<f64> = kids
            .iter()
            .map(|k| match &d.graph.get(*k).unwrap().kind {
                NodeKind::VectorPath { stroke: Some(s), .. } => s.width,
                _ => panic!(),
            })
            .collect();
        assert!((widths[0] - 3.0).abs() < 1e-9 && (widths[1] - 4.0).abs() < 1e-9 && (widths[2] - 5.0).abs() < 1e-9);
        // Black to white in linear light: the middle step is brighter than sRGB 0.5.
        let NodeKind::VectorPath { fill: Some(f), .. } = &d.graph.get(kids[1]).unwrap().kind else { panic!() };
        assert!(f.color.r > 0.7 && f.color.r < 0.75);
        // All steps share one anchor count, the larger of the two sources.
        let counts: Vec<usize> = kids
            .iter()
            .map(|k| match &d.graph.get(*k).unwrap().kind {
                NodeKind::VectorPath { subpaths, .. } => subpaths[0].anchors.len(),
                _ => 0,
            })
            .collect();
        assert!(counts.iter().all(|c| *c == counts[0]) && counts[0] >= 4);
    }

    #[test]
    fn source_changes_recompute_and_undo_redo_are_exact() {
        let (mut d, ab, a, b) = setup();
        d.execute(Box::new(create_blend(vec![a, b], 2, BlendSpacing::Even))).unwrap();
        let grp = *d.graph.get(ab).unwrap().children.last().unwrap();
        let first = d.graph.get(grp).unwrap().children[0];
        let before = d.graph.get(first).unwrap().kind.clone();
        d.execute(Box::new(crate::SetTransform::new(a, Affine::translate((0.0, 30.0))))).unwrap();
        assert_eq!(recompute_blends(&mut d.graph), vec![grp]);
        assert_ne!(d.graph.get(first).unwrap().kind, before);
        assert!(recompute_blends(&mut d.graph).is_empty(), "recompute is idempotent");
        d.undo().unwrap();
        recompute_blends(&mut d.graph);
        assert_eq!(d.graph.get(first).unwrap().kind, before);
        d.undo().unwrap();
        assert!(d.graph.get(grp).is_none());
        d.redo().unwrap();
        assert_eq!(d.graph.get(grp).unwrap().children.len(), 2);
    }

    #[test]
    fn three_sources_blend_pairwise_and_params_can_change() {
        let (mut d, ab, a, b) = setup();
        let mut copy = d.graph.get(a).unwrap().clone();
        (copy.id, copy.parent, copy.children) = (NodeId::UNASSIGNED, None, vec![]);
        let c = d.graph.insert(ab, 2, copy).unwrap();
        d.graph.get_mut(c).unwrap().transform = Affine::translate((100.0, 0.0));
        let mut cmd = create_blend(vec![a, b, c], 2, BlendSpacing::EaseIn);
        cmd.apply(&mut d.graph).unwrap();
        let grp = cmd.created()[0];
        assert_eq!(d.graph.get(grp).unwrap().children.len(), 4);
        d.execute(Box::new(set_blend_params(grp, 5, BlendSpacing::Even))).unwrap();
        assert_eq!(d.graph.get(grp).unwrap().children.len(), 10);
        d.undo().unwrap();
        assert_eq!(d.graph.get(grp).unwrap().children.len(), 4);
    }

    #[test]
    fn bad_input_is_rejected_without_changes() {
        let (mut d, ab, a, b) = setup();
        let g = d.graph.insert(ab, 2, Node::group("g")).unwrap();
        let before = d.graph.clone();
        for cmd in [
            create_blend(vec![a], 3, BlendSpacing::Even),
            create_blend(vec![a, a], 3, BlendSpacing::Even),
            create_blend(vec![a, b], 0, BlendSpacing::Even),
            create_blend(vec![a, b], MAX_STEPS + 1, BlendSpacing::Even),
            create_blend(vec![a, g], 3, BlendSpacing::Even),
        ] {
            assert!(d.execute(Box::new(cmd)).is_err());
        }
        assert!(d.execute(Box::new(set_blend_params(a, 3, BlendSpacing::Even))).is_err());
        assert_eq!(d.graph, before);
    }
}
