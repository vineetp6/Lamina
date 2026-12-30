//! CSS for one node (Req 54.4): position and size, background, border, border-radius,
//! box-shadow, opacity, mix-blend-mode and typography.
//!
//! The node is first turned into a list of [`Decl`]s. [`render_css`] prints them, and the
//! Tailwind generator reads the same list, so both outputs always agree. Values come from the
//! resolved scene, so a token-bound property carries the current mode's value, and the token
//! path is kept on the declaration.

use std::collections::BTreeMap;

use lamina_raster::spec::styles_css;
use lamina_scene::kurbo::Rect;
use lamina_scene::lamina_geom::primitives::{ellipse, rounded_rectangle};
use lamina_scene::lamina_geom::stroke::StrokeAlign;
use lamina_scene::lamina_geom::SubPath;
use lamina_scene::{BlendMode, DocumentModel, Effect, Node, NodeId, NodeKind, Rgba, TextAlign, TextDirection};
use lamina_text::styles::resolve_content;

use crate::geom::{world_rect, Resolved};
use crate::layout_css::{absolute_decls, child_decls, container_decls};
use crate::tokens_view::{num, token_rows};
use crate::{InspectError, Result};

/// One CSS declaration. `token` is the path of the Token the value comes from, if any.
#[derive(Clone, Debug, PartialEq)]
pub struct Decl {
    pub prop: String,
    pub value: String,
    pub token: Option<String>,
}

impl Decl {
    pub fn new(prop: &str, value: impl Into<String>) -> Self {
        Self { prop: prop.to_string(), value: value.into(), token: None }
    }

    pub fn with_token(mut self, token: Option<String>) -> Self {
        self.token = token;
        self
    }
}

/// `12px`, or `0`.
pub fn px(v: f64) -> String {
    let n = num(v);
    if n == "0" {
        n
    } else {
        format!("{n}px")
    }
}

/// `#rrggbb` when opaque, otherwise `rgba(r, g, b, a)`. `alpha` scales the colour's alpha.
pub fn color(c: Rgba, alpha: f32) -> String {
    let q = |v: f32| (if v.is_finite() { v } else { 0.0 }).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8;
    let a = (c.a * alpha).clamp(0.0, 1.0);
    if a >= 0.999 {
        format!("#{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b))
    } else {
        format!("rgba({}, {}, {}, {})", q(c.r), q(c.g), q(c.b), num(f64::from((a * 100.0).round() / 100.0)))
    }
}

/// A CSS class name from a layer name: lower-case words joined by hyphens.
pub fn class_name(name: &str) -> String {
    let mut s = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() {
        "node".into()
    } else if s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("n-{s}")
    } else {
        s
    }
}

/// The CSS name of a blend mode. `None` for modes CSS does not have.
pub fn blend_css(b: BlendMode) -> Option<&'static str> {
    Some(match b {
        BlendMode::Normal => return None,
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        BlendMode::ColorDodge => "color-dodge",
        BlendMode::ColorBurn => "color-burn",
        BlendMode::HardLight => "hard-light",
        BlendMode::SoftLight => "soft-light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
        BlendMode::Hue => "hue",
        BlendMode::Saturation => "saturation",
        BlendMode::Color => "color",
        BlendMode::Luminosity => "luminosity",
        BlendMode::LinearBurn => return None,
    })
}

fn same_shape(a: &SubPath, b: &SubPath) -> bool {
    let close = |x: f64, y: f64| (x - y).abs() < 1e-6;
    a.anchors.len() == b.anchors.len()
        && a.anchors.iter().zip(&b.anchors).all(|(p, q)| {
            close(p.pos.x, q.pos.x)
                && close(p.pos.y, q.pos.y)
                && close(p.handle_in.x, q.handle_in.x)
                && close(p.handle_in.y, q.handle_in.y)
                && close(p.handle_out.x, q.handle_out.x)
                && close(p.handle_out.y, q.handle_out.y)
        })
}

