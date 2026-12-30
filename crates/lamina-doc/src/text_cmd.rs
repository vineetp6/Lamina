//! Text commands (Req 35, 36): create a text frame, edit its text, style a range and convert
//! it to outlines. Every command is one undoable, serializable graph edit.

use lamina_scene::kurbo::Affine;
use lamina_scene::lamina_geom::SubPath;
use lamina_scene::{
    AutoSize, ColumnSpec, Fill, Node, NodeId, NodeKind, Rgba, SceneGraph, StoryId, StylePatch, StyleRun, TextContent,
    TextMode,
};
use lamina_text::{global_fonts, layout_text, layout_to_subpaths, FrameSpec};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_CREATE_TEXT_FRAME: u16 = 560;
pub const KIND_EDIT_TEXT: u16 = 561;
pub const KIND_SET_TEXT_STYLE_RUN: u16 = 562;
pub const KIND_CONVERT_TO_OUTLINES: u16 = 563;

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn text_node(g: &mut SceneGraph, id: NodeId) -> Result<&mut Node> {
    let n = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    if matches!(n.kind, NodeKind::TextFrame { .. }) && n.text.is_some() {
        Ok(n)
    } else {
        Err(CommandError::Invalid("node is not a text frame".into()))
    }
}

fn finite_mode(mode: &TextMode) -> bool {
    match mode {
        TextMode::Point => true,
        TextMode::Area { size } => size.width.is_finite() && size.height.is_finite() && size.width >= 0.0 && size.height >= 0.0,
        TextMode::OnPath { path, offset } => {
            offset.is_finite()
                && path.iter().flat_map(|s| s.anchors.iter()).all(|a| {
                    [a.pos.x, a.pos.y, a.handle_in.x, a.handle_in.y, a.handle_out.x, a.handle_out.y].iter().all(|v| v.is_finite())
                })
        }
    }
}

fn valid_content(c: &TextContent) -> bool {
    c.base.size.is_finite() && c.base.size > 0.0 && finite_mode(&c.mode)
}

/// Creates a text frame (point, area or path text) under `parent`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateTextFrame {
    pub parent: NodeId,
    pub index: usize,
    pub name: String,
    pub content: TextContent,
    pub columns: ColumnSpec,
    pub auto_size: AutoSize,
    pub transform: Affine,
    inserted: Option<NodeId>,
    removed: Option<SubtreeData>,
}

impl CreateTextFrame {
    pub fn new(parent: NodeId, index: usize, name: impl Into<String>, content: TextContent) -> Self {
        Self {
            parent,
            index,
            name: name.into(),
            content,
            columns: ColumnSpec::default(),
            auto_size: AutoSize::Fixed,
            transform: Affine::IDENTITY,
            inserted: None,
            removed: None,
        }
    }

    pub fn inserted_id(&self) -> Option<NodeId> {
        self.inserted
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for CreateTextFrame {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            g.restore(sub.into())?;
            self.removed = None;
            return Ok(());
        }
        if !valid_content(&self.content) || self.columns.count == 0 || !self.columns.gutter.is_finite() {
            return Err(CommandError::Invalid("text frame parameters are not valid".into()));
        }
        let mut node = Node::new(
            self.name.clone(),
            NodeKind::TextFrame { story: StoryId(0), column: self.columns, auto_size: self.auto_size, thread_next: None },
        );
        node.transform = self.transform;
        node.text = Some(self.content.clone());
        let id = g.insert(self.parent, self.index, node)?;
        // The story is identified by the frame that holds its text.
        if let Some(NodeKind::TextFrame { story, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
            *story = StoryId(id.0);
        }
        self.inserted = Some(id);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.inserted.ok_or_else(not_applied)?;
        self.removed = Some(g.remove(id)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CREATE_TEXT_FRAME, self)
    }
}

/// Replaces `text[start..end]` of a frame with `replacement`. Style runs follow the edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditText {
    pub id: NodeId,
    pub start: usize,
    pub end: usize,
    pub replacement: String,
    old: Option<(String, Vec<StyleRun>)>,
    #[serde(default)]
    old_refs: Option<StyleRefs>,
}

