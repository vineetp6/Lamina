//! lamina-a11y: headless accessibility audit (Req 51, 52).
//!
//! * [`contrast`]: WCAG 2.2 contrast of text against its effective background, and of
//!   interactive components against 3:1, with a hue-keeping lightness suggestion.
//! * [`targets`]: target size audit (24 px with the spacing exception, optional 44 px and 48 dp).
//! * [`cvd`]: colour-vision-deficiency simulation as pure colour functions.
//! * [`order`]: reading order and focus order, explicit or geometric.
//! * [`stress`]: the 200% text-scale stress test.
//!
//! [`audit`] runs all of them and returns one list of [`A11yIssue`]. Nothing here writes to the
//! Document; the one-click fixes are returned as [`Fix`] values for the caller to apply with
//! the commands in `lamina-doc`.

pub mod contrast;
pub mod cvd;
mod geometry;
pub mod order;
pub mod stress;
pub mod targets;

use lamina_scene::{DocumentModel, NodeId, NodeKind, Rgba};
use serde::{Deserialize, Serialize};

pub use contrast::{hex, ContrastLevel};
pub use cvd::{simulate, simulate_linear, simulate_rgba8, CvdMode};
pub use geometry::{solve_all, text_extent, Backdrop, Paint, SceneInfo};
pub use order::{
    focus_order, is_interactive, order_items, order_markers, reading_order, OrderItem, OrderKind, OrderMarker,
    WritingDirection,
};

/// How serious an issue is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    /// Needs a human look; the tool cannot decide.
    Info,
    /// Misses a recommendation or an optional level.
    Warning,
    /// Fails a required criterion.
    Error,
}

/// The rule an issue belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Rule {
    TextContrast,
    NonTextContrast,
    TargetSize,
    TargetSizeEnhanced,
    TargetSizeMobile,
    AltTextMissing,
    DecorativeWithAlt,
    AccessibleNameMissing,
    DuplicateOrder,
    TextScaleOverflow,
    TextScaleLayoutOverflow,
}

impl Rule {
    /// Stable identifier, for filters and saved reports.
    pub fn id(self) -> &'static str {
        match self {
            Rule::TextContrast => "text-contrast",
            Rule::NonTextContrast => "non-text-contrast",
            Rule::TargetSize => "target-size",
            Rule::TargetSizeEnhanced => "target-size-enhanced",
            Rule::TargetSizeMobile => "target-size-mobile",
            Rule::AltTextMissing => "alt-text-missing",
            Rule::DecorativeWithAlt => "decorative-with-alt",
            Rule::AccessibleNameMissing => "accessible-name-missing",
            Rule::DuplicateOrder => "duplicate-order",
            Rule::TextScaleOverflow => "text-scale-overflow",
            Rule::TextScaleLayoutOverflow => "text-scale-layout-overflow",
        }
    }
}

/// A change that resolves an issue, to be applied through a command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Fix {
    /// Set the text colour of a text frame.
    SetTextFill { node: NodeId, color: Rgba },
    /// Set the first fill colour of a node.
    SetFill { node: NodeId, color: Rgba },
    /// Set the first stroke colour of a node.
    SetStroke { node: NodeId, color: Rgba },
    /// Grow a node to at least this size, in document units.
    SetMinSize { node: NodeId, width: f64, height: f64 },
    /// Mark the node as decorative.
    SetDecorative { node: NodeId },
}

/// A suggested remedy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub text: String,
    /// The one-click form, when there is one.
    pub fix: Option<Fix>,
}

/// One finding of the audit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct A11yIssue {
    pub rule: Rule,
    pub severity: Severity,
    pub node: Option<NodeId>,
    pub message: String,
    pub suggestion: Option<Suggestion>,
}

/// Settings of [`audit`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct A11yOptions {
    pub contrast_level: ContrastLevel,
    /// CSS px per document unit. Sizes in pt and px are derived from it.
    pub css_per_unit: f64,
    /// Also flag targets below 44x44 (SC 2.5.5).
    pub target_enhanced: bool,
    /// Also flag targets below 48x48 dp.
    pub target_mobile: bool,
    pub direction: WritingDirection,
    /// What the canvas shows where nothing is painted (the artboard colour).
    pub canvas: Rgba,
    /// Run the text-scale stress test.
    pub text_scale_test: bool,
    /// Factor of the stress test. 2.0 is the WCAG 200% test.
    pub text_scale: f64,
}

