//! Tauri commands for tables and Data Merge (Req 38). The logic is in core::tables.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::tables::{CellStyleDto, TableDto, TableStyleDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Creates an empty table at a world position.
#[tauri::command]
#[specta::specta]
pub fn table_create(
    app: AppHandle,
    state: State<'_, AppState>,
    parent: Option<NodeIdDto>,
    x: f64,
    y: f64,
    rows: u32,
    columns: u32,
) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.table_create(parent, x, y, rows, columns))
}

#[tauri::command]
#[specta::specta]
pub fn table_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<TableDto, BridgeError> {
    state.with_core(&app, |c| c.table_get(id))
}

#[tauri::command]
#[specta::specta]
pub fn table_edit_cell(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, row: u32, col: u32, text: String) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.table_edit_cell(id, row, col, &text))
}

#[tauri::command]
#[specta::specta]
pub fn table_set_style(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    style: TableStyleDto,
    cell_styles: Vec<CellStyleDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.table_set_style(id, &style, &cell_styles))
}

/// The {{field}} names a template uses.
#[tauri::command]
#[specta::specta]
pub fn merge_fields(app: AppHandle, state: State<'_, AppState>, template: NodeIdDto) -> Result<Vec<String>, BridgeError> {
    state.with_core(&app, |c| c.merge_fields(template))
}

/// Asks for a CSV or JSON file and starts merging it into copies of the template. Returns the
/// job id (its payload is a `MergeReportDto` as JSON), or null when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn data_merge_dialog(app: AppHandle, state: State<'_, AppState>, template: NodeIdDto) -> Result<Option<u32>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let picked = app
        .dialog()
        .file()
        .add_filter("Data files", &["csv", "json"])
        .blocking_pick_file()
        .and_then(|f| f.into_path().ok());
    match picked {
        Some(p) => state.start_job(&app, |c| c.data_merge_job(template, &p)).map(Some),
        None => Ok(None),
    }
}