/// Style ranges and notes of a story, saved to undo an edit.
type StyleRefs = (Vec<lamina_scene::StyleRange>, Vec<lamina_scene::StyleRange>, Vec<lamina_scene::Note>);

impl EditText {
    pub fn new(id: NodeId, start: usize, end: usize, replacement: impl Into<String>) -> Self {
        Self { id, start, end, replacement: replacement.into(), old: None, old_refs: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn map_run(run: &StyleRun, start: usize, end: usize, new_len: usize) -> Option<StyleRun> {
    let delta = new_len as isize - (end - start) as isize;
    let shift = |p: usize| (p as isize + delta) as usize;
    let s = if run.start <= start {
        run.start
    } else if run.start >= end {
        shift(run.start)
    } else {
        start
    };
    let e = if run.end <= start {
        run.end
    } else if run.end >= end {
        shift(run.end)
    } else {
        start + new_len
    };
    (s < e).then(|| StyleRun { start: s, end: e, patch: run.patch.clone() })
}

impl Command for EditText {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let node = text_node(g, self.id)?;
        let Some(content) = node.text.as_mut() else { return Err(not_applied()) };
        let t = &content.text;
        if self.start > self.end || self.end > t.len() || !t.is_char_boundary(self.start) || !t.is_char_boundary(self.end) {
            return Err(CommandError::Invalid("text range is out of bounds".into()));
        }
        self.old = Some((content.text.clone(), content.runs.clone()));
        self.old_refs = Some((content.para_styles.clone(), content.char_styles.clone(), content.notes.clone()));
        let new_len = self.replacement.len();
        let remap = |rs: &[lamina_scene::StyleRange]| -> Vec<lamina_scene::StyleRange> {
            rs.iter()
                .filter_map(|r| {
                    let m = map_run(&StyleRun { start: r.start, end: r.end, patch: Default::default() }, self.start, self.end, new_len)?;
                    Some(lamina_scene::StyleRange { start: m.start, end: m.end, style: r.style })
                })
                .collect()
        };
        content.para_styles = remap(&content.para_styles);
        content.char_styles = remap(&content.char_styles);
        let (start, end) = (self.start, self.end);
        for n in &mut content.notes {
            if n.anchor >= end {
                n.anchor = n.anchor - (end - start) + new_len;
            } else if n.anchor > start {
                n.anchor = start;
            }
        }
        content.text.replace_range(self.start..self.end, &self.replacement);
        content.runs = content.runs.iter().filter_map(|r| map_run(r, self.start, self.end, self.replacement.len())).collect();
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (text, runs) = self.old.clone().ok_or_else(not_applied)?;
        let node = text_node(g, self.id)?;
        if let Some(c) = node.text.as_mut() {
            c.text = text;
            c.runs = runs;
            if let Some((p, ch, notes)) = self.old_refs.clone() {
                c.para_styles = p;
                c.char_styles = ch;
                c.notes = notes;
            }
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_EDIT_TEXT, self)
    }
}

/// Applies a character style patch to a byte range, or to the base style when `range` is `None`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetTextStyleRun {
    pub id: NodeId,
    pub range: Option<(usize, usize)>,
    pub patch: StylePatch,
    old: Option<(lamina_scene::TextStyle, Vec<StyleRun>)>,
}

impl SetTextStyleRun {
    pub fn new(id: NodeId, range: Option<(usize, usize)>, patch: StylePatch) -> Self {
        Self { id, range, patch, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetTextStyleRun {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let node = text_node(g, self.id)?;
        let Some(content) = node.text.as_mut() else { return Err(not_applied()) };
        if let Some((s, e)) = self.range {
            let t = &content.text;
            if s >= e || e > t.len() || !t.is_char_boundary(s) || !t.is_char_boundary(e) {
                return Err(CommandError::Invalid("style range is out of bounds".into()));
            }
        }
        if self.patch.size.is_some_and(|v| !v.is_finite() || v <= 0.0)
            || self.patch.tracking.is_some_and(|v| !v.is_finite())
            || self.patch.baseline_shift.is_some_and(|v| !v.is_finite())
        {
            return Err(CommandError::Invalid("style values are not finite".into()));
        }
        self.old = Some((content.base.clone(), content.runs.clone()));
        match self.range {
            Some((start, end)) => content.runs.push(StyleRun { start, end, patch: self.patch.clone() }),
            None => self.patch.apply(&mut content.base),
        }
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (base, runs) = self.old.clone().ok_or_else(not_applied)?;
        let node = text_node(g, self.id)?;
        if let Some(c) = node.text.as_mut() {
            c.base = base;
            c.runs = runs;
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_TEXT_STYLE_RUN, self)
    }
}

/// Replaces a text frame with a group of Vector_Paths (one per fill colour) that render
/// identically (Req 35.3). The text moves back on undo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConvertToOutlines {
    pub id: NodeId,
    outlines: Option<Vec<(Rgba, Vec<SubPath>)>>,
    old: Option<(NodeKind, TextContent)>,
    children: Vec<NodeId>,
    removed: Vec<SubtreeData>,
}

impl ConvertToOutlines {
    pub fn new(id: NodeId) -> Self {
        Self { id, outlines: None, old: None, children: Vec::new(), removed: Vec::new() }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for ConvertToOutlines {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let node = text_node(g, self.id)?;
        let kind = node.kind.clone();
        let Some(content) = node.text.clone() else { return Err(not_applied()) };
        let NodeKind::TextFrame { column, auto_size, .. } = &kind else { return Err(not_applied()) };
        let outlines = match &self.outlines {
            Some(o) => o.clone(),
            None => {
                let layout = layout_text(global_fonts(), &content, &FrameSpec { columns: *column, auto_size: *auto_size });
                layout_to_subpaths(&layout)
            }
        };
        let name = g.get(self.id).map(|n| n.name.clone()).unwrap_or_default();
        let mut children = Vec::new();
        if self.removed.is_empty() {
            // Becoming a Group first lets the node take children; undo on failure.
            if let Some(n) = g.get_mut(self.id) {
                n.kind = NodeKind::Group;
                n.text = None;
            }
            for (i, (color, subpaths)) in outlines.iter().enumerate() {
                let mut child = Node::vector_path(format!("{name} outline {}", i + 1), subpaths.clone());
                child.kind = NodeKind::VectorPath {
                    subpaths: subpaths.clone(),
                    fill: Some(Fill { color: *color, rule: Default::default() }),
                    stroke: None,
                };
                match g.insert(self.id, i, child) {
                    Ok(id) => children.push(id),
                    Err(e) => {
                        for c in children.drain(..).rev() {
                            let _ = g.remove(c);
                        }
                        if let Some(n) = g.get_mut(self.id) {
                            n.kind = kind.clone();
                            n.text = Some(content.clone());
                        }
                        return Err(e.into());
                    }
                }
            }
        } else {
            if let Some(n) = g.get_mut(self.id) {
                n.kind = NodeKind::Group;
                n.text = None;
            }
            for sub in std::mem::take(&mut self.removed) {
                let sub: lamina_scene::Subtree = sub.into();
                g.restore(sub)?;
            }
            children = self.children.clone();
        }
        self.outlines = Some(outlines);
        self.old = Some((kind, content));
        self.children = children;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (kind, content) = self.old.clone().ok_or_else(not_applied)?;
        let mut removed = Vec::new();
        for c in self.children.iter().rev() {
            removed.push(SubtreeData::from(g.remove(*c)?));
        }
        removed.reverse();
        self.removed = removed;
        let n = g.get_mut(self.id).ok_or(CommandError::MissingNode(self.id))?;
        n.kind = kind;
        n.text = Some(content);
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CONVERT_TO_OUTLINES, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;

    fn doc_with_board() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(400.0, 400.0))).unwrap();
        (d, board)
    }

