//! Named node properties that Instance overrides and Component properties can set (Req 43).
//!
//! The same function validates a value (apply it to a scratch node) and applies it, so the
//! editing commands and the resolver cannot disagree about what a property accepts.

use crate::{Fill, FillRule, Node, NodeKind, Rgba, Stroke};
use kurbo::Affine;

/// Properties accepted by [`apply_node_property`].
pub const NODE_PROPERTIES: &[&str] = &["visible", "opacity", "fill_opacity", "text", "fill", "stroke", "transform"];

/// Parse `#rrggbb` or `#rrggbbaa`.
pub fn parse_hex_color(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok().map(|v| f32::from(v) / 255.0);
    let a = if h.len() == 8 { byte(6)? } else { 1.0 };
    Some(Rgba::new(byte(0)?, byte(2)?, byte(4)?, a))
}

/// Format a colour as `#rrggbbaa`.
pub fn format_hex_color(c: Rgba) -> String {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b), q(c.a))
}

fn parse_unit(value: &str) -> Result<f32, String> {
    let v: f32 = value.trim().parse().map_err(|_| format!("`{value}` is not a number"))?;
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        Ok(v)
    } else {
        Err(format!("`{value}` is outside 0..=1"))
    }
}

fn parse_transform(value: &str) -> Result<Affine, String> {
    let nums: Vec<f64> = value.split(',').map(|p| p.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| "transform needs six numbers".to_string())?;
    let coeffs: [f64; 6] = nums.try_into().map_err(|_| "transform needs six numbers".to_string())?;
    if coeffs.iter().all(|c| c.is_finite()) && Affine::new(coeffs).determinant().abs() > 1e-12 {
        Ok(Affine::new(coeffs))
    } else {
        Err("transform is not finite and invertible".into())
    }
}

/// Format a transform for the `transform` property.
pub fn format_transform(t: Affine) -> String {
    t.as_coeffs().iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",")
}

fn set_text(node: &mut Node, value: &str) -> Result<(), String> {
    let Some(t) = node.text.as_mut() else {
        return Err("node has no text".into());
    };
    t.text = value.to_string();
    let len = value.len();
    // Byte ranges of the old string may no longer fit; drop the ones that do not.
    let ok = |s: usize, e: usize| s < e && e <= len && value.is_char_boundary(s) && value.is_char_boundary(e);
    t.runs.retain(|r| ok(r.start, r.end));
    t.para_styles.retain(|r| ok(r.start, r.end));
    t.char_styles.retain(|r| ok(r.start, r.end));
    t.notes.retain(|n| n.anchor <= len && value.is_char_boundary(n.anchor));
    Ok(())
}

fn set_fill(node: &mut Node, c: Rgba) {
    let mut done = false;
    if let NodeKind::VectorPath { fill, .. } = &mut node.kind {
        let rule = fill.map_or(FillRule::NonZero, |f| f.rule);
        *fill = Some(Fill { color: c, rule });
        done = true;
    }
    for f in &mut node.appearance.fills {
        f.color = c;
        done = true;
    }
    if !done {
        node.appearance.fills.push(Fill { color: c, rule: FillRule::NonZero });
    }
}

fn set_stroke(node: &mut Node, c: Rgba) -> Result<(), String> {
    let mut done = false;
    if let NodeKind::VectorPath { stroke, .. } = &mut node.kind {
        *stroke = Some(stroke.map_or_else(|| Stroke::new(c, 1.0), |s| Stroke { color: c, ..s }));
        done = true;
    }
    for s in &mut node.appearance.strokes {
        s.stroke.color = c;
        done = true;
    }
    if done {
        Ok(())
    } else {
        Err("node has no stroke".into())
    }
}

/// Set `property` of `node` from its string form. On `Err` the node is unchanged.
///
/// * `visible`: `true` or `false`.
/// * `opacity`, `fill_opacity`: a number in `0..=1`.
/// * `text`: replaces the string of a text node.
/// * `fill`, `stroke`: `#rrggbb` or `#rrggbbaa`.
/// * `transform`: six comma-separated affine coefficients.
pub fn apply_node_property(node: &mut Node, property: &str, value: &str) -> Result<(), String> {
    match property {
        "visible" => {
            node.visible = match value {
                "true" => true,
                "false" => false,
                _ => return Err(format!("`{value}` is not true or false")),
            };
        }
        "opacity" => node.opacity = parse_unit(value)?,
        "fill_opacity" => node.fill_opacity = parse_unit(value)?,
        "text" => set_text(node, value)?,
        "fill" => set_fill(node, parse_hex_color(value).ok_or_else(|| format!("`{value}` is not a colour"))?),
        "stroke" => set_stroke(node, parse_hex_color(value).ok_or_else(|| format!("`{value}` is not a colour"))?)?,
        "transform" => node.transform = parse_transform(value)?,
        _ => return Err(format!("unknown property `{property}`")),
    }
    Ok(())
}

/// Check that `property` exists and `value` is well formed for it, without a target node. Only
/// the value syntax is checked: whether the target node can take the property is decided when
/// the instance resolves.
pub fn validate_node_property(property: &str, value: &str) -> Result<(), String> {
    let mut probe = Node::new("probe", NodeKind::VectorPath { subpaths: Vec::new(), fill: None, stroke: Some(Stroke::new(Rgba::BLACK, 1.0)) });
    probe.text = Some(crate::TextContent::new("", crate::TextMode::Point));
    apply_node_property(&mut probe, property, value)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_round_trip_and_bad_values_leave_the_node_alone() {
        let c = parse_hex_color("#ff8000").unwrap();
        assert_eq!(format_hex_color(c), "#ff8000ff");
        let mut n = Node::group("g");
        let before = n.clone();
        assert!(apply_node_property(&mut n, "opacity", "2").is_err());
        assert!(apply_node_property(&mut n, "text", "x").is_err());
        assert!(apply_node_property(&mut n, "nope", "x").is_err());
        assert_eq!(n, before);
        apply_node_property(&mut n, "visible", "false").unwrap();
        assert!(!n.visible);
    }
}
