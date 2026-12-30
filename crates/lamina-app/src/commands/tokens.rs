//! Tauri commands for design tokens, modes, bindings, import and export (Req 44, 45). The logic
//! is in `core::tokens`. The dialog commands are async so the native dialog never runs while
//! the core is locked.

use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt as _;

use super::AppState;
use crate::core::tokens::{CollectionDto, ModeRefDto, NodeTokensDto, PlatformDto, TokenSetDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// All token collections with their modes, tokens and resolved values.
#[tauri::command]
#[specta::specta]
pub fn tokens_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<CollectionDto>, BridgeError> {
    state.with_core(&app, |c| c.tokens_list())
}

#[tauri::command]
#[specta::specta]
pub fn token_collection_create(app: AppHandle, state: State<'_, AppState>, name: String) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.token_collection_create(name))
}

#[tauri::command]
#[specta::specta]
pub fn token_mode_add(app: AppHandle, state: State<'_, AppState>, collection: u32, name: String) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.token_mode_add(collection, name))
}

/// Sets a token's value in one mode from DTCG `$value` JSON, or creates the token.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub fn token_value_set(
    app: AppHandle,
    state: State<'_, AppState>,
    collection: u32,
    token: Option<u32>,
    path: Option<String>,
    mode: u32,
    token_type: Option<String>,
    json: String,
) -> Result<TokenSetDto, BridgeError> {
    state.with_core(&app, |c| c.token_value_set(collection, token, path, mode, token_type, json))
}

/// Binds a node property to a token. The binding stays when the token value changes.
#[tauri::command]
#[specta::specta]
pub fn token_bind(app: AppHandle, state: State<'_, AppState>, node: NodeIdDto, property: String, token: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.token_bind(node, property, token))
}

#[tauri::command]
#[specta::specta]
pub fn token_unbind(app: AppHandle, state: State<'_, AppState>, node: NodeIdDto, property: String) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.token_unbind(node, property))
}

/// Sets the mode a frame or section uses for a collection, or clears it with null.
#[tauri::command]
#[specta::specta]
pub fn token_mode_override_set(app: AppHandle, state: State<'_, AppState>, node: NodeIdDto, mode: Option<ModeRefDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.token_mode_override_set(node, mode))
}

/// The bindings and modes of a node.
#[tauri::command]
#[specta::specta]
pub fn token_node_info(app: AppHandle, state: State<'_, AppState>, node: NodeIdDto) -> Result<NodeTokensDto, BridgeError> {
    state.with_core(&app, |c| c.token_node_info(node))
}

/// Asks for a DTCG file and imports it as a new collection. null when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn tokens_import_dialog(app: AppHandle, state: State<'_, AppState>) -> Result<Option<u32>, BridgeError> {
    let picked = app
        .dialog()
        .file()
        .add_filter("Design tokens", &["json"])
        .blocking_pick_file()
        .and_then(|f| f.into_path().ok());
    match picked {
        Some(p) => state.with_core(&app, |c| c.tokens_import_file(&p)).map(Some),
        None => Ok(None),
    }
}

/// Asks where to save a collection as DTCG JSON, then starts writing it. Returns the job id
/// (its payload is the path as JSON), or null when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn tokens_export_dialog(app: AppHandle, state: State<'_, AppState>, collection: u32) -> Result<Option<u32>, BridgeError> {
    let (name, _) = state.with_core(&app, |c| c.tokens_export_dtcg(collection))?;
    let picked = app
        .dialog()
        .file()
        .add_filter("Design tokens", &["json"])
        .set_file_name(name)
        .blocking_save_file()
        .and_then(|f| f.into_path().ok());
    match picked {
        Some(p) => state.start_job(&app, |c| c.tokens_export_dtcg_job(collection, &p)).map(Some),
        None => Ok(None),
    }
}

/// Asks for a folder and starts writing the platform files of a collection there. Returns the
/// job id (its payload is the written paths as a JSON array), or null when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn tokens_export_platform_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    collection: u32,
    platform: PlatformDto,
) -> Result<Option<u32>, BridgeError> {
    let picked = app.dialog().file().blocking_pick_folder().and_then(|f| f.into_path().ok());
    match picked {
        Some(dir) => state.start_job(&app, |c| c.tokens_export_platform_job(collection, platform, &dir)).map(Some),
        None => Ok(None),
    }
}
