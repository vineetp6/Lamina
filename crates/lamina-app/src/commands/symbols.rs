//! Tauri commands for Symbols (Req 14). The logic is in `core::symbols`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::symbols::{DeletePolicyDto, InstanceDto, SymbolDto};
use crate::dto::{NodeIdDto, RgbaDto};
use crate::error::BridgeError;

/// The Symbol library.
#[tauri::command]
#[specta::specta]
pub fn get_symbols(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SymbolDto>, BridgeError> {
    state.with_core(&app, |c| c.get_symbols())
}

/// Makes a symbol from the nodes and replaces them with a selected instance.
#[tauri::command]
#[specta::specta]
pub fn create_symbol(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdDto>, name: String) -> Result<SymbolDto, BridgeError> {
    state.with_core(&app, |c| c.create_symbol(&ids, &name))
}

/// Replaces the symbol's definition with copies of the nodes. Every instance updates.
#[tauri::command]
#[specta::specta]
pub fn update_symbol(app: AppHandle, state: State<'_, AppState>, symbol: NodeIdDto, ids: Vec<NodeIdDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.update_symbol(symbol, &ids))
}

/// Adds an instance of the symbol at `(x, y)`. Returns the instance.
#[tauri::command]
#[specta::specta]
pub fn place_symbol(app: AppHandle, state: State<'_, AppState>, symbol: NodeIdDto, x: f64, y: f64) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.place_symbol(symbol, x, y))
}

/// The overrides of an instance.
#[tauri::command]
#[specta::specta]
pub fn get_symbol_instance(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<InstanceDto, BridgeError> {
    state.with_core(&app, |c| c.get_instance(id))
}

/// Sets or clears the tint of an instance.
#[tauri::command]
#[specta::specta]
pub fn set_symbol_tint(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, tint: Option<RgbaDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_instance_tint(id, tint))
}

/// Sets or clears the transform override of an instance (six affine coefficients).
#[tauri::command]
#[specta::specta]
pub fn set_symbol_transform(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, transform: Option<Vec<f64>>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_instance_transform(id, transform))
}

/// Restores instances to the definition.
#[tauri::command]
#[specta::specta]
pub fn reset_symbol_overrides(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.reset_instance_overrides(&ids))
}

/// Deletes a symbol. With instances, `policy` is required.
#[tauri::command]
#[specta::specta]
pub fn delete_symbol(app: AppHandle, state: State<'_, AppState>, symbol: NodeIdDto, policy: Option<DeletePolicyDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.delete_symbol(symbol, policy))
}
