//! WCAG 2.2 contrast checks (SC 1.4.3, 1.4.6 and 1.4.11).
//!
//! The background of a text frame is the colour of what is painted behind the middle of its
//! laid-out lines: the nearest painted node, composited with the translucent ones above it.

use std::collections::BTreeSet;

use lamina_color::{contrast_ratio, suggest_lightness, Rgb};
use lamina_scene::kurbo::Point;
use lamina_scene::{DocumentModel, Node, NodeId, NodeKind, Rgba};
use serde::{Deserialize, Serialize};

use crate::geometry::{over, paint_colors, text_extent, Backdrop, SceneInfo};
use crate::order::{interaction_sources, is_interactive};
use crate::{A11yIssue, A11yOptions, Fix, Rule, Severity, Suggestion};

/// Contrast conformance level for text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContrastLevel {
    #[default]
    Aa,
    Aaa,
}

/// Ratio required of non-text UI components (SC 1.4.11).
pub const NON_TEXT_RATIO: f64 = 3.0;

/// CSS pixels in one point.
const PT_PER_PX: f64 = 0.75;

/// Required contrast ratio for text.
pub fn text_threshold(level: ContrastLevel, large: bool) -> f64 {
    match (level, large) {
        (ContrastLevel::Aa, false) => 4.5,
        (ContrastLevel::Aa, true) => 3.0,
        (ContrastLevel::Aaa, false) => 7.0,
        (ContrastLevel::Aaa, true) => 4.5,
    }
}

/// Large text is 18 pt or larger, or 14 pt or larger when bold.
pub fn is_large_text(size_pt: f64, bold: bool) -> bool {
    size_pt >= 18.0 - 1e-9 || (bold && size_pt >= 14.0 - 1e-9)
}

pub fn rgb_of(c: Rgba) -> Rgb {
    Rgb::new(f64::from(c.r), f64::from(c.g), f64::from(c.b))
}

pub fn rgba_of(c: Rgb, alpha: f32) -> Rgba {
    Rgba::new(c.r as f32, c.g as f32, c.b as f32, alpha)
}

/// `#rrggbb` form of a colour.
pub fn hex(c: Rgb) -> String {
    let b = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

/// One distinct way a story is set.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    size: f64,
    bold: bool,
    fill: Rgba,
}

/// The distinct size, weight and colour combinations that cover visible characters.
fn looks(node: &Node, model: &DocumentModel) -> Vec<Look> {
    let Some(content) = node.text.as_ref() else { return Vec::new() };
    let content = lamina_text::styles::resolve_content(&model.styles, content);
    let text = &content.text;
    let mut covered = vec![false; text.len()];
    let mut out: Vec<Look> = Vec::new();
    let push = |l: Look, out: &mut Vec<Look>| {
        if !out.contains(&l) {
            out.push(l);
        }
    };
    let bold_of = |axes: &[lamina_scene::AxisSetting], family: &str| {
        axes.iter().any(|a| a.tag == "wght" && a.value >= 700.0) || family.to_ascii_lowercase().contains("bold")
    };
    for r in &content.runs {
        let (s, e) = (r.start.min(text.len()), r.end.min(text.len()));
        if s >= e || !text.is_char_boundary(s) || !text.is_char_boundary(e) {
            continue;
        }
        if text[s..e].trim().is_empty() {
            continue;
        }
        let mut st = content.base.clone();
        r.patch.apply(&mut st);
        for c in covered.iter_mut().take(e).skip(s) {
            *c = true;
        }
        push(Look { size: st.size, bold: bold_of(&st.axes, &st.family), fill: st.fill }, &mut out);
    }
    let base_used = text.char_indices().any(|(i, ch)| !ch.is_whitespace() && !covered[i]);
    if base_used || out.is_empty() {
        let b = &content.base;
        push(Look { size: b.size, bold: bold_of(&b.axes, &b.family), fill: b.fill }, &mut out);
    }
    out
}

fn suggestion_for(fg: Rgb, bg: Rgb, alpha: f32, target: f64, make: impl Fn(Rgba) -> Fix) -> Option<Suggestion> {
    let s = suggest_lightness(fg, bg, target)?;
    let color = rgba_of(s, alpha);
    Some(Suggestion { text: format!("Change the colour to {} (same hue, adjusted lightness).", hex(s)), fix: Some(make(color)) })
}

