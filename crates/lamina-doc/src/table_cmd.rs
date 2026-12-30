//! Table and Data Merge commands (Req 38): create a table, edit a cell, set the table style
//! and run a Data Merge. Each is one undoable, serializable graph edit.

use lamina_scene::kurbo::Affine;
use lamina_scene::{CellStyle, Node, NodeId, NodeKind, SceneGraph, StoryId, TableGrid, TableStyle};
use lamina_text::merge::{map_offset, substitute, Record};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_CREATE_TABLE: u16 = 640;
pub const KIND_EDIT_CELL: u16 = 641;
pub const KIND_SET_TABLE_STYLE: u16 = 642;
pub const KIND_RUN_DATA_MERGE: u16 = 643;

/// Most records one merge may create, so a bad file cannot fill the document.
pub const MAX_MERGE_RECORDS: usize = 10_000;

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn table_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut TableGrid> {
    match g.get_mut(id).map(|n| &mut n.kind) {
        Some(NodeKind::Table { grid }) => Ok(grid),
        Some(_) => Err(CommandError::Invalid("node is not a table".into())),
        None => Err(CommandError::MissingNode(id)),
    }
}

fn valid_grid(grid: &TableGrid) -> bool {
    let cells = (grid.rows as usize).checked_mul(grid.columns as usize);
    cells == Some(grid.cells.len())
        && grid.cell_styles.len() <= grid.cells.len()
        && valid_style(&grid.style)
}

fn valid_style(s: &TableStyle) -> bool {
    s.padding.is_finite()
        && s.padding >= 0.0
        && s.font_size.is_finite()
        && s.font_size > 0.0
        && s.border.is_none_or(|b| b.width.is_finite() && b.width >= 0.0)
        && s.columns.iter().all(|c| match c {
            lamina_scene::ColumnWidth::Fixed(w) => w.is_finite() && *w >= 0.0,
            lamina_scene::ColumnWidth::Auto => true,
        })
}

/// Creates a table under `parent`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateTable {
    pub parent: NodeId,
    pub index: usize,
    pub name: String,
    pub grid: TableGrid,
    pub transform: Affine,
    inserted: Option<NodeId>,
    removed: Option<SubtreeData>,
}

impl CreateTable {
    pub fn new(parent: NodeId, index: usize, name: impl Into<String>, grid: TableGrid) -> Self {
        Self { parent, index, name: name.into(), grid, transform: Affine::IDENTITY, inserted: None, removed: None }
    }

    pub fn inserted_id(&self) -> Option<NodeId> {
        self.inserted
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for CreateTable {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            g.restore(sub.into())?;
            self.removed = None;
            return Ok(());
        }
        if !valid_grid(&self.grid) {
            return Err(CommandError::Invalid("table parameters are not valid".into()));
        }
        let mut node = Node::new(self.name.clone(), NodeKind::Table { grid: self.grid.clone() });
        node.transform = self.transform;
        self.inserted = Some(g.insert(self.parent, self.index, node)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.inserted.ok_or_else(not_applied)?;
        self.removed = Some(g.remove(id)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CREATE_TABLE, self)
    }
}

/// Replaces the text of one cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditCell {
    pub id: NodeId,
    pub row: u32,
    pub col: u32,
    pub text: String,
    old: Option<String>,
}

