//! Style, threading, wrap, TOC and note commands (Req 37).
//!
//! The style table is a document entity, so `DefineStyle`, `EditStyle`, `ApplyStyle` and
//! `InsertTOC` are [`ModelCommand`]s. Text refers to styles by id and styles are resolved when
//! text is laid out, so `EditStyle` changes every use at once. `ThreadFrames`, `SetTextWrap`
//! and `InsertNote` only touch the scene graph and are serializable [`Command`]s.

use lamina_scene::kurbo::Size;
use lamina_scene::{
    DocumentModel, Node, NodeId, NodeKind, Note, NoteKind, SceneGraph, Style, StyleDef, StyleId, StyleKind, StoryId,
    StyleRange, TextContent, TextMode, TextWrap,
};
use lamina_text::styles::{paragraphs, style_kind, would_cycle};
use lamina_text::thread::{thread_chain, thread_head};
use lamina_text::{global_fonts, toc};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::model_edit::ModelCommand;
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_THREAD_FRAMES: u16 = 680;
pub const KIND_SET_TEXT_WRAP: u16 = 681;
pub const KIND_INSERT_NOTE: u16 = 682;

fn invalid(s: &str) -> CommandError {
    CommandError::Invalid(s.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

fn text_content_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut TextContent> {
    let n = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    if !matches!(n.kind, NodeKind::TextFrame { .. }) {
        return Err(invalid("node is not a text frame"));
    }
    n.text.as_mut().ok_or_else(|| invalid("text frame has no text"))
}

// ---- styles --------------------------------------------------------------------------------

fn check_def(table: &lamina_scene::StyleTable, def: &StyleDef) -> Result<()> {
    for r in &def.grep {
        if style_kind(table, r.style) != Some(StyleKind::Character) {
            return Err(invalid("a GREP style must name an existing Character Style"));
        }
    }
    if def.toc_level.is_some_and(|l| l == 0) {
        return Err(invalid("TOC level starts at 1"));
    }
    let finite = |v: Option<f64>| v.is_none_or(f64::is_finite);
    let t = &def.text;
    if t.size.is_some_and(|s| !s.is_finite() || s <= 0.0) || !finite(t.tracking) || !finite(t.baseline_shift) {
        return Err(invalid("style values are not valid"));
    }
    Ok(())
}

/// Adds a style to the table.
#[derive(Clone, Debug, PartialEq)]
pub struct DefineStyle {
    pub name: String,
    pub kind: StyleKind,
    pub based_on: Option<StyleId>,
    pub def: StyleDef,
    created: Option<StyleId>,
}

impl DefineStyle {
    pub fn new(name: impl Into<String>, kind: StyleKind, based_on: Option<StyleId>, def: StyleDef) -> Self {
        Self { name: name.into(), kind, based_on, def, created: None }
    }

    /// Id of the style after `apply`.
    pub fn created_id(&self) -> Option<StyleId> {
        self.created
    }
}

impl ModelCommand for DefineStyle {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(invalid("style name is empty"));
        }
        if let Some(p) = self.based_on {
            if style_kind(&m.styles, p) != Some(self.kind) {
                return Err(invalid("a style can only be based on an existing style of the same kind"));
            }
        }
        check_def(&m.styles, &self.def)?;
        let id = match self.created {
            Some(id) => id,
            None => StyleId(m.alloc_entity_id()),
        };
        m.styles.styles.push(Style { id, name: self.name.clone(), kind: self.kind, based_on: self.based_on, def: self.def.clone() });
        self.created = Some(id);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.created.ok_or_else(not_applied)?;
        m.styles.styles.retain(|s| s.id != id);
        Ok(())
    }
}

/// Changes a style. Every text that uses it (directly or through `based_on`) follows.
#[derive(Clone, Debug, PartialEq)]
pub struct EditStyle {
    pub id: StyleId,
    pub name: Option<String>,
    /// `Some(None)` removes the parent.
    pub based_on: Option<Option<StyleId>>,
    pub def: Option<StyleDef>,
    old: Option<Style>,
}

