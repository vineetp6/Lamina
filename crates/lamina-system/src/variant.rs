//! Variant Matrix lookups (Req 43.4).

use std::collections::BTreeSet;

use lamina_scene::{NodeId, SceneGraph, VariantDef, VariantMatrix, VariantSel};

/// The value used for each axis: the selected one if it is a valid axis value, else the axis'
/// first value.
pub fn effective_selection(m: &VariantMatrix, sel: &VariantSel) -> Vec<(String, String)> {
    m.axes
        .iter()
        .filter_map(|(axis, values)| {
            let picked = sel.selection.iter().find(|(a, _)| a == axis).map(|(_, v)| v);
            let value = picked.filter(|v| values.contains(v)).or(values.first())?;
            Some((axis.clone(), value.clone()))
        })
        .collect()
}

/// The variant matching `sel`, or `None` when that combination is a gap. A variant that does
/// not mention an axis matches every value of it.
pub fn find_variant<'a>(m: &'a VariantMatrix, sel: &VariantSel) -> Option<&'a VariantDef> {
    let eff = effective_selection(m, sel);
    if eff.is_empty() {
        return None;
    }
    m.variants.iter().find(|v| {
        eff.iter().all(|(axis, value)| v.selection.iter().find(|(a, _)| a == axis).is_none_or(|(_, x)| x == value))
    })
}

/// Combinations of axis values that have no variant (shown as gaps in the matrix).
pub fn gaps(m: &VariantMatrix) -> Vec<Vec<(String, String)>> {
    if m.axes.is_empty() || m.axes.iter().any(|(_, v)| v.is_empty()) {
        return Vec::new();
    }
    let mut combos: Vec<Vec<(String, String)>> = vec![Vec::new()];
    for (axis, values) in &m.axes {
        combos = combos
            .into_iter()
            .flat_map(|c| {
                values.iter().map(move |v| {
                    let mut c = c.clone();
                    c.push((axis.clone(), v.clone()));
                    c
                })
            })
            .collect();
    }
    combos
        .into_iter()
        .filter(|c| !m.variants.iter().any(|v| c.iter().all(|(a, x)| v.selection.iter().find(|(va, _)| va == a).is_none_or(|(_, vx)| vx == x))))
        .collect()
}

/// The nodes a component draws for `sel`: the children of the matching variant's root, or, when
/// the combination is a gap or there is no matrix, the children that are not variant roots.
pub fn content_ids(g: &SceneGraph, component: NodeId, m: &VariantMatrix, sel: &VariantSel) -> Vec<NodeId> {
    if let Some(root) = find_variant(m, sel).and_then(|v| g.get(v.root)) {
        return root.children.clone();
    }
    let roots: BTreeSet<NodeId> = m.variants.iter().map(|v| v.root).collect();
    g.get(component).map(|c| c.children.iter().copied().filter(|id| !roots.contains(id)).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matrix() -> VariantMatrix {
        let s = |a: &str, v: &str| (a.to_string(), v.to_string());
        VariantMatrix {
            axes: vec![
                ("State".into(), vec!["Rest".into(), "Hover".into()]),
                ("Size".into(), vec!["S".into(), "L".into()]),
            ],
            variants: vec![
                VariantDef { selection: vec![s("State", "Rest"), s("Size", "S")], root: NodeId(1) },
                VariantDef { selection: vec![s("State", "Hover"), s("Size", "S")], root: NodeId(2) },
                VariantDef { selection: vec![s("State", "Rest"), s("Size", "L")], root: NodeId(3) },
            ],
        }
    }

    #[test]
    fn lookup_defaults_to_first_values_and_gaps_are_listed() {
        let m = matrix();
        assert_eq!(find_variant(&m, &VariantSel::default()).unwrap().root, NodeId(1));
        let sel = VariantSel { selection: vec![("State".into(), "Hover".into()), ("Size".into(), "S".into())] };
        assert_eq!(find_variant(&m, &sel).unwrap().root, NodeId(2));
        let gap = VariantSel { selection: vec![("State".into(), "Hover".into()), ("Size".into(), "L".into())] };
        assert!(find_variant(&m, &gap).is_none());
        assert_eq!(gaps(&m), vec![vec![("State".to_string(), "Hover".to_string()), ("Size".to_string(), "L".to_string())]]);
    }
}