/// Text against its effective background.
pub fn check_text(model: &DocumentModel, info: &SceneInfo, opts: &A11yOptions, out: &mut Vec<A11yIssue>) {
    for node in model.graph.iter() {
        let NodeKind::TextFrame { .. } = node.kind else { continue };
        if node.a11y.decorative || !info.boxes.contains_key(&node.id) {
            continue;
        }
        let Some(text) = node.text.as_ref() else { continue };
        if text.text.trim().is_empty() {
            continue;
        }
        let (Some(world), Some(ext), Some(&idx)) = (info.world.get(&node.id), text_extent(model, node, 1.0), info.index.get(&node.id)) else {
            continue;
        };
        let at: Point = *world * ext.ink.center();
        let opacity = info.opacity.get(&node.id).copied().unwrap_or(1.0);
        let bg = match info.backdrop_at(at, idx + 1) {
            Backdrop::Color(c) => c,
            Backdrop::Image => {
                out.push(A11yIssue {
                    rule: Rule::TextContrast,
                    severity: Severity::Info,
                    node: Some(node.id),
                    message: "Text sits on an image, so its contrast cannot be measured. Check it by eye.".into(),
                    suggestion: None,
                });
                continue;
            }
        };
        let bg_rgb = rgb_of(bg);
        let mut worst: Option<(f64, f64, Look)> = None;
        for look in looks(node, model) {
            let a = (look.fill.a * opacity).clamp(0.0, 1.0);
            let fg_rgb = rgb_of(over(Rgba::new(look.fill.r, look.fill.g, look.fill.b, a), bg));
            let ratio = contrast_ratio(fg_rgb, bg_rgb);
            let size_pt = look.size * opts.css_per_unit * PT_PER_PX;
            let need = text_threshold(opts.contrast_level, is_large_text(size_pt, look.bold));
            if ratio < need && worst.is_none_or(|(r, _, _)| ratio < r) {
                worst = Some((ratio, need, look));
            }
        }
        if let Some((ratio, need, look)) = worst {
            let level = match opts.contrast_level {
                ContrastLevel::Aa => "AA",
                ContrastLevel::Aaa => "AAA",
            };
            let id = node.id;
            out.push(A11yIssue {
                rule: Rule::TextContrast,
                severity: Severity::Error,
                node: Some(id),
                message: format!(
                    "Text contrast is {ratio:.2}:1 on {}, below the {need}:1 required for {level}.",
                    hex(bg_rgb)
                ),
                suggestion: suggestion_for(rgb_of(look.fill), bg_rgb, look.fill.a, need, |color| Fix::SetTextFill { node: id, color }),
            });
        }
    }
}

fn descendants_with_paint(model: &DocumentModel, root: NodeId, out: &mut Vec<NodeId>, depth: usize) {
    let Some(n) = model.graph.get(root) else { return };
    if depth > 64 || !n.visible {
        return;
    }
    if !matches!(n.kind, NodeKind::TextFrame { .. }) {
        out.push(root);
    }
    for c in &n.children {
        descendants_with_paint(model, *c, out, depth + 1);
    }
}

/// Interactive controls against what lies behind them (3:1).
pub fn check_components(model: &DocumentModel, info: &SceneInfo, _opts: &A11yOptions, out: &mut Vec<A11yIssue>) {
    let sources: BTreeSet<NodeId> = interaction_sources(model);
    for node in model.graph.iter().filter(|n| is_interactive(n, &sources)) {
        let (Some(rect), Some(&idx)) = (info.boxes.get(&node.id), info.index.get(&node.id)) else { continue };
        let bg = match info.backdrop_at(rect.center(), idx) {
            Backdrop::Color(c) => rgb_of(c),
            Backdrop::Image => continue,
        };
        let mut ids = Vec::new();
        descendants_with_paint(model, node.id, &mut ids, 0);
        // (owner, is_stroke, colour, ratio)
        let mut paints: Vec<(NodeId, bool, Rgba, f64)> = Vec::new();
        for id in ids {
            let Some(n) = model.graph.get(id) else { continue };
            let opacity = info.opacity.get(&id).copied().unwrap_or(1.0);
            for (c, is_stroke) in paint_colors(n) {
                let a = (c.a * opacity).clamp(0.0, 1.0);
                if a <= 0.0 {
                    continue;
                }
                let eff = rgb_of(over(Rgba::new(c.r, c.g, c.b, a), Rgba::new(bg.r as f32, bg.g as f32, bg.b as f32, 1.0)));
                paints.push((id, is_stroke, c, contrast_ratio(eff, bg)));
            }
        }
        if paints.is_empty() || paints.iter().any(|p| p.3 >= NON_TEXT_RATIO) {
            continue;
        }
        let best = paints.iter().copied().max_by(|a, b| a.3.total_cmp(&b.3)).expect("paints is not empty");
        let (owner, is_stroke, colour, ratio) = best;
        out.push(A11yIssue {
            rule: Rule::NonTextContrast,
            severity: Severity::Error,
            node: Some(node.id),
            message: format!("Control contrast is {ratio:.2}:1 against its background {}, below 3:1 (WCAG 2.2 SC 1.4.11).", hex(bg)),
            suggestion: suggestion_for(rgb_of(colour), bg, colour.a, NON_TEXT_RATIO, |color| {
                if is_stroke {
                    Fix::SetStroke { node: owner, color }
                } else {
                    Fix::SetFill { node: owner, color }
                }
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_and_large_text() {
        assert_eq!(text_threshold(ContrastLevel::Aa, false), 4.5);
        assert_eq!(text_threshold(ContrastLevel::Aa, true), 3.0);
        assert_eq!(text_threshold(ContrastLevel::Aaa, false), 7.0);
        assert_eq!(text_threshold(ContrastLevel::Aaa, true), 4.5);
        assert!(is_large_text(18.0, false));
        assert!(!is_large_text(17.9, false));
        assert!(is_large_text(14.0, true));
        assert!(!is_large_text(13.9, true));
    }
}
