//! Page grids: margins, columns, gutters, modular rows and the document baseline grid
//! (Req 34.1, 34.2, 34.3).
//!
//! Everything here is pure geometry. A grid is valid when its columns and gutters add up to
//! the content width exactly, which holds by construction: the column width is derived as
//! `(content - (columns - 1) * gutter) / columns`.

use lamina_scene::kurbo::{Rect, Size};
use serde::{Deserialize, Serialize};

/// Which side of a spread a page sits on. Right pages are odd-numbered (recto).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageSide {
    Left,
    Right,
}

/// Page margins. `inside` is the binding side, so it is the left margin on a right page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Margins {
    pub top: f64,
    pub bottom: f64,
    pub inside: f64,
    pub outside: f64,
}

impl Margins {
    pub const fn uniform(v: f64) -> Self {
        Self { top: v, bottom: v, inside: v, outside: v }
    }

    /// `(left, right)` margins for a page on `side`.
    pub fn horizontal(&self, side: PageSide) -> (f64, f64) {
        match side {
            PageSide::Right => (self.inside, self.outside),
            PageSide::Left => (self.outside, self.inside),
        }
    }
}

/// Why a grid cannot be used on a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridError {
    NotFinite,
    Negative,
    ZeroCount,
    /// Margins and gutters leave no room for the columns or rows.
    NoRoom,
}

impl std::fmt::Display for GridError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            GridError::NotFinite => "grid values must be finite",
            GridError::Negative => "margins and gutters cannot be negative",
            GridError::ZeroCount => "a grid needs at least one column and one row",
            GridError::NoRoom => "margins and gutters leave no room for the columns or rows",
        })
    }
}

impl std::error::Error for GridError {}

/// Margins, columns, gutters and modular rows of a page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub margins: Margins,
    pub columns: u32,
    pub gutter: f64,
    /// Modular rows; `1` means one module spanning the full content height.
    pub rows: u32,
    pub row_gutter: f64,
}

impl Default for Grid {
    fn default() -> Self {
        Self { margins: Margins::uniform(36.0), columns: 1, gutter: 12.0, rows: 1, row_gutter: 12.0 }
    }
}

/// Equal tracks of `count` separated by `gap`, filling `length`: `(offset, size)` pairs.
fn tracks(length: f64, count: u32, gap: f64) -> Vec<(f64, f64)> {
    let n = f64::from(count);
    let size = (length - (n - 1.0) * gap) / n;
    (0..count).map(|i| (f64::from(i) * (size + gap), size)).collect()
}

impl Grid {
    /// Checks the grid against a page of `page` size.
    pub fn validate(&self, page: Size) -> Result<(), GridError> {
        let m = &self.margins;
        let vals = [m.top, m.bottom, m.inside, m.outside, self.gutter, self.row_gutter, page.width, page.height];
        if vals.iter().any(|v| !v.is_finite()) {
            return Err(GridError::NotFinite);
        }
        if vals[..6].iter().any(|v| *v < 0.0) {
            return Err(GridError::Negative);
        }
        if self.columns == 0 || self.rows == 0 {
            return Err(GridError::ZeroCount);
        }
        let (w, h) = (page.width - m.inside - m.outside, page.height - m.top - m.bottom);
        let cols = f64::from(self.columns);
        let rows = f64::from(self.rows);
        if w - (cols - 1.0) * self.gutter <= 0.0 || h - (rows - 1.0) * self.row_gutter <= 0.0 {
            return Err(GridError::NoRoom);
        }
        Ok(())
    }

    /// The area inside the margins, in page coordinates.
    pub fn content_rect(&self, page: Size, side: PageSide) -> Rect {
        let (l, r) = self.margins.horizontal(side);
        Rect::new(l, self.margins.top, page.width - r, page.height - self.margins.bottom)
    }

    /// Column rectangles (full content height), left to right, in page coordinates.
    pub fn column_rects(&self, page: Size, side: PageSide) -> Vec<Rect> {
        let c = self.content_rect(page, side);
        tracks(c.width(), self.columns, self.gutter)
            .into_iter()
            .map(|(x, w)| Rect::new(c.x0 + x, c.y0, c.x0 + x + w, c.y1))
            .collect()
    }

    /// Modules (rows x columns, row-major) in page coordinates.
    pub fn module_rects(&self, page: Size, side: PageSide) -> Vec<Rect> {
        let c = self.content_rect(page, side);
        let cols = tracks(c.width(), self.columns, self.gutter);
        let rows = tracks(c.height(), self.rows, self.row_gutter);
        let mut out = Vec::with_capacity(cols.len() * rows.len());
        for (y, h) in &rows {
            for (x, w) in &cols {
                out.push(Rect::new(c.x0 + x, c.y0 + y, c.x0 + x + w, c.y0 + y + h));
            }
        }
        out
    }
}

/// The document baseline grid: lines at `offset + k * spacing` from the top of each page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaselineGrid {
    pub offset: f64,
    pub spacing: f64,
}

