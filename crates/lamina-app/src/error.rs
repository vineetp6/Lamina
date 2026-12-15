//! Error type returned by every bridge command.

use lamina_doc::CommandError;
use lamina_format::FormatError;
use lamina_render::RenderError;
use lamina_svg::SvgError;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ErrorCode {
    /// The request was malformed or refers to something that does not exist.
    Invalid,
    /// An edit was rejected by the document (cycle, locked node, wrong node kind).
    Command,
    /// File system or file format failure.
    File,
    /// SVG export failed.
    Export,
    /// GPU or surface failure.
    Render,
    /// A bug or poisoned state inside the app.
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BridgeError {
    pub code: ErrorCode,
    pub message: String,
}

impl BridgeError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Invalid, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for BridgeError {}

impl From<CommandError> for BridgeError {
    fn from(e: CommandError) -> Self {
        Self::new(ErrorCode::Command, e.to_string())
    }
}

impl From<FormatError> for BridgeError {
    fn from(e: FormatError) -> Self {
        Self::new(ErrorCode::File, e.to_string())
    }
}

impl From<SvgError> for BridgeError {
    fn from(e: SvgError) -> Self {
        Self::new(ErrorCode::Export, e.to_string())
    }
}

impl From<RenderError> for BridgeError {
    fn from(e: RenderError) -> Self {
        Self::new(ErrorCode::Render, e.to_string())
    }
}
