//! Paragraph layout: bidi, line breaking, justification, optical margins, drop caps, columns,
//! vertical alignment, auto-size, point text, area text and type on a path
//! (Req 35.1-35.3, 36.3, 36.6).
//!
//! Coordinates are y-down. The origin of a frame is its top-left corner, except for point text
//! (origin is the first baseline start, aligned by the paragraph alignment) and path text
//! (distance is measured along the path).

use std::collections::BTreeSet;
use std::sync::Arc;

use kurbo::{BezPath, PathEl, Point, Size};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::{
    AutoSize, ColumnSpec, DropCap, LineBreaker, Rgba, TextAlign, TextContent, TextDirection, TextMode, TextStyle,
    VerticalAlign,
};
use unicode_bidi::{BidiInfo, Level};

use crate::fonts::{FontFace, FontStore};
use crate::linebreak::{self, BreakNode, LineEnd, Measure};
use crate::shape::{assign_fonts, resolve_segments, shape_run, ShapedGlyph, ShapedRun, VarSetting};

/// Frame properties that live on the `TextFrame` node rather than in the content.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct FrameSpec {
    pub columns: ColumnSpec,
    pub auto_size: AutoSize,
}

/// A glyph positioned in layout space (y down).
#[derive(Clone, Debug)]
pub struct PlacedGlyph {
    pub glyph_id: u16,
    pub face: Arc<FontFace>,
    pub var: Arc<VarSetting>,
    pub size: f64,
    /// Baseline origin of the glyph.
    pub x: f64,
    pub y: f64,
    /// Rotation in radians (non-zero only for path text).
    pub rotation: f64,
    pub advance: f64,
    /// Byte offset in the story text of this glyph's cluster.
    pub cluster: usize,
    pub fill: Rgba,
    pub line: usize,
    pub rtl: bool,
}

/// One laid-out line.
#[derive(Clone, Debug, PartialEq)]
pub struct LineInfo {
    /// Byte range of the story text on this line.
    pub start: usize,
    pub end: usize,
    pub column: usize,
    pub baseline: f64,
    /// Left edge and width of the line's content.
    pub x: f64,
    pub width: f64,
    pub paragraph: usize,
    /// Top edge and height of the line box in the frame.
    pub top: f64,
    pub height: f64,
    /// Lines past the end of the last column are not visible (overset).
    pub visible: bool,
}

/// Result of laying out one story in one frame.
#[derive(Clone, Debug)]
pub struct TextLayout {
    /// Glyphs of visible lines.
    pub glyphs: Vec<PlacedGlyph>,
    pub lines: Vec<LineInfo>,
    /// Size of the text content. For auto-sized frames this is the new frame size.
    pub size: Size,
    /// Text remains after the last column (Req 35.4).
    pub overset: bool,
    /// Families that were not found and replaced by the fallback (Preflight flag, Req 36.7).
    pub missing_fonts: Vec<String>,
}

impl TextLayout {
    /// Number of distinct glyph clusters on visible lines.
    pub fn cluster_count(&self) -> usize {
        self.glyphs.iter().map(|g| g.cluster).collect::<BTreeSet<_>>().len()
    }
}

#[derive(Clone)]
struct Item {
    run: usize,
    glyph: ShapedGlyph,
    synthetic: bool,
    ch: Option<char>,
}

struct BuiltLine {
    start: usize,
    end: usize,
    items: Vec<Item>,
    width: f64,
    ascent: f64,
    descent: f64,
    gap: f64,
    last: bool,
}

struct DropCapOut {
    runs: Vec<usize>,
    width: f64,
    size: f64,
    height_lines: usize,
}

struct ParaBuilt {
    lines: Vec<BuiltLine>,
    rtl: bool,
    indent: f64,
    dropcap: Option<DropCapOut>,
    space_w: f64,
}

const EPS: f64 = 1e-6;

pub(crate) fn terminator_len(s: &str) -> usize {
    let mut n = s.len();
    while let Some(c) = s[..n].chars().next_back() {
        if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{b}' | '\u{c}' | '\u{85}') {
            n -= c.len_utf8();
        } else {
            break;
        }
    }
    s.len() - n
}

