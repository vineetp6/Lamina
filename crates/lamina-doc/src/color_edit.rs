//! Colour edits that touch the scene graph: linked Swatches (Req 21.1) and Recolor (Req 22.2,
//! 22.3, 22.4). The colour maths lives in `lamina-color`.

use lamina_color::{recolor_palette, unique_colors, ContrastPair, HarmonyMove, Rgb};
use lamina_scene::{DocumentModel, Node, NodeId, NodeKind, Rgba, SceneGraph, SwatchBinding, SwatchId};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::model_edit::ModelCommand;
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_RECOLOR: u16 = 60;

fn to_rgb(c: Rgba) -> Rgb {
    Rgb::new(f64::from(c.r), f64::from(c.g), f64::from(c.b))
}

fn with_rgb(old: Rgba, c: Rgb) -> Rgba {
    Rgba::new(c.r as f32, c.g as f32, c.b as f32, old.a)
}

/// Every paint colour of a node in a fixed order: own fill, own stroke, appearance fills,
/// appearance strokes.
fn paints_mut(n: &mut Node) -> Vec<&mut Rgba> {
    let mut out = Vec::new();
    if let NodeKind::VectorPath { fill, stroke, .. } = &mut n.kind {
        out.extend(fill.as_mut().map(|f| &mut f.color));
        out.extend(stroke.as_mut().map(|s| &mut s.color));
    }
    out.extend(n.appearance.fills.iter_mut().map(|f| &mut f.color));
    out.extend(n.appearance.strokes.iter_mut().map(|s| &mut s.color));
    out
}

/// The colour a binding property path (`fill`, `stroke`, `fills.N`, `strokes.N`) refers to.
fn property_mut<'a>(n: &'a mut Node, property: &str) -> Option<&'a mut Rgba> {
    let indexed = |p: &str, prefix: &str| p.strip_prefix(prefix)?.parse::<usize>().ok();
    if let Some(i) = indexed(property, "fills.") {
        return n.appearance.fills.get_mut(i).map(|f| &mut f.color);
    }
    if let Some(i) = indexed(property, "strokes.") {
        return n.appearance.strokes.get_mut(i).map(|s| &mut s.color);
    }
    match (&mut n.kind, property) {
        (NodeKind::VectorPath { fill, .. }, "fill") => fill.as_mut().map(|f| &mut f.color),
        (NodeKind::VectorPath { stroke, .. }, "stroke") => stroke.as_mut().map(|s| &mut s.color),
        _ => None,
    }
}

/// Previous swatch colour and the previous colour of each updated bound property.
pub type SwatchUndo = (Rgba, Vec<(NodeId, String, Rgba)>);

/// Sets the swatch colour and pushes it to every node bound to it. Returns the previous swatch
/// colour and the previous colour of each updated property, for undo.
pub fn apply_swatch_edit(m: &mut DocumentModel, swatch: SwatchId, color: Rgba) -> Result<SwatchUndo> {
    let sw = m
        .swatches
        .iter_mut()
        .find(|s| s.id == swatch)
        .ok_or_else(|| CommandError::Invalid(format!("swatch {} does not exist", swatch.0)))?;
    let old_swatch = std::mem::replace(&mut sw.color, color);
    let old = push_swatch_color(&mut m.graph, swatch, color);
    Ok((old_swatch, old))
}

pub const KIND_BIND_SWATCH: u16 = 61;
pub const KIND_SET_SWATCH_COLOR: u16 = 62;

/// Pushes `color` into every property bound to `swatch`. Returns the previous colours.
fn push_swatch_color(g: &mut SceneGraph, swatch: SwatchId, color: Rgba) -> Vec<(NodeId, String, Rgba)> {
    let bound: Vec<NodeId> =
        g.iter().filter(|n| n.swatch_bindings.iter().any(|b| b.swatch == swatch)).map(|n| n.id).collect();
    let mut old = Vec::new();
    for id in bound {
        let Some(node) = g.get_mut(id) else { continue };
        let props: Vec<String> =
            node.swatch_bindings.iter().filter(|b| b.swatch == swatch).map(|b| b.property.clone()).collect();
        for p in props {
            if let Some(slot) = property_mut(node, &p) {
                old.push((id, p, std::mem::replace(slot, color)));
            }
        }
    }
    old
}

/// Number of nodes whose properties are bound to `swatch`.
pub fn bound_node_count(g: &SceneGraph, swatch: SwatchId) -> usize {
    g.iter().filter(|n| n.swatch_bindings.iter().any(|b| b.swatch == swatch)).count()
}

