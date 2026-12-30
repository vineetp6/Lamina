//! Threaded text frames (Req 37.4, 35.4, 37.7).
//!
//! A story is the text of its head frame (`StoryId` = head node id). It flows through the
//! frames reached by `thread_next`, each frame's columns in order. Frame `i` shows the byte
//! range `ranges[i]`; the ranges are contiguous and together cover the whole story, so the
//! text across frames equals the story. The story is overset when text remains after the last
//! frame.
//!
//! Each frame below the head needs a `TextContent` whose mode is `Area`; that mode gives the
//! frame size. Its own text is not shown while it is threaded.

use kurbo::Size;
use lamina_scene::{AutoSize, ColumnSpec, NodeId, NodeKind, SceneGraph, StyleRun, StyleTable, TextContent, TextMode};

use crate::fonts::FontStore;
use crate::layout::{layout_text, FrameSpec, TextLayout};
use crate::notes;
use crate::styles::resolve_content;
use crate::wrap::{frame_exclusions, layout_wrapped, Exclusion};

/// Longest thread that is followed.
const MAX_FRAMES: usize = 1024;
/// Footnote reservation passes per frame.
const NOTE_PASSES: usize = 6;
const EPS: f64 = 1e-6;

/// One frame of a thread.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameDesc {
    pub id: NodeId,
    pub columns: ColumnSpec,
    pub size: Size,
    /// Wrap exclusions in the frame's coordinates.
    pub exclusions: Vec<Exclusion>,
}

/// Everything a threaded layout depends on. Equal inputs give equal layouts, so renderers
/// can use it as a cache key.
#[derive(Clone, Debug, PartialEq)]
pub struct StoryInput {
    /// Content with styles already resolved (see [`resolve_content`]).
    pub content: TextContent,
    pub frames: Vec<FrameDesc>,
}

/// Footnotes set at the bottom of a frame.
#[derive(Clone, Debug)]
pub struct FootnoteBlock {
    pub layout: TextLayout,
    /// Top edge of the block in the frame.
    pub top: f64,
}

/// The part of the story shown in one frame. Glyph clusters and line offsets are offsets in
/// [`ThreadedLayout::text`].
#[derive(Clone, Debug)]
pub struct ThreadedFrame {
    pub id: NodeId,
    pub layout: TextLayout,
    /// Byte range of the story shown in this frame.
    pub range: (usize, usize),
    pub footnotes: Option<FootnoteBlock>,
}

#[derive(Clone, Debug)]
pub struct ThreadedLayout {
    pub frames: Vec<ThreadedFrame>,
    /// Text remains after the last frame (Req 35.4).
    pub overset: bool,
    /// The story text, including appended endnotes.
    pub text: String,
}

/// The frames of the thread that starts at `head`, in order. Stops at a missing or
/// non-text node and at a cycle.
pub fn thread_chain(g: &SceneGraph, head: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut cur = Some(head);
    while let Some(id) = cur {
        if out.contains(&id) || out.len() >= MAX_FRAMES {
            break;
        }
        match g.get(id).map(|n| &n.kind) {
            Some(NodeKind::TextFrame { thread_next, .. }) => {
                out.push(id);
                cur = *thread_next;
            }
            _ => break,
        }
    }
    out
}

/// The head of the thread that `id` belongs to.
pub fn thread_head(g: &SceneGraph, id: NodeId) -> NodeId {
    let mut cur = id;
    for _ in 0..MAX_FRAMES {
        let prev = g
            .iter()
            .find(|n| matches!(&n.kind, NodeKind::TextFrame { thread_next: Some(t), .. } if *t == cur))
            .map(|n| n.id);
        match prev {
            Some(p) if p != id => cur = p,
            _ => break,
        }
    }
    cur
}

/// Whether `id` is a frame that continues another frame's story.
pub fn is_thread_member(g: &SceneGraph, id: NodeId) -> bool {
    thread_head(g, id) != id
}

/// Builds the layout input for the thread at `head`. `None` when `head` is not a text frame
/// with area text.
pub fn story_input(g: &SceneGraph, head: NodeId, styles: &StyleTable) -> Option<StoryInput> {
    let node = g.get(head)?;
    let content = node.text.as_ref()?;
    if !matches!(node.kind, NodeKind::TextFrame { .. }) || !matches!(content.mode, TextMode::Area { .. }) {
        return None;
    }
    let chain = thread_chain(g, head);
    let mut frames = Vec::new();
    for id in &chain {
        let n = g.get(*id)?;
        let NodeKind::TextFrame { column, .. } = &n.kind else { return None };
        let size = match n.text.as_ref().map(|t| &t.mode) {
            Some(TextMode::Area { size }) => *size,
            _ => Size::ZERO,
        };
        frames.push(FrameDesc { id: *id, columns: *column, size, exclusions: frame_exclusions(g, *id, &chain) });
    }
    Some(StoryInput { content: resolve_content(styles, content), frames })
}

