//! Run itemization and shaping with HarfBuzz (`rustybuzz`) (Req 36.1-36.4).

use std::str::FromStr;
use std::sync::Arc;

use lamina_scene::{StyleRun, TextStyle};
use rustybuzz::ttf_parser::Tag;

use crate::fonts::{FontFace, FontStore};

/// Applied variable-font setting of a run, in design and normalized units.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VarSetting {
    pub axes: Vec<([u8; 4], f32)>,
    /// Normalized coordinates (2.14 fixed point) for the face's axes, in axis order.
    pub coords: Vec<i16>,
}

/// A contiguous span with one resolved style.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub start: usize,
    pub end: usize,
    pub style: TextStyle,
}

/// Splits `text` at every style run boundary and resolves the style of each piece
/// (`base < run patches in order`). Runs with invalid ranges are ignored.
pub fn resolve_segments(text: &str, base: &TextStyle, runs: &[StyleRun]) -> Vec<Segment> {
    let len = text.len();
    let valid: Vec<&StyleRun> = runs
        .iter()
        .filter(|r| r.start < r.end && r.end <= len && text.is_char_boundary(r.start) && text.is_char_boundary(r.end))
        .collect();
    let mut cuts = vec![0, len];
    for r in &valid {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<Segment> = Vec::new();
    for w in cuts.windows(2) {
        let (s, e) = (w[0], w[1]);
        let mut style = base.clone();
        for r in valid.iter().filter(|r| r.start <= s && e <= r.end) {
            r.patch.apply(&mut style);
        }
        match out.last_mut() {
            Some(prev) if prev.style == style => prev.end = e,
            _ => out.push(Segment { start: s, end: e, style }),
        }
    }
    if out.is_empty() {
        out.push(Segment { start: 0, end: 0, style: base.clone() });
    }
    out
}

/// One shaped glyph, with positions in document units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    pub id: u16,
    /// Byte offset in the story text of the cluster this glyph belongs to.
    pub cluster: usize,
    pub advance: f64,
    pub x_offset: f64,
    /// Offset up from the baseline.
    pub y_offset: f64,
}

/// A run of glyphs with one font, style and bidi level. Glyphs are in visual order.
#[derive(Clone, Debug)]
pub struct ShapedRun {
    pub start: usize,
    pub end: usize,
    /// Bidi embedding level; odd levels are right-to-left.
    pub level: u8,
    pub face: Arc<FontFace>,
    pub style: Arc<TextStyle>,
    pub var: Arc<VarSetting>,
    pub glyphs: Vec<ShapedGlyph>,
    pub substituted: bool,
}

fn tag_of(s: &str) -> Option<Tag> {
    let b = s.as_bytes();
    (b.len() == 4 && b.iter().all(|c| (0x20..0x7f).contains(c))).then(|| Tag::from_bytes(&[b[0], b[1], b[2], b[3]]))
}

fn style_weight(style: &TextStyle) -> u16 {
    style.axes.iter().find(|a| a.tag == "wght").map_or(400, |a| a.value.clamp(1.0, 1000.0) as u16)
}

/// Parses `face` with the style's variable axes applied. Axes the font lacks are ignored.
/// `opsz` follows the font size unless set.
pub fn styled_face<'a>(face: &'a FontFace, style: &TextStyle) -> Option<(rustybuzz::Face<'a>, VarSetting)> {
    let mut f = face.parse()?;
    let mut applied = Vec::new();
    let has = |f: &rustybuzz::Face<'_>, tag: Tag| f.variation_axes().into_iter().find(|a| a.tag == tag);
    for a in &style.axes {
        let Some(tag) = tag_of(&a.tag) else { continue };
        if let Some(axis) = has(&f, tag) {
            let v = a.value.clamp(axis.min_value, axis.max_value);
            if f.set_variation(tag, v).is_some() {
                applied.push((tag.to_bytes(), v));
            }
        }
    }
    let opsz = Tag::from_bytes(b"opsz");
    if !style.axes.iter().any(|a| a.tag == "opsz") {
        if let Some(axis) = has(&f, opsz) {
            let v = (style.size as f32).clamp(axis.min_value, axis.max_value);
            if f.set_variation(opsz, v).is_some() {
                applied.push((opsz.to_bytes(), v));
            }
        }
    }
    let coords = f.variation_coordinates().iter().map(|c| c.get()).collect();
    Some((f, VarSetting { axes: applied, coords }))
}

