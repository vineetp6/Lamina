//! Reading order and focus order (Req 51, 52).
//!
//! A node with an explicit order value comes before every node without one, sorted by that
//! value. The others follow top to bottom, then left to right (right to left in an RTL
//! document). Nodes whose boxes share a row are read in one go.

use std::collections::{BTreeMap, BTreeSet};

use lamina_scene::kurbo::{Point, Rect};
use lamina_scene::{DocumentModel, Node, NodeId, NodeKind};
use serde::{Deserialize, Serialize};

use crate::geometry::SceneInfo;

/// Direction in which a row is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WritingDirection {
    #[default]
    Ltr,
    Rtl,
}

/// Which order an overlay shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderKind {
    Reading,
    Focus,
}

/// One node to be ordered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderItem {
    pub id: NodeId,
    pub explicit: Option<u32>,
    pub rect: Rect,
}

/// Position badge of an order overlay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderMarker {
    pub node: NodeId,
    /// 1-based position.
    pub index: usize,
    /// World position of the badge (top-leading corner of the node).
    pub at: Point,
}

/// ARIA roles that make a node an interactive control.
pub const INTERACTIVE_ROLES: [&str; 17] = [
    "button", "link", "checkbox", "radio", "switch", "tab", "menuitem", "menuitemcheckbox", "menuitemradio",
    "option", "slider", "spinbutton", "textbox", "searchbox", "combobox", "treeitem", "scrollbar",
];

/// Whether the role names an interactive control.
pub fn is_interactive_role(role: &str) -> bool {
    let r = role.trim();
    INTERACTIVE_ROLES.iter().any(|x| x.eq_ignore_ascii_case(r))
}

/// Source nodes of the document's interactions.
pub fn interaction_sources(model: &DocumentModel) -> BTreeSet<NodeId> {
    model.interactions.iter().map(|i| i.source).collect()
}

/// Whether a node is an interactive control.
pub fn is_interactive(node: &Node, sources: &BTreeSet<NodeId>) -> bool {
    !node.a11y.decorative
        && (sources.contains(&node.id) || node.a11y.role.as_deref().is_some_and(is_interactive_role))
}

/// Whether a node takes part in the reading order.
pub fn is_content(node: &Node, sources: &BTreeSet<NodeId>) -> bool {
    if node.a11y.decorative || !node.visible {
        return false;
    }
    matches!(
        node.kind,
        NodeKind::TextFrame { .. } | NodeKind::Table { .. } | NodeKind::RasterLayer { .. } | NodeKind::SmartContainer { .. }
    ) || node.a11y.alt.is_some()
        || node.a11y.role.is_some()
        || sources.contains(&node.id)
}

/// Orders `items`: explicit values first, the rest by position.
pub fn order_items(items: &[OrderItem], dir: WritingDirection) -> Vec<NodeId> {
    // Geometric rank: rows top to bottom, each row in reading direction.
    let mut by_top: Vec<&OrderItem> = items.iter().collect();
    by_top.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0).then(a.rect.x0.total_cmp(&b.rect.x0)).then(a.id.cmp(&b.id)));
    let mut rows: Vec<Vec<&OrderItem>> = Vec::new();
    let mut seed: Option<Rect> = None;
    for it in by_top {
        let cy = (it.rect.y0 + it.rect.y1) / 2.0;
        match seed {
            Some(s) if cy >= s.y0 && cy <= s.y1 => rows.last_mut().expect("a row exists").push(it),
            _ => {
                seed = Some(it.rect);
                rows.push(vec![it]);
            }
        }
    }
    let mut rank: BTreeMap<NodeId, usize> = BTreeMap::new();
    for row in &mut rows {
        match dir {
            WritingDirection::Ltr => row.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0).then(a.id.cmp(&b.id))),
            WritingDirection::Rtl => row.sort_by(|a, b| b.rect.x1.total_cmp(&a.rect.x1).then(a.id.cmp(&b.id))),
        }
        for it in row.iter() {
            let n = rank.len();
            rank.insert(it.id, n);
        }
    }
    let mut all: Vec<&OrderItem> = items.iter().collect();
    all.sort_by_key(|i| (i.explicit.is_none(), i.explicit, rank[&i.id]));
    all.into_iter().map(|i| i.id).collect()
}

