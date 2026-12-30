//! Styled tables (Req 38.1, 38.2): column widths from fixed or auto sizing, row heights from
//! the laid-out cell text, cell padding, and header rows that repeat in every frame a table
//! flows into.
//!
//! Layout is headless. Cell text is laid out with [`layout_text`], so measured heights are the
//! same ones the renderer draws.

use std::ops::Range;

use kurbo::{Point, Rect, Size};
use lamina_scene::{AutoSize, CellStyle, ColumnWidth, TableGrid, TextContent, TextMode};

use crate::fonts::FontStore;
use crate::layout::{layout_text, FrameSpec, TextLayout};

/// A laid-out cell.
#[derive(Clone, Debug)]
pub struct CellLayout {
    pub row: u32,
    pub col: u32,
    /// Cell rectangle in table space.
    pub rect: Rect,
    /// Top-left of the text area (the rectangle inset by the padding). Glyph positions in
    /// `text` are relative to this point.
    pub origin: Point,
    pub text: TextLayout,
    pub style: CellStyle,
}

/// A laid-out table.
#[derive(Clone, Debug)]
pub struct TableLayout {
    /// Left edge of each column plus the right edge of the last (`columns + 1` entries).
    pub col_x: Vec<f64>,
    /// Top edge of each row plus the bottom edge of the last (`rows + 1` entries).
    pub row_y: Vec<f64>,
    pub cells: Vec<CellLayout>,
    pub size: Size,
    /// Header rows, clamped to the row count.
    pub header_rows: u32,
}

impl TableLayout {
    pub fn row_height(&self, row: u32) -> f64 {
        let r = row as usize;
        self.row_y.get(r + 1).zip(self.row_y.get(r)).map_or(0.0, |(b, a)| b - a)
    }

    pub fn col_width(&self, col: u32) -> f64 {
        let c = col as usize;
        self.col_x.get(c + 1).zip(self.col_x.get(c)).map_or(0.0, |(b, a)| b - a)
    }

    /// Total height of the given rows.
    pub fn rows_height(&self, rows: Range<u32>) -> f64 {
        rows.map(|r| self.row_height(r)).sum()
    }

    pub fn cell(&self, row: u32, col: u32) -> Option<&CellLayout> {
        self.cells.iter().find(|c| c.row == row && c.col == col)
    }
}

fn cell_text(grid: &TableGrid, row: u32, col: u32) -> &str {
    grid.cells.get((row as usize) * grid.columns as usize + col as usize).map_or("", String::as_str)
}

fn cell_style(grid: &TableGrid, row: u32, col: u32) -> CellStyle {
    grid.cell_styles.get((row as usize) * grid.columns as usize + col as usize).copied().unwrap_or_default()
}

fn content_for(grid: &TableGrid, row: u32, col: u32, width: f64) -> TextContent {
    let style = cell_style(grid, row, col);
    let mut c = TextContent::new(cell_text(grid, row, col), TextMode::Area { size: Size::new(width.max(0.0), 0.0) });
    if !grid.style.font_family.is_empty() {
        c.base.family = grid.style.font_family.clone();
    }
    c.base.size = grid.style.font_size;
    c.base.fill = style.text_color;
    c.paragraph.align = style.align;
    c
}

fn finite_or(v: f64, default: f64) -> f64 {
    if v.is_finite() && v >= 0.0 {
        v
    } else {
        default
    }
}

