//! CSS Flexbox and Grid from an auto-layout frame (Req 54.4).
//!
//! A horizontal or vertical frame becomes a flex container, a grid frame becomes a grid
//! container. A child's sizing becomes `flex` (grow, shrink and basis), `min-*`, `max-*`,
//! `align-self`, or the grid placement properties.

use lamina_scene::{
    AbsolutePin, AutoLayout, AxisSizing, DocumentModel, LayoutAlign, LayoutDirection, LayoutItem, NodeId, NodeKind, Padding, Sizing,
    Track,
};

use crate::css::{class_name, px, render_css, Decl};
use crate::geom::Resolved;

fn padding_value(p: Padding) -> String {
    if p.top == p.bottom && p.left == p.right {
        if p.top == p.left {
            px(p.top)
        } else {
            format!("{} {}", px(p.top), px(p.left))
        }
    } else {
        format!("{} {} {} {}", px(p.top), px(p.right), px(p.bottom), px(p.left))
    }
}

fn gap_value(l: &AutoLayout) -> Option<String> {
    let (row, col) = (l.row_gap(), l.column_gap());
    let (row_used, col_used) = match l.direction {
        LayoutDirection::Horizontal => (l.wrap, true),
        LayoutDirection::Vertical => (true, l.wrap),
        LayoutDirection::Grid => (true, true),
    };
    match (row_used, col_used) {
        (true, true) if row == col => Some(px(row)),
        (true, true) => Some(format!("{} {}", px(row), px(col))),
        (true, false) => Some(px(row)),
        (false, true) => Some(px(col)),
        (false, false) => None,
    }
}

fn track(t: &Track) -> String {
    match t {
        Track::Fixed(v) => px(*v),
        Track::Fr(f) => format!("{}fr", crate::tokens_view::num(*f)),
        Track::Auto => "auto".into(),
    }
}

/// `grid-template-*` value. Equal tracks fold into `repeat()`.
pub fn tracks_value(tracks: &[Track]) -> Option<String> {
    let first = tracks.first()?;
    if tracks.len() > 1 && tracks.iter().all(|t| t == first) {
        return Some(format!("repeat({}, {})", tracks.len(), track(first)));
    }
    Some(tracks.iter().map(track).collect::<Vec<_>>().join(" "))
}

fn flex_align(a: LayoutAlign) -> &'static str {
    match a {
        LayoutAlign::Start => "flex-start",
        LayoutAlign::Center => "center",
        LayoutAlign::End => "flex-end",
    }
}

fn grid_align(a: LayoutAlign) -> &'static str {
    match a {
        LayoutAlign::Start => "start",
        LayoutAlign::Center => "center",
        LayoutAlign::End => "end",
    }
}

/// Declarations of the container itself: display, direction, wrap, gap, padding, alignment and
/// grid tracks.
pub fn container_decls(l: &AutoLayout) -> Vec<Decl> {
    let mut d = Vec::new();
    match l.direction {
        LayoutDirection::Horizontal | LayoutDirection::Vertical => {
            d.push(Decl::new("display", "flex"));
            d.push(Decl::new("flex-direction", if l.direction == LayoutDirection::Vertical { "column" } else { "row" }));
            if l.wrap {
                d.push(Decl::new("flex-wrap", "wrap"));
            }
        }
        LayoutDirection::Grid => {
            d.push(Decl::new("display", "grid"));
            if let Some(c) = tracks_value(&l.columns) {
                d.push(Decl::new("grid-template-columns", c));
            }
            if let Some(r) = tracks_value(&l.rows) {
                d.push(Decl::new("grid-template-rows", r));
            }
        }
    }
    if let Some(g) = gap_value(l) {
        d.push(Decl::new("gap", g));
    }
    let pad = l.pad();
    if pad != Padding::default() {
        d.push(Decl::new("padding", padding_value(pad)));
    }
    if l.direction == LayoutDirection::Grid {
        d.push(Decl::new("justify-items", grid_align(l.main_align)));
        d.push(Decl::new("align-items", grid_align(l.cross_align)));
        if l.space_between {
            d.push(Decl::new("justify-content", "space-between"));
        }
    } else {
        let justify = if l.space_between { "space-between" } else { flex_align(l.main_align) };
        d.push(Decl::new("justify-content", justify));
        d.push(Decl::new("align-items", flex_align(l.cross_align)));
    }
    d
}

