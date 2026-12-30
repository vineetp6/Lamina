//! Text bridge (Req 35, 36, 37): the text tool, text frames, character runs, styles, threading,
//! text wrap, tables of contents, notes, the glyph picker and convert to outlines.
//!
//! Text offsets cross the bridge as UTF-16 code units (what JavaScript strings use) and are
//! converted to the UTF-8 byte offsets the commands use. Style commands are model commands, see
//! `core::model`.

use lamina_doc::text_style_cmd::{ApplyStyle, DefineStyle, EditStyle, InsertNote, InsertToc, SetTextWrap, ThreadFrames};
use lamina_doc::{ConvertToOutlines, CreateTextFrame, EditText, SetTextStyleRun};
use lamina_layout::{document_pages, page_rect};
use lamina_scene::kurbo::{Affine, Point, Size};
use lamina_scene::{
    AxisSetting, DropCap, FeatureSetting, GrepRule, Node, NodeId, NodeKind, NoteKind, ParagraphPatch,
    Rgba, StyleDef, StyleId, StyleKind, StylePatch, TextAlign, TextContent, TextMode, TextWrap, VerticalAlign, WrapMode,
};
use lamina_text::{global_fonts, layout_thread, list_glyphs};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, ModelProbe};
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto, RgbaDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// Frame size of a text frame the Text tool creates with a click.
pub const NEW_FRAME_SIZE: (f64, f64) = (240.0, 80.0);
/// Placeholder text of a new frame.
pub const NEW_FRAME_TEXT: &str = "Text";
/// Most glyphs the glyph picker returns in one call.
pub const MAX_GLYPHS: u32 = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TextAlignDto {
    Left,
    Center,
    Right,
    Justify,
}

impl From<TextAlignDto> for TextAlign {
    fn from(a: TextAlignDto) -> Self {
        match a {
            TextAlignDto::Left => Self::Left,
            TextAlignDto::Center => Self::Center,
            TextAlignDto::Right => Self::Right,
            TextAlignDto::Justify => Self::Justify,
        }
    }
}

