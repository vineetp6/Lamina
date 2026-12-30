use lamina_scene::kurbo::Size;
use lamina_scene::{
    AutoLayout, AxisSizing, ColumnSpec, DocumentModel, Fill, FillRule, Node, NodeId, NodeKind, Rgba, Sizing, StoryId, TextContent,
    TextMode, Trigger,
};

use crate::order::{focus_order, reading_order, WritingDirection};
use crate::*;

fn rgba(r: f32, g: f32, b: f32) -> Rgba {
    Rgba::new(r, g, b, 1.0)
}

fn frame(w: f64, h: f64) -> Node {
    Node::new("F", NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: None })
}

fn filled(mut n: Node, c: Rgba) -> Node {
    n.appearance.fills.push(Fill { color: c, rule: FillRule::NonZero });
    n
}

fn text(s: &str, size: f64, color: Rgba, area: (f64, f64)) -> Node {
    let mut n = Node::new("T", NodeKind::TextFrame { story: StoryId(1), column: ColumnSpec::default(), auto_size: Default::default(), thread_next: None });
    let mut t = TextContent::new(s, TextMode::Area { size: Size::new(area.0, area.1) });
    t.base.size = size;
    t.base.fill = color;
    n.text = Some(t);
    n
}

fn at(mut n: Node, x: f64, y: f64) -> Node {
    n.transform = lamina_scene::kurbo::Affine::translate((x, y));
    n
}

struct Doc {
    m: DocumentModel,
    board: NodeId,
}

fn doc() -> Doc {
    let mut m = DocumentModel::new();
    let root = m.graph.root();
    let board = m.graph.insert(root, 0, Node::artboard("A", Size::new(600.0, 400.0))).unwrap();
    Doc { m, board }
}

impl Doc {
    fn add(&mut self, parent: NodeId, n: Node) -> NodeId {
        let at = self.m.graph.get(parent).unwrap().children.len();
        self.m.graph.insert(parent, at, n).unwrap()
    }
    fn issues(&self, rule: Rule) -> Vec<A11yIssue> {
        audit(&self.m, &A11yOptions::default()).into_iter().filter(|i| i.rule == rule).collect()
    }
}

#[test]
fn black_text_on_white_passes_and_light_grey_fails_with_a_fix() {
    let mut d = doc();
    let ok = d.add(d.board, text("Hello", 16.0, Rgba::BLACK, (200.0, 40.0)));
    let bad = d.add(d.board, at(text("Hello", 16.0, rgba(0.7, 0.7, 0.7), (200.0, 40.0)), 0.0, 100.0));
    let found = d.issues(Rule::TextContrast);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].node, Some(bad));
    assert_ne!(found[0].node, Some(ok));
    let Some(Suggestion { fix: Some(Fix::SetTextFill { color, .. }), .. }) = &found[0].suggestion else { panic!("no fix") };
    let ratio = lamina_color::contrast_ratio(contrast::rgb_of(*color), lamina_color::Rgb::WHITE);
    assert!(ratio >= 4.5, "suggested colour has {ratio}");
}

#[test]
fn background_is_the_nearest_painted_node_behind_the_text() {
    let mut d = doc();
    let dark = d.add(d.board, filled(frame(200.0, 100.0), rgba(0.05, 0.05, 0.2)));
    let t = d.add(dark, text("Hello", 16.0, Rgba::BLACK, (150.0, 40.0)));
    let found = d.issues(Rule::TextContrast);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].node, Some(t));
    // Light text on the same panel passes.
    d.m.graph.get_mut(t).unwrap().text.as_mut().unwrap().base.fill = Rgba::new(1.0, 1.0, 1.0, 1.0);
    assert!(d.issues(Rule::TextContrast).is_empty());
}

#[test]
fn large_text_uses_the_lower_threshold_and_aaa_the_higher() {
    let mut d = doc();
    let grey = rgba(0.58, 0.58, 0.58); // about 3.1:1 on white
    let small = d.add(d.board, text("Hello", 16.0, grey, (200.0, 40.0)));
    let big = d.add(d.board, at(text("Hello", 24.0, grey, (200.0, 60.0)), 0.0, 100.0));
    let nodes: Vec<_> = d.issues(Rule::TextContrast).iter().filter_map(|i| i.node).collect();
    assert_eq!(nodes, vec![small], "24 px is 18 pt, large text needs only 3:1");
    let aaa = A11yOptions { contrast_level: ContrastLevel::Aaa, ..A11yOptions::default() };
    let nodes: Vec<_> = audit(&d.m, &aaa).iter().filter(|i| i.rule == Rule::TextContrast).filter_map(|i| i.node).collect();
    assert!(nodes.contains(&small) && nodes.contains(&big));
}

