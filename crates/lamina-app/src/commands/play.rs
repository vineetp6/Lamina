//! Tauri commands for Play Mode (Req 48). The logic is in `core::play`. A play session lives in
//! its own slot of [`AppState`] (not in the editor core), so frames of the prototype are drawn
//! without holding the editor's lock, and the open document is never touched while playing.
//!
//! The play window has the label `play`, loads `play.html` and is created here. Closing it, or
//! calling `play_stop`, ends the session.

use tauri::{AppHandle, Manager as _, State};

use super::{poisoned, AppState};
use crate::core::play::{PlayBehaviorDto, PlayEventDto, PlayOptionsDto, PlaySession, PlayStartDto, PlayStateDto, PlayTargetsDto, PlayUpdateDto};
use crate::dto::NodeIdDto;
use crate::error::{BridgeError, ErrorCode};

/// Label of the play window. The capability file lists it.
pub const PLAY_WINDOW: &str = "play";

impl AppState {
    fn with_play<T>(&self, f: impl FnOnce(&mut PlaySession) -> Result<T, BridgeError>) -> Result<T, BridgeError> {
        let mut slot = self.play.lock().map_err(|_| poisoned())?;
        let session = slot.as_mut().ok_or_else(|| BridgeError::invalid("Play Mode is not running"))?;
        f(session)
    }

    /// Ends the session, if any.
    fn play_clear(&self) {
        if let Ok(mut slot) = self.play.lock() {
            *slot = None;
        }
    }
}

fn window_error(e: impl std::fmt::Display) -> BridgeError {
    BridgeError::new(ErrorCode::Internal, format!("could not open the play window: {e}"))
}

/// Opens the play window, or reloads it when it is already open so it picks up the new session.
fn open_window(app: &AppHandle) -> Result<(), BridgeError> {
    if let Some(w) = app.get_webview_window(PLAY_WINDOW) {
        w.eval("window.location.reload()").map_err(window_error)?;
        return w.set_focus().map_err(window_error);
    }
    let window = tauri::WebviewWindowBuilder::new(app, PLAY_WINDOW, tauri::WebviewUrl::App("play.html".into()))
        .title("Lamina Play")
        .inner_size(520.0, 940.0)
        .min_inner_size(240.0, 240.0)
        .build()
        .map_err(window_error)?;
    // Closing the window ends the session.
    let handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            handle.state::<AppState>().play_clear();
        }
    });
    Ok(())
}

/// The flows and frames the start picker offers.
#[tauri::command]
#[specta::specta]
pub fn play_targets(app: AppHandle, state: State<'_, AppState>) -> Result<PlayTargetsDto, BridgeError> {
    state.with_core(&app, |c| c.play_targets())
}

/// Starts Play Mode on a snapshot of the open document and opens the play window. The document
/// is not changed.
#[tauri::command]
#[specta::specta]
pub async fn play_start(app: AppHandle, state: State<'_, AppState>, start: PlayStartDto, options: PlayOptionsDto) -> Result<PlayStateDto, BridgeError> {
    let (model, builder) = state.with_core(&app, |c| Ok(c.play_snapshot()))?;
    let session = PlaySession::start(model, builder, start, options)?;
    let first = session.state_dto()?;
    *state.play.lock().map_err(|_| poisoned())? = Some(session);
    if let Err(e) = open_window(&app) {
        state.play_clear();
        return Err(e);
    }
    Ok(first)
}

/// Sets bezel, scaling and canvas size, and returns a freshly drawn frame.
#[tauri::command]
#[specta::specta]
pub async fn play_view(state: State<'_, AppState>, options: PlayOptionsDto) -> Result<PlayUpdateDto, BridgeError> {
    state.with_play(|s| {
        s.set_options(options);
        s.update(true)
    })
}

/// Delivers one input at the player's clock `now_ms` and returns the new state, with a frame
/// when the picture changed.
#[tauri::command]
#[specta::specta]
pub async fn play_event(state: State<'_, AppState>, event: PlayEventDto, now_ms: f64) -> Result<PlayUpdateDto, BridgeError> {
    state.with_play(|s| {
        s.event(&event, now_ms);
        s.update(false)
    })
}

/// Advances the player's clock to `now_ms` (milliseconds since the window opened). Returns a
/// frame only when something moved.
#[tauri::command]
#[specta::specta]
pub async fn play_tick(state: State<'_, AppState>, now_ms: f64) -> Result<PlayUpdateDto, BridgeError> {
    state.with_play(|s| {
        s.tick(now_ms);
        s.update(false)
    })
}

/// Ends Play Mode and closes the play window. Safe to call when it is not running.
#[tauri::command]
#[specta::specta]
pub async fn play_stop(app: AppHandle, state: State<'_, AppState>) -> Result<(), BridgeError> {
    state.play_clear();
    if let Some(w) = app.get_webview_window(PLAY_WINDOW) {
        w.close().map_err(window_error)?;
    }
    Ok(())
}

/// Play Mode settings of a node: scrolling, sticky and fixed placement.
#[tauri::command]
#[specta::specta]
pub fn play_behavior_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<PlayBehaviorDto, BridgeError> {
    state.with_core(&app, |c| c.play_behavior_get(id))
}

/// Sets how a node scrolls or sticks while playing, as one history step.
#[tauri::command]
#[specta::specta]
pub fn play_behavior_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, behavior: PlayBehaviorDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.play_behavior_set(id, behavior))
}