/// Lays out `grid`. With `max_width`, auto columns shrink (down to their minimum) until the
/// table fits; fixed columns never change.
pub fn layout_table(store: &FontStore, grid: &TableGrid, max_width: Option<f64>) -> TableLayout {
    let rows = grid.rows;
    let cols = grid.columns;
    let pad = finite_or(grid.style.padding, 0.0);
    let font = if grid.style.font_size.is_finite() && grid.style.font_size > 0.0 { grid.style.font_size } else { 12.0 };
    let mut grid = grid.clone();
    grid.style.font_size = font;
    let min_w = 2.0 * pad + font;

    // Column widths.
    let spec = |c: u32| grid.style.columns.get(c as usize).copied().unwrap_or_default();
    let mut widths: Vec<f64> = (0..cols)
        .map(|c| match spec(c) {
            ColumnWidth::Fixed(w) => finite_or(w, min_w),
            ColumnWidth::Auto => {
                let natural = (0..rows)
                    .map(|r| {
                        let content = content_for(&grid, r, c, 0.0);
                        let frame = FrameSpec { auto_size: AutoSize::WidthAndHeight, ..FrameSpec::default() };
                        layout_text(store, &content, &frame).size.width
                    })
                    .fold(0.0f64, f64::max);
                (natural + 2.0 * pad).max(min_w)
            }
        })
        .collect();
    if let Some(max) = max_width.filter(|m| m.is_finite()) {
        let total: f64 = widths.iter().sum();
        if total > max {
            let fixed: f64 = (0..cols).filter(|c| matches!(spec(*c), ColumnWidth::Fixed(_))).map(|c| widths[c as usize]).sum();
            let auto: f64 = total - fixed;
            let auto_min: f64 = (0..cols).filter(|c| matches!(spec(*c), ColumnWidth::Auto)).count() as f64 * min_w;
            let room = (max - fixed).max(auto_min);
            if auto > 0.0 {
                let scale = room / auto;
                for c in 0..cols {
                    if matches!(spec(c), ColumnWidth::Auto) {
                        widths[c as usize] = (widths[c as usize] * scale).max(min_w);
                    }
                }
            }
        }
    }

    // Row heights from the laid-out text.
    let line = font * 1.2;
    let mut texts: Vec<Vec<TextLayout>> = Vec::with_capacity(rows as usize);
    let mut heights = Vec::with_capacity(rows as usize);
    for r in 0..rows {
        let mut row_h = line;
        let mut row_layouts = Vec::with_capacity(cols as usize);
        for c in 0..cols {
            let inner = (widths[c as usize] - 2.0 * pad).max(0.0);
            let content = content_for(&grid, r, c, inner);
            let frame = FrameSpec { auto_size: AutoSize::Height, ..FrameSpec::default() };
            let t = layout_text(store, &content, &frame);
            row_h = row_h.max(t.size.height);
            row_layouts.push(t);
        }
        heights.push(row_h + 2.0 * pad);
        texts.push(row_layouts);
    }

    let mut col_x = vec![0.0];
    for w in &widths {
        col_x.push(col_x.last().copied().unwrap_or(0.0) + w);
    }
    let mut row_y = vec![0.0];
    for h in &heights {
        row_y.push(row_y.last().copied().unwrap_or(0.0) + h);
    }
    let mut cells = Vec::with_capacity((rows * cols) as usize);
    for (r, row_layouts) in texts.into_iter().enumerate() {
        for (c, text) in row_layouts.into_iter().enumerate() {
            let rect = Rect::new(col_x[c], row_y[r], col_x[c + 1], row_y[r + 1]);
            cells.push(CellLayout {
                row: r as u32,
                col: c as u32,
                rect,
                origin: Point::new(rect.x0 + pad, rect.y0 + pad),
                text,
                style: cell_style(&grid, r as u32, c as u32),
            });
        }
    }
    TableLayout {
        size: Size::new(col_x.last().copied().unwrap_or(0.0), row_y.last().copied().unwrap_or(0.0)),
        col_x,
        row_y,
        cells,
        header_rows: grid.style.header_rows.min(rows),
    }
}

/// The part of a table placed in one frame: the repeated header rows, then body rows.
#[derive(Clone, Debug, PartialEq)]
pub struct TableSlice {
    pub header: Range<u32>,
    pub body: Range<u32>,
    /// Height used in the frame.
    pub height: f64,
}

/// Result of flowing a table through a chain of frames.
#[derive(Clone, Debug, PartialEq)]
pub struct TableFlow {
    /// One slice per frame, in order.
    pub slices: Vec<TableSlice>,
    /// Rows that did not fit in any frame.
    pub overset: bool,
}

