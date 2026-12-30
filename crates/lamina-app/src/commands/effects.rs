//! Tauri commands for Layer Styles and Smart Filters (Req 28, 29). The logic is in
//! `core::effects`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::effects::{FilterDto, FilterEntryDto, StyleDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Layer Styles of a node, bottom first.
#[tauri::command]
#[specta::specta]
pub fn fx_styles_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<Vec<StyleDto>, BridgeError> {
    state.with_core(&app, |c| c.fx_styles_get(id))
}

/// Replaces the Layer Styles of a node as one history step.
#[tauri::command]
#[specta::specta]
pub fn fx_styles_set(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    styles: Vec<StyleDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.fx_styles_set(id, styles))
}

/// CSS declarations for the shadow and overlay styles of a node.
#[tauri::command]
#[specta::specta]
pub fn fx_styles_css(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<String, BridgeError> {
    state.with_core(&app, |c| c.fx_styles_css(id))
}

/// The filter stack of a Smart Container.
#[tauri::command]
#[specta::specta]
pub fn fx_filters_get(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
) -> Result<Vec<FilterEntryDto>, BridgeError> {
    state.with_core(&app, |c| c.fx_filters_get(id))
}

/// Adds a filter at `index`, or at the end when `index` is `null`.
#[tauri::command]
#[specta::specta]
pub fn fx_filter_add(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    spec: FilterDto,
    index: Option<u32>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.fx_filter_add(id, spec, index))
}

/// Replaces the parameters and enabled flag of the filter at `index`.
#[tauri::command]
#[specta::specta]
pub fn fx_filter_set(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    index: u32,
    spec: FilterDto,
    enabled: bool,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.fx_filter_set(id, index, spec, enabled))
}

#[tauri::command]
#[specta::specta]
pub fn fx_filter_remove(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, index: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.fx_filter_remove(id, index))
}
