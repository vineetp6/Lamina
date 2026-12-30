//! Token bindings (Req 44.5). A binding maps a node property path to a token. The resolved
//! value is derived data: it is applied to a copy of the node, so the binding stays when the
//! token value changes and the stored node is never rewritten.
//!
//! Property paths: `fill`, `stroke`, `stroke.width`, `fills.N`, `strokes.N`,
//! `strokes.N.width`, `opacity`, `fill_opacity`, `width`, `height`, `text.color`,
//! `text.size`, `text.family`, `text.weight`, `text.tracking` and `text` (a typography
//! composite that sets family, size, weight and tracking).

use std::collections::BTreeMap;

use lamina_scene::{
    AxisSetting, DocumentModel, Fill, FillRule, Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke, TokenValue,
};

use crate::modes::effective_mode;
use crate::resolve::{resolve_in, TokenError, TokenErrorKind};

/// Pixels per `rem` for dimension tokens.
pub const REM_PX: f64 = 16.0;

fn number_of(v: &TokenValue) -> Option<f64> {
    match v {
        TokenValue::Number(n) | TokenValue::FontWeight(n) => Some(*n),
        TokenValue::Dimension { value, unit } => Some(match unit {
            lamina_scene::DimensionUnit::Px => *value,
            lamina_scene::DimensionUnit::Rem => value * REM_PX,
        }),
        _ => None,
    }
}

fn color_of(v: &TokenValue) -> Option<Rgba> {
    match v {
        TokenValue::Color(c) => Some(*c),
        _ => None,
    }
}

fn family_of(v: &TokenValue) -> Option<String> {
    match v {
        TokenValue::FontFamily(f) => f.first().cloned(),
        TokenValue::Text(s) => Some(s.clone()),
        _ => None,
    }
}

fn mismatch(property: &str, expected: &'static str) -> TokenError {
    TokenError { path: property.to_string(), kind: TokenErrorKind::TypeMismatch { expected } }
}

fn set_weight(style: &mut lamina_scene::TextStyle, w: f64) {
    match style.axes.iter_mut().find(|a| a.tag == "wght") {
        Some(a) => a.value = w as f32,
        None => style.axes.push(AxisSetting { tag: "wght".into(), value: w as f32 }),
    }
}

fn set_tracking(style: &mut lamina_scene::TextStyle, spacing_px: f64) {
    if style.size > 0.0 {
        style.tracking = spacing_px / style.size * 1000.0;
    }
}

/// Applies one resolved token value to `property` of `node`.
pub fn apply_value(node: &mut Node, property: &str, v: &TokenValue) -> Result<(), TokenError> {
    let num = |expected| number_of(v).ok_or_else(|| mismatch(property, expected));
    let col = || color_of(v).ok_or_else(|| mismatch(property, "color"));
    let seg: Vec<&str> = property.split('.').collect();
    match seg.as_slice() {
        ["opacity"] => node.opacity = num("number")?.clamp(0.0, 1.0) as f32,
        ["fill_opacity"] => node.fill_opacity = num("number")?.clamp(0.0, 1.0) as f32,
        ["width"] | ["height"] => {
            let n = num("dimension")?;
            match &mut node.kind {
                NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => {
                    if seg[0] == "width" {
                        size.width = n;
                    } else {
                        size.height = n;
                    }
                }
                _ => return Err(mismatch(property, "artboard or frame")),
            }
        }
        ["fill"] => {
            let c = col()?;
            match &mut node.kind {
                NodeKind::VectorPath { fill, .. } => match fill {
                    Some(f) => f.color = c,
                    None => *fill = Some(Fill { color: c, rule: FillRule::NonZero }),
                },
                _ => return Err(mismatch(property, "vector path")),
            }
        }
        ["stroke"] | ["stroke", "width"] => {
            let width = seg.len() == 2;
            let (c, w) = if width { (None, Some(num("dimension")?)) } else { (Some(col()?), None) };
            match &mut node.kind {
                NodeKind::VectorPath { stroke, .. } => {
                    let s = stroke.get_or_insert_with(|| Stroke::new(Rgba::BLACK, 1.0));
                    if let Some(c) = c {
                        s.color = c;
                    }
                    if let Some(w) = w {
                        s.width = w.max(0.0);
                    }
                }
                _ => return Err(mismatch(property, "vector path")),
            }
        }
        ["fills", n] => {
            let c = col()?;
            let f = n.parse::<usize>().ok().and_then(|i| node.appearance.fills.get_mut(i));
            f.ok_or_else(|| mismatch(property, "existing fill index"))?.color = c;
        }
        ["strokes", n] | ["strokes", n, "width"] => {
            let width = seg.len() == 3;
            let (c, w) = if width { (None, Some(num("dimension")?)) } else { (Some(col()?), None) };
            let s = n.parse::<usize>().ok().and_then(|i| node.appearance.strokes.get_mut(i));
            let s = &mut s.ok_or_else(|| mismatch(property, "existing stroke index"))?.stroke;
            if let Some(c) = c {
                s.color = c;
            }
            if let Some(w) = w {
                s.width = w.max(0.0);
            }
        }
        ["text", rest @ ..] => {
            let t = node.text.as_mut().ok_or_else(|| mismatch(property, "text frame"))?;
            match rest {
                [] => {
                    let TokenValue::Typography(ty) = v else { return Err(mismatch(property, "typography")) };
                    if let Some(f) = family_of(&ty.font_family) {
                        t.base.family = f;
                    }
                    if let Some(s) = number_of(&ty.font_size) {
                        t.base.size = s;
                    }
                    if let Some(w) = number_of(&ty.font_weight) {
                        set_weight(&mut t.base, w);
                    }
                    if let Some(l) = number_of(&ty.letter_spacing) {
                        set_tracking(&mut t.base, l);
                    }
                }
                ["color"] => t.base.fill = col()?,
                ["size"] => t.base.size = num("dimension")?,
                ["family"] => t.base.family = family_of(v).ok_or_else(|| mismatch(property, "fontFamily"))?,
                ["weight"] => set_weight(&mut t.base, num("fontWeight")?),
                ["tracking"] => set_tracking(&mut t.base, num("dimension")?),
                _ => return Err(mismatch(property, "supported property")),
            }
        }
        _ => return Err(mismatch(property, "supported property")),
    }
    Ok(())
}