/// `border-radius` of a path that is a rounded rectangle or an ellipse (as the shape tools
/// make them). Plain rectangles and other paths have none.
fn corner_radius(node: &Node) -> Option<String> {
    let NodeKind::VectorPath { subpaths, .. } = &node.kind else { return None };
    let [sp] = subpaths.as_slice() else { return None };
    if !sp.closed || sp.anchors.is_empty() {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for a in &sp.anchors {
        x0 = x0.min(a.pos.x);
        y0 = y0.min(a.pos.y);
        x1 = x1.max(a.pos.x);
        y1 = y1.max(a.pos.y);
    }
    let r = Rect::new(x0, y0, x1, y1);
    if !r.is_finite() || r.width() <= 0.0 || r.height() <= 0.0 {
        return None;
    }
    if sp.anchors.len() == 4 && same_shape(sp, &ellipse(r)) {
        return Some("50%".into());
    }
    if sp.anchors.len() == 8 {
        let rad = sp.anchors[0].pos.x - r.x0;
        if rad > 0.0 && same_shape(sp, &rounded_rectangle(r, rad)) {
            return Some(px((rad * 100.0).round() / 100.0));
        }
    }
    None
}

fn tokens_of(model: &DocumentModel, id: NodeId) -> BTreeMap<String, String> {
    token_rows(model, id).into_iter().map(|t| (t.property, t.token_path)).collect()
}

fn pick(tokens: &BTreeMap<String, String>, props: &[&str]) -> Option<String> {
    props.iter().find_map(|p| tokens.get(*p).cloned())
}

fn shadow_value(dx: f64, dy: f64, blur: f64, c: Rgba) -> String {
    format!("{} {} {} {}", px(dx), px(dy), px(blur), color(c, 1.0))
}

fn text_decls(model: &DocumentModel, node: &Node, tokens: &BTreeMap<String, String>, out: &mut Vec<Decl>) {
    let Some(content) = &node.text else { return };
    let resolved = resolve_content(&model.styles, content);
    // Style of the first character: the base style under every run that covers it.
    let mut style = resolved.base.clone();
    for run in resolved.runs.iter().filter(|r| r.start == 0 && r.end > 0) {
        run.patch.apply(&mut style);
    }
    let family = if style.family.contains(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        format!("\"{}\"", style.family)
    } else {
        style.family.clone()
    };
    out.push(Decl::new("font-family", family).with_token(pick(tokens, &["text.family", "text"])));
    out.push(Decl::new("font-size", px(style.size)).with_token(pick(tokens, &["text.size", "text"])));
    let axis = |tag: &str| style.axes.iter().find(|a| a.tag == tag).map(|a| f64::from(a.value));
    out.push(Decl::new("font-weight", num(axis("wght").unwrap_or(400.0))).with_token(pick(tokens, &["text.weight", "text"])));
    if axis("ital").is_some_and(|v| v >= 1.0) {
        out.push(Decl::new("font-style", "italic"));
    }
    if let Some(leading) = resolved.paragraph.leading {
        out.push(Decl::new("line-height", px(leading)));
    }
    if style.tracking.abs() > 1e-9 {
        out.push(Decl::new("letter-spacing", format!("{}em", num(style.tracking / 1000.0))).with_token(pick(tokens, &["text.tracking", "text"])));
    }
    let align = match resolved.paragraph.align {
        TextAlign::Left => None,
        TextAlign::Center => Some("center"),
        TextAlign::Right => Some("right"),
        TextAlign::Justify => Some("justify"),
    };
    if let Some(a) = align {
        out.push(Decl::new("text-align", a));
    }
    if resolved.paragraph.direction == TextDirection::Rtl {
        out.push(Decl::new("direction", "rtl"));
    }
    out.push(Decl::new("color", color(style.fill, node.fill_opacity)).with_token(pick(tokens, &["text.color"])));
    let var_axes: Vec<String> =
        style.axes.iter().filter(|a| a.tag != "wght" && a.tag != "ital").map(|a| format!("\"{}\" {}", a.tag, num(f64::from(a.value)))).collect();
    if !var_axes.is_empty() {
        out.push(Decl::new("font-variation-settings", var_axes.join(", ")));
    }
    if !style.features.is_empty() {
        let f: Vec<String> = style.features.iter().map(|f| format!("\"{}\" {}", f.tag, f.value)).collect();
        out.push(Decl::new("font-feature-settings", f.join(", ")));
    }
}

/// Fills of a vector path or frame, bottom first, with the token of each.
fn fills_of(node: &Node, tokens: &BTreeMap<String, String>) -> Vec<(Rgba, Option<String>)> {
    let mut v = Vec::new();
    if let NodeKind::VectorPath { fill: Some(f), .. } = &node.kind {
        v.push((f.color, tokens.get("fill").cloned()));
    }
    for (i, f) in node.appearance.fills.iter().enumerate() {
        v.push((f.color, tokens.get(&format!("fills.{i}")).cloned()));
    }
    v
}

fn stroke_decls(node: &Node, tokens: &BTreeMap<String, String>, out: &mut Vec<Decl>) {
    // (width, color, dashed?, outside?, token of width, token of colour)
    let first = if let Some(s) = node.appearance.strokes.first() {
        let dashes = s.dashes.first().copied();
        Some((s.stroke.width, s.stroke.color, dashes, s.align == StrokeAlign::Outside, pick(tokens, &["strokes.0.width"]), pick(tokens, &["strokes.0"])))
    } else if let NodeKind::VectorPath { stroke: Some(s), .. } = &node.kind {
        Some((s.width, s.color, None, false, pick(tokens, &["stroke.width"]), pick(tokens, &["stroke"])))
    } else {
        None
    };
    let Some((width, c, dash, outside, wtok, ctok)) = first else { return };
    if width <= 0.0 {
        return;
    }
    let style = match dash {
        Some(d) if d <= width * 1.5 => "dotted",
        Some(_) => "dashed",
        None => "solid",
    };
    if outside {
        out.push(Decl::new("outline-width", px(width)).with_token(wtok));
        out.push(Decl::new("outline-style", style));
        out.push(Decl::new("outline-color", color(c, 1.0)).with_token(ctok));
    } else {
        out.push(Decl::new("border-width", px(width)).with_token(wtok));
        out.push(Decl::new("border-style", style));
        out.push(Decl::new("border-color", color(c, 1.0)).with_token(ctok));
    }
}

/// Every declaration for `id`, in the order they are printed.
pub fn node_decls(model: &DocumentModel, resolved: &Resolved, id: NodeId) -> Result<Vec<Decl>> {
    let g = &resolved.graph;
    let node = g.get(id).ok_or(InspectError::MissingNode(id))?;
    let rect = world_rect(g, id).ok_or(InspectError::NoBounds(id))?;
    let tokens = tokens_of(model, id);
    let mut d: Vec<Decl> = Vec::new();

    // Position and size.
    let parent = node.parent.and_then(|p| g.get(p));
    let parent_layout = parent.and_then(|p| match &p.kind {
        NodeKind::Frame { layout: Some(l), .. } => Some(l),
        _ => None,
    });
    let size_decls = |d: &mut Vec<Decl>| {
        d.push(Decl::new("width", px(rect.width())).with_token(pick(&tokens, &["width"])));
        d.push(Decl::new("height", px(rect.height())).with_token(pick(&tokens, &["height"])));
    };
    match (parent, parent_layout) {
        (Some(_), Some(layout)) if node.layout_item.absolute.is_none() => {
            d.extend(child_decls(layout, &node.layout_item));
        }
        (Some(p), _) if p.parent.is_some() => {
            let p_rect = world_rect(g, p.id).unwrap_or(Rect::ZERO);
            d.push(Decl::new("position", "absolute"));
            if let Some(pin) = node.layout_item.absolute.filter(|_| parent_layout.is_some()) {
                d.extend(absolute_decls(&pin));
            } else {
                d.push(Decl::new("left", px(rect.x0 - p_rect.x0)));
                d.push(Decl::new("top", px(rect.y0 - p_rect.y0)));
            }
            size_decls(&mut d);
        }
        _ => size_decls(&mut d),
    }

    // Container behaviour.
    if let NodeKind::Frame { layout, clip, .. } = &node.kind {
        if let Some(l) = layout {
            d.extend(container_decls(l));
        }
        let has_absolute = node.children.iter().any(|c| g.get(*c).is_some_and(|c| c.layout_item.absolute.is_some()));
        if (layout.is_none() || has_absolute) && !node.children.is_empty() {
            d.push(Decl::new("position", "relative"));
        }
        if *clip {
            d.push(Decl::new("overflow", "hidden"));
        }
    } else if matches!(node.kind, NodeKind::Artboard { .. }) && !node.children.is_empty() {
        d.push(Decl::new("position", "relative"));
    }

    // Background, from the fills. Text uses its fill as the text colour.
    let is_text = node.text.is_some();
    if !is_text {
        let fills = fills_of(node, &tokens);
        match fills.as_slice() {
            [] => {}
            [(c, tok)] => d.push(Decl::new("background", color(*c, node.fill_opacity)).with_token(tok.clone())),
            many => {
                let layers: Vec<String> = many
                    .iter()
                    .skip(1)
                    .rev()
                    .map(|(c, _)| {
                        let v = color(*c, node.fill_opacity);
                        format!("linear-gradient({v}, {v})")
                    })
                    .chain(std::iter::once(color(many[0].0, node.fill_opacity)))
                    .collect();
                d.push(Decl::new("background", layers.join(", ")));
            }
        }
        stroke_decls(node, &tokens, &mut d);
        if let Some(r) = corner_radius(node) {
            d.push(Decl::new("border-radius", r));
        }
    }

    // Shadows, blur and layer styles.
    let mut shadows: Vec<String> = Vec::new();
    let mut blur: Option<f64> = None;
    let effects = node.appearance.effects.iter().chain(node.appearance.layer_styles.iter().flat_map(|s| s.effects.iter()));
    for e in effects {
        match e {
            Effect::DropShadow { dx, dy, blur, color } => shadows.push(shadow_value(*dx, *dy, *blur, *color)),
            Effect::LayerBlur { radius } => blur = Some(blur.unwrap_or(0.0) + radius),
        }
    }
    let styles = styles_css(&node.appearance.styles);
    if is_text {
        if !shadows.is_empty() {
            d.push(Decl::new("text-shadow", shadows.join(", ")));
        }
    } else {
        shadows.extend(styles.box_shadow);
        if !shadows.is_empty() {
            d.push(Decl::new("box-shadow", shadows.join(", ")));
        }
        if !styles.background_image.is_empty() {
            d.push(Decl::new("background-image", styles.background_image.join(", ")));
        }
    }
    if let Some(b) = blur {
        d.push(Decl::new("filter", format!("blur({})", px(b))));
    }

    if node.opacity < 0.999 {
        d.push(Decl::new("opacity", num(f64::from((node.opacity * 100.0).round() / 100.0))).with_token(pick(&tokens, &["opacity"])));
    }
    if let Some(b) = blend_css(node.blend) {
        d.push(Decl::new("mix-blend-mode", b));
    }
    text_decls(model, node, &tokens, &mut d);
    Ok(d)
}

/// Prints declarations as one rule. The three `border-*` longhands become `border`, and a
/// Token-backed value gets a trailing comment with the Token path.
pub fn render_css(class: &str, decls: &[Decl]) -> String {
    let mut lines: Vec<(String, Option<String>)> = Vec::new();
    let find = |p: &str| decls.iter().find(|d| d.prop == p);
    let fold = |prefix: &str| -> Option<(String, Option<String>)> {
        let (w, s, c) = (find(&format!("{prefix}-width"))?, find(&format!("{prefix}-style"))?, find(&format!("{prefix}-color"))?);
        let toks: Vec<&str> = [w, c].iter().filter_map(|d| d.token.as_deref()).collect();
        let note = (!toks.is_empty()).then(|| toks.join(", "));
        Some((format!("{prefix}: {} {} {}", w.value, s.value, c.value), note))
    };
    for d in decls {
        if let Some(prefix) = ["border", "outline"].iter().find(|p| d.prop.starts_with(&format!("{p}-")) && matches!(&d.prop[p.len() + 1..], "width" | "style" | "color")) {
            if d.prop.ends_with("-width") {
                if let Some(l) = fold(prefix) {
                    lines.push(l);
                    continue;
                }
            } else if fold(prefix).is_some() {
                continue;
            }
        }
        lines.push((format!("{}: {}", d.prop, d.value), d.token.clone()));
    }
    let mut out = format!(".{class} {{\n");
    for (l, tok) in lines {
        out.push_str("  ");
        out.push_str(&l);
        out.push(';');
        if let Some(t) = tok {
            out.push_str(&format!(" /* {t} */"));
        }
        out.push('\n');
    }
    out.push('}');
    out
}
