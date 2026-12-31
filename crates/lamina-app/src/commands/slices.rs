//! Tauri commands for digital export (Req 56): asset slices and animation export. The logic is
//! in `core::slices`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::slices::{AnimationFormatDto, SliceDto, SliceOutputDto, SliceSourceDto};
use crate::error::BridgeError;

/// Every slice with its size and the pixel size of each output.
#[tauri::command]
#[specta::specta]
pub fn slices_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SliceDto>, BridgeError> {
    state.with_core(&app, |c| c.slices_list())
}

/// Adds a slice and returns its id. One undoable step.
#[tauri::command]
#[specta::specta]
pub fn slice_add(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    source: SliceSourceDto,
    outputs: Vec<SliceOutputDto>,
) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.slice_add(name, source, outputs))
}

/// Replaces a slice's name, source and outputs. One undoable step.
#[tauri::command]
#[specta::specta]
pub fn slice_edit(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    name: String,
    source: SliceSourceDto,
    outputs: Vec<SliceOutputDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.slice_edit(id, name, source, outputs))
}

#[tauri::command]
#[specta::specta]
pub fn slice_remove(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.slice_remove(id))
}

/// Asks for a folder, then exports the slices with these ids (all when null) into it. Returns
/// the job id (its payload is a `SliceExportReportDto` as JSON), or null when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn slices_export_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Option<Vec<u32>>,
) -> Result<Option<u32>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let default = state.with_core(&app, |c| Ok(c.slices_default_dir()))?;
    let mut dlg = app.dialog().file();
    if let Some(parent) = default.parent().filter(|d| !d.as_os_str().is_empty() && d.is_dir()) {
        dlg = dlg.set_directory(parent);
    }
    let picked = dlg.blocking_pick_folder().and_then(|f| f.into_path().ok());
    state.start_job(&app, |c| c.slices_export_picked_job(ids, picked))
}

/// Asks where to save the animation file, then writes the prototype transitions as CSS or
/// JSON. Returns the job id (its payload is the path as a JSON string), or null when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn animation_export_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    format: AnimationFormatDto,
) -> Result<Option<u32>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let default = state.with_core(&app, |c| Ok(c.animation_default_path(format)))?;
    let (label, ext) = match format {
        AnimationFormatDto::Css => ("CSS stylesheet", "css"),
        AnimationFormatDto::Json => ("JSON animation", "json"),
    };
    let mut dlg = app.dialog().file().add_filter(label, &[ext]);
    if let Some(dir) = default.parent().filter(|d| !d.as_os_str().is_empty()) {
        dlg = dlg.set_directory(dir);
    }
    if let Some(name) = default.file_name() {
        dlg = dlg.set_file_name(name.to_string_lossy().into_owned());
    }
    let picked = dlg.blocking_save_file().and_then(|f| f.into_path().ok());
    state.start_job(&app, |c| c.animation_export_picked_job(picked, format))
}

/// Shows the Save As dialog (or the Export dialog when `include_document` is false) with a
/// filter for each format and returns the chosen path and the format its extension selects.
/// Nothing is written. Returns `null` when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn save_as_pick_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    include_document: bool,
) -> Result<Option<crate::dialog::SavePickDto>, BridgeError> {
    let default = state.with_core(&app, |c| Ok(c.save_dialog_default(crate::dialog::FileKind::Document)))?;
    Ok(crate::dialog::pick_save_path(&crate::dialog::TauriDialog(app.clone()), &default, include_document))
}

/// Starts rendering the active artboard or the selection to `path` as PNG, JPEG, WebP or AVIF.
/// The format comes from the extension. Returns the job id; its payload is a
/// `SliceExportReportDto`. The document path and the unsaved-changes flag do not change.
#[tauri::command]
#[specta::specta]
pub fn export_image(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    options: crate::core::slices::ImageExportOptionsDto,
) -> Result<u32, BridgeError> {
    state.start_job(&app, |c| c.image_export_job(std::path::Path::new(&path), &options))
}
