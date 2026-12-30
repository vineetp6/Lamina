//! Snapshot tests for the Inspect snippets (Req 54), plus the read-only guarantee.

use lamina_inspect::geom::resolve;
use lamina_inspect::{inspect_node, measure_nodes, token_rows};
use lamina_scene::kurbo::{Affine, Size};
use lamina_scene::lamina_geom::primitives::rounded_rectangle;
use lamina_scene::{
    Action, Annotation, AnnotationId, AnnotationKind, AnnotationStatus, AutoLayout, AxisSizing, ColumnSpec, DocumentModel, Easing,
    Effect, Fill, FillRule, Interaction, InteractionId, LayoutAlign, LayoutDirection, Node, NodeId, NodeKind, Padding, Rgba, Sizing,
    Stroke, TextContent, TextMode, Token, TokenBinding, TokenId, TokenValue, Track, Transition, Trigger, AutoSize, StoryId, BlendMode,
    Direction, ModeId,
};

struct Fixture {
    model: DocumentModel,
    card: NodeId,
    title: NodeId,
    button: NodeId,
    grid: NodeId,
    cell: NodeId,
}

fn fill(r: f32, g: f32, b: f32) -> Fill {
    Fill { color: Rgba::new(r, g, b, 1.0), rule: FillRule::NonZero }
}

fn fixture() -> Fixture {
    let mut m = DocumentModel::new();
    let col = m.add_token_collection("Brand");
    let mode = ModeId(m.alloc_entity_id());
    let tok = TokenId(m.alloc_entity_id());
    let c = m.token_collections.iter_mut().find(|c| c.id == col).unwrap();
    c.modes.push((mode, "Light".into()));
    c.tokens.push(Token::new(tok, "color.brand.primary", vec![(mode, TokenValue::Color(Rgba::new(0.1, 0.4, 0.9, 1.0)))]));

    let root = m.graph.root();
    let screen = m.graph.insert(root, 0, Node::artboard("Screen", Size::new(400.0, 600.0))).unwrap();

    let layout = AutoLayout {
        direction: LayoutDirection::Vertical,
        gap: 12.0,
        padding: 0.0,
        padding_sides: Some(Padding { top: 16.0, right: 24.0, bottom: 16.0, left: 24.0 }),
        cross_align: LayoutAlign::Center,
        ..AutoLayout::default()
    };
    let mut card = Node::new("Card", NodeKind::Frame { size: Size::new(360.0, 200.0), clip: true, constraints: None, layout: Some(layout) });
    card.transform = Affine::translate((20.0, 20.0));
    card.opacity = 0.8;
    card.blend = BlendMode::Multiply;
    card.appearance.fills.push(fill(0.0, 0.0, 0.0));
    card.appearance.effects.push(Effect::DropShadow { dx: 0.0, dy: 4.0, blur: 8.0, color: Rgba::new(0.0, 0.0, 0.0, 0.25) });
    card.bindings.push(TokenBinding { property: "fills.0".into(), token: tok });
    let card = m.graph.insert(screen, 0, card).unwrap();

    let mut title = Node::new("Title", NodeKind::TextFrame { story: StoryId(1), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None });
    let mut text = TextContent::new("Hello", TextMode::Area { size: Size::new(100.0, 24.0) });
    text.base.family = "Noto Sans".into();
    text.base.size = 18.0;
    text.paragraph.leading = Some(24.0);
    text.base.tracking = 25.0;
    title.text = Some(text);
    title.layout_item.width = AxisSizing::new(Sizing::Fill);
    let title = m.graph.insert(card, 0, title).unwrap();

    let sp = rounded_rectangle(lamina_scene::kurbo::Rect::new(0.0, 0.0, 120.0, 40.0), 8.0);
    let mut button = Node::vector_path("Button", vec![sp]);
    if let NodeKind::VectorPath { fill: f, stroke, .. } = &mut button.kind {
        *f = Some(fill(1.0, 1.0, 1.0));
        *stroke = Some(Stroke::new(Rgba::new(0.0, 0.0, 0.0, 1.0), 2.0));
    }
    button.layout_item.width = AxisSizing { mode: Sizing::Fixed(120.0), min: 80.0, max: Some(200.0) };
    button.layout_item.height = AxisSizing::new(Sizing::Fixed(40.0));
    let button = m.graph.insert(card, 1, button).unwrap();

    let grid_layout = AutoLayout {
        direction: LayoutDirection::Grid,
        gap: 8.0,
        padding: 4.0,
        columns: vec![Track::Fr(1.0), Track::Fr(1.0), Track::Fr(1.0)],
        rows: vec![Track::Fixed(40.0), Track::Auto],
        ..AutoLayout::default()
    };
    let mut grid = Node::new("Grid", NodeKind::Frame { size: Size::new(300.0, 200.0), clip: false, constraints: None, layout: Some(grid_layout) });
    grid.transform = Affine::translate((20.0, 300.0));
    let grid = m.graph.insert(screen, 1, grid).unwrap();
    let mut cell = Node::vector_path("Cell", vec![rounded_rectangle(lamina_scene::kurbo::Rect::new(0.0, 0.0, 50.0, 30.0), 0.0)]);
    cell.layout_item.column = 1;
    cell.layout_item.column_span = 2;
    cell.layout_item.height = AxisSizing::new(Sizing::Fill);
    let cell = m.graph.insert(grid, 0, cell).unwrap();

    let i1 = InteractionId(m.alloc_entity_id());
    let i2 = InteractionId(m.alloc_entity_id());
    let a1 = AnnotationId(m.alloc_entity_id());
    m.interactions.push(Interaction {
        id: i1,
        source: button,
        trigger: Trigger::Click,
        conditions: vec![],
        actions: vec![Action::NavigateTo(screen)],
        transition: Transition::SlideIn { direction: Direction::Left, duration_ms: 250, easing: Easing::CubicBezier { x1: 0.2, y1: 0.0, x2: 0.0, y2: 1.0 } },
    });
    m.interactions.push(Interaction {
        id: i2,
        source: button,
        trigger: Trigger::AfterDelay(500),
        conditions: vec![],
        actions: vec![Action::CloseOverlay],
        transition: Transition::Dissolve { duration_ms: 300, easing: Easing::Spring { mass: 1.0, stiffness: 170.0, damping: 26.0 } },
    });
    m.annotations.push(Annotation {
        id: a1,
        anchor: card,
        kind: AnnotationKind::ErrorState,
        text: "Show a red border when the form is invalid".into(),
        status: AnnotationStatus::Open,
        offset: (10.0, 5.0),
    });
    Fixture { model: m, card, title, button, grid, cell }
}

