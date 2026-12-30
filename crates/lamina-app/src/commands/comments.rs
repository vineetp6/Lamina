//! Tauri commands for review comments (Req 50). The logic is in `core::comments`. The export
//! dialog is async so the native dialog never runs while the core is locked.

use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt as _;

use super::AppState;
use crate::core::comments::CommentDto;
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

#[tauri::command]
#[specta::specta]
pub fn comments_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<CommentDto>, BridgeError> {
    state.with_core(&app, |c| c.comments_list())
}

/// Places a pin at a world point with its first message. Returns the thread id.
#[tauri::command]
#[specta::specta]
pub fn comment_add(app: AppHandle, state: State<'_, AppState>, x: f64, y: f64, author: String, text: String) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.comment_add(x, y, author, text))
}

#[tauri::command]
#[specta::specta]
pub fn comment_reply(app: AppHandle, state: State<'_, AppState>, id: u32, author: String, text: String) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.comment_reply(id, author, text))
}

#[tauri::command]
#[specta::specta]
pub fn comment_set_status(app: AppHandle, state: State<'_, AppState>, id: u32, resolved: bool) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.comment_set_status(id, resolved))
}

#[tauri::command]
#[specta::specta]
pub fn comment_delete(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.comment_delete(id))
}

/// The node a pin is anchored to, or null for a canvas pin or an orphaned one.
#[tauri::command]
#[specta::specta]
pub fn comment_anchor(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<Option<NodeIdDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.comment_anchor(id)))
}

/// Every comment as JSON text.
#[tauri::command]
#[specta::specta]
pub fn comments_export_json(app: AppHandle, state: State<'_, AppState>) -> Result<String, BridgeError> {
    state.with_core(&app, |c| Ok(c.comments_export()))
}

/// Asks where to save the comments and writes them as JSON. Returns the path, or null when the
/// user cancelled.
#[tauri::command]
#[specta::specta]
pub async fn comments_export_dialog(app: AppHandle, state: State<'_, AppState>) -> Result<Option<String>, BridgeError> {
    let json = state.with_core(&app, |c| Ok(c.comments_export()))?;
    let picked = app
        .dialog()
        .file()
        .add_filter("Comments", &["json"])
        .set_file_name("comments.json")
        .blocking_save_file()
        .and_then(|f| f.into_path().ok());
    match picked {
        Some(path) => {
            std::fs::write(&path, json).map_err(|e| BridgeError::internal(format!("could not write {}: {e}", path.display())))?;
            Ok(Some(path.to_string_lossy().into_owned()))
        }
        None => Ok(None),
    }
}