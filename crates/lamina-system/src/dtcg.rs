//! DTCG 2025.10 `.tokens.json` import and export (Req 45.1, 45.2, 45.4, 45.5).
//!
//! # Supported input
//! Nested groups, `$type` inherited from the nearest group, `$value`, `$description`,
//! `$extensions`, group `$extends`, `{group.token}` aliases (also inside composite values) and
//! the composite types typography, shadow, border, gradient, strokeStyle and transition.
//! Colors are `{ "colorSpace": "srgb", "components": [r, g, b], "alpha": a }` or a `#hex`
//! string. Dimensions are `{ "value": n, "unit": "px" | "rem" }` (a string such as `16px` is
//! accepted too). Durations are `{ "value": n, "unit": "ms" | "s" }` and are stored in ms.
//!
//! # Lamina extensions
//! Everything the DTCG format has no place for lives under `$extensions` keys that start with
//! `lamina.`. Import reads them when present and export always writes them.
//!
//! * Root `$extensions["lamina.modes"]`: array of mode names, or `{ "id": n, "name": "Dark" }`
//!   objects. The first entry is the default mode and is the one `$value` holds. Without this
//!   key the collection gets one mode named `Light`.
//! * Token `$extensions["lamina.modes"]`: object from a non-default mode name to the token's
//!   value in that mode (same shape as `$value`).
//! * Token `$extensions["lamina.id"]`: the numeric token id.
//! * Root `$extensions["lamina.collection"]`: `{ "id", "name", "order", "groupOrder" }`. The
//!   two lists hold token names and declared group paths in collection order, so the import
//!   restores the exact order. Without them the document order is used.
//!
//! All other token `$extensions` keys are kept verbatim in `Token::extensions`. Group
//! `$extensions` and `$deprecated` are accepted and dropped.
//!
//! # Round trip
//! `import_dtcg(&export_dtcg(c))` equals `c` for collections where every token has a value in
//! the default (first) mode, no alias is a `TokenValue::Alias(TokenId)` (export writes it as a
//! `{path}` reference, so it returns as `TokenValue::AliasPath`), and token names are non-empty
//! dotted paths without braces.

use std::collections::BTreeSet;
use std::fmt;

use lamina_scene::{
    BorderValue, DimensionUnit, ModeId, Rgba, ShadowValue, StrokeStyleValue, Token, TokenCollection, TokenCollectionId,
    TokenGradientStop, TokenId, TokenType, TokenValue, TransitionValue, TypographyValue,
};

pub use lamina_scene::TokenGroup;

use crate::json::{self, line_col, Node, Val};
use crate::modes::LIGHT;
use crate::tokens::{alias_path, lookup};

/// Why a DTCG file was rejected, and where the first error is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DtcgError {
    /// JSON path of the offending value, such as `$.color.brand.$value.components[1]`.
    pub path: String,
    /// 1-based line.
    pub line: usize,
    /// 1-based column, counted in characters.
    pub column: usize,
    pub message: String,
}

impl fmt::Display for DtcgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (line {}, column {}): {}", self.path, self.line, self.column, self.message)
    }
}

impl std::error::Error for DtcgError {}

const ALL_TYPES: [TokenType; 13] = [
    TokenType::Color,
    TokenType::Dimension,
    TokenType::FontFamily,
    TokenType::FontWeight,
    TokenType::CubicBezier,
    TokenType::Number,
    TokenType::Duration,
    TokenType::Typography,
    TokenType::Shadow,
    TokenType::Border,
    TokenType::Gradient,
    TokenType::StrokeStyle,
    TokenType::Transition,
];

const K_MODES: &str = "lamina.modes";
const K_ID: &str = "lamina.id";
const K_COLLECTION: &str = "lamina.collection";

type Res<T> = Result<T, DtcgError>;

// ---------------------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------------------

/// Parses a DTCG `.tokens.json` document into a token collection.
pub fn import_dtcg(json: &str) -> Result<TokenCollection, DtcgError> {
    let root = match json::parse(json) {
        Ok(r) => r,
        Err(e) => {
            let (line, column) = line_col(json, e.offset);
            return Err(DtcgError { path: e.path, line, column, message: e.message });
        }
    };
    let mut imp = Importer { src: json, modes: Vec::new(), tokens: Vec::new(), groups: Vec::new(), refs: Vec::new() };
    imp.run(&root)
}

struct Importer<'a> {
    src: &'a str,
    modes: Vec<(ModeId, String)>,
    tokens: Vec<(Token, Option<u64>)>,
    groups: Vec<TokenGroup>,
    /// Alias targets with the path and offset of the reference, checked once all tokens exist.
    refs: Vec<(String, String, usize)>,
}

