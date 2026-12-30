//! Tauri commands for interaction authoring (Req 46, 47). The logic is in `core::interactions`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::interactions::{ActionDto, ConditionDto, FlowDto, InteractionDto, ProtoValueDto, TransitionDto, TriggerDto, VariableDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

#[tauri::command]
#[specta::specta]
pub fn interactions_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<InteractionDto>, BridgeError> {
    state.with_core(&app, |c| c.interactions_list())
}

/// The smallest visible node under a world point, or only a frame, artboard or page with
/// `frames_only`. Null over empty canvas. Used to drag from a node to a frame.
#[tauri::command]
#[specta::specta]
pub fn interaction_node_at(app: AppHandle, state: State<'_, AppState>, x: f64, y: f64, frames_only: bool) -> Result<Option<NodeIdDto>, BridgeError> {
    state.with_core(&app, |c| c.interaction_node_at(x, y, frames_only))
}

/// A Click that navigates from `source` to the frame `target`. Returns the interaction id.
#[tauri::command]
#[specta::specta]
pub fn interaction_connect(app: AppHandle, state: State<'_, AppState>, source: NodeIdDto, target: NodeIdDto) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.interaction_connect(source, target))
}

#[tauri::command]
#[specta::specta]
pub fn interaction_add(
    app: AppHandle,
    state: State<'_, AppState>,
    source: NodeIdDto,
    trigger: TriggerDto,
    conditions: Vec<ConditionDto>,
    actions: Vec<ActionDto>,
    transition: TransitionDto,
) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.interaction_add(source, trigger, conditions, actions, transition))
}

#[tauri::command]
#[specta::specta]
pub fn interaction_edit(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    trigger: TriggerDto,
    conditions: Vec<ConditionDto>,
    actions: Vec<ActionDto>,
    transition: TransitionDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.interaction_edit(id, trigger, conditions, actions, transition))
}

#[tauri::command]
#[specta::specta]
pub fn interaction_remove(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.interaction_remove(id))
}

#[tauri::command]
#[specta::specta]
pub fn variables_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<VariableDto>, BridgeError> {
    state.with_core(&app, |c| c.variables_list())
}

/// Creates a variable, or with an id updates its name and starting value. Returns its id.
#[tauri::command]
#[specta::specta]
pub fn variable_set(app: AppHandle, state: State<'_, AppState>, id: Option<u32>, name: String, initial: ProtoValueDto) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.variable_set(id, name, initial))
}

#[tauri::command]
#[specta::specta]
pub fn flows_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<FlowDto>, BridgeError> {
    state.with_core(&app, |c| c.flows_list())
}

#[tauri::command]
#[specta::specta]
pub fn flow_add(app: AppHandle, state: State<'_, AppState>, name: String, start: Option<NodeIdDto>) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.flow_add(name, start))
}
