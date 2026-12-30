//! Component, instance, variant, property, slot and diff behaviour (Req 43).

use lamina_scene::kurbo::Size;
use lamina_scene::{
    override_key, AutoLayout, Node, NodeId, NodeKind, Override, PropDef, PropKind, PropValue, SceneGraph, SlotDef, SlotFill,
    TextContent, TextMode, VariantDef, VariantMatrix, VariantSel,
};
use lamina_system::diff::{diff_component, diff_trees};
use lamina_system::instance::{resolve_component, resolve_instance};
use lamina_system::component::{ResolveError, MAX_DEPTH};

fn frame(name: &str) -> Node {
    Node::new(name, NodeKind::Frame { size: Size::new(10.0, 10.0), clip: false, constraints: None, layout: None })
}

fn slot_frame(name: &str) -> Node {
    let layout = Some(AutoLayout::default());
    Node::new(name, NodeKind::Frame { size: Size::new(10.0, 10.0), clip: false, constraints: None, layout })
}

fn component(name: &str) -> Node {
    Node::new(name, NodeKind::Component { variants: VariantMatrix::default(), props: vec![], slots: vec![] })
}

fn instance_of(name: &str, component: NodeId) -> Node {
    Node::new(
        name,
        NodeKind::Instance { component, variant: VariantSel::default(), overrides: vec![], prop_values: vec![], slots: vec![] },
    )
}

fn text_node(name: &str, s: &str) -> Node {
    let mut n = frame(name);
    n.text = Some(TextContent::new(s, TextMode::Point));
    n
}

struct Doc {
    g: SceneGraph,
    ab: NodeId,
}

fn doc() -> Doc {
    let mut g = SceneGraph::new();
    let root = g.root();
    let ab = g.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
    Doc { g, ab }
}

impl Doc {
    fn add(&mut self, parent: NodeId, n: Node) -> NodeId {
        let at = self.g.get(parent).unwrap().children.len();
        self.g.insert(parent, at, n).unwrap()
    }

    fn comp_mut(&mut self, c: NodeId) -> (&mut VariantMatrix, &mut Vec<PropDef>, &mut Vec<SlotDef>) {
        match &mut self.g.get_mut(c).unwrap().kind {
            NodeKind::Component { variants, props, slots } => (variants, props, slots),
            _ => panic!("not a component"),
        }
    }

    fn inst_mut(&mut self, i: NodeId) -> (&mut VariantSel, &mut Vec<Override>, &mut Vec<PropValue>, &mut Vec<SlotFill>) {
        match &mut self.g.get_mut(i).unwrap().kind {
            NodeKind::Instance { variant, overrides, prop_values, slots, .. } => (variant, overrides, prop_values, slots),
            _ => panic!("not an instance"),
        }
    }
}

/// Button component with "Label" text and "Icon" frame, plus one instance.
fn button() -> (Doc, NodeId, NodeId) {
    let mut d = doc();
    let comp = d.add(d.ab, component("Button"));
    d.add(comp, text_node("Label", "OK"));
    d.add(comp, frame("Icon"));
    let inst = d.add(d.ab, instance_of("Button 1", comp));
    (d, comp, inst)
}

#[test]
fn resolution_copies_the_component_and_follows_edits_to_it() {
    let (mut d, comp, inst) = button();
    let r = resolve_instance(&d.g, inst).unwrap();
    assert_eq!(r.children.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["Label", "Icon"]);
    assert_eq!(r.node.name, "Button 1");

    // Editing the main component shows up in the instance (Req 43.1).
    let label = d.g.get(comp).unwrap().children[0];
    d.g.get_mut(label).unwrap().opacity = 0.5;
    assert_eq!(resolve_instance(&d.g, inst).unwrap().find("Label").unwrap().node.opacity, 0.5);
}