impl BaselineGrid {
    /// A grid needs a finite offset and a positive finite spacing.
    pub fn is_valid(&self) -> bool {
        self.offset.is_finite() && self.spacing.is_finite() && self.spacing > 0.0
    }

    /// Grid lines `y` with `y0 <= y <= y1`, top to bottom. Empty for an invalid grid.
    pub fn lines_in(&self, y0: f64, y1: f64) -> Vec<f64> {
        if !self.is_valid() || !y0.is_finite() || !y1.is_finite() || y1 < y0 {
            return Vec::new();
        }
        let first = ((y0 - self.offset) / self.spacing).ceil();
        let last = ((y1 - self.offset) / self.spacing).floor();
        let mut out = Vec::new();
        let mut k = first;
        while k <= last {
            out.push(self.offset + k * self.spacing);
            k += 1.0;
        }
        out
    }
}

/// The grid line nearest to `y`, or `None` for an invalid grid or non-finite `y`.
pub fn nearest_baseline(grid: &BaselineGrid, y: f64) -> Option<f64> {
    if !grid.is_valid() || !y.is_finite() {
        return None;
    }
    Some(grid.offset + ((y - grid.offset) / grid.spacing).round() * grid.spacing)
}

/// The first grid line at or below `y` (greater or equal), where a text line's baseline lands
/// when it snaps to the next grid line.
pub fn next_baseline(grid: &BaselineGrid, y: f64) -> Option<f64> {
    if !grid.is_valid() || !y.is_finite() {
        return None;
    }
    Some(grid.offset + ((y - grid.offset) / grid.spacing).ceil() * grid.spacing)
}

/// Snaps `y` to the nearest baseline when it is within `tolerance`. This is the entry point
/// for the editor's `Snapper`.
pub fn snap_to_baseline(grid: &BaselineGrid, y: f64, tolerance: f64) -> Option<f64> {
    let line = nearest_baseline(grid, y)?;
    (tolerance >= 0.0 && (line - y).abs() <= tolerance).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_and_gutters_sum_to_content_width() {
        let g = Grid { columns: 3, gutter: 10.0, ..Grid::default() };
        let page = Size::new(600.0, 800.0);
        let cols = g.column_rects(page, PageSide::Right);
        let content = g.content_rect(page, PageSide::Right);
        let sum: f64 = cols.iter().map(|c| c.width()).sum::<f64>() + 2.0 * 10.0;
        assert!((sum - content.width()).abs() < 1e-9);
        assert!((cols[0].x0 - content.x0).abs() < 1e-9 && (cols[2].x1 - content.x1).abs() < 1e-9);
        assert!((cols[1].x0 - cols[0].x1 - 10.0).abs() < 1e-9);
    }

    #[test]
    fn modules_are_rows_times_columns_and_mirror_on_left_pages() {
        let g = Grid {
            margins: Margins { top: 10.0, bottom: 20.0, inside: 30.0, outside: 40.0 },
            columns: 2,
            rows: 3,
            ..Grid::default()
        };
        let page = Size::new(500.0, 700.0);
        assert_eq!(g.module_rects(page, PageSide::Right).len(), 6);
        assert_eq!(g.content_rect(page, PageSide::Right).x0, 30.0);
        assert_eq!(g.content_rect(page, PageSide::Left).x0, 40.0);
        let m = g.module_rects(page, PageSide::Left);
        assert!((m[5].y1 - 680.0).abs() < 1e-9);
    }

    #[test]
    fn validate_rejects_bad_grids() {
        let page = Size::new(100.0, 100.0);
        assert_eq!(Grid { columns: 0, ..Grid::default() }.validate(page), Err(GridError::ZeroCount));
        assert_eq!(Grid { gutter: -1.0, ..Grid::default() }.validate(page), Err(GridError::Negative));
        assert_eq!(Grid { columns: 20, ..Grid::default() }.validate(page), Err(GridError::NoRoom));
        assert_eq!(Grid { gutter: f64::NAN, ..Grid::default() }.validate(page), Err(GridError::NotFinite));
        assert!(Grid::default().validate(page).is_ok());
    }

    #[test]
    fn baseline_snap_and_lines() {
        let b = BaselineGrid { offset: 5.0, spacing: 12.0 };
        assert_eq!(nearest_baseline(&b, 18.0), Some(17.0));
        assert_eq!(next_baseline(&b, 18.0), Some(29.0));
        assert_eq!(next_baseline(&b, 17.0), Some(17.0));
        assert_eq!(snap_to_baseline(&b, 18.0, 2.0), Some(17.0));
        assert_eq!(snap_to_baseline(&b, 23.0, 2.0), None);
        assert_eq!(b.lines_in(0.0, 30.0), vec![5.0, 17.0, 29.0]);
        let bad = BaselineGrid { offset: 0.0, spacing: 0.0 };
        assert_eq!(snap_to_baseline(&bad, 1.0, 5.0), None);
        assert!(bad.lines_in(0.0, 10.0).is_empty());
    }
}