pub(crate) fn paragraph_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, op) in unicode_linebreak::linebreaks(text) {
        if op == unicode_linebreak::BreakOpportunity::Mandatory && i < text.len() {
            out.push((start, i));
            start = i;
        }
    }
    out.push((start, text.len()));
    out
}

fn face_metrics(face: &FontFace, size: f64) -> (f64, f64, f64) {
    match face.parse() {
        Some(f) => {
            let s = size / f64::from(f.units_per_em());
            (f64::from(f.ascender()) * s, f64::from(f.descender()) * s, f64::from(f.line_gap()) * s)
        }
        None => (size * 0.8, -size * 0.2, 0.0),
    }
}

fn reorder<T>(items: &mut [(u8, T)]) {
    let max = items.iter().map(|x| x.0).max();
    let min_odd = items.iter().map(|x| x.0).filter(|l| l % 2 == 1).min();
    if let (Some(max), Some(min_odd)) = (max, min_odd) {
        for lvl in (min_odd..=max).rev() {
            let mut i = 0;
            while i < items.len() {
                if items[i].0 >= lvl {
                    let mut j = i;
                    while j < items.len() && items[j].0 >= lvl {
                        j += 1;
                    }
                    items[i..j].reverse();
                    i = j;
                } else {
                    i += 1;
                }
            }
        }
    }
}

/// Fraction of a glyph's advance that may hang over the margin (optical margin alignment).
fn protrusion(c: char, left: bool) -> f64 {
    match c {
        '.' | ',' | '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' if !left => 1.0,
        '\'' | '"' | '\u{2019}' | '\u{201d}' | '\u{bb}' if !left => 0.8,
        '\'' | '"' | '\u{2018}' | '\u{201c}' | '\u{ab}' if left => 0.8,
        '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' if left => 0.5,
        'A' | 'V' | 'W' | 'Y' | 'T' | 'O' | 'C' | 'Q' | 'G' => 0.07,
        _ => 0.0,
    }
}

struct Ctx<'a> {
    store: &'a FontStore,
    text: &'a str,
    runs: Vec<ShapedRun>,
    missing: BTreeSet<String>,
}

