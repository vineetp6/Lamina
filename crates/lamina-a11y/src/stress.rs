//! Text-scale stress test (WCAG SC 1.4.4): lays text out again at a larger font size and
//! reports what no longer fits.
//!
//! Two things are checked. A text frame overflows when its lines no longer fit its box, or when
//! the grown text leaves the clipped frame that holds it. An auto-layout frame becomes
//! overflowing when, with the text frames inside it taking the size their larger text needs,
//! the layout engine can no longer satisfy the constraints.

use lamina_scene::kurbo::Rect;
use lamina_scene::{AutoSize, DocumentModel, Node, NodeKind, Sizing};

use crate::geometry::{solve_all, text_extent, SceneInfo};
use crate::{A11yIssue, Rule, Severity, Suggestion};

const EPS: f64 = 1e-6;

/// Whether the laid-out text of a fixed-size frame no longer fits its box.
fn overflows(node: &Node, ext: &crate::geometry::TextExtent) -> bool {
    let NodeKind::TextFrame { auto_size, .. } = &node.kind else { return false };
    if *auto_size != AutoSize::Fixed {
        return false;
    }
    ext.overset || ext.ink.y1 > ext.frame.y1 + EPS || ext.ink.x1 > ext.frame.x1 + EPS
}

/// Whether `inner` leaves `outer`.
fn leaves(inner: Rect, outer: Rect) -> bool {
    inner.x0 < outer.x0 - EPS || inner.y0 < outer.y0 - EPS || inner.x1 > outer.x1 + EPS || inner.y1 > outer.y1 + EPS
}

/// Issues found when every font size is multiplied by `factor` (2.0 for the 200% test).
pub fn text_scale_issues(model: &DocumentModel, info: &SceneInfo, factor: f64) -> Vec<A11yIssue> {
    let mut out = Vec::new();
    let g = &model.graph;
    let pct = (factor * 100.0).round();

    // Text frames.
    for node in g.iter().filter(|n| n.visible && matches!(n.kind, NodeKind::TextFrame { .. })) {
        if node.text.is_none() || !info.boxes.contains_key(&node.id) {
            continue;
        }
        let (Some(before), Some(after)) = (text_extent(model, node, 1.0), text_extent(model, node, factor)) else { continue };
        let mut why = None;
        if overflows(node, &after) && !overflows(node, &before) {
            why = Some(format!("Text no longer fits its frame at {pct}% text size."));
        } else if let (Some(w), Some(parent)) = (
            info.world.get(&node.id),
            info.ancestor_where(g, node.id, |p| matches!(p.kind, NodeKind::Frame { clip: true, .. } | NodeKind::Artboard { .. })),
        ) {
            if let Some(pb) = info.boxes.get(&parent) {
                let grown = w.transform_rect_bbox(after.ink.union(after.frame));
                let was = w.transform_rect_bbox(before.ink.union(before.frame));
                if leaves(grown, *pb) && !leaves(was, *pb) {
                    why = Some(format!("Text grows out of its parent frame at {pct}% text size."));
                }
            }
        }
        if let Some(message) = why {
            out.push(A11yIssue {
                rule: Rule::TextScaleOverflow,
                severity: Severity::Warning,
                node: Some(node.id),
                message,
                suggestion: Some(Suggestion {
                    text: "Make the frame taller or wider, set it to auto-size, or shorten the text.".into(),
                    fix: None,
                }),
            });
        }
    }

    // Auto-layout frames: solve once with the text sized as it is and once at `factor`.
    let measured = |scale: f64| {
        let mut gr = g.clone();
        let ids: Vec<_> = gr
            .iter()
            .filter(|n| {
                matches!(n.kind, NodeKind::TextFrame { .. })
                    && n.parent.and_then(|p| g.get(p)).is_some_and(|p| matches!(p.kind, NodeKind::Frame { layout: Some(_), .. }))
            })
            .map(|n| n.id)
            .collect();
        for id in ids {
            let Some(src) = g.get(id) else { continue };
            let Some(ext) = text_extent(model, src, scale) else { continue };
            let Some(n) = gr.get_mut(id) else { continue };
            let (w, h) = (ext.frame.width(), ext.frame.height());
            for (axis, size) in [(&mut n.layout_item.width, w), (&mut n.layout_item.height, h)] {
                match axis.mode {
                    Sizing::Hug => axis.mode = Sizing::Fixed(size),
                    Sizing::Fill => axis.min = axis.min.max(size),
                    Sizing::Fixed(_) => {}
                }
            }
        }
        solve_all(&gr)
    };
    let base = measured(1.0);
    let scaled = measured(factor);
    for (id, fl) in &scaled {
        if fl.overflow && !base.get(id).is_some_and(|b| b.overflow) {
            out.push(A11yIssue {
                rule: Rule::TextScaleLayoutOverflow,
                severity: Severity::Warning,
                node: Some(*id),
                message: format!("Auto-layout overflows at {pct}% text size: its children no longer fit."),
                suggestion: Some(Suggestion { text: "Enable wrapping, allow the frame to grow, or let the children shrink.".into(), fix: None }),
            });
        }
    }
    out
}
