//! Tauri commands for Swatches and Recolor (Req 21, 22). The logic is in `core::swatches`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::swatches::{
    HarmonyDto, HarmonyMoveDto, RecolorPreviewDto, SwatchBookDto, SwatchDto,
};
use crate::dto::{NodeIdDto, RgbaDto};
use crate::error::BridgeError;

/// The swatch list of this session.
#[tauri::command]
#[specta::specta]
pub fn list_swatches(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SwatchDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.list_swatches()))
}

/// Adds a swatch. Edits to a global swatch update every node bound to it.
#[tauri::command]
#[specta::specta]
pub fn create_swatch(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    color: RgbaDto,
    global: bool,
) -> Result<SwatchDto, BridgeError> {
    state.with_core(&app, |c| c.create_swatch(&name, color, global))
}

/// Renames a swatch and or changes its colour.
#[tauri::command]
#[specta::specta]
pub fn edit_swatch(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    name: Option<String>,
    color: Option<RgbaDto>,
) -> Result<SwatchDto, BridgeError> {
    state.with_core(&app, |c| c.edit_swatch(id, name.as_deref(), color))
}

/// Removes a swatch that no node uses.
#[tauri::command]
#[specta::specta]
pub fn delete_swatch(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.delete_swatch(id))
}

/// Applies a swatch to the `fill` or `stroke` of a vector path and links them.
#[tauri::command]
#[specta::specta]
pub fn apply_swatch(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    node: NodeIdDto,
    property: String,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.apply_swatch(id, node, &property))
}

/// The shipped swatch books followed by the imported ones.
#[tauri::command]
#[specta::specta]
pub fn list_swatch_books(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SwatchBookDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.list_swatch_books()))
}

/// Adds a swatch book from JSON text.
#[tauri::command]
#[specta::specta]
pub fn import_swatch_book(app: AppHandle, state: State<'_, AppState>, json: String) -> Result<SwatchBookDto, BridgeError> {
    state.with_core(&app, |c| c.import_swatch_book(&json))
}

/// The JSON text of a swatch book.
#[tauri::command]
#[specta::specta]
pub fn export_swatch_book(app: AppHandle, state: State<'_, AppState>, name: String) -> Result<String, BridgeError> {
    state.with_core(&app, |c| c.export_swatch_book(&name))
}

/// Adds one entry of a book to the swatch list.
#[tauri::command]
#[specta::specta]
pub fn add_book_swatch(
    app: AppHandle,
    state: State<'_, AppState>,
    book: String,
    index: u32,
) -> Result<SwatchDto, BridgeError> {
    state.with_core(&app, |c| c.add_book_swatch(&book, index))
}

/// The distinct colours of the nodes and their descendants.
#[tauri::command]
#[specta::specta]
pub fn recolor_palette(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdDto>) -> Result<Vec<RgbaDto>, BridgeError> {
    state.with_core(&app, |c| c.recolor_palette(&ids))
}

/// What each palette colour becomes under a harmony move. Changes nothing.
#[tauri::command]
#[specta::specta]
pub fn recolor_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<NodeIdDto>,
    mv: HarmonyMoveDto,
    lock_contrast: bool,
) -> Result<RecolorPreviewDto, BridgeError> {
    state.with_core(&app, |c| c.recolor_preview(&ids, mv, lock_contrast))
}

/// Recolors the nodes as one undoable step.
#[tauri::command]
#[specta::specta]
pub fn recolor_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<NodeIdDto>,
    mv: HarmonyMoveDto,
    lock_contrast: bool,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.recolor_apply(&ids, mv, lock_contrast))
}

/// Hues of a harmony rule around a base hue.
#[tauri::command]
#[specta::specta]
pub fn harmony_wheel(app: AppHandle, state: State<'_, AppState>, rule: HarmonyDto, base_hue: f64) -> Result<Vec<f64>, BridgeError> {
    state.with_core(&app, |c| c.harmony_hues(rule, base_hue))
}
