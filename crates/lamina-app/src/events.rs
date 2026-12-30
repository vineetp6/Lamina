//! Events pushed from Rust to the UI.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Runtime};
use tauri_specta::Event;

use crate::core::jobs::JobInfoDto;
use crate::dto::{NodeIdDto, NotificationLevel};

/// The layer list changed; the UI should call `get_layers`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct LayersChanged;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct SelectionChanged {
    pub ids: Vec<NodeIdDto>,
}

/// A message for the user, such as a toast.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct Notification {
    pub level: NotificationLevel,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct DirtyChanged {
    pub dirty: bool,
}

/// Undo or Redo became available or unavailable (Req 4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type, Event)]
pub struct HistoryChanged {
    pub can_undo: bool,
    pub can_redo: bool,
}

/// A background job started, made progress or finished (Req 58.4, 58.5). A `Done` job carries
/// its result in `payload`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct JobProgress {
    pub job: JobInfoDto,
}

/// An event produced by bridge logic, before it is handed to Tauri.
#[derive(Clone, Debug, PartialEq)]
pub enum BridgeEvent {
    HistoryChanged { can_undo: bool, can_redo: bool },
    LayersChanged,
    SelectionChanged(Vec<NodeIdDto>),
    Notification(NotificationLevel, String),
    DirtyChanged(bool),
    JobProgress(JobInfoDto),
}

impl BridgeEvent {
    /// Emits the event to every window. Failures to emit are returned to the caller.
    pub fn emit<R: Runtime>(self, app: &AppHandle<R>) -> tauri::Result<()> {
        match self {
            BridgeEvent::HistoryChanged { can_undo, can_redo } => HistoryChanged { can_undo, can_redo }.emit(app),
            BridgeEvent::LayersChanged => LayersChanged.emit(app),
            BridgeEvent::SelectionChanged(ids) => SelectionChanged { ids }.emit(app),
            BridgeEvent::Notification(level, message) => Notification { level, message }.emit(app),
            BridgeEvent::DirtyChanged(dirty) => DirtyChanged { dirty }.emit(app),
            BridgeEvent::JobProgress(job) => JobProgress { job }.emit(app),
        }
    }
}
