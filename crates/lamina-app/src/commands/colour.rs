//! Tauri commands for colour management (Req 53). The logic is in `core::viewfx`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::viewfx::{ColourSettingsDto, ProfileInfoDto, BUILTIN_PROFILES};
use crate::error::BridgeError;

#[tauri::command]
#[specta::specta]
pub fn colour_settings_get(app: AppHandle, state: State<'_, AppState>) -> Result<ColourSettingsDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.colour_settings()))
}

/// Replaces the working space, proof profile, intent and black point compensation.
#[tauri::command]
#[specta::specta]
pub fn colour_settings_set(app: AppHandle, state: State<'_, AppState>, settings: ColourSettingsDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.colour_set_settings(settings))
}

/// Names of the built-in proof profiles.
#[tauri::command]
#[specta::specta]
pub fn colour_builtin_profiles() -> Vec<String> {
    BUILTIN_PROFILES.iter().map(|s| (*s).to_string()).collect()
}

/// Asks for an ICC profile file and checks that it can be read. Null when the dialog is
/// cancelled. The caller then stores the path in the colour settings.
#[tauri::command]
#[specta::specta]
pub async fn colour_choose_profile(app: AppHandle, state: State<'_, AppState>) -> Result<Option<ProfileInfoDto>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let picked = app.dialog().file().add_filter("ICC profile", &["icc", "icm"]).blocking_pick_file().and_then(|f| f.into_path().ok());
    let Some(path) = picked else { return Ok(None) };
    let path = path.to_string_lossy().into_owned();
    state.with_core(&app, |c| c.colour_check_profile(&path)).map(Some)
}

/// Turns the soft proof and the gamut warning on or off. View options only.
#[tauri::command]
#[specta::specta]
pub fn colour_set_view(app: AppHandle, state: State<'_, AppState>, soft_proof: bool, gamut_warning: bool) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.colour_set_view(soft_proof, gamut_warning))
}
