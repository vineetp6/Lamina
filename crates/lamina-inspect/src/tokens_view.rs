//! Tokens view (Req 54.3): where a property is bound to a Token, Inspect shows the Token path
//! instead of the raw value.

use std::collections::BTreeMap;

use lamina_scene::{DocumentModel, Node, NodeId, NodeKind, Rgba, TokenValue};
use lamina_system::bindings::BindingResolver;
use lamina_system::modes::effective_mode;

use crate::geom::{world_rect, Resolved};

/// One token binding of a node.
#[derive(Clone, Debug, PartialEq)]
pub struct TokenRow {
    /// The bound property path, such as `fill` or `text.size`.
    pub property: String,
    pub token_id: u64,
    /// Dotted token path, such as `color.brand.primary`.
    pub token_path: String,
    pub collection: String,
    /// Name of the mode the node resolves the token in.
    pub mode: Option<String>,
    /// The resolved value, formatted for display. `None` when resolution failed.
    pub value: Option<String>,
    pub error: Option<String>,
}

/// A property of a node as Inspect lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyRow {
    pub property: String,
    /// The raw value, formatted for display.
    pub raw: String,
    /// The Token path when the property is bound.
    pub token: Option<String>,
    /// What the panel shows: the Token path when bound, the raw value otherwise.
    pub label: String,
}

/// Number with at most 3 decimals and no trailing zeros.
pub(crate) fn num(v: f64) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque.
pub fn hex(c: Rgba) -> String {
    let q = |v: f32| (if v.is_finite() { v } else { 0.0 }).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8;
    if c.a >= 1.0 {
        format!("#{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b))
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b), q(c.a))
    }
}

/// A token value as short text.
pub fn format_value(v: &TokenValue) -> String {
    use lamina_scene::DimensionUnit;
    match v {
        TokenValue::Color(c) => hex(*c),
        TokenValue::Number(n) | TokenValue::FontWeight(n) => num(*n),
        TokenValue::Text(s) => s.clone(),
        TokenValue::Dimension { value, unit } => format!("{}{}", num(*value), if *unit == DimensionUnit::Px { "px" } else { "rem" }),
        TokenValue::FontFamily(f) => f.join(", "),
        TokenValue::CubicBezier(b) => format!("cubic-bezier({}, {}, {}, {})", num(b[0]), num(b[1]), num(b[2]), num(b[3])),
        TokenValue::Duration(ms) => format!("{}ms", num(*ms)),
        TokenValue::Alias(_) | TokenValue::AliasPath(_) => "alias".into(),
        TokenValue::Typography(_) => "typography".into(),
        TokenValue::Shadow(_) => "shadow".into(),
        TokenValue::Border(_) => "border".into(),
        TokenValue::Gradient(_) => "gradient".into(),
        TokenValue::StrokeStyle(_) => "stroke style".into(),
        TokenValue::Transition(_) => "transition".into(),
    }
}

fn token_info(model: &DocumentModel, id: lamina_scene::TokenId) -> Option<(&lamina_scene::TokenCollection, &lamina_scene::Token)> {
    model.token_collections.iter().find_map(|c| c.tokens.iter().find(|t| t.id == id).map(|t| (c, t)))
}

/// Token path of every bound property of a node, with the resolved value.
pub fn token_rows(model: &DocumentModel, id: NodeId) -> Vec<TokenRow> {
    let Some(node) = model.graph.get(id) else { return Vec::new() };
    let mut resolver = BindingResolver::new();
    let (values, errors) = resolver.resolve_node(model, node);
    let values: BTreeMap<String, String> = values.into_iter().map(|(p, v)| (p, format_value(&v))).collect();
    node.bindings
        .iter()
        .map(|b| {
            let info = token_info(model, b.token);
            let mode = info.and_then(|(c, _)| {
                let m = effective_mode(model, id, c.id)?;
                c.modes.iter().find(|(mid, _)| *mid == m).map(|(_, name)| name.clone())
            });
            let error = errors.iter().find(|e| e.path == b.property || info.is_some_and(|(_, t)| e.path == t.name));
            TokenRow {
                property: b.property.clone(),
                token_id: b.token.0,
                token_path: info.map_or_else(|| format!("(missing token {})", b.token.0), |(_, t)| t.name.clone()),
                collection: info.map_or_else(String::new, |(c, _)| c.name.clone()),
                mode,
                value: values.get(&b.property).cloned(),
                error: error.map(ToString::to_string),
            }
        })
        .collect()
}

fn weight_of(style: &lamina_scene::TextStyle) -> f64 {
    style.axes.iter().find(|a| a.tag == "wght").map_or(400.0, |a| f64::from(a.value))
}