    fn create(d: &mut Document, board: NodeId, text: &str) -> NodeId {
        let content = TextContent::new(text, TextMode::Area { size: Size::new(200.0, 100.0) });
        let mut cmd = CreateTextFrame::new(board, 0, "T", content);
        cmd.auto_size = AutoSize::Height;
        d.execute(Box::new(cmd)).unwrap();
        d.graph.get(board).unwrap().children[0]
    }

    #[test]
    fn create_edit_style_and_undo() {
        let (mut d, board) = doc_with_board();
        let before = d.graph.get(board).unwrap().clone();
        let id = create(&mut d, board, "Hello world");
        match &d.graph.get(id).unwrap().kind {
            NodeKind::TextFrame { story, auto_size, .. } => {
                assert_eq!(story.0, id.0);
                assert_eq!(*auto_size, AutoSize::Height);
            }
            _ => panic!("not a text frame"),
        }
        let style = StylePatch { size: Some(30.0), ..Default::default() };
        d.execute(Box::new(SetTextStyleRun::new(id, Some((6, 11)), style.clone()))).unwrap();
        d.execute(Box::new(EditText::new(id, 0, 5, "Hi,"))).unwrap();
        let c = d.graph.get(id).unwrap().text.clone().unwrap();
        assert_eq!(c.text, "Hi, world");
        assert_eq!(c.runs.len(), 1);
        assert_eq!((c.runs[0].start, c.runs[0].end), (4, 9), "run follows the shifted text");
        assert!(d.execute(Box::new(EditText::new(id, 0, 100, "x"))).is_err());
        assert!(d.execute(Box::new(SetTextStyleRun::new(id, None, StylePatch { size: Some(-1.0), ..Default::default() }))).is_err());
        d.execute(Box::new(SetTextStyleRun::new(id, None, StylePatch { tracking: Some(50.0), ..Default::default() }))).unwrap();
        assert_eq!(d.graph.get(id).unwrap().text.as_ref().unwrap().base.tracking, 50.0);
        for _ in 0..4 {
            d.undo().unwrap();
        }
        assert_eq!(d.graph.get(board).unwrap(), &before);
        // Redo restores the same node id.
        for _ in 0..4 {
            d.redo().unwrap();
        }
        assert_eq!(d.graph.get(id).unwrap().text.as_ref().unwrap().text, "Hi, world");
    }

