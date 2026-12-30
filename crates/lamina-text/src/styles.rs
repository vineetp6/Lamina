//! Cascading Paragraph, Character and Object Styles and GREP styles (Req 37.1 to 37.3).
//!
//! Styles live in the document's `StyleTable`. Text refers to them by `StyleId`, so editing a
//! style changes every use at the next layout.
//!
//! Precedence, lowest to highest: object style, paragraph style, GREP styles, character style,
//! local override. Local overrides are the `runs` stored on the content. [`resolve_content`]
//! turns style references into plain `StyleRun`s in that order, so layout needs no knowledge
//! of styles.
//!
//! Limits: layout takes one `ParagraphStyle` per story, so paragraph-level settings (alignment,
//! leading, ...) come from the object style and then the style of the first paragraph.
//! Character-level settings apply per paragraph.

use std::collections::BTreeSet;

use lamina_scene::{GrepRule, ParagraphPatch, StyleDef, StyleId, StyleKind, StylePatch, StyleRun, StyleTable, TextContent};
use regex::RegexBuilder;

use crate::layout::{paragraph_ranges, terminator_len};

/// Longest `based_on` chain that is followed.
const MAX_CHAIN: usize = 32;
/// Compiled size limit of one GREP pattern, in bytes.
const GREP_SIZE_LIMIT: usize = 1 << 20;

fn lookup(table: &StyleTable, id: StyleId) -> Option<&lamina_scene::Style> {
    table.styles.iter().find(|s| s.id == id)
}

/// The `based_on` chain of `id`, root-most first. Stops at a cycle, a missing style or
/// [`MAX_CHAIN`].
pub fn style_chain(table: &StyleTable, id: StyleId) -> Vec<StyleId> {
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cur = Some(id);
    while let Some(c) = cur {
        if chain.len() >= MAX_CHAIN || !seen.insert(c) {
            break;
        }
        let Some(s) = lookup(table, c) else { break };
        chain.push(c);
        cur = s.based_on;
    }
    chain.reverse();
    chain
}

/// Whether making `id` based on `parent` would close a cycle.
pub fn would_cycle(table: &StyleTable, id: StyleId, parent: Option<StyleId>) -> bool {
    let mut cur = parent;
    let mut steps = 0;
    while let Some(c) = cur {
        if c == id || steps > table.styles.len() {
            return true;
        }
        steps += 1;
        cur = lookup(table, c).and_then(|s| s.based_on);
    }
    false
}

fn merge_patch(base: &StylePatch, over: &StylePatch) -> StylePatch {
    StylePatch {
        family: over.family.clone().or_else(|| base.family.clone()),
        size: over.size.or(base.size),
        axes: over.axes.clone().or_else(|| base.axes.clone()),
        features: over.features.clone().or_else(|| base.features.clone()),
        tracking: over.tracking.or(base.tracking),
        baseline_shift: over.baseline_shift.or(base.baseline_shift),
        fill: over.fill.or(base.fill),
        language: over.language.clone().or_else(|| base.language.clone()),
    }
}

/// The definition of `id` with everything inherited through `based_on` merged in. A style's own
/// settings win over its parents'. GREP rules of parents come first.
pub fn resolve_def(table: &StyleTable, id: StyleId) -> Option<StyleDef> {
    let chain = style_chain(table, id);
    if chain.is_empty() {
        return None;
    }
    let mut out = StyleDef::default();
    for sid in chain {
        let d = &lookup(table, sid)?.def;
        out.text = merge_patch(&out.text, &d.text);
        out.paragraph = out.paragraph.merged(&d.paragraph);
        out.grep.extend(d.grep.iter().cloned());
        out.vertical_align = d.vertical_align.or(out.vertical_align);
        out.toc_level = d.toc_level.or(out.toc_level);
    }
    Some(out)
}

fn is_empty_patch(p: &StylePatch) -> bool {
    *p == StylePatch::default()
}

