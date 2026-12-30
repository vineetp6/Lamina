//! Token bindings before drawing (Req 44.5). The scene builder draws the graph this returns,
//! so bound properties show the value of the active mode while the stored document keeps only
//! the binding.

use std::borrow::Cow;

use lamina_scene::{DocumentModel, NodeId, SceneGraph};
use lamina_system::bindings::BindingResolver;
use lamina_system::resolve::TokenError;

/// The graph to draw: the document graph itself when nothing is bound, otherwise a copy with
/// the resolved token values applied. Failed bindings keep their previous value in the
/// resolver and are returned as errors.
pub fn graph_with_tokens<'a>(
    model: &'a DocumentModel,
    resolver: &mut BindingResolver,
) -> (Cow<'a, SceneGraph>, Vec<(NodeId, TokenError)>) {
    match resolver.bound_graph(model) {
        (Some(g), errors) => (Cow::Owned(g), errors),
        (None, errors) => (Cow::Borrowed(&model.graph), errors),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{ModeId, Node, NodeKind, Rgba, Token, TokenBinding, TokenId, TokenValue};

    #[test]
    fn unbound_documents_are_not_copied_and_bound_ones_show_the_token() {
        let mut m = DocumentModel::new();
        let mut r = BindingResolver::new();
        assert!(matches!(graph_with_tokens(&m, &mut r).0, Cow::Borrowed(_)));

        m.add_token_collection("T");
        let mode = ModeId(600);
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        m.token_collections[0].modes.push((mode, "Light".into()));
        m.token_collections[0].tokens.push(Token::new(TokenId(601), "c", vec![(mode, TokenValue::Color(red))]));
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        let mut p = Node::vector_path("p", vec![]);
        p.bindings.push(TokenBinding { property: "fill".into(), token: TokenId(601) });
        let p = m.graph.insert(ab, 0, p).unwrap();

        let (g, errs) = graph_with_tokens(&m, &mut r);
        assert!(errs.is_empty());
        assert!(matches!(&g.get(p).unwrap().kind, NodeKind::VectorPath { fill: Some(f), .. } if f.color == red));
        // The stored document is unchanged.
        assert!(matches!(&m.graph.get(p).unwrap().kind, NodeKind::VectorPath { fill: None, .. }));
    }
}