/// The colour of the first property bound to `swatch`, if any node is bound.
pub fn bound_color(g: &SceneGraph, swatch: SwatchId) -> Option<Rgba> {
    g.iter().find_map(|n| {
        let b = n.swatch_bindings.iter().find(|b| b.swatch == swatch)?;
        let mut node = n.clone();
        property_mut(&mut node, &b.property).map(|c| *c)
    })
}

/// Changes the colour of every property bound to a swatch whose table lives outside the graph
/// (the app keeps the swatch list). One undoable step; undo restores the previous colours.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetSwatchColor {
    pub swatch: SwatchId,
    pub color: Rgba,
    #[serde(skip)]
    old: Vec<(NodeId, String, Rgba)>,
}

impl SetSwatchColor {
    pub fn new(swatch: SwatchId, color: Rgba) -> Self {
        Self { swatch, color, old: Vec::new() }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetSwatchColor {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        self.old = push_swatch_color(g, self.swatch, self.color);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        for (id, p, c) in std::mem::take(&mut self.old) {
            if let Some(slot) = g.get_mut(id).and_then(|n| property_mut(n, &p)) {
                *slot = c;
            }
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_SWATCH_COLOR, self)
    }
}

type BindUndo = (Option<lamina_scene::Fill>, Option<lamina_scene::Stroke>, Vec<SwatchBinding>);

/// Applies a swatch to the `fill` or `stroke` of a vector path: sets the colour and records the
/// binding, so later swatch edits follow (Req 21.1). One undoable step.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BindSwatch {
    pub node: NodeId,
    pub property: String,
    pub swatch: SwatchId,
    pub color: Rgba,
    #[serde(skip)]
    old: Option<BindUndo>,
}

impl BindSwatch {
    pub fn new(node: NodeId, property: impl Into<String>, swatch: SwatchId, color: Rgba) -> Self {
        Self { node, property: property.into(), swatch, color, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for BindSwatch {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if self.property != "fill" && self.property != "stroke" {
            return Err(CommandError::Invalid("a swatch can be applied to `fill` or `stroke`".into()));
        }
        let node = g.get_mut(self.node).ok_or(CommandError::MissingNode(self.node))?;
        let NodeKind::VectorPath { fill, stroke, .. } = &mut node.kind else {
            return Err(CommandError::Invalid("only vector paths take a swatch".into()));
        };
        let saved = (*fill, *stroke, node.swatch_bindings.clone());
        let color = self.color;
        if self.property == "fill" {
            match fill {
                Some(f) => f.color = color,
                None => *fill = Some(lamina_scene::Fill { color, rule: lamina_scene::FillRule::NonZero }),
            }
        } else {
            match stroke {
                Some(s) => s.color = color,
                None => *stroke = Some(lamina_scene::Stroke::new(color, 1.0)),
            }
        }
        node.swatch_bindings.retain(|b| b.property != self.property);
        node.swatch_bindings.push(SwatchBinding { property: self.property.clone(), swatch: self.swatch });
        self.old = Some(saved);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (f, s, b) = self.old.take().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        let Some(node) = g.get_mut(self.node) else {
            self.old = Some((f, s, b));
            return Err(CommandError::MissingNode(self.node));
        };
        if let NodeKind::VectorPath { fill, stroke, .. } = &mut node.kind {
            *fill = f;
            *stroke = s;
        }
        node.swatch_bindings = b;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_BIND_SWATCH, self)
    }
}

/// Editing a global swatch updates every bound node in one undoable step.
pub struct EditSwatch {
    pub swatch: SwatchId,
    pub color: Rgba,
    saved: Option<SwatchUndo>,
}

impl EditSwatch {
    pub fn new(swatch: SwatchId, color: Rgba) -> Self {
        Self { swatch, color, saved: None }
    }
}

impl ModelCommand for EditSwatch {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        self.saved = Some(apply_swatch_edit(m, self.swatch, self.color)?);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (old_swatch, old) =
            self.saved.take().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        if let Some(sw) = m.swatches.iter_mut().find(|s| s.id == self.swatch) {
            sw.color = old_swatch;
        }
        for (id, p, c) in old {
            if let Some(slot) = m.graph.get_mut(id).and_then(|n| property_mut(n, &p)) {
                *slot = c;
            }
        }
        Ok(())
    }
}

