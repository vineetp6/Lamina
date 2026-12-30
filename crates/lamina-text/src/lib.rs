//! lamina-text: headless shaping and layout (Req 35, 36).
//!
//! - [`fonts`]: font discovery (`FontProvider`, system scan, bundled Noto Sans fallback).
//! - [`shape`]: HarfBuzz shaping with variable axes and OpenType features.
//! - [`linebreak`] and [`hyphen`]: UAX #14 opportunities, greedy and Knuth-Plass breaking,
//!   TeX-pattern hyphenation.
//! - [`layout`]: bidi, justification, optical margins, drop caps, columns, point, area and
//!   path text.
//! - [`outline`]: glyph outlines and Convert to Outlines.
//! - [`styles`], [`thread`], [`wrap`], [`toc`], [`notes`]: styles and GREP, threaded frames, text
//!   wrap, Table of Contents, footnotes and endnotes (Req 37).
//! - [`glyph_picker`]: the glyph list of a face (Req 36.5).

pub mod fonts;
pub mod glyph_picker;
pub mod hyphen;
pub mod layout;
pub mod merge;
pub mod linebreak;
pub mod notes;
pub mod outline;
pub mod shape;
pub mod styles;
pub mod table;
pub mod thread;
pub mod toc;
pub mod wrap;

pub use fonts::{global_fonts, FontFace, FontProvider, FontStore, MemoryFonts, ResolvedFont, SystemFonts, FALLBACK_FAMILY};
pub use layout::{layout_text, FrameSpec, LineInfo, PlacedGlyph, TextLayout};
pub use outline::{bez_to_subpaths, glyph_outline, glyph_transform, layout_to_subpaths, placed_outline};
pub use glyph_picker::{list_glyphs, GlyphEntry};
pub use shape::VarSetting;
pub use thread::{layout_story, layout_thread, story_input, ThreadedLayout};
