//! Alias resolution (Req 44.4, 44.6).
//!
//! A depth-first walk follows aliases while keeping the tokens on the current path. Reaching
//! a token that is already on the path is a cycle. A missing target is an error too. Both
//! carry the path of the token that failed, and the caller keeps its previous value.

use std::fmt;

use lamina_scene::{
    BorderValue, TokenGradientStop, ModeId, ShadowValue, StrokeStyleValue, Token, TokenCollection, TokenId,
    TokenValue, TransitionValue, TypographyValue,
};

use crate::modes::default_mode;
use crate::tokens::{alias_path, lookup};

#[derive(Clone, Debug, PartialEq)]
pub enum TokenErrorKind {
    /// The alias points at a token that does not exist.
    MissingTarget(String),
    /// The alias chain returns to a token already on the path. Holds the token paths.
    Cycle(Vec<String>),
    /// The token has no value for the mode, and none for the default mode either.
    MissingValue(ModeId),
    /// The token to resolve does not exist.
    UnknownToken(TokenId),
    /// A resolved value has the wrong type for the property it is bound to.
    TypeMismatch { expected: &'static str },
}

/// A resolution failure. `path` is the dotted path of the token (or the bound property for a
/// type mismatch).
#[derive(Clone, Debug, PartialEq)]
pub struct TokenError {
    pub path: String,
    pub kind: TokenErrorKind,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            TokenErrorKind::MissingTarget(t) => write!(f, "token {}: alias target {t} does not exist", self.path),
            TokenErrorKind::Cycle(p) => write!(f, "token {}: alias cycle {}", self.path, p.join(" -> ")),
            TokenErrorKind::MissingValue(m) => write!(f, "token {}: no value for mode {}", self.path, m.0),
            TokenErrorKind::UnknownToken(id) => write!(f, "token {} does not exist", id.0),
            TokenErrorKind::TypeMismatch { expected } => write!(f, "{}: expected a {expected} value", self.path),
        }
    }
}

impl std::error::Error for TokenError {}

/// Resolves `id` in `mode` inside one collection. The result contains no aliases, also not
/// inside composite values.
pub fn resolve_token(c: &TokenCollection, id: TokenId, mode: ModeId) -> Result<TokenValue, TokenError> {
    resolve_in(std::slice::from_ref(c), id, mode)
}

/// Resolves `id` across all collections of a document. `mode` applies to the collection that
/// holds `id` and to aliases inside it. An alias into another collection uses that
/// collection's default mode.
pub fn resolve_in(cols: &[TokenCollection], id: TokenId, mode: ModeId) -> Result<TokenValue, TokenError> {
    let mut walk = Walk { cols, stack: Vec::new() };
    let (c, t) = walk.find(id).ok_or(TokenError { path: String::new(), kind: TokenErrorKind::UnknownToken(id) })?;
    walk.token(c, t, mode)
}

struct Walk<'a> {
    cols: &'a [TokenCollection],
    /// Tokens on the current alias path, with their dotted names.
    stack: Vec<(TokenId, &'a str)>,
}

impl<'a> Walk<'a> {
    fn find(&self, id: TokenId) -> Option<(&'a TokenCollection, &'a Token)> {
        self.cols.iter().find_map(|c| c.tokens.iter().find(|t| t.id == id).map(|t| (c, t)))
    }

    fn token(&mut self, c: &'a TokenCollection, t: &'a Token, mode: ModeId) -> Result<TokenValue, TokenError> {
        if let Some(pos) = self.stack.iter().position(|(id, _)| *id == t.id) {
            let mut path: Vec<String> = self.stack[pos..].iter().map(|(_, n)| (*n).to_string()).collect();
            path.push(t.name.clone());
            return Err(TokenError { path: t.name.clone(), kind: TokenErrorKind::Cycle(path) });
        }
        let raw = t
            .values
            .iter()
            .find(|(m, _)| *m == mode)
            .or_else(|| default_mode(c).and_then(|d| t.values.iter().find(|(m, _)| *m == d)))
            .map(|(_, v)| v)
            .ok_or_else(|| TokenError { path: t.name.clone(), kind: TokenErrorKind::MissingValue(mode) })?;
        self.stack.push((t.id, t.name.as_str()));
        let r = self.value(c, t, mode, raw);
        self.stack.pop();
        r
    }