fn slice(content: &TextContent, from: usize, size: Size) -> TextContent {
    let mut s = content.clone();
    s.text = content.text[from..].to_string();
    s.runs = content
        .runs
        .iter()
        .filter(|r| r.end > from)
        .map(|r| StyleRun { start: r.start.max(from) - from, end: r.end - from, patch: r.patch.clone() })
        .collect();
    s.mode = TextMode::Area { size };
    if from > 0 {
        s.paragraph.drop_cap = None;
    }
    s.notes.clear();
    s.para_styles.clear();
    s.char_styles.clear();
    s
}

fn lay_frame(store: &FontStore, content: &TextContent, from: usize, frame: &FrameDesc, height: f64) -> TextLayout {
    let size = Size::new(frame.size.width, height.max(0.0));
    let sub = slice(content, from, size);
    if frame.exclusions.is_empty() {
        layout_text(store, &sub, &FrameSpec { columns: frame.columns, auto_size: AutoSize::Fixed })
    } else {
        layout_wrapped(store, &sub, frame.columns, size, &frame.exclusions)
    }
}

/// Offset where the next frame starts: the first line that did not fit, else the end.
fn next_offset(lay: &TextLayout, from: usize, len: usize) -> usize {
    match lay.lines.iter().find(|l| !l.visible) {
        Some(l) => (from + l.start).min(len),
        None => len,
    }
}

fn shift(mut lay: TextLayout, by: usize) -> TextLayout {
    for g in &mut lay.glyphs {
        g.cluster += by;
    }
    for l in &mut lay.lines {
        l.start += by;
        l.end += by;
    }
    lay
}

/// Lays out a story through its frames.
pub fn layout_story(store: &FontStore, input: &StoryInput) -> ThreadedLayout {
    let content = notes::with_endnotes(&input.content);
    let len = content.text.len();
    let mut offset = 0usize;
    let mut frames = Vec::new();
    let n = input.frames.len();
    for (i, frame) in input.frames.iter().enumerate() {
        let last = i + 1 == n;
        let mut reserve = 0.0f64;
        let mut result: Option<(TextLayout, usize, Option<FootnoteBlock>)> = None;
        for pass in 0..NOTE_PASSES {
            let lay = lay_frame(store, &content, offset, frame, frame.size.height - reserve);
            let next = next_offset(&lay, offset, len);
            // Footnotes anchored in this frame's text. The last frame also takes anchors at the end.
            let hi = if last && next >= len { len + 1 } else { next };
            let items = notes::footnotes_in(&content, (offset, hi));
            let block = notes::footnote_layout(store, &content, &items, frame.size.width);
            let need = block.as_ref().map_or(0.0, |b| b.size.height).min(frame.size.height);
            let fits = need <= reserve + EPS;
            if fits || pass + 1 == NOTE_PASSES {
                let top = (frame.size.height - need).max(0.0);
                result = Some((lay, next, block.map(|layout| FootnoteBlock { layout, top })));
                break;
            }
            reserve = need;
        }
        let Some((lay, next, block)) = result else { continue };
        frames.push(ThreadedFrame { id: frame.id, layout: shift(lay, offset), range: (offset, next), footnotes: block });
        offset = next;
    }
    ThreadedLayout { frames, overset: offset < len, text: content.text }
}

