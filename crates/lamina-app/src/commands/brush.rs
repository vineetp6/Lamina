//! Tauri commands for the Brush Engine (Req 31). The logic is in `core::brush`. Every finished
//! stroke is one undo step.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::brush::{BrushEventDto, BrushResultDto, BrushSettingsDto, BrushTipInfoDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Loads a grayscale PNG as the custom brush tip.
#[tauri::command]
#[specta::specta]
pub fn brush_import_tip(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<BrushTipInfoDto, BridgeError> {
    state.with_core(&app, |c| c.brush_import_tip(&path))
}

/// Shows the native Open dialog for a PNG tip and loads it. Returns `null` when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn brush_import_tip_dialog(app: AppHandle, state: State<'_, AppState>) -> Result<Option<BrushTipInfoDto>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let picked = app.dialog().file().add_filter("PNG tip", &["png"]).blocking_pick_file().and_then(|f| f.into_path().ok());
    match picked {
        Some(p) => state.with_core(&app, |c| c.brush_import_tip(&p.to_string_lossy())).map(Some),
        None => Ok(None),
    }
}

/// Sets the brush. With `mask` the strokes paint that node's raster mask toward `mask_value`.
#[tauri::command]
#[specta::specta]
pub fn brush_configure(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: BrushSettingsDto,
    mask: Option<NodeIdDto>,
    mask_value: u8,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.brush_configure(settings, mask, mask_value))
}

/// One pointer event of a stroke. Returns the result when the stroke finished.
#[tauri::command]
#[specta::specta]
pub fn brush_event(app: AppHandle, state: State<'_, AppState>, event: BrushEventDto) -> Result<Option<BrushResultDto>, BridgeError> {
    state.with_core(&app, |c| c.brush_event(&event))
}

/// Drops an unfinished stroke.
#[tauri::command]
#[specta::specta]
pub fn brush_cancel(app: AppHandle, state: State<'_, AppState>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.brush_cancel();
        Ok(())
    })
}