impl EditStyle {
    pub fn new(id: StyleId) -> Self {
        Self { id, name: None, based_on: None, def: None, old: None }
    }
}

impl ModelCommand for EditStyle {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let at = m.styles.styles.iter().position(|s| s.id == self.id).ok_or_else(|| invalid("style does not exist"))?;
        if self.name.as_ref().is_some_and(|n| n.trim().is_empty()) {
            return Err(invalid("style name is empty"));
        }
        let kind = m.styles.styles[at].kind;
        if let Some(Some(p)) = self.based_on {
            if style_kind(&m.styles, p) != Some(kind) {
                return Err(invalid("a style can only be based on an existing style of the same kind"));
            }
            if would_cycle(&m.styles, self.id, Some(p)) {
                return Err(invalid("style inheritance would form a cycle"));
            }
        }
        if let Some(d) = &self.def {
            check_def(&m.styles, d)?;
        }
        let s = &mut m.styles.styles[at];
        self.old = Some(s.clone());
        if let Some(n) = &self.name {
            s.name = n.clone();
        }
        if let Some(b) = self.based_on {
            s.based_on = b;
        }
        if let Some(d) = &self.def {
            s.def = d.clone();
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        let s = m.styles.styles.iter_mut().find(|s| s.id == self.id).ok_or_else(|| invalid("style does not exist"))?;
        *s = old;
        Ok(())
    }
}

/// Removes `s..e` from `ranges`, keeping the parts outside it.
fn subtract(ranges: &[StyleRange], s: usize, e: usize) -> Vec<StyleRange> {
    let mut out = Vec::new();
    for r in ranges {
        if r.end <= s || r.start >= e {
            out.push(*r);
            continue;
        }
        if r.start < s {
            out.push(StyleRange { start: r.start, end: s, style: r.style });
        }
        if r.end > e {
            out.push(StyleRange { start: e, end: r.end, style: r.style });
        }
    }
    out
}

type StyleRefs = (Vec<StyleRange>, Vec<StyleRange>, Option<StyleId>);

/// Applies a style to a text frame: a Paragraph Style to the paragraphs touched by `range`
/// (the whole story when `None`), a Character Style to `range`, an Object Style to the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ApplyStyle {
    pub frame: NodeId,
    pub style: StyleId,
    pub range: Option<(usize, usize)>,
    old: Option<StyleRefs>,
}

impl ApplyStyle {
    pub fn new(frame: NodeId, style: StyleId, range: Option<(usize, usize)>) -> Self {
        Self { frame, style, range, old: None }
    }
}

impl ModelCommand for ApplyStyle {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let kind = style_kind(&m.styles, self.style).ok_or_else(|| invalid("style does not exist"))?;
        let content = text_content_mut(&mut m.graph, self.frame)?;
        let len = content.text.len();
        let (s, e) = self.range.unwrap_or((0, len));
        if s > e || e > len || !content.text.is_char_boundary(s) || !content.text.is_char_boundary(e) {
            return Err(invalid("style range is out of bounds"));
        }
        let old = (content.para_styles.clone(), content.char_styles.clone(), content.object_style);
        match kind {
            StyleKind::Object => content.object_style = Some(self.style),
            StyleKind::Character => {
                if s == e {
                    return Err(invalid("a Character Style needs a non-empty range"));
                }
                content.char_styles = subtract(&content.char_styles, s, e);
                content.char_styles.push(StyleRange { start: s, end: e, style: self.style });
            }
            StyleKind::Paragraph => {
                let paras = paragraphs(content);
                let starts: Vec<usize> = paras.iter().map(|p| p.0).collect();
                let first = starts.iter().rposition(|&p| p <= s).unwrap_or(0);
                let last = starts.iter().rposition(|&p| p < e.max(s + 1)).unwrap_or(first).max(first);
                let ps = starts.get(first).copied().unwrap_or(0);
                let pe = starts.get(last + 1).copied().unwrap_or(len);
                content.para_styles = subtract(&content.para_styles, ps, pe.max(ps + 1));
                content.para_styles.push(StyleRange { start: ps, end: pe.max(ps + 1), style: self.style });
            }
        }
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (para, chars, object) = self.old.clone().ok_or_else(not_applied)?;
        let c = text_content_mut(&mut m.graph, self.frame)?;
        c.para_styles = para;
        c.char_styles = chars;
        c.object_style = object;
        Ok(())
    }
}