#[test]
fn text_on_an_image_is_reported_for_manual_review() {
    let mut d = doc();
    let mut img = Node::new("img", NodeKind::RasterLayer { image: lamina_scene::BlobRef("b".into()), tiles: lamina_scene::TileMeta { width: 300, height: 200, tile_size: 256 }, alpha_lock: false });
    img.a11y.decorative = true;
    d.add(d.board, img);
    d.add(d.board, text("Hello", 16.0, Rgba::BLACK, (100.0, 30.0)));
    let found = d.issues(Rule::TextContrast);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].severity, Severity::Info);
}

fn button(w: f64, h: f64, x: f64, y: f64) -> Node {
    let mut n = at(filled(frame(w, h), rgba(0.1, 0.2, 0.6)), x, y);
    n.a11y.role = Some("Button".into());
    n.a11y.alt = Some("Go".into());
    n
}

#[test]
fn small_targets_need_the_spacing_exception() {
    let mut d = doc();
    let lone = d.add(d.board, button(16.0, 16.0, 300.0, 300.0));
    let a = d.add(d.board, button(16.0, 16.0, 0.0, 0.0));
    let b = d.add(d.board, button(16.0, 16.0, 20.0, 0.0));
    let found: Vec<_> = d.issues(Rule::TargetSize).iter().filter_map(|i| i.node).collect();
    assert!(!found.contains(&lone), "24 px circle is clear of every other target");
    assert!(found.contains(&a) && found.contains(&b));
    // Move b away: 8 + 16 gap puts the circle centres 40 px apart.
    d.m.graph.get_mut(b).unwrap().transform = lamina_scene::kurbo::Affine::translate((40.0, 0.0));
    assert!(d.issues(Rule::TargetSize).is_empty());
}

#[test]
fn target_size_levels_and_css_scale() {
    let mut d = doc();
    let n = d.add(d.board, button(30.0, 30.0, 10.0, 10.0));
    assert!(d.issues(Rule::TargetSize).is_empty());
    let opts = A11yOptions { target_enhanced: true, target_mobile: true, ..A11yOptions::default() };
    let rules: Vec<_> = audit(&d.m, &opts).into_iter().filter(|i| i.node == Some(n)).map(|i| i.rule).collect();
    assert!(rules.contains(&Rule::TargetSizeEnhanced) && rules.contains(&Rule::TargetSizeMobile));
    // At half a CSS px per unit the same box is 15 px and fails the minimum.
    d.add(d.board, button(30.0, 30.0, 50.0, 10.0));
    let half = A11yOptions { css_per_unit: 0.5, ..opts };
    let found = audit(&d.m, &half);
    let fail = found.iter().find(|i| i.rule == Rule::TargetSize).expect("below 24");
    let Some(Suggestion { fix: Some(Fix::SetMinSize { width, .. }), .. }) = &fail.suggestion else { panic!("no fix") };
    assert!((width - 48.0).abs() < 1e-9, "24 px is 48 units at 0.5 px per unit");
}

#[test]
fn interactions_make_a_node_a_target() {
    let mut d = doc();
    let n = d.add(d.board, filled(frame(10.0, 10.0), rgba(0.1, 0.2, 0.6)));
    d.m.add_interaction(n, Trigger::Click, lamina_scene::Action::Back);
    let found = d.issues(Rule::TargetSize);
    // Alone, so the spacing exception holds.
    assert!(found.is_empty());
    let m = &d.m;
    let info = SceneInfo::new(m, Rgba::new(1.0, 1.0, 1.0, 1.0));
    assert_eq!(targets::find_targets(m, &info, 1.0).len(), 1);
}

#[test]
fn control_boundary_needs_three_to_one() {
    let mut d = doc();
    let faint = d.add(d.board, button(60.0, 40.0, 10.0, 10.0));
    d.m.graph.get_mut(faint).unwrap().appearance.fills[0].color = rgba(0.93, 0.93, 0.95);
    let strong = d.add(d.board, button(60.0, 40.0, 200.0, 10.0));
    let nodes: Vec<_> = d.issues(Rule::NonTextContrast).iter().filter_map(|i| i.node).collect();
    assert_eq!(nodes, vec![faint]);
    assert!(!nodes.contains(&strong));
}