impl From<TextAlign> for TextAlignDto {
    fn from(a: TextAlign) -> Self {
        match a {
            TextAlign::Left => Self::Left,
            TextAlign::Center => Self::Center,
            TextAlign::Right => Self::Right,
            TextAlign::Justify => Self::Justify,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum VerticalAlignDto {
    Top,
    Center,
    Bottom,
    Justify,
}

impl From<VerticalAlignDto> for VerticalAlign {
    fn from(a: VerticalAlignDto) -> Self {
        match a {
            VerticalAlignDto::Top => Self::Top,
            VerticalAlignDto::Center => Self::Center,
            VerticalAlignDto::Bottom => Self::Bottom,
            VerticalAlignDto::Justify => Self::Justify,
        }
    }
}

impl From<VerticalAlign> for VerticalAlignDto {
    fn from(a: VerticalAlign) -> Self {
        match a {
            VerticalAlign::Top => Self::Top,
            VerticalAlign::Center => Self::Center,
            VerticalAlign::Bottom => Self::Bottom,
            VerticalAlign::Justify => Self::Justify,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum StyleKindDto {
    Paragraph,
    Character,
    Object,
}

impl From<StyleKindDto> for StyleKind {
    fn from(k: StyleKindDto) -> Self {
        match k {
            StyleKindDto::Paragraph => Self::Paragraph,
            StyleKindDto::Character => Self::Character,
            StyleKindDto::Object => Self::Object,
        }
    }
}

impl From<StyleKind> for StyleKindDto {
    fn from(k: StyleKind) -> Self {
        match k {
            StyleKind::Paragraph => Self::Paragraph,
            StyleKind::Character => Self::Character,
            StyleKind::Object => Self::Object,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum WrapModeDto {
    None,
    BoundingBox,
    Contour,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FeatureDto {
    pub tag: String,
    pub value: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FontAxisDto {
    pub tag: String,
    pub value: f32,
}

/// Character properties. `None` leaves a property as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct CharPatchDto {
    pub family: Option<String>,
    pub size: Option<f64>,
    pub tracking: Option<f64>,
    pub baseline_shift: Option<f64>,
    pub fill: Option<RgbaDto>,
    pub language: Option<String>,
    pub features: Option<Vec<FeatureDto>>,
    pub axes: Option<Vec<FontAxisDto>>,
}

/// A grep style: text matching `pattern` gets the character style `style`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GrepDto {
    pub pattern: String,
    pub style: u32,
}

/// What a style sets. `None` means the style does not set it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct StyleDefDto {
    pub chars: CharPatchDto,
    pub align: Option<TextAlignDto>,
    pub leading: Option<f64>,
    pub hyphenate: Option<bool>,
    pub optical_margin: Option<bool>,
    pub space_after: Option<f64>,
    /// `[lines, chars]` of a drop cap.
    pub drop_cap: Option<Vec<u32>>,
    pub vertical_align: Option<VerticalAlignDto>,
    pub toc_level: Option<u32>,
    pub grep: Vec<GrepDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TextStyleDto {
    pub id: u32,
    pub name: String,
    pub kind: StyleKindDto,
    pub based_on: Option<u32>,
    pub def: StyleDefDto,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RunDto {
    /// UTF-16 offsets.
    pub start: u32,
    pub end: u32,
    pub chars: CharPatchDto,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct StyleSpanDto {
    pub start: u32,
    pub end: u32,
    pub style: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct NoteDto {
    pub anchor: u32,
    pub endnote: bool,
    pub text: String,
}

/// Everything the text panels show about one text frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TextFrameDto {
    pub id: NodeIdDto,
    pub text: String,
    /// Base character style of the story.
    pub base: CharPatchDto,
    pub runs: Vec<RunDto>,
    pub para_styles: Vec<StyleSpanDto>,
    pub char_styles: Vec<StyleSpanDto>,
    pub object_style: Option<u32>,
    pub notes: Vec<NoteDto>,
    pub align: TextAlignDto,
    pub leading: Option<f64>,
    pub hyphenate: bool,
    pub space_after: f64,
    pub vertical_align: VerticalAlignDto,
    pub columns: u32,
    pub gutter: f64,
    pub area: bool,
    pub width: f64,
    pub height: f64,
    pub thread_next: Option<NodeIdDto>,
    /// The story does not fit in its frames.
    pub overset: bool,
    pub wrap: WrapModeDto,
    pub wrap_offset: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GlyphDto {
    pub glyph_id: u32,
    pub name: String,
    pub codepoint: Option<u32>,
    /// The character for `codepoint`, ready to insert.
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GlyphPageDto {
    pub family: String,
    /// The family is not installed and the bundled font was used.
    pub substituted: bool,
    /// Glyphs of the font that match the filter.
    pub total: u32,
    pub glyphs: Vec<GlyphDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TocResultDto {
    pub frame: NodeIdDto,
    /// Layout passes used to settle the page numbers.
    pub passes: u32,
    pub stable: bool,
}

pub(crate) fn rgba_in(c: RgbaDto) -> Result<Rgba> {
    let ok = [c.r, c.g, c.b, c.a].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v));
    if ok {
        Ok(Rgba::new(c.r, c.g, c.b, c.a))
    } else {
        Err(BridgeError::invalid("colour components must be finite and within 0..=1"))
    }
}

fn u32_of(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// Byte offset of the UTF-16 offset `idx` of `text`.
pub(crate) fn utf16_to_byte(text: &str, idx: u32) -> Result<usize> {
    let mut units = 0u32;
    for (b, ch) in text.char_indices() {
        if units == idx {
            return Ok(b);
        }
        units += ch.len_utf16() as u32;
        if units > idx {
            return Err(BridgeError::invalid("text offset is inside a surrogate pair"));
        }
    }
    if units == idx {
        Ok(text.len())
    } else {
        Err(BridgeError::invalid("text offset is out of range"))
    }
}

/// UTF-16 offset of the byte offset `byte` of `text`.
pub(crate) fn byte_to_utf16(text: &str, byte: usize) -> u32 {
    let end = byte.min(text.len());
    let end = (0..=end).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    text[..end].encode_utf16().count() as u32
}

fn range_in(text: &str, range: Option<(u32, u32)>) -> Result<Option<(usize, usize)>> {
    range
        .map(|(s, e)| {
            let (s, e) = (utf16_to_byte(text, s)?, utf16_to_byte(text, e)?);
            if s <= e {
                Ok((s, e))
            } else {
                Err(BridgeError::invalid("the range start is after its end"))
            }
        })
        .transpose()
}

fn char_patch_in(p: &CharPatchDto) -> Result<StylePatch> {
    Ok(StylePatch {
        family: p.family.clone(),
        size: p.size,
        axes: p.axes.as_ref().map(|a| a.iter().map(|x| AxisSetting::new(&x.tag, x.value)).collect()),
        features: p.features.as_ref().map(|f| f.iter().map(|x| FeatureSetting { tag: x.tag.clone(), value: x.value }).collect()),
        tracking: p.tracking,
        baseline_shift: p.baseline_shift,
        fill: p.fill.map(rgba_in).transpose()?,
        language: p.language.clone(),
    })
}

fn char_patch_out(p: &StylePatch) -> CharPatchDto {
    CharPatchDto {
        family: p.family.clone(),
        size: p.size,
        tracking: p.tracking,
        baseline_shift: p.baseline_shift,
        fill: p.fill.map(Into::into),
        language: p.language.clone(),
        features: p.features.as_ref().map(|f| f.iter().map(|x| FeatureDto { tag: x.tag.clone(), value: x.value }).collect()),
        axes: p.axes.as_ref().map(|a| a.iter().map(|x| FontAxisDto { tag: x.tag.clone(), value: x.value }).collect()),
    }
}

fn style_def_in(d: &StyleDefDto) -> Result<StyleDef> {
    let drop_cap = match d.drop_cap.as_deref() {
        None | Some([]) => None,
        Some(&[lines, chars]) => {
            let (lines, chars) = (u8::try_from(lines), u8::try_from(chars));
            match (lines, chars) {
                (Ok(lines), Ok(chars)) if lines > 0 && chars > 0 => Some(DropCap { lines, chars }),
                _ => return Err(BridgeError::invalid("a drop cap spans 1 to 255 lines and characters")),
            }
        }
        Some(_) => return Err(BridgeError::invalid("a drop cap is [lines, characters]")),
    };
    Ok(StyleDef {
        text: char_patch_in(&d.chars)?,
        paragraph: ParagraphPatch {
            align: d.align.map(Into::into),
            leading: d.leading.map(Some),
            hyphenate: d.hyphenate,
            optical_margin: d.optical_margin,
            drop_cap: drop_cap.map(Some),
            space_after: d.space_after,
            ..ParagraphPatch::default()
        },
        grep: d.grep.iter().map(|g| GrepRule { pattern: g.pattern.clone(), style: StyleId(u64::from(g.style)) }).collect(),
        vertical_align: d.vertical_align.map(Into::into),
        toc_level: d
            .toc_level
            .map(|l| u8::try_from(l).map_err(|_| BridgeError::invalid("the TOC level is 1 to 255")))
            .transpose()?,
    })
}

fn style_def_out(d: &StyleDef) -> StyleDefDto {
    StyleDefDto {
        chars: char_patch_out(&d.text),
        align: d.paragraph.align.map(Into::into),
        leading: d.paragraph.leading.flatten(),
        hyphenate: d.paragraph.hyphenate,
        optical_margin: d.paragraph.optical_margin,
        space_after: d.paragraph.space_after,
        drop_cap: d.paragraph.drop_cap.flatten().map(|c| vec![u32::from(c.lines), u32::from(c.chars)]),
        vertical_align: d.vertical_align.map(Into::into),
        toc_level: d.toc_level.map(u32::from),
        grep: d.grep.iter().map(|g| GrepDto { pattern: g.pattern.clone(), style: u32_of(g.style.0) }).collect(),
    }
}

impl AppCore {
    fn text_node(&self, id: NodeId) -> Result<(&Node, &TextContent)> {
        let n = self.doc.graph.get(id).ok_or_else(|| BridgeError::invalid(format!("node {} does not exist", id.0)))?;
        match (&n.kind, &n.text) {
            (NodeKind::TextFrame { .. }, Some(t)) => Ok((n, t)),
            _ => Err(BridgeError::invalid("the node is not a text frame")),
        }
    }

    fn style_id_in(&self, id: u32) -> Result<StyleId> {
        let sid = StyleId(u64::from(id));
        if self.model.model.styles.styles.iter().any(|s| s.id == sid) {
            Ok(sid)
        } else {
            Err(BridgeError::invalid(format!("style {id} does not exist")))
        }
    }

    /// The Page or Artboard that contains the world point, else the first one.
    pub(crate) fn container_at(&self, p: Point) -> Result<NodeId> {
        let g = &self.doc.graph;
        if let Some(page) = document_pages(g).into_iter().find(|id| page_rect(g, *id).is_some_and(|r| r.contains(p))) {
            return Ok(page);
        }
        let tops: Vec<NodeId> = g
            .get(g.root())
            .map(|r| r.children.iter().copied().filter(|c| g.get(*c).is_some_and(|n| matches!(n.kind, NodeKind::Artboard { .. } | NodeKind::Page { .. }))).collect())
            .unwrap_or_default();
        let inside = tops.iter().copied().find(|id| {
            let Some(n) = g.get(*id) else { return false };
            let NodeKind::Artboard { size } = n.kind else { return false };
            n.transform.transform_rect_bbox(lamina_scene::kurbo::Rect::from_origin_size((0.0, 0.0), size)).contains(p)
        });
        inside.or_else(|| tops.first().copied()).ok_or_else(|| BridgeError::invalid("the document has no page or artboard"))
    }

    /// Creates a text frame under `parent` (the page or artboard under (x, y) when `None`). The
    /// position is in the parent's space, or in world space when `parent` is `None`. A frame with
    /// no width or height is point text.
    pub fn text_create(&mut self, parent: Option<NodeIdDto>, x: f64, y: f64, width: f64, height: f64, text: &str) -> Result<NodeIdDto> {
        if ![x, y, width, height].iter().all(|v| v.is_finite()) || width < 0.0 || height < 0.0 {
            return Err(BridgeError::invalid("position and size must be finite and not negative"));
        }
        let (parent, local) = match parent {
            Some(p) => (node_id_in(p), Point::new(x, y)),
            None => {
                let world = Point::new(x, y);
                let p = self.container_at(world)?;
                (p, self.doc.graph.world_transform(p).inverse() * world)
            }
        };
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let mode = if width > 0.0 && height > 0.0 { TextMode::Area { size: Size::new(width, height) } } else { TextMode::Point };
        let mut cmd = CreateTextFrame::new(parent, index, "Text", TextContent::new(text, mode));
        cmd.transform = Affine::translate((local.x, local.y));
        let (probe, out) = super::model::Probe::new(cmd, CreateTextFrame::inserted_id);
        self.run_edit(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the text frame was not created"))?;
        let dto = node_id_out(id)?;
        self.select_nodes(&[dto])?;
        Ok(dto)
    }

    /// Text tool: a click creates a frame with placeholder text at the pointer.
    pub(crate) fn text_tool_event(&mut self, ev: &lamina_editor::InputEvent) -> lamina_doc::Result<()> {
        if let lamina_editor::InputEvent::Down { pos, .. } = ev {
            let (w, h) = NEW_FRAME_SIZE;
            self.text_create(None, pos.x, pos.y, w, h, NEW_FRAME_TEXT)
                .map(|_| ())
                .map_err(|e| lamina_doc::CommandError::Invalid(e.message))?;
        }
        Ok(())
    }

    pub fn text_get(&mut self, id: NodeIdDto) -> Result<TextFrameDto> {
        let nid = node_id_in(id);
        let overset = {
            let styles = self.model.model.styles.clone();
            let head = lamina_text::thread::thread_head(&self.doc.graph, nid);
            layout_thread(global_fonts(), &self.doc.graph, head, &styles).is_some_and(|l| l.overset)
        };
        let (node, t) = self.text_node(nid)?;
        let NodeKind::TextFrame { column, thread_next, .. } = &node.kind else {
            return Err(BridgeError::invalid("the node is not a text frame"));
        };
        let u = |b: usize| byte_to_utf16(&t.text, b);
        let span = |r: &lamina_scene::StyleRange| StyleSpanDto { start: u(r.start), end: u(r.end), style: u32_of(r.style.0) };
        let (area, width, height) = match &t.mode {
            TextMode::Area { size } => (true, size.width, size.height),
            _ => (false, 0.0, 0.0),
        };
        let b = &t.base;
        Ok(TextFrameDto {
            id,
            text: t.text.clone(),
            base: CharPatchDto {
                family: Some(b.family.clone()),
                size: Some(b.size),
                tracking: Some(b.tracking),
                baseline_shift: Some(b.baseline_shift),
                fill: Some(b.fill.into()),
                language: b.language.clone(),
                features: Some(b.features.iter().map(|x| FeatureDto { tag: x.tag.clone(), value: x.value }).collect()),
                axes: Some(b.axes.iter().map(|x| FontAxisDto { tag: x.tag.clone(), value: x.value }).collect()),
            },
            runs: t.runs.iter().map(|r| RunDto { start: u(r.start), end: u(r.end), chars: char_patch_out(&r.patch) }).collect(),
            para_styles: t.para_styles.iter().map(span).collect(),
            char_styles: t.char_styles.iter().map(span).collect(),
            object_style: t.object_style.map(|s| u32_of(s.0)),
            notes: t
                .notes
                .iter()
                .map(|n| NoteDto { anchor: u(n.anchor), endnote: n.kind == NoteKind::Endnote, text: n.text.clone() })
                .collect(),
            align: t.paragraph.align.into(),
            leading: t.paragraph.leading,
            hyphenate: t.paragraph.hyphenate,
            space_after: t.paragraph.space_after,
            vertical_align: t.vertical_align.into(),
            columns: column.count,
            gutter: column.gutter,
            area,
            width,
            height,
            thread_next: thread_next.map(node_id_out).transpose()?,
            overset,
            wrap: match node.text_wrap.mode {
                WrapMode::None => WrapModeDto::None,
                WrapMode::BoundingBox => WrapModeDto::BoundingBox,
                WrapMode::Contour => WrapModeDto::Contour,
            },
            wrap_offset: node.text_wrap.offset,
        })
    }

    /// Replaces the UTF-16 range `start..end` of a frame's text.
    pub fn text_edit(&mut self, id: NodeIdDto, start: u32, end: u32, replacement: &str) -> Result<()> {
        let nid = node_id_in(id);
        let text = &self.text_node(nid)?.1.text;
        let (s, e) = (utf16_to_byte(text, start)?, utf16_to_byte(text, end)?);
        self.run_edit(Box::new(EditText::new(nid, s, e, replacement)))
    }

    /// Applies character properties to a range, or to the whole story's base style.
    pub fn text_set_style(&mut self, id: NodeIdDto, range: Option<(u32, u32)>, patch: &CharPatchDto) -> Result<()> {
        let nid = node_id_in(id);
        let r = range_in(&self.text_node(nid)?.1.text, range)?;
        self.run_edit(Box::new(SetTextStyleRun::new(nid, r, char_patch_in(patch)?)))
    }

    pub fn styles_list(&self) -> Vec<TextStyleDto> {
        self.model
            .model
            .styles
            .styles
            .iter()
            .map(|s| TextStyleDto {
                id: u32_of(s.id.0),
                name: s.name.clone(),
                kind: s.kind.into(),
                based_on: s.based_on.map(|b| u32_of(b.0)),
                def: style_def_out(&s.def),
            })
            .collect()
    }

    pub fn style_define(&mut self, name: &str, kind: StyleKindDto, based_on: Option<u32>, def: &StyleDefDto) -> Result<u32> {
        let based = based_on.map(|b| self.style_id_in(b)).transpose()?;
        let cmd = DefineStyle::new(name.trim(), kind.into(), based, style_def_in(def)?);
        let (probe, out) = ModelProbe::new(cmd, DefineStyle::created_id);
        self.run_model_cmd(Box::new(probe))?;
        take(&out).flatten().map(|s| u32_of(s.0)).ok_or_else(|| BridgeError::internal("the style was not created"))
    }

    /// Edits a style. `def` replaces the style's settings. `clear_based_on` removes the parent.
    pub fn style_edit(&mut self, id: u32, name: Option<&str>, based_on: Option<u32>, clear_based_on: bool, def: Option<&StyleDefDto>) -> Result<()> {
        let mut cmd = EditStyle::new(self.style_id_in(id)?);
        cmd.name = name.map(|n| n.trim().to_owned());
        if clear_based_on {
            cmd.based_on = Some(None);
        } else if let Some(b) = based_on {
            cmd.based_on = Some(Some(self.style_id_in(b)?));
        }
        cmd.def = def.map(style_def_in).transpose()?;
        self.run_model_cmd(Box::new(cmd))
    }

    /// Applies a style to a frame: a paragraph style to the paragraphs the range touches, a
    /// character style to the range, an object style to the frame.
    pub fn style_apply(&mut self, frame: NodeIdDto, style: u32, range: Option<(u32, u32)>) -> Result<()> {
        let nid = node_id_in(frame);
        let sid = self.style_id_in(style)?;
        let r = range_in(&self.text_node(nid)?.1.text, range)?;
        self.run_model_cmd(Box::new(ApplyStyle::new(nid, sid, r)))
    }

    /// Links `from` to `to`, or ends the thread after `from` when `to` is `None`.
    pub fn text_thread(&mut self, from: NodeIdDto, to: Option<NodeIdDto>) -> Result<()> {
        self.run_edit(Box::new(ThreadFrames::new(node_id_in(from), to.map(node_id_in))))
    }

    pub fn text_wrap_set(&mut self, id: NodeIdDto, mode: WrapModeDto, offset: f64) -> Result<()> {
        if !offset.is_finite() || offset < 0.0 {
            return Err(BridgeError::invalid("the wrap offset must be finite and not negative"));
        }
        let mode = match mode {
            WrapModeDto::None => WrapMode::None,
            WrapModeDto::BoundingBox => WrapMode::BoundingBox,
            WrapModeDto::Contour => WrapMode::Contour,
        };
        self.run_edit(Box::new(SetTextWrap::new(node_id_in(id), TextWrap { mode, offset })))
    }

    /// Inserts a table of contents frame built from the paragraph styles that have a TOC level.
    pub fn toc_insert(&mut self, head: NodeIdDto, width: f64, height: f64) -> Result<TocResultDto> {
        let head = node_id_in(head);
        let parent = self.doc.graph.get(head).and_then(|n| n.parent).ok_or_else(|| BridgeError::invalid("the story head does not exist"))?;
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let cmd = InsertToc::new(head, parent, index, "Table of Contents", Size::new(width, height));
        let (probe, out) = ModelProbe::new(cmd, |c: &InsertToc| (c.inserted_id(), c.outcome()));
        self.run_model_cmd(Box::new(probe))?;
        let (frame, outcome) = take(&out).ok_or_else(|| BridgeError::internal("the table of contents was not created"))?;
        let frame = frame.ok_or_else(|| BridgeError::internal("the table of contents was not created"))?;
        let (passes, stable) = outcome.unwrap_or((0, false));
        Ok(TocResultDto { frame: node_id_out(frame)?, passes: u32::try_from(passes).unwrap_or(u32::MAX), stable })
    }

    /// Inserts a footnote or endnote at the UTF-16 offset `anchor`.
    pub fn note_insert(&mut self, frame: NodeIdDto, anchor: u32, endnote: bool, text: &str) -> Result<()> {
        let nid = node_id_in(frame);
        let at = utf16_to_byte(&self.text_node(nid)?.1.text, anchor)?;
        let kind = if endnote { NoteKind::Endnote } else { NoteKind::Footnote };
        self.run_edit(Box::new(InsertNote::new(nid, at, kind, text)))
    }

    /// Glyphs of a font family, optionally filtered by name or code point.
    pub fn glyph_list(&self, family: &str, weight: u32, italic: bool, filter: &str, limit: u32) -> Result<GlyphPageDto> {
        let weight = u16::try_from(weight).map_err(|_| BridgeError::invalid("font weight is 1 to 1000"))?;
        let font = global_fonts().resolve(family, weight, italic);
        let needle = filter.trim().to_lowercase();
        let hex = needle.trim_start_matches("u+").trim_start_matches("0x").to_owned();
        let matches = |g: &lamina_text::GlyphEntry| {
            needle.is_empty()
                || g.name.to_lowercase().contains(&needle)
                || g.codepoint.is_some_and(|c| format!("{c:x}") == hex || char::from_u32(c).is_some_and(|ch| needle.chars().eq([ch])))
        };
        let all: Vec<_> = list_glyphs(&font.face).into_iter().filter(matches).collect();
        let total = u32::try_from(all.len()).unwrap_or(u32::MAX);
        let glyphs = all
            .into_iter()
            .take(limit.min(MAX_GLYPHS) as usize)
            .map(|g| GlyphDto {
                glyph_id: u32::from(g.glyph_id),
                name: g.name,
                codepoint: g.codepoint,
                text: g.codepoint.and_then(char::from_u32).map(String::from),
            })
            .collect();
        Ok(GlyphPageDto { family: font.face.family.clone(), substituted: font.substituted, total, glyphs })
    }

    /// Replaces a text frame with vector outlines of its glyphs.
    pub fn text_to_outlines(&mut self, id: NodeIdDto) -> Result<()> {
        let nid = node_id_in(id);
        self.text_node(nid)?;
        self.run_edit(Box::new(ConvertToOutlines::new(nid)))
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn core_with_text(text: &str) -> (AppCore, NodeIdDto) {
        let mut c = AppCore::new();
        let id = c.text_create(None, 10.0, 10.0, 300.0, 100.0, text).unwrap();
        (c, id)
    }

    #[test]
    fn utf16_offsets_convert_both_ways() {
        let t = "a\u{1F600}b";
        assert_eq!(utf16_to_byte(t, 0).unwrap(), 0);
        assert_eq!(utf16_to_byte(t, 1).unwrap(), 1);
        assert_eq!(utf16_to_byte(t, 3).unwrap(), 5);
        assert_eq!(utf16_to_byte(t, 4).unwrap(), 6);
        assert!(utf16_to_byte(t, 2).is_err(), "inside a surrogate pair");
        assert!(utf16_to_byte(t, 5).is_err());
        assert_eq!(byte_to_utf16(t, 5), 3);
    }

    #[test]
    fn create_edit_style_and_undo() {
        let (mut c, id) = core_with_text("Hello world");
        c.text_edit(id, 5, 11, ", Lamina").unwrap();
        assert_eq!(c.text_get(id).unwrap().text, "Hello, Lamina");
        c.text_set_style(id, Some((0, 5)), &CharPatchDto { size: Some(40.0), ..Default::default() }).unwrap();
        let dto = c.text_get(id).unwrap();
        assert_eq!(dto.runs.len(), 1);
        assert_eq!((dto.runs[0].start, dto.runs[0].end), (0, 5));
        c.undo().unwrap();
        assert!(c.text_get(id).unwrap().runs.is_empty());
        c.undo().unwrap();
        assert_eq!(c.text_get(id).unwrap().text, "Hello world");
        assert!(c.text_edit(id, 3, 99, "x").is_err());
    }

    #[test]
    fn style_commands_undo_in_order_with_graph_commands() {
        let (mut c, id) = core_with_text("Title\nBody text");
        let def = StyleDefDto { align: Some(TextAlignDto::Center), toc_level: Some(1), ..Default::default() };
        let style = c.style_define("Heading", StyleKindDto::Paragraph, None, &def).unwrap();
        assert_eq!(c.styles_list().len(), 1);
        c.style_apply(id, style, Some((0, 0))).unwrap();
        assert_eq!(c.text_get(id).unwrap().para_styles.len(), 1);
        c.text_edit(id, 0, 0, "A").unwrap();
        // Undo walks back through the graph edit, the model apply and the model define.
        c.undo().unwrap();
        assert_eq!(c.text_get(id).unwrap().text, "Title\nBody text");
        c.undo().unwrap();
        assert!(c.text_get(id).unwrap().para_styles.is_empty());
        c.undo().unwrap();
        assert!(c.styles_list().is_empty());
        // Redo returns in the same order.
        c.redo().unwrap();
        assert_eq!(c.styles_list().len(), 1);
        c.redo().unwrap();
        assert_eq!(c.text_get(id).unwrap().para_styles.len(), 1);
        c.redo().unwrap();
        assert!(c.text_get(id).unwrap().text.starts_with('A'));
        assert!(!c.history().can_redo);
        // A style edit reaches every use at once, and a bad parent is rejected.
        c.style_edit(style, Some("H1"), None, false, None).unwrap();
        assert_eq!(c.styles_list()[0].name, "H1");
        assert!(c.style_edit(style, None, Some(style), false, None).is_err());
    }

    #[test]
    fn styles_survive_save_and_open() {
        let dir = std::env::temp_dir().join(format!("lamina-text-styles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.lamina").to_string_lossy().into_owned();
        let (mut c, _) = core_with_text("Hi");
        let def = StyleDefDto { hyphenate: Some(true), ..Default::default() };
        c.style_define("Body", StyleKindDto::Paragraph, None, &def).unwrap();
        c.save_document(Some(&path)).unwrap();
        let mut d = AppCore::new();
        d.open_document(&path).unwrap();
        let styles = d.styles_list();
        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0].def.hyphenate, Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thread_wrap_notes_toc_and_glyphs() {
        let (mut c, a) = core_with_text("one two three");
        let b = c.text_create(None, 10.0, 200.0, 300.0, 100.0, "").unwrap();
        c.text_thread(a, Some(b)).unwrap();
        assert_eq!(c.text_get(a).unwrap().thread_next, Some(b));
        c.text_thread(a, None).unwrap();
        assert_eq!(c.text_get(a).unwrap().thread_next, None);
        c.text_wrap_set(b, WrapModeDto::BoundingBox, 6.0).unwrap();
        assert_eq!(c.text_get(b).unwrap().wrap, WrapModeDto::BoundingBox);
        assert!(c.text_wrap_set(b, WrapModeDto::None, f64::NAN).is_err());
        c.note_insert(a, 3, false, "A note").unwrap();
        assert_eq!(c.text_get(a).unwrap().notes.len(), 1);
        let toc = c.toc_insert(a, 200.0, 100.0).unwrap();
        assert!(toc.passes >= 1);
        let glyphs = c.glyph_list("Noto Sans", 400, false, "A", 50).unwrap();
        assert!(glyphs.total > 0 && glyphs.glyphs.len() <= 50);
        assert!(c.glyph_list("Noto Sans", 400, false, "", 5).unwrap().glyphs.len() == 5);
        c.text_to_outlines(b).unwrap();
        assert!(c.text_get(b).is_err(), "the frame became a group of outlines");
    }

    #[test]
    fn text_tool_click_creates_a_selected_frame() {
        let mut c = AppCore::new();
        c.set_tool(crate::dto::ToolDto::Text).unwrap();
        let depth = c.doc.history.done().len();
        let m = crate::dto::ModifiersDto::default();
        c.input_event(&crate::dto::InputEventDto::Down { x: 40.0, y: 40.0, mods: m }).unwrap();
        assert_eq!(c.doc.history.done().len(), depth + 1);
        c.input_event(&crate::dto::InputEventDto::Up { x: 40.0, y: 40.0, mods: m }).unwrap();
        assert_eq!(c.doc.history.done().len(), depth + 1);
    }
}