// ---- threading -----------------------------------------------------------------------------

fn is_area_frame(g: &SceneGraph, id: NodeId) -> bool {
    g.get(id).is_some_and(|n| matches!(n.kind, NodeKind::TextFrame { .. }) && matches!(n.text.as_ref().map(|t| &t.mode), Some(TextMode::Area { .. })))
}

fn set_next(g: &mut SceneGraph, id: NodeId, next: Option<NodeId>) {
    if let Some(NodeKind::TextFrame { thread_next, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
        *thread_next = next;
    }
}

fn set_story(g: &mut SceneGraph, id: NodeId, story_id: StoryId) {
    if let Some(NodeKind::TextFrame { story, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
        *story = story_id;
    }
}

fn story_of(g: &SceneGraph, id: NodeId) -> Option<StoryId> {
    match g.get(id).map(|n| &n.kind) {
        Some(NodeKind::TextFrame { story, .. }) => Some(*story),
        _ => None,
    }
}

/// Links the text frame `from` to `to` (or, with `to: None`, ends the thread after `from`).
/// The story of the head frame then flows into `to`. Both frames need area text; the area gives
/// each frame its size. `to` must not already continue another frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadFrames {
    pub from: NodeId,
    pub to: Option<NodeId>,
    old: Option<ThreadUndo>,
}

/// Previous `thread_next` of the source frame and the previous story of each affected frame.
type ThreadUndo = (Option<NodeId>, Vec<(NodeId, StoryId)>);

impl ThreadFrames {
    pub fn new(from: NodeId, to: Option<NodeId>) -> Self {
        Self { from, to, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for ThreadFrames {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !is_area_frame(g, self.from) {
            return Err(invalid("only area text frames can be threaded"));
        }
        let old_next = match g.get(self.from).map(|n| &n.kind) {
            Some(NodeKind::TextFrame { thread_next, .. }) => *thread_next,
            _ => None,
        };
        if let Some(to) = self.to {
            if !is_area_frame(g, to) || to == self.from {
                return Err(invalid("the target must be another area text frame"));
            }
            if old_next.is_some() && old_next != Some(to) {
                return Err(invalid("the frame is already threaded; break the thread first"));
            }
            if thread_head(g, to) != to && old_next != Some(to) {
                return Err(invalid("the target already continues another frame"));
            }
            if thread_head(g, self.from) == to {
                return Err(invalid("threading would form a cycle"));
            }
        }
        let head = thread_head(g, self.from);
        let mut ids = thread_chain(g, head);
        for start in [old_next, self.to].into_iter().flatten() {
            for id in thread_chain(g, start) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        let old_stories: Vec<(NodeId, StoryId)> = ids.iter().filter_map(|id| story_of(g, *id).map(|s| (*id, s))).collect();
        set_next(g, self.from, self.to);
        for id in &ids {
            let h = thread_head(g, *id);
            set_story(g, *id, StoryId(h.0));
        }
        self.old = Some((old_next, old_stories));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (old_next, stories) = self.old.clone().ok_or_else(not_applied)?;
        set_next(g, self.from, old_next);
        for (id, s) in stories {
            set_story(g, id, s);
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_THREAD_FRAMES, self)
    }
}

// ---- text wrap -----------------------------------------------------------------------------

/// Sets how text of other frames wraps around a node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetTextWrap {
    pub id: NodeId,
    pub wrap: TextWrap,
    old: Option<TextWrap>,
}

impl SetTextWrap {
    pub fn new(id: NodeId, wrap: TextWrap) -> Self {
        Self { id, wrap, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetTextWrap {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if self.id == g.root() {
            return Err(lamina_scene::SceneError::RootImmutable.into());
        }
        if !self.wrap.offset.is_finite() || self.wrap.offset < 0.0 {
            return Err(invalid("wrap offset must be a finite, non-negative number"));
        }
        let n = g.get_mut(self.id).ok_or(CommandError::MissingNode(self.id))?;
        self.old = Some(std::mem::replace(&mut n.text_wrap, self.wrap));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        g.get_mut(self.id).ok_or(CommandError::MissingNode(self.id))?.text_wrap = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_TEXT_WRAP, self)
    }
}

// ---- notes ---------------------------------------------------------------------------------

/// Adds a footnote or endnote anchored at byte `anchor` of the story text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InsertNote {
    pub frame: NodeId,
    pub anchor: usize,
    pub kind: NoteKind,
    pub text: String,
}

impl InsertNote {
    pub fn new(frame: NodeId, anchor: usize, kind: NoteKind, text: impl Into<String>) -> Self {
        Self { frame, anchor, kind, text: text.into() }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for InsertNote {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let c = text_content_mut(g, self.frame)?;
        if self.anchor > c.text.len() || !c.text.is_char_boundary(self.anchor) {
            return Err(invalid("note anchor is out of bounds"));
        }
        if self.text.trim().is_empty() {
            return Err(invalid("note text is empty"));
        }
        c.notes.push(Note { anchor: self.anchor, kind: self.kind, text: self.text.clone() });
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let c = text_content_mut(g, self.frame)?;
        let at = c
            .notes
            .iter()
            .rposition(|n| n.anchor == self.anchor && n.kind == self.kind && n.text == self.text)
            .ok_or_else(not_applied)?;
        c.notes.remove(at);
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_INSERT_NOTE, self)
    }
}

// ---- table of contents ---------------------------------------------------------------------

/// Inserts a Table of Contents frame built from the marked paragraph styles of the story at
/// `head`. Page numbers are settled by up to three layout passes.
#[derive(Clone, Debug, PartialEq)]
pub struct InsertToc {
    pub head: NodeId,
    pub parent: NodeId,
    pub index: usize,
    pub name: String,
    pub size: Size,
    inserted: Option<NodeId>,
    removed: Option<SubtreeData>,
    result: Option<(usize, bool)>,
}

impl InsertToc {
    pub fn new(head: NodeId, parent: NodeId, index: usize, name: impl Into<String>, size: Size) -> Self {
        Self { head, parent, index, name: name.into(), size, inserted: None, removed: None, result: None }
    }

    /// The inserted frame.
    pub fn inserted_id(&self) -> Option<NodeId> {
        self.inserted
    }

    /// Layout passes used and whether the page numbers settled.
    pub fn outcome(&self) -> Option<(usize, bool)> {
        self.result
    }
}

impl ModelCommand for InsertToc {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if !is_area_frame(&m.graph, self.head) {
            return Err(invalid("the story head must be an area text frame"));
        }
        if !(self.size.width.is_finite() && self.size.height.is_finite() && self.size.width > 0.0 && self.size.height > 0.0) {
            return Err(invalid("TOC frame size is not valid"));
        }
        let id = if let Some(sub) = self.removed.clone() {
            m.graph.restore(sub.into())?;
            self.removed = None;
            self.inserted.ok_or_else(not_applied)?
        } else {
            let mut node = Node::new(
                self.name.clone(),
                NodeKind::TextFrame { story: StoryId(0), column: Default::default(), auto_size: Default::default(), thread_next: None },
            );
            node.text = Some(TextContent::new("", TextMode::Area { size: self.size }));
            let id = m.graph.insert(self.parent, self.index, node)?;
            set_story(&mut m.graph, id, StoryId(id.0));
            id
        };
        match toc::build_toc(global_fonts(), &mut m.graph, &m.styles, self.head, id) {
            Some(r) => {
                self.result = Some((r.passes, r.stable));
                self.inserted = Some(id);
                Ok(())
            }
            None => {
                let _ = m.graph.remove(id);
                Err(invalid("could not build the table of contents"))
            }
        }
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.inserted.ok_or_else(not_applied)?;
        self.removed = Some(m.graph.remove(id)?.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{AutoSize, ColumnSpec, ParagraphPatch, Rgba, StylePatch, WrapMode};

    fn model_with_frame(text: &str, w: f64, h: f64) -> (DocumentModel, NodeId, NodeId) {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let board = m.graph.insert(root, 0, Node::artboard("A", Size::new(800.0, 800.0))).unwrap();
        let mut n = Node::new("T", NodeKind::TextFrame { story: StoryId(0), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None });
        n.text = Some(TextContent::new(text, TextMode::Area { size: Size::new(w, h) }));
        let id = m.graph.insert(board, 0, n).unwrap();
        set_story(&mut m.graph, id, StoryId(id.0));
        (m, board, id)
    }

    fn size_def(size: f64) -> StyleDef {
        StyleDef { text: StylePatch { size: Some(size), ..Default::default() }, ..Default::default() }
    }

    fn layout_width(m: &DocumentModel, id: NodeId) -> f64 {
        let l = lamina_text::layout_thread(global_fonts(), &m.graph, id, &m.styles).unwrap();
        l.frames[0].layout.glyphs.iter().map(|g| g.size).fold(0.0, f64::max)
    }

    #[test]
    fn define_apply_edit_style_updates_all_users() {
        let (mut m, board, a) = model_with_frame("Heading\nbody text", 300.0, 200.0);
        let mut n = Node::new("T2", NodeKind::TextFrame { story: StoryId(0), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None });
        n.text = Some(TextContent::new("Another", TextMode::Area { size: Size::new(300.0, 200.0) }));
        let b = m.graph.insert(board, 1, n).unwrap();

        let mut def = DefineStyle::new("H", StyleKind::Paragraph, None, size_def(20.0));
        def.apply(&mut m).unwrap();
        let sid = def.created_id().unwrap();
        for f in [a, b] {
            ApplyStyle::new(f, sid, Some((0, 3))).apply(&mut m).unwrap();
        }
        assert_eq!(layout_width(&m, a), 20.0);
        assert_eq!(layout_width(&m, b), 20.0);

        let mut edit = EditStyle::new(sid);
        edit.def = Some(size_def(40.0));
        edit.apply(&mut m).unwrap();
        assert_eq!((layout_width(&m, a), layout_width(&m, b)), (40.0, 40.0), "both users follow the edit");
        edit.revert(&mut m).unwrap();
        assert_eq!(layout_width(&m, a), 20.0);

        // The paragraph style covers the first paragraph only.
        let c = m.graph.get(a).unwrap().text.as_ref().unwrap();
        assert_eq!(c.para_styles.len(), 1);
        assert_eq!(c.para_styles[0].start, 0);

        def.revert(&mut m).unwrap();
        assert!(m.styles.styles.is_empty());
        def.apply(&mut m).unwrap();
        assert_eq!(def.created_id(), Some(sid), "redo keeps the id");
    }

    #[test]
    fn style_validation_rejects_cycles_and_bad_references() {
        let (mut m, _, a) = model_with_frame("text", 300.0, 200.0);
        let mut s1 = DefineStyle::new("A", StyleKind::Paragraph, None, StyleDef::default());
        s1.apply(&mut m).unwrap();
        let id1 = s1.created_id().unwrap();
        let mut s2 = DefineStyle::new("B", StyleKind::Paragraph, Some(id1), StyleDef::default());
        s2.apply(&mut m).unwrap();
        let id2 = s2.created_id().unwrap();
        let mut cyc = EditStyle::new(id1);
        cyc.based_on = Some(Some(id2));
        assert!(cyc.apply(&mut m).is_err());
        assert!(DefineStyle::new("C", StyleKind::Character, Some(id1), StyleDef::default()).apply(&mut m).is_err(), "kind mismatch");
        let bad_grep = StyleDef { grep: vec![lamina_scene::GrepRule { pattern: "x".into(), style: id1 }], ..Default::default() };
        assert!(DefineStyle::new("D", StyleKind::Paragraph, None, bad_grep).apply(&mut m).is_err(), "grep needs a character style");
        assert!(ApplyStyle::new(a, StyleId(999), None).apply(&mut m).is_err());
        assert!(ApplyStyle::new(a, id1, Some((0, 99))).apply(&mut m).is_err());
        // Character style, object style and undo.
        let mut cs = DefineStyle::new("Red", StyleKind::Character, None, StyleDef { text: StylePatch { fill: Some(Rgba::BLACK), ..Default::default() }, ..Default::default() });
        cs.apply(&mut m).unwrap();
        let mut ap = ApplyStyle::new(a, cs.created_id().unwrap(), Some((0, 2)));
        ap.apply(&mut m).unwrap();
        assert_eq!(m.graph.get(a).unwrap().text.as_ref().unwrap().char_styles.len(), 1);
        ap.revert(&mut m).unwrap();
        assert!(m.graph.get(a).unwrap().text.as_ref().unwrap().char_styles.is_empty());
        let mut os = DefineStyle::new("Obj", StyleKind::Object, None, StyleDef { paragraph: ParagraphPatch { space_after: Some(3.0), ..Default::default() }, ..Default::default() });
        os.apply(&mut m).unwrap();
        ApplyStyle::new(a, os.created_id().unwrap(), None).apply(&mut m).unwrap();
        assert_eq!(m.graph.get(a).unwrap().text.as_ref().unwrap().object_style, os.created_id());
    }

    #[test]
    fn thread_frames_links_updates_story_and_undoes() {
        let (mut m, board, a) = model_with_frame("some story text", 100.0, 50.0);
        let mk = |m: &mut DocumentModel| {
            let mut n = Node::new("B", NodeKind::TextFrame { story: StoryId(0), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None });
            n.text = Some(TextContent::new("", TextMode::Area { size: Size::new(100.0, 50.0) }));
            let id = m.graph.insert(board, 0, n).unwrap();
            set_story(&mut m.graph, id, StoryId(id.0));
            id
        };
        let (b, c) = (mk(&mut m), mk(&mut m));
        let before = m.graph.clone();
        let g = &mut m.graph;
        let mut t1 = ThreadFrames::new(a, Some(b));
        t1.apply(g).unwrap();
        let mut t2 = ThreadFrames::new(b, Some(c));
        t2.apply(g).unwrap();
        assert_eq!(thread_chain(g, a), vec![a, b, c]);
        assert_eq!(story_of(g, c), Some(StoryId(a.0)));
        assert!(ThreadFrames::new(c, Some(a)).apply(g).is_err(), "cycle");
        assert!(ThreadFrames::new(a, Some(c)).apply(g).is_err(), "already threaded");
        let mut cut = ThreadFrames::new(a, None);
        cut.apply(g).unwrap();
        assert_eq!(thread_chain(g, a), vec![a]);
        assert_eq!(story_of(g, c), Some(StoryId(b.0)), "tail becomes its own story");
        cut.revert(g).unwrap();
        assert_eq!(thread_chain(g, a), vec![a, b, c]);
        t2.revert(g).unwrap();
        t1.revert(g).unwrap();
        assert_eq!(g.get(a), before.get(a));
        assert_eq!(g.get(c), before.get(c));
        let rec = Command::serialize(&t1);
        assert_eq!(rec.kind, KIND_THREAD_FRAMES);
        assert_eq!(ThreadFrames::from_record(&rec).unwrap(), t1);
    }

    #[test]
    fn text_edits_move_style_ranges_and_notes() {
        let (mut m, _, a) = model_with_frame("abc\ndef", 100.0, 50.0);
        let mut sd = DefineStyle::new("P", StyleKind::Paragraph, None, StyleDef::default());
        sd.apply(&mut m).unwrap();
        ApplyStyle::new(a, sd.created_id().unwrap(), Some((4, 7))).apply(&mut m).unwrap();
        InsertNote::new(a, 6, NoteKind::Footnote, "n").apply(&mut m.graph).unwrap();
        let mut edit = crate::EditText::new(a, 0, 0, "XY");
        edit.apply(&mut m.graph).unwrap();
        let c = m.graph.get(a).unwrap().text.as_ref().unwrap();
        assert_eq!((c.para_styles[0].start, c.para_styles[0].end), (6, 9));
        assert_eq!(c.notes[0].anchor, 8);
        edit.revert(&mut m.graph).unwrap();
        let c = m.graph.get(a).unwrap().text.as_ref().unwrap();
        assert_eq!((c.para_styles[0].start, c.notes[0].anchor), (4, 6));
    }

    #[test]
    fn text_wrap_and_notes_round_trip() {
        let (mut m, _, a) = model_with_frame("hello world", 100.0, 50.0);
        let g = &mut m.graph;
        let w = TextWrap { mode: WrapMode::BoundingBox, offset: 6.0 };
        let mut cmd = SetTextWrap::new(a, w);
        cmd.apply(g).unwrap();
        assert_eq!(g.get(a).unwrap().text_wrap, w);
        assert!(SetTextWrap::new(a, TextWrap { mode: WrapMode::Contour, offset: -1.0 }).apply(g).is_err());
        cmd.revert(g).unwrap();
        assert_eq!(g.get(a).unwrap().text_wrap, TextWrap::default());
        assert_eq!(SetTextWrap::from_record(&Command::serialize(&cmd)).unwrap(), cmd);

        let mut note = InsertNote::new(a, 5, NoteKind::Footnote, "n");
        note.apply(g).unwrap();
        assert_eq!(g.get(a).unwrap().text.as_ref().unwrap().notes.len(), 1);
        assert!(InsertNote::new(a, 99, NoteKind::Endnote, "x").apply(g).is_err());
        assert!(InsertNote::new(a, 1, NoteKind::Endnote, " ").apply(g).is_err());
        note.revert(g).unwrap();
        assert!(g.get(a).unwrap().text.as_ref().unwrap().notes.is_empty());
        assert_eq!(InsertNote::from_record(&Command::serialize(&note)).unwrap(), note);
    }

    #[test]
    fn insert_toc_collects_marked_paragraphs_and_undoes() {
        let (mut m, board, a) = model_with_frame("Intro\nbody\nChapter two\nmore", 300.0, 300.0);
        let mut h = DefineStyle::new("H1", StyleKind::Paragraph, None, StyleDef { toc_level: Some(1), ..Default::default() });
        h.apply(&mut m).unwrap();
        let hid = h.created_id().unwrap();
        ApplyStyle::new(a, hid, Some((0, 5))).apply(&mut m).unwrap();
        ApplyStyle::new(a, hid, Some((11, 22))).apply(&mut m).unwrap();
        let mut toc = InsertToc::new(a, board, 1, "TOC", Size::new(200.0, 100.0));
        toc.apply(&mut m).unwrap();
        let id = toc.inserted_id().unwrap();
        let text = m.graph.get(id).unwrap().text.as_ref().unwrap().text.clone();
        assert!(text.contains("Intro") && text.contains("Chapter two"), "{text}");
        assert!(!text.contains("body"));
        let (passes, _) = toc.outcome().unwrap();
        assert!((1..=3).contains(&passes));
        toc.revert(&mut m).unwrap();
        assert!(m.graph.get(id).is_none());
        toc.apply(&mut m).unwrap();
        assert!(m.graph.get(id).is_some(), "redo restores the same id");
    }
}
