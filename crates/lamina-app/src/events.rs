//! Events pushed from Rust to the UI.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Runtime};
use tauri_specta::Event;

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

/// An event produced by bridge logic, before it is handed to Tauri.
#[derive(Clone, Debug, PartialEq)]
pub enum BridgeEvent {
    LayersChanged,
    SelectionChanged(Vec<NodeIdDto>),
    Notification(NotificationLevel, String),
    DirtyChanged(bool),
}

impl BridgeEvent {
    /// Emits the event to every window. Failures to emit are returned to the caller.
    pub fn emit<R: Runtime>(self, app: &AppHandle<R>) -> tauri::Result<()> {
        match self {
            BridgeEvent::LayersChanged => LayersChanged.emit(app),
            BridgeEvent::SelectionChanged(ids) => SelectionChanged { ids }.emit(app),
            BridgeEvent::Notification(level, message) => Notification { level, message }.emit(app),
            BridgeEvent::DirtyChanged(dirty) => DirtyChanged { dirty }.emit(app),
        }
    }
}