impl Ctx<'_> {
    fn shape_piece(&mut self, s: usize, e: usize, level: u8, face: &Arc<FontFace>, style: &Arc<TextStyle>, subst: bool) -> Option<usize> {
        if subst {
            self.missing.insert(style.family.clone());
        }
        let run = shape_run(self.text, s, e, level, face, style, subst)?;
        self.runs.push(run);
        Some(self.runs.len() - 1)
    }

    /// Shapes `text[ps..pe]` into runs in logical order, returning their indices.
    fn shape_range(&mut self, (ps, pe): (usize, usize), (levels, lbase): (&[Level], usize), segs: &[crate::shape::Segment], forced_size: Option<f64>) -> Vec<usize> {
        let mut out = Vec::new();
        for seg in segs {
            let (s, e) = (seg.start.max(ps), seg.end.min(pe));
            if s >= e {
                continue;
            }
            let mut style = seg.style.clone();
            if let Some(sz) = forced_size {
                style.size = sz;
            }
            let style = Arc::new(style);
            for (ps2, pe2, face, subst) in assign_fonts(self.store, self.text, s, e, &style) {
                // Split further wherever the bidi level changes.
                let mut run_start = ps2;
                let mut cur = levels[ps2 - lbase].number();
                for (off, c) in self.text[ps2..pe2].char_indices() {
                    let at = ps2 + off;
                    let lv = levels[at - lbase].number();
                    if lv != cur {
                        out.extend(self.shape_piece(run_start, at, cur, &face, &style, subst));
                        run_start = at;
                        cur = lv;
                    }
                    let _ = c;
                }
                out.extend(self.shape_piece(run_start, pe2, cur, &face, &style, subst));
            }
        }
        out
    }

    fn glyph_of(&mut self, text: &str, template_run: usize) -> Option<ShapedGlyph> {
        let t = &self.runs[template_run];
        let (face, style) = (t.face.clone(), t.style.clone());
        let r = shape_run(text, 0, text.len(), 0, &face, &style, false)?;
        r.glyphs.first().copied()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_paragraph(
    ctx: &mut Ctx<'_>,
    content: &TextContent,
    segs: &[crate::shape::Segment],
    (ps0, pe): (usize, usize),
    first: bool,
    wrap: f64,
    base_leading: Option<f64>,
) -> ParaBuilt {
    let text = ctx.text;
    let para = &content.paragraph;
    let mut ps = ps0;
    let mut dropcap_runs = Vec::new();
    let mut dc_width = 0.0;
    let mut dc_size = 0.0;
    let mut dc_lines = 0usize;
    let mut indent = 0.0;

    // Bidi levels for the whole paragraph (including the drop cap characters).
    let forced = match para.direction {
        TextDirection::Auto => None,
        TextDirection::Ltr => Some(Level::ltr()),
        TextDirection::Rtl => Some(Level::rtl()),
    };
    let ptext = &text[ps0..pe];
    let (levels, para_level): (Vec<Level>, Level) = if ptext.is_empty() {
        (Vec::new(), forced.unwrap_or_else(Level::ltr))
    } else {
        let info = BidiInfo::new(ptext, forced);
        let lvl = info.paragraphs.first().map_or_else(Level::ltr, |p| p.level);
        (info.levels, lvl)
    };
    let rtl = para_level.is_rtl();

    if let (true, Some(DropCap { lines, chars }), false) = (first, para.drop_cap, ptext.is_empty()) {
        let n: usize = ptext.chars().take(usize::from(chars.max(1))).map(char::len_utf8).sum();
        if lines >= 2 && n > 0 {
            let seg0 = segs.iter().find(|s| s.end > ps0).unwrap_or(&segs[0]);
            let base_style = &seg0.style;
            let primary = ctx.store.resolve(&base_style.family, 400, false);
            let (asc, desc, gap) = face_metrics(&primary.face, base_style.size);
            let lh = base_leading.unwrap_or(asc - desc + gap);
            let cap_em = primary
                .face
                .parse()
                .map(|f| f.capital_height().map_or(f64::from(f.ascender()) * 0.8, f64::from) / f64::from(f.units_per_em()))
                .unwrap_or(0.7)
                .max(0.1);
            dc_size = (f64::from(lines - 1) * lh + cap_em * base_style.size) / cap_em;
            let ids = ctx.shape_range((ps0, ps0 + n), (&levels, ps0), segs, Some(dc_size));
            dc_width = ids.iter().map(|&i| ctx.runs[i].glyphs.iter().map(|g| g.advance).sum::<f64>()).sum();
            dropcap_runs = ids;
            dc_lines = usize::from(lines);
            indent = dc_width + base_style.size * 0.1;
            ps += n;
        }
    }

    let run_ids = ctx.shape_range((ps, pe), (&levels, ps0), segs, None);
    let body_len = pe - ps;

    // Cluster tables relative to `ps`.
    let mut cum = vec![0.0f64; body_len + 1];
    let mut spaces = vec![0u32; body_len + 1];
    let mut starts: BTreeSet<usize> = BTreeSet::new();
    {
        let mut w_at = vec![0.0f64; body_len + 1];
        for &r in &run_ids {
            for g in &ctx.runs[r].glyphs {
                let rel = g.cluster - ps;
                w_at[rel] += g.advance;
                starts.insert(rel);
            }
        }
        let mut sp_at = vec![0u32; body_len + 1];
        for (i, ch) in text[ps..pe].char_indices() {
            if ch == ' ' {
                sp_at[i] = 1;
            }
        }
        for b in 0..body_len {
            cum[b + 1] = cum[b] + w_at[b];
            spaces[b + 1] = spaces[b] + sp_at[b];
        }
    }
    let cluster_vec: Vec<usize> = starts.iter().copied().collect();

    let (space_w, hyphen_w) = match run_ids.first() {
        Some(&r) => (
            ctx.glyph_of(" ", r).map_or(0.25 * ctx.runs[r].style.size, |g| g.advance),
            ctx.glyph_of("-", r).map_or(0.3 * ctx.runs[r].style.size, |g| g.advance),
        ),
        None => (4.0, 4.0),
    };

    let lang = content.base.language.clone();
    let body = &text[ps..pe];
    let nodes: Vec<BreakNode> = linebreak::candidates(body, para.hyphenate, lang.as_deref())
        .into_iter()
        .filter(|(p, _)| *p > 0 && *p < body_len && starts.contains(p))
        .map(|(pos, hyphen)| BreakNode { pos, trim: linebreak::trim_end(body, pos), hyphen })
        .collect();
    let measure = Measure { len: body_len, cum: &cum, spaces: &spaces, nodes, clusters: &cluster_vec, space_w, hyphen_w };

    let line_width = move |i: usize| if i < dc_lines { wrap - indent } else { wrap };
    let ends: Vec<LineEnd> = if wrap.is_finite() {
        let kp = match para.breaker {
            LineBreaker::KnuthPlass => true,
            LineBreaker::Greedy => false,
            LineBreaker::Auto => para.align == TextAlign::Justify,
        };
        if kp {
            linebreak::knuth_plass(&measure, body, &line_width)
        } else {
            linebreak::greedy(&measure, body, &line_width)
        }
    } else {
        Vec::new()
    };

    // Build lines.
    let mut lines = Vec::new();
    let mut start = 0usize;
    let n_lines = ends.len() + 1;
    for li in 0..n_lines {
        let (end, hyphen) = match ends.get(li) {
            Some(e) => (e.pos, e.hyphen),
            None => (body_len, false),
        };
        let content_end = linebreak::trim_end(body, end);
        let (a, b) = (ps + start, ps + content_end);
        let mut pieces: Vec<(u8, Vec<Item>, usize)> = Vec::new();
        for &r in &run_ids {
            let run = &ctx.runs[r];
            let items: Vec<Item> = run
                .glyphs
                .iter()
                .filter(|g| g.cluster >= a && g.cluster < b)
                .map(|g| Item { run: r, glyph: *g, synthetic: false, ch: text[g.cluster..].chars().next() })
                .collect();
            if !items.is_empty() {
                pieces.push((run.level, items, r));
            }
        }
        if hyphen {
            if let Some((lvl, _, r)) = pieces.last().map(|p| (p.0, (), p.2)) {
                if let Some(mut g) = ctx.glyph_of("-", r) {
                    g.cluster = b;
                    if let Some(last) = pieces.last_mut() {
                        last.1.push(Item { run: r, glyph: g, synthetic: true, ch: None });
                    }
                    let _ = lvl;
                }
            }
        }
        // Metrics from the runs on this line; an empty line uses the paragraph's first style.
        let (mut asc, mut desc, mut gap) = (f64::MIN, f64::MAX, 0.0f64);
        let mut any = false;
        for (_, _, r) in &pieces {
            let run = &ctx.runs[*r];
            let (a, d, g) = face_metrics(&run.face, run.style.size);
            asc = asc.max(a);
            desc = desc.min(d);
            gap = gap.max(g);
            any = true;
        }
        if !any {
            let seg = segs.iter().find(|s| s.end > a).unwrap_or(&segs[0]);
            let f = ctx.store.resolve(&seg.style.family, 400, false).face;
            (asc, desc, gap) = face_metrics(&f, seg.style.size);
        }
        let mut ordered: Vec<(u8, Vec<Item>)> = pieces.into_iter().map(|(l, i, _)| (l, i)).collect();
        reorder(&mut ordered);
        let items: Vec<Item> = ordered.into_iter().flat_map(|(_, i)| i).collect();
        let width = items.iter().map(|i| i.glyph.advance).sum();
        lines.push(BuiltLine { start: ps + start, end: ps + end, items, width, ascent: asc, descent: desc, gap, last: li + 1 == n_lines });
        start = end;
    }

    let dropcap = (!dropcap_runs.is_empty()).then_some(DropCapOut { runs: dropcap_runs, width: dc_width, size: dc_size, height_lines: dc_lines });
    ParaBuilt { lines, rtl, indent: if dc_lines > 0 { indent } else { 0.0 }, dropcap, space_w }
}

fn placed(ctx: &Ctx<'_>, it: &Item, x: f64, y: f64, line: usize, rtl: bool) -> PlacedGlyph {
    let run = &ctx.runs[it.run];
    PlacedGlyph {
        glyph_id: it.glyph.id,
        face: run.face.clone(),
        var: run.var.clone(),
        size: run.style.size,
        x: x + it.glyph.x_offset,
        y: y - it.glyph.y_offset,
        rotation: 0.0,
        advance: it.glyph.advance,
        cluster: it.glyph.cluster,
        fill: run.style.fill,
        line,
        rtl,
    }
}

struct FlowLine {
    para: usize,
    idx_in_para: usize,
    column: usize,
    top: f64,
    height: f64,
    visible: bool,
}

/// Lays out `content` in a frame described by `frame`.
pub fn layout_text(store: &FontStore, content: &TextContent, frame: &FrameSpec) -> TextLayout {
    let on_path = matches!(content.mode, TextMode::OnPath { .. });
    let text_owned: String = if on_path {
        content
            .text
            .chars()
            .map(|c| if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') { " ".repeat(c.len_utf8()) } else { c.to_string() })
            .collect()
    } else {
        content.text.clone()
    };
    let text = text_owned.as_str();
    let segs = resolve_segments(text, &content.base, &content.runs);
    let mut ctx = Ctx { store, text, runs: Vec::new(), missing: BTreeSet::new() };

    // Geometry of the frame.
    let ncols = frame.columns.count.max(1) as usize;
    let gutter = frame.columns.gutter.max(0.0);
    let (frame_w, frame_h, point) = match &content.mode {
        TextMode::Area { size } => (size.width.max(0.0), size.height.max(0.0), false),
        _ => (f64::INFINITY, f64::INFINITY, true),
    };
    let width_auto = frame.auto_size == AutoSize::WidthAndHeight;
    let height_auto = frame.auto_size != AutoSize::Fixed;
    let infinite_w = point || width_auto;
    let col_w = if infinite_w { f64::INFINITY } else { ((frame_w - gutter * (ncols as f64 - 1.0)) / ncols as f64).max(0.0) };
    let ncols = if infinite_w { 1 } else { ncols };
    let avail_h = if height_auto || point { f64::INFINITY } else { frame_h };

    let align = if on_path { TextAlign::Left } else { content.paragraph.align };

    // Paragraphs.
    let ranges = paragraph_ranges(text);
    let mut built: Vec<ParaBuilt> = Vec::new();
    for (pi, (s, e)) in ranges.iter().enumerate() {
        let content_end = e - terminator_len(&text[*s..*e]);
        built.push(build_paragraph(&mut ctx, content, &segs, (*s, content_end), pi == 0, col_w, content.paragraph.leading));
    }

    // Flow lines into columns.
    let mut flow: Vec<FlowLine> = Vec::new();
    let (mut col, mut y, mut in_col) = (0usize, 0.0f64, 0usize);
    let mut overset = false;
    for (pi, p) in built.iter().enumerate() {
        for (li, l) in p.lines.iter().enumerate() {
            let h = content.paragraph.leading.unwrap_or(l.ascent - l.descent + l.gap);
            while !overset && y + h > avail_h + EPS {
                if col + 1 < ncols {
                    col += 1;
                    y = 0.0;
                    in_col = 0;
                } else {
                    overset = true;
                }
            }
            flow.push(FlowLine { para: pi, idx_in_para: li, column: col, top: y, height: h, visible: !overset });
            if !overset {
                y += h;
                in_col += 1;
            }
        }
        if !overset {
            y += content.paragraph.space_after;
        }
    }
    let _ = in_col;

    // Vertical alignment per column.
    if avail_h.is_finite() && content.vertical_align != VerticalAlign::Top {
        for c in 0..ncols {
            let idx: Vec<usize> = (0..flow.len()).filter(|&i| flow[i].visible && flow[i].column == c).collect();
            let Some(&lastf) = idx.last() else { continue };
            let free = avail_h - (flow[lastf].top + flow[lastf].height);
            if free <= 0.0 {
                continue;
            }
            for (k, &i) in idx.iter().enumerate() {
                flow[i].top += match content.vertical_align {
                    VerticalAlign::Center => free / 2.0,
                    VerticalAlign::Bottom => free,
                    VerticalAlign::Justify if idx.len() > 1 => free * k as f64 / (idx.len() - 1) as f64,
                    _ => 0.0,
                };
            }
        }
    }

    // Box width: the frame column, or the widest line for unbounded text.
    let max_line = built.iter().flat_map(|p| p.lines.iter().map(|l| l.width + p.indent.min(0.0))).fold(0.0f64, f64::max);
    let indent_extra = built.iter().map(|p| if p.dropcap.is_some() { p.indent } else { 0.0 }).fold(0.0f64, f64::max);
    let box_w = if col_w.is_finite() { col_w } else { max_line + indent_extra };

    // Offset for point text: x by alignment, y so the first baseline sits at zero.
    let (shift_x, shift_y) = if point && !on_path {
        let sx = match align {
            TextAlign::Center => -box_w / 2.0,
            TextAlign::Right => -box_w,
            _ => 0.0,
        };
        let sy = flow
            .first()
            .map(|f| {
                let l = &built[f.para].lines[f.idx_in_para];
                -baseline_in_box(l, f.height)
            })
            .unwrap_or(0.0);
        (sx, sy)
    } else {
        (0.0, 0.0)
    };

    let mut glyphs = Vec::new();
    let mut infos = Vec::new();
    let mut para_baselines: Vec<Vec<(f64, usize)>> = vec![Vec::new(); built.len()];
    for (gi, f) in flow.iter().enumerate() {
        let p = &built[f.para];
        let l = &p.lines[f.idx_in_para];
        let baseline = f.top + baseline_in_box(l, f.height) + shift_y;
        let col_x = f.column as f64 * (col_w + gutter) + shift_x;
        let col_x = if col_x.is_finite() { col_x } else { shift_x };
        let in_dc = p.dropcap.as_ref().is_some_and(|d| f.idx_in_para < d.height_lines);
        let indent = if in_dc { p.indent } else { 0.0 };
        let (avail_x, avail_w) = if p.rtl { (col_x, box_w - indent) } else { (col_x + indent, box_w - indent) };

        // Optical margin protrusion.
        let (mut lp, mut rp) = (0.0, 0.0);
        if content.paragraph.optical_margin {
            if let Some(it) = l.items.first().filter(|i| !i.synthetic) {
                lp = it.ch.map_or(0.0, |c| protrusion(c, true)) * it.glyph.advance;
            }
            if let Some(it) = l.items.last() {
                let c = if it.synthetic { Some('-') } else { it.ch };
                rp = c.map_or(0.0, |c| protrusion(c, false)) * it.glyph.advance;
            }
        }
        let n_spaces = l.items.iter().filter(|i| i.ch == Some(' ')).count();
        let mut extra = 0.0;
        let mut width = l.width;
        let justify = align == TextAlign::Justify && !l.last && avail_w.is_finite();
        let xs = if justify {
            let target = avail_w + lp + rp;
            if n_spaces > 0 {
                extra = ((target - l.width) / n_spaces as f64).max(-p.space_w * 0.33);
                width = l.width + extra * n_spaces as f64;
            }
            avail_x - lp
        } else {
            let eff = match align {
                TextAlign::Justify => {
                    if p.rtl {
                        TextAlign::Right
                    } else {
                        TextAlign::Left
                    }
                }
                a => a,
            };
            match eff {
                TextAlign::Left => avail_x - lp,
                TextAlign::Right => avail_x + avail_w - width + rp,
                _ => avail_x + (avail_w - width) / 2.0 + (rp - lp) / 2.0,
            }
        };
        let line_x = xs;
        if f.visible {
            para_baselines[f.para].push((baseline, f.idx_in_para));
            let mut cx = xs;
            for it in &l.items {
                glyphs.push(placed(&ctx, it, cx, baseline, gi, ctx.runs[it.run].level % 2 == 1));
                cx += it.glyph.advance + if it.ch == Some(' ') { extra } else { 0.0 };
            }
        }
        infos.push(LineInfo {
            start: l.start,
            end: l.end,
            column: f.column,
            baseline,
            x: line_x,
            width,
            paragraph: f.para,
            top: f.top + shift_y,
            height: f.height,
            visible: f.visible,
        });
    }

    // Drop caps sit on the baseline of the last line they span.
    for (pi, p) in built.iter().enumerate() {
        let Some(dc) = &p.dropcap else { continue };
        let Some(&(baseline, _)) = para_baselines[pi].iter().find(|(_, i)| *i + 1 == dc.height_lines).or(para_baselines[pi].last()) else { continue };
        let first_line = flow.iter().position(|f| f.para == pi && f.idx_in_para == 0);
        let col = first_line.map_or(0, |i| flow[i].column);
        let col_x = col as f64 * (col_w + gutter) + shift_x;
        let col_x = if col_x.is_finite() { col_x } else { shift_x };
        let mut cx = if p.rtl { col_x + box_w - dc.width } else { col_x };
        let line_ix = first_line.unwrap_or(0);
        for &r in &dc.runs {
            for g in &ctx.runs[r].glyphs {
                let it = Item { run: r, glyph: *g, synthetic: false, ch: None };
                glyphs.push(placed(&ctx, &it, cx, baseline, line_ix, p.rtl));
                cx += g.advance;
            }
        }
        let _ = dc.size;
    }

    // Content size.
    let used_h = flow.iter().filter(|f| f.visible).map(|f| f.top + f.height).fold(0.0f64, f64::max);
    let size = match &content.mode {
        TextMode::Area { size } => {
            let w = if width_auto { box_w } else { size.width };
            let h = if height_auto { used_h } else { size.height };
            Size::new(w, h)
        }
        _ => Size::new(box_w, used_h),
    };

    let mut layout = TextLayout { glyphs, lines: infos, size, overset, missing_fonts: ctx.missing.into_iter().collect() };
    if let TextMode::OnPath { path, offset } = &content.mode {
        place_on_path(&mut layout, path, *offset, content.paragraph.align);
    }
    layout
}

fn baseline_in_box(l: &BuiltLine, height: f64) -> f64 {
    let content = l.ascent - l.descent;
    (height - content) / 2.0 + l.ascent
}

/// Total length and polyline of the first non-empty sub-path.
fn polyline(path: &[lamina_scene::lamina_geom::SubPath]) -> Vec<Point> {
    let mut pts: Vec<Point> = Vec::new();
    let Some(sp) = path.iter().find(|s| s.anchors.len() > 1) else { return pts };
    let bez: BezPath = to_bez_path(sp);
    kurbo::flatten(bez.elements().iter().copied(), 0.05, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push(p),
        PathEl::ClosePath => {
            if let Some(&f) = pts.first() {
                pts.push(f);
            }
        }
        _ => {}
    });
    pts.dedup();
    pts
}

fn place_on_path(layout: &mut TextLayout, path: &[lamina_scene::lamina_geom::SubPath], offset: f64, align: TextAlign) {
    let pts = polyline(path);
    if pts.len() < 2 {
        layout.glyphs.clear();
        layout.overset = true;
        return;
    }
    let mut cumul = vec![0.0];
    for w in pts.windows(2) {
        let d = cumul[cumul.len() - 1] + w[0].distance(w[1]);
        cumul.push(d);
    }
    let total = cumul[cumul.len() - 1];
    let text_w = layout.lines.first().map_or(0.0, |l| l.width);
    let start = offset
        + match align {
            TextAlign::Center => (total - offset - text_w) / 2.0,
            TextAlign::Right => total - offset - text_w,
            _ => 0.0,
        };
    let mut kept = Vec::with_capacity(layout.glyphs.len());
    for mut g in std::mem::take(&mut layout.glyphs) {
        let mid = start + g.x + g.advance / 2.0;
        if mid < 0.0 || mid > total {
            layout.overset = true;
            continue;
        }
        let seg = cumul.partition_point(|&d| d <= mid).clamp(1, pts.len() - 1) - 1;
        let (a, b) = (pts[seg], pts[seg + 1]);
        let len = (b - a).hypot().max(EPS);
        let t = (b - a) / len;
        let p = a + t * (mid - cumul[seg]);
        let down = kurbo::Vec2::new(-t.y, t.x);
        let origin = p - t * (g.advance / 2.0) + down * (g.y - layout.lines.first().map_or(0.0, |l| l.baseline));
        g.x = origin.x;
        g.y = origin.y;
        g.rotation = t.y.atan2(t.x);
        kept.push(g);
    }
    layout.glyphs = kept;
    layout.size = Size::new(total, layout.size.height);
}
