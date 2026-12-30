//! Cycle detection for instances, symbols, components and token aliases (Req 6.5, 44.6).
//!
//! A *definition* is a component node or a symbol's root node. A definition depends on every
//! definition instanced anywhere inside its subtree. A cycle among those dependencies would make
//! instance resolution recurse forever.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{DocumentModel, TokenValue};
use crate::types::TokenId;
use crate::{NodeId, NodeKind};

/// The definition node an instance-like node points at, if any.
fn target_of(model: &DocumentModel, kind: &NodeKind) -> Option<NodeId> {
    match kind {
        NodeKind::Instance { component, .. } => Some(*component),
        NodeKind::SymbolInstance { symbol, .. } => model.symbols.iter().find(|s| s.id == *symbol).and_then(|s| s.root),
        _ => None,
    }
}

/// Definition dependencies: for each definition node `T`, the targets instanced inside `T`'s
/// subtree (including `T` itself).
fn dependencies(model: &DocumentModel) -> BTreeMap<NodeId, Vec<NodeId>> {
    // Every instance contributes an edge from each of its ancestors-or-self that is a target.
    let mut targets: BTreeSet<NodeId> = BTreeSet::new();
    let mut instances: Vec<(NodeId, NodeId)> = Vec::new();
    for n in model.graph.iter() {
        if let Some(t) = target_of(model, &n.kind) {
            targets.insert(t);
            instances.push((n.id, t));
        }
    }
    let mut deps: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for (inst, t) in instances {
        let mut cur = Some(inst);
        while let Some(id) = cur {
            if targets.contains(&id) || model.graph.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Component { .. })) {
                deps.entry(id).or_default().push(t);
            }
            cur = model.graph.get(id).and_then(|n| n.parent);
        }
    }
    deps
}

/// Find a definition that (transitively) instances itself. Returns one node on the cycle.
pub fn find_instance_cycle(model: &DocumentModel) -> Option<NodeId> {
    let deps = dependencies(model);
    // Iterative three-colour DFS.
    let mut state: BTreeMap<NodeId, u8> = BTreeMap::new(); // 1 = on stack, 2 = done
    for &start in deps.keys() {
        if state.contains_key(&start) {
            continue;
        }
        let mut stack: Vec<(NodeId, usize)> = vec![(start, 0)];
        state.insert(start, 1);
        while let Some(&mut (node, ref mut i)) = stack.last_mut() {
            let next = deps.get(&node).and_then(|v| v.get(*i)).copied();
            *i += 1;
            match next {
                Some(t) => match state.get(&t) {
                    Some(1) => return Some(t),
                    Some(_) => {}
                    None => {
                        state.insert(t, 1);
                        stack.push((t, 0));
                    }
                },
                None => {
                    state.insert(node, 2);
                    stack.pop();
                }
            }
        }
    }
    None
}

fn find_token(model: &DocumentModel, id: TokenId) -> Option<&crate::model::Token> {
    model.token_collections.iter().flat_map(|c| c.tokens.iter()).find(|t| t.id == id)
}

/// Whether making `token` an alias of `target` would create an alias cycle (including the
/// self-alias and a missing target, which resolution cannot satisfy either).
pub fn alias_would_cycle(model: &DocumentModel, token: TokenId, target: TokenId) -> bool {
    if token == target {
        return true;
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec![target];
    while let Some(cur) = stack.pop() {
        if cur == token {
            return true;
        }
        if !seen.insert(cur) {
            continue;
        }
        if let Some(t) = find_token(model, cur) {
            for (_, v) in &t.values {
                if let TokenValue::Alias(next) = v {
                    stack.push(*next);
                }
            }
        }
    }
    false
}

/// Find any token that is part of an alias cycle.
pub fn find_alias_cycle(model: &DocumentModel) -> Option<TokenId> {
    for t in model.token_collections.iter().flat_map(|c| c.tokens.iter()) {
        for (_, v) in &t.values {
            if let TokenValue::Alias(a) = v {
                if alias_would_cycle(model, t.id, *a) {
                    return Some(t.id);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Node, NodeKind};
    use crate::model::Token;
    use crate::types::{ModeId, VariantSel};
    use kurbo::Size;

    fn instance(component: NodeId) -> Node {
        Node::new("i", NodeKind::Instance {
            component,
            variant: VariantSel::default(),
            overrides: vec![],
            prop_values: vec![],
            slots: vec![],
        })
    }

    fn component() -> Node {
        Node::new("c", NodeKind::Component { variants: Default::default(), props: vec![], slots: vec![] })
    }

    #[test]
    fn detects_direct_and_indirect_instance_cycles() {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(1.0, 1.0))).unwrap();
        let a = m.graph.insert(ab, 0, component()).unwrap();
        let b = m.graph.insert(ab, 1, component()).unwrap();
        assert_eq!(find_instance_cycle(&m), None);
        m.graph.insert(a, 0, instance(b)).unwrap();
        assert_eq!(find_instance_cycle(&m), None);
        m.graph.insert(b, 0, instance(a)).unwrap();
        assert!(find_instance_cycle(&m).is_some());
    }

    #[test]
    fn detects_self_instance_and_symbol_cycle() {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(1.0, 1.0))).unwrap();
        let g = m.graph.insert(ab, 0, Node::group("g")).unwrap();
        let sym = m.add_symbol("S", Some(g));
        m.graph.insert(g, 0, Node::new("si", NodeKind::SymbolInstance { symbol: sym, tint: None, overrides: vec![] })).unwrap();
        assert!(find_instance_cycle(&m).is_some());
    }

    #[test]
    fn alias_cycles() {
        let mut m = DocumentModel::new();
        let c = m.add_token_collection("c");
        let mode = ModeId(100);
        let mk = |id: u64, v: TokenValue| Token::new(TokenId(id), format!("t{id}"), vec![(mode, v)]);
        let col = &mut m.token_collections[0];
        assert_eq!(col.id, c);
        col.tokens.push(mk(1, TokenValue::Number(1.0)));
        col.tokens.push(mk(2, TokenValue::Alias(TokenId(1))));
        assert!(alias_would_cycle(&m, TokenId(1), TokenId(2)));
        assert!(alias_would_cycle(&m, TokenId(1), TokenId(1)));
        assert!(!alias_would_cycle(&m, TokenId(2), TokenId(1)));
        assert_eq!(find_alias_cycle(&m), None);
    }
}
