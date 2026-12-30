//! Tauri commands for pages, spreads, Parent Pages and brand guidelines (Req 33, 34, 39.1). The
//! logic is in core::pages.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::pages::{BaselineDto, BrandResultDto, GridDto, ItemOverrideDto, PagesDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Pages with numbering, spreads, Parent Pages and the baseline grid.
#[tauri::command]
#[specta::specta]
pub fn pages_list(app: AppHandle, state: State<'_, AppState>) -> Result<PagesDto, BridgeError> {
    state.with_core(&app, |c| c.pages_list())
}

/// A small SVG picture of a page.
#[tauri::command]
#[specta::specta]
pub fn page_thumbnail(app: AppHandle, state: State<'_, AppState>, page: NodeIdDto) -> Result<String, BridgeError> {
    state.with_core(&app, |c| c.page_thumbnail(page))
}

/// Adds a page at the end, or into a spread. parent is a Parent Page.
#[tauri::command]
#[specta::specta]
pub fn page_add(
    app: AppHandle,
    state: State<'_, AppState>,
    width: f64,
    height: f64,
    parent: Option<NodeIdDto>,
    spread: Option<u32>,
) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.page_add(width, height, parent, spread))
}

/// Adds a spread of facing pages.
#[tauri::command]
#[specta::specta]
pub fn spread_add(
    app: AppHandle,
    state: State<'_, AppState>,
    width: f64,
    height: f64,
    pages: u32,
    parent: Option<NodeIdDto>,
) -> Result<Vec<NodeIdDto>, BridgeError> {
    state.with_core(&app, |c| c.spread_add(width, height, pages, parent))
}

/// Adds a Parent Page.
#[tauri::command]
#[specta::specta]
pub fn parent_page_add(app: AppHandle, state: State<'_, AppState>, width: f64, height: f64) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.parent_page_add(width, height))
}

/// Assigns a Parent Page to a page, or removes it with null.
#[tauri::command]
#[specta::specta]
pub fn page_set_parent(app: AppHandle, state: State<'_, AppState>, page: NodeIdDto, parent: Option<NodeIdDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.page_set_parent(page, parent))
}

/// Moves or hides a Parent Page item on one page. null removes the override.
#[tauri::command]
#[specta::specta]
pub fn page_override_item(
    app: AppHandle,
    state: State<'_, AppState>,
    page: NodeIdDto,
    item: NodeIdDto,
    over: Option<ItemOverrideDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.page_override_item(page, item, over))
}

/// Sets the margins and columns of a page. null inherits the Parent Page grid.
#[tauri::command]
#[specta::specta]
pub fn page_set_grid(app: AppHandle, state: State<'_, AppState>, page: NodeIdDto, grid: Option<GridDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.page_set_grid(page, grid))
}

/// Starts a section at a page. With no start and no marker the section is removed.
#[tauri::command]
#[specta::specta]
pub fn page_set_section(
    app: AppHandle,
    state: State<'_, AppState>,
    page: NodeIdDto,
    start: Option<i32>,
    marker: Option<String>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.page_set_section(page, start, marker))
}

/// Sets or clears the document baseline grid.
#[tauri::command]
#[specta::specta]
pub fn baseline_set(app: AppHandle, state: State<'_, AppState>, grid: Option<BaselineDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.baseline_set(grid))
}

/// Appends brand guideline pages built from swatches, styles, tokens and symbols.
#[tauri::command]
#[specta::specta]
pub fn brand_generate(app: AppHandle, state: State<'_, AppState>) -> Result<BrandResultDto, BridgeError> {
    state.with_core(&app, |c| c.brand_generate())
}
