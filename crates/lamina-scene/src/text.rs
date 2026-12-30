//! Text content stored on `TextFrame` nodes (Req 35, 36).
//!
//! These are plain serializable data. Shaping and layout live in `lamina-text`.

use kurbo::Size;
use lamina_geom::SubPath;
use serde::{Deserialize, Serialize};

use crate::{Rgba, StyleId};

/// An OpenType feature setting such as `liga=0` or `ss01=1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureSetting {
    /// Four-character OpenType tag.
    pub tag: String,
    pub value: u32,
}

impl FeatureSetting {
    pub fn on(tag: &str) -> Self {
        Self { tag: tag.into(), value: 1 }
    }
    pub fn off(tag: &str) -> Self {
        Self { tag: tag.into(), value: 0 }
    }
}

/// A variable font axis setting such as `wght=700`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AxisSetting {
    /// Four-character axis tag (`wght`, `wdth`, `slnt`, `opsz`, ...).
    pub tag: String,
    pub value: f32,
}

impl AxisSetting {
    pub fn new(tag: &str, value: f32) -> Self {
        Self { tag: tag.into(), value }
    }
}

/// Fully resolved character style.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub family: String,
    /// Font size in document units.
    pub size: f64,
    pub axes: Vec<AxisSetting>,
    pub features: Vec<FeatureSetting>,
    /// Tracking in thousandths of an em, added to every glyph advance.
    pub tracking: f64,
    /// Baseline shift in document units. Positive moves the text up.
    pub baseline_shift: f64,
    pub fill: Rgba,
    /// BCP 47 language tag; selects hyphenation patterns and language-specific shaping.
    pub language: Option<String>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            family: "Noto Sans".into(),
            size: 16.0,
            axes: Vec::new(),
            features: Vec::new(),
            tracking: 0.0,
            baseline_shift: 0.0,
            fill: Rgba::BLACK,
            language: None,
        }
    }
}

/// Local overrides applied over [`TextContent::base`] for a byte range.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StylePatch {
    pub family: Option<String>,
    pub size: Option<f64>,
    pub axes: Option<Vec<AxisSetting>>,
    pub features: Option<Vec<FeatureSetting>>,
    pub tracking: Option<f64>,
    pub baseline_shift: Option<f64>,
    pub fill: Option<Rgba>,
    pub language: Option<String>,
}

impl StylePatch {
    /// Applies the set fields of `self` over `style`.
    pub fn apply(&self, style: &mut TextStyle) {
        if let Some(v) = &self.family {
            style.family = v.clone();
        }
        if let Some(v) = self.size {
            style.size = v;
        }
        if let Some(v) = &self.axes {
            style.axes = v.clone();
        }
        if let Some(v) = &self.features {
            style.features = v.clone();
        }
        if let Some(v) = self.tracking {
            style.tracking = v;
        }
        if let Some(v) = self.baseline_shift {
            style.baseline_shift = v;
        }
        if let Some(v) = self.fill {
            style.fill = v;
        }
        if let Some(v) = &self.language {
            style.language = Some(v.clone());
        }
    }
}

/// A style override over the UTF-8 byte range `start..end` of the story text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyleRun {
    pub start: usize,
    pub end: usize,
    pub patch: StylePatch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
    /// Justify all lines but the last, which aligns to the start side.
    Justify,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextDirection {
    /// Taken from the first strong character of each paragraph.
    #[default]
    Auto,
    Ltr,
    Rtl,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerticalAlign {
    #[default]
    Top,
    Center,
    Bottom,
    /// Distribute lines over the frame height.
    Justify,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineBreaker {
    /// Knuth-Plass when the paragraph is justified, greedy otherwise.
    #[default]
    Auto,
    Greedy,
    KnuthPlass,
}

/// Drop cap: the first `chars` characters span `lines` lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropCap {
    pub lines: u8,
    pub chars: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParagraphStyle {
    pub align: TextAlign,
    pub direction: TextDirection,
    /// Line height in document units. `None` uses the font's natural line height.
    pub leading: Option<f64>,
    pub hyphenate: bool,
    pub breaker: LineBreaker,
    pub optical_margin: bool,
    pub drop_cap: Option<DropCap>,
    /// Extra space after each paragraph.
    pub space_after: f64,
}

impl Default for ParagraphStyle {
    fn default() -> Self {
        Self {
            align: TextAlign::Left,
            direction: TextDirection::Auto,
            leading: None,
            hyphenate: false,
            breaker: LineBreaker::Auto,
            optical_margin: false,
            drop_cap: None,
            space_after: 0.0,
        }
    }
}

/// How the text relates to its frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TextMode {
    /// No wrapping. The node origin is the first baseline start.
    Point,
    /// Wraps inside a rectangle at the node origin.
    Area { size: Size },
    /// One line along a path. `offset` is the start distance along the path.
    OnPath { path: Vec<SubPath>, offset: f64 },
}

/// The text of a story and how it is set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextContent {
    pub text: String,
    pub base: TextStyle,
    pub runs: Vec<StyleRun>,
    pub paragraph: ParagraphStyle,
    pub mode: TextMode,
    pub vertical_align: VerticalAlign,
    /// Paragraph Style assignments by byte range (Req 37.1). Each paragraph uses the last
    /// range that covers its first byte.
    #[serde(default)]
    pub para_styles: Vec<StyleRange>,
    /// Character Style assignments by byte range.
    #[serde(default)]
    pub char_styles: Vec<StyleRange>,
    /// Object Style of the frame.
    #[serde(default)]
    pub object_style: Option<StyleId>,
    /// Footnotes and endnotes anchored in the text (Req 37.7).
    #[serde(default)]
    pub notes: Vec<Note>,
}