impl Importer<'_> {
    fn err(&self, path: &str, pos: usize, message: impl Into<String>) -> DtcgError {
        let (line, column) = line_col(self.src, pos);
        DtcgError { path: path.to_string(), line, column, message: message.into() }
    }

    fn str<'n>(&self, path: &str, n: &'n Node) -> Res<&'n str> {
        match &n.val {
            Val::Str(s) => Ok(s),
            _ => Err(self.err(path, n.pos, "expected a string")),
        }
    }

    fn f64(&self, path: &str, n: &Node) -> Res<f64> {
        match &n.val {
            Val::Num(t) => match t.parse::<f64>() {
                Ok(v) if v.is_finite() => Ok(v),
                _ => Err(self.err(path, n.pos, "number is out of range")),
            },
            _ => Err(self.err(path, n.pos, "expected a number")),
        }
    }

    fn uint(&self, path: &str, n: &Node) -> Res<u64> {
        match &n.val {
            Val::Num(t) => t.parse::<u64>().map_err(|_| self.err(path, n.pos, "expected a non-negative integer")),
            _ => Err(self.err(path, n.pos, "expected a non-negative integer")),
        }
    }

    fn arr<'n>(&self, path: &str, n: &'n Node) -> Res<&'n [Node]> {
        match &n.val {
            Val::Arr(a) => Ok(a),
            _ => Err(self.err(path, n.pos, "expected an array")),
        }
    }

    fn obj<'n>(&self, path: &str, n: &'n Node) -> Res<&'n [(String, Node)]> {
        match &n.val {
            Val::Obj(e) => Ok(e),
            _ => Err(self.err(path, n.pos, "expected an object")),
        }
    }

    fn type_of(&self, path: &str, n: &Node) -> Res<TokenType> {
        let s = self.str(path, n)?;
        ALL_TYPES
            .iter()
            .copied()
            .find(|t| t.dtcg_name() == s)
            .ok_or_else(|| self.err(path, n.pos, format!("unknown $type \"{s}\"")))
    }

    fn run(&mut self, root: &Node) -> Res<TokenCollection> {
        self.obj("$", root).map_err(|_| self.err("$", root.pos, "the document must be a JSON object"))?;
        let meta = self.root_meta(root)?;
        self.walk_group(root, "$", &[], None)?;

        // Token ids: explicit ones are kept, the rest count up from the highest.
        let mut used = BTreeSet::new();
        for (t, id) in &self.tokens {
            if let Some(id) = id {
                if !used.insert(*id) {
                    return Err(self.err("$", 0, format!("duplicate token id {id} on {}", t.name)));
                }
            }
        }
        let mut next = used.iter().next_back().map_or(1, |m| m + 1);
        let mut tokens: Vec<Token> = Vec::new();
        for (mut t, id) in std::mem::take(&mut self.tokens) {
            t.id = TokenId(id.unwrap_or_else(|| {
                next += 1;
                next - 1
            }));
            tokens.push(t);
        }
        let mut groups = std::mem::take(&mut self.groups);
        reorder(&mut tokens, &meta.order, |t| t.name.as_str());
        reorder(&mut groups, &meta.group_order, |g| g.path.as_str());

        let collection = TokenCollection {
            id: TokenCollectionId(meta.id.unwrap_or(1)),
            name: meta.name.unwrap_or_else(|| "Tokens".to_string()),
            modes: self.modes.clone(),
            tokens,
            groups,
        };
        for (target, path, pos) in &self.refs {
            if lookup(&collection, target).is_none() {
                return Err(self.err(path, *pos, format!("alias target {{{target}}} does not exist")));
            }
        }
        Ok(collection)
    }

    fn root_meta(&mut self, root: &Node) -> Res<Meta> {
        let mut meta = Meta::default();
        let mut mode_defs: Option<(&Node, &[Node])> = None;
        if let Some(ext) = root.get("$extensions") {
            let entries = self.obj("$.$extensions", ext)?;
            for (k, v) in entries {
                let p = format!("$.$extensions.{k}");
                match k.as_str() {
                    K_MODES => mode_defs = Some((v, self.arr(&p, v)?)),
                    K_COLLECTION => {
                        for (ck, cv) in self.obj(&p, v)? {
                            let cp = format!("{p}.{ck}");
                            match ck.as_str() {
                                "id" => meta.id = Some(self.uint(&cp, cv)?),
                                "name" => meta.name = Some(self.str(&cp, cv)?.to_string()),
                                "order" => meta.order = self.string_list(&cp, cv)?,
                                "groupOrder" => meta.group_order = self.string_list(&cp, cv)?,
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Modes.
        let mut explicit: Vec<Option<u64>> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        if let Some((_, items)) = mode_defs {
            for (i, m) in items.iter().enumerate() {
                let p = format!("$.$extensions.{K_MODES}[{i}]");
                let (id, name) = match &m.val {
                    Val::Str(s) => (None, s.clone()),
                    Val::Obj(_) => {
                        let name = m.get("name").ok_or_else(|| self.err(&p, m.pos, "mode needs a \"name\""))?;
                        let id = match m.get("id") {
                            Some(n) => Some(self.uint(&format!("{p}.id"), n)?),
                            None => None,
                        };
                        (id, self.str(&format!("{p}.name"), name)?.to_string())
                    }
                    _ => return Err(self.err(&p, m.pos, "expected a mode name or a { id, name } object")),
                };
                if name.is_empty() || names.contains(&name) {
                    return Err(self.err(&p, m.pos, "mode names must be non-empty and unique"));
                }
                names.push(name);
                explicit.push(id);
            }
        }
        if names.is_empty() {
            names.push(LIGHT.to_string());
            explicit.push(None);
        }
        let mut used = BTreeSet::new();
        for id in explicit.iter().flatten() {
            if !used.insert(*id) {
                let pos = mode_defs.map_or(0, |(n, _)| n.pos);
                return Err(self.err(&format!("$.$extensions.{K_MODES}"), pos, format!("duplicate mode id {id}")));
            }
        }
        let mut next = used.iter().next_back().map_or(1, |m| m + 1);
        for (name, id) in names.into_iter().zip(explicit) {
            let id = id.unwrap_or_else(|| {
                next += 1;
                next - 1
            });
            self.modes.push((ModeId(id), name));
        }
        Ok(meta)
    }

    fn string_list(&self, path: &str, n: &Node) -> Res<Vec<String>> {
        let items = self.arr(path, n)?;
        items
            .iter()
            .enumerate()
            .map(|(i, x)| self.str(&format!("{path}[{i}]"), x).map(str::to_string))
            .collect()
    }

    fn walk_group(&mut self, node: &Node, path: &str, segs: &[String], inherited: Option<TokenType>) -> Res<()> {
        let Val::Obj(entries) = &node.val else {
            return Err(self.err(path, node.pos, "expected an object"));
        };
        let mut ty = inherited;
        if let Some(t) = node.get("$type") {
            ty = Some(self.type_of(&format!("{path}.$type"), t)?);
        }
        let description = match node.get("$description") {
            Some(d) => Some(self.str(&format!("{path}.$description"), d)?.to_string()),
            None => None,
        };
        let extends = match node.get("$extends") {
            Some(e) => {
                let p = format!("{path}.$extends");
                let s = alias_path(self.str(&p, e)?).to_string();
                if s.is_empty() {
                    return Err(self.err(&p, e.pos, "empty $extends reference"));
                }
                Some(s)
            }
            None => None,
        };
        if let Some(e) = node.get("$extensions") {
            self.obj(&format!("{path}.$extensions"), e)?;
        }
        if !segs.is_empty() && (description.is_some() || extends.is_some()) {
            self.groups.push(TokenGroup { path: segs.join("."), extends, description });
        }
        for (key, child) in entries {
            if key.starts_with('$') {
                continue;
            }
            let child_path = format!("{path}.{key}");
            if key.is_empty() || key.contains(['.', '{', '}']) {
                return Err(self.err(&child_path, child.pos, "names must not be empty or contain '.', '{' or '}'"));
            }
            if !matches!(child.val, Val::Obj(_)) {
                return Err(self.err(&child_path, child.pos, "expected a token or group object"));
            }
            let mut child_segs = segs.to_vec();
            child_segs.push(key.clone());
            if child.get("$value").is_some() {
                self.token(child, &child_path, &child_segs, ty)?;
            } else {
                self.walk_group(child, &child_path, &child_segs, ty)?;
            }
        }
        Ok(())
    }

    fn token(&mut self, node: &Node, path: &str, segs: &[String], inherited: Option<TokenType>) -> Res<()> {
        let mut ty = inherited;
        if let Some(t) = node.get("$type") {
            ty = Some(self.type_of(&format!("{path}.$type"), t)?);
        }
        let description = match node.get("$description") {
            Some(d) => Some(self.str(&format!("{path}.$description"), d)?.to_string()),
            None => None,
        };
        let mut id = None;
        let mut extensions = Vec::new();
        let mut mode_values: Option<(&Node, &[(String, Node)])> = None;
        if let Some(ext) = node.get("$extensions") {
            let p = format!("{path}.$extensions");
            for (k, v) in self.obj(&p, ext)? {
                let kp = format!("{p}.{k}");
                match k.as_str() {
                    K_ID => id = Some(self.uint(&kp, v)?),
                    K_MODES => mode_values = Some((v, self.obj(&kp, v)?)),
                    _ => extensions.push((k.clone(), json::write_compact(v))),
                }
            }
        }
        let value_node = node.get("$value").ok_or_else(|| self.err(path, node.pos, "missing $value"))?;
        let default = self.value(value_node, ty, &format!("{path}.$value"))?;
        let mut values = vec![(self.modes[0].0, default)];
        if let Some((_, entries)) = mode_values {
            for (name, v) in entries {
                let p = format!("{path}.$extensions.{K_MODES}.{name}");
                let Some(idx) = self.modes.iter().position(|(_, n)| n == name) else {
                    return Err(self.err(&p, v.pos, format!("unknown mode \"{name}\"")));
                };
                if idx == 0 {
                    return Err(self.err(&p, v.pos, "the default mode is written in $value"));
                }
                let parsed = self.value(v, ty, &p)?;
                values.push((self.modes[idx].0, parsed));
            }
            let order: Vec<ModeId> = self.modes.iter().map(|(m, _)| *m).collect();
            values.sort_by_key(|(m, _)| order.iter().position(|x| x == m));
        }
        let mut token = Token::new(TokenId(0), segs.join("."), values);
        token.description = description;
        token.extensions = extensions;
        self.tokens.push((token, id));
        Ok(())
    }

    // -- values --------------------------------------------------------------------------

    fn value(&mut self, n: &Node, ty: Option<TokenType>, path: &str) -> Res<TokenValue> {
        if let Val::Str(s) = &n.val {
            let t = s.trim();
            if t.len() >= 2 && t.starts_with('{') && t.ends_with('}') {
                let target = alias_path(t);
                if target.is_empty() {
                    return Err(self.err(path, n.pos, "empty alias reference"));
                }
                self.refs.push((target.to_string(), path.to_string(), n.pos));
                return Ok(TokenValue::AliasPath(target.to_string()));
            }
        }
        let Some(ty) = ty else {
            return match &n.val {
                Val::Str(s) => Ok(TokenValue::Text(s.clone())),
                _ => Err(self.err(path, n.pos, "no $type on the token or its groups")),
            };
        };
        match ty {
            TokenType::Color => self.color(n, path).map(TokenValue::Color),
            TokenType::Dimension => self.dimension(n, path),
            TokenType::FontFamily => self.font_family(n, path),
            TokenType::FontWeight => self.font_weight(n, path),
            TokenType::CubicBezier => self.cubic_bezier(n, path),
            TokenType::Number => self.f64(path, n).map(TokenValue::Number),
            TokenType::Duration => self.duration(n, path),
            TokenType::Typography => {
                self.obj(path, n)?;
                let line_height = {
                    let lh = self.prop(n, "lineHeight", path)?;
                    let lp = format!("{path}.lineHeight");
                    let t = if matches!(lh.val, Val::Num(_)) { TokenType::Number } else { TokenType::Dimension };
                    self.value(lh, Some(t), &lp)?
                };
                Ok(TokenValue::Typography(Box::new(TypographyValue {
                    font_family: self.part(n, "fontFamily", TokenType::FontFamily, path)?,
                    font_size: self.part(n, "fontSize", TokenType::Dimension, path)?,
                    font_weight: self.part(n, "fontWeight", TokenType::FontWeight, path)?,
                    letter_spacing: self.part(n, "letterSpacing", TokenType::Dimension, path)?,
                    line_height,
                })))
            }
            TokenType::Shadow => {
                let items: Vec<(&Node, String)> = match &n.val {
                    Val::Arr(a) => a.iter().enumerate().map(|(i, x)| (x, format!("{path}[{i}]"))).collect(),
                    _ => vec![(n, path.to_string())],
                };
                let mut out = Vec::new();
                for (item, p) in items {
                    self.obj(&p, item)?;
                    let inset = match item.get("inset") {
                        None => false,
                        Some(Node { val: Val::Bool(b), .. }) => *b,
                        Some(x) => return Err(self.err(&format!("{p}.inset"), x.pos, "expected true or false")),
                    };
                    out.push(ShadowValue {
                        color: self.part(item, "color", TokenType::Color, &p)?,
                        offset_x: self.part(item, "offsetX", TokenType::Dimension, &p)?,
                        offset_y: self.part(item, "offsetY", TokenType::Dimension, &p)?,
                        blur: self.part(item, "blur", TokenType::Dimension, &p)?,
                        spread: self.part(item, "spread", TokenType::Dimension, &p)?,
                        inset,
                    });
                }
                Ok(TokenValue::Shadow(out))
            }
            TokenType::Border => {
                self.obj(path, n)?;
                Ok(TokenValue::Border(Box::new(BorderValue {
                    color: self.part(n, "color", TokenType::Color, path)?,
                    width: self.part(n, "width", TokenType::Dimension, path)?,
                    style: self.part(n, "style", TokenType::StrokeStyle, path)?,
                })))
            }
            TokenType::Gradient => {
                let mut stops = Vec::new();
                for (i, s) in self.arr(path, n)?.iter().enumerate() {
                    let p = format!("{path}[{i}]");
                    self.obj(&p, s)?;
                    stops.push(TokenGradientStop {
                        color: self.part(s, "color", TokenType::Color, &p)?,
                        position: self.part(s, "position", TokenType::Number, &p)?,
                    });
                }
                Ok(TokenValue::Gradient(stops))
            }
            TokenType::StrokeStyle => self.stroke_style(n, path),
            TokenType::Transition => {
                self.obj(path, n)?;
                Ok(TokenValue::Transition(Box::new(TransitionValue {
                    duration: self.part(n, "duration", TokenType::Duration, path)?,
                    delay: self.part(n, "delay", TokenType::Duration, path)?,
                    timing_function: self.part(n, "timingFunction", TokenType::CubicBezier, path)?,
                })))
            }
        }
    }

    fn prop<'n>(&self, n: &'n Node, key: &str, path: &str) -> Res<&'n Node> {
        n.get(key).ok_or_else(|| self.err(path, n.pos, format!("missing property \"{key}\"")))
    }

    fn part(&mut self, n: &Node, key: &str, ty: TokenType, path: &str) -> Res<TokenValue> {
        let child = self.prop(n, key, path)?;
        self.value(child, Some(ty), &format!("{path}.{key}"))
    }

    fn color(&self, n: &Node, path: &str) -> Res<Rgba> {
        match &n.val {
            Val::Str(s) => parse_hex(s).ok_or_else(|| self.err(path, n.pos, "expected a color object or a #hex string")),
            Val::Obj(_) => {
                if let Some(cs) = n.get("colorSpace") {
                    if self.str(&format!("{path}.colorSpace"), cs)? != "srgb" {
                        return Err(self.err(&format!("{path}.colorSpace"), cs.pos, "only the srgb color space is supported"));
                    }
                }
                let alpha = match n.get("alpha") {
                    Some(a) => self.f32(&format!("{path}.alpha"), a)?,
                    None => 1.0,
                };
                if let Some(c) = n.get("components") {
                    let cp = format!("{path}.components");
                    let items = self.arr(&cp, c)?;
                    if items.len() != 3 {
                        return Err(self.err(&cp, c.pos, "expected three components"));
                    }
                    let mut v = [0f32; 3];
                    for (i, it) in items.iter().enumerate() {
                        let p = format!("{cp}[{i}]");
                        v[i] = match &it.val {
                            Val::Str(s) if s == "none" => 0.0,
                            _ => self.f32(&p, it)?,
                        };
                    }
                    Ok(Rgba::new(v[0], v[1], v[2], alpha))
                } else if let Some(h) = n.get("hex") {
                    let hp = format!("{path}.hex");
                    let mut c = parse_hex(self.str(&hp, h)?).ok_or_else(|| self.err(&hp, h.pos, "invalid hex color"))?;
                    if n.get("alpha").is_some() {
                        c.a = alpha;
                    }
                    Ok(c)
                } else {
                    Err(self.err(path, n.pos, "color needs \"components\" or \"hex\""))
                }
            }
            _ => Err(self.err(path, n.pos, "expected a color object or a #hex string")),
        }
    }

    fn f32(&self, path: &str, n: &Node) -> Res<f32> {
        match &n.val {
            Val::Num(t) => match t.parse::<f32>() {
                Ok(v) if v.is_finite() => Ok(v),
                _ => Err(self.err(path, n.pos, "number is out of range")),
            },
            _ => Err(self.err(path, n.pos, "expected a number")),
        }
    }

    fn dimension(&self, n: &Node, path: &str) -> Res<TokenValue> {
        if let Val::Str(s) = &n.val {
            let t = s.trim();
            for (suffix, unit) in [("px", DimensionUnit::Px), ("rem", DimensionUnit::Rem)] {
                if let Some(v) = t.strip_suffix(suffix).and_then(|x| x.trim().parse::<f64>().ok()).filter(|v| v.is_finite()) {
                    return Ok(TokenValue::Dimension { value: v, unit });
                }
            }
            return Err(self.err(path, n.pos, "expected a dimension such as { \"value\": 16, \"unit\": \"px\" }"));
        }
        self.obj(path, n)?;
        let value = self.f64(&format!("{path}.value"), self.prop(n, "value", path)?)?;
        let u = self.prop(n, "unit", path)?;
        let unit = match self.str(&format!("{path}.unit"), u)? {
            "px" => DimensionUnit::Px,
            "rem" => DimensionUnit::Rem,
            _ => return Err(self.err(&format!("{path}.unit"), u.pos, "unit must be \"px\" or \"rem\"")),
        };
        Ok(TokenValue::Dimension { value, unit })
    }

    fn duration(&self, n: &Node, path: &str) -> Res<TokenValue> {
        self.obj(path, n)?;
        let value = self.f64(&format!("{path}.value"), self.prop(n, "value", path)?)?;
        let u = self.prop(n, "unit", path)?;
        match self.str(&format!("{path}.unit"), u)? {
            "ms" => Ok(TokenValue::Duration(value)),
            "s" => Ok(TokenValue::Duration(value * 1000.0)),
            _ => Err(self.err(&format!("{path}.unit"), u.pos, "unit must be \"ms\" or \"s\"")),
        }
    }

    fn font_family(&self, n: &Node, path: &str) -> Res<TokenValue> {
        match &n.val {
            Val::Str(s) => Ok(TokenValue::FontFamily(vec![s.clone()])),
            Val::Arr(items) => items
                .iter()
                .enumerate()
                .map(|(i, x)| self.str(&format!("{path}[{i}]"), x).map(str::to_string))
                .collect::<Res<Vec<_>>>()
                .map(TokenValue::FontFamily),
            _ => Err(self.err(path, n.pos, "expected a font name or an array of font names")),
        }
    }

    fn font_weight(&self, n: &Node, path: &str) -> Res<TokenValue> {
        if let Val::Str(s) = &n.val {
            let w = match s.as_str() {
                "thin" | "hairline" => 100.0,
                "extra-light" | "ultra-light" => 200.0,
                "light" => 300.0,
                "normal" | "regular" | "book" => 400.0,
                "medium" => 500.0,
                "semi-bold" | "demi-bold" => 600.0,
                "bold" => 700.0,
                "extra-bold" | "ultra-bold" => 800.0,
                "black" | "heavy" | "extra-black" | "ultra-black" => 900.0,
                _ => return Err(self.err(path, n.pos, "unknown font weight name")),
            };
            return Ok(TokenValue::FontWeight(w));
        }
        let w = self.f64(path, n)?;
        if !(1.0..=1000.0).contains(&w) {
            return Err(self.err(path, n.pos, "font weight must be between 1 and 1000"));
        }
        Ok(TokenValue::FontWeight(w))
    }

    fn cubic_bezier(&self, n: &Node, path: &str) -> Res<TokenValue> {
        let items = self.arr(path, n)?;
        if items.len() != 4 {
            return Err(self.err(path, n.pos, "expected four numbers"));
        }
        let mut v = [0f64; 4];
        for (i, it) in items.iter().enumerate() {
            let p = format!("{path}[{i}]");
            v[i] = self.f64(&p, it)?;
            if i % 2 == 0 && !(0.0..=1.0).contains(&v[i]) {
                return Err(self.err(&p, it.pos, "x values must be between 0 and 1"));
            }
        }
        Ok(TokenValue::CubicBezier(v))
    }

    fn stroke_style(&mut self, n: &Node, path: &str) -> Res<TokenValue> {
        const KEYWORDS: [&str; 8] = ["solid", "dashed", "dotted", "double", "groove", "ridge", "outset", "inset"];
        match &n.val {
            Val::Str(s) if KEYWORDS.contains(&s.as_str()) => Ok(TokenValue::StrokeStyle(StrokeStyleValue::Keyword(s.clone()))),
            Val::Str(_) => Err(self.err(path, n.pos, "unknown stroke style keyword")),
            Val::Obj(_) => {
                let dp = format!("{path}.dashArray");
                let mut dash_array = Vec::new();
                for (i, d) in self.arr(&dp, self.prop(n, "dashArray", path)?)?.iter().enumerate() {
                    dash_array.push(self.value(d, Some(TokenType::Dimension), &format!("{dp}[{i}]"))?);
                }
                let c = self.prop(n, "lineCap", path)?;
                let line_cap = self.str(&format!("{path}.lineCap"), c)?;
                if !["round", "butt", "square"].contains(&line_cap) {
                    return Err(self.err(&format!("{path}.lineCap"), c.pos, "lineCap must be round, butt or square"));
                }
                Ok(TokenValue::StrokeStyle(StrokeStyleValue::Custom { dash_array, line_cap: line_cap.to_string() }))
            }
            _ => Err(self.err(path, n.pos, "expected a stroke style keyword or object")),
        }
    }
}

#[derive(Default)]
struct Meta {
    id: Option<u64>,
    name: Option<String>,
    order: Vec<String>,
    group_order: Vec<String>,
}

/// Puts the items named in `order` first, in that order. The rest keep their relative order.
fn reorder<T>(items: &mut [T], order: &[String], key: impl Fn(&T) -> &str) {
    if order.is_empty() {
        return;
    }
    let rank = |t: &T| order.iter().position(|o| o == key(t)).unwrap_or(usize::MAX);
    items.sort_by_key(rank);
}

fn parse_hex(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    if !h.is_ascii() {
        return None;
    }
    let digit = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).ok();
    let (r, g, b, a) = match h.len() {
        3 | 4 => {
            let d = |i| digit(i, 1).map(|v| v * 17);
            (d(0)?, d(1)?, d(2)?, if h.len() == 4 { d(3)? } else { 255 })
        }
        6 | 8 => (digit(0, 2)?, digit(2, 2)?, digit(4, 2)?, if h.len() == 8 { digit(6, 2)? } else { 255 }),
        _ => return None,
    };
    let f = |v: u8| f32::from(v) / 255.0;
    Some(Rgba::new(f(r), f(g), f(b), f(a)))
}

// ---------------------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------------------

/// Writes the collection as DTCG 2025.10 JSON with the Lamina extensions described above.
/// The key order follows the collection, so the same collection always gives the same text.
/// A token without any value is left out.
pub fn export_dtcg(c: &TokenCollection) -> String {
    let mut root: Vec<(String, Node)> = Vec::new();
    let modes = Node::arr(c.modes.iter().map(|(id, name)| Node::obj(vec![("id", Node::uint(id.0)), ("name", Node::str(name))])).collect());
    let collection = Node::obj(vec![
        ("id", Node::uint(c.id.0)),
        ("name", Node::str(&c.name)),
        ("order", Node::arr(c.tokens.iter().map(|t| Node::str(&t.name)).collect())),
        ("groupOrder", Node::arr(c.groups.iter().map(|g| Node::str(&g.path)).collect())),
    ]);
    root.push(("$extensions".into(), Node::obj(vec![(K_COLLECTION, collection), (K_MODES, modes)])));

    for g in &c.groups {
        let segs: Vec<&str> = g.path.split('.').collect();
        let entries = descend(&mut root, &segs);
        if let Some(d) = &g.description {
            set(entries, "$description", Node::str(d));
        }
        if let Some(e) = &g.extends {
            set(entries, "$extends", Node::str(format!("{{{}}}", alias_path(e))));
        }
    }
    for t in &c.tokens {
        if t.values.is_empty() {
            continue;
        }
        let segs: Vec<&str> = t.name.split('.').collect();
        let Some((leaf, parents)) = segs.split_last() else { continue };
        let entries = descend(&mut root, parents);
        entries.retain(|(k, _)| k != leaf);
        entries.push((leaf.to_string(), token_node(c, t)));
    }
    json::write_pretty(&Node::new(Val::Obj(root)))
}

fn set(entries: &mut Vec<(String, Node)>, key: &str, v: Node) {
    entries.retain(|(k, _)| k != key);
    entries.push((key.to_string(), v));
}

fn descend<'a>(root: &'a mut Vec<(String, Node)>, segs: &[&str]) -> &'a mut Vec<(String, Node)> {
    let mut cur = root;
    for seg in segs.iter().filter(|s| !s.is_empty()) {
        let idx = match cur.iter().position(|(k, _)| k == seg) {
            Some(i) => i,
            None => {
                cur.push(((*seg).to_string(), Node::new(Val::Obj(Vec::new()))));
                cur.len() - 1
            }
        };
        if !matches!(cur[idx].1.val, Val::Obj(_)) {
            cur[idx].1 = Node::new(Val::Obj(Vec::new()));
        }
        let Val::Obj(next) = &mut cur[idx].1.val else { unreachable!("replaced with an object above") };
        cur = next;
    }
    cur
}