/// Applies resolved values to a node and returns the properties that could not be applied.
pub fn apply_values(node: &mut Node, values: &[(String, TokenValue)]) -> Vec<TokenError> {
    values.iter().filter_map(|(p, v)| apply_value(node, p, v).err()).collect()
}

/// Resolves the bindings of nodes and remembers the last good value of each bound property,
/// so a missing alias or a cycle leaves the previous value in place (Req 44.6).
#[derive(Debug, Default)]
pub struct BindingResolver {
    last: BTreeMap<(NodeId, String), TokenValue>,
}

impl BindingResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// The last good value of a bound property.
    pub fn last_value(&self, node: NodeId, property: &str) -> Option<&TokenValue> {
        self.last.get(&(node, property.to_string()))
    }

    /// Resolves every binding of `node` in the mode the node inherits. A failing binding yields
    /// an error and falls back to its previous value, if there is one.
    pub fn resolve_node(&mut self, model: &DocumentModel, node: &Node) -> (Vec<(String, TokenValue)>, Vec<TokenError>) {
        let mut values = Vec::new();
        let mut errors = Vec::new();
        for b in &node.bindings {
            let key = (node.id, b.property.clone());
            let result = model
                .token_collections
                .iter()
                .find(|c| c.tokens.iter().any(|t| t.id == b.token))
                .and_then(|c| effective_mode(model, node.id, c.id))
                .ok_or(TokenError { path: b.property.clone(), kind: TokenErrorKind::UnknownToken(b.token) })
                .and_then(|mode| resolve_in(&model.token_collections, b.token, mode));
            match result {
                Ok(v) => {
                    self.last.insert(key, v.clone());
                    values.push((b.property.clone(), v));
                }
                Err(e) => {
                    errors.push(e);
                    if let Some(prev) = self.last.get(&key) {
                        values.push((b.property.clone(), prev.clone()));
                    }
                }
            }
        }
        self.last.retain(|(id, p), _| *id != node.id || node.bindings.iter().any(|b| &b.property == p));
        (values, errors)
    }

    /// Returns a copy of the graph with every binding applied, or `None` when no node has a
    /// binding. Errors carry the node they belong to.
    pub fn bound_graph(&mut self, model: &DocumentModel) -> (Option<SceneGraph>, Vec<(NodeId, TokenError)>) {
        let bound: Vec<NodeId> = model.graph.iter().filter(|n| !n.bindings.is_empty()).map(|n| n.id).collect();
        self.last.retain(|(id, _), _| bound.contains(id));
        if bound.is_empty() {
            return (None, Vec::new());
        }
        let mut graph = model.graph.clone();
        let mut errors = Vec::new();
        for id in bound {
            let Some(src) = model.graph.get(id) else { continue };
            let (values, errs) = self.resolve_node(model, src);
            errors.extend(errs.into_iter().map(|e| (id, e)));
            if let Some(dst) = graph.get_mut(id) {
                errors.extend(apply_values(dst, &values).into_iter().map(|e| (id, e)));
            }
        }
        (Some(graph), errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{DimensionUnit, ModeId, ModeRef, Token, TokenBinding, TokenId};

    struct Fx {
        m: DocumentModel,
        shape: NodeId,
        frame: NodeId,
        light: ModeId,
        dark: ModeId,
    }

    fn fx() -> Fx {
        let mut m = DocumentModel::new();
        let col = m.add_token_collection("Theme");
        let (light, dark) = (ModeId(700), ModeId(701));
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        let blue = Rgba::new(0.0, 0.0, 1.0, 1.0);
        let c = &mut m.token_collections[0];
        c.modes = vec![(light, "Light".into()), (dark, "Dark".into())];
        c.tokens.push(Token::new(TokenId(801), "color.bg", vec![(light, TokenValue::Color(red)), (dark, TokenValue::Color(blue))]));
        c.tokens.push(Token::new(
            TokenId(802),
            "size.w",
            vec![(light, TokenValue::Dimension { value: 2.0, unit: DimensionUnit::Rem }), (dark, TokenValue::Number(10.0))],
        ));
        let root = m.graph.root();
        let frame = m.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let mut shape = Node::vector_path("s", vec![]);
        shape.bindings.push(TokenBinding { property: "fill".into(), token: TokenId(801) });
        let shape = m.graph.insert(frame, 0, shape).unwrap();
        m.graph.get_mut(frame).unwrap().bindings.push(TokenBinding { property: "width".into(), token: TokenId(802) });
        let _ = col;
        Fx { m, shape, frame, light, dark }
    }

    fn fill_of(g: &SceneGraph, id: NodeId) -> Rgba {
        match &g.get(id).unwrap().kind {
            NodeKind::VectorPath { fill, .. } => fill.unwrap().color,
            _ => panic!(),
        }
    }

    #[test]
    fn applies_active_mode_and_keeps_binding_when_value_changes() {
        let mut f = fx();
        let mut r = BindingResolver::new();
        let (g, errs) = r.bound_graph(&f.m);
        assert!(errs.is_empty());
        let g = g.unwrap();
        assert_eq!(fill_of(&g, f.shape), Rgba::new(1.0, 0.0, 0.0, 1.0));
        assert!(matches!(&g.get(f.frame).unwrap().kind, NodeKind::Artboard { size } if size.width == 32.0));

        let col = f.m.token_collections[0].id;
        f.m.graph.get_mut(f.frame).unwrap().mode_override = Some(ModeRef { collection: col, mode: f.dark });
        let (g, _) = r.bound_graph(&f.m);
        assert_eq!(fill_of(&g.unwrap(), f.shape), Rgba::new(0.0, 0.0, 1.0, 1.0));

        f.m.token_collections[0].tokens[0].values[1].1 = TokenValue::Color(Rgba::new(0.0, 1.0, 0.0, 1.0));
        let (g, _) = r.bound_graph(&f.m);
        assert_eq!(fill_of(&g.unwrap(), f.shape), Rgba::new(0.0, 1.0, 0.0, 1.0));
        assert_eq!(f.m.graph.get(f.shape).unwrap().bindings.len(), 1);
        let _ = f.light;
    }

    #[test]
    fn broken_alias_keeps_previous_value() {
        let mut f = fx();
        let mut r = BindingResolver::new();
        r.bound_graph(&f.m);
        f.m.token_collections[0].tokens[0].values[0].1 = TokenValue::AliasPath("nope.nothing".into());
        let (g, errs) = r.bound_graph(&f.m);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].1.path, "color.bg");
        assert_eq!(fill_of(&g.unwrap(), f.shape), Rgba::new(1.0, 0.0, 0.0, 1.0));
    }

    #[test]
    fn type_mismatch_is_reported() {
        let mut n = Node::vector_path("s", vec![]);
        let e = apply_value(&mut n, "opacity", &TokenValue::Color(Rgba::BLACK)).unwrap_err();
        assert!(matches!(e.kind, TokenErrorKind::TypeMismatch { .. }));
    }
}