#[test]
fn missing_alt_text_and_decorative_flag() {
    let mut d = doc();
    let img = |name: &str| Node::new(name, NodeKind::RasterLayer { image: lamina_scene::BlobRef("b".into()), tiles: lamina_scene::TileMeta { width: 50, height: 50, tile_size: 256 }, alpha_lock: false });
    let a = d.add(d.board, img("a"));
    let b = d.add(d.board, img("b"));
    let c = d.add(d.board, img("c"));
    d.m.graph.get_mut(b).unwrap().a11y.decorative = true;
    d.m.graph.get_mut(c).unwrap().a11y.alt = Some("A cat".into());
    let nodes: Vec<_> = d.issues(Rule::AltTextMissing).iter().filter_map(|i| i.node).collect();
    assert_eq!(nodes, vec![a]);
    d.m.graph.get_mut(b).unwrap().a11y.alt = Some("x".into());
    assert_eq!(d.issues(Rule::DecorativeWithAlt).len(), 1);
}

#[test]
fn reading_and_focus_order_follow_explicit_values_then_position() {
    let mut d = doc();
    let low = d.add(d.board, at(text("low", 16.0, Rgba::BLACK, (100.0, 30.0)), 0.0, 200.0));
    let top_right = d.add(d.board, at(text("tr", 16.0, Rgba::BLACK, (100.0, 30.0)), 300.0, 0.0));
    let top_left = d.add(d.board, at(text("tl", 16.0, Rgba::BLACK, (100.0, 30.0)), 0.0, 0.0));
    let info = SceneInfo::new(&d.m, Rgba::new(1.0, 1.0, 1.0, 1.0));
    assert_eq!(reading_order(&d.m, &info, WritingDirection::Ltr), vec![top_left, top_right, low]);
    assert_eq!(reading_order(&d.m, &info, WritingDirection::Rtl), vec![top_right, top_left, low]);
    d.m.graph.get_mut(low).unwrap().a11y.reading_order = Some(1);
    assert_eq!(reading_order(&d.m, &info, WritingDirection::Ltr), vec![low, top_left, top_right]);

    let b1 = d.add(d.board, button(30.0, 30.0, 300.0, 300.0));
    let b2 = d.add(d.board, button(30.0, 30.0, 0.0, 300.0));
    let info = SceneInfo::new(&d.m, Rgba::new(1.0, 1.0, 1.0, 1.0));
    assert_eq!(focus_order(&d.m, &info, WritingDirection::Ltr), vec![b2, b1]);
    d.m.graph.get_mut(b1).unwrap().a11y.focus_order = Some(0);
    assert_eq!(focus_order(&d.m, &info, WritingDirection::Ltr), vec![b1, b2]);
    // Decorative nodes are skipped.
    d.m.graph.get_mut(top_left).unwrap().a11y.decorative = true;
    assert!(!reading_order(&d.m, &info, WritingDirection::Ltr).contains(&top_left));
}

#[test]
fn text_scale_reports_frames_that_stop_fitting() {
    let mut d = doc();
    let t = d.add(d.board, text("Hello", 16.0, Rgba::BLACK, (300.0, 30.0)));
    let found = d.issues(Rule::TextScaleOverflow);
    assert_eq!(found.iter().filter_map(|i| i.node).collect::<Vec<_>>(), vec![t]);
    let roomy = d.add(d.board, at(text("Hello", 16.0, Rgba::BLACK, (300.0, 200.0)), 0.0, 100.0));
    let nodes: Vec<_> = d.issues(Rule::TextScaleOverflow).iter().filter_map(|i| i.node).collect();
    assert!(!nodes.contains(&roomy));
}

#[test]
fn text_scale_reports_auto_layout_that_becomes_overflowing() {
    let mut d = doc();
    let al = AutoLayout { gap: 10.0, ..Default::default() };
    let f = d.add(d.board, Node::new("row", NodeKind::Frame { size: Size::new(130.0, 60.0), clip: false, constraints: None, layout: Some(al) }));
    for _ in 0..2 {
        let mut t = text("Hello", 16.0, Rgba::BLACK, (10.0, 10.0));
        if let Some(c) = t.text.as_mut() {
            c.mode = TextMode::Point;
        }
        t.layout_item.width = AxisSizing::new(Sizing::Fill);
        d.add(f, t);
    }
    let found = d.issues(Rule::TextScaleLayoutOverflow);
    assert_eq!(found.iter().filter_map(|i| i.node).collect::<Vec<_>>(), vec![f], "{found:?}");
}

#[test]
fn issues_are_sorted_errors_first() {
    let mut d = doc();
    d.add(d.board, text("Hello", 16.0, rgba(0.7, 0.7, 0.7), (200.0, 40.0)));
    let mut img = Node::new("img", NodeKind::RasterLayer { image: lamina_scene::BlobRef("b".into()), tiles: lamina_scene::TileMeta { width: 50, height: 50, tile_size: 256 }, alpha_lock: false });
    img.a11y.alt = None;
    d.add(d.board, at(img, 0.0, 200.0));
    let all = audit(&d.m, &A11yOptions::default());
    assert!(all.windows(2).all(|w| w[0].severity >= w[1].severity));
}