fn collect(g: &lamina_scene::SceneGraph, id: NodeId, pred: &dyn Fn(&Node) -> bool, out: &mut Vec<NodeId>, depth: usize) {
    let Some(n) = g.get(id) else { return };
    if depth > 256 || !n.visible {
        return;
    }
    if pred(n) {
        out.push(id);
    }
    for c in &n.children {
        collect(g, *c, pred, out, depth + 1);
    }
}

fn ordered(
    model: &DocumentModel,
    info: &SceneInfo,
    dir: WritingDirection,
    pred: &dyn Fn(&Node) -> bool,
    explicit: &dyn Fn(&Node) -> Option<u32>,
) -> Vec<NodeId> {
    let g = &model.graph;
    let mut out = Vec::new();
    let Some(root) = g.get(g.root()) else { return out };
    // Each top-level container (artboard, page) is read on its own, in document order.
    for top in &root.children {
        let mut ids = Vec::new();
        collect(g, *top, pred, &mut ids, 0);
        let items: Vec<OrderItem> = ids
            .into_iter()
            .filter_map(|id| {
                let rect = *info.boxes.get(&id)?;
                Some(OrderItem { id, explicit: explicit(g.get(id)?), rect })
            })
            .collect();
        out.extend(order_items(&items, dir));
    }
    out
}

/// Nodes in reading order.
pub fn reading_order(model: &DocumentModel, info: &SceneInfo, dir: WritingDirection) -> Vec<NodeId> {
    let sources = interaction_sources(model);
    ordered(model, info, dir, &|n| is_content(n, &sources), &|n| n.a11y.reading_order)
}

/// Interactive nodes in keyboard focus order.
pub fn focus_order(model: &DocumentModel, info: &SceneInfo, dir: WritingDirection) -> Vec<NodeId> {
    let sources = interaction_sources(model);
    ordered(model, info, dir, &|n| is_interactive(n, &sources), &|n| n.a11y.focus_order)
}

/// Badges for an order overlay.
pub fn order_markers(model: &DocumentModel, info: &SceneInfo, kind: OrderKind, dir: WritingDirection) -> Vec<OrderMarker> {
    let ids = match kind {
        OrderKind::Reading => reading_order(model, info, dir),
        OrderKind::Focus => focus_order(model, info, dir),
    };
    ids.into_iter()
        .enumerate()
        .filter_map(|(i, node)| {
            let r = info.boxes.get(&node)?;
            let at = match dir {
                WritingDirection::Ltr => Point::new(r.x0, r.y0),
                WritingDirection::Rtl => Point::new(r.x1, r.y0),
            };
            Some(OrderMarker { node, index: i + 1, at })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, explicit: Option<u32>, x: f64, y: f64) -> OrderItem {
        OrderItem { id: NodeId(id), explicit, rect: Rect::new(x, y, x + 40.0, y + 20.0) }
    }

    fn ids(v: Vec<NodeId>) -> Vec<u64> {
        v.into_iter().map(|n| n.0).collect()
    }

    #[test]
    fn geometric_order_is_rows_then_columns() {
        let items = [item(1, None, 100.0, 0.0), item(2, None, 0.0, 5.0), item(3, None, 0.0, 100.0)];
        assert_eq!(ids(order_items(&items, WritingDirection::Ltr)), vec![2, 1, 3]);
        assert_eq!(ids(order_items(&items, WritingDirection::Rtl)), vec![1, 2, 3]);
    }

    #[test]
    fn explicit_values_come_first_and_ties_fall_back_to_position() {
        let items = [item(1, None, 0.0, 0.0), item(2, Some(2), 0.0, 50.0), item(3, Some(1), 0.0, 100.0), item(4, Some(2), 0.0, 20.0)];
        assert_eq!(ids(order_items(&items, WritingDirection::Ltr)), vec![3, 4, 2, 1]);
    }
}