fn token_node(c: &TokenCollection, t: &Token) -> Node {
    let default_mode = c.modes.first().map(|(m, _)| *m);
    let default = t.values.iter().find(|(m, _)| Some(*m) == default_mode).or_else(|| t.values.first());
    let mut entries: Vec<(String, Node)> = Vec::new();
    if let Some(ty) = t.values.iter().find_map(|(_, v)| v.token_type()) {
        entries.push(("$type".into(), Node::str(ty.dtcg_name())));
    }
    if let Some((_, v)) = default {
        entries.push(("$value".into(), value_node(c, v)));
    }
    if let Some(d) = &t.description {
        entries.push(("$description".into(), Node::str(d)));
    }
    let mut ext: Vec<(String, Node)> = vec![(K_ID.into(), Node::uint(t.id.0))];
    let mut per_mode: Vec<(String, Node)> = Vec::new();
    for (mode, name) in c.modes.iter().skip(1) {
        if let Some((_, v)) = t.values.iter().find(|(m, _)| m == mode) {
            per_mode.push((name.clone(), value_node(c, v)));
        }
    }
    if !per_mode.is_empty() {
        ext.push((K_MODES.into(), Node::new(Val::Obj(per_mode))));
    }
    for (k, text) in &t.extensions {
        let node = json::parse(text).unwrap_or_else(|_| Node::str(text));
        ext.push((k.clone(), node));
    }
    entries.push(("$extensions".into(), Node::new(Val::Obj(ext))));
    Node::new(Val::Obj(entries))
}

