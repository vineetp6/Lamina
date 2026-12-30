//! Table of Contents (Req 37.6).
//!
//! A TOC lists the paragraphs whose Paragraph Style is marked (`StyleDef::toc_level`), each
//! with the number of the page its text lands on. Page numbers come from the threaded layout
//! of the story and `lamina_layout::resolve_pages`. Inserting the TOC can move text onto other
//! pages, so [`iterate_pages`] repeats until the numbers stop changing, at most
//! [`MAX_PASSES`] times.

use lamina_layout::resolve_pages;
use lamina_scene::kurbo::Rect;
use lamina_scene::{NodeId, NodeKind, SceneGraph, StyleTable, TextContent};

use crate::fonts::FontStore;
use crate::styles::{paragraphs, resolve_def};
use crate::thread::{layout_thread, ThreadedLayout};

/// Most layout passes used to settle page numbers.
pub const MAX_PASSES: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct TocEntry {
    pub text: String,
    /// 1-based level from the style's `toc_level`.
    pub level: u8,
    /// Byte offset of the paragraph in the story.
    pub offset: usize,
    pub page: Option<i64>,
}

/// Paragraphs of `content` in a marked style, in story order. Empty paragraphs are skipped.
pub fn collect_entries(table: &StyleTable, content: &TextContent) -> Vec<TocEntry> {
    paragraphs(content)
        .into_iter()
        .filter_map(|(s, e, style)| {
            let level = resolve_def(table, style?)?.toc_level?;
            let text = content.text[s..e].trim();
            (!text.is_empty()).then(|| TocEntry { text: text.to_string(), level, offset: s, page: None })
        })
        .collect()
}

/// The number of the page that holds `frame`: its Page ancestor, else the page whose
/// rectangle contains the frame's centre.
pub fn page_number_of(g: &SceneGraph, frame: NodeId) -> Option<i64> {
    let pages = resolve_pages(g);
    let mut cur = Some(frame);
    while let Some(id) = cur {
        if let Some(p) = pages.iter().find(|p| p.page == id) {
            return Some(p.number);
        }
        cur = g.get(id).and_then(|n| n.parent);
    }
    let n = g.get(frame)?;
    let size = match n.text.as_ref().map(|t| &t.mode) {
        Some(lamina_scene::TextMode::Area { size }) => *size,
        _ => lamina_scene::kurbo::Size::ZERO,
    };
    let c = g.world_transform(frame).transform_rect_bbox(Rect::new(0.0, 0.0, size.width, size.height)).center();
    pages.iter().find(|p| p.rect.contains(c)).map(|p| p.number)
}

/// Page number of each entry, from a threaded layout. Entries past the last frame get `None`.
pub fn entry_pages(g: &SceneGraph, layout: &ThreadedLayout, entries: &[TocEntry]) -> Vec<Option<i64>> {
    entries
        .iter()
        .map(|e| {
            let f = layout.frames.iter().find(|f| e.offset >= f.range.0 && e.offset < f.range.1)?;
            if !matches!(g.get(f.id)?.kind, NodeKind::TextFrame { .. }) {
                return None;
            }
            page_number_of(g, f.id)
        })
        .collect()
}

