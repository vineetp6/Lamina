//! Draws `Table` nodes (Req 38.1): cell fills, cell text through the shared [`TextDrawer`]
//! and border lines. Layouts are cached per node until the grid changes.

use std::collections::HashMap;

use kurbo::{Affine, Line, Rect};
use lamina_scene::{Node, NodeId, NodeKind, TableGrid};
use lamina_text::table::{flow_rows, layout_table, TableLayout, TableSlice};
use lamina_text::global_fonts;
use peniko::Fill;
use vello::Scene;

use crate::scene_builder::solid;
use crate::text_draw::{TextDrawer, TextStats};

struct Cached {
    grid: TableGrid,
    layout: TableLayout,
    used: bool,
}

/// Per-renderer table state: the layout cache.
#[derive(Default)]
pub struct TableDrawer {
    layouts: HashMap<NodeId, Cached>,
}

/// What one table draw did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TableStats {
    pub cells: usize,
    pub layouts_built: usize,
    pub text: usize,
}

impl TableDrawer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cache_len(&self) -> usize {
        self.layouts.len()
    }

    /// Drops cached layouts of tables that were not drawn since the last call.
    pub fn end_frame(&mut self) {
        self.layouts.retain(|_, c| std::mem::take(&mut c.used));
    }

    /// The layout of a `Table` node, from the cache when the grid is unchanged.
    pub fn layout_for(&mut self, id: NodeId, node: &Node) -> Option<(&TableLayout, bool)> {
        let NodeKind::Table { grid } = &node.kind else { return None };
        let fresh = !self.layouts.get(&id).is_some_and(|c| &c.grid == grid);
        if fresh {
            let layout = layout_table(global_fonts(), grid, None);
            self.layouts.insert(id, Cached { grid: grid.clone(), layout, used: true });
        }
        let c = self.layouts.get_mut(&id)?;
        c.used = true;
        Some((&c.layout, fresh))
    }

    /// Draws a `Table` node in one piece. `world` is the node's world transform and `base`
    /// maps world to screen.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_node(&mut self, scene: &mut Scene, text: &mut TextDrawer, id: NodeId, node: &Node, base: Affine, world: Affine, view: Rect) -> TableStats {
        let Some((layout, fresh)) = self.layout_for(id, node) else { return TableStats::default() };
        let layout = layout.clone();
        let NodeKind::Table { grid } = &node.kind else { return TableStats::default() };
        let bounds = world.transform_rect_bbox(Rect::new(0.0, 0.0, layout.size.width, layout.size.height));
        if bounds.x1 < view.x0 || bounds.x0 > view.x1 || bounds.y1 < view.y0 || bounds.y0 > view.y1 {
            return TableStats { layouts_built: usize::from(fresh), ..TableStats::default() };
        }
        let rows = layout.row_y.len().saturating_sub(1) as u32;
        let all = TableSlice { header: 0..0, body: 0..rows, height: layout.size.height };
        let mut stats = draw_slice(scene, text, &layout, grid, &all, base * world);
        stats.layouts_built = usize::from(fresh);
        stats
    }
}

