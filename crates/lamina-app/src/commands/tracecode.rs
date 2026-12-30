//! Tauri commands for Image Trace and the Code Generator (Req 19, 20). The logic is in
//! `core::tracecode`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::tracecode::{BitmapDto, CodeSpecDto, TraceLayerDto, TracePresetDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Outlines of the trace at the given preset, scaled by `scale`. The document is unchanged.
#[tauri::command]
#[specta::specta]
pub fn trace_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    bitmap: BitmapDto,
    preset: TracePresetDto,
    scale: f64,
) -> Result<Vec<TraceLayerDto>, BridgeError> {
    state.with_core(&app, |c| c.trace_preview(&bitmap, preset, scale))
}

/// Starts tracing the bitmap into a group of filled paths on the first artboard. Returns the
/// job id. When the job is done its payload is the group's id as JSON.
#[tauri::command]
#[specta::specta]
pub fn trace_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    bitmap: BitmapDto,
    preset: TracePresetDto,
    x: f64,
    y: f64,
    scale: f64,
) -> Result<u32, BridgeError> {
    state.start_job(&app, |c| c.trace_apply_job(bitmap, preset, x, y, scale))
}

/// Adds a QR code or barcode at `(x, y)`. Invalid input is an error and adds nothing.
#[tauri::command]
#[specta::specta]
pub fn code_create(
    app: AppHandle,
    state: State<'_, AppState>,
    spec: CodeSpecDto,
    x: f64,
    y: f64,
) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.code_create(spec, x, y))
}

/// Regenerates a code after an edit. Invalid input is an error and the code is unchanged.
#[tauri::command]
#[specta::specta]
pub fn code_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    spec: CodeSpecDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.code_update(id, spec))
}

/// Generator settings of a code node.
#[tauri::command]
#[specta::specta]
pub fn code_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<CodeSpecDto, BridgeError> {
    state.with_core(&app, |c| c.code_get(id))
}
