//! Tauri commands. Each one locks [`AppState`], calls the matching [`AppCore`] method and emits
//! the events that call queued. The logic lives in `core.rs`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use lamina_render::{FrameStatus, RenderError, Renderer};
use tauri::{AppHandle, Manager as _, State, Window};

use crate::core::AppCore;
use crate::dialog::{FileDialog as _, FileKind, TauriDialog};
use crate::dto::{
    AxisDto, CornerWidgetDto, DocumentInfoDto, HistoryStateDto, InputEventDto, LayerRowDto, NodeIdDto, NodePropertyDto,
    NodeStyleDto, SnapshotDto, NotificationLevel, PenOverlayDto, RulerTickDto, SvgOptionsDto, ToolDto, ViewportDto,
};
use crate::error::{BridgeError, ErrorCode};
use crate::prefs::{ScratchPrefs, Workspace};
use crate::events::BridgeEvent;
use crate::warpgrid::{GridConfigDto, GridOverlayDto, PointDto, WarpMeshDto, WarpPresetDto};
use crate::smart::{GuideDto, MeasurementDto, SmartGuidesDto};

pub mod a11y;
pub mod adjustments;
pub mod appearance;
pub mod autolayout;
pub mod brush;
pub mod comments;
pub mod colour;
pub mod components;
pub mod connectors;
pub mod effects;
pub mod inspect;
pub mod interactions;
pub mod jobs;
pub mod masks;
pub mod pages;
pub mod patternblend;
pub mod play;
pub mod raster;
pub mod retouch;
pub mod selection;
pub mod pdfexport;
pub mod prepress;
pub mod shapebuilder;
pub mod slices;
pub mod smartcontainer;
pub mod swatches;
pub mod symbols;
pub mod tables;
pub mod text;
pub mod tokens;
pub mod tracecode;

/// Tauri-managed application state.
pub struct AppState {
    core: Mutex<AppCore>,
    renderer: Mutex<Option<Renderer>>,
    /// The running Play Mode session, kept apart from the editor core (Req 48).
    play: Mutex<Option<crate::core::play::PlaySession>>,
    /// Whether a thread is polling the job runner. Set and cleared under the core lock.
    pumping: AtomicBool,
}

impl Default for AppState {
    fn default() -> Self {
        Self { core: Mutex::new(AppCore::new()), renderer: Mutex::new(None), play: Mutex::new(None), pumping: AtomicBool::new(false) }
    }
}

fn poisoned() -> BridgeError {
    BridgeError::internal("application state is unavailable after an earlier internal error")
}

fn emit_all(app: &AppHandle, events: Vec<BridgeEvent>) {
    for e in events {
        if let Err(err) = e.emit(app) {
            eprintln!("lamina: failed to emit event: {err}");
        }
    }
}

impl AppState {
    /// Runs `f` on the core, then emits the events it queued.
    fn with_core<T>(
        &self,
        app: &AppHandle,
        f: impl FnOnce(&mut AppCore) -> Result<T, BridgeError>,
    ) -> Result<T, BridgeError> {
        let (result, events) = {
            let mut core = self.core.lock().map_err(|_| poisoned())?;
            let result = f(&mut core);
            (result, core.take_events())
        };
        emit_all(app, events);
        result
    }

    /// Runs `f`, which queues a background job and returns its id, and makes sure a thread is
    /// polling the runner so progress and results reach the UI.
    fn start_job<T>(&self, app: &AppHandle, f: impl FnOnce(&mut AppCore) -> Result<T, BridgeError>) -> Result<T, BridgeError> {
        let out = self.with_core(app, f)?;
        self.ensure_pump(app);
        Ok(out)
    }

