//! Component properties: Boolean, Text and Instance Swap (Req 43.5).

use std::collections::BTreeMap;

use lamina_scene::{apply_node_property, NodeId, PropDef, PropKind, PropValue};

use crate::component::RNode;

/// The value of `def` for an instance: its stored value, else the component default.
pub fn value_of<'a>(def: &'a PropDef, values: &'a [PropValue]) -> &'a str {
    values.iter().find(|v| v.name == def.name).map_or(def.default.as_str(), |v| v.value.as_str())
}

/// Component ids chosen by Instance Swap properties, keyed by the path of the nested instance.
pub fn swaps(defs: &[PropDef], values: &[PropValue]) -> BTreeMap<String, NodeId> {
    defs.iter()
        .filter(|d| d.kind == PropKind::InstanceSwap)
        .filter_map(|d| Some((d.target.clone(), NodeId(value_of(d, values).parse().ok()?))))
        .collect()
}

/// Apply Boolean (visibility) and Text properties to the resolved tree. A property whose target
/// is missing, or whose value does not fit the target, leaves the tree unchanged.
pub fn apply(root: &mut RNode, defs: &[PropDef], values: &[PropValue]) {
    for d in defs {
        let property = match d.kind {
            PropKind::Boolean => "visible",
            PropKind::Text => "text",
            PropKind::InstanceSwap => continue,
        };
        if let Some(n) = root.find_mut(&d.target) {
            // A rejected value is a stale or hand-edited property; the node keeps its content.
            let _ = apply_node_property(&mut n.node, property, value_of(d, values));
        }
    }
}
