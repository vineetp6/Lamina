//! Tauri commands. Each one locks [`AppState`], calls the matching [`AppCore`] method and emits
//! the events that call queued. The logic lives in `core.rs`.

use std::sync::Mutex;

use lamina_render::{FrameStatus, RenderError, Renderer};
use tauri::{AppHandle, State, Window};

use crate::core::AppCore;
use crate::dto::{
    AxisDto, DocumentInfoDto, InputEventDto, LayerRowDto, NodeIdDto, NodePropertyDto, NotificationLevel,
    RulerTickDto, SvgOptionsDto, ToolDto, ViewportDto,
};
use crate::error::{BridgeError, ErrorCode};
use crate::events::BridgeEvent;

/// Tauri-managed application state.
pub struct AppState {
    core: Mutex<AppCore>,
    renderer: Mutex<Option<Renderer>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self { core: Mutex::new(AppCore::new()), renderer: Mutex::new(None) }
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

    /// Sets where autosave files of untitled documents are kept.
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
pub fn undo(app: AppHandle, state: State<'_, AppState>) -> Result<bool, BridgeError> {
    state.with_core(&app, |c| c.undo())
}

#[tauri::command]
#[specta::specta]
pub fn redo(app: AppHandle, state: State<'_, AppState>) -> Result<bool, BridgeError> {
    state.with_core(&app, |c| c.redo())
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

/// Exports an Artboard (the first one when `artboard` is `null`) as SVG to `path`.
#[tauri::command]
#[specta::specta]
pub fn export_svg(
    app: AppHandle,
    state: State<'_, AppState>,
    artboard: Option<NodeIdDto>,
    path: String,
    options: SvgOptionsDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.export_svg(artboard, &path, &options))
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