impl Default for A11yOptions {
    fn default() -> Self {
        Self {
            contrast_level: ContrastLevel::Aa,
            css_per_unit: 1.0,
            target_enhanced: false,
            target_mobile: false,
            direction: WritingDirection::Ltr,
            canvas: Rgba::new(1.0, 1.0, 1.0, 1.0),
            text_scale_test: true,
            text_scale: 2.0,
        }
    }
}

/// Image-like nodes that need alternative text.
fn needs_alt(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::RasterLayer { .. } | NodeKind::SmartContainer { .. })
}

fn metadata_checks(model: &DocumentModel, opts: &A11yOptions, info: &SceneInfo, out: &mut Vec<A11yIssue>) {
    let sources = order::interaction_sources(model);
    for node in model.graph.iter().filter(|n| n.visible && n.id != model.graph.root()) {
        let a = &node.a11y;
        let has_alt = a.alt.as_deref().is_some_and(|s| !s.trim().is_empty());
        let figure = a.role.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("img") || r.eq_ignore_ascii_case("figure"));
        if a.decorative && has_alt {
            out.push(A11yIssue {
                rule: Rule::DecorativeWithAlt,
                severity: Severity::Warning,
                node: Some(node.id),
                message: "The node is marked decorative but has alternative text.".into(),
                suggestion: None,
            });
        }
        if !a.decorative && !has_alt && (needs_alt(&node.kind) || figure) {
            out.push(A11yIssue {
                rule: Rule::AltTextMissing,
                severity: Severity::Error,
                node: Some(node.id),
                message: format!("\"{}\" has no alternative text and is not marked decorative.", node.name),
                suggestion: Some(Suggestion {
                    text: "Describe the image, or mark it decorative.".into(),
                    fix: Some(Fix::SetDecorative { node: node.id }),
                }),
            });
        }
        if order::is_interactive(node, &sources) && !has_alt && !has_text(model, node.id, 0) {
            out.push(A11yIssue {
                rule: Rule::AccessibleNameMissing,
                severity: Severity::Warning,
                node: Some(node.id),
                message: format!("Control \"{}\" has no text and no alternative text, so it has no accessible name.", node.name),
                suggestion: Some(Suggestion { text: "Add alternative text describing what the control does.".into(), fix: None }),
            });
        }
    }
    // Two nodes sharing an explicit order value read or focus in an arbitrary relative order.
    for (kind, pick) in [
        ("Reading", (|n: &lamina_scene::Node| n.a11y.reading_order) as fn(&lamina_scene::Node) -> Option<u32>),
        ("Focus", |n: &lamina_scene::Node| n.a11y.focus_order),
    ] {
        let mut seen: std::collections::BTreeMap<u32, NodeId> = std::collections::BTreeMap::new();
        for n in model.graph.iter().filter(|n| info.boxes.contains_key(&n.id)) {
            let Some(v) = pick(n) else { continue };
            if let Some(first) = seen.insert(v, n.id) {
                out.push(A11yIssue {
                    rule: Rule::DuplicateOrder,
                    severity: Severity::Warning,
                    node: Some(n.id),
                    message: format!("{kind} order {v} is also used by node {}.", first.0),
                    suggestion: None,
                });
            }
        }
    }
    let _ = opts;
}

/// Whether the node or something below it shows text.
fn has_text(model: &DocumentModel, id: NodeId, depth: usize) -> bool {
    let Some(n) = model.graph.get(id) else { return false };
    if depth > 64 {
        return false;
    }
    (matches!(n.kind, NodeKind::TextFrame { .. }) && n.text.as_ref().is_some_and(|t| !t.text.trim().is_empty()))
        || n.children.iter().any(|c| has_text(model, *c, depth + 1))
}

/// Runs every check on `model`. Issues are ordered by severity (errors first), then by node.
pub fn audit(model: &DocumentModel, opts: &A11yOptions) -> Vec<A11yIssue> {
    let info = SceneInfo::new(model, opts.canvas);
    let mut out = Vec::new();
    contrast::check_text(model, &info, opts, &mut out);
    contrast::check_components(model, &info, opts, &mut out);
    targets::check_targets(model, &info, opts, &mut out);
    metadata_checks(model, opts, &info, &mut out);
    if opts.text_scale_test {
        out.extend(stress::text_scale_issues(model, &info, opts.text_scale));
    }
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.node.cmp(&b.node)));
    out
}

#[cfg(test)]
mod tests;