#[test]
fn overrides_apply_and_reset_restores_the_main_component() {
    let (mut d, comp, inst) = button();
    let main_opacity = d.g.get(d.g.get(comp).unwrap().children[1]).unwrap().opacity;
    d.inst_mut(inst).1.push(Override { path: override_key("Icon", "opacity"), value: "0.25".into() });
    d.inst_mut(inst).1.push(Override { path: override_key("Label", "text"), value: "Cancel".into() });
    let r = resolve_instance(&d.g, inst).unwrap();
    assert_eq!(r.find("Icon").unwrap().node.opacity, 0.25);
    assert_eq!(r.find("Label").unwrap().node.text.as_ref().unwrap().text, "Cancel");

    // Reset Override removes the entry (Req 43.3).
    d.inst_mut(inst).1.retain(|o| o.path != override_key("Icon", "opacity"));
    let r = resolve_instance(&d.g, inst).unwrap();
    assert_eq!(r.find("Icon").unwrap().node.opacity, main_opacity);
    assert_eq!(r.find("Label").unwrap().node.text.as_ref().unwrap().text, "Cancel");
}

#[test]
fn variant_selection_picks_content_and_gaps_fall_back_to_the_base() {
    let mut d = doc();
    let comp = d.add(d.ab, component("Chip"));
    let rest = d.add(comp, frame("Rest variant"));
    d.add(rest, frame("RestShape"));
    let hover = d.add(comp, frame("Hover variant"));
    d.add(hover, frame("HoverShape"));
    let s = |a: &str, v: &str| (a.to_string(), v.to_string());
    {
        let (m, ..) = d.comp_mut(comp);
        m.axes = vec![("State".into(), vec!["Rest".into(), "Hover".into()]), ("Size".into(), vec!["S".into(), "L".into()])];
        m.variants = vec![
            VariantDef { selection: vec![s("State", "Rest"), s("Size", "S")], root: rest },
            VariantDef { selection: vec![s("State", "Hover"), s("Size", "S")], root: hover },
        ];
    }
    let inst = d.add(d.ab, instance_of("Chip 1", comp));
    let shape = |d: &Doc| resolve_instance(&d.g, inst).unwrap().children.iter().map(|c| c.path.clone()).collect::<Vec<_>>();
    assert_eq!(shape(&d), ["RestShape"]);
    d.inst_mut(inst).0.selection = vec![s("State", "Hover")];
    assert_eq!(shape(&d), ["HoverShape"]);
    // State=Hover, Size=L has no variant: a gap, so the shared (non-variant) content, which is empty.
    d.inst_mut(inst).0.selection = vec![s("State", "Hover"), s("Size", "L")];
    assert!(shape(&d).is_empty());
}

#[test]
fn nested_instances_resolve_and_outer_overrides_reach_inner_nodes() {
    let (mut d, button, _) = button();
    let card = d.add(d.ab, component("Card"));
    d.add(card, frame("Header"));
    d.add(card, instance_of("Action", button));
    let inst = d.add(d.ab, instance_of("Card 1", card));
    d.inst_mut(inst).1.push(Override { path: override_key("Action/Label", "text"), value: "Buy".into() });
    let r = resolve_instance(&d.g, inst).unwrap();
    assert!(r.find("Action/Icon").is_some());
    assert_eq!(r.find("Action/Label").unwrap().node.text.as_ref().unwrap().text, "Buy");
}

#[test]
fn nesting_deeper_than_the_limit_and_cycles_are_errors() {
    let mut d = doc();
    let mut prev = d.add(d.ab, component("C0"));
    d.add(prev, frame("leaf"));
    let mut chain = vec![prev];
    for i in 1..=MAX_DEPTH {
        let c = d.add(d.ab, component(&format!("C{i}")));
        d.add(c, instance_of("inner", prev));
        prev = c;
        chain.push(c);
    }
    // C32 sits 33 components deep (C32 .. C0).
    let top = d.add(d.ab, instance_of("top", prev));
    assert_eq!(resolve_instance(&d.g, top).unwrap_err(), ResolveError::DepthExceeded);
    // One level less is fine.
    let ok = d.add(d.ab, instance_of("ok", chain[MAX_DEPTH - 1]));
    assert!(resolve_instance(&d.g, ok).is_ok());

    // A component that holds an instance of itself.
    let a = d.add(d.ab, component("A"));
    d.add(a, instance_of("self", a));
    let i = d.add(d.ab, instance_of("a1", a));
    assert_eq!(resolve_instance(&d.g, i).unwrap_err(), ResolveError::Cycle(a));
}

