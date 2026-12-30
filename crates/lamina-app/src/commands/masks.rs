//! Tauri commands for masks and the Channels panel (Req 24, 25). The logic is in `core::masks`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::masks::{AlphaChannelDto, ChannelKindDto, ChannelsDto, MaskInfoDto, MaskStrokeDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// The mask of a node, or `null` when it has none.
#[tauri::command]
#[specta::specta]
pub fn mask_get(app: AppHandle, state: State<'_, AppState>, node: NodeIdDto) -> Result<Option<MaskInfoDto>, BridgeError> {
    state.with_core(&app, |c| c.mask_get(node))
}

/// Adds a raster mask to a raster layer or group.
#[tauri::command]
#[specta::specta]
pub fn mask_add(
    app: AppHandle,
    state: State<'_, AppState>,
    node: NodeIdDto,
    from_selection: bool,
    hide_all: bool,
) -> Result<MaskInfoDto, BridgeError> {
    state.with_core(&app, |c| c.mask_add(node, from_selection, hide_all))
}

/// Uses a path as the clipping mask of a node.
#[tauri::command]
#[specta::specta]
pub fn mask_set_clip(
    app: AppHandle,
    state: State<'_, AppState>,
    node: NodeIdDto,
    clip: NodeIdDto,
    inverted: bool,
) -> Result<MaskInfoDto, BridgeError> {
    state.with_core(&app, |c| c.mask_set_clip(node, clip, inverted))
}

/// Removes the mask of a node.
#[tauri::command]
#[specta::specta]
pub fn mask_remove(app: AppHandle, state: State<'_, AppState>, node: NodeIdDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.mask_remove(node))
}

/// Sets whether the mask hides or shows its area.
#[tauri::command]
#[specta::specta]
pub fn mask_set_inverted(
    app: AppHandle,
    state: State<'_, AppState>,
    node: NodeIdDto,
    inverted: bool,
) -> Result<MaskInfoDto, BridgeError> {
    state.with_core(&app, |c| c.mask_set_inverted(node, inverted))
}

/// Paints one brush stroke on the raster mask (255 reveals, 0 hides). One undo step.
#[tauri::command]
#[specta::specta]
pub fn mask_paint(
    app: AppHandle,
    state: State<'_, AppState>,
    node: NodeIdDto,
    stroke: MaskStrokeDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.mask_paint(node, &stroke))
}

/// Refine Edge: feathers the mask, keeping fine detail when `edge_detail` is set.
#[tauri::command]
#[specta::specta]
pub fn mask_refine(
    app: AppHandle,
    state: State<'_, AppState>,
    node: NodeIdDto,
    feather: f64,
    edge_detail: bool,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.mask_refine(node, feather, edge_detail))
}

/// The channels the Channels panel lists.
#[tauri::command]
#[specta::specta]
pub fn channels_get(app: AppHandle, state: State<'_, AppState>, cmyk: bool) -> Result<ChannelsDto, BridgeError> {
    state.with_core(&app, |c| c.channels_get(cmyk))
}

/// Shows or hides a red, green or blue channel in the viewport.
#[tauri::command]
#[specta::specta]
pub fn channel_set_visible(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: ChannelKindDto,
    visible: bool,
) -> Result<ChannelsDto, BridgeError> {
    state.with_core(&app, |c| c.channel_set_visible(kind, visible))
}

/// Stores the active selection as an alpha channel.
#[tauri::command]
#[specta::specta]
pub fn channel_save_selection(app: AppHandle, state: State<'_, AppState>, name: String) -> Result<AlphaChannelDto, BridgeError> {
    state.with_core(&app, |c| c.channel_save_selection(&name))
}

/// Makes an alpha channel the active selection.
#[tauri::command]
#[specta::specta]
pub fn channel_load(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.channel_load(id))
}

/// Deletes an alpha channel.
#[tauri::command]
#[specta::specta]
pub fn channel_delete(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.channel_delete(id))
}
