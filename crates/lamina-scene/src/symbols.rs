//! The Symbol library as stored in the scene graph (Req 14).
//!
//! The library is a hidden top-level Section whose `a11y.role` is [`LIBRARY_ROLE`]. Each
//! definition is a Group in it with role [`MASTER_ROLE`], and its [`SymbolId`] is the group's
//! node id. Keeping the definitions in the graph means every symbol edit is an ordinary
//! undoable, serialisable graph command and a saved document carries its library.
//!
//! An instance draws the master's children under `instance.transform * override_transform`,
//! optionally recoloured by its tint. Editing the master's nodes therefore updates every
//! instance with no further work (Req 14.2).

use lamina_geom::kurbo::Affine;
use lamina_geom::symbol::{format_affine, parse_affine, transform_subpaths};
use lamina_geom::SubPath;

use crate::{NodeId, NodeKind, Override, Rgba, SceneGraph, SymbolDef, SymbolId};

/// `a11y.role` of the hidden Section that holds symbol definitions.
pub const LIBRARY_ROLE: &str = "symbol-library";
/// `a11y.role` of a symbol definition group.
pub const MASTER_ROLE: &str = "symbol";
/// Override path that holds a per-instance transform.
pub const TRANSFORM_OVERRIDE: &str = "transform";

/// Most nested symbol instances resolved before geometry is cut off (guards bad documents).
pub const MAX_NESTING: usize = 8;

/// The library Section, if the document has symbols.
pub fn library(g: &SceneGraph) -> Option<NodeId> {
    let root = g.get(g.root())?;
    root.children.iter().copied().find(|c| {
        g.get(*c)
            .is_some_and(|n| matches!(n.kind, NodeKind::Section { .. }) && n.a11y.role.as_deref() == Some(LIBRARY_ROLE))
    })
}

/// Master group of `symbol`.
pub fn master(g: &SceneGraph, symbol: SymbolId) -> Option<NodeId> {
    let id = NodeId(symbol.0);
    let n = g.get(id)?;
    let lib = library(g)?;
    (n.parent == Some(lib) && n.a11y.role.as_deref() == Some(MASTER_ROLE)).then_some(id)
}

/// The symbol definitions of the document, in library order.
pub fn symbol_defs(g: &SceneGraph) -> Vec<SymbolDef> {
    let Some(lib) = library(g).and_then(|l| g.get(l)) else { return Vec::new() };
    lib.children
        .iter()
        .filter_map(|c| g.get(*c))
        .filter(|n| n.a11y.role.as_deref() == Some(MASTER_ROLE))
        .map(|n| SymbolDef { id: SymbolId(n.id.0), name: n.name.clone(), root: Some(n.id) })
        .collect()
}

/// Instances of `symbol` anywhere in the graph, in id order.
pub fn instances_of(g: &SceneGraph, symbol: SymbolId) -> Vec<NodeId> {
    g.iter()
        .filter(|n| matches!(&n.kind, NodeKind::SymbolInstance { symbol: s, .. } if *s == symbol))
        .map(|n| n.id)
        .collect()
}

/// The per-instance transform override, identity if there is none or it is malformed.
pub fn override_transform(overrides: &[Override]) -> Affine {
    overrides
        .iter()
        .find(|o| o.path == TRANSFORM_OVERRIDE)
        .and_then(|o| parse_affine(&o.value))
        .unwrap_or(Affine::IDENTITY)
}

/// `overrides` with the transform override set to `t`, or removed when `t` is `None`.
pub fn with_transform_override(overrides: &[Override], t: Option<Affine>) -> Vec<Override> {
    let mut out: Vec<Override> = overrides.iter().filter(|o| o.path != TRANSFORM_OVERRIDE).cloned().collect();
    if let Some(t) = t {
        out.push(Override { path: TRANSFORM_OVERRIDE.into(), value: format_affine(t) });
    }
    out
}

/// A colour recoloured by an instance tint: the tint's colour with the original alpha.
pub fn tint_color(c: Rgba, tint: Rgba) -> Rgba {
    Rgba::new(tint.r, tint.g, tint.b, c.a * tint.a)
}

