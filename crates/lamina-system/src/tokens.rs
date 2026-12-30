//! W3C DTCG 2025.10 token tree (Req 44.1, 44.2, 44.3).
//!
//! The persisted form is the flat [`TokenCollection`] in `lamina-scene`: each [`Token`] has a
//! dotted path as its name, and a [`TokenGroup`] can `$extends` another group. This module
//! gives the tree view and the path lookup that honours group inheritance.

use std::collections::BTreeSet;

use lamina_scene::{Token, TokenCollection, TokenId, TokenValue};

pub use lamina_scene::{TokenGroup, TokenType};

/// Removes the `{` and `}` of an alias reference such as `{color.brand.primary}`.
pub fn alias_path(reference: &str) -> &str {
    let r = reference.trim();
    r.strip_prefix('{').and_then(|s| s.strip_suffix('}')).unwrap_or(r)
}

/// The group part of a dotted token path (`color.brand` for `color.brand.primary`).
pub fn group_of(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(g, _)| g)
}

/// The last segment of a dotted path.
pub fn leaf_of(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(_, l)| l)
}

fn group<'a>(c: &'a TokenCollection, path: &str) -> Option<&'a TokenGroup> {
    c.groups.iter().find(|g| g.path == path)
}

/// Finds the token at `path`. A token defined directly under the path wins. Otherwise the
/// lookup follows `$extends` of every ancestor group, so own tokens override inherited ones.
/// Inheritance cycles end the lookup with `None`.
pub fn lookup<'a>(c: &'a TokenCollection, path: &str) -> Option<&'a Token> {
    lookup_in(c, path, &mut BTreeSet::new())
}

fn lookup_in<'a>(c: &'a TokenCollection, path: &str, seen: &mut BTreeSet<String>) -> Option<&'a Token> {
    if let Some(t) = c.tokens.iter().find(|t| t.name == path) {
        return Some(t);
    }
    if !seen.insert(path.to_string()) {
        return None;
    }
    // Try the longest group prefix first so a nearer `$extends` takes precedence.
    let dots: Vec<usize> = path.match_indices('.').map(|(i, _)| i).collect();
    for &i in dots.iter().rev() {
        let (prefix, rest) = (&path[..i], &path[i + 1..]);
        if let Some(base) = group(c, prefix).and_then(|g| g.extends.as_deref()) {
            let candidate = format!("{}.{}", alias_path(base), rest);
            if let Some(t) = lookup_in(c, &candidate, seen) {
                return Some(t);
            }
        }
    }
    None
}

/// One group of the token tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupNode {
    /// Last path segment; empty for the root.
    pub name: String,
    pub path: String,
    pub extends: Option<String>,
    pub tokens: Vec<TokenId>,
    pub groups: Vec<GroupNode>,
}

/// Builds the tree of groups from the dotted token names and the declared groups.
pub fn build_tree(c: &TokenCollection) -> GroupNode {
    let mut root = GroupNode::default();
    for g in &c.groups {
        let node = descend(&mut root, &g.path);
        node.extends = g.extends.clone();
    }
    for t in &c.tokens {
        descend(&mut root, group_of(&t.name)).tokens.push(t.id);
    }
    root
}

fn descend<'a>(root: &'a mut GroupNode, path: &str) -> &'a mut GroupNode {
    let mut cur = root;
    let mut prefix = String::new();
    for seg in path.split('.').filter(|s| !s.is_empty()) {
        if !prefix.is_empty() {
            prefix.push('.');
        }
        prefix.push_str(seg);
        let idx = match cur.groups.iter().position(|g| g.name == seg) {
            Some(i) => i,
            None => {
                cur.groups.push(GroupNode { name: seg.to_string(), path: prefix.clone(), ..GroupNode::default() });
                cur.groups.len() - 1
            }
        };
        cur = &mut cur.groups[idx];
    }
    cur
}

/// The `$type` of a token: the type of its default-mode literal, or `None` for aliases and text.
pub fn declared_type(c: &TokenCollection, t: &Token) -> Option<TokenType> {
    let default = c.modes.first().map(|(m, _)| *m);
    let v = t.values.iter().find(|(m, _)| Some(*m) == default).or_else(|| t.values.first()).map(|(_, v)| v)?;
    TokenValue::token_type(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{ModeId, Rgba, TokenCollectionId};

    fn col() -> TokenCollection {
        let m = ModeId(1);
        let c = |name: &str, id: u64, r: f32| Token::new(TokenId(id), name, vec![(m, TokenValue::Color(Rgba::new(r, 0.0, 0.0, 1.0)))]);
        TokenCollection {
            id: TokenCollectionId(9),
            name: "c".into(),
            modes: vec![(m, "Light".into())],
            tokens: vec![c("base.red", 1, 1.0), c("base.blue", 2, 0.5), c("brand.red", 3, 0.25)],
            groups: vec![TokenGroup { path: "brand".into(), extends: Some("base".into()), description: None }],
        }
    }

    #[test]
    fn own_token_overrides_inherited() {
        let c = col();
        assert_eq!(lookup(&c, "brand.red").unwrap().id, TokenId(3));
        assert_eq!(lookup(&c, "brand.blue").unwrap().id, TokenId(2));
        assert!(lookup(&c, "brand.green").is_none());
    }

    #[test]
    fn extends_cycle_terminates() {
        let mut c = col();
        c.groups.push(TokenGroup { path: "base".into(), extends: Some("brand".into()), description: None });
        assert!(lookup(&c, "base.nope").is_none());
    }

    #[test]
    fn tree_groups_tokens() {
        let t = build_tree(&col());
        assert_eq!(t.groups.len(), 2);
        let brand = t.groups.iter().find(|g| g.name == "brand").unwrap();
        assert_eq!(brand.extends.as_deref(), Some("base"));
        assert_eq!(brand.tokens, vec![TokenId(3)]);
    }

    #[test]
    fn alias_braces_are_trimmed() {
        assert_eq!(alias_path("{a.b}"), "a.b");
        assert_eq!(alias_path("a.b"), "a.b");
    }
}
