//! Table and Data Merge bridge (Req 38): create a table, edit a cell, style it, and run a Data
//! Merge from a CSV or JSON file with a report of missing fields.

use std::path::Path;

use lamina_doc::{CreateTable, EditCell, MergeIssue, RunDataMerge, SetTableStyle};
use lamina_scene::kurbo::{Affine, Point};
use lamina_scene::{CellStyle, ColumnWidth, NodeId, NodeKind, TableBorder, TableGrid, TableStyle};
use lamina_text::merge::{parse_csv_with, parse_json_with, placeholders, MergeError, Record};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, Probe};
use super::text::{rgba_in, TextAlignDto};
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto, RgbaDto};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest table the UI can create in one step.
pub const MAX_TABLE_CELLS: u32 = 10_000;
/// Largest data file a merge reads.
pub const MAX_DATA_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BorderDto {
    pub color: RgbaDto,
    pub width: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TableStyleDto {
    /// Fixed width per column. `None` sizes the column from its content. Missing entries are
    /// content sized.
    pub column_widths: Vec<Option<f64>>,
    pub padding: f64,
    pub border: Option<BorderDto>,
    pub header_rows: u32,
    pub font_family: String,
    pub font_size: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CellStyleDto {
    pub fill: Option<RgbaDto>,
    pub text_color: RgbaDto,
    pub align: TextAlignDto,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TableDto {
    pub id: NodeIdDto,
    pub rows: u32,
    pub columns: u32,
    /// Cell text, row-major.
    pub cells: Vec<String>,
    pub style: TableStyleDto,
    /// Per-cell styles, row-major. May be shorter than `cells`.
    pub cell_styles: Vec<CellStyleDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct MergeIssueDto {
    /// Zero-based record index.
    pub record: u32,
    pub field: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct MergeReportDto {
    pub records: u32,
    pub created: Vec<NodeIdDto>,
    /// Placeholders that had no value in a record. They became empty text.
    pub issues: Vec<MergeIssueDto>,
}

fn table_style_out(s: &TableStyle) -> TableStyleDto {
    TableStyleDto {
        column_widths: s
            .columns
            .iter()
            .map(|c| match c {
                ColumnWidth::Auto => None,
                ColumnWidth::Fixed(w) => Some(*w),
            })
            .collect(),
        padding: s.padding,
        border: s.border.map(|b| BorderDto { color: b.color.into(), width: b.width }),
        header_rows: s.header_rows,
        font_family: s.font_family.clone(),
        font_size: s.font_size,
    }
}

fn table_style_in(s: &TableStyleDto) -> Result<TableStyle> {
    let finite_pos = |v: f64| v.is_finite() && v >= 0.0;
    if !finite_pos(s.padding) || !s.font_size.is_finite() || s.font_size <= 0.0 {
        return Err(BridgeError::invalid("padding must be finite and not negative, and the font size positive"));
    }
    if s.column_widths.iter().flatten().any(|w| !w.is_finite() || *w <= 0.0) {
        return Err(BridgeError::invalid("column widths must be positive and finite"));
    }
    let border = match s.border {
        Some(b) if !finite_pos(b.width) => return Err(BridgeError::invalid("the border width must be finite and not negative")),
        Some(b) => Some(TableBorder { color: rgba_in(b.color)?, width: b.width }),
        None => None,
    };
    Ok(TableStyle {
        columns: s.column_widths.iter().map(|w| w.map_or(ColumnWidth::Auto, ColumnWidth::Fixed)).collect(),
        padding: s.padding,
        border,
        header_rows: s.header_rows,
        font_family: s.font_family.clone(),
        font_size: s.font_size,
    })
}

fn cell_style_in(c: &CellStyleDto) -> Result<CellStyle> {
    Ok(CellStyle { fill: c.fill.map(rgba_in).transpose()?, text_color: rgba_in(c.text_color)?, align: c.align.into() })
}

impl AppCore {
    fn table_of(&self, id: NodeId) -> Result<&TableGrid> {
        match self.doc.graph.get(id).map(|n| &n.kind) {
            Some(NodeKind::Table { grid }) => Ok(grid),
            _ => Err(BridgeError::invalid("the node is not a table")),
        }
    }

    /// Creates an empty table. The position is world space and the page or artboard under it
    /// becomes the parent, unless `parent` is given (then it is in the parent's space).
    pub fn table_create(&mut self, parent: Option<NodeIdDto>, x: f64, y: f64, rows: u32, columns: u32) -> Result<NodeIdDto> {
        if !(x.is_finite() && y.is_finite()) {
            return Err(BridgeError::invalid("the position must be finite"));
        }
        if rows == 0 || columns == 0 || u64::from(rows) * u64::from(columns) > u64::from(MAX_TABLE_CELLS) {
            return Err(BridgeError::invalid("a table has at least one cell and at most 10000"));
        }
        let (parent, local) = match parent {
            Some(p) => (node_id_in(p), Point::new(x, y)),
            None => {
                let world = Point::new(x, y);
                let p = self.container_at(world)?;
                (p, self.doc.graph.world_transform(p).inverse() * world)
            }
        };
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let grid = TableGrid {
            rows,
            columns,
            cells: vec![String::new(); (rows * columns) as usize],
            style: TableStyle::default(),
            cell_styles: Vec::new(),
        };
        let mut cmd = CreateTable::new(parent, index, "Table", grid);
        cmd.transform = Affine::translate((local.x, local.y));
        let (probe, out) = Probe::new(cmd, CreateTable::inserted_id);
        self.run_edit(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the table was not created"))?;
        let dto = node_id_out(id)?;
        self.select_nodes(&[dto])?;
        Ok(dto)
    }

    pub fn table_get(&self, id: NodeIdDto) -> Result<TableDto> {
        let g = self.table_of(node_id_in(id))?;
        Ok(TableDto {
            id,
            rows: g.rows,
            columns: g.columns,
            cells: g.cells.clone(),
            style: table_style_out(&g.style),
            cell_styles: g
                .cell_styles
                .iter()
                .map(|c| CellStyleDto { fill: c.fill.map(Into::into), text_color: c.text_color.into(), align: c.align.into() })
                .collect(),
        })
    }

    pub fn table_edit_cell(&mut self, id: NodeIdDto, row: u32, col: u32, text: &str) -> Result<()> {
        let nid = node_id_in(id);
        let g = self.table_of(nid)?;
        if row >= g.rows || col >= g.columns {
            return Err(BridgeError::invalid("the cell is outside the table"));
        }
        self.run_edit(Box::new(EditCell::new(nid, row, col, text)))
    }

    pub fn table_set_style(&mut self, id: NodeIdDto, style: &TableStyleDto, cell_styles: &[CellStyleDto]) -> Result<()> {
        let nid = node_id_in(id);
        let g = self.table_of(nid)?;
        if cell_styles.len() > g.cells.len() {
            return Err(BridgeError::invalid("there are more cell styles than cells"));
        }
        if style.header_rows > g.rows {
            return Err(BridgeError::invalid("there are more header rows than rows"));
        }
        let cells = cell_styles.iter().map(cell_style_in).collect::<Result<Vec<_>>>()?;
        self.run_edit(Box::new(SetTableStyle::new(nid, table_style_in(style)?, cells)))
    }

    /// The `{{field}}` names used by a template node and everything under it.
    pub fn merge_fields(&self, template: NodeIdDto) -> Result<Vec<String>> {
        let root = node_id_in(template);
        let g = &self.doc.graph;
        if g.get(root).is_none() {
            return Err(BridgeError::invalid("the template does not exist"));
        }
        let mut out: Vec<String> = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(n) = g.get(id) else { continue };
            stack.extend(n.children.iter().copied());
            let mut texts: Vec<&str> = n.text.iter().map(|t| t.text.as_str()).collect();
            if let NodeKind::Table { grid } = &n.kind {
                texts.extend(grid.cells.iter().map(String::as_str));
            }
            for t in texts {
                for f in placeholders(t) {
                    if !out.contains(&f) {
                        out.push(f);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Runs a Data Merge of the CSV or JSON file at `path` into copies of `template`.
    pub fn data_merge_run(&mut self, template: NodeIdDto, path: &Path) -> Result<MergeReportDto> {
        let records = load_records(path, &|_| true)?.ok_or_else(|| BridgeError::internal("the data file was not read"))?;
        let count = u32::try_from(records.len()).unwrap_or(u32::MAX);
        let (probe, out) = Probe::new(RunDataMerge::new(node_id_in(template), records), read_merge);
        self.run_edit(Box::new(probe))?;
        let (issues, created) = take(&out).ok_or_else(|| BridgeError::internal("the merge did not run"))?;
        merge_report_dto(count, issues, created)
    }
}

/// What a Data Merge command reports once it ran.
pub(super) type MergeOutcome = (Vec<MergeIssue>, Vec<NodeId>);

pub(super) fn read_merge(c: &RunDataMerge) -> MergeOutcome {
    (c.report().to_vec(), c.created().to_vec())
}

pub(super) fn merge_report_dto(records: u32, issues: Vec<MergeIssue>, created: Vec<NodeId>) -> Result<MergeReportDto> {
    Ok(MergeReportDto {
        records,
        created: created.into_iter().map(node_id_out).collect::<Result<_>>()?,
        issues: issues.into_iter().map(|i| MergeIssueDto { record: u32::try_from(i.record).unwrap_or(u32::MAX), field: i.field }).collect(),
    })
}

/// Reads and parses a CSV or JSON data file. `checkpoint` receives the progress and returns
/// `false` to stop; the result is then `Ok(None)`.
pub(super) fn load_records(path: &Path, checkpoint: &dyn Fn(f64) -> bool) -> Result<Option<Vec<Record>>> {
    let file_err = |e: std::io::Error| BridgeError::new(ErrorCode::File, format!("could not read {}: {e}", path.display()));
    let len = std::fs::metadata(path).map_err(file_err)?.len();
    if len > MAX_DATA_BYTES {
        return Err(BridgeError::invalid("the data file is larger than 50 MB"));
    }
    if !checkpoint(0.0) {
        return Ok(None);
    }
    let src = std::fs::read_to_string(path).map_err(file_err)?;
    let is_json = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let parsed = if is_json { parse_json_with(&src, checkpoint) } else { parse_csv_with(&src, checkpoint) };
    match parsed {
        Ok(r) => Ok(Some(r)),
        Err(MergeError::Cancelled) => Ok(None),
        Err(e) => Err(BridgeError::invalid(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("lamina-tables-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    fn style() -> TableStyleDto {
        TableStyleDto { column_widths: vec![Some(80.0)], padding: 6.0, border: None, header_rows: 1, font_family: String::new(), font_size: 14.0 }
    }

    #[test]
    fn create_edit_and_style_a_table() {
        let mut c = AppCore::new();
        let t = c.table_create(None, 20.0, 20.0, 3, 2).unwrap();
        c.table_edit_cell(t, 1, 1, "x").unwrap();
        let dto = c.table_get(t).unwrap();
        assert_eq!((dto.rows, dto.columns, dto.cells[3].as_str()), (3, 2, "x"));
        assert!(c.table_edit_cell(t, 3, 0, "no").is_err());
        let cell = CellStyleDto { fill: Some(RgbaDto { r: 1.0, g: 1.0, b: 0.0, a: 1.0 }), text_color: RgbaDto { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, align: TextAlignDto::Right };
        c.table_set_style(t, &style(), &[cell]).unwrap();
        let dto = c.table_get(t).unwrap();
        assert_eq!(dto.style.header_rows, 1);
        assert_eq!(dto.cell_styles.len(), 1);
        assert!(c.table_set_style(t, &TableStyleDto { header_rows: 9, ..style() }, &[]).is_err());
        assert!(c.table_create(None, 0.0, 0.0, 0, 3).is_err());
        c.undo().unwrap();
        assert_eq!(c.table_get(t).unwrap().style.header_rows, 0);
    }

    #[test]
    fn data_merge_from_csv_and_json_reports_missing_fields() {
        let mut c = AppCore::new();
        let page = c.page_add(595.0, 842.0, None, None).unwrap();
        c.text_create(Some(page), 10.0, 10.0, 200.0, 40.0, "Dear {{name}}, code {{code}}").unwrap();
        assert_eq!(c.merge_fields(page).unwrap(), vec!["name".to_string(), "code".to_string()]);
        let csv = temp("people.csv", "name,code\nAda,A1\nBo\n");
        let report = c.data_merge_run(page, &csv).unwrap();
        assert_eq!(report.records, 2);
        assert_eq!(report.created.len(), 2);
        assert_eq!(report.issues, vec![MergeIssueDto { record: 1, field: "code".into() }]);
        assert_eq!(c.pages_list().unwrap().pages.len(), 3);
        c.undo().unwrap();
        assert_eq!(c.pages_list().unwrap().pages.len(), 1);
        let json = temp("people.json", r#"[{"name":"Cy","code":7}]"#);
        let report = c.data_merge_run(page, &json).unwrap();
        assert!(report.issues.is_empty());
        let bad = temp("bad.json", "{not json");
        assert!(c.data_merge_run(page, &bad).is_err());
        assert!(c.data_merge_run(page, Path::new("missing-file.csv")).is_err());
    }
}
