//! Tauri commands for the Pattern Editor and the Blend tool (Req 15, 16). The logic is in
//! `core::patternblend`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::patternblend::{BlendInfoDto, BlendSpacingDto, PatternInfoDto, PatternPreviewDto, PatternRequestDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Repeated tile geometry over a rectangle in tile coordinates. The document is unchanged.
#[tauri::command]
#[specta::specta]
pub fn pattern_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    request: PatternRequestDto,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
) -> Result<PatternPreviewDto, BridgeError> {
    state.with_core(&app, |c| c.pattern_preview(&request, x0, y0, x1, y1))
}

/// Adds the pattern to a node's fills, or replaces the pattern at `replace`.
#[tauri::command]
#[specta::specta]
pub fn pattern_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    target: NodeIdDto,
    request: PatternRequestDto,
    replace: Option<u32>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.apply_pattern(target, &request, replace))
}

/// The pattern fills of a node.
#[tauri::command]
#[specta::specta]
pub fn pattern_list(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<Vec<PatternInfoDto>, BridgeError> {
    state.with_core(&app, |c| c.get_patterns(id))
}

/// Removes the pattern fill at `index`.
#[tauri::command]
#[specta::specta]
pub fn pattern_remove(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, index: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.remove_pattern(id, index))
}

/// Blends two or more paths. Returns the blend group.
#[tauri::command]
#[specta::specta]
pub fn blend_create(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<NodeIdDto>,
    steps: u32,
    spacing: BlendSpacingDto,
) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.create_blend(&ids, steps, spacing))
}

/// Changes the step count and spacing of a blend group.
#[tauri::command]
#[specta::specta]
pub fn blend_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    steps: u32,
    spacing: BlendSpacingDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_blend_params(id, steps, spacing))
}

/// Settings of a blend group, or nothing for other nodes.
#[tauri::command]
#[specta::specta]
pub fn blend_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<Option<BlendInfoDto>, BridgeError> {
    state.with_core(&app, |c| c.get_blend(id))
}