/// Draws one frame's worth of a table (repeated header rows, then body rows) with its top-left
/// corner at `transform`'s origin (Req 38.2).
pub fn draw_slice(scene: &mut Scene, text: &mut TextDrawer, layout: &TableLayout, grid: &TableGrid, slice: &TableSlice, transform: Affine) -> TableStats {
    let mut stats = TableStats::default();
    let rows: Vec<u32> = slice.header.clone().chain(slice.body.clone()).collect();
    // Rows are stacked from the top of the frame, so each row shifts by the height above it.
    let mut y = 0.0;
    let mut placed = Vec::with_capacity(rows.len());
    for r in &rows {
        placed.push((*r, y));
        y += layout.row_height(*r);
    }
    for &(r, top) in &placed {
        let shift = top - layout.row_y[r as usize];
        let at = transform * Affine::translate((0.0, shift));
        for cell in layout.cells.iter().filter(|c| c.row == r) {
            if let Some(fill) = cell.style.fill {
                scene.fill(Fill::NonZero, at, &solid(fill), None, &cell.rect);
            }
            let s: TextStats = text.draw_layout(scene, &cell.text, at * Affine::translate((cell.origin.x, cell.origin.y)));
            stats.text += s.glyphs;
            stats.cells += 1;
        }
    }
    if let Some(b) = grid.style.border.filter(|b| b.width > 0.0) {
        let stroke = kurbo::Stroke::new(b.width);
        let brush = solid(b.color);
        let width = layout.size.width;
        // Horizontal lines at the top of each row and the bottom of the last.
        let mut ys: Vec<f64> = placed.iter().map(|(_, top)| *top).collect();
        ys.push(y);
        for ly in ys {
            scene.stroke(&stroke, transform, &brush, None, &Line::new((0.0, ly), (width, ly)));
        }
        for x in &layout.col_x {
            scene.stroke(&stroke, transform, &brush, None, &Line::new((*x, 0.0), (*x, y)));
        }
    }
    stats
}

/// Heights-based convenience: the slices a table takes when it flows through `frame_heights`.
pub fn table_slices(layout: &TableLayout, frame_heights: &[f64]) -> Vec<TableSlice> {
    flow_rows(layout, frame_heights).slices
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{CellStyle, ColumnWidth, Rgba, TableStyle};

    fn node() -> Node {
        let grid = TableGrid {
            rows: 3,
            columns: 2,
            cells: (0..6).map(|i| format!("c{i}")).collect(),
            style: TableStyle { columns: vec![ColumnWidth::Fixed(60.0); 2], header_rows: 1, ..TableStyle::default() },
            cell_styles: vec![CellStyle { fill: Some(Rgba::new(1.0, 0.0, 0.0, 1.0)), ..CellStyle::default() }],
        };
        Node::new("t", NodeKind::Table { grid })
    }

    #[test]
    fn draws_cells_and_caches_layout() {
        let n = node();
        let mut d = TableDrawer::new();
        let mut text = TextDrawer::new();
        let mut scene = Scene::new();
        let view = Rect::new(-1000.0, -1000.0, 1000.0, 1000.0);
        let s1 = d.draw_node(&mut scene, &mut text, NodeId(1), &n, Affine::IDENTITY, Affine::IDENTITY, view);
        assert_eq!((s1.cells, s1.layouts_built), (6, 1));
        assert!(s1.text > 0);
        let s2 = d.draw_node(&mut scene, &mut text, NodeId(1), &n, Affine::IDENTITY, Affine::IDENTITY, view);
        assert_eq!(s2.layouts_built, 0);
        assert_eq!(d.cache_len(), 1);
        // Off screen: nothing is drawn.
        let far = Rect::new(5000.0, 5000.0, 6000.0, 6000.0);
        assert_eq!(d.draw_node(&mut scene, &mut text, NodeId(1), &n, Affine::IDENTITY, Affine::IDENTITY, far).cells, 0);
    }

    #[test]
    fn slice_repeats_header_rows() {
        let n = node();
        let mut d = TableDrawer::new();
        let (layout, _) = d.layout_for(NodeId(1), &n).unwrap();
        let layout = layout.clone();
        let NodeKind::Table { grid } = &n.kind else { unreachable!() };
        let h = layout.row_height(0);
        let slices = table_slices(&layout, &[h * 2.0, h * 2.0]);
        assert_eq!(slices.len(), 2);
        let mut text = TextDrawer::new();
        let mut scene = Scene::new();
        for s in &slices {
            assert_eq!(s.header, 0..1);
            let st = draw_slice(&mut scene, &mut text, &layout, grid, s, Affine::IDENTITY);
            // Header row (2 cells) plus one body row (2 cells).
            assert_eq!(st.cells, 4);
        }
    }
}
