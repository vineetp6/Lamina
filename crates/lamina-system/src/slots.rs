//! Content slots (Req 43.6): named empty frames of a component that an instance fills.

use std::collections::BTreeMap;

use lamina_scene::{NodeKind, SlotDef, SlotFill};

use crate::component::{join_path, segments, RNode, ResolveError};
use crate::instance::Resolver;

/// Path of the frame that is the slot called `name`: the first Frame with that name, in
/// pre-order.
pub fn slot_path(root: &RNode, name: &str) -> Option<String> {
    if matches!(root.node.kind, NodeKind::Frame { .. }) && root.node.name == name {
        Some(root.path.clone())
    } else {
        root.children.iter().find_map(|c| slot_path(c, name))
    }
}

/// Append each fill's content to its slot frame. Fills for unknown slots, and fills whose
/// content node is gone, are ignored.
pub(crate) fn apply(r: &mut Resolver, root: &mut RNode, defs: &[SlotDef], fills: &[SlotFill]) -> Result<(), ResolveError> {
    for f in fills {
        let Some(content) = f.content.filter(|_| defs.iter().any(|d| d.name == f.slot)) else { continue };
        let Some(path) = slot_path(root, &f.slot) else { continue };
        let Some(slot) = root.find_mut(&path) else { continue };
        let taken = segments(slot.children.iter().map(|c| c.node.name.as_str()).chain(r.name_of(content)));
        let Some(seg) = taken.last() else { continue };
        let path = join_path(&slot.path, seg);
        if let Some(child) = r.build(content, &path, &BTreeMap::new())? {
            slot.children.push(child);
        }
    }
    Ok(())
}
