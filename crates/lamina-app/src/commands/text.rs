//! Tauri commands for text, styles, threading, wrap, TOC, notes and glyphs (Req 35 to 37). The
//! logic is in core::text.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::text::{
    CharPatchDto, GlyphPageDto, StyleDefDto, TextStyleDto, StyleKindDto, TextFrameDto, TocResultDto, WrapModeDto,
};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Creates a text frame at (x, y, width, height). With no width or height it is point text.
#[tauri::command]
#[specta::specta]
pub fn text_create(
    app: AppHandle,
    state: State<'_, AppState>,
    parent: Option<NodeIdDto>,
    rect: (f64, f64, f64, f64),
    text: String,
) -> Result<NodeIdDto, BridgeError> {
    let (x, y, width, height) = rect;
    state.with_core(&app, |c| c.text_create(parent, x, y, width, height, &text))
}

/// Everything the text panels show about a frame.
#[tauri::command]
#[specta::specta]
pub fn text_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<TextFrameDto, BridgeError> {
    state.with_core(&app, |c| c.text_get(id))
}

/// Replaces a UTF-16 range of the frame's text.
#[tauri::command]
#[specta::specta]
pub fn text_edit(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, start: u32, end: u32, replacement: String) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.text_edit(id, start, end, &replacement))
}

/// Applies character properties to a range, or to the base style with null.
#[tauri::command]
#[specta::specta]
pub fn text_set_style(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    range: Option<(u32, u32)>,
    patch: CharPatchDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.text_set_style(id, range, &patch))
}

/// All paragraph, character and object styles.
#[tauri::command]
#[specta::specta]
pub fn styles_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<TextStyleDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.styles_list()))
}

/// Defines a style and returns its id.
#[tauri::command]
#[specta::specta]
pub fn style_define(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    kind: StyleKindDto,
    based_on: Option<u32>,
    def: StyleDefDto,
) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.style_define(&name, kind, based_on, &def))
}

/// Edits a style. Every text that uses it follows.
#[tauri::command]
#[specta::specta]
pub fn style_edit(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    name: Option<String>,
    based_on: Option<u32>,
    clear_based_on: bool,
    def: Option<StyleDefDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.style_edit(id, name.as_deref(), based_on, clear_based_on, def.as_ref()))
}

/// Applies a style to a frame or a UTF-16 range of it.
#[tauri::command]
#[specta::specta]
pub fn style_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: NodeIdDto,
    style: u32,
    range: Option<(u32, u32)>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.style_apply(frame, style, range))
}

/// Links a frame to the next one, or ends the thread with null.
#[tauri::command]
#[specta::specta]
pub fn text_thread(app: AppHandle, state: State<'_, AppState>, from: NodeIdDto, to: Option<NodeIdDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.text_thread(from, to))
}

/// Sets how other text wraps around a node.
#[tauri::command]
#[specta::specta]
pub fn text_wrap_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, mode: WrapModeDto, offset: f64) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.text_wrap_set(id, mode, offset))
}

/// Inserts a table of contents built from the story that starts at head.
#[tauri::command]
#[specta::specta]
pub fn toc_insert(app: AppHandle, state: State<'_, AppState>, head: NodeIdDto, width: f64, height: f64) -> Result<TocResultDto, BridgeError> {
    state.with_core(&app, |c| c.toc_insert(head, width, height))
}

/// Inserts a footnote or endnote at a UTF-16 offset.
#[tauri::command]
#[specta::specta]
pub fn note_insert(app: AppHandle, state: State<'_, AppState>, frame: NodeIdDto, anchor: u32, endnote: bool, text: String) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.note_insert(frame, anchor, endnote, &text))
}

/// Glyphs of a font family for the glyph picker.
#[tauri::command]
#[specta::specta]
pub fn glyph_list(
    app: AppHandle,
    state: State<'_, AppState>,
    family: String,
    weight: u32,
    italic: bool,
    filter: String,
    limit: u32,
) -> Result<GlyphPageDto, BridgeError> {
    state.with_core(&app, |c| c.glyph_list(&family, weight, italic, &filter, limit))
}

/// Replaces a text frame with vector outlines.
#[tauri::command]
#[specta::specta]
pub fn text_to_outlines(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.text_to_outlines(id))
}
