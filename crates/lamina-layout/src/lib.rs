//! lamina-layout: the headless page model for editorial layout.
//!
//! Pages, facing spreads, Parent Pages with per-page overrides, page and section numbering,
//! margins, columns, gutters, modular row grids and the document baseline grid. Resolution is
//! derived data and is recomputed from the scene graph on demand.

pub mod autolayout;
pub mod connectors;
pub mod constraints;
pub mod grid;
pub mod page;

pub use grid::{
    nearest_baseline, next_baseline, snap_to_baseline, BaselineGrid, Grid, GridError, Margins, PageSide,
};
pub use page::*;

pub use autolayout::{layout_frame, solve_tree, ChildLayout, FrameLayout, LayoutEngine};

pub use constraints::{apply_pins, effective_pin, preview_resize, resize_to_breakpoint, NodeGeom, ResizeError};