fn is_cursive(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Shapes one range of the text with one face and style. `level` is the bidi level.
pub fn shape_run(
    text: &str,
    start: usize,
    end: usize,
    level: u8,
    face: &Arc<FontFace>,
    style: &Arc<TextStyle>,
    substituted: bool,
) -> Option<ShapedRun> {
    let (hb, var) = styled_face(face, style)?;
    let slice = &text[start..end];
    let mut buf = rustybuzz::UnicodeBuffer::new();
    buf.push_str(slice);
    buf.guess_segment_properties();
    buf.set_direction(if level % 2 == 1 { rustybuzz::Direction::RightToLeft } else { rustybuzz::Direction::LeftToRight });
    if let Some(lang) = style.language.as_deref().and_then(|l| rustybuzz::Language::from_str(l).ok()) {
        buf.set_language(lang);
    }
    let features: Vec<rustybuzz::Feature> = style
        .features
        .iter()
        .filter_map(|f| tag_of(&f.tag).map(|t| rustybuzz::Feature::new(t, f.value, ..)))
        .collect();
    let out = rustybuzz::shape(&hb, &features, buf);
    let scale = style.size / f64::from(hb.units_per_em());
    // Tracking breaks the joins of cursive scripts, so it is skipped there.
    let tracking = if slice.chars().any(is_cursive) { 0.0 } else { style.tracking / 1000.0 * style.size };
    let glyphs = out
        .glyph_infos()
        .iter()
        .zip(out.glyph_positions())
        .map(|(i, p)| ShapedGlyph {
            id: i.glyph_id as u16,
            cluster: start + i.cluster as usize,
            advance: f64::from(p.x_advance) * scale + tracking,
            x_offset: f64::from(p.x_offset) * scale,
            y_offset: f64::from(p.y_offset) * scale + style.baseline_shift,
        })
        .collect();
    Some(ShapedRun { start, end, level, face: face.clone(), style: style.clone(), var: Arc::new(var), glyphs, substituted })
}

/// Choose the face for each character of a segment: the requested family when it covers the
/// character, otherwise a covering fallback. Returns pieces `(start, end, face, substituted)`.
pub fn assign_fonts(
    store: &FontStore,
    text: &str,
    start: usize,
    end: usize,
    style: &TextStyle,
) -> Vec<(usize, usize, Arc<FontFace>, bool)> {
    let primary = store.resolve(&style.family, style_weight(style), false);
    let mut out: Vec<(usize, usize, Arc<FontFace>, bool)> = Vec::new();
    let mut hb_primary = primary.face.parse();
    for (off, c) in text[start..end].char_indices() {
        let at = start + off;
        let covers = |face: &FontFace, hb: Option<&rustybuzz::Face<'_>>| -> bool {
            c.is_control() || c == '\u{200c}' || c == '\u{200d}' || hb.map_or_else(|| face.has_glyph(c), |h| h.glyph_index(c).is_some())
        };
        let (face, subst) = if covers(&primary.face, hb_primary.as_ref()) {
            (primary.face.clone(), primary.substituted)
        } else if let Some(alt) = store.fallback_for(c, &primary.face) {
            (alt, primary.substituted)
        } else {
            (primary.face.clone(), primary.substituted)
        };
        let next = at + c.len_utf8();
        match out.last_mut() {
            Some(last) if last.2.id == face.id && last.1 == at => last.1 = next,
            _ => out.push((at, next, face, subst)),
        }
    }
    hb_primary.take();
    out
}
