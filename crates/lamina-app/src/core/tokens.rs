//! Design tokens bridge (Req 44, 45): collections, modes, token values, bindings, mode
//! overrides, DTCG import and export, and platform export.
//!
//! Token values cross the bridge as DTCG `$value` JSON text. A value is parsed by patching it
//! into the DTCG export of its collection and importing that again, so the importer's rules and
//! its error paths apply to values typed in the editor too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use lamina_doc::model_edit::ModelCommand;
use lamina_doc::token_cmd::{AddMode, BindProperty, CreateCollection, SetModeOverride, SetTokenValue, UnbindProperty};
use lamina_doc::CommandError;
use lamina_scene::{
    DimensionUnit, DocumentModel, ModeId, ModeRef, Rgba, Token, TokenCollection, TokenCollectionId, TokenId, TokenValue,
};
use lamina_system::dtcg::{export_dtcg, import_dtcg};
use lamina_system::export::{export_platform, Platform};
use lamina_system::modes::effective_mode;
use lamina_system::resolve::resolve_in;
use lamina_system::tokens::declared_type;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

use super::model::{take, ModelProbe};
use super::AppCore;
use crate::dto::{NodeIdDto, NotificationLevel};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

const K_MODES: &str = "lamina.modes";

/// Node property paths a token can be bound to.
pub const BINDABLE: [&str; 13] = [
    "fill",
    "stroke",
    "stroke.width",
    "opacity",
    "fill_opacity",
    "width",
    "height",
    "text.color",
    "text.size",
    "text.family",
    "text.weight",
    "text.tracking",
    "text",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ModeDto {
    pub id: u32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TokenValueDto {
    /// The value as DTCG `$value` JSON text. Empty when the token has no value in this mode.
    pub json: String,
    /// Dotted path of the token this value points at, when it is an alias.
    pub alias: Option<String>,
    /// Short text of the resolved value, such as `16px` or `#336699`.
    pub resolved: Option<String>,
    /// The resolved colour, for a swatch.
    pub resolved_hex: Option<String>,
    /// Why the value does not resolve: a missing alias target or an alias cycle.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TokenModeValueDto {
    pub mode: u32,
    pub value: TokenValueDto,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TokenDto {
    pub id: u32,
    /// Dotted path, such as `color.brand.primary`.
    pub name: String,
    /// The DTCG `$type`, if the default value has one.
    pub token_type: Option<String>,
    pub description: Option<String>,
    pub values: Vec<TokenModeValueDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TokenGroupDto {
    pub path: String,
    pub extends: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CollectionDto {
    pub id: u32,
    pub name: String,
    pub modes: Vec<ModeDto>,
    pub tokens: Vec<TokenDto>,
    pub groups: Vec<TokenGroupDto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ModeRefDto {
    pub collection: u32,
    pub mode: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TokenBindingDto {
    pub property: String,
    pub token: u32,
    pub token_name: String,
    pub collection: u32,
    /// The value shown now, or the reason the binding does not resolve.
    pub resolved: Option<String>,
    pub error: Option<String>,
}

/// The token state of a node: its bindings, the mode it sets and the mode it inherits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct NodeTokensDto {
    pub bindings: Vec<TokenBindingDto>,
    pub mode_override: Option<ModeRefDto>,
    /// The mode in effect per collection, own or inherited.
    pub effective: Vec<ModeRefDto>,
    /// Property paths a token can be bound to.
    pub properties: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TokenSetDto {
    pub token: u32,
    /// Set when the value is an alias that does not resolve. The previous value keeps showing.
    pub warning: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PlatformDto {
    Css,
    Tailwind,
    SwiftUi,
    Compose,
    AndroidXml,
}

impl PlatformDto {
    pub(super) fn platform(self) -> Platform {
        match self {
            PlatformDto::Css => Platform::Css,
            PlatformDto::Tailwind => Platform::Tailwind,
            PlatformDto::SwiftUi => Platform::SwiftUi,
            PlatformDto::Compose => Platform::Compose,
            PlatformDto::AndroidXml => Platform::AndroidXml,
        }
    }
}

fn id32(v: u64) -> Result<u32> {
    u32::try_from(v).map_err(|_| BridgeError::internal("an id does not fit the bridge"))
}

fn hex(c: Rgba) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

fn num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

/// A short text for a resolved value, and its colour when it is one.
fn describe(v: &TokenValue) -> (String, Option<String>) {
    match v {
        TokenValue::Color(c) => (hex(*c), Some(hex(*c))),
        TokenValue::Number(n) | TokenValue::FontWeight(n) => (num(*n), None),
        TokenValue::Text(s) => (s.clone(), None),
        TokenValue::Dimension { value, unit } => (format!("{}{}", num(*value), if *unit == DimensionUnit::Px { "px" } else { "rem" }), None),
        TokenValue::FontFamily(f) => (f.join(", "), None),
        TokenValue::CubicBezier(b) => (format!("cubic-bezier({}, {}, {}, {})", num(b[0]), num(b[1]), num(b[2]), num(b[3])), None),
        TokenValue::Duration(ms) => (format!("{}ms", num(*ms)), None),
        TokenValue::Alias(_) | TokenValue::AliasPath(_) => ("alias".into(), None),
        other => (other.token_type().map_or("value", |t| t.dtcg_name()).to_string(), None),
    }
}

fn alias_of(c: &TokenCollection, v: &TokenValue) -> Option<String> {
    match v {
        TokenValue::AliasPath(p) => Some(lamina_system::tokens::alias_path(p).to_string()),
        TokenValue::Alias(id) => c.tokens.iter().find(|t| t.id == *id).map(|t| t.name.clone()),
        _ => None,
    }
}

/// The `$value` JSON of every token and mode, read from the DTCG export of the collection.
fn json_map(c: &TokenCollection) -> BTreeMap<String, BTreeMap<ModeId, String>> {
    let mut out = BTreeMap::new();
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&export_dtcg(c)) else { return out };
    for t in c.tokens.iter().filter(|t| !t.values.is_empty()) {
        let mut node = Some(&root);
        let mut leaf: Option<&Value> = None;
        for seg in t.name.split('.') {
            leaf = node.and_then(|n| n.get(seg));
            node = leaf.and_then(Value::as_object);
        }
        let Some(obj) = leaf.and_then(Value::as_object) else { continue };
        let mut per_mode = BTreeMap::new();
        if let (Some((first, _)), Some(v)) = (c.modes.first(), obj.get("$value")) {
            per_mode.insert(*first, v.to_string());
        }
        let extra = obj.get("$extensions").and_then(|e| e.get(K_MODES)).and_then(Value::as_object);
        for (id, name) in c.modes.iter().skip(1) {
            if let Some(v) = extra.and_then(|e| e.get(name)) {
                per_mode.insert(*id, v.to_string());
            }
        }
        out.insert(t.name.clone(), per_mode);
    }
    out
}

fn descend<'a>(root: &'a mut serde_json::Map<String, Value>, path: &str) -> &'a mut serde_json::Map<String, Value> {
    let mut cur = root;
    for seg in path.split('.') {
        let entry = cur.entry(seg.to_string()).or_insert_with(|| Value::Object(Default::default()));
        if !entry.is_object() {
            *entry = Value::Object(Default::default());
        }
        let Value::Object(next) = entry else { unreachable!("replaced by an object above") };
        cur = next;
    }
    cur
}

/// Parses `json` as the `$value` of token `name` in `mode` by patching it into the collection's
/// DTCG export and importing that. A new token gets the value in every mode.
fn parse_value(c: &TokenCollection, name: &str, exists: bool, mode: ModeId, ty: Option<&str>, json: &str) -> Result<TokenValue> {
    let value: Value = serde_json::from_str(json)
        .map_err(|e| BridgeError::invalid(format!("the value is not valid JSON: line {}, column {}: {e}", e.line(), e.column())))?;
    let mut tmp = c.clone();
    if !exists {
        let id = tmp.tokens.iter().map(|t| t.id.0).max().unwrap_or(0) + 1;
        let values = tmp.modes.iter().map(|(m, _)| (*m, TokenValue::Number(0.0))).collect();
        tmp.tokens.push(Token::new(TokenId(id), name, values));
    }
    let mode_pos = tmp.modes.iter().position(|(m, _)| *m == mode).ok_or_else(|| BridgeError::invalid("the mode does not exist"))?;
    let Ok(Value::Object(mut doc)) = serde_json::from_str::<Value>(&export_dtcg(&tmp)) else {
        return Err(BridgeError::internal("the token export is not a JSON object"));
    };
    let (leaf_path, leaf_name) = name.rsplit_once('.').unwrap_or(("", name));
    let parent = if leaf_path.is_empty() { &mut doc } else { descend(&mut doc, leaf_path) };
    let leaf = parent.entry(leaf_name.to_string()).or_insert_with(|| Value::Object(Default::default()));
    let Value::Object(obj) = leaf else { return Err(BridgeError::invalid("the token path is also a group")) };
    let mode_names: Vec<String> = tmp.modes.iter().map(|(_, n)| n.clone()).collect();
    let set_extra = |obj: &mut serde_json::Map<String, Value>, mode_name: &str| {
        let ext = obj.entry("$extensions").or_insert_with(|| Value::Object(Default::default()));
        if let Value::Object(e) = ext {
            let m = e.entry(K_MODES).or_insert_with(|| Value::Object(Default::default()));
            if let Value::Object(m) = m {
                m.insert(mode_name.to_string(), value.clone());
            }
        }
    };
    if !exists || mode_pos == 0 {
        obj.insert("$value".into(), value.clone());
        if let Some(t) = ty {
            obj.insert("$type".into(), Value::String(t.to_string()));
        }
    } else {
        set_extra(obj, &mode_names[mode_pos]);
    }
    if !exists {
        for n in mode_names.iter().skip(1) {
            set_extra(obj, n);
        }
    }
    let text = Value::Object(doc).to_string();
    let imported = import_dtcg(&text).map_err(|e| BridgeError::invalid(format!("{}: {}", e.path, e.message)))?;
    imported
        .tokens
        .iter()
        .find(|t| t.name == name)
        .and_then(|t| t.values.iter().find(|(m, _)| *m == mode))
        .map(|(_, v)| v.clone())
        .ok_or_else(|| BridgeError::invalid("the value did not produce a token value"))
}

/// Adds an imported collection under fresh ids.
struct AddCollection {
    collection: TokenCollection,
    prepared: bool,
}

impl ModelCommand for AddCollection {
    fn apply(&mut self, m: &mut DocumentModel) -> lamina_doc::Result<()> {
        if !self.prepared {
            let c = &mut self.collection;
            c.id = TokenCollectionId(m.alloc_entity_id());
            let mut modes = BTreeMap::new();
            for (id, _) in &mut c.modes {
                let fresh = ModeId(m.alloc_entity_id());
                modes.insert(*id, fresh);
                *id = fresh;
            }
            let mut tokens = BTreeMap::new();
            for t in &mut c.tokens {
                let fresh = TokenId(m.alloc_entity_id());
                tokens.insert(t.id, fresh);
                t.id = fresh;
            }
            for t in &mut c.tokens {
                for (mode, v) in &mut t.values {
                    *mode = modes.get(mode).copied().unwrap_or(*mode);
                    if let TokenValue::Alias(id) = v {
                        *id = tokens.get(id).copied().unwrap_or(*id);
                    }
                }
            }
            self.prepared = true;
        }
        m.token_collections.push(self.collection.clone());
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> lamina_doc::Result<()> {
        let id = self.collection.id;
        if !m.token_collections.iter().any(|c| c.id == id) {
            return Err(CommandError::Invalid("the collection does not exist".into()));
        }
        m.token_collections.retain(|c| c.id != id);
        Ok(())
    }
}

/// Writes `files` below `dest`, refusing paths that leave it.
fn write_files(dest: &Path, files: &[lamina_system::export::ExportFile]) -> Result<Vec<String>> {
    write_files_with(dest, files, &|_| true)?.ok_or_else(|| BridgeError::internal("the export was cancelled"))
}

/// Like [`write_files`], and asks `checkpoint` (progress in, keep going out) before each file.
/// When it says stop, the files and folders this call created are removed and the result is
/// `Ok(None)`. Files that already existed and were overwritten stay.
pub(super) fn write_files_with(
    dest: &Path,
    files: &[lamina_system::export::ExportFile],
    checkpoint: &dyn Fn(f64) -> bool,
) -> Result<Option<Vec<String>>> {
    let file_err = |e: std::io::Error| BridgeError::new(ErrorCode::File, e.to_string());
    for f in files {
        if Path::new(&f.path).components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(BridgeError::internal(format!("the export path {} is not relative", f.path)));
        }
    }
    let mut written = Vec::new();
    let mut made_files = Vec::new();
    let mut made_dirs = Vec::new();
    let total = files.len().max(1) as f64;
    let result: Result<bool> = (|| {
        for (i, f) in files.iter().enumerate() {
            if !checkpoint(i as f64 / total) {
                return Ok(false);
            }
            let target = dest.join(&f.path);
            if let Some(dir) = target.parent() {
                let mut missing: Vec<std::path::PathBuf> = dir.ancestors().take_while(|a| !a.exists()).map(Path::to_path_buf).collect();
                std::fs::create_dir_all(dir).map_err(file_err)?;
                made_dirs.append(&mut missing);
            }
            let existed = target.exists();
            std::fs::write(&target, &f.contents).map_err(file_err)?;
            if !existed {
                made_files.push(target.clone());
            }
            written.push(target.to_string_lossy().into_owned());
        }
        Ok(true)
    })();
    if !matches!(result, Ok(true)) {
        for f in &made_files {
            let _ = std::fs::remove_file(f);
        }
        made_dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in &made_dirs {
            let _ = std::fs::remove_dir(d);
        }
    }
    Ok(result?.then_some(written))
}

impl AppCore {
    pub(super) fn tok_collection(&self, id: u32) -> Result<&TokenCollection> {
        self.model
            .model
            .token_collections
            .iter()
            .find(|c| c.id.0 == u64::from(id))
            .ok_or_else(|| BridgeError::invalid("the token collection does not exist"))
    }

    fn token_value_dto(&self, c: &TokenCollection, mode: ModeId, v: &TokenValue, json: String, id: TokenId) -> TokenValueDto {
        let (resolved, resolved_hex, error) = match resolve_in(&self.model.model.token_collections, id, mode) {
            Ok(r) => {
                let (text, hex) = describe(&r);
                (Some(text), hex, None)
            }
            Err(e) => (None, None, Some(e.to_string())),
        };
        TokenValueDto { json, alias: alias_of(c, v), resolved, resolved_hex, error }
    }

    /// All collections with their modes, tokens, per-mode values and resolution state.
    pub fn tokens_list(&self) -> Result<Vec<CollectionDto>> {
        let mut out = Vec::new();
        for c in &self.model.model.token_collections {
            let json = json_map(c);
            let mut tokens = Vec::new();
            for t in &c.tokens {
                let texts = json.get(&t.name);
                let values = c
                    .modes
                    .iter()
                    .filter_map(|(mode, _)| {
                        let v = t.values.iter().find(|(m, _)| m == mode).map(|(_, v)| v)?;
                        let text = texts.and_then(|m| m.get(mode)).cloned().unwrap_or_default();
                        Some(Ok(TokenModeValueDto { mode: id32(mode.0).ok()?, value: self.token_value_dto(c, *mode, v, text, t.id) }))
                    })
                    .collect::<Result<Vec<_>>>()?;
                tokens.push(TokenDto {
                    id: id32(t.id.0)?,
                    name: t.name.clone(),
                    token_type: declared_type(c, t).map(|ty| ty.dtcg_name().to_string()),
                    description: t.description.clone(),
                    values,
                });
            }
            out.push(CollectionDto {
                id: id32(c.id.0)?,
                name: c.name.clone(),
                modes: c.modes.iter().map(|(id, name)| Ok(ModeDto { id: id32(id.0)?, name: name.clone() })).collect::<Result<_>>()?,
                tokens,
                groups: c.groups.iter().map(|g| TokenGroupDto { path: g.path.clone(), extends: g.extends.clone() }).collect(),
            });
        }
        Ok(out)
    }

    pub fn token_collection_create(&mut self, name: String) -> Result<u32> {
        if name.trim().is_empty() {
            return Err(BridgeError::invalid("a collection needs a name"));
        }
        let (probe, out) = ModelProbe::new(CreateCollection::new(name), |c: &CreateCollection| c.collection());
        self.run_model_cmd(Box::new(probe))?;
        id32(take(&out).flatten().ok_or_else(|| BridgeError::internal("the collection was not created"))?.0)
    }

    pub fn token_mode_add(&mut self, collection: u32, name: String) -> Result<u32> {
        self.tok_collection(collection)?;
        let (probe, out) = ModelProbe::new(AddMode::new(TokenCollectionId(u64::from(collection)), name), |c: &AddMode| c.mode());
        self.run_model_cmd(Box::new(probe))?;
        id32(take(&out).flatten().ok_or_else(|| BridgeError::internal("the mode was not created"))?.0)
    }

    /// Sets a token's value in one mode from DTCG `$value` JSON, or creates the token when
    /// `token` is not given. `path` names the new token. `token_type` is the DTCG `$type`.
    pub fn token_value_set(
        &mut self,
        collection: u32,
        token: Option<u32>,
        path: Option<String>,
        mode: u32,
        token_type: Option<String>,
        json: String,
    ) -> Result<TokenSetDto> {
        let cid = TokenCollectionId(u64::from(collection));
        let mode_id = ModeId(u64::from(mode));
        let (name, existing) = {
            let c = self.tok_collection(collection)?;
            match token {
                Some(t) => {
                    let tok = c.tokens.iter().find(|x| x.id.0 == u64::from(t)).ok_or_else(|| BridgeError::invalid("the token does not exist"))?;
                    (tok.name.clone(), Some(tok.id))
                }
                None => (path.ok_or_else(|| BridgeError::invalid("a new token needs a path"))?, None),
            }
        };
        let value = parse_value(self.tok_collection(collection)?, &name, existing.is_some(), mode_id, token_type.as_deref(), &json)?;
        let cmd = match existing {
            Some(id) => SetTokenValue::new(cid, id, mode_id, value),
            None => SetTokenValue::create(cid, name, mode_id, value),
        };
        let (probe, out) = ModelProbe::new(cmd, |c: &SetTokenValue| c.token());
        self.run_model_cmd(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the token was not written"))?;
        // An alias to a missing token or one that forms a cycle is reported, and the renderer
        // keeps showing the previous value (Req 44.6).
        let warning = resolve_in(&self.model.model.token_collections, id, mode_id).err().map(|e| e.to_string());
        if let Some(w) = &warning {
            self.notice(NotificationLevel::Error, format!("Token error, previous value kept. {w}"));
        }
        Ok(TokenSetDto { token: id32(id.0)?, warning })
    }

    pub fn token_bind(&mut self, node: NodeIdDto, property: String, token: u32) -> Result<()> {
        let nid = self.ux_node(node)?;
        self.run_model_cmd(Box::new(BindProperty::new(nid, property, TokenId(u64::from(token)))))
    }

    pub fn token_unbind(&mut self, node: NodeIdDto, property: String) -> Result<()> {
        let nid = self.ux_node(node)?;
        self.run_model_cmd(Box::new(UnbindProperty::new(nid, property)))
    }

    /// Sets the mode a frame or section uses for a collection, or clears it with `None`.
    pub fn token_mode_override_set(&mut self, node: NodeIdDto, mode: Option<ModeRefDto>) -> Result<()> {
        let nid = self.ux_node(node)?;
        let r = mode.map(|m| ModeRef { collection: TokenCollectionId(u64::from(m.collection)), mode: ModeId(u64::from(m.mode)) });
        self.run_model_cmd(Box::new(SetModeOverride::new(nid, r)))
    }

    /// Bindings, mode override and effective modes of a node.
    pub fn token_node_info(&mut self, node: NodeIdDto) -> Result<NodeTokensDto> {
        let nid = self.ux_node(node)?;
        let (bindings, mode_override, effective) = self.with_model(|m| {
            let n = m.graph.get(nid);
            let bindings: Vec<(String, TokenId)> = n.map(|n| n.bindings.iter().map(|b| (b.property.clone(), b.token)).collect()).unwrap_or_default();
            let over = n.and_then(|n| n.mode_override);
            let effective: Vec<(TokenCollectionId, Option<ModeId>)> =
                m.token_collections.iter().map(|c| (c.id, effective_mode(m, nid, c.id))).collect();
            (bindings, over, effective)
        });
        let cols = &self.model.model.token_collections;
        let mut out = Vec::new();
        for (property, token) in bindings {
            let Some(c) = cols.iter().find(|c| c.tokens.iter().any(|t| t.id == token)) else { continue };
            let name = c.tokens.iter().find(|t| t.id == token).map(|t| t.name.clone()).unwrap_or_default();
            let mode = effective.iter().find(|(id, _)| *id == c.id).and_then(|(_, m)| *m);
            let (resolved, error) = match mode.map(|m| resolve_in(cols, token, m)) {
                Some(Ok(v)) => (Some(describe(&v).0), None),
                Some(Err(e)) => (None, Some(e.to_string())),
                None => (None, Some("the collection has no mode".into())),
            };
            out.push(TokenBindingDto { property, token: id32(token.0)?, token_name: name, collection: id32(c.id.0)?, resolved, error });
        }
        Ok(NodeTokensDto {
            bindings: out,
            mode_override: mode_override.map(|r| Ok::<_, BridgeError>(ModeRefDto { collection: id32(r.collection.0)?, mode: id32(r.mode.0)? })).transpose()?,
            effective: effective
                .into_iter()
                .filter_map(|(c, m)| Some(ModeRefDto { collection: id32(c.0).ok()?, mode: id32(m?.0).ok()? }))
                .collect(),
            properties: BINDABLE.iter().map(|s| (*s).to_string()).collect(),
        })
    }

    /// Imports a DTCG document as a new collection (Req 45.1). A name that is taken gets a number.
    pub fn tokens_import_text(&mut self, text: &str) -> Result<u32> {
        let mut c = import_dtcg(text).map_err(|e| BridgeError::invalid(format!("{} (line {}, column {}): {}", e.path, e.line, e.column, e.message)))?;
        let names: BTreeSet<&str> = self.model.model.token_collections.iter().map(|x| x.name.as_str()).collect();
        if names.contains(c.name.as_str()) {
            let base = c.name.clone();
            c.name = (2..).map(|n| format!("{base} {n}")).find(|n| !names.contains(n.as_str())).unwrap_or(base);
        }
        let (probe, out) = ModelProbe::new(AddCollection { collection: c, prepared: false }, |a: &AddCollection| a.collection.id);
        self.run_model_cmd(Box::new(probe))?;
        id32(take(&out).ok_or_else(|| BridgeError::internal("the collection was not added"))?.0)
    }

    /// Imports a DTCG file.
    pub fn tokens_import_file(&mut self, path: &Path) -> Result<u32> {
        let text = std::fs::read_to_string(path).map_err(|e| BridgeError::new(ErrorCode::File, format!("{}: {e}", path.display())))?;
        self.tokens_import_text(&text)
    }

    /// The suggested file name and text of a DTCG export.
    pub fn tokens_export_dtcg(&self, collection: u32) -> Result<(String, String)> {
        let c = self.tok_collection(collection)?;
        Ok((format!("{}.tokens.json", c.name), export_dtcg(c)))
    }

    /// Writes the DTCG export to a file.
    pub fn tokens_export_dtcg_file(&self, collection: u32, path: &Path) -> Result<()> {
        let (_, text) = self.tokens_export_dtcg(collection)?;
        std::fs::write(path, text).map_err(|e| BridgeError::new(ErrorCode::File, format!("{}: {e}", path.display())))
    }

    /// Writes the platform files of a collection into `dest` (Req 45.3) and returns their paths.
    pub fn tokens_export_platform(&self, collection: u32, platform: PlatformDto, dest: &Path) -> Result<Vec<String>> {
        let c = self.tok_collection(collection)?;
        write_files(dest, &export_platform(c, platform.platform()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color_json(hex: &str) -> String {
        format!("\"{hex}\"")
    }

    #[test]
    fn collections_modes_values_and_aliases_round_trip_with_undo() {
        let mut c = AppCore::new();
        let col = c.token_collection_create("Theme".into()).unwrap();
        let light = c.tokens_list().unwrap()[0].modes[0].id;
        let dark = c.token_mode_add(col, "Dark".into()).unwrap();
        assert!(c.token_mode_add(col, "Dark".into()).is_err());

        let bg = c.token_value_set(col, None, Some("color.bg".into()), light, Some("color".into()), color_json("#ffffff")).unwrap();
        assert!(bg.warning.is_none());
        c.token_value_set(col, Some(bg.token), None, dark, None, color_json("#101010")).unwrap();
        let list = c.tokens_list().unwrap();
        let tok = &list[0].tokens[0];
        assert_eq!(tok.token_type.as_deref(), Some("color"));
        assert_eq!(tok.values.len(), 2);
        assert_eq!(tok.values[0].value.resolved_hex.as_deref(), Some("#ffffff"));
        assert_eq!(tok.values[1].value.resolved_hex.as_deref(), Some("#101010"));

        let alias = c.token_value_set(col, None, Some("color.surface".into()), light, Some("color".into()), "\"{color.bg}\"".into()).unwrap();
        assert!(alias.warning.is_none());
        let surface = c.tokens_list().unwrap()[0].tokens[1].clone();
        assert_eq!(surface.values[0].value.alias.as_deref(), Some("color.bg"));
        assert_eq!(surface.values[1].value.resolved_hex.as_deref(), Some("#101010"), "the alias exists in every mode and follows the mode of its target");

        // A missing alias target is rejected by the importer; a cycle is accepted and reported.
        assert!(c.token_value_set(col, Some(alias.token), None, light, None, "\"{color.nope}\"".into()).is_err());
        let cycle = c.token_value_set(col, Some(bg.token), None, light, None, "\"{color.surface}\"".into()).unwrap();
        assert!(cycle.warning.is_some());
        assert!(c.take_events().iter().any(|e| matches!(e, crate::events::BridgeEvent::Notification(NotificationLevel::Error, _))));
        assert!(c.token_value_set(col, None, Some("a..b".into()), light, Some("number".into()), "1".into()).is_err());
        assert!(c.token_value_set(col, None, Some("n".into()), light, Some("color".into()), "{".into()).is_err());

        c.undo().unwrap();
        assert!(c.tokens_list().unwrap()[0].tokens[0].values[0].value.error.is_none());
    }

    #[test]
    fn bindings_and_mode_override_apply_to_a_node() {
        let mut c = AppCore::new();
        let ab = crate::dto::node_id_out(c.ux_first_artboard()).unwrap();
        let col = c.token_collection_create("T".into()).unwrap();
        let light = c.tokens_list().unwrap()[0].modes[0].id;
        let dark = c.token_mode_add(col, "Dark".into()).unwrap();
        let t = c.token_value_set(col, None, Some("size.half".into()), light, Some("number".into()), "0.5".into()).unwrap();
        c.token_value_set(col, Some(t.token), None, dark, None, "0.25".into()).unwrap();

        c.token_bind(ab, "opacity".into(), t.token).unwrap();
        let info = c.token_node_info(ab).unwrap();
        assert_eq!(info.bindings[0].resolved.as_deref(), Some("0.5"));
        c.token_mode_override_set(ab, Some(ModeRefDto { collection: col, mode: dark })).unwrap();
        let info = c.token_node_info(ab).unwrap();
        assert_eq!(info.bindings[0].resolved.as_deref(), Some("0.25"));
        assert_eq!(info.mode_override, Some(ModeRefDto { collection: col, mode: dark }));
        assert!(c.token_mode_override_set(ab, Some(ModeRefDto { collection: col, mode: 9999 })).is_err());
        c.token_unbind(ab, "opacity".into()).unwrap();
        assert!(c.token_node_info(ab).unwrap().bindings.is_empty());
        assert!(c.token_unbind(ab, "opacity".into()).is_err());
    }

    #[test]
    fn import_export_and_platform_files() {
        let mut c = AppCore::new();
        let col = c.token_collection_create("Brand".into()).unwrap();
        let light = c.tokens_list().unwrap()[0].modes[0].id;
        c.token_value_set(col, None, Some("color.brand".into()), light, Some("color".into()), color_json("#336699")).unwrap();
        let (name, text) = c.tokens_export_dtcg(col).unwrap();
        assert_eq!(name, "Brand.tokens.json");

        let imported = c.tokens_import_text(&text).unwrap();
        let list = c.tokens_list().unwrap();
        assert_eq!(list.len(), 2);
        assert_ne!(imported, col);
        assert_eq!(list[1].name, "Brand 2");
        assert_eq!(list[1].tokens[0].values[0].value.resolved_hex.as_deref(), Some("#336699"));
        c.undo().unwrap();
        assert_eq!(c.tokens_list().unwrap().len(), 1);

        let err = c.tokens_import_text("{\n  \"a\": { \"$type\": \"color\", \"$value\": 5 }\n}").unwrap_err();
        assert!(err.message.contains("line 2"), "{}", err.message);

        let dir = std::env::temp_dir().join(format!("lamina-tokens-{}", std::process::id()));
        for p in [PlatformDto::Css, PlatformDto::Tailwind, PlatformDto::SwiftUi, PlatformDto::Compose, PlatformDto::AndroidXml] {
            let written = c.tokens_export_platform(col, p, &dir).unwrap();
            assert!(!written.is_empty());
            assert!(written.iter().all(|w| std::path::Path::new(w).is_file()));
        }
        assert!(std::fs::read_to_string(dir.join("tokens.css")).unwrap().contains("--color-brand"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
