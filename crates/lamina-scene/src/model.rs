//! Document-level entities: first-class tables with stable ids that sit next to the scene graph.
//!
//! Entities refer to nodes by [`NodeId`] only.

use serde::{Deserialize, Serialize};

use crate::proto::{Action, Expr, ProtoValue, Transition, Trigger};
use crate::types::{entity_id, BlobRef, ModeId, SymbolId, TokenCollectionId, TokenId};
use crate::width_profile::{SavedWidthProfile, WidthProfileId};
use crate::{NodeId, Rgba, SceneGraph};

entity_id!(
    /// Identifies a swatch.
    SwatchId
);
entity_id!(
    /// Identifies a text/object style.
    StyleId
);
entity_id!(
    /// Identifies an interaction.
    InteractionId
);
entity_id!(
    /// Identifies a prototype flow.
    FlowId
);
entity_id!(
    /// Identifies a prototype variable.
    VariableId
);
entity_id!(
    /// Identifies a comment thread.
    CommentId
);
entity_id!(
    /// Identifies a guide.
    GuideId
);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetMeta {
    pub blob: BlobRef,
    /// Path of a linked (external) file, if the asset is linked rather than embedded.
    pub link_path: Option<String>,
    pub hash: String,
}

/// Linked and embedded assets keyed by blob reference.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssetTable {
    pub assets: Vec<AssetMeta>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swatch {
    pub id: SwatchId,
    pub name: String,
    pub color: Rgba,
    pub global: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SymbolDef {
    pub id: SymbolId,
    pub name: String,
    /// Root node of the symbol's master content.
    pub root: Option<NodeId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TokenValue {
    Color(Rgba),
    Number(f64),
    Text(String),
    /// Alias to another token (cycles are rejected by the editing commands).
    Alias(TokenId),
    // Variants below were added for W3C DTCG 2025.10 (Req 44). They come last so the indices
    // of the variants above do not change in stored files.
    /// `{group.token}` alias by dotted path (stored without the braces).
    AliasPath(String),
    Dimension { value: f64, unit: DimensionUnit },
    FontFamily(Vec<String>),
    FontWeight(f64),
    /// Control points `x1, y1, x2, y2`.
    CubicBezier([f64; 4]),
    /// Duration in milliseconds.
    Duration(f64),
    Typography(Box<TypographyValue>),
    Shadow(Vec<ShadowValue>),
    Border(Box<BorderValue>),
    Gradient(Vec<TokenGradientStop>),
    StrokeStyle(StrokeStyleValue),
    Transition(Box<TransitionValue>),
}

/// The DTCG `$type` of a token value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TokenType {
    Color,
    Dimension,
    FontFamily,
    FontWeight,
    CubicBezier,
    Number,
    Duration,
    Typography,
    Shadow,
    Border,
    Gradient,
    StrokeStyle,
    Transition,
}

impl TokenType {
    /// The `$type` string used in DTCG JSON.
    pub fn dtcg_name(self) -> &'static str {
        match self {
            TokenType::Color => "color",
            TokenType::Dimension => "dimension",
            TokenType::FontFamily => "fontFamily",
            TokenType::FontWeight => "fontWeight",
            TokenType::CubicBezier => "cubicBezier",
            TokenType::Number => "number",
            TokenType::Duration => "duration",
            TokenType::Typography => "typography",
            TokenType::Shadow => "shadow",
            TokenType::Border => "border",
            TokenType::Gradient => "gradient",
            TokenType::StrokeStyle => "strokeStyle",
            TokenType::Transition => "transition",
        }
    }
}

