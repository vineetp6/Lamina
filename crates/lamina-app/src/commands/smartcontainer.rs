//! Tauri commands for Smart Containers and perspective mockups (Req 26). The logic is in
//! `core::smartcontainer`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::smartcontainer::{ContentSourceDto, SmartContainerDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;
use crate::warpgrid::PointDto;

/// Adds a container with embedded, linked or sub-document content. Returns its node.
#[tauri::command]
#[specta::specta]
pub fn smart_container_create(app: AppHandle, state: State<'_, AppState>, content: ContentSourceDto) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.smart_container_create(content))
}

/// Replace Content: keeps the warp and filters. One history step.
#[tauri::command]
#[specta::specta]
pub fn smart_container_replace(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    content: ContentSourceDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.smart_container_replace(id, content))
}

/// Sets the four warp corners (container space), or clears the warp with `null`.
#[tauri::command]
#[specta::specta]
pub fn smart_container_set_warp(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    corners: Option<Vec<PointDto>>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.smart_container_set_warp(id, corners))
}

#[tauri::command]
#[specta::specta]
pub fn smart_container_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<SmartContainerDto, BridgeError> {
    state.with_core(&app, |c| c.smart_container_get(id))
}

/// Containers whose linked file is missing.
#[tauri::command]
#[specta::specta]
pub fn smart_container_missing(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<NodeIdDto>, BridgeError> {
    state.with_core(&app, |c| c.smart_container_missing())
}

/// Native Open dialog for a mockup image. Returns `null` when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn smart_container_pick_image(app: AppHandle) -> Result<Option<String>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let picked = app
        .dialog()
        .file()
        .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
        .blocking_pick_file()
        .and_then(|f| f.into_path().ok());
    Ok(picked.map(|p| p.to_string_lossy().into_owned()))
}
