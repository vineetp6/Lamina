//! Tauri commands for the accessibility panel (Req 51, 52). The logic is in `core::a11y` and
//! `core::viewfx`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::a11y::{A11yIssueDto, A11yMetaDto, A11yOptionsDto, OrderTargetDto};
use crate::core::viewfx::{CvdModeDto, OrderKindDto, ViewFrameDto, ViewFxDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Runs the audit. Issues are numbered for `a11y_apply_fix`.
#[tauri::command]
#[specta::specta]
pub fn a11y_audit(app: AppHandle, state: State<'_, AppState>, options: A11yOptionsDto) -> Result<Vec<A11yIssueDto>, BridgeError> {
    state.with_core(&app, |c| c.a11y_audit(options))
}

/// Applies the one-click fix of an issue of the last audit.
#[tauri::command]
#[specta::specta]
pub fn a11y_apply_fix(app: AppHandle, state: State<'_, AppState>, index: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.a11y_apply_fix(index))
}

#[tauri::command]
#[specta::specta]
pub fn a11y_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<A11yMetaDto, BridgeError> {
    state.with_core(&app, |c| c.a11y_get(id))
}

#[tauri::command]
#[specta::specta]
pub fn a11y_set_alt(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, alt: Option<String>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.a11y_set_alt(id, alt))
}

#[tauri::command]
#[specta::specta]
pub fn a11y_set_decorative(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, decorative: bool) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.a11y_set_decorative(id, decorative))
}

#[tauri::command]
#[specta::specta]
pub fn a11y_set_role(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, role: Option<String>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.a11y_set_role(id, role))
}

#[tauri::command]
#[specta::specta]
pub fn a11y_set_order(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, which: OrderTargetDto, value: Option<u32>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.a11y_set_order(id, which, value))
}

/// Sets the colour vision simulation and the order overlay. View options only.
#[tauri::command]
#[specta::specta]
pub fn a11y_set_view(app: AppHandle, state: State<'_, AppState>, cvd: Option<CvdModeDto>, order_overlay: Option<OrderKindDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.a11y_set_view(cvd, order_overlay);
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub fn view_fx_get(app: AppHandle, state: State<'_, AppState>) -> Result<ViewFxDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.view_fx()))
}

/// The viewport with the view effects applied, or null when none is on. The canvas and the
/// document are not changed.
#[tauri::command]
#[specta::specta]
pub fn view_effects_frame(app: AppHandle, state: State<'_, AppState>) -> Result<Option<ViewFrameDto>, BridgeError> {
    state.with_core(&app, |c| c.view_effects_frame())
}