#[test]
fn boolean_text_and_swap_properties() {
    let (mut d, button, _) = button();
    let alt = d.add(d.ab, component("Alt"));
    d.add(alt, frame("AltShape"));
    let card = d.add(d.ab, component("Card"));
    d.add(card, text_node("Title", "Hello"));
    d.add(card, frame("Badge"));
    d.add(card, instance_of("Action", button));
    {
        let (_, props, _) = d.comp_mut(card);
        props.push(PropDef { name: "Show badge".into(), default: "true".into(), kind: PropKind::Boolean, target: "Badge".into() });
        props.push(PropDef { name: "Title".into(), default: "Hello".into(), kind: PropKind::Text, target: "Title".into() });
        props.push(PropDef { name: "Action".into(), default: button.0.to_string(), kind: PropKind::InstanceSwap, target: "Action".into() });
    }
    let inst = d.add(d.ab, instance_of("Card 1", card));
    let r = resolve_instance(&d.g, inst).unwrap();
    assert!(r.find("Badge").unwrap().node.visible);
    assert!(r.find("Action/Label").is_some());

    let pv = |n: &str, v: &str| PropValue { name: n.into(), value: v.into() };
    *d.inst_mut(inst).2 = vec![pv("Show badge", "false"), pv("Title", "Bye"), pv("Action", &alt.0.to_string())];
    let r = resolve_instance(&d.g, inst).unwrap();
    assert!(!r.find("Badge").unwrap().node.visible);
    assert_eq!(r.find("Title").unwrap().node.text.as_ref().unwrap().text, "Bye");
    assert!(r.find("Action/AltShape").is_some() && r.find("Action/Label").is_none());
}

#[test]
fn slot_fills_are_inserted_without_detaching() {
    let mut d = doc();
    let card = d.add(d.ab, component("Card"));
    d.add(card, frame("Header"));
    d.add(card, slot_frame("Content"));
    d.comp_mut(card).2.push(SlotDef { name: "Content".into() });
    let inst = d.add(d.ab, instance_of("Card 1", card));
    let body = d.add(inst, frame("Body"));
    let extra = d.add(inst, frame("Body"));
    *d.inst_mut(inst).3 = vec![
        SlotFill { slot: "Content".into(), content: Some(body) },
        SlotFill { slot: "Content".into(), content: Some(extra) },
        SlotFill { slot: "Missing".into(), content: Some(extra) },
    ];
    let r = resolve_instance(&d.g, inst).unwrap();
    let slot = r.find("Content").unwrap();
    assert_eq!(slot.children.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["Content/Body", "Content/Body#2"]);
    // The instance still points at its component, and the slot in the main component stays empty.
    assert!(matches!(d.g.get(inst).unwrap().kind, NodeKind::Instance { component, .. } if component == card));
    assert!(resolve_component(&d.g, card, &VariantSel::default()).unwrap().find("Content").unwrap().children.is_empty());
}

#[test]
fn visual_diff_is_empty_for_identical_trees_and_names_changed_paths() {
    let (mut d, comp, inst) = button();
    let before = d.g.clone();
    let a = resolve_instance(&d.g, inst).unwrap();
    assert!(diff_trees(&a, &a.clone()).is_empty());
    assert!(diff_component(&before, &d.g, comp, &VariantSel::default()).unwrap().is_empty());

    let icon = d.g.get(comp).unwrap().children[1];
    d.g.get_mut(icon).unwrap().opacity = 0.1;
    d.add(comp, frame("New"));
    let mut changed = diff_component(&before, &d.g, comp, &VariantSel::default()).unwrap();
    changed.sort();
    assert_eq!(changed, ["Icon", "New"]);
}
