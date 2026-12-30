//! Glyph outlines and Convert to Outlines (Req 35.3).

use kurbo::{Affine, BezPath, PathEl, Point, Vec2};
use lamina_scene::lamina_geom::{Anchor, AnchorMode, SubPath};
use lamina_scene::Rgba;
use rustybuzz::ttf_parser::{self, GlyphId, Tag};

use crate::layout::{PlacedGlyph, TextLayout};
use crate::shape::VarSetting;
use crate::FontFace;

struct Builder(BezPath);

impl ttf_parser::OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to((f64::from(x1), f64::from(y1)), (f64::from(x), f64::from(y)));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.curve_to((f64::from(x1), f64::from(y1)), (f64::from(x2), f64::from(y2)), (f64::from(x), f64::from(y)));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

/// Outline of a glyph in font units (y up) with the variable axes of `var` applied.
pub fn glyph_outline(face: &FontFace, var: &VarSetting, glyph: u16) -> Option<BezPath> {
    let mut hb = face.parse()?;
    for (tag, v) in &var.axes {
        hb.set_variation(Tag::from_bytes(tag), *v);
    }
    let mut b = Builder(BezPath::new());
    hb.outline_glyph(GlyphId(glyph), &mut b)?;
    Some(b.0)
}

/// Affine mapping font units (y up) of `g` to layout space (y down).
pub fn glyph_transform(g: &PlacedGlyph) -> Affine {
    let upem = g.face.parse().map_or(1000.0, |f| f64::from(f.units_per_em()));
    let s = g.size / upem;
    Affine::translate((g.x, g.y)) * Affine::rotate(g.rotation) * Affine::scale_non_uniform(s, -s)
}

/// The glyph's outline placed in layout space.
pub fn placed_outline(g: &PlacedGlyph) -> Option<BezPath> {
    let mut p = glyph_outline(&g.face, &g.var, g.glyph_id)?;
    p.apply_affine(glyph_transform(g));
    Some(p)
}

/// Converts a `BezPath` to sub-paths with independent handles, so shapes are kept exactly.
pub fn bez_to_subpaths(path: &BezPath) -> Vec<SubPath> {
    let mut out: Vec<SubPath> = Vec::new();
    let mut cur: Option<SubPath> = None;
    let corner = |p: Point| Anchor { pos: p, mode: AnchorMode::Independent, handle_in: Vec2::ZERO, handle_out: Vec2::ZERO };
    let finish = |sp: SubPath, closed: bool, out: &mut Vec<SubPath>| {
        let mut sp = sp;
        sp.closed = closed;
        if closed && sp.anchors.len() > 1 {
            let (first, last) = (sp.anchors[0], sp.anchors[sp.anchors.len() - 1]);
            if first.pos == last.pos {
                sp.anchors[0].handle_in = last.handle_in;
                sp.anchors.pop();
            }
        }
        if sp.anchors.len() > 1 {
            out.push(sp);
        }
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if let Some(sp) = cur.take() {
                    finish(sp, false, &mut out);
                }
                cur = Some(SubPath::new(vec![corner(p)], false));
            }
            PathEl::LineTo(p) => {
                if let Some(sp) = cur.as_mut() {
                    sp.anchors.push(corner(p));
                }
            }
            PathEl::QuadTo(q, p) => {
                if let Some(sp) = cur.as_mut() {
                    let p0 = sp.anchors[sp.anchors.len() - 1].pos;
                    let c1 = p0 + (q - p0) * (2.0 / 3.0);
                    let c2 = p + (q - p) * (2.0 / 3.0);
                    cubic(sp, c1, c2, p);
                }
            }
            PathEl::CurveTo(c1, c2, p) => {
                if let Some(sp) = cur.as_mut() {
                    cubic(sp, c1, c2, p);
                }
            }
            PathEl::ClosePath => {
                if let Some(sp) = cur.take() {
                    finish(sp, true, &mut out);
                }
            }
        }
    }
    if let Some(sp) = cur.take() {
        finish(sp, false, &mut out);
    }
    out
}

fn cubic(sp: &mut SubPath, c1: Point, c2: Point, p: Point) {
    let n = sp.anchors.len();
    let p0 = sp.anchors[n - 1].pos;
    sp.anchors[n - 1].handle_out = c1 - p0;
    sp.anchors.push(Anchor { pos: p, mode: AnchorMode::Independent, handle_in: c2 - p, handle_out: Vec2::ZERO });
}

/// Outlines of every visible glyph of `layout`, grouped by fill colour in first-seen order.
/// Together the groups render the same as the live text.
pub fn layout_to_subpaths(layout: &TextLayout) -> Vec<(Rgba, Vec<SubPath>)> {
    let mut groups: Vec<(Rgba, Vec<SubPath>)> = Vec::new();
    for g in &layout.glyphs {
        let Some(p) = placed_outline(g) else { continue };
        let subs = bez_to_subpaths(&p);
        if subs.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(c, _)| *c == g.fill) {
            Some((_, v)) => v.extend(subs),
            None => groups.push((g.fill, subs)),
        }
    }
    groups
}
