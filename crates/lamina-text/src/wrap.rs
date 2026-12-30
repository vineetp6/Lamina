//! Text wrap (Req 37.5): exclusion contours and line boxes split into free intervals.
//!
//! A wrapping object gives an [`Exclusion`]: its bounding box or its flattened path, in the
//! coordinate space of the text frame, plus an offset. For each line box (a horizontal band)
//! [`free_intervals`] returns the parts of the column that stay free. [`layout_wrapped`] sets
//! a story line by line into those intervals. Text flows left to right through the intervals
//! of one band, so it runs down both sides of a wrapped object.
//!
//! A concave contour is treated as solid across its horizontal extent inside the band.

use std::collections::BTreeSet;

use kurbo::{Affine, PathEl, Point, Rect, Size};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::{ColumnSpec, NodeId, NodeKind, SceneGraph, TextContent, TextMode, WrapMode};

use crate::fonts::FontStore;
use crate::layout::{layout_text, FrameSpec, LineInfo, TextLayout};
use lamina_scene::{AutoSize, LineBreaker, VerticalAlign};

const EPS: f64 = 1e-6;
/// Tolerance when flattening curves, in document units.
const FLATTEN_TOLERANCE: f64 = 0.1;

/// An area text must keep clear of, in the coordinates of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Exclusion {
    /// Closed polygons.
    pub polygons: Vec<Vec<Point>>,
    /// Distance kept between the contour and the text.
    pub offset: f64,
}

impl Exclusion {
    pub fn from_rect(r: Rect, offset: f64) -> Self {
        Self { polygons: vec![vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]], offset }
    }

    /// Bounds of all polygons, grown by the offset.
    pub fn bounds(&self) -> Option<Rect> {
        let mut it = self.polygons.iter().flatten();
        let first = it.next()?;
        let r = it.fold(Rect::from_points(*first, *first), |r, p| r.union_pt(*p));
        Some(r.inflate(self.offset, self.offset))
    }

    fn map(&self, a: Affine) -> Self {
        Self { polygons: self.polygons.iter().map(|p| p.iter().map(|q| a * *q).collect()).collect(), offset: self.offset }
    }
}

/// Clips a polygon to the band `ya <= y <= yb` (Sutherland-Hodgman).
fn clip_band(poly: &[Point], ya: f64, yb: f64) -> Vec<Point> {
    fn clip(poly: &[Point], keep: impl Fn(Point) -> bool, cut: impl Fn(Point, Point) -> Point) -> Vec<Point> {
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            match (keep(a), keep(b)) {
                (true, true) => out.push(b),
                (true, false) => out.push(cut(a, b)),
                (false, true) => {
                    out.push(cut(a, b));
                    out.push(b);
                }
                (false, false) => {}
            }
        }
        out
    }
    let at = |y: f64| move |a: Point, b: Point| {
        let t = if (b.y - a.y).abs() < f64::EPSILON { 0.0 } else { (y - a.y) / (b.y - a.y) };
        Point::new(a.x + (b.x - a.x) * t, y)
    };
    let low = clip(poly, |p| p.y >= ya, at(ya));
    if low.is_empty() {
        return low;
    }
    clip(&low, |p| p.y <= yb, at(yb))
}

/// The horizontal extent blocked by `ex` inside the band `y0..y1`, if any.
fn blocked(ex: &Exclusion, y0: f64, y1: f64) -> Option<(f64, f64)> {
    let (ya, yb) = (y0 - ex.offset, y1 + ex.offset);
    let mut out: Option<(f64, f64)> = None;
    for poly in &ex.polygons {
        if poly.len() < 3 {
            continue;
        }
        let c = clip_band(poly, ya, yb);
        let (Some(first), true) = (c.first(), c.len() >= 2) else { continue };
        let (mut lo, mut hi, mut ylo, mut yhi) = (first.x, first.x, first.y, first.y);
        for p in &c {
            lo = lo.min(p.x);
            hi = hi.max(p.x);
            ylo = ylo.min(p.y);
            yhi = yhi.max(p.y);
        }
        // A polygon that only touches the band edge does not block it.
        if yhi - ylo <= EPS && yb - ya > EPS {
            continue;
        }
        let r = (lo - ex.offset, hi + ex.offset);
        out = Some(out.map_or(r, |o| (o.0.min(r.0), o.1.max(r.1))));
    }
    out
}

