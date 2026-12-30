//! Target size audit: WCAG 2.2 SC 2.5.8 (24 CSS px with the spacing exception), SC 2.5.5
//! (44 px) and the 48 dp mobile guideline.

use lamina_scene::kurbo::Rect;
use lamina_scene::{DocumentModel, NodeId};

use crate::geometry::SceneInfo;
use crate::order::{interaction_sources, is_interactive};
use crate::{A11yIssue, A11yOptions, Fix, Rule, Severity};

/// Minimum target edge of SC 2.5.8, in CSS px.
pub const MIN_TARGET: f64 = 24.0;
/// Enhanced target edge of SC 2.5.5.
pub const ENHANCED_TARGET: f64 = 44.0;
/// Mobile target edge in dp. One dp is one CSS px at the reference density.
pub const MOBILE_TARGET: f64 = 48.0;

const EPS: f64 = 1e-6;

/// An interactive control with its box in CSS px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub id: NodeId,
    pub rect: Rect,
}

impl Target {
    pub fn undersized(&self) -> bool {
        self.rect.width() < MIN_TARGET - EPS || self.rect.height() < MIN_TARGET - EPS
    }
}

/// The interactive controls of the document, with boxes scaled by `css_per_unit`.
pub fn find_targets(model: &DocumentModel, info: &SceneInfo, css_per_unit: f64) -> Vec<Target> {
    let sources = interaction_sources(model);
    model
        .graph
        .iter()
        .filter(|n| is_interactive(n, &sources))
        .filter_map(|n| {
            let r = info.boxes.get(&n.id)?;
            let s = css_per_unit;
            Some(Target { id: n.id, rect: Rect::new(r.x0 * s, r.y0 * s, r.x1 * s, r.y1 * s) })
        })
        .collect()
}

/// Distance from `p` to `r`, zero inside.
fn dist_to_rect(p: (f64, f64), r: Rect) -> f64 {
    let dx = (r.x0 - p.0).max(0.0).max(p.0 - r.x1);
    let dy = (r.y0 - p.1).max(0.0).max(p.1 - r.y1);
    dx.hypot(dy)
}

/// Whether the 24 px circle centred on `t` stays clear of every other target (SC 2.5.8,
/// "Spacing"). Another undersized target counts with its own circle, a larger one with its box.
/// Targets nested in `t` or containing it are ignored.
pub fn spacing_exception(model: &DocumentModel, t: &Target, all: &[Target]) -> bool {
    let c = t.rect.center();
    let c = (c.x, c.y);
    let radius = MIN_TARGET / 2.0;
    all.iter().filter(|o| o.id != t.id).all(|o| {
        if model.graph.is_ancestor_or_self(t.id, o.id) || model.graph.is_ancestor_or_self(o.id, t.id) {
            return true;
        }
        let oc = o.rect.center();
        if o.undersized() {
            (oc.x - c.0).hypot(oc.y - c.1) >= 2.0 * radius - EPS
        } else {
            dist_to_rect(c, o.rect) >= radius - EPS
        }
    })
}

/// Target size issues.
pub fn check_targets(model: &DocumentModel, info: &SceneInfo, opts: &A11yOptions, out: &mut Vec<A11yIssue>) {
    let targets = find_targets(model, info, opts.css_per_unit);
    for t in &targets {
        let (w, h) = (t.rect.width(), t.rect.height());
        let to_units = |px: f64| px / opts.css_per_unit;
        let fix = |edge: f64| Fix::SetMinSize { node: t.id, width: to_units(edge.max(w)), height: to_units(edge.max(h)) };
        if t.undersized() && !spacing_exception(model, t, &targets) {
            out.push(A11yIssue {
                rule: Rule::TargetSize,
                severity: Severity::Error,
                node: Some(t.id),
                message: format!(
                    "Target is {w:.0}x{h:.0} CSS px, below 24x24, and its 24 px spacing circle touches another target (WCAG 2.2 SC 2.5.8)."
                ),
                suggestion: Some(crate::Suggestion { text: "Enlarge the target to at least 24x24 CSS px or move it away from its neighbours.".into(), fix: Some(fix(MIN_TARGET)) }),
            });
        }
        if opts.target_enhanced && (w < ENHANCED_TARGET - EPS || h < ENHANCED_TARGET - EPS) {
            out.push(A11yIssue {
                rule: Rule::TargetSizeEnhanced,
                severity: Severity::Warning,
                node: Some(t.id),
                message: format!("Target is {w:.0}x{h:.0} CSS px, below 44x44 (WCAG 2.2 SC 2.5.5)."),
                suggestion: Some(crate::Suggestion { text: "Enlarge the target to at least 44x44 CSS px.".into(), fix: Some(fix(ENHANCED_TARGET)) }),
            });
        }
        if opts.target_mobile && (w < MOBILE_TARGET - EPS || h < MOBILE_TARGET - EPS) {
            out.push(A11yIssue {
                rule: Rule::TargetSizeMobile,
                severity: Severity::Warning,
                node: Some(t.id),
                message: format!("Target is {w:.0}x{h:.0} dp, below the 48x48 dp mobile minimum."),
                suggestion: Some(crate::Suggestion { text: "Enlarge the target to at least 48x48 dp.".into(), fix: Some(fix(MOBILE_TARGET)) }),
            });
        }
    }
}