/// Convenience: input plus layout for the thread at `head`.
pub fn layout_thread(store: &FontStore, g: &SceneGraph, head: NodeId, styles: &StyleTable) -> Option<ThreadedLayout> {
    Some(layout_story(store, &story_input(g, head, styles)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::global_fonts;
    use lamina_scene::{Node, Note, NoteKind, StoryId};

    fn frame(g: &mut SceneGraph, parent: NodeId, text: &str, w: f64, h: f64) -> NodeId {
        let mut n = Node::new("T", NodeKind::TextFrame { story: StoryId(0), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None });
        let mut c = TextContent::new(text, TextMode::Area { size: Size::new(w, h) });
        c.base.size = 12.0;
        n.text = Some(c);
        g.insert(parent, 0, n).unwrap()
    }

    fn thread(g: &mut SceneGraph, a: NodeId, b: NodeId) {
        if let Some(NodeKind::TextFrame { thread_next, .. }) = g.get_mut(a).map(|n| &mut n.kind) {
            *thread_next = Some(b);
        }
    }

    fn story() -> String {
        (0..40).map(|i| format!("Line number {i} of the story")).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn story_flows_through_frames_without_loss() {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(800.0, 800.0))).unwrap();
        let text = story();
        let a = frame(&mut g, board, &text, 200.0, 100.0);
        let b = frame(&mut g, board, "", 200.0, 100.0);
        let c = frame(&mut g, board, "", 200.0, 100.0);
        thread(&mut g, a, b);
        thread(&mut g, b, c);
        assert_eq!(thread_chain(&g, a), vec![a, b, c]);
        assert_eq!(thread_head(&g, c), a);
        assert!(is_thread_member(&g, b) && !is_thread_member(&g, a));
        let t = layout_thread(global_fonts(), &g, a, &StyleTable::default()).unwrap();
        assert_eq!(t.frames.len(), 3);
        let joined: String = t.frames.iter().map(|f| &text[f.range.0..f.range.1]).collect();
        let shown = t.frames.last().unwrap().range.1;
        assert_eq!(joined, text[..shown], "frame ranges are contiguous from the story start");
        assert!(shown < text.len());
        assert!(t.frames[0].layout.glyphs.len() > 10 && t.frames[1].layout.glyphs.len() > 10);
        assert!(t.overset, "40 lines do not fit three frames of 100 units");
        // Every glyph cluster lies inside its frame's range.
        for f in &t.frames {
            assert!(f.layout.glyphs.iter().all(|g| g.cluster >= f.range.0 && g.cluster < f.range.1.max(f.range.0 + 1)));
        }
    }

    #[test]
    fn not_overset_when_the_last_frame_holds_the_rest() {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(800.0, 800.0))).unwrap();
        let a = frame(&mut g, board, "one\ntwo\nthree\nfour\nfive\nsix", 200.0, 40.0);
        let b = frame(&mut g, board, "", 200.0, 400.0);
        thread(&mut g, a, b);
        let t = layout_thread(global_fonts(), &g, a, &StyleTable::default()).unwrap();
        assert!(!t.overset);
        let joined: String = t.frames.iter().map(|f| &t.text[f.range.0..f.range.1]).collect();
        assert_eq!(joined, t.text, "frames together show the whole story");
        let single = {
            let mut g2 = g.clone();
            thread(&mut g2, a, a);
            layout_thread(global_fonts(), &g2, a, &StyleTable::default()).unwrap()
        };
        assert_eq!(single.frames.len(), 1, "self-thread cycle is cut");
        assert!(single.overset);
    }

    #[test]
    fn footnotes_reserve_space_at_the_frame_bottom() {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(800.0, 800.0))).unwrap();
        let a = frame(&mut g, board, "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight", 200.0, 120.0);
        let plain = layout_thread(global_fonts(), &g, a, &StyleTable::default()).unwrap();
        let plain_visible = plain.frames[0].layout.lines.iter().filter(|l| l.visible).count();
        g.get_mut(a).unwrap().text.as_mut().unwrap().notes.push(Note { anchor: 2, kind: NoteKind::Footnote, text: "a footnote".into() });
        let t = layout_thread(global_fonts(), &g, a, &StyleTable::default()).unwrap();
        let block = t.frames[0].footnotes.as_ref().expect("footnote block");
        assert!(block.top > 0.0 && block.top < 120.0);
        let visible = t.frames[0].layout.lines.iter().filter(|l| l.visible).count();
        assert!(visible < plain_visible, "footnote takes lines away: {visible} vs {plain_visible}");
        let last_baseline = t.frames[0].layout.lines.iter().filter(|l| l.visible).map(|l| l.baseline).fold(0.0, f64::max);
        assert!(last_baseline <= block.top + 1.0);
    }

    #[test]
    fn endnotes_join_the_story_end() {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(800.0, 800.0))).unwrap();
        let a = frame(&mut g, board, "body text", 300.0, 300.0);
        g.get_mut(a).unwrap().text.as_mut().unwrap().notes.push(Note { anchor: 4, kind: NoteKind::Endnote, text: "end note".into() });
        let t = layout_thread(global_fonts(), &g, a, &StyleTable::default()).unwrap();
        assert!(t.text.starts_with("body text") && t.text.ends_with("1 end note"));
        assert!(!t.overset);
    }
}