fn limits(a: &AxisSizing, min_prop: &str, max_prop: &str, d: &mut Vec<Decl>) {
    if a.min > 0.0 {
        d.push(Decl::new(min_prop, px(a.min)));
    }
    if let Some(max) = a.max {
        d.push(Decl::new(max_prop, px(max)));
    }
}

fn placement(start: usize, span: usize) -> String {
    if span > 1 {
        format!("{} / span {span}", start + 1)
    } else {
        format!("{}", start + 1)
    }
}

/// Declarations of a child that takes part in the flow of its parent.
pub fn child_decls(l: &AutoLayout, item: &LayoutItem) -> Vec<Decl> {
    let mut d = Vec::new();
    match l.direction {
        LayoutDirection::Horizontal | LayoutDirection::Vertical => {
            let horizontal = l.direction == LayoutDirection::Horizontal;
            let (main, cross) = if horizontal { (&item.width, &item.height) } else { (&item.height, &item.width) };
            let (main_min, main_max, cross_prop, cross_min, cross_max) = if horizontal {
                ("min-width", "max-width", "height", "min-height", "max-height")
            } else {
                ("min-height", "max-height", "width", "min-width", "max-width")
            };
            d.push(Decl::new(
                "flex",
                match main.mode {
                    Sizing::Fixed(v) => format!("0 0 {}", px(v)),
                    Sizing::Hug => "0 0 auto".into(),
                    Sizing::Fill => "1 1 0%".into(),
                },
            ));
            limits(main, main_min, main_max, &mut d);
            match cross.mode {
                Sizing::Fixed(v) => d.push(Decl::new(cross_prop, px(v))),
                Sizing::Fill => d.push(Decl::new("align-self", "stretch")),
                Sizing::Hug => {}
            }
            limits(cross, cross_min, cross_max, &mut d);
        }
        LayoutDirection::Grid => {
            d.push(Decl::new("grid-column", placement(item.column, item.column_span)));
            d.push(Decl::new("grid-row", placement(item.row, item.row_span)));
            for (axis, size, self_prop, min_prop, max_prop) in [
                (&item.width, "width", "justify-self", "min-width", "max-width"),
                (&item.height, "height", "align-self", "min-height", "max-height"),
            ] {
                match axis.mode {
                    Sizing::Fixed(v) => d.push(Decl::new(size, px(v))),
                    Sizing::Fill => d.push(Decl::new(self_prop, "stretch")),
                    Sizing::Hug => d.push(Decl::new(self_prop, "start")),
                }
                limits(axis, min_prop, max_prop, &mut d);
            }
        }
    }
    if item.z_index != 0 {
        d.push(Decl::new("z-index", item.z_index.to_string()));
    }
    d
}

/// Declarations of a child taken out of the flow.
pub fn absolute_decls(pin: &AbsolutePin) -> Vec<Decl> {
    [("left", pin.left), ("right", pin.right), ("top", pin.top), ("bottom", pin.bottom)]
        .into_iter()
        .filter_map(|(p, v)| v.map(|v| Decl::new(p, px(v))))
        .collect()
}

/// The container rule and one rule per child for an auto-layout frame. `None` for anything else.
pub fn layout_snippet(_model: &DocumentModel, resolved: &Resolved, id: NodeId) -> Option<String> {
    let g = &resolved.graph;
    let node = g.get(id)?;
    let NodeKind::Frame { layout: Some(l), .. } = &node.kind else { return None };
    let title = if l.direction == LayoutDirection::Grid { "Grid" } else { "Flexbox" };
    let container: Vec<Decl> = container_decls(l);
    let mut out = format!("/* CSS {title} */\n{}", render_css(&class_name(&node.name), &container));
    let mut used: Vec<String> = vec![class_name(&node.name)];
    for c in &node.children {
        let Some(child) = g.get(*c).filter(|c| c.visible) else { continue };
        let decls = match child.layout_item.absolute {
            Some(pin) => {
                let mut d = vec![Decl::new("position", "absolute")];
                d.extend(absolute_decls(&pin));
                d
            }
            None => child_decls(l, &child.layout_item),
        };
        if decls.is_empty() {
            continue;
        }
        let base = class_name(&child.name);
        let mut name = base.clone();
        let mut n = 2;
        while used.contains(&name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        used.push(name.clone());
        out.push_str("\n\n");
        out.push_str(&render_css(&name, &decls));
    }
    Some(out)
}
