//! Tauri commands for the retouch tools and the Inpainting hook (Req 32). The logic is in
//! `core::retouch`. Every edit is one undo step.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::retouch::{
    InpaintStatusDto, LiquifyModeDto, PinDto, RetouchResultDto, RetouchStrokeDto, RetouchTargetDto, RetouchToolDto,
};
use crate::error::BridgeError;
use crate::warpgrid::PointDto;

/// The layer the retouch tools edit and its corners in world units.
#[tauri::command]
#[specta::specta]
pub fn retouch_target(app: AppHandle, state: State<'_, AppState>) -> Result<RetouchTargetDto, BridgeError> {
    state.with_core(&app, |c| c.retouch_target_info())
}

/// One Clone Stamp or Healing Brush stroke.
#[tauri::command]
#[specta::specta]
pub fn retouch_stroke(
    app: AppHandle,
    state: State<'_, AppState>,
    tool: RetouchToolDto,
    stroke: RetouchStrokeDto,
) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.retouch_stroke(tool, &stroke))
}

/// Spot Healing at a point; the source is picked automatically.
#[tauri::command]
#[specta::specta]
pub fn retouch_spot_heal(app: AppHandle, state: State<'_, AppState>, at: PointDto, radius: f64) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.retouch_spot_heal(at, radius))
}

/// One Liquify stroke.
#[tauri::command]
#[specta::specta]
pub fn retouch_liquify(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: LiquifyModeDto,
    points: Vec<PointDto>,
    radius: f64,
    strength: f64,
) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.retouch_liquify(mode, &points, radius, strength))
}

/// Ends the Liquify session so Reconstruct no longer reaches back to earlier strokes.
#[tauri::command]
#[specta::specta]
pub fn retouch_liquify_end(app: AppHandle, state: State<'_, AppState>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.retouch_liquify_end();
        Ok(())
    })
}

/// Puppet Warp from pin moves.
#[tauri::command]
#[specta::specta]
pub fn retouch_puppet_warp(app: AppHandle, state: State<'_, AppState>, pins: Vec<PinDto>) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.retouch_puppet_warp(&pins))
}

/// Mesh Transform with the destination points of a `(cols + 1) x (rows + 1)` grid.
#[tauri::command]
#[specta::specta]
pub fn retouch_mesh_transform(
    app: AppHandle,
    state: State<'_, AppState>,
    cols: u32,
    rows: u32,
    points: Vec<PointDto>,
) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.retouch_mesh_transform(cols, rows, &points))
}

/// Perspective Crop of the quad (top-left, top-right, bottom-right, bottom-left).
#[tauri::command]
#[specta::specta]
pub fn retouch_perspective_crop(app: AppHandle, state: State<'_, AppState>, quad: Vec<PointDto>) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.retouch_perspective_crop(&quad))
}

/// Whether an Inpainting provider is configured, and how to configure one if not.
#[tauri::command]
#[specta::specta]
pub fn inpaint_available(app: AppHandle, state: State<'_, AppState>) -> Result<InpaintStatusDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.inpaint_status()))
}

/// Object removal: fills the active selection through the Inpainting provider.
#[tauri::command]
#[specta::specta]
pub fn inpaint_remove(app: AppHandle, state: State<'_, AppState>) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.inpaint_remove())
}

/// Canvas extension by the given margins in pixels, filled by the Inpainting provider.
#[tauri::command]
#[specta::specta]
pub fn inpaint_extend(
    app: AppHandle,
    state: State<'_, AppState>,
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
) -> Result<RetouchResultDto, BridgeError> {
    state.with_core(&app, |c| c.inpaint_extend(left, top, right, bottom))
}