fn alias_str(path: &str) -> Node {
    Node::str(format!("{{{path}}}"))
}

fn dim_node(value: f64, unit: &str) -> Node {
    Node::obj(vec![("value", Node::num(value)), ("unit", Node::str(unit))])
}

fn value_node(c: &TokenCollection, v: &TokenValue) -> Node {
    match v {
        TokenValue::Color(rgba) => {
            let mut e = vec![
                ("colorSpace", Node::str("srgb")),
                ("components", Node::arr(vec![Node::num_f32(rgba.r), Node::num_f32(rgba.g), Node::num_f32(rgba.b)])),
            ];
            if rgba.a != 1.0 {
                e.push(("alpha", Node::num_f32(rgba.a)));
            }
            let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
            e.push(("hex", Node::str(format!("#{:02x}{:02x}{:02x}", b(rgba.r), b(rgba.g), b(rgba.b)))));
            Node::obj(e)
        }
        TokenValue::Number(n) => Node::num(*n),
        TokenValue::Text(s) => Node::str(s),
        TokenValue::Alias(id) => {
            let name = c.tokens.iter().find(|t| t.id == *id).map_or_else(|| format!("token-{}", id.0), |t| t.name.clone());
            alias_str(&name)
        }
        TokenValue::AliasPath(p) => alias_str(p),
        TokenValue::Dimension { value, unit } => dim_node(*value, if *unit == DimensionUnit::Px { "px" } else { "rem" }),
        TokenValue::FontFamily(f) if f.len() == 1 => Node::str(&f[0]),
        TokenValue::FontFamily(f) => Node::arr(f.iter().map(Node::str).collect()),
        TokenValue::FontWeight(w) => Node::num(*w),
        TokenValue::CubicBezier(b) => Node::arr(b.iter().map(|x| Node::num(*x)).collect()),
        TokenValue::Duration(ms) => dim_node(*ms, "ms"),
        TokenValue::Typography(t) => Node::obj(vec![
            ("fontFamily", value_node(c, &t.font_family)),
            ("fontSize", value_node(c, &t.font_size)),
            ("fontWeight", value_node(c, &t.font_weight)),
            ("letterSpacing", value_node(c, &t.letter_spacing)),
            ("lineHeight", value_node(c, &t.line_height)),
        ]),
        TokenValue::Shadow(list) => {
            let one = |s: &ShadowValue| {
                let mut e = vec![
                    ("color", value_node(c, &s.color)),
                    ("offsetX", value_node(c, &s.offset_x)),
                    ("offsetY", value_node(c, &s.offset_y)),
                    ("blur", value_node(c, &s.blur)),
                    ("spread", value_node(c, &s.spread)),
                ];
                if s.inset {
                    e.push(("inset", Node::new(Val::Bool(true))));
                }
                Node::obj(e)
            };
            if list.len() == 1 {
                one(&list[0])
            } else {
                Node::arr(list.iter().map(one).collect())
            }
        }
        TokenValue::Border(b) => Node::obj(vec![
            ("color", value_node(c, &b.color)),
            ("width", value_node(c, &b.width)),
            ("style", value_node(c, &b.style)),
        ]),
        TokenValue::Gradient(stops) => Node::arr(
            stops.iter().map(|s| Node::obj(vec![("color", value_node(c, &s.color)), ("position", value_node(c, &s.position))])).collect(),
        ),
        TokenValue::StrokeStyle(StrokeStyleValue::Keyword(k)) => Node::str(k),
        TokenValue::StrokeStyle(StrokeStyleValue::Custom { dash_array, line_cap }) => Node::obj(vec![
            ("dashArray", Node::arr(dash_array.iter().map(|d| value_node(c, d)).collect())),
            ("lineCap", Node::str(line_cap)),
        ]),
        TokenValue::Transition(t) => Node::obj(vec![
            ("duration", value_node(c, &t.duration)),
            ("delay", value_node(c, &t.delay)),
            ("timingFunction", value_node(c, &t.timing_function)),
        ]),
    }
}