/// The TOC text: one line per entry, indented by level, with the page number at the end.
pub fn format_toc(entries: &[TocEntry]) -> String {
    entries
        .iter()
        .map(|e| {
            let indent = "  ".repeat(usize::from(e.level.saturating_sub(1)));
            match e.page {
                Some(p) => format!("{indent}{} .... {p}", e.text),
                None => format!("{indent}{}", e.text),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Outcome of [`iterate_pages`].
#[derive(Clone, Debug, PartialEq)]
pub struct TocResult {
    pub entries: Vec<TocEntry>,
    /// Number of layout passes that ran.
    pub passes: usize,
    /// The last pass changed no page number.
    pub stable: bool,
}

/// Repeats `paginate` until the page numbers it returns stop changing. `paginate` receives the
/// entries with the page numbers of the previous pass (all `None` on the first) and returns the
/// pages for the current state of the document. At most [`MAX_PASSES`] passes run.
pub fn iterate_pages(mut entries: Vec<TocEntry>, mut paginate: impl FnMut(&[TocEntry]) -> Vec<Option<i64>>) -> TocResult {
    let mut passes = 0;
    let mut stable = false;
    while passes < MAX_PASSES {
        passes += 1;
        let pages = paginate(&entries);
        let same = pages.len() == entries.len() && pages.iter().zip(&entries).all(|(p, e)| *p == e.page);
        for (e, p) in entries.iter_mut().zip(pages) {
            e.page = p;
        }
        if same {
            stable = true;
            break;
        }
    }
    TocResult { entries, passes, stable }
}

/// Builds the TOC for the story at `head`, laid out with the TOC frame `toc_frame` holding the
/// text of the previous pass. Writes the final TOC text into `toc_frame`.
pub fn build_toc(store: &FontStore, g: &mut SceneGraph, styles: &StyleTable, head: NodeId, toc_frame: NodeId) -> Option<TocResult> {
    let content = g.get(head)?.text.clone()?;
    let entries = collect_entries(styles, &content);
    let set_text = |g: &mut SceneGraph, entries: &[TocEntry]| {
        if let Some(c) = g.get_mut(toc_frame).and_then(|n| n.text.as_mut()) {
            c.text = format_toc(entries);
        }
    };
    let result = iterate_pages(entries, |current| {
        set_text(g, current);
        match layout_thread(store, g, head, styles) {
            Some(l) => entry_pages(g, &l, current),
            None => vec![None; current.len()],
        }
    });
    set_text(g, &result.entries);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{StyleDef, StyleId, StyleKind, StyleRange};

    fn entry(offset: usize) -> TocEntry {
        TocEntry { text: format!("E{offset}"), level: 1, offset, page: None }
    }

    #[test]
    fn collects_marked_paragraphs_with_inheritance() {
        let table = StyleTable {
            styles: vec![
                lamina_scene::Style {
                    id: StyleId(1),
                    name: "H1".into(),
                    kind: StyleKind::Paragraph,
                    based_on: None,
                    def: StyleDef { toc_level: Some(1), ..Default::default() },
                },
                lamina_scene::Style { id: StyleId(2), name: "H1b".into(), kind: StyleKind::Paragraph, based_on: Some(StyleId(1)), def: StyleDef::default() },
                lamina_scene::Style { id: StyleId(3), name: "Body".into(), kind: StyleKind::Paragraph, based_on: None, def: StyleDef::default() },
            ],
        };
        let mut c = TextContent::new("Intro\nbody\nChapter\ntext", lamina_scene::TextMode::Point);
        c.para_styles = vec![
            StyleRange { start: 0, end: 5, style: StyleId(1) },
            StyleRange { start: 6, end: 10, style: StyleId(3) },
            StyleRange { start: 11, end: 18, style: StyleId(2) },
        ];
        let e = collect_entries(&table, &c);
        assert_eq!(e.iter().map(|e| (e.text.as_str(), e.offset)).collect::<Vec<_>>(), vec![("Intro", 0), ("Chapter", 11)]);
        assert!(format_toc(&e).contains("Chapter"));
    }

    #[test]
    fn iteration_stops_when_pages_stabilise() {
        let mut calls = 0;
        let r = iterate_pages(vec![entry(0), entry(9)], |_| {
            calls += 1;
            vec![Some(1), Some(2)]
        });
        assert_eq!((r.passes, r.stable, calls), (2, true, 2));
        assert_eq!(r.entries[1].page, Some(2));
    }

    #[test]
    fn iteration_is_capped_at_three_passes() {
        let mut n = 0;
        let r = iterate_pages(vec![entry(0)], |_| {
            n += 1;
            vec![Some(n)]
        });
        assert_eq!(r.passes, MAX_PASSES);
        assert!(!r.stable);
    }
}