/// The parts of `x0..x1` that no exclusion blocks inside the band `y0..y1`, left to right.
/// Intervals narrower than `min_width` are dropped.
pub fn free_intervals(x0: f64, x1: f64, y0: f64, y1: f64, exclusions: &[Exclusion], min_width: f64) -> Vec<(f64, f64)> {
    let mut blocks: Vec<(f64, f64)> = exclusions.iter().filter_map(|e| blocked(e, y0, y1)).collect();
    blocks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut cur = x0;
    for (lo, hi) in blocks {
        if lo > cur {
            out.push((cur, lo.min(x1)));
        }
        cur = cur.max(hi);
        if cur >= x1 {
            break;
        }
    }
    if cur < x1 {
        out.push((cur, x1));
    }
    out.retain(|(a, b)| b - a >= min_width.max(EPS) && b > a);
    out
}

// ---- exclusions from the scene graph ------------------------------------------------------

fn local_bounds(g: &SceneGraph, id: NodeId, depth: usize) -> Option<Rect> {
    let n = g.get(id)?;
    let own = match &n.kind {
        NodeKind::VectorPath { subpaths, .. } => {
            let mut r: Option<Rect> = None;
            for sp in subpaths {
                let bb = kurbo::Shape::bounding_box(&to_bez_path(sp));
                r = Some(r.map_or(bb, |r| r.union(bb)));
            }
            r
        }
        NodeKind::Frame { size, .. } | NodeKind::Artboard { size } => Some(Rect::new(0.0, 0.0, size.width, size.height)),
        NodeKind::TextFrame { .. } => match n.text.as_ref().map(|t| &t.mode) {
            Some(TextMode::Area { size }) => Some(Rect::new(0.0, 0.0, size.width, size.height)),
            _ => None,
        },
        _ => None,
    };
    let mut r = own;
    if depth < 32 {
        for c in &n.children {
            let Some(cn) = g.get(*c) else { continue };
            if let Some(cb) = local_bounds(g, *c, depth + 1) {
                let cb = cn.transform.transform_rect_bbox(cb);
                r = Some(r.map_or(cb, |r| r.union(cb)));
            }
        }
    }
    r
}

/// The exclusion of `id` in world space, if the node wraps text.
pub fn world_exclusion(g: &SceneGraph, id: NodeId) -> Option<Exclusion> {
    let n = g.get(id)?;
    if !n.visible || n.text_wrap.mode == WrapMode::None {
        return None;
    }
    let world = g.world_transform(id);
    let offset = n.text_wrap.offset.max(0.0);
    match (n.text_wrap.mode, &n.kind) {
        (WrapMode::Contour, NodeKind::VectorPath { subpaths, .. }) => {
            let mut polygons = Vec::new();
            for sp in subpaths {
                let mut pts: Vec<Point> = Vec::new();
                kurbo::flatten(to_bez_path(sp).elements().iter().copied(), FLATTEN_TOLERANCE, |el| match el {
                    PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push(p),
                    _ => {}
                });
                pts.dedup();
                if pts.len() >= 3 {
                    polygons.push(pts);
                }
            }
            (!polygons.is_empty()).then(|| Exclusion { polygons, offset }.map(world))
        }
        _ => {
            let b = local_bounds(g, id, 0)?;
            Some(Exclusion::from_rect(b, offset).map(world))
        }
    }
}

/// Exclusions that apply to the frame `frame`, in the frame's own coordinates. Frames of the
/// same thread and the frame's ancestors never wrap it.
pub fn frame_exclusions(g: &SceneGraph, frame: NodeId, chain: &[NodeId]) -> Vec<Exclusion> {
    let to_local = g.world_transform(frame).inverse();
    if !to_local.as_coeffs().iter().all(|c| c.is_finite()) {
        return Vec::new();
    }
    let Some(own) = g.get(frame).and_then(|n| n.text.as_ref()).and_then(|t| match &t.mode {
        TextMode::Area { size } => Some(Rect::new(0.0, 0.0, size.width, size.height)),
        _ => None,
    }) else {
        return Vec::new();
    };
    g.iter()
        .filter(|n| n.text_wrap.mode != WrapMode::None && !chain.contains(&n.id) && !g.is_ancestor_or_self(n.id, frame) && !g.is_ancestor_or_self(frame, n.id))
        .filter_map(|n| world_exclusion(g, n.id))
        .map(|e| e.map(to_local))
        .filter(|e| e.bounds().is_some_and(|b| b.intersect(own).area() > 0.0 || rect_touches(b, own)))
        .collect()
}

fn rect_touches(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

// ---- wrapped layout ----------------------------------------------------------------------

fn slice_content(c: &TextContent, from: usize, to: usize, width: f64) -> TextContent {
    let mut s = c.clone();
    s.text = c.text[from..to].to_string();
    s.runs = c
        .runs
        .iter()
        .filter(|r| r.end > from && r.start < to)
        .map(|r| lamina_scene::StyleRun { start: r.start.max(from) - from, end: r.end.min(to) - from, patch: r.patch.clone() })
        .collect();
    s.mode = TextMode::Area { size: Size::new(width, 1.0e6) };
    s.paragraph.drop_cap = None;
    if s.paragraph.breaker == LineBreaker::Auto {
        s.paragraph.breaker = LineBreaker::Greedy;
    }
    s.vertical_align = VerticalAlign::Top;
    s.para_styles.clear();
    s.char_styles.clear();
    s.notes.clear();
    s
}

fn is_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{b}' | '\u{c}' | '\u{85}')
}