/// Match ranges of `rule` inside `text[range]`, as absolute byte offsets. An invalid or
/// oversized pattern matches nothing. Empty matches are skipped.
pub fn grep_matches(pattern: &str, text: &str, range: (usize, usize)) -> Vec<(usize, usize)> {
    let Ok(re) = RegexBuilder::new(pattern).size_limit(GREP_SIZE_LIMIT).dfa_size_limit(GREP_SIZE_LIMIT).build() else {
        return Vec::new();
    };
    let (s, e) = range;
    if s >= e || e > text.len() || !text.is_char_boundary(s) || !text.is_char_boundary(e) {
        return Vec::new();
    }
    re.find_iter(&text[s..e]).filter(|m| m.start() < m.end()).map(|m| (s + m.start(), s + m.end())).collect()
}

/// The Paragraph Style that applies to the paragraph starting at byte `start`.
pub fn paragraph_style_at(content: &TextContent, start: usize) -> Option<StyleId> {
    content.para_styles.iter().rev().find(|r| r.start <= start && start < r.end.max(r.start + 1)).map(|r| r.style)
}

/// Paragraphs of `content` as `(start, end_without_terminator, style)`.
pub fn paragraphs(content: &TextContent) -> Vec<(usize, usize, Option<StyleId>)> {
    paragraph_ranges(&content.text)
        .into_iter()
        .map(|(s, e)| (s, e - terminator_len(&content.text[s..e]), paragraph_style_at(content, s)))
        .collect()
}

/// Content with every style reference turned into explicit style runs (see the module docs for
/// the order). Content that uses no styles is returned unchanged.
pub fn resolve_content(table: &StyleTable, content: &TextContent) -> TextContent {
    let mut out = content.clone();
    let len = content.text.len();
    let ok = |s: usize, e: usize| s < e && e <= len && content.text.is_char_boundary(s) && content.text.is_char_boundary(e);
    let mut runs: Vec<StyleRun> = Vec::new();

    // Object style: the whole story.
    if let Some(def) = content.object_style.and_then(|id| resolve_def(table, id)) {
        if !is_empty_patch(&def.text) && len > 0 {
            runs.push(StyleRun { start: 0, end: len, patch: def.text.clone() });
        }
        def.paragraph.apply(&mut out.paragraph);
        if let Some(v) = def.vertical_align {
            out.vertical_align = v;
        }
    }

    // Paragraph styles, then the GREP styles nested in them.
    let mut first_paragraph_patch: Option<ParagraphPatch> = None;
    for (i, (s, e, style)) in paragraphs(content).into_iter().enumerate() {
        let Some(def) = style.and_then(|id| resolve_def(table, id)) else { continue };
        if i == 0 {
            first_paragraph_patch = Some(def.paragraph.clone());
        }
        if !is_empty_patch(&def.text) && ok(s, e) {
            runs.push(StyleRun { start: s, end: e, patch: def.text.clone() });
        }
        for GrepRule { pattern, style } in &def.grep {
            let Some(cdef) = resolve_def(table, *style) else { continue };
            if is_empty_patch(&cdef.text) {
                continue;
            }
            for (ms, me) in grep_matches(pattern, &content.text, (s, e)) {
                runs.push(StyleRun { start: ms, end: me, patch: cdef.text.clone() });
            }
        }
    }
    if let Some(p) = first_paragraph_patch {
        p.apply(&mut out.paragraph);
    }

    // Character styles.
    for r in &content.char_styles {
        if let Some(def) = resolve_def(table, r.style) {
            if ok(r.start, r.end) && !is_empty_patch(&def.text) {
                runs.push(StyleRun { start: r.start, end: r.end, patch: def.text });
            }
        }
    }

    // Local overrides last.
    runs.extend(content.runs.iter().cloned());
    out.runs = runs;
    out
}

