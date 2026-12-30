//! Tauri commands for Preflight, separations, Dielines and packaging (Req 39, 40). The logic is
//! in core::prepress.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::prepress::{DielineDto, DielineTagDto, PreflightIssueDto, PrepressDto, PrepressOptionsDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Runs Preflight and lists the issues, most severe first.
#[tauri::command]
#[specta::specta]
pub fn preflight_run(app: AppHandle, state: State<'_, AppState>, min_ppi: f64) -> Result<Vec<PreflightIssueDto>, BridgeError> {
    state.with_core(&app, |c| c.preflight_run(min_ppi))
}

/// Ink separations, print simulation and TAC heat map of a page.
#[tauri::command]
#[specta::specta]
pub fn prepress_separations(
    app: AppHandle,
    state: State<'_, AppState>,
    area: Option<NodeIdDto>,
    options: PrepressOptionsDto,
) -> Result<PrepressDto, BridgeError> {
    state.with_core(&app, |c| c.prepress_separations(area, &options))
}

/// The TAC limit used last, in percent.
#[tauri::command]
#[specta::specta]
pub fn prepress_tac_limit(app: AppHandle, state: State<'_, AppState>) -> Result<f64, BridgeError> {
    state.with_core(&app, |c| Ok(c.tac_limit()))
}

#[tauri::command]
#[specta::specta]
pub fn dieline_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<DielineDto>, BridgeError> {
    state.with_core(&app, |c| c.dieline_list())
}

/// Moves nodes into a new Dieline layer, or retags one Dieline.
#[tauri::command]
#[specta::specta]
pub fn dieline_tag(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdDto>, tag: DielineTagDto) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.dieline_tag(&ids, tag))
}

/// Dissolves a Dieline layer.
#[tauri::command]
#[specta::specta]
pub fn dieline_untag(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.dieline_untag(id))
}

/// Asks for a folder or a zip file and starts packaging the saved document there. Returns the
/// job id (its payload is a `PackageReportDto` as JSON), or null when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn package_dialog(app: AppHandle, state: State<'_, AppState>, zip: bool) -> Result<Option<u32>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let name = state.with_core(&app, |c| Ok(c.save_dialog_default(crate::dialog::FileKind::Document)))?;
    let stem = name.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into());
    let picked = if zip {
        app.dialog()
            .file()
            .add_filter("Zip archive", &["zip"])
            .set_file_name(format!("{stem}.zip"))
            .blocking_save_file()
            .and_then(|f| f.into_path().ok())
            .map(|p| if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) { p } else { p.with_extension("zip") })
    } else {
        app.dialog().file().blocking_pick_folder().and_then(|f| f.into_path().ok()).map(|p| p.join(format!("{stem} package")))
    };
    match picked {
        Some(p) => state.start_job(&app, |c| c.package_job(&p, zip)).map(Some),
        None => Ok(None),
    }
}