/// `roots` and all their descendants, in pre-order, without duplicates.
fn expand(g: &SceneGraph, roots: &[NodeId]) -> Result<Vec<NodeId>> {
    let mut out: Vec<NodeId> = Vec::new();
    let mut stack: Vec<NodeId> = roots.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        let n = g.get(id).ok_or(CommandError::MissingNode(id))?;
        if out.contains(&id) {
            continue;
        }
        out.push(id);
        stack.extend(n.children.iter().rev().copied());
    }
    Ok(out)
}

/// The distinct colours used by `roots` and their descendants, in first-seen order (the list the
/// Recolor tool shows). Alpha is ignored. `ContrastPair` indices refer to this list.
pub fn collect_palette(g: &SceneGraph, roots: &[NodeId]) -> Result<Vec<Rgb>> {
    let mut all = Vec::new();
    for id in expand(g, roots)? {
        let mut n = g.get(id).ok_or(CommandError::MissingNode(id))?.clone();
        all.extend(paints_mut(&mut n).into_iter().map(|c| to_rgb(*c)));
    }
    Ok(unique_colors(&all))
}

/// Remaps the colours of a selection on the harmony wheel as one [`Command`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recolor {
    pub roots: Vec<NodeId>,
    pub mv: HarmonyMove,
    /// Pairs, by index into [`collect_palette`], whose contrast must not fall (contrast lock).
    pub lock: Vec<ContrastPair>,
    old: Option<Vec<(NodeId, Vec<Rgba>)>>,
}