    fn value(&mut self, c: &'a TokenCollection, owner: &'a Token, mode: ModeId, v: &TokenValue) -> Result<TokenValue, TokenError> {
        let missing = |target: String| TokenError { path: owner.name.clone(), kind: TokenErrorKind::MissingTarget(target) };
        match v {
            TokenValue::Alias(id) => {
                let (c2, t2) = self.find(*id).ok_or_else(|| missing(format!("#{}", id.0)))?;
                let m2 = if c2.id == c.id { mode } else { default_mode(c2).unwrap_or(mode) };
                self.token(c2, t2, m2)
            }
            TokenValue::AliasPath(p) => {
                let path = alias_path(p);
                let t2 = lookup(c, path).ok_or_else(|| missing(path.to_string()))?;
                self.token(c, t2, mode)
            }
            TokenValue::Typography(t) => Ok(TokenValue::Typography(Box::new(TypographyValue {
                font_family: self.value(c, owner, mode, &t.font_family)?,
                font_size: self.value(c, owner, mode, &t.font_size)?,
                font_weight: self.value(c, owner, mode, &t.font_weight)?,
                letter_spacing: self.value(c, owner, mode, &t.letter_spacing)?,
                line_height: self.value(c, owner, mode, &t.line_height)?,
            }))),
            TokenValue::Shadow(list) => list
                .iter()
                .map(|s| {
                    Ok(ShadowValue {
                        color: self.value(c, owner, mode, &s.color)?,
                        offset_x: self.value(c, owner, mode, &s.offset_x)?,
                        offset_y: self.value(c, owner, mode, &s.offset_y)?,
                        blur: self.value(c, owner, mode, &s.blur)?,
                        spread: self.value(c, owner, mode, &s.spread)?,
                        inset: s.inset,
                    })
                })
                .collect::<Result<Vec<_>, TokenError>>()
                .map(TokenValue::Shadow),
            TokenValue::Border(b) => Ok(TokenValue::Border(Box::new(BorderValue {
                color: self.value(c, owner, mode, &b.color)?,
                width: self.value(c, owner, mode, &b.width)?,
                style: self.value(c, owner, mode, &b.style)?,
            }))),
            TokenValue::Gradient(stops) => stops
                .iter()
                .map(|s| {
                    Ok(TokenGradientStop {
                        color: self.value(c, owner, mode, &s.color)?,
                        position: self.value(c, owner, mode, &s.position)?,
                    })
                })
                .collect::<Result<Vec<_>, TokenError>>()
                .map(TokenValue::Gradient),
            TokenValue::StrokeStyle(StrokeStyleValue::Custom { dash_array, line_cap }) => {
                let dash_array = dash_array
                    .iter()
                    .map(|d| self.value(c, owner, mode, d))
                    .collect::<Result<Vec<_>, TokenError>>()?;
                Ok(TokenValue::StrokeStyle(StrokeStyleValue::Custom { dash_array, line_cap: line_cap.clone() }))
            }
            TokenValue::Transition(t) => Ok(TokenValue::Transition(Box::new(TransitionValue {
                duration: self.value(c, owner, mode, &t.duration)?,
                delay: self.value(c, owner, mode, &t.delay)?,
                timing_function: self.value(c, owner, mode, &t.timing_function)?,
            }))),
            other => Ok(other.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{DimensionUnit, Rgba, TokenCollectionId, TokenGroup};

    const M: ModeId = ModeId(1);

    fn col(tokens: Vec<Token>) -> TokenCollection {
        TokenCollection { id: TokenCollectionId(9), name: "c".into(), modes: vec![(M, "Light".into())], tokens, groups: vec![] }
    }

    fn tok(id: u64, name: &str, v: TokenValue) -> Token {
        Token::new(TokenId(id), name, vec![(M, v)])
    }

    #[test]
    fn follows_id_and_path_aliases() {
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        let c = col(vec![
            tok(1, "color.red", TokenValue::Color(red)),
            tok(2, "color.main", TokenValue::AliasPath("{color.red}".into())),
            tok(3, "color.btn", TokenValue::Alias(TokenId(2))),
        ]);
        assert_eq!(resolve_token(&c, TokenId(3), M), Ok(TokenValue::Color(red)));
    }

    #[test]
    fn missing_target_names_the_token() {
        let c = col(vec![tok(1, "a.b", TokenValue::AliasPath("{a.zzz}".into()))]);
        let e = resolve_token(&c, TokenId(1), M).unwrap_err();
        assert_eq!(e.path, "a.b");
        assert_eq!(e.kind, TokenErrorKind::MissingTarget("a.zzz".into()));
    }

    #[test]
    fn cycle_is_reported() {
        let c = col(vec![
            tok(1, "a", TokenValue::AliasPath("b".into())),
            tok(2, "b", TokenValue::AliasPath("a".into())),
        ]);
        let e = resolve_token(&c, TokenId(1), M).unwrap_err();
        assert_eq!(e.kind, TokenErrorKind::Cycle(vec!["a".into(), "b".into(), "a".into()]));
    }

    #[test]
    fn shared_alias_inside_composite_is_not_a_cycle() {
        let px = TokenValue::Dimension { value: 4.0, unit: DimensionUnit::Px };
        let c = col(vec![
            tok(1, "space", px.clone()),
            tok(
                2,
                "shadow",
                TokenValue::Shadow(vec![ShadowValue {
                    color: TokenValue::Color(Rgba::BLACK),
                    offset_x: TokenValue::AliasPath("space".into()),
                    offset_y: TokenValue::AliasPath("space".into()),
                    blur: px.clone(),
                    spread: px.clone(),
                    inset: false,
                }]),
            ),
        ]);
        let TokenValue::Shadow(s) = resolve_token(&c, TokenId(2), M).unwrap() else { panic!() };
        assert_eq!(s[0].offset_x, px);
    }

    #[test]
    fn inherited_alias_target_resolves() {
        let mut c = col(vec![
            tok(1, "base.gap", TokenValue::Number(8.0)),
            tok(2, "use", TokenValue::AliasPath("brand.gap".into())),
        ]);
        c.groups.push(TokenGroup { path: "brand".into(), extends: Some("base".into()), description: None });
        assert_eq!(resolve_token(&c, TokenId(2), M), Ok(TokenValue::Number(8.0)));
    }
}