impl TokenValue {
    /// The `$type` of a literal value. Aliases and free text have none until resolved.
    pub fn token_type(&self) -> Option<TokenType> {
        Some(match self {
            TokenValue::Color(_) => TokenType::Color,
            TokenValue::Number(_) => TokenType::Number,
            TokenValue::Dimension { .. } => TokenType::Dimension,
            TokenValue::FontFamily(_) => TokenType::FontFamily,
            TokenValue::FontWeight(_) => TokenType::FontWeight,
            TokenValue::CubicBezier(_) => TokenType::CubicBezier,
            TokenValue::Duration(_) => TokenType::Duration,
            TokenValue::Typography(_) => TokenType::Typography,
            TokenValue::Shadow(_) => TokenType::Shadow,
            TokenValue::Border(_) => TokenType::Border,
            TokenValue::Gradient(_) => TokenType::Gradient,
            TokenValue::StrokeStyle(_) => TokenType::StrokeStyle,
            TokenValue::Transition(_) => TokenType::Transition,
            TokenValue::Text(_) | TokenValue::Alias(_) | TokenValue::AliasPath(_) => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DimensionUnit {
    Px,
    Rem,
}

/// Composite parts are token values themselves, so any of them may be an alias.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TypographyValue {
    pub font_family: TokenValue,
    pub font_size: TokenValue,
    pub font_weight: TokenValue,
    pub letter_spacing: TokenValue,
    pub line_height: TokenValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadowValue {
    pub color: TokenValue,
    pub offset_x: TokenValue,
    pub offset_y: TokenValue,
    pub blur: TokenValue,
    pub spread: TokenValue,
    pub inset: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BorderValue {
    pub color: TokenValue,
    pub width: TokenValue,
    pub style: TokenValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenGradientStop {
    pub color: TokenValue,
    /// A `number` token value in `0..=1`.
    pub position: TokenValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StrokeStyleValue {
    /// `solid`, `dashed`, `dotted`, `double`, `groove`, `ridge`, `outset` or `inset`.
    Keyword(String),
    Custom { dash_array: Vec<TokenValue>, line_cap: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransitionValue {
    pub duration: TokenValue,
    pub delay: TokenValue,
    pub timing_function: TokenValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Token {
    pub id: TokenId,
    /// Dotted path from the collection root, e.g. `color.brand.primary`. The part before the
    /// last dot is the group path.
    pub name: String,
    /// One value per mode, in the order of `TokenCollection::modes`.
    pub values: Vec<(ModeId, TokenValue)>,
    #[serde(default)]
    pub description: Option<String>,
    /// `$extensions` as `(key, JSON text)` pairs.
    #[serde(default)]
    pub extensions: Vec<(String, String)>,
}

impl Token {
    pub fn new(id: TokenId, name: impl Into<String>, values: Vec<(ModeId, TokenValue)>) -> Self {
        Self { id, name: name.into(), values, description: None, extensions: Vec::new() }
    }
}

/// A token group that may inherit the tokens of another group (`$extends`). Groups without
/// an entry here still exist implicitly through the dotted names of their tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenGroup {
    pub path: String,
    /// Dotted path of the group this one extends. Own tokens override inherited ones.
    pub extends: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenCollection {
    pub id: TokenCollectionId,
    pub name: String,
    /// Modes such as Light, Dark and High-Contrast. The first one is the default.
    pub modes: Vec<(ModeId, String)>,
    pub tokens: Vec<Token>,
    #[serde(default)]
    pub groups: Vec<TokenGroup>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StyleKind {
    Paragraph,
    Character,
    Object,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Style {
    pub id: StyleId,
    pub name: String,
    pub kind: StyleKind,
    /// Parent style this one is based on.
    pub based_on: Option<StyleId>,
    /// The properties the style sets (Req 37).
    #[serde(default)]
    pub def: crate::StyleDef,
}

/// Paragraph, character and object styles in one table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StyleTable {
    pub styles: Vec<Style>,
}

/// One prototype interaction (Req 46). It fires when `trigger` happens on `source`, every
/// condition is true, and then runs `actions` in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Interaction {
    pub id: InteractionId,
    pub source: NodeId,
    pub trigger: Trigger,
    /// All must evaluate to `true`. Empty means always.
    #[serde(default)]
    pub conditions: Vec<Expr>,
    #[serde(default)]
    pub actions: Vec<Action>,
    #[serde(default)]
    pub transition: Transition,
}

/// A named starting point for a prototype.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub id: FlowId,
    pub name: String,
    pub start: Option<NodeId>,
}

/// A typed prototype variable with its starting value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProtoVariable {
    pub id: VariableId,
    pub name: String,
    pub initial: ProtoValue,
}
/// One message of a comment thread. The first message starts the thread, the rest are replies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentMessage {
    pub author: String,
    pub text: String,
    /// Seconds since the Unix epoch, supplied by the caller so commands stay deterministic.
    #[serde(default)]
    pub timestamp: u64,
}

impl CommentMessage {
    /// Names tagged with `@` in the text, in order of appearance, without the `@` and without
    /// duplicates. A tag starts at an `@` that follows whitespace or the start of the text and
    /// runs over letters, digits, `_`, `-` and `.` (a trailing `.` is not part of the name).
    pub fn mentions(&self) -> Vec<String> {
        parse_mentions(&self.text)
    }
}

/// Parses `@name` tags out of comment text. See [`CommentMessage::mentions`].
pub fn parse_mentions(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut prev: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '@' && prev.is_none_or(char::is_whitespace) {
            let start = i + 1;
            let mut end = start;
            while let Some(&(j, d)) = chars.peek() {
                if d.is_alphanumeric() || matches!(d, '_' | '-' | '.') {
                    end = j + d.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let name = text[start..end].trim_end_matches('.');
            if !name.is_empty() && !out.iter().any(|m| m == name) {
                out.push(name.to_string());
            }
            prev = text[..end].chars().next_back();
            continue;
        }
        prev = Some(c);
    }
    out
}

/// A review comment pin with its thread (Req 50).
///
/// Anchored to a node, `(x, y)` is an offset in the node's local space. Without an anchor it is
/// a canvas point. Deleting the anchor node orphans the thread: `anchor` is cleared,
/// `orphaned` is set and `last_world` keeps where the pin last was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentThread {
    pub id: CommentId,
    /// Node the pin is anchored to, if any.
    pub anchor: Option<NodeId>,
    pub x: f64,
    pub y: f64,
    /// Resolved status. `false` is Open.
    pub resolved: bool,
    pub messages: Vec<CommentMessage>,
    /// The anchor node was deleted.
    #[serde(default)]
    pub orphaned: bool,
    /// World position of the pin when it was orphaned.
    #[serde(default)]
    pub last_world: Option<[f64; 2]>,
}

impl CommentThread {
    /// World position of the pin: through the anchor node's transform when it exists, else the
    /// kept last position, else the canvas point.
    pub fn world_position(&self, g: &SceneGraph) -> [f64; 2] {
        match self.anchor.filter(|n| g.contains(*n)) {
            Some(n) => {
                let p = g.world_transform(n) * kurbo::Point::new(self.x, self.y);
                [p.x, p.y]
            }
            None => self.last_world.unwrap_or([self.x, self.y]),
        }
    }

    /// Every distinct `@` tag across the thread, in order.
    pub fn mentions(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in &self.messages {
            for t in m.mentions() {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GuideAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub id: GuideId,
    pub axis: GuideAxis,
    pub position: f64,
    /// Scoped to one node (page/artboard); `None` is document-wide.
    pub scope: Option<NodeId>,
}

/// Margins, columns, baseline grid and perspective planes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GridSettings {
    pub margins: [f64; 4],
    pub columns: u32,
    pub gutter: f64,
    pub baseline: Option<f64>,
    pub perspective_planes: Vec<[(f64, f64); 4]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderingIntent {
    #[default]
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorSettings {
    /// sRGB, Display P3 or CMYK.
    /// `sRGB`, `Display P3` or `CMYK`.
    pub working_space: String,
    /// Soft-proof profile: None for no proof, uiltin:srgb, uiltin:display-p3,
    /// uiltin:generic-cmyk, or the path of an ICC file.
    /// Soft-proof profile: `None` for no proof, `builtin:srgb`, `builtin:display-p3`,
    /// `builtin:generic-cmyk`, or the path of an ICC file.
    pub proof_profile: Option<String>,
    pub intent: RenderingIntent,
    /// Black point compensation for conversions and proofs. Added later, so older files lack it.
    #[serde(default)]
    pub black_point_compensation: bool,
}

impl Default for ColorSettings {
    fn default() -> Self {
        Self { working_space: "sRGB".into(), proof_profile: None, intent: RenderingIntent::default(), black_point_compensation: false }
    }
}

/// Per-document preferences (scratch path and quota are app-level and not stored here).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocPrefs {
    pub units: String,
}

/// A named frame width (Req 42).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Breakpoint {
    pub name: String,
    /// Width in px.
    pub width: f64,
}

/// The document's breakpoints, in the order they are shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Breakpoints {
    pub list: Vec<Breakpoint>,
}

impl Default for Breakpoints {
    /// 360, 390, 768, 1280 and 1440 px.
    fn default() -> Self {
        let named = [("Small phone", 360.0), ("Phone", 390.0), ("Tablet", 768.0), ("Desktop", 1280.0), ("Wide desktop", 1440.0)];
        Self { list: named.into_iter().map(|(n, w)| Breakpoint { name: n.into(), width: w }).collect() }
    }
}

impl Breakpoints {
    pub fn get(&self, name: &str) -> Option<&Breakpoint> {
        self.list.iter().find(|b| b.name == name)
    }
}

/// The scene graph plus the document-level entity tables.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentModel {
    pub graph: SceneGraph,
    pub assets: AssetTable,
    pub swatches: Vec<Swatch>,
    pub symbols: Vec<SymbolDef>,
    pub token_collections: Vec<TokenCollection>,
    pub styles: StyleTable,
    pub interactions: Vec<Interaction>,
    pub flows: Vec<Flow>,
    pub variables: Vec<ProtoVariable>,
    pub comments: Vec<CommentThread>,
    /// Spec pins for Inspect Mode (Req 54.6).
    pub annotations: Vec<crate::Annotation>,
    pub guides: Vec<Guide>,
    /// Saved variable-width profiles (Req 13.4).
    pub width_profiles: Vec<SavedWidthProfile>,
    pub grids: GridSettings,
    pub color: ColorSettings,
    pub prefs: DocPrefs,
    /// Named breakpoints (Req 42).
    pub breakpoints: Breakpoints,
    /// Asset slices for digital export (Req 56).
    pub slices: Vec<crate::Slice>,
    next_entity_id: u64,
}

impl Default for DocumentModel {
    fn default() -> Self {
        Self::new()
    }
}

impl DocumentModel {
    pub fn new() -> Self {
        Self {
            graph: SceneGraph::new(),
            assets: AssetTable::default(),
            swatches: Vec::new(),
            symbols: Vec::new(),
            token_collections: Vec::new(),
            styles: StyleTable::default(),
            interactions: Vec::new(),
            flows: Vec::new(),
            variables: Vec::new(),
            comments: Vec::new(),
            annotations: Vec::new(),
            guides: Vec::new(),
            width_profiles: Vec::new(),
            grids: GridSettings::default(),
            color: ColorSettings::default(),
            prefs: DocPrefs::default(),
            breakpoints: Breakpoints::default(),
            slices: Vec::new(),
            next_entity_id: 1,
        }
    }

    /// Allocate a fresh entity id value; ids are never reused within a model.
    pub fn alloc_entity_id(&mut self) -> u64 {
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        id
    }

    /// Next id [`alloc_entity_id`](Self::alloc_entity_id) would return (for persistence).
    pub fn next_entity_id(&self) -> u64 {
        self.next_entity_id
    }

    /// Restore the allocator when opening a stored model. Raised to at least one above every
    /// existing entity id so ids stay unique.
    pub fn set_next_entity_id(&mut self, next: u64) {
        self.next_entity_id = next.max(self.max_entity_id() + 1);
    }

    fn max_entity_id(&self) -> u64 {
        let ids = self
            .swatches
            .iter()
            .map(|e| e.id.0)
            .chain(self.symbols.iter().map(|e| e.id.0))
            .chain(self.token_collections.iter().flat_map(|c| {
                std::iter::once(c.id.0)
                    .chain(c.modes.iter().map(|m| m.0 .0))
                    .chain(c.tokens.iter().map(|t| t.id.0))
            }))
            .chain(self.styles.styles.iter().map(|e| e.id.0))
            .chain(self.interactions.iter().map(|e| e.id.0))
            .chain(self.flows.iter().map(|e| e.id.0))
            .chain(self.variables.iter().map(|e| e.id.0))
            .chain(self.comments.iter().map(|e| e.id.0))
            .chain(self.annotations.iter().map(|e| e.id.0))
            .chain(self.guides.iter().map(|e| e.id.0))
            .chain(self.width_profiles.iter().map(|e| e.id.0))
            .chain(self.slices.iter().map(|e| e.id.0));
        ids.max().unwrap_or(0)
    }

    pub fn add_swatch(&mut self, name: impl Into<String>, color: Rgba) -> SwatchId {
        let id = SwatchId(self.alloc_entity_id());
        self.swatches.push(Swatch { id, name: name.into(), color, global: false });
        id
    }

    pub fn add_symbol(&mut self, name: impl Into<String>, root: Option<NodeId>) -> SymbolId {
        let id = SymbolId(self.alloc_entity_id());
        self.symbols.push(SymbolDef { id, name: name.into(), root });
        id
    }

    /// Saves a width profile to the library so other paths can use it (Req 13.4).
    pub fn save_width_profile(&mut self, name: impl Into<String>, profile: lamina_geom::width::WidthProfile) -> WidthProfileId {
        let id = WidthProfileId(self.alloc_entity_id());
        self.width_profiles.push(SavedWidthProfile { id, name: name.into(), profile });
        id
    }

    pub fn width_profile(&self, id: WidthProfileId) -> Option<&lamina_geom::width::WidthProfile> {
        self.width_profiles.iter().find(|p| p.id == id).map(|p| &p.profile)
    }

    pub fn add_guide(&mut self, axis: GuideAxis, position: f64, scope: Option<NodeId>) -> GuideId {
        let id = GuideId(self.alloc_entity_id());
        self.guides.push(Guide { id, axis, position, scope });
        id
    }

    pub fn add_token_collection(&mut self, name: impl Into<String>) -> TokenCollectionId {
        let id = TokenCollectionId(self.alloc_entity_id());
        self.token_collections.push(TokenCollection { id, name: name.into(), modes: Vec::new(), tokens: Vec::new(), groups: Vec::new() });
        id
    }

    pub fn add_interaction(&mut self, source: NodeId, trigger: Trigger, action: Action) -> InteractionId {
        let id = InteractionId(self.alloc_entity_id());
        self.interactions.push(Interaction { id, source, trigger, conditions: Vec::new(), actions: vec![action], transition: Transition::default() });
        id
    }
}