/// Kind of a style in the table, if it exists.
pub fn style_kind(table: &StyleTable, id: StyleId) -> Option<StyleKind> {
    lookup(table, id).map(|s| s.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{Rgba, Style, StyleRange, TextMode};

    fn style(id: u64, kind: StyleKind, based_on: Option<u64>, size: Option<f64>, fill: Option<Rgba>) -> Style {
        Style {
            id: StyleId(id),
            name: format!("s{id}"),
            kind,
            based_on: based_on.map(StyleId),
            def: StyleDef { text: StylePatch { size, fill, ..Default::default() }, ..Default::default() },
        }
    }

    fn content(text: &str) -> TextContent {
        TextContent::new(text, TextMode::Area { size: Size::new(300.0, 200.0) })
    }

    fn size_at(c: &TextContent, at: usize) -> f64 {
        let segs = crate::shape::resolve_segments(&c.text, &c.base, &c.runs);
        segs.iter().find(|s| s.start <= at && at < s.end).map_or(c.base.size, |s| s.style.size)
    }

    #[test]
    fn based_on_inherits_and_overrides() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let table = StyleTable {
            styles: vec![
                style(1, StyleKind::Paragraph, None, Some(20.0), Some(red)),
                style(2, StyleKind::Paragraph, Some(1), Some(30.0), None),
            ],
        };
        let d = resolve_def(&table, StyleId(2)).unwrap();
        assert_eq!(d.text.size, Some(30.0));
        assert_eq!(d.text.fill, Some(red));
        assert!(resolve_def(&table, StyleId(9)).is_none());
    }

    #[test]
    fn cycles_are_detected_and_chain_terminates() {
        let table = StyleTable {
            styles: vec![style(1, StyleKind::Paragraph, Some(2), None, None), style(2, StyleKind::Paragraph, Some(1), None, None)],
        };
        assert!(would_cycle(&table, StyleId(1), Some(StyleId(1))));
        assert!(would_cycle(&table, StyleId(1), Some(StyleId(2))));
        assert_eq!(style_chain(&table, StyleId(1)).len(), 2);
    }

    #[test]
    fn precedence_object_paragraph_character_local() {
        let table = StyleTable {
            styles: vec![
                style(1, StyleKind::Object, None, Some(10.0), None),
                style(2, StyleKind::Paragraph, None, Some(20.0), None),
                style(3, StyleKind::Character, None, Some(30.0), None),
            ],
        };
        let mut c = content("aaaa\nbbbb");
        c.object_style = Some(StyleId(1));
        let r = resolve_content(&table, &c);
        assert_eq!(size_at(&r, 0), 10.0, "object style alone");
        c.para_styles.push(StyleRange { start: 0, end: 4, style: StyleId(2) });
        let r = resolve_content(&table, &c);
        assert_eq!((size_at(&r, 0), size_at(&r, 6)), (20.0, 10.0), "paragraph over object");
        c.char_styles.push(StyleRange { start: 1, end: 3, style: StyleId(3) });
        let r = resolve_content(&table, &c);
        assert_eq!((size_at(&r, 0), size_at(&r, 1), size_at(&r, 3)), (20.0, 30.0, 20.0), "character over paragraph");
        c.runs.push(StyleRun { start: 2, end: 3, patch: StylePatch { size: Some(40.0), ..Default::default() } });
        let r = resolve_content(&table, &c);
        assert_eq!((size_at(&r, 1), size_at(&r, 2)), (30.0, 40.0), "local override over character");
    }

    #[test]
    fn grep_style_applies_after_paragraph_style() {
        let mut table = StyleTable {
            styles: vec![style(1, StyleKind::Paragraph, None, Some(20.0), None), style(2, StyleKind::Character, None, Some(50.0), None)],
        };
        table.styles[0].def.grep.push(GrepRule { pattern: r"\d+".into(), style: StyleId(2) });
        let mut c = content("ab 123 cd 45\nxy 9");
        c.para_styles.push(StyleRange { start: 0, end: 12, style: StyleId(1) });
        let r = resolve_content(&table, &c);
        assert_eq!(size_at(&r, 0), 20.0);
        assert_eq!(size_at(&r, 3), 50.0);
        assert_eq!(size_at(&r, 5), 50.0);
        assert_eq!(size_at(&r, 6), 20.0);
        assert_eq!(size_at(&r, 10), 50.0);
        assert_eq!(size_at(&r, 16), c.base.size, "second paragraph has no style, so no GREP");
        assert_eq!(grep_matches("(", "abc", (0, 3)), Vec::new(), "invalid pattern matches nothing");
    }

    #[test]
    fn unstyled_content_is_unchanged() {
        let table = StyleTable::default();
        let c = content("plain");
        assert_eq!(resolve_content(&table, &c), c);
    }
}
