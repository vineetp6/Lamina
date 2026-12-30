//! Tauri commands for background jobs (Req 58.4, 58.5). The logic is in `core::jobs`. The
//! long commands (Image Trace, Package, Data Merge, exports) return a job id and report through
//! `JobProgress` events.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::jobs::JobInfoDto;
use crate::error::BridgeError;

/// Every job of this session, oldest first.
#[tauri::command]
#[specta::specta]
pub fn jobs_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<JobInfoDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.jobs_list()))
}

/// Asks a job to stop. Returns false when the job is unknown or already finished. A cancelled
/// job leaves the document unchanged.
#[tauri::command]
#[specta::specta]
pub fn job_cancel(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<bool, BridgeError> {
    state.with_core(&app, |c| Ok(c.job_cancel(id)))
}

/// Forgets the jobs that have finished.
#[tauri::command]
#[specta::specta]
pub fn jobs_clear_finished(app: AppHandle, state: State<'_, AppState>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.jobs_clear_finished();
        Ok(())
    })
}
