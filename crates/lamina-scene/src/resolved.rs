//! A resolved Component instance: the tree an Instance draws (Req 43).
//!
//! The type lives here, next to the node model, so that the editing commands (which do not
//! depend on `lamina-system`) can accept a resolved tree, for example to detach an Instance.

use crate::Node;

/// One node of a resolved instance. `path` is relative to the resolved root, which has the
/// empty path. Segments are node names; a repeated sibling name gets `#2`, `#3`, ... appended.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedNode {
    pub path: String,
    /// A copy of the source node. `children` is empty and `parent` is `None`. The `id` is the
    /// id of the source node, so copies of one node share it.
    pub node: Node,
    pub children: Vec<ResolvedNode>,
}

/// Whether `prefix` is `path` or one of its ancestors.
fn is_prefix(prefix: &str, path: &str) -> bool {
    path == prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}

/// Join two relative paths.
pub fn join_path(base: &str, rest: &str) -> String {
    match (base.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (_, true) => base.to_string(),
        _ => format!("{base}/{rest}"),
    }
}

impl ResolvedNode {
    /// The node at `path`, if any.
    pub fn find(&self, path: &str) -> Option<&ResolvedNode> {
        if self.path == path {
            return Some(self);
        }
        self.children.iter().find(|c| is_prefix(&c.path, path)).and_then(|c| c.find(path))
    }

    pub fn find_mut(&mut self, path: &str) -> Option<&mut ResolvedNode> {
        if self.path == path {
            return Some(self);
        }
        self.children.iter_mut().find(|c| is_prefix(&c.path, path)).and_then(|c| c.find_mut(path))
    }

    /// Number of nodes in the tree.
    pub fn count(&self) -> usize {
        1 + self.children.iter().map(ResolvedNode::count).sum::<usize>()
    }

    /// Put `base` in front of every path in the tree.
    pub fn prefix_paths(&mut self, base: &str) {
        self.path = join_path(base, &self.path);
        for c in &mut self.children {
            c.prefix_paths(base);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_matches_whole_segments_only() {
        let leaf = |p: &str| ResolvedNode { path: p.into(), node: Node::group(p), children: vec![] };
        let mut a = leaf("A");
        a.children.push(leaf("A/b"));
        let root = ResolvedNode { path: String::new(), node: Node::group("r"), children: vec![a, leaf("A#2")] };
        assert_eq!(root.find("A/b").unwrap().path, "A/b");
        assert_eq!(root.find("A#2").unwrap().path, "A#2");
        assert!(root.find("A/c").is_none());
        assert_eq!(root.count(), 4);
    }
}