impl Recolor {
    pub fn new(roots: Vec<NodeId>, mv: HarmonyMove, lock: Vec<ContrastPair>) -> Self {
        Self { roots, mv, lock, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for Recolor {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let ids = expand(g, &self.roots)?;
        let palette = collect_palette(g, &self.roots)?;
        if let Some(p) = self.lock.iter().find(|p| p.fg >= palette.len() || p.bg >= palette.len()) {
            return Err(CommandError::Invalid(format!("contrast pair ({}, {}) is outside the palette", p.fg, p.bg)));
        }
        let mapped = recolor_palette(&palette, self.mv, &self.lock);
        let mut old = Vec::new();
        for id in ids {
            let node = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
            let slots = paints_mut(node);
            if slots.is_empty() {
                continue;
            }
            old.push((id, slots.iter().map(|c| **c).collect::<Vec<_>>()));
            for slot in slots {
                if let Some(i) = palette.iter().position(|p| *p == to_rgb(*slot)) {
                    *slot = with_rgb(*slot, mapped[i]);
                }
            }
        }
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.take().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        if let Some(missing) = old.iter().map(|(id, _)| *id).find(|id| !g.contains(*id)) {
            self.old = Some(old);
            return Err(CommandError::MissingNode(missing));
        }
        for (id, colors) in old {
            if let Some(node) = g.get_mut(id) {
                for (slot, c) in paints_mut(node).into_iter().zip(colors) {
                    *slot = c;
                }
            }
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_RECOLOR, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_color::contrast_ratio;
    use lamina_scene::{Fill, FillRule, Stroke};

    fn path(fill: Option<Rgba>, stroke: Option<Rgba>) -> Node {
        let mut n = Node::vector_path("p", vec![]);
        if let NodeKind::VectorPath { fill: f, stroke: s, .. } = &mut n.kind {
            *f = fill.map(|color| Fill { color, rule: FillRule::NonZero });
            *s = stroke.map(|c| Stroke::new(c, 1.0));
        }
        n
    }

    fn doc_with(nodes: Vec<Node>) -> (Document, Vec<NodeId>) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("a", lamina_scene::kurbo::Size::new(100.0, 100.0))).unwrap();
        let ids = nodes.into_iter().enumerate().map(|(i, n)| d.graph.insert(ab, i, n).unwrap()).collect();
        (d, ids)
    }

    fn fill_of(g: &SceneGraph, id: NodeId) -> Rgba {
        match &g.get(id).unwrap().kind {
            NodeKind::VectorPath { fill, .. } => fill.unwrap().color,
            _ => unreachable!(),
        }
    }

    #[test]
    fn swatch_edit_updates_bound_nodes_and_undoes() {
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        let (d, ids) = doc_with(vec![path(Some(red), None), path(Some(red), Some(red)), path(Some(red), None)]);
        let mut m = DocumentModel::new();
        m.graph = d.graph;
        let sw = m.add_swatch("brand", red);
        for id in &ids[..2] {
            m.graph.get_mut(*id).unwrap().swatch_bindings.push(SwatchBinding { property: "fill".into(), swatch: sw });
        }
        let blue = Rgba::new(0.0, 0.0, 1.0, 1.0);
        let mut cmd = EditSwatch::new(sw, blue);
        cmd.apply(&mut m).unwrap();
        assert_eq!((fill_of(&m.graph, ids[0]), fill_of(&m.graph, ids[1])), (blue, blue));
        assert_eq!(fill_of(&m.graph, ids[2]), red, "unbound node is untouched");
        cmd.revert(&mut m).unwrap();
        assert_eq!(fill_of(&m.graph, ids[0]), red);
        assert_eq!(m.swatches[0].color, red);
    }

    #[test]
    fn bind_swatch_then_set_color_follows_and_undoes() {
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        let blue = Rgba::new(0.0, 0.0, 1.0, 1.0);
        let (mut d, ids) = doc_with(vec![path(None, None)]);
        let before = d.graph.clone();
        let sw = SwatchId(7);
        d.history.execute(&mut d.graph, Box::new(BindSwatch::new(ids[0], "fill", sw, red))).unwrap();
        assert_eq!(fill_of(&d.graph, ids[0]), red);
        assert_eq!((bound_node_count(&d.graph, sw), bound_color(&d.graph, sw)), (1, Some(red)));
        let cmd = SetSwatchColor::new(sw, blue);
        let mut restored = crate::deserialize_command(&Command::serialize(&cmd)).unwrap();
        restored.apply(&mut d.graph).unwrap();
        assert_eq!(fill_of(&d.graph, ids[0]), blue);
        restored.revert(&mut d.graph).unwrap();
        assert_eq!(fill_of(&d.graph, ids[0]), red);
        assert!(d.history.undo(&mut d.graph).unwrap());
        assert_eq!(d.graph, before);
        let mut bad = BindSwatch::new(ids[0], "opacity", sw, red);
        assert!(bad.apply(&mut d.graph).is_err());
    }

    #[test]
    fn recolor_is_one_command_keeps_equal_colours_equal_and_undoes() {
        let a = Rgba::new(0.8, 0.2, 0.2, 0.5);
        let b = Rgba::new(0.2, 0.3, 0.8, 1.0);
        let (mut d, ids) = doc_with(vec![path(Some(a), Some(b)), path(Some(a), None)]);
        let before = d.graph.clone();
        let cmd = Recolor::new(vec![d.graph.root()], HarmonyMove::rotate(90.0), vec![]);
        d.history.execute(&mut d.graph, Box::new(cmd)).unwrap();
        let (f0, f1) = (fill_of(&d.graph, ids[0]), fill_of(&d.graph, ids[1]));
        assert_eq!(f0, f1);
        assert_eq!(f0.a, 0.5, "alpha is preserved");
        assert_ne!(f0, a);
        assert!(d.history.undo(&mut d.graph).unwrap());
        assert_eq!(d.graph, before);
        assert!(d.history.redo(&mut d.graph).unwrap());
        assert_eq!(fill_of(&d.graph, ids[0]), f0);
    }

    #[test]
    fn recolor_with_contrast_lock_and_record_round_trip() {
        let fg = Rgba::new(0.1, 0.1, 0.5, 1.0);
        let bg = Rgba::new(0.95, 0.95, 0.85, 1.0);
        let (mut d, ids) = doc_with(vec![path(Some(fg), Some(bg))]);
        let pal = collect_palette(&d.graph, &[d.graph.root()]).unwrap();
        assert_eq!(pal.len(), 2);
        let orig = contrast_ratio(pal[0], pal[1]);
        let mv = HarmonyMove { hue_delta: 90.0, chroma_scale: 1.0, lightness_delta: 0.6 };
        let cmd = Recolor::new(vec![d.graph.root()], mv, vec![ContrastPair { fg: 0, bg: 1 }]);
        let rec = Command::serialize(&cmd);
        let mut restored = crate::deserialize_command(&rec).unwrap();
        restored.apply(&mut d.graph).unwrap();
        let after = collect_palette(&d.graph, &[ids[0]]).unwrap();
        assert!(contrast_ratio(after[0], after[1]) >= orig);
    }

    #[test]
    fn invalid_pair_is_rejected_without_change() {
        let (mut d, _) = doc_with(vec![path(Some(Rgba::BLACK), None)]);
        let before = d.graph.clone();
        let mut cmd = Recolor::new(vec![d.graph.root()], HarmonyMove::IDENTITY, vec![ContrastPair { fg: 0, bg: 5 }]);
        assert!(cmd.apply(&mut d.graph).is_err());
        assert_eq!(d.graph, before);
    }
}