#[test]
fn css_of_a_layout_frame() {
    let f = fixture();
    insta::assert_snapshot!(inspect_node(&f.model, f.card).unwrap().css);
}

#[test]
fn css_of_text_in_flow() {
    let f = fixture();
    insta::assert_snapshot!(inspect_node(&f.model, f.title).unwrap().css);
}

#[test]
fn css_of_a_rounded_button() {
    let f = fixture();
    insta::assert_snapshot!(inspect_node(&f.model, f.button).unwrap().css);
}

#[test]
fn flexbox_and_grid_snippets() {
    let f = fixture();
    insta::assert_snapshot!("flexbox", inspect_node(&f.model, f.card).unwrap().layout_css.unwrap());
    insta::assert_snapshot!("grid", inspect_node(&f.model, f.grid).unwrap().layout_css.unwrap());
    assert!(inspect_node(&f.model, f.button).unwrap().layout_css.is_none());
}

#[test]
fn tailwind_classes() {
    let f = fixture();
    let out = [f.card, f.title, f.button, f.cell]
        .iter()
        .map(|id| inspect_node(&f.model, *id).unwrap().tailwind)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(out);
}

#[test]
fn svg_markup() {
    let f = fixture();
    let r = inspect_node(&f.model, f.button).unwrap();
    assert!(r.svg_error.is_none());
    insta::assert_snapshot!(r.svg.unwrap());
}

#[test]
fn motion_specs_from_interactions() {
    let f = fixture();
    let out: Vec<String> = inspect_node(&f.model, f.button)
        .unwrap()
        .motion
        .iter()
        .map(|m| {
            format!(
                "{} | {} | {}ms | {}\n{}\n{}\n{}\n{:?}",
                m.trigger,
                m.transition,
                m.duration_ms,
                m.easing,
                m.transition_css.clone().unwrap_or_default(),
                m.animation_css.clone().unwrap_or_default(),
                m.keyframes.clone().unwrap_or_default(),
                m.spring
            )
        })
        .collect();
    insta::assert_snapshot!(out.join("\n---\n"));
}

#[test]
fn token_bound_properties_show_the_token_path() {
    let f = fixture();
    let r = inspect_node(&f.model, f.card).unwrap();
    let fill = r.properties.iter().find(|p| p.property == "fills.0").unwrap();
    assert_eq!(fill.label, "color.brand.primary");
    assert_eq!(fill.raw, "#1a66e6");
    assert!(r.css.contains("/* color.brand.primary */"));
    assert!(r.tailwind.contains("bg-[color:var(--color-brand-primary)]"));
    assert_eq!(token_rows(&f.model, f.card).len(), 1);
}

#[test]
fn redlines_between_a_node_and_its_parent() {
    let f = fixture();
    let g = resolve(&f.model).graph;
    let m = measure_nodes(&g, f.title, f.title, false).unwrap();
    assert_eq!(m.target, f.card);
    // Left and right padding of the card, then top and bottom.
    assert!(m.redlines.iter().any(|l| (l.distance - 24.0).abs() < 1e-6));
    assert!(m.redlines.iter().any(|l| (l.distance - 16.0).abs() < 1e-6));
}

#[test]
fn inspecting_never_changes_the_document() {
    let f = fixture();
    let before = f.model.clone();
    for id in [f.card, f.title, f.button, f.grid, f.cell] {
        inspect_node(&f.model, id).unwrap();
    }
    assert_eq!(f.model, before);
}

#[test]
fn annotations_are_reported_with_a_world_position() {
    let f = fixture();
    let r = inspect_node(&f.model, f.card).unwrap();
    assert_eq!(r.annotations.len(), 1);
    assert_eq!((r.annotations[0].x, r.annotations[0].y), (30.0, 25.0));
    // The pin belongs to the card, so the card's children do not list it.
    assert!(inspect_node(&f.model, f.title).unwrap().annotations.is_empty());
}
