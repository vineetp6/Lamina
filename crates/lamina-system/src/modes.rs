//! Token modes (Req 44.4): Light, Dark, High-Contrast and any other mode of a collection.
//! A node uses the mode of the nearest ancestor (or itself) whose `mode_override` names the
//! collection. Without one it uses the collection's first mode.

use lamina_scene::{DocumentModel, ModeId, NodeId, TokenCollection, TokenCollectionId};

pub const LIGHT: &str = "Light";
pub const DARK: &str = "Dark";
pub const HIGH_CONTRAST: &str = "High-Contrast";

/// The first mode of the collection.
pub fn default_mode(c: &TokenCollection) -> Option<ModeId> {
    c.modes.first().map(|(m, _)| *m)
}

pub fn mode_named(c: &TokenCollection, name: &str) -> Option<ModeId> {
    c.modes.iter().find(|(_, n)| n == name).map(|(m, _)| *m)
}

/// The mode `node` uses for `collection`. `None` when the collection does not exist or has
/// no modes. An override that names a removed mode is skipped.
pub fn effective_mode(model: &DocumentModel, node: NodeId, collection: TokenCollectionId) -> Option<ModeId> {
    let c = model.token_collections.iter().find(|c| c.id == collection)?;
    let mut cur = Some(node);
    while let Some(id) = cur {
        let n = model.graph.get(id)?;
        if let Some(r) = n.mode_override {
            if r.collection == collection && c.modes.iter().any(|(m, _)| *m == r.mode) {
                return Some(r.mode);
            }
        }
        cur = n.parent;
    }
    default_mode(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{ModeRef, Node};

    #[test]
    fn nearest_ancestor_override_wins() {
        let mut m = DocumentModel::new();
        let col = m.add_token_collection("c");
        let (light, dark) = (ModeId(500), ModeId(501));
        m.token_collections[0].modes = vec![(light, LIGHT.into()), (dark, DARK.into())];
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        let g = m.graph.insert(ab, 0, Node::group("g")).unwrap();
        let leaf = m.graph.insert(g, 0, Node::group("leaf")).unwrap();
        assert_eq!(effective_mode(&m, leaf, col), Some(light));
        m.graph.get_mut(ab).unwrap().mode_override = Some(ModeRef { collection: col, mode: dark });
        assert_eq!(effective_mode(&m, leaf, col), Some(dark));
        m.graph.get_mut(g).unwrap().mode_override = Some(ModeRef { collection: col, mode: light });
        assert_eq!(effective_mode(&m, leaf, col), Some(light));
        assert_eq!(effective_mode(&m, leaf, lamina_scene::TokenCollectionId(9999)), None);
    }
}
