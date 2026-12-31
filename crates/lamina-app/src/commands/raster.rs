//! Tauri commands for raster import (Req 23.4). The logic is in `core::raster`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::raster::ImportedImageDto;
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Imports a PNG, JPEG or WebP file as a raster layer on the first artboard. Returns the layer.
#[tauri::command]
#[specta::specta]
pub fn import_image(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.import_image(&path))
}

/// Shows the native Open dialog for images (PNG, JPEG, WebP), imports the chosen file and selects\r\n/// the new layer. Returns `null` when
/// cancelled.
#[tauri::command]
#[specta::specta]
pub async fn import_image_dialog(app: AppHandle, state: State<'_, AppState>) -> Result<Option<ImportedImageDto>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let picked = app
        .dialog()
        .file()
        .add_filter("Images (PNG, JPEG, WebP)", &["png", "jpg", "jpeg", "webp"])
        .blocking_pick_file()
        .and_then(|f| f.into_path().ok());
    match picked {
        Some(p) => state.with_core(&app, |c| c.import_image_report(&p.to_string_lossy())).map(Some),
        None => Ok(None),
    }
}