    #[test]
    fn convert_to_outlines_replaces_text_with_paths_and_undoes() {
        let (mut d, board) = doc_with_board();
        let id = create(&mut d, board, "Hi");
        let before = d.graph.get(id).unwrap().clone();
        d.execute(Box::new(ConvertToOutlines::new(id))).unwrap();
        let n = d.graph.get(id).unwrap();
        assert!(matches!(n.kind, NodeKind::Group));
        assert!(n.text.is_none());
        assert_eq!(n.children.len(), 1);
        match &d.graph.get(n.children[0]).unwrap().kind {
            NodeKind::VectorPath { subpaths, fill, .. } => {
                assert!(subpaths.len() >= 2 && fill.is_some());
            }
            _ => panic!("expected a vector path"),
        }
        let child = n.children[0];
        let rec = d.history.done().last().unwrap().serialize();
        assert_eq!(rec.kind, KIND_CONVERT_TO_OUTLINES);
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert_eq!(d.graph.get(id).unwrap(), &before);
        assert!(d.graph.get(child).is_none());
        d.redo().unwrap();
        assert!(d.graph.get(child).is_some(), "redo restores the same child ids");
        // Converting a non-text node fails and changes nothing.
        let mut bad = ConvertToOutlines::new(board);
        assert!(bad.apply(&mut d.graph).is_err());
    }

    #[test]
    fn records_round_trip() {
        let (mut d, board) = doc_with_board();
        let id = create(&mut d, board, "x");
        d.execute(Box::new(EditText::new(id, 0, 1, "yy"))).unwrap();
        d.execute(Box::new(SetTextStyleRun::new(id, Some((0, 1)), StylePatch::default()))).unwrap();
        for c in d.history.done() {
            let rec = c.serialize();
            let back = crate::deserialize_command(&rec).unwrap();
            assert_eq!(back.serialize(), rec);
        }
    }
}