/// A style from the document's StyleTable applied to the byte range start..end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleRange {
    pub start: usize,
    pub end: usize,
    pub style: StyleId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoteKind {
    /// Set at the bottom of the frame that holds the anchor.
    Footnote,
    /// Collected at the end of the story.
    Endnote,
}

/// A footnote or endnote anchored at a byte offset of the story text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub anchor: usize,
    pub kind: NoteKind,
    pub text: String,
}

/// Paragraph settings a style may override. None leaves the setting unchanged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ParagraphPatch {
    pub align: Option<TextAlign>,
    pub direction: Option<TextDirection>,
    /// Some(None) resets the leading to the font's natural line height.
    pub leading: Option<Option<f64>>,
    pub hyphenate: Option<bool>,
    pub breaker: Option<LineBreaker>,
    pub optical_margin: Option<bool>,
    pub drop_cap: Option<Option<DropCap>>,
    pub space_after: Option<f64>,
}

impl ParagraphPatch {
    pub fn apply(&self, p: &mut ParagraphStyle) {
        if let Some(v) = self.align {
            p.align = v;
        }
        if let Some(v) = self.direction {
            p.direction = v;
        }
        if let Some(v) = self.leading {
            p.leading = v;
        }
        if let Some(v) = self.hyphenate {
            p.hyphenate = v;
        }
        if let Some(v) = self.breaker {
            p.breaker = v;
        }
        if let Some(v) = self.optical_margin {
            p.optical_margin = v;
        }
        if let Some(v) = self.drop_cap {
            p.drop_cap = v;
        }
        if let Some(v) = self.space_after {
            p.space_after = v;
        }
    }

    /// Settings of over replace those of self.
    pub fn merged(&self, over: &ParagraphPatch) -> ParagraphPatch {
        ParagraphPatch {
            align: over.align.or(self.align),
            direction: over.direction.or(self.direction),
            leading: over.leading.or(self.leading),
            hyphenate: over.hyphenate.or(self.hyphenate),
            breaker: over.breaker.or(self.breaker),
            optical_margin: over.optical_margin.or(self.optical_margin),
            drop_cap: over.drop_cap.or(self.drop_cap),
            space_after: over.space_after.or(self.space_after),
        }
    }
}

/// A GREP style: text matching pattern gets the Character Style style (Req 37.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrepRule {
    pub pattern: String,
    pub style: StyleId,
}

/// The properties a style sets. A style's own settings sit over those of its ased_on chain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StyleDef {
    /// Character properties (used by Paragraph, Character and Object Styles).
    pub text: StylePatch,
    /// Paragraph properties (Paragraph and Object Styles).
    pub paragraph: ParagraphPatch,
    /// Nested GREP styles (Paragraph Styles).
    pub grep: Vec<GrepRule>,
    /// Vertical alignment (Object Styles).
    pub vertical_align: Option<VerticalAlign>,
    /// Paragraphs in this style are collected by a Table of Contents at this level (1-based).
    pub toc_level: Option<u8>,
}

/// How other text flows around an object (Req 37.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WrapMode {
    #[default]
    None,
    BoundingBox,
    /// Follows the flattened outline of a vector path.
    Contour,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextWrap {
    pub mode: WrapMode,
    /// Distance kept between the object and the text.
    pub offset: f64,
}

impl TextContent {
    pub fn new(text: impl Into<String>, mode: TextMode) -> Self {
        Self {
            text: text.into(),
            base: TextStyle::default(),
            runs: Vec::new(),
            paragraph: ParagraphStyle::default(),
            mode,
            vertical_align: VerticalAlign::Top,
            para_styles: Vec::new(),
            char_styles: Vec::new(),
            object_style: None,
            notes: Vec::new(),
        }
    }
}