/// Flows body rows through frames of the given heights. Every slice repeats the header rows
/// (Req 38.2). A frame that cannot hold the header plus one body row stays empty. Rows are
/// never split.
pub fn flow_rows(layout: &TableLayout, frame_heights: &[f64]) -> TableFlow {
    let rows = layout.row_y.len().saturating_sub(1) as u32;
    let header = 0..layout.header_rows;
    let header_h = layout.rows_height(header.clone());
    let mut next = layout.header_rows;
    let mut slices = Vec::with_capacity(frame_heights.len());
    for &fh in frame_heights {
        let mut used = header_h;
        let start = next;
        while next < rows {
            let h = layout.row_height(next);
            if used + h > fh + 1e-9 {
                break;
            }
            used += h;
            next += 1;
        }
        if next == start && start < rows {
            // Nothing fits: leave the frame empty rather than showing a lone header.
            slices.push(TableSlice { header: 0..0, body: start..start, height: 0.0 });
        } else {
            slices.push(TableSlice { header: header.clone(), body: start..next, height: used });
        }
    }
    TableFlow { slices, overset: next < rows }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::global_fonts;
    use lamina_scene::{TableStyle, TextAlign};

    fn grid(rows: u32, cols: u32, f: impl Fn(u32, u32) -> String) -> TableGrid {
        let cells = (0..rows).flat_map(|r| (0..cols).map(move |c| (r, c))).map(|(r, c)| f(r, c)).collect();
        TableGrid { rows, columns: cols, cells, style: TableStyle::default(), cell_styles: Vec::new() }
    }

    #[test]
    fn fixed_widths_and_padding_are_exact() {
        let mut g = grid(2, 2, |r, c| format!("r{r}c{c}"));
        g.style.columns = vec![ColumnWidth::Fixed(80.0), ColumnWidth::Fixed(120.0)];
        g.style.padding = 6.0;
        let t = layout_table(global_fonts(), &g, None);
        assert_eq!(t.col_x, vec![0.0, 80.0, 200.0]);
        assert_eq!(t.size.width, 200.0);
        let c = t.cell(1, 1).unwrap();
        assert_eq!(c.origin, Point::new(86.0, c.rect.y0 + 6.0));
        assert!(t.row_height(0) >= 12.0 * 1.2 + 12.0 - 1e-9);
    }

    #[test]
    fn auto_columns_follow_content_and_shrink_to_fit() {
        let g = grid(2, 2, |r, c| if (r, c) == (1, 0) { "a much longer cell text".into() } else { "x".into() });
        let t = layout_table(global_fonts(), &g, None);
        assert!(t.col_width(0) > t.col_width(1) * 3.0);
        let narrow = layout_table(global_fonts(), &g, Some(t.size.width / 2.0));
        assert!(narrow.size.width < t.size.width);
        assert!(narrow.col_width(1) >= 2.0 * g.style.padding + g.style.font_size - 1e-9);
    }

    #[test]
    fn row_height_grows_with_wrapped_content() {
        let mut g = grid(2, 1, |r, _| if r == 0 { "one".into() } else { "word ".repeat(30) });
        g.style.columns = vec![ColumnWidth::Fixed(60.0)];
        let t = layout_table(global_fonts(), &g, None);
        assert!(t.row_height(1) > t.row_height(0) * 2.0);
    }

    #[test]
    fn cell_alignment_is_laid_out() {
        let mut g = grid(1, 1, |_, _| "hi".into());
        g.style.columns = vec![ColumnWidth::Fixed(200.0)];
        let left = layout_table(global_fonts(), &g, None);
        g.cell_styles = vec![CellStyle { align: TextAlign::Right, ..CellStyle::default() }];
        let right = layout_table(global_fonts(), &g, None);
        let x = |t: &TableLayout| t.cells[0].text.glyphs.first().map(|g| g.x).unwrap();
        assert!(x(&right) > x(&left) + 100.0);
    }

    #[test]
    fn header_rows_repeat_in_every_frame() {
        let mut g = grid(7, 1, |r, _| format!("row {r}"));
        g.style.header_rows = 1;
        g.style.columns = vec![ColumnWidth::Fixed(100.0)];
        let t = layout_table(global_fonts(), &g, None);
        let h = t.row_height(0);
        // Each frame holds the header and two body rows.
        let flow = flow_rows(&t, &[h * 3.0, h * 3.0, h * 3.0]);
        assert_eq!(flow.slices.iter().map(|s| s.body.clone()).collect::<Vec<_>>(), vec![1..3, 3..5, 5..7]);
        assert!(flow.slices.iter().all(|s| s.header == (0..1)));
        assert!(!flow.overset);
        let short = flow_rows(&t, &[h * 3.0]);
        assert!(short.overset);
        let tiny = flow_rows(&t, &[h * 0.5, h * 2.0]);
        assert_eq!(tiny.slices[0].body, 1..1);
        assert_eq!(tiny.slices[1].body, 1..2);
    }
}