impl EditCell {
    pub fn new(id: NodeId, row: u32, col: u32, text: impl Into<String>) -> Self {
        Self { id, row, col, text: text.into(), old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for EditCell {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let grid = table_mut(g, self.id)?;
        if self.row >= grid.rows || self.col >= grid.columns {
            return Err(CommandError::Invalid("cell is outside the table".into()));
        }
        let i = self.row as usize * grid.columns as usize + self.col as usize;
        let cell = grid.cells.get_mut(i).ok_or_else(|| CommandError::Invalid("table cells are inconsistent".into()))?;
        self.old = Some(std::mem::replace(cell, self.text.clone()));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        let grid = table_mut(g, self.id)?;
        let i = self.row as usize * grid.columns as usize + self.col as usize;
        if let Some(cell) = grid.cells.get_mut(i) {
            *cell = old;
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_EDIT_CELL, self)
    }
}

/// Replaces the table style and the per-cell styles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetTableStyle {
    pub id: NodeId,
    pub style: TableStyle,
    pub cell_styles: Vec<CellStyle>,
    old: Option<(TableStyle, Vec<CellStyle>)>,
}

impl SetTableStyle {
    pub fn new(id: NodeId, style: TableStyle, cell_styles: Vec<CellStyle>) -> Self {
        Self { id, style, cell_styles, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetTableStyle {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let grid = table_mut(g, self.id)?;
        if !valid_style(&self.style) || self.cell_styles.len() > grid.cells.len() {
            return Err(CommandError::Invalid("table style is not valid".into()));
        }
        let old = (
            std::mem::replace(&mut grid.style, self.style.clone()),
            std::mem::replace(&mut grid.cell_styles, self.cell_styles.clone()),
        );
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let (style, cell_styles) = self.old.take().ok_or_else(not_applied)?;
        let grid = table_mut(g, self.id)?;
        grid.style = style;
        grid.cell_styles = cell_styles;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_TABLE_STYLE, self)
    }
}

/// A placeholder with no value in a record (Req 38.5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeIssue {
    /// Index of the record.
    pub record: usize,
    pub field: String,
}

/// Merges records into copies of a template subtree: one copy per record, placed right after
/// the template in the order of the records (Req 38.3). `{{field}}` placeholders in text frames
/// and table cells are replaced; a missing field becomes empty text and adds one entry to
/// [`report`](Self::report).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunDataMerge {
    /// Template Page (or any node); copies become its following siblings.
    pub template: NodeId,
    pub records: Vec<Record>,
    report: Vec<MergeIssue>,
    created: Vec<NodeId>,
    removed: Vec<SubtreeData>,
}

impl RunDataMerge {
    pub fn new(template: NodeId, records: Vec<Record>) -> Self {
        Self { template, records, report: Vec::new(), created: Vec::new(), removed: Vec::new() }
    }

    /// Missing-field entries from the last apply, in record order.
    pub fn report(&self) -> &[MergeIssue] {
        &self.report
    }