fn break_len(text: &str, at: usize) -> usize {
    if text[at..].starts_with("\r\n") {
        2
    } else {
        text[at..].chars().next().map_or(0, char::len_utf8)
    }
}

/// Lays out `content` in an area frame of `size` whose column rectangles are cut by
/// `exclusions` (frame coordinates). Each line is set in the free intervals of its band.
pub fn layout_wrapped(store: &FontStore, content: &TextContent, columns: ColumnSpec, size: Size, exclusions: &[Exclusion]) -> TextLayout {
    let text = content.text.as_str();
    let ncols = columns.count.max(1) as usize;
    let gutter = columns.gutter.max(0.0);
    let col_w = ((size.width - gutter * (ncols as f64 - 1.0)) / ncols as f64).max(0.0);
    let min_w = content.base.size.max(1.0).min(col_w.max(EPS));
    let spec = FrameSpec { columns: ColumnSpec::default(), auto_size: AutoSize::Fixed };

    let mut glyphs = Vec::new();
    let mut lines: Vec<LineInfo> = Vec::new();
    let mut missing: BTreeSet<String> = BTreeSet::new();
    let (mut offset, mut col, mut y, mut para) = (0usize, 0usize, 0.0f64, 0usize);
    let mut est_h = content.base.size * 1.25;
    let mut overset = false;
    let mut used = 0.0f64;

    while offset < text.len() {
        let col_x = col as f64 * (col_w + gutter);
        // Height of this band: grow it until the laid out line fits its own band.
        let mut h = est_h;
        let mut ivs = free_intervals(col_x, col_x + col_w, y, y + h, exclusions, min_w);
        for _ in 0..3 {
            let Some(&(a, b)) = ivs.first() else { break };
            let mut sample_end = text[offset..].find(is_break).map_or(text.len(), |i| offset + i).min(offset + 256);
            while !text.is_char_boundary(sample_end) {
                sample_end += 1;
            }
            let lay = layout_text(store, &slice_content(content, offset, sample_end, b - a), &spec);
            let lh = lay.lines.first().map_or(h, |l| l.height);
            if lh <= h + EPS {
                h = h.max(lh);
                break;
            }
            h = lh;
            ivs = free_intervals(col_x, col_x + col_w, y, y + h, exclusions, min_w);
        }
        est_h = h;

        if y + h > size.height + EPS {
            if col + 1 < ncols {
                col += 1;
                y = 0.0;
                continue;
            }
            overset = true;
            break;
        }
        if ivs.is_empty() {
            // Fully blocked band: move down.
            y += h.max(1.0);
            continue;
        }

        let mut band_h = h;
        let mut progressed = false;
        for (a, b) in ivs {
            if offset >= text.len() {
                break;
            }
            let par_end = text[offset..].find(is_break).map_or(text.len(), |i| offset + i);
            let mut limit = (((b - a) / (content.base.size.max(1.0) * 0.2)) as usize).saturating_add(64);
            let (lay, end) = loop {
                let mut end = par_end.min(offset + limit);
                while !text.is_char_boundary(end) {
                    end += 1;
                }
                let lay = layout_text(store, &slice_content(content, offset, end, b - a), &spec);
                let consumed_all = lay.lines.first().is_some_and(|l| l.end >= end - offset);
                if end == par_end || !consumed_all {
                    break (lay, end);
                }
                limit = limit.saturating_mul(2);
            };
            let Some(first) = lay.lines.first().cloned() else { break };
            band_h = band_h.max(first.height);
            missing.extend(lay.missing_fonts.iter().cloned());
            let li = lines.len();
            for mut g in lay.glyphs.into_iter().filter(|g| g.line == 0) {
                g.x += a;
                g.y += y;
                g.cluster += offset;
                g.line = li;
                glyphs.push(g);
            }
            let seg_end = offset + first.end.min(end - offset);
            let mut consumed = first.end.min(end - offset);
            let at_par_end = end == par_end && offset + consumed >= par_end;
            lines.push(LineInfo {
                start: offset + first.start,
                end: seg_end,
                column: col,
                baseline: y + first.baseline,
                x: a + first.x,
                width: first.width,
                paragraph: para,
                top: y,
                height: first.height,
                visible: true,
            });
            if at_par_end {
                consumed = par_end - offset + if par_end < text.len() { break_len(text, par_end) } else { 0 };
                para += 1;
            } else if consumed == 0 {
                consumed = text[offset..].chars().next().map_or(1, char::len_utf8);
            }
            offset += consumed;
            progressed = true;
            used = used.max(y + first.height);
            if at_par_end {
                y += content.paragraph.space_after;
                break;
            }
        }
        y += band_h;
        if !progressed {
            y += 1.0;
        }
    }

    if overset && offset < text.len() {
        lines.push(LineInfo { start: offset, end: text.len(), column: col, baseline: y, x: 0.0, width: 0.0, paragraph: para, top: y, height: 0.0, visible: false });
    }
    TextLayout { glyphs, lines, size: Size::new(size.width, used), overset, missing_fonts: missing.into_iter().collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::global_fonts;

    fn rect_ex(x0: f64, y0: f64, x1: f64, y1: f64, off: f64) -> Exclusion {
        Exclusion::from_rect(Rect::new(x0, y0, x1, y1), off)
    }

    #[test]
    fn bounding_box_splits_a_line_into_two_intervals() {
        let ex = [rect_ex(40.0, 0.0, 60.0, 100.0, 0.0)];
        let iv = free_intervals(0.0, 100.0, 10.0, 20.0, &ex, 1.0);
        assert_eq!(iv, vec![(0.0, 40.0), (60.0, 100.0)]);
        assert_eq!(free_intervals(0.0, 100.0, 150.0, 160.0, &ex, 1.0), vec![(0.0, 100.0)], "band below the object is free");
        assert_eq!(free_intervals(0.0, 100.0, 100.0, 110.0, &ex, 1.0), vec![(0.0, 100.0)], "touching edge does not block");
    }

    #[test]
    fn offset_grows_the_blocked_area() {
        let ex = [rect_ex(40.0, 40.0, 60.0, 60.0, 5.0)];
        assert_eq!(free_intervals(0.0, 100.0, 50.0, 55.0, &ex, 1.0), vec![(0.0, 35.0), (65.0, 100.0)]);
        assert_eq!(free_intervals(0.0, 100.0, 33.0, 36.0, &ex, 1.0), vec![(0.0, 35.0), (65.0, 100.0)], "offset also grows vertically");
    }

    #[test]
    fn contour_follows_a_triangle() {
        let tri = Exclusion { polygons: vec![vec![Point::new(50.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)]], offset: 0.0 };
        let top = free_intervals(0.0, 100.0, 0.0, 10.0, std::slice::from_ref(&tri), 1.0);
        let bottom = free_intervals(0.0, 100.0, 90.0, 100.0, std::slice::from_ref(&tri), 1.0);
        assert!(top[0].1 > 40.0 && top[0].1 < 50.0, "narrow tip blocks little: {top:?}");
        assert!(bottom.is_empty() || bottom[0].1 - bottom[0].0 < 10.0, "wide base blocks nearly all: {bottom:?}");
    }

    #[test]
    fn wrapped_text_avoids_the_exclusion() {
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
        let mut c = TextContent::new(text, TextMode::Area { size: Size::new(200.0, 400.0) });
        c.base.size = 14.0;
        let ex = [rect_ex(80.0, 0.0, 120.0, 60.0, 4.0)];
        let l = layout_wrapped(global_fonts(), &c, ColumnSpec::default(), Size::new(200.0, 400.0), &ex);
        assert!(!l.overset);
        assert!(!l.glyphs.is_empty());
        for g in &l.glyphs {
            let (top, bottom) = (g.y - g.size, g.y + g.size * 0.3);
            if bottom > 0.0 && top < 60.0 {
                let right = g.x + g.advance;
                assert!(right <= 76.5 || g.x >= 123.5, "glyph at x={} y={} overlaps the exclusion", g.x, g.y);
            }
        }
        // All text is placed exactly once, in order.
        let mut clusters: Vec<usize> = l.glyphs.iter().map(|g| g.cluster).collect();
        let sorted = {
            let mut s = clusters.clone();
            s.sort_unstable();
            s
        };
        clusters.dedup();
        assert_eq!(clusters, sorted.iter().copied().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>());
        assert!(l.lines.iter().any(|l| l.top < 60.0 && l.x >= 123.5), "text continues right of the object");
    }

    #[test]
    fn wrapped_layout_reports_overset() {
        let c = TextContent::new("word ".repeat(200), TextMode::Area { size: Size::new(100.0, 50.0) });
        let l = layout_wrapped(global_fonts(), &c, ColumnSpec::default(), Size::new(100.0, 50.0), &[]);
        assert!(l.overset);
        assert!(l.lines.last().is_some_and(|l| !l.visible));
    }
}