/// Geometry of the instance `inst` in its parent's space: the master's paths under
/// `inst.transform * override_transform`. Nested instances are resolved too. Returns `None` if
/// `inst` is not a symbol instance with a definition.
pub fn resolve_instance(g: &SceneGraph, inst: NodeId) -> Option<Vec<SubPath>> {
    let n = g.get(inst)?;
    let NodeKind::SymbolInstance { symbol, overrides, .. } = &n.kind else { return None };
    let m = master(g, *symbol)?;
    let mut out = Vec::new();
    collect(g, m, n.transform * override_transform(overrides), 0, &mut out);
    Some(out)
}

fn collect(g: &SceneGraph, master: NodeId, base: Affine, depth: usize, out: &mut Vec<SubPath>) {
    let Some(m) = g.get(master) else { return };
    for c in &m.children {
        walk(g, *c, base, depth, out);
    }
}

fn walk(g: &SceneGraph, id: NodeId, t: Affine, depth: usize, out: &mut Vec<SubPath>) {
    let Some(n) = g.get(id) else { return };
    let t = t * n.transform;
    match &n.kind {
        NodeKind::VectorPath { subpaths, .. } => out.extend(transform_subpaths(t, subpaths)),
        NodeKind::SymbolInstance { symbol, overrides, .. } if depth < MAX_NESTING => {
            if let Some(m) = master(g, *symbol) {
                collect(g, m, t * override_transform(overrides), depth + 1, out);
            }
        }
        _ => {}
    }
    for c in &n.children {
        walk(g, *c, t, depth, out);
    }
}

/// Whether some definition (transitively) contains an instance of itself.
pub fn has_symbol_cycle(g: &SceneGraph) -> bool {
    let defs = symbol_defs(g);
    // Symbols instanced inside each definition's subtree.
    let uses = |m: NodeId| -> Vec<SymbolId> {
        let mut out = Vec::new();
        let mut stack = vec![m];
        while let Some(id) = stack.pop() {
            if let Some(n) = g.get(id) {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                    out.push(*symbol);
                }
                stack.extend(n.children.iter().copied());
            }
        }
        out
    };
    defs.iter().any(|d| {
        let mut seen = vec![d.id];
        let mut todo = uses(NodeId(d.id.0));
        while let Some(s) = todo.pop() {
            if s == d.id {
                return true;
            }
            if seen.contains(&s) {
                continue;
            }
            seen.push(s);
            if let Some(m) = master(g, s) {
                todo.extend(uses(m));
            }
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Node;
    use lamina_geom::kurbo::Size;

    fn lib_graph() -> (SceneGraph, NodeId, NodeId) {
        let mut g = SceneGraph::new();
        let mut section = Node::new("Symbols", NodeKind::Section { label: "Symbols".into(), collapsed: true });
        section.a11y.role = Some(LIBRARY_ROLE.into());
        let lib = g.insert(g.root(), 0, section).unwrap();
        let mut m = Node::group("S");
        m.a11y.role = Some(MASTER_ROLE.into());
        let m = g.insert(lib, 0, m).unwrap();
        let ab = g.insert(g.root(), 1, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        (g, m, ab)
    }

    #[test]
    fn definitions_are_found_by_role_and_cycles_are_detected() {
        let (mut g, m, ab) = lib_graph();
        let sym = SymbolId(m.0);
        assert_eq!(symbol_defs(&g).len(), 1);
        assert_eq!(master(&g, sym), Some(m));
        assert_eq!(master(&g, SymbolId(ab.0)), None);
        let inst = Node::new("i", NodeKind::SymbolInstance { symbol: sym, tint: None, overrides: vec![] });
        let i = g.insert(ab, 0, inst.clone()).unwrap();
        assert_eq!(instances_of(&g, sym), vec![i]);
        assert!(!has_symbol_cycle(&g));
        g.insert(m, 0, inst).unwrap();
        assert!(has_symbol_cycle(&g));
    }

    #[test]
    fn transform_override_round_trips_through_overrides() {
        let t = Affine::translate((3.0, 4.0));
        let o = with_transform_override(&[Override { path: "x".into(), value: "y".into() }], Some(t));
        assert_eq!(o.len(), 2);
        assert_eq!(override_transform(&o), t);
        assert_eq!(override_transform(&with_transform_override(&o, None)), Affine::IDENTITY);
        assert_eq!(tint_color(Rgba::new(0.1, 0.2, 0.3, 0.5), Rgba::new(1.0, 0.0, 0.0, 1.0)), Rgba::new(1.0, 0.0, 0.0, 0.5));
    }
}