    /// Roots of the created copies, one per record.
    pub fn created(&self) -> &[NodeId] {
        &self.created
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn copy_subtree(g: &mut SceneGraph, src: NodeId, parent: NodeId, index: usize, record: &Record, issues: &mut Vec<String>, is_root: bool) -> Result<NodeId> {
    let node = g.get(src).ok_or(CommandError::MissingNode(src))?;
    let children = node.children.clone();
    let mut copy = node.clone();
    copy.parent = None;
    copy.children.clear();
    copy.id = NodeId::UNASSIGNED;
    if is_root {
        if let NodeKind::Page { spread, .. } = &mut copy.kind {
            *spread = None;
        }
    }
    if let NodeKind::TextFrame { thread_next, .. } = &mut copy.kind {
        *thread_next = None;
    }
    if let Some(t) = copy.text.as_mut() {
        let s = substitute(&t.text, record);
        for run in &mut t.runs {
            run.start = map_offset(&s.edits, run.start);
            run.end = map_offset(&s.edits, run.end);
        }
        t.runs.retain(|r| r.start < r.end);
        t.text = s.text;
        issues.extend(s.missing);
    }
    if let NodeKind::Table { grid } = &mut copy.kind {
        for cell in &mut grid.cells {
            let s = substitute(cell, record);
            *cell = s.text;
            issues.extend(s.missing);
        }
    }
    let id = g.insert(parent, index, copy)?;
    if let Some(NodeKind::TextFrame { story, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
        *story = StoryId(id.0);
    }
    for (i, c) in children.into_iter().enumerate() {
        copy_subtree(g, c, id, i, record, issues, false)?;
    }
    Ok(id)
}

impl Command for RunDataMerge {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !self.removed.is_empty() {
            for sub in self.removed.clone() {
                g.restore(sub.into())?;
            }
            self.removed.clear();
            return Ok(());
        }
        if self.records.is_empty() || self.records.len() > MAX_MERGE_RECORDS {
            return Err(CommandError::Invalid("a merge needs between 1 and 10000 records".into()));
        }
        let t = g.get(self.template).ok_or(CommandError::MissingNode(self.template))?;
        let parent = t.parent.ok_or(lamina_scene::SceneError::RootImmutable)?;
        let at = g.get(parent).and_then(|p| p.children.iter().position(|c| *c == self.template)).ok_or(CommandError::MissingNode(self.template))?;

        let mut created = Vec::with_capacity(self.records.len());
        let mut report = Vec::new();
        let mut failure = None;
        for (i, rec) in self.records.iter().enumerate() {
            let mut issues = Vec::new();
            match copy_subtree(g, self.template, parent, at + 1 + i, rec, &mut issues, true) {
                Ok(id) => {
                    created.push(id);
                    report.extend(issues.into_iter().map(|field| MergeIssue { record: i, field }));
                }
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failure {
            // Undo the copies made so far so a failed merge changes nothing.
            for id in created.into_iter().rev() {
                g.remove(id)?;
            }
            return Err(e);
        }
        self.created = created;
        self.report = report;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        if self.created.is_empty() {
            return Err(not_applied());
        }
        let mut removed = Vec::with_capacity(self.created.len());
        for id in self.created.iter().rev() {
            removed.push(SubtreeData::from(g.remove(*id)?));
        }
        removed.reverse();
        self.removed = removed;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_RUN_DATA_MERGE, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{TextContent, TextMode};

    fn nodes(g: &SceneGraph) -> Vec<Node> {
        let mut v: Vec<Node> = g.iter().cloned().collect();
        v.sort_by_key(|n| n.id);
        v
    }

    fn table(rows: u32, cols: u32) -> TableGrid {
        TableGrid {
            rows,
            columns: cols,
            cells: (0..rows * cols).map(|i| format!("c{i}")).collect(),
            ..TableGrid::default()
        }
    }

    fn doc_with_artboard() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
        (d, ab)
    }

    #[test]
    fn create_edit_and_style_undo_redo() {
        let (mut d, ab) = doc_with_artboard();
        let before = nodes(&d.graph);
        let mut c = CreateTable::new(ab, 0, "T", table(2, 2));
        c.apply(&mut d.graph).unwrap();
        let id = c.inserted_id().unwrap();
        d.history.execute(&mut d.graph, Box::new(EditCell::new(id, 1, 0, "hello"))).unwrap();
        let style = TableStyle { header_rows: 1, ..TableStyle::default() };
        d.history.execute(&mut d.graph, Box::new(SetTableStyle::new(id, style.clone(), vec![CellStyle::default()]))).unwrap();
        let Some(NodeKind::Table { grid }) = d.graph.get(id).map(|n| &n.kind) else { panic!() };
        assert_eq!(grid.cells[2], "hello");
        assert_eq!(grid.style.header_rows, 1);

        assert!(d.undo().unwrap() && d.undo().unwrap());
        let Some(NodeKind::Table { grid }) = d.graph.get(id).map(|n| &n.kind) else { panic!() };
        assert_eq!(grid.cells[2], "c2");
        assert_eq!(grid.style.header_rows, 0);
        assert!(d.redo().unwrap() && d.redo().unwrap());

        c.revert(&mut d.graph).unwrap();
        assert_eq!(nodes(&d.graph), before);
    }

    #[test]
    fn invalid_table_edits_change_nothing() {
        let (mut d, ab) = doc_with_artboard();
        let mut bad = table(2, 2);
        bad.cells.pop();
        assert!(CreateTable::new(ab, 0, "T", bad).apply(&mut d.graph).is_err());
        let mut c = CreateTable::new(ab, 0, "T", table(1, 1));
        c.apply(&mut d.graph).unwrap();
        let id = c.inserted_id().unwrap();
        let snapshot = nodes(&d.graph);
        assert!(EditCell::new(id, 1, 0, "x").apply(&mut d.graph).is_err());
        assert!(EditCell::new(ab, 0, 0, "x").apply(&mut d.graph).is_err());
        let s = TableStyle { padding: f64::NAN, ..TableStyle::default() };
        assert!(SetTableStyle::new(id, s, vec![]).apply(&mut d.graph).is_err());
        assert_eq!(nodes(&d.graph), snapshot);
    }

    #[test]
    fn data_merge_copies_template_per_record() {
        let (mut d, ab) = doc_with_artboard();
        // Template: a text frame and a table under the artboard.
        let mut tf = Node::new("t", NodeKind::TextFrame {
            story: StoryId(0),
            column: Default::default(),
            auto_size: Default::default(),
            thread_next: None,
        });
        let mut content = TextContent::new("Hello {{name}}, {{city}}", TextMode::Point);
        content.runs.push(lamina_scene::StyleRun { start: 6, end: 24, patch: Default::default() });
        tf.text = Some(content);
        let text_id = d.graph.insert(ab, 0, tf).unwrap();
        let mut grid = table(1, 1);
        grid.cells[0] = "{{name}}".into();
        let table_id = d.graph.insert(ab, 1, Node::new("tbl", NodeKind::Table { grid })).unwrap();
        let _ = (text_id, table_id);

        // Merge the artboard itself: copies go under the root next to it.
        let rec = |pairs: &[(&str, &str)]| -> Record { pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        let records = vec![rec(&[("name", "Ada"), ("city", "Rome")]), rec(&[("name", "Bo")])];
        let before = nodes(&d.graph);
        let mut m = RunDataMerge::new(ab, records);
        m.apply(&mut d.graph).unwrap();
        assert_eq!(m.created().len(), 2);
        assert_eq!(d.graph.get(d.graph.root()).unwrap().children.len(), 3);
        assert_eq!(m.report(), &[MergeIssue { record: 1, field: "city".into() }]);

        let second = m.created()[1];
        let kids = d.graph.get(second).unwrap().children.clone();
        let t = d.graph.get(kids[0]).unwrap();
        assert_eq!(t.text.as_ref().unwrap().text, "Hello Bo, ");
        assert_eq!(t.text.as_ref().unwrap().runs[0].end, 10);
        let Some(NodeKind::TextFrame { story, .. }) = Some(&t.kind) else { panic!() };
        assert_eq!(story.0, kids[0].0);
        let Some(NodeKind::Table { grid }) = d.graph.get(kids[1]).map(|n| &n.kind) else { panic!() };
        assert_eq!(grid.cells[0], "Bo");
        // The template is untouched.
        assert_eq!(d.graph.get(text_id).unwrap().text.as_ref().unwrap().text, "Hello {{name}}, {{city}}");

        let after = nodes(&d.graph);
        m.revert(&mut d.graph).unwrap();
        assert_eq!(nodes(&d.graph), before);
        m.apply(&mut d.graph).unwrap();
        assert_eq!(nodes(&d.graph), after);
        assert_eq!(m.report().len(), 1);
    }

    #[test]
    fn data_merge_rejects_empty_and_root() {
        let (mut d, ab) = doc_with_artboard();
        let before = nodes(&d.graph);
        assert!(RunDataMerge::new(ab, vec![]).apply(&mut d.graph).is_err());
        let root = d.graph.root();
        assert!(RunDataMerge::new(root, vec![Record::new()]).apply(&mut d.graph).is_err());
        assert_eq!(nodes(&d.graph), before);
    }

    #[test]
    fn records_round_trip() {
        let (mut d, ab) = doc_with_artboard();
        let mut c = CreateTable::new(ab, 0, "T", table(1, 2));
        c.apply(&mut d.graph).unwrap();
        for cmd in [
            Box::new(c) as Box<dyn Command>,
            Box::new(EditCell::new(NodeId(3), 0, 0, "x")),
            Box::new(SetTableStyle::new(NodeId(3), TableStyle::default(), vec![])),
            Box::new(RunDataMerge::new(ab, vec![Record::new()])),
        ] {
            let rec = cmd.serialize();
            assert_eq!(crate::deserialize_command(&rec).unwrap().serialize(), rec);
        }
    }
}
