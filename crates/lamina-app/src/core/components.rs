//! Components bridge (Req 43): the component library, variant matrix, properties and slots of a
//! main Component, and the overrides, variant choice, property values and slot fills of an
//! Instance. Every edit is one undoable model command.

use std::collections::BTreeSet;

use lamina_doc::component_cmd::{
    CreateComponent, CreateInstance, DetachInstance, FillSlot, ResetOverride, SetComponentProp, SetOverride, SetVariant,
};
use lamina_doc::model_edit::ModelCommand;
use lamina_doc::CommandError;
use lamina_scene::kurbo::Affine;
use lamina_scene::{
    AutoLayout, DocumentModel, Node, NodeId, NodeKind, PropDef, PropKind, SlotDef, VariantDef, VariantMatrix, VariantSel,
    NODE_PROPERTIES,
};
use lamina_system::component::RNode;
use lamina_system::diff::diff_trees;
use lamina_system::instance::{resolve_component, resolve_instance};
use lamina_system::variant::gaps;
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, ModelProbe};
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// One axis and the value chosen on it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SelEntryDto {
    pub axis: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VariantAxisDto {
    pub name: String,
    pub values: Vec<String>,
}

/// A defined cell of the variant matrix. `root` is a child of the component that holds the content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VariantCellDto {
    pub selection: Vec<SelEntryDto>,
    pub root: NodeIdDto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PropKindDto {
    Boolean,
    Text,
    InstanceSwap,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PropDefDto {
    pub name: String,
    pub default: String,
    pub kind: PropKindDto,
    /// Path inside the component of the node the property controls.
    pub target: String,
}

/// The editable definition of a main Component.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComponentDefDto {
    pub axes: Vec<VariantAxisDto>,
    pub variants: Vec<VariantCellDto>,
    pub props: Vec<PropDefDto>,
    pub slots: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComponentDto {
    pub id: NodeIdDto,
    pub name: String,
    pub def: ComponentDefDto,
    /// Combinations of axis values that have no variant yet.
    pub gaps: Vec<Vec<SelEntryDto>>,
    pub instances: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OverrideDto {
    pub path: String,
    pub property: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PropValueDto {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SlotFillDto {
    pub slot: String,
    pub content: Option<NodeIdDto>,
}

/// A node inside the resolved instance, addressed by its path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ResolvedPathDto {
    pub path: String,
    pub name: String,
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComponentInstanceDto {
    pub id: NodeIdDto,
    pub component: NodeIdDto,
    pub component_name: String,
    pub variant: Vec<SelEntryDto>,
    /// The component's definition, so the panel can offer its axes, properties and slots.
    pub def: ComponentDefDto,
    /// Property values set on this instance. Others use the component default.
    pub props: Vec<PropValueDto>,
    pub overrides: Vec<OverrideDto>,
    pub fills: Vec<SlotFillDto>,
    /// The nodes inside the resolved instance an override can target.
    pub nodes: Vec<ResolvedPathDto>,
    /// Why the instance does not resolve, if it does not.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiffEntryDto {
    pub path: String,
    /// `changed`, `added` or `removed`.
    pub change: String,
}

/// Visual diff of a main Component against the state when the baseline was taken (Req 43.7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComponentDiffDto {
    pub has_baseline: bool,
    pub entries: Vec<DiffEntryDto>,
}

fn sel_out(sel: &[(String, String)]) -> Vec<SelEntryDto> {
    sel.iter().map(|(a, v)| SelEntryDto { axis: a.clone(), value: v.clone() }).collect()
}

fn sel_in(sel: &[SelEntryDto]) -> VariantSel {
    VariantSel { selection: sel.iter().map(|e| (e.axis.clone(), e.value.clone())).collect() }
}

fn kind_out(k: PropKind) -> PropKindDto {
    match k {
        PropKind::Boolean => PropKindDto::Boolean,
        PropKind::Text => PropKindDto::Text,
        PropKind::InstanceSwap => PropKindDto::InstanceSwap,
    }
}

fn kind_in(k: PropKindDto) -> PropKind {
    match k {
        PropKindDto::Boolean => PropKind::Boolean,
        PropKindDto::Text => PropKind::Text,
        PropKindDto::InstanceSwap => PropKind::InstanceSwap,
    }
}

type Def = (VariantMatrix, Vec<PropDef>, Vec<SlotDef>);

fn def_out(variants: &VariantMatrix, props: &[PropDef], slots: &[SlotDef]) -> Result<ComponentDefDto> {
    Ok(ComponentDefDto {
        axes: variants.axes.iter().map(|(n, v)| VariantAxisDto { name: n.clone(), values: v.clone() }).collect(),
        variants: variants
            .variants
            .iter()
            .map(|v| Ok(VariantCellDto { selection: sel_out(&v.selection), root: node_id_out(v.root)? }))
            .collect::<Result<_>>()?,
        props: props
            .iter()
            .map(|p| PropDefDto { name: p.name.clone(), default: p.default.clone(), kind: kind_out(p.kind), target: p.target.clone() })
            .collect(),
        slots: slots.iter().map(|s| s.name.clone()).collect(),
    })
}

fn def_in(d: &ComponentDefDto) -> Def {
    (
        VariantMatrix {
            axes: d.axes.iter().map(|a| (a.name.clone(), a.values.clone())).collect(),
            variants: d
                .variants
                .iter()
                .map(|v| VariantDef { selection: v.selection.iter().map(|e| (e.axis.clone(), e.value.clone())).collect(), root: node_id_in(v.root) })
                .collect(),
        },
        d.props
            .iter()
            .map(|p| PropDef { name: p.name.clone(), default: p.default.clone(), kind: kind_in(p.kind), target: p.target.clone() })
            .collect(),
        d.slots.iter().map(|s| SlotDef { name: s.clone() }).collect(),
    )
}

fn unique<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    names.into_iter().all(|n| !n.is_empty() && seen.insert(n))
}

/// Replaces the variant matrix, properties and slots of a main Component.
struct SetComponentDef {
    component: NodeId,
    def: Def,
    old: Option<Def>,
}

impl SetComponentDef {
    fn validate(&self, m: &DocumentModel) -> std::result::Result<(), CommandError> {
        let bad = |s: &str| Err(CommandError::Invalid(s.into()));
        let (matrix, props, slots) = &self.def;
        if !unique(matrix.axes.iter().map(|(n, _)| n.as_str())) {
            return bad("axis names must be unique and not empty");
        }
        if matrix.axes.iter().any(|(_, v)| !unique(v.iter().map(String::as_str))) {
            return bad("axis values must be unique and not empty");
        }
        let mut cells = BTreeSet::new();
        for v in &matrix.variants {
            let axes_ok = unique(v.selection.iter().map(|(a, _)| a.as_str()))
                && v.selection.iter().all(|(a, x)| matrix.axes.iter().any(|(n, vals)| n == a && vals.contains(x)));
            if !axes_ok {
                return bad("a variant uses an axis or value that is not in the matrix");
            }
            let mut key = v.selection.clone();
            key.sort();
            if !cells.insert(key) {
                return bad("two variants have the same values");
            }
            if m.graph.get(v.root).and_then(|n| n.parent) != Some(self.component) {
                return bad("a variant's content must be a direct child of the component");
            }
        }
        if !unique(props.iter().map(|p| p.name.as_str())) {
            return bad("property names must be unique and not empty");
        }
        if props.iter().any(|p| p.kind == PropKind::Boolean && p.default != "true" && p.default != "false") {
            return bad("a Boolean property defaults to true or false");
        }
        if !unique(slots.iter().map(|s| s.name.as_str())) {
            return bad("slot names must be unique and not empty");
        }
        Ok(())
    }
}

impl ModelCommand for SetComponentDef {
    fn apply(&mut self, m: &mut DocumentModel) -> lamina_doc::Result<()> {
        if !matches!(m.graph.get(self.component).map(|n| &n.kind), Some(NodeKind::Component { .. })) {
            return Err(CommandError::Invalid("the node is not a component".into()));
        }
        self.validate(m)?;
        if let Some(NodeKind::Component { variants, props, slots }) = m.graph.get_mut(self.component).map(|n| &mut n.kind) {
            let old = (std::mem::take(variants), std::mem::take(props), std::mem::take(slots));
            (*variants, *props, *slots) = self.def.clone();
            self.old = Some(old);
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> lamina_doc::Result<()> {
        let old = self.old.take().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        if let Some(NodeKind::Component { variants, props, slots }) = m.graph.get_mut(self.component).map(|n| &mut n.kind) {
            (*variants, *props, *slots) = old;
        }
        Ok(())
    }
}

fn collect_paths(r: &RNode, out: &mut BTreeSet<String>) {
    out.insert(r.path.clone());
    for c in &r.children {
        collect_paths(c, out);
    }
}

fn list_paths(r: &RNode, depth: u32, out: &mut Vec<ResolvedPathDto>) {
    out.push(ResolvedPathDto { path: r.path.clone(), name: r.node.name.clone(), depth });
    for c in &r.children {
        list_paths(c, depth + 1, out);
    }
}

impl AppCore {
    fn comp_in(&self, id: NodeIdDto) -> Result<NodeId> {
        let nid = node_id_in(id);
        match self.doc.graph.get(nid).map(|n| &n.kind) {
            Some(NodeKind::Component { .. }) => Ok(nid),
            _ => Err(BridgeError::invalid("the node is not a component")),
        }
    }

    fn comp_instance_in(&self, id: NodeIdDto) -> Result<NodeId> {
        let nid = node_id_in(id);
        match self.doc.graph.get(nid).map(|n| &n.kind) {
            Some(NodeKind::Instance { .. }) => Ok(nid),
            _ => Err(BridgeError::invalid("the node is not an instance")),
        }
    }

    fn comp_dto(&self, id: NodeId) -> Result<ComponentDto> {
        let g = &self.doc.graph;
        let n = g.get(id).ok_or_else(|| BridgeError::invalid("the component does not exist"))?;
        let NodeKind::Component { variants, props, slots } = &n.kind else {
            return Err(BridgeError::invalid("the node is not a component"));
        };
        let instances = g.iter().filter(|x| matches!(&x.kind, NodeKind::Instance { component, .. } if *component == id)).count();
        Ok(ComponentDto {
            id: node_id_out(id)?,
            name: n.name.clone(),
            def: def_out(variants, props, slots)?,
            gaps: gaps(variants).iter().map(|g| sel_out(g)).collect(),
            instances: u32::try_from(instances).unwrap_or(u32::MAX),
        })
    }

    /// The main components of the document.
    pub fn components_list(&self) -> Result<Vec<ComponentDto>> {
        let ids: Vec<NodeId> = self.doc.graph.iter().filter(|n| matches!(n.kind, NodeKind::Component { .. })).map(|n| n.id).collect();
        ids.into_iter().map(|id| self.comp_dto(id)).collect()
    }

    /// The node properties an override can set.
    pub fn override_properties(&self) -> Vec<String> {
        NODE_PROPERTIES.iter().map(|s| (*s).to_string()).collect()
    }

    /// Turns sibling nodes into a main Component.
    pub fn component_create(&mut self, ids: Vec<NodeIdDto>, name: String) -> Result<NodeIdDto> {
        let nodes: Vec<NodeId> = ids.into_iter().map(node_id_in).collect();
        let (probe, out) = ModelProbe::new(CreateComponent::new(nodes, name), |c: &CreateComponent| c.component_id());
        self.run_model_cmd(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the component was not created"))?;
        node_id_out(id)
    }

    /// Replaces the variant matrix, properties and slots of a main Component.
    pub fn component_edit(&mut self, id: NodeIdDto, def: ComponentDefDto) -> Result<()> {
        let comp = self.comp_in(id)?;
        self.run_model_cmd(Box::new(SetComponentDef { component: comp, def: def_in(&def), old: None }))
    }

    /// Places an Instance next to its component, at `(x, y)` in the parent's space.
    pub fn component_instance_create(&mut self, component: NodeIdDto, x: f64, y: f64) -> Result<NodeIdDto> {
        let comp = self.comp_in(component)?;
        if !(x.is_finite() && y.is_finite()) {
            return Err(BridgeError::invalid("the position must be finite"));
        }
        let (parent, name) = {
            let n = self.doc.graph.get(comp).ok_or_else(|| BridgeError::invalid("the component does not exist"))?;
            (n.parent.ok_or_else(|| BridgeError::invalid("the component has no parent"))?, n.name.clone())
        };
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let cmd = CreateInstance::new(comp, parent, index, name, Affine::translate((x, y)));
        let (probe, out) = ModelProbe::new(cmd, |c: &CreateInstance| c.instance_id());
        self.run_model_cmd(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the instance was not created"))?;
        node_id_out(id)
    }

    /// The state of one Instance.
    pub fn instance_get(&self, id: NodeIdDto) -> Result<ComponentInstanceDto> {
        let nid = self.comp_instance_in(id)?;
        let g = &self.doc.graph;
        let Some(NodeKind::Instance { component, variant, overrides, prop_values, slots }) = g.get(nid).map(|n| &n.kind) else {
            return Err(BridgeError::invalid("the node is not an instance"));
        };
        let comp = self.comp_dto(*component)?;
        let (nodes, error) = match resolve_instance(g, nid) {
            Ok(r) => {
                let mut out = Vec::new();
                list_paths(&r, 0, &mut out);
                (out, None)
            }
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        Ok(ComponentInstanceDto {
            id,
            component: comp.id,
            component_name: comp.name,
            variant: sel_out(&variant.selection),
            def: comp.def,
            props: prop_values.iter().map(|p| PropValueDto { name: p.name.clone(), value: p.value.clone() }).collect(),
            overrides: overrides
                .iter()
                .filter_map(|o| lamina_scene::split_override_key(&o.path).map(|(p, k)| OverrideDto { path: p.into(), property: k.into(), value: o.value.clone() }))
                .collect(),
            fills: slots
                .iter()
                .map(|f| Ok(SlotFillDto { slot: f.slot.clone(), content: f.content.map(node_id_out).transpose()? }))
                .collect::<Result<_>>()?,
            nodes,
            error,
        })
    }

    pub fn instance_variant_set(&mut self, id: NodeIdDto, selection: Vec<SelEntryDto>) -> Result<()> {
        let nid = self.comp_instance_in(id)?;
        self.run_model_cmd(Box::new(SetVariant::new(nid, sel_in(&selection))))
    }

    pub fn instance_override_set(&mut self, id: NodeIdDto, path: String, property: String, value: String) -> Result<()> {
        let nid = self.comp_instance_in(id)?;
        self.run_model_cmd(Box::new(SetOverride::new(nid, path, property, value)))
    }

    /// Reset Override: the property follows the main component again (Req 43.3).
    pub fn instance_override_reset(&mut self, id: NodeIdDto, path: String, property: String) -> Result<()> {
        let nid = self.comp_instance_in(id)?;
        self.run_model_cmd(Box::new(ResetOverride::new(nid, path, property)))
    }

    pub fn instance_prop_set(&mut self, id: NodeIdDto, name: String, value: String) -> Result<()> {
        let nid = self.comp_instance_in(id)?;
        self.run_model_cmd(Box::new(SetComponentProp::new(nid, name, value)))
    }

    /// Puts a new auto-layout frame into a slot, so the slot holds arbitrary content (Req 43.6).
    pub fn instance_slot_fill(&mut self, id: NodeIdDto, slot: String) -> Result<NodeIdDto> {
        let nid = self.comp_instance_in(id)?;
        let frame = Node::new(
            "Slot content",
            NodeKind::Frame { size: lamina_scene::kurbo::Size::new(120.0, 40.0), clip: false, constraints: None, layout: Some(AutoLayout::default()) },
        );
        let (probe, out) = ModelProbe::new(FillSlot::new(nid, slot, frame), |c: &FillSlot| c.content_id());
        self.run_model_cmd(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the slot was not filled"))?;
        node_id_out(id)
    }

    /// Replaces an Instance by plain nodes holding what it showed. Returns the new group.
    pub fn instance_detach(&mut self, id: NodeIdDto) -> Result<NodeIdDto> {
        let nid = self.comp_instance_in(id)?;
        let resolved = resolve_instance(&self.doc.graph, nid).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let (probe, out) = ModelProbe::new(DetachInstance::new(nid, resolved), |c: &DetachInstance| c.group_id());
        self.run_model_cmd(Box::new(probe))?;
        let group = take(&out).flatten().ok_or_else(|| BridgeError::internal("the instance was not detached"))?;
        node_id_out(group)
    }

    /// Compares a main component with its state when the baseline was taken. With `reset`, or
    /// when there is no baseline yet, the current state becomes the baseline.
    pub fn component_diff(&mut self, id: NodeIdDto, variant: Vec<SelEntryDto>, reset: bool) -> Result<ComponentDiffDto> {
        let comp = self.comp_in(id)?;
        if reset || !self.ux.diff_base.contains_key(&comp) {
            self.ux.diff_base.insert(comp, self.doc.graph.clone());
            return Ok(ComponentDiffDto { has_baseline: false, entries: Vec::new() });
        }
        let sel = sel_in(&variant);
        let (Some(base), after) = (self.ux.diff_base.get(&comp), &self.doc.graph) else {
            return Ok(ComponentDiffDto { has_baseline: false, entries: Vec::new() });
        };
        let before = resolve_component(base, comp, &sel).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let now = resolve_component(after, comp, &sel).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let (mut old_paths, mut new_paths) = (BTreeSet::new(), BTreeSet::new());
        collect_paths(&before, &mut old_paths);
        collect_paths(&now, &mut new_paths);
        let entries = diff_trees(&before, &now)
            .into_iter()
            .map(|path| {
                let change = match (old_paths.contains(&path), new_paths.contains(&path)) {
                    (true, false) => "removed",
                    (false, true) => "added",
                    _ => "changed",
                };
                DiffEntryDto { path, change: change.into() }
            })
            .collect();
        Ok(ComponentDiffDto { has_baseline: true, entries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A component "Button" made of frames "Label" and "Icon", and its id.
    fn setup() -> (AppCore, NodeIdDto, Vec<NodeIdDto>) {
        let mut c = AppCore::new();
        let ab = c.ux_first_artboard();
        let label = c.ux_new_frame(ab, 80.0, 20.0);
        let icon = c.ux_new_frame(ab, 20.0, 20.0);
        let comp = c.component_create(vec![label, icon], "Button".into()).unwrap();
        (c, comp, vec![label, icon])
    }

    #[test]
    fn definition_edit_validates_and_instances_resolve_with_overrides() {
        let (mut c, comp, kids) = setup();
        let mut def = c.components_list().unwrap()[0].def.clone();
        def.axes = vec![VariantAxisDto { name: "State".into(), values: vec!["Rest".into(), "Hover".into()] }];
        def.variants = vec![VariantCellDto { selection: vec![SelEntryDto { axis: "State".into(), value: "Rest".into() }], root: kids[0] }];
        def.props = vec![PropDefDto { name: "Show icon".into(), default: "true".into(), kind: PropKindDto::Boolean, target: "Icon".into() }];
        def.slots = vec!["Content".into()];
        let mut bad = def.clone();
        bad.variants[0].root = 99_999;
        assert!(c.component_edit(comp, bad).is_err());
        c.component_edit(comp, def.clone()).unwrap();
        let listed = c.components_list().unwrap();
        assert_eq!(listed[0].gaps.len(), 1, "Hover has no variant yet");

        let inst = c.component_instance_create(comp, 10.0, 10.0).unwrap();
        assert_eq!(c.components_list().unwrap()[0].instances, 1);
        c.instance_variant_set(inst, vec![SelEntryDto { axis: "State".into(), value: "Rest".into() }]).unwrap();
        assert!(c.instance_variant_set(inst, vec![SelEntryDto { axis: "State".into(), value: "Nope".into() }]).is_err());
        c.instance_prop_set(inst, "Show icon".into(), "false".into()).unwrap();
        c.instance_override_set(inst, "Label".into(), "opacity".into(), "0.5".into()).unwrap();
        let got = c.instance_get(inst).unwrap();
        assert_eq!(got.overrides.len(), 1);
        assert!(got.error.is_none() && !got.nodes.is_empty());
        c.instance_override_reset(inst, "Label".into(), "opacity".into()).unwrap();
        assert!(c.instance_get(inst).unwrap().overrides.is_empty());

        let slot = c.instance_slot_fill(inst, "Content".into()).unwrap();
        assert_eq!(c.instance_get(inst).unwrap().fills[0].content, Some(slot));
        assert!(c.instance_slot_fill(inst, "Nope".into()).is_err());

        let group = c.instance_detach(inst).unwrap();
        assert!(c.instance_get(inst).is_err());
        assert!(c.document().graph.get(node_id_in(group)).is_some());
        c.undo().unwrap();
        assert!(c.instance_get(inst).is_ok());
    }

    #[test]
    fn diff_reports_changes_against_the_baseline() {
        let (mut c, comp, kids) = setup();
        let first = c.component_diff(comp, vec![], false).unwrap();
        assert!(!first.has_baseline);
        assert!(c.component_diff(comp, vec![], false).unwrap().entries.is_empty());
        c.set_node_property(kids[0], &crate::dto::NodePropertyDto::Opacity { value: 0.3 }).unwrap();
        let d = c.component_diff(comp, vec![], false).unwrap();
        assert!(d.has_baseline && d.entries.iter().any(|e| e.change == "changed"));
        assert!(c.component_diff(comp, vec![], true).unwrap().entries.is_empty());
    }
}
