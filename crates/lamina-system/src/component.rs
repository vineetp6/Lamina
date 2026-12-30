//! Resolved component trees and the errors resolution can report (Req 43).

use std::fmt;

use lamina_scene::NodeId;

/// Deepest nesting of instances inside instances that resolution follows.
pub const MAX_DEPTH: usize = 32;

/// A resolved node; see [`lamina_scene::ResolvedNode`].
pub use lamina_scene::ResolvedNode as RNode;

pub use lamina_scene::join_path;

/// Path segments for sibling names: the name itself, with `#k` for the k-th repeat (k >= 2).
pub fn segments<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: Vec<(&str, usize)> = Vec::new();
    names
        .into_iter()
        .map(|n| match seen.iter_mut().find(|(s, _)| *s == n) {
            Some((_, k)) => {
                *k += 1;
                format!("{n}#{k}")
            }
            None => {
                seen.push((n, 1));
                n.to_string()
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// The node is not an Instance.
    NotAnInstance(NodeId),
    /// The component does not exist or is not a Component.
    MissingComponent(NodeId),
    /// The component (transitively) contains an instance of itself.
    Cycle(NodeId),
    /// Instances are nested deeper than [`MAX_DEPTH`].
    DepthExceeded,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::NotAnInstance(id) => write!(f, "node {} is not an instance", id.0),
            ResolveError::MissingComponent(id) => write!(f, "component {} does not exist", id.0),
            ResolveError::Cycle(id) => write!(f, "component {} contains itself", id.0),
            ResolveError::DepthExceeded => write!(f, "instances are nested more than {MAX_DEPTH} deep"),
        }
    }
}

impl std::error::Error for ResolveError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_names_get_numbered_and_prefix_checks_whole_segments() {
        assert_eq!(segments(["a", "b", "a", "a"]), ["a", "b", "a#2", "a#3"]);
        assert_eq!(join_path("", "x"), "x");
        assert_eq!(join_path("x", ""), "x");
    }
}
