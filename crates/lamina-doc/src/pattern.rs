//! Pattern Editor commands (Req 15.4): a pattern becomes a fill in the Appearance Stack. The
//! edit is additive. Existing fills and strokes are kept, and the pattern paints above the fills
//! and below the strokes.

use lamina_geom::kurbo::Rect;
use lamina_geom::pattern::pattern_geometry;
use lamina_geom::SubPath;
use lamina_scene::{NodeId, NodeKind, PatternFill, SceneGraph};

use crate::appearance::SetAppearance;
use crate::{CommandError, Result};

fn invalid(s: impl Into<String>) -> CommandError {
    CommandError::Invalid(s.into())
}

fn check(p: &PatternFill) -> Result<()> {
    p.spec.validate().map_err(|e| invalid(e.to_string()))?;
    let finite = p
        .tile
        .iter()
        .flat_map(|s| s.anchors.iter())
        .all(|a| [a.pos.x, a.pos.y, a.handle_in.x, a.handle_in.y, a.handle_out.x, a.handle_out.y].iter().all(|v| v.is_finite()));
    if !finite || ![p.color.r, p.color.g, p.color.b, p.color.a].iter().all(|c| c.is_finite()) {
        return Err(invalid("pattern tile and colour must be finite"));
    }
    Ok(())
}

fn path_node(g: &SceneGraph, id: NodeId) -> Result<&lamina_scene::Node> {
    let n = g.get(id).ok_or(CommandError::MissingNode(id))?;
    if matches!(n.kind, NodeKind::VectorPath { .. }) {
        Ok(n)
    } else {
        Err(invalid("only vector paths can have a pattern fill"))
    }
}

/// Adds `pattern` to the node's Appearance Stack, or replaces the pattern at `replace`.
pub fn apply_pattern_command(g: &SceneGraph, id: NodeId, pattern: PatternFill, replace: Option<usize>) -> Result<SetAppearance> {
    check(&pattern)?;
    let mut a = path_node(g, id)?.appearance.clone();
    match replace {
        Some(i) => *a.patterns.get_mut(i).ok_or_else(|| invalid("pattern index is out of range"))? = pattern,
        None => a.patterns.push(pattern),
    }
    Ok(SetAppearance::new(id, a))
}

/// Removes the pattern at `index` from the node's Appearance Stack.
pub fn remove_pattern_command(g: &SceneGraph, id: NodeId, index: usize) -> Result<SetAppearance> {
    let mut a = path_node(g, id)?.appearance.clone();
    if index >= a.patterns.len() {
        return Err(invalid("pattern index is out of range"));
    }
    a.patterns.remove(index);
    Ok(SetAppearance::new(id, a))
}

/// Repeated tile geometry covering `area`, for the live preview while the tile is edited
/// (Req 15.2).
pub fn preview_pattern(pattern: &PatternFill, area: Rect) -> Result<Vec<SubPath>> {
    check(pattern)?;
    pattern_geometry(&pattern.tile, &pattern.spec, area).map_err(|e| invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_geom::kurbo::Size;
    use lamina_geom::pattern::{PatternLayout, PatternSpec};
    use lamina_geom::primitives;
    use lamina_scene::{Fill, Node, Rgba};

    fn pattern(layout: PatternLayout) -> PatternFill {
        PatternFill {
            name: "dots".into(),
            spec: PatternSpec::new(layout, 10.0, 10.0),
            tile: vec![primitives::rectangle(Rect::new(2.0, 2.0, 6.0, 6.0))],
            color: Rgba::new(0.0, 0.5, 1.0, 1.0),
        }
    }

    fn setup() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let mut n = Node::vector_path("r", vec![primitives::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0))]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::BLACK, rule: Default::default() });
        }
        let id = d.graph.insert(ab, 0, n).unwrap();
        (d, id)
    }

    #[test]
    fn applying_a_pattern_is_additive_replaceable_and_undoable() {
        let (mut d, id) = setup();
        let cmd = apply_pattern_command(&d.graph, id, pattern(PatternLayout::Hex), None).unwrap();
        d.execute(Box::new(cmd)).unwrap();
        let n = d.graph.get(id).unwrap();
        assert_eq!(n.appearance.patterns.len(), 1);
        assert!(matches!(&n.kind, NodeKind::VectorPath { fill: Some(_), .. }), "existing fill is kept");
        let cmd = apply_pattern_command(&d.graph, id, pattern(PatternLayout::Grid), Some(0)).unwrap();
        d.execute(Box::new(cmd)).unwrap();
        assert_eq!(d.graph.get(id).unwrap().appearance.patterns[0].spec.layout, PatternLayout::Grid);
        let rec = d.history.done()[1].serialize();
        assert!(crate::deserialize_command(&rec).is_ok());
        let cmd = remove_pattern_command(&d.graph, id, 0).unwrap();
        d.execute(Box::new(cmd)).unwrap();
        assert!(d.graph.get(id).unwrap().appearance.patterns.is_empty());
        d.undo().unwrap();
        d.undo().unwrap();
        assert_eq!(d.graph.get(id).unwrap().appearance.patterns[0].spec.layout, PatternLayout::Hex);
    }

    #[test]
    fn invalid_patterns_and_targets_are_rejected() {
        let (d, id) = setup();
        let mut bad = pattern(PatternLayout::Grid);
        bad.spec.tile_w = 0.0;
        assert!(apply_pattern_command(&d.graph, id, bad, None).is_err());
        assert!(apply_pattern_command(&d.graph, id, pattern(PatternLayout::Grid), Some(3)).is_err());
        assert!(apply_pattern_command(&d.graph, d.graph.root(), pattern(PatternLayout::Grid), None).is_err());
        assert!(remove_pattern_command(&d.graph, id, 0).is_err());
    }

    #[test]
    fn preview_repeats_the_tile_over_the_area() {
        let g = preview_pattern(&pattern(PatternLayout::Grid), Rect::new(0.5, 0.5, 29.5, 19.5)).unwrap();
        assert_eq!(g.len(), 6);
    }
}