    fn ensure_pump(&self, app: &AppHandle) {
        if self.pumping.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        let spawned = std::thread::Builder::new().name("lamina-job-pump".into()).spawn(move || {
            let state = app.state::<AppState>();
            while state.pump_once(&app) {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        if spawned.is_err() {
            self.pumping.store(false, Ordering::SeqCst);
            eprintln!("lamina: could not start the job pump thread");
        }
    }

    /// Applies finished jobs and emits their events. Returns false once no job is left, after
    /// clearing `pumping` under the core lock so a job queued later starts a new pump.
    fn pump_once(&self, app: &AppHandle) -> bool {
        let (keep, events) = match self.core.lock() {
            Ok(mut core) => {
                core.jobs_pump();
                let keep = core.jobs_active();
                if !keep {
                    self.pumping.store(false, Ordering::SeqCst);
                }
                (keep, core.take_events())
            }
            Err(_) => {
                self.pumping.store(false, Ordering::SeqCst);
                return false;
            }
        };
        emit_all(app, events);
        keep
    }

    /// Sets where autosave files of untitled documents are kept.
    pub fn set_prefs_dir(&self, dir: std::path::PathBuf) {
        if let Ok(mut core) = self.core.lock() {
            core.set_prefs_dir(dir);
        }
    }

    pub fn set_recovery_dir(&self, dir: std::path::PathBuf) {
        if let Ok(mut core) = self.core.lock() {
            core.set_recovery_dir(dir);
        }
    }

    fn take_renderer(&self) -> Result<Renderer, BridgeError> {
        self.renderer
            .lock()
            .map_err(|_| poisoned())?
            .take()
            .ok_or_else(|| BridgeError::new(ErrorCode::Render, "the render surface is not attached"))
    }

    fn put_renderer(&self, r: Renderer) {
        if let Ok(mut slot) = self.renderer.lock() {
            *slot = Some(r);
        }
    }
}

#[tauri::command]
#[specta::specta]
pub fn new_document(app: AppHandle, state: State<'_, AppState>) -> Result<DocumentInfoDto, BridgeError> {
    state.with_core(&app, |c| c.new_document())
}

#[tauri::command]
#[specta::specta]
pub fn open_document(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<DocumentInfoDto, BridgeError> {
    state.with_core(&app, |c| c.open_document(&path))
}

/// Stores the current state as a named snapshot in the document file.
#[tauri::command]
#[specta::specta]
pub fn create_snapshot(app: AppHandle, state: State<'_, AppState>, name: String) -> Result<SnapshotDto, BridgeError> {
    state.with_core(&app, |c| c.create_snapshot(&name))
}

/// Lists the snapshots stored in the document file.
#[tauri::command]
#[specta::specta]
pub fn list_snapshots(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SnapshotDto>, BridgeError> {
    state.with_core(&app, |c| c.list_snapshots())
}

/// Opens a snapshot as a new unsaved branch; the stored current state is not changed.
#[tauri::command]
#[specta::specta]
pub fn restore_snapshot(app: AppHandle, state: State<'_, AppState>, id: i32) -> Result<DocumentInfoDto, BridgeError> {
    state.with_core(&app, |c| c.restore_snapshot(id))
}

/// Saves to `path`, or to the document's current path when `path` is `null`.
#[tauri::command]
#[specta::specta]
pub fn save_document(
    app: AppHandle,
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<DocumentInfoDto, BridgeError> {
    state.with_core(&app, |c| c.save_document(path.as_deref()))
}

#[tauri::command]
#[specta::specta]
pub fn restore_recovery(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<DocumentInfoDto, BridgeError> {
    state.with_core(&app, |c| c.restore_recovery(&path))
}

/// Returns the path to pass to `restore_recovery` when an autosave is waiting for `path`
/// (`null` checks the slot used by documents that were never saved).
#[tauri::command]
#[specta::specta]
pub fn pending_recovery(
    app: AppHandle,
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<Option<String>, BridgeError> {
    state.with_core(&app, |c| Ok(c.pending_recovery(path.as_deref())))
}

/// Deletes the autosave for `path` (`null` for the untitled slot) after the user declines it.
#[tauri::command]
#[specta::specta]
pub fn discard_pending_recovery(
    app: AppHandle,
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.discard_pending_recovery(path.as_deref());
        Ok(())
    })
}

/// Autosave timer step. Returns true when a recovery file was written.
#[tauri::command]
#[specta::specta]
pub fn autosave_tick(app: AppHandle, state: State<'_, AppState>) -> Result<bool, BridgeError> {
    state.with_core(&app, |c| Ok(c.autosave_tick(std::time::Instant::now())))
}

#[tauri::command]
#[specta::specta]
pub fn input_event(app: AppHandle, state: State<'_, AppState>, event: InputEventDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.input_event(&event))
}

#[tauri::command]
#[specta::specta]
pub fn set_tool(app: AppHandle, state: State<'_, AppState>, tool: ToolDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_tool(tool))
}

#[tauri::command]
#[specta::specta]
pub fn undo(app: AppHandle, state: State<'_, AppState>) -> Result<HistoryStateDto, BridgeError> {
    state.with_core(&app, |c| c.undo())
}

#[tauri::command]
#[specta::specta]
pub fn redo(app: AppHandle, state: State<'_, AppState>) -> Result<HistoryStateDto, BridgeError> {
    state.with_core(&app, |c| c.redo())
}

/// Current Undo and Redo availability.
#[tauri::command]
#[specta::specta]
pub fn get_history(app: AppHandle, state: State<'_, AppState>) -> Result<HistoryStateDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.history()))
}

/// Current fill and stroke of a node.
#[tauri::command]
#[specta::specta]
pub fn get_style(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<NodeStyleDto, BridgeError> {
    state.with_core(&app, |c| c.get_style(id))
}

/// Shows the native Open dialog and opens the chosen file. Returns `null` when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn open_document_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<DocumentInfoDto>, BridgeError> {
    let picked = TauriDialog(app.clone()).open();
    state.with_core(&app, |c| c.open_picked(picked))
}

/// Shows the native Save As dialog and saves to the chosen file. Returns `null` when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn save_document_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<DocumentInfoDto>, BridgeError> {
    let default = state.with_core(&app, |c| Ok(c.save_dialog_default(FileKind::Document)))?;
    let picked = TauriDialog(app.clone()).save(&default, FileKind::Document);
    state.with_core(&app, |c| c.save_picked(picked))
}

/// Shows the native Export dialog and starts writing the Artboard as SVG. Returns the job id
/// (its payload is the written path), or `null` when the dialog is cancelled.
#[tauri::command]
#[specta::specta]
pub async fn export_svg_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    artboard: Option<NodeIdDto>,
    options: SvgOptionsDto,
) -> Result<Option<u32>, BridgeError> {
    let default = state.with_core(&app, |c| Ok(c.save_dialog_default(FileKind::Svg)))?;
    let picked = TauriDialog(app.clone()).save(&default, FileKind::Svg);
    state.start_job(&app, |c| c.export_svg_picked_job(artboard, picked, &options))
}

#[tauri::command]
#[specta::specta]
pub fn set_viewport(app: AppHandle, state: State<'_, AppState>, viewport: ViewportDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_viewport(&viewport))?;
    // Keep the GPU surface the same size as the canvas. A missing surface is fine.
    if let Ok(mut slot) = state.renderer.lock() {
        if let Some(r) = slot.as_mut() {
            r.resize(viewport.width.ceil() as u32, viewport.height.ceil() as u32);
        }
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn set_pixel_grid(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.set_pixel_grid(enabled);
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub fn get_layers(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<LayerRowDto>, BridgeError> {
    state.with_core(&app, |c| c.get_layers())
}

#[tauri::command]
#[specta::specta]
pub fn select_nodes(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.select_nodes(&ids))
}

/// Replaces the guides the Snapper snaps to.
#[tauri::command]
#[specta::specta]
pub fn set_guides(app: AppHandle, state: State<'_, AppState>, guides: Vec<GuideDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.set_guides(&guides);
        Ok(())
    })
}

/// Alignment guides and equal-spacing indicators for the move in progress.
#[tauri::command]
#[specta::specta]
pub fn get_smart_guides(app: AppHandle, state: State<'_, AppState>) -> Result<SmartGuidesDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.smart_guides()))
}

/// Distances from the selection to the Node under the screen point (x, y) (Alt overlay).
#[tauri::command]
#[specta::specta]
pub fn measure_at(app: AppHandle, state: State<'_, AppState>, x: f64, y: f64) -> Result<Vec<MeasurementDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.measure_at(x, y)))
}

/// Quick Pen segment hover, insertion point and selected anchor, in world units.
#[tauri::command]
#[specta::specta]
pub fn get_pen_overlay(app: AppHandle, state: State<'_, AppState>) -> Result<PenOverlayDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.pen_overlay()))
}

/// State of the live corner widget for the last created rectangle.
#[tauri::command]
#[specta::specta]
pub fn get_corner_widget(app: AppHandle, state: State<'_, AppState>) -> Result<CornerWidgetDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.corner_widget()))
}

/// Drags a rectangle corner (0 = top-left, clockwise) to the screen point (x, y).
#[tauri::command]
#[specta::specta]
pub fn live_corner_update(
    app: AppHandle,
    state: State<'_, AppState>,
    corner: u8,
    x: f64,
    y: f64,
) -> Result<CornerWidgetDto, BridgeError> {
    state.with_core(&app, |c| c.live_corner_update(corner, x, y))
}

/// Ends a corner drag and commits the new radius as one command.
#[tauri::command]
#[specta::specta]
pub fn commit_live_corner(app: AppHandle, state: State<'_, AppState>) -> Result<CornerWidgetDto, BridgeError> {
    state.with_core(&app, |c| c.commit_live_corner())
}

#[tauri::command]
#[specta::specta]
pub fn set_node_property(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    property: NodePropertyDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_node_property(id, &property))
}

#[tauri::command]
#[specta::specta]
pub fn ruler_ticks(app: AppHandle, state: State<'_, AppState>, axis: AxisDto) -> Result<Vec<RulerTickDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.ruler_ticks(axis)))
}

/// Starts exporting an Artboard (the first one when `artboard` is `null`) as SVG to `path`.
/// Returns the job id; the result arrives in a `JobProgress` event.
#[tauri::command]
#[specta::specta]
pub fn export_svg(
    app: AppHandle,
    state: State<'_, AppState>,
    artboard: Option<NodeIdDto>,
    path: String,
    options: SvgOptionsDto,
) -> Result<u32, BridgeError> {
    state.start_job(&app, |c| c.export_svg_job(artboard, &path, &options))
}

/// Creates the wgpu surface on the main window. A fallback to software rendering is reported
/// as a `Notification` event.
#[tauri::command]
#[specta::specta]
pub async fn attach_surface(app: AppHandle, state: State<'_, AppState>, window: Window) -> Result<(), BridgeError> {
    let size = window.inner_size().map_err(|e| BridgeError::new(ErrorCode::Render, e.to_string()))?;
    let mut renderer = Renderer::new(window, size.width, size.height).await?;
    let notices = renderer.take_notices();
    *state.renderer.lock().map_err(|_| poisoned())? = Some(renderer);
    state.with_core(&app, |c| {
        for n in notices {
            c.notice(NotificationLevel::Warning, n.message());
        }
        Ok(())
    })
}

/// Draws one frame. A lost device is recreated, with the software fallback if needed.
#[tauri::command]
#[specta::specta]
pub async fn render_frame(app: AppHandle, state: State<'_, AppState>) -> Result<(), BridgeError> {
    let mut renderer = state.take_renderer()?;
    let outcome = draw(&state, &mut renderer).await;
    let notices = renderer.take_notices();
    state.put_renderer(renderer);
    if !notices.is_empty() {
        state.with_core(&app, |c| {
            for n in notices {
                c.notice(NotificationLevel::Warning, n.message());
            }
            Ok(())
        })?;
    }
    outcome
}

async fn draw(state: &AppState, renderer: &mut Renderer) -> Result<(), BridgeError> {
    if renderer.is_device_lost() {
        renderer.recreate().await?;
    }
    let result = {
        let mut core = state.core.lock().map_err(|_| poisoned())?;
        core.render_frame(renderer)
    };
    match result {
        Ok(FrameStatus::Presented | FrameStatus::Skipped) => Ok(()),
        Err(RenderError::DeviceLost) => {
            renderer.recreate().await?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

/// The active Workspace (persisted across launches).
#[tauri::command]
#[specta::specta]
pub fn get_workspace(app: AppHandle, state: State<'_, AppState>) -> Result<Workspace, BridgeError> {
    state.with_core(&app, |c| Ok(c.workspace()))
}

/// Switches Workspace and saves the choice. The open document is not changed.
#[tauri::command]
#[specta::specta]
pub fn set_workspace(app: AppHandle, state: State<'_, AppState>, workspace: Workspace) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_workspace(workspace))
}
/// The scratch cache path and quota (Requirement 9.4).
#[tauri::command]
#[specta::specta]
pub fn get_scratch_prefs(app: AppHandle, state: State<'_, AppState>) -> Result<ScratchPrefs, BridgeError> {
    state.with_core(&app, |c| Ok(c.scratch_prefs()))
}

/// Saves the scratch cache path and quota. An empty path uses the system temp folder.
#[tauri::command]
#[specta::specta]
pub fn set_scratch_prefs(app: AppHandle, state: State<'_, AppState>, prefs: ScratchPrefs) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_scratch_prefs(prefs))
}

/// Preset envelope mesh over a path's bounds.
#[tauri::command]
#[specta::specta]
pub fn warp_preset(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    preset: WarpPresetDto,
    amount: f64,
) -> Result<WarpMeshDto, BridgeError> {
    state.with_core(&app, |c| c.warp_preset(id, preset, amount))
}

/// Warped outline as SVG path data while a control point is dragged. The document is unchanged.
#[tauri::command]
#[specta::specta]
pub fn warp_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    mesh: WarpMeshDto,
) -> Result<Vec<String>, BridgeError> {
    state.with_core(&app, |c| c.warp_preview(id, &mesh))
}

/// Commits the warp. Expand rewrites the path; otherwise a warped copy is added and returned.
#[tauri::command]
#[specta::specta]
pub fn warp_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    mesh: WarpMeshDto,
    expand: bool,
) -> Result<Option<NodeIdDto>, BridgeError> {
    state.with_core(&app, |c| c.warp_apply(id, &mesh, expand))
}

/// Creates or reconfigures the perspective grid, including visibility and active plane.
#[tauri::command]
#[specta::specta]
pub fn set_perspective_grid(
    app: AppHandle,
    state: State<'_, AppState>,
    config: GridConfigDto,
) -> Result<GridOverlayDto, BridgeError> {
    state.with_core(&app, |c| c.set_grid(&config))
}

#[tauri::command]
#[specta::specta]
pub fn get_perspective_grid(app: AppHandle, state: State<'_, AppState>) -> Result<GridOverlayDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.get_grid()))
}

/// Snaps a document point onto the active grid plane.
#[tauri::command]
#[specta::specta]
pub fn snap_to_grid(app: AppHandle, state: State<'_, AppState>, x: f64, y: f64) -> Result<PointDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.snap_to_grid(x, y)))
}