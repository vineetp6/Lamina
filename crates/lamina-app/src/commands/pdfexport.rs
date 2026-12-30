//! Tauri commands for PDF export (Req 55). The logic is in core::pdfexport.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::pdfexport::PdfExportOptionsDto;
use crate::error::BridgeError;

/// Starts writing the document to `path` as PDF. Returns the job id. When the job is done its
/// payload is a `PdfExportOutcomeDto` as JSON; broken profile rules are listed there.
#[tauri::command]
#[specta::specta]
pub fn export_pdf(app: AppHandle, state: State<'_, AppState>, path: String, options: PdfExportOptionsDto) -> Result<u32, BridgeError> {
    state.start_job(&app, |c| c.export_pdf_job(std::path::Path::new(&path), &options))
}

/// Asks where to save the PDF, then starts the export. Returns the job id, or null when the
/// dialog is cancelled.
#[tauri::command]
#[specta::specta]
pub async fn export_pdf_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    options: PdfExportOptionsDto,
) -> Result<Option<u32>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let default = state.with_core(&app, |c| Ok(c.pdf_default_path()))?;
    let mut dlg = app.dialog().file().add_filter("PDF document", &["pdf"]);
    if let Some(dir) = default.parent().filter(|d| !d.as_os_str().is_empty()) {
        dlg = dlg.set_directory(dir);
    }
    if let Some(name) = default.file_name() {
        dlg = dlg.set_file_name(name.to_string_lossy().into_owned());
    }
    let picked = dlg.blocking_save_file().and_then(|f| f.into_path().ok());
    state.start_job(&app, |c| c.export_pdf_picked_job(picked, &options))
}
