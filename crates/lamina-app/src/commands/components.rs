//! Tauri commands for components, variants and instances (Req 43). The logic is in
//! `core::components`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::components::{ComponentDefDto, ComponentDiffDto, ComponentDto, ComponentInstanceDto, SelEntryDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// The main components of the document.
#[tauri::command]
#[specta::specta]
pub fn components_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<ComponentDto>, BridgeError> {
    state.with_core(&app, |c| c.components_list())
}

/// The node properties an Instance override can set.
#[tauri::command]
#[specta::specta]
pub fn override_properties(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<String>, BridgeError> {
    state.with_core(&app, |c| Ok(c.override_properties()))
}

/// Turns sibling nodes into a main Component.
#[tauri::command]
#[specta::specta]
pub fn component_create(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdDto>, name: String) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.component_create(ids, name))
}

/// Replaces the variant matrix, properties and slots of a main Component.
#[tauri::command]
#[specta::specta]
pub fn component_edit(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, def: ComponentDefDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.component_edit(id, def))
}

/// Places an Instance of a component next to it.
#[tauri::command]
#[specta::specta]
pub fn component_instance_create(
    app: AppHandle,
    state: State<'_, AppState>,
    component: NodeIdDto,
    x: f64,
    y: f64,
) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.component_instance_create(component, x, y))
}

/// The variant, property values, overrides and slot fills of an Instance.
#[tauri::command]
#[specta::specta]
pub fn instance_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<ComponentInstanceDto, BridgeError> {
    state.with_core(&app, |c| c.instance_get(id))
}

#[tauri::command]
#[specta::specta]
pub fn instance_variant_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, selection: Vec<SelEntryDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.instance_variant_set(id, selection))
}

#[tauri::command]
#[specta::specta]
pub fn instance_override_set(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    path: String,
    property: String,
    value: String,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.instance_override_set(id, path, property, value))
}

/// Reset Override: the property follows the main component again.
#[tauri::command]
#[specta::specta]
pub fn instance_override_reset(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    path: String,
    property: String,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.instance_override_reset(id, path, property))
}

#[tauri::command]
#[specta::specta]
pub fn instance_prop_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, name: String, value: String) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.instance_prop_set(id, name, value))
}

/// Puts a new auto-layout frame into a slot of an Instance.
#[tauri::command]
#[specta::specta]
pub fn instance_slot_fill(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, slot: String) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.instance_slot_fill(id, slot))
}

/// Replaces an Instance by plain nodes. Returns the new group.
#[tauri::command]
#[specta::specta]
pub fn instance_detach(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.instance_detach(id))
}

/// The visual diff of a main component against its baseline. With reset, the current state
/// becomes the baseline.
#[tauri::command]
#[specta::specta]
pub fn component_diff(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    variant: Vec<SelEntryDto>,
    reset: bool,
) -> Result<ComponentDiffDto, BridgeError> {
    state.with_core(&app, |c| c.component_diff(id, variant, reset))
}