/// Raw values of the properties Inspect lists, read from the resolved node.
fn raw_properties(resolved: &Resolved, node: &Node) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let g = &resolved.graph;
    let rect = world_rect(g, node.id);
    match &node.kind {
        NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => {
            out.push(("width".into(), format!("{}px", num(size.width))));
            out.push(("height".into(), format!("{}px", num(size.height))));
        }
        _ => {
            if let Some(r) = rect {
                out.push(("width".into(), format!("{}px", num(r.width()))));
                out.push(("height".into(), format!("{}px", num(r.height()))));
            }
        }
    }
    out.push(("opacity".into(), num(f64::from(node.opacity))));
    if let NodeKind::VectorPath { fill, stroke, .. } = &node.kind {
        if let Some(f) = fill {
            out.push(("fill".into(), hex(f.color)));
        }
        if let Some(s) = stroke {
            out.push(("stroke".into(), hex(s.color)));
            out.push(("stroke.width".into(), format!("{}px", num(s.width))));
        }
    }
    for (i, f) in node.appearance.fills.iter().enumerate() {
        out.push((format!("fills.{i}"), hex(f.color)));
    }
    for (i, s) in node.appearance.strokes.iter().enumerate() {
        out.push((format!("strokes.{i}"), hex(s.stroke.color)));
        out.push((format!("strokes.{i}.width"), format!("{}px", num(s.stroke.width))));
    }
    if let Some(t) = &node.text {
        out.push(("text.family".into(), t.base.family.clone()));
        out.push(("text.size".into(), format!("{}px", num(t.base.size))));
        out.push(("text.weight".into(), num(weight_of(&t.base))));
        out.push(("text.tracking".into(), format!("{}em", num(t.base.tracking / 1000.0))));
        out.push(("text.color".into(), hex(t.base.fill)));
    }
    out
}

/// Listed properties of a node. A bound property shows its Token path as the label.
pub fn property_rows(model: &DocumentModel, resolved: &Resolved, id: NodeId) -> Vec<PropertyRow> {
    let Some(node) = resolved.graph.get(id) else { return Vec::new() };
    let tokens = token_rows(model, id);
    let token_of = |p: &str| tokens.iter().find(|t| t.property == p).map(|t| t.token_path.clone());
    let mut rows: Vec<PropertyRow> = raw_properties(resolved, node)
        .into_iter()
        .filter(|(p, raw)| token_of(p).is_some() || !(p == "opacity" && raw == "1"))
        .map(|(property, raw)| {
            let token = token_of(&property);
            PropertyRow { label: token.clone().unwrap_or_else(|| raw.clone()), property, raw, token }
        })
        .collect();
    // Bindings of properties that are not listed above (for example the `text` composite).
    for t in &tokens {
        if !rows.iter().any(|r| r.property == t.property) {
            let raw = t.value.clone().unwrap_or_default();
            rows.push(PropertyRow { property: t.property.clone(), raw, token: Some(t.token_path.clone()), label: t.token_path.clone() });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::resolve;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{Fill, FillRule, ModeId, Token, TokenBinding, TokenId};

    fn model_with_bound_fill() -> (DocumentModel, NodeId) {
        let mut m = DocumentModel::new();
        let col = m.add_token_collection("Brand");
        let mode = ModeId(m.alloc_entity_id());
        let tid = TokenId(m.alloc_entity_id());
        let c = m.token_collections.iter_mut().find(|c| c.id == col).unwrap();
        c.modes.push((mode, "Light".into()));
        c.tokens.push(Token::new(tid, "color.brand.primary", vec![(mode, TokenValue::Color(Rgba::new(1.0, 0.0, 0.0, 1.0)))]));
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, lamina_scene::Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let mut path = lamina_scene::Node::vector_path("Dot", vec![]);
        if let NodeKind::VectorPath { fill, .. } = &mut path.kind {
            *fill = Some(Fill { color: Rgba::BLACK, rule: FillRule::NonZero });
        }
        path.bindings.push(TokenBinding { property: "fill".into(), token: tid });
        let id = m.graph.insert(ab, 0, path).unwrap();
        (m, id)
    }

    #[test]
    fn bound_property_shows_the_token_path_and_resolved_value() {
        let (m, id) = model_with_bound_fill();
        let rows = token_rows(&m, id);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].token_path, "color.brand.primary");
        assert_eq!(rows[0].mode.as_deref(), Some("Light"));
        assert_eq!(rows[0].value.as_deref(), Some("#ff0000"));
        let props = property_rows(&m, &resolve(&m), id);
        let fill = props.iter().find(|p| p.property == "fill").unwrap();
        assert_eq!(fill.label, "color.brand.primary");
        assert_eq!(fill.raw, "#ff0000");
    }
}
