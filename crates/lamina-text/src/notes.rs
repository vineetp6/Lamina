//! Footnotes and endnotes (Req 37.7).
//!
//! A footnote is set at the bottom of the frame that holds its anchor; the frame reserves that
//! space, so the story text ends above it. Endnotes are appended to the end of the story and
//! flow like any other text. Notes are numbered in anchor order, footnotes and endnotes
//! separately.

use kurbo::Size;
use lamina_scene::{AutoSize, ColumnSpec, Note, NoteKind, StylePatch, StyleRun, TextContent, TextMode};

use crate::fonts::FontStore;
use crate::layout::{layout_text, FrameSpec, TextLayout};

/// Note text is set at this fraction of the story's base size.
pub const NOTE_SIZE_RATIO: f64 = 0.8;

/// Notes of `kind` in anchor order with their 1-based numbers.
pub fn numbered(content: &TextContent, kind: NoteKind) -> Vec<(usize, &Note)> {
    let mut v: Vec<&Note> = content.notes.iter().filter(|n| n.kind == kind).collect();
    v.sort_by_key(|n| n.anchor);
    v.into_iter().enumerate().map(|(i, n)| (i + 1, n)).collect()
}

/// Footnotes anchored in `range` (`start <= anchor < end`; the last frame passes the story
/// length as `end + 1`).
pub fn footnotes_in(content: &TextContent, range: (usize, usize)) -> Vec<(usize, &Note)> {
    numbered(content, NoteKind::Footnote).into_iter().filter(|(_, n)| n.anchor >= range.0 && n.anchor < range.1).collect()
}

/// The text of a note block, one note per line.
pub fn notes_text(items: &[(usize, &Note)]) -> String {
    items.iter().map(|(i, n)| format!("{i} {}", n.text)).collect::<Vec<_>>().join("\n")
}

/// Lays out footnotes as a block of `width` below the story text. `None` when there are none.
pub fn footnote_layout(store: &FontStore, content: &TextContent, items: &[(usize, &Note)], width: f64) -> Option<TextLayout> {
    if items.is_empty() {
        return None;
    }
    let mut c = TextContent::new(notes_text(items), TextMode::Area { size: Size::new(width, 1.0e6) });
    c.base = content.base.clone();
    c.base.size = (content.base.size * NOTE_SIZE_RATIO).max(1.0);
    c.paragraph = content.paragraph.clone();
    c.paragraph.drop_cap = None;
    Some(layout_text(store, &c, &FrameSpec { columns: ColumnSpec::default(), auto_size: AutoSize::Height }))
}

/// The story with its endnotes appended (a blank line, then one note per line). Content
/// without endnotes is returned unchanged.
pub fn with_endnotes(content: &TextContent) -> TextContent {
    let items = numbered(content, NoteKind::Endnote);
    if items.is_empty() {
        return content.clone();
    }
    let mut out = content.clone();
    let start = out.text.len() + 2;
    out.text.push_str("\n\n");
    out.text.push_str(&notes_text(&items));
    out.runs.push(StyleRun {
        start,
        end: out.text.len(),
        patch: StylePatch { size: Some((content.base.size * NOTE_SIZE_RATIO).max(1.0)), ..Default::default() },
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::global_fonts;

    fn note(anchor: usize, kind: NoteKind, text: &str) -> Note {
        Note { anchor, kind, text: text.into() }
    }

    #[test]
    fn numbering_follows_anchor_order_per_kind() {
        let mut c = TextContent::new("hello world", TextMode::Point);
        c.notes = vec![note(8, NoteKind::Footnote, "b"), note(2, NoteKind::Footnote, "a"), note(5, NoteKind::Endnote, "e")];
        let f = numbered(&c, NoteKind::Footnote);
        assert_eq!(f.iter().map(|(i, n)| (*i, n.text.as_str())).collect::<Vec<_>>(), vec![(1, "a"), (2, "b")]);
        assert_eq!(footnotes_in(&c, (0, 5)).len(), 1);
        assert_eq!(notes_text(&f), "1 a\n2 b");
    }

    #[test]
    fn endnotes_are_appended_to_the_story() {
        let mut c = TextContent::new("body", TextMode::Point);
        assert_eq!(with_endnotes(&c), c);
        c.notes.push(note(1, NoteKind::Endnote, "see page 3"));
        let e = with_endnotes(&c);
        assert!(e.text.starts_with("body") && e.text.ends_with("1 see page 3"));
        assert_eq!(e.runs.len(), 1);
    }

    #[test]
    fn footnote_block_has_height() {
        let mut c = TextContent::new("hello", TextMode::Point);
        c.notes.push(note(1, NoteKind::Footnote, "a note"));
        let items = footnotes_in(&c, (0, 10));
        let l = footnote_layout(global_fonts(), &c, &items, 200.0).unwrap();
        assert!(l.size.height > 0.0 && !l.glyphs.is_empty());
        assert!(footnote_layout(global_fonts(), &c, &[], 200.0).is_none());
    }
}
