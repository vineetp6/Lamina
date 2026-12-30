//! Req 58: layout of 1,000 auto-layout frames.

use criterion::{criterion_group, criterion_main, Criterion};
use lamina_layout::{solve_tree, LayoutEngine};
use lamina_scene::kurbo::Size;
use lamina_scene::{AutoLayout, Node, NodeId, NodeKind, SceneGraph};
use std::hint::black_box;

/// A top-level auto-layout frame holding `n` auto-layout frames of 8 fixed-size children each.
/// Returns the graph and the top-level frame.
fn graph_with_frames(n: usize) -> (SceneGraph, NodeId) {
    let mut g = SceneGraph::new();
    let ab = g.insert(g.root(), 0, Node::artboard("A", Size::new(4000.0, 4000.0))).unwrap();
    let outer_al = AutoLayout { gap: 4.0, padding: 8.0, wrap: true, ..Default::default() };
    let outer = Node::new("outer", NodeKind::Frame { size: Size::new(4000.0, 4000.0), clip: false, constraints: None, layout: Some(outer_al) });
    let outer = g.insert(ab, 0, outer).unwrap();
    for i in 0..n {
        let al = AutoLayout { gap: 4.0, padding: 8.0, wrap: true, ..Default::default() };
        let f = Node::new("f", NodeKind::Frame { size: Size::new(120.0, 60.0), clip: false, constraints: None, layout: Some(al) });
        let f = g.insert(outer, i, f).unwrap();
        for k in 0..8 {
            let c = Node::new("c", NodeKind::Frame { size: Size::new(20.0, 20.0), clip: false, constraints: None, layout: None });
            g.insert(f, k, c).unwrap();
        }
    }
    (g, outer)
}
fn layout_1k_frames(c: &mut Criterion) {
    let (g, root) = graph_with_frames(1000);
    assert_eq!(solve_tree(&g, root).len(), 1001, "every frame is solved");
    c.bench_function("layout_1k_autolayout_frames_full_solve", |b| {
        b.iter(|| black_box(solve_tree(&g, root)));
    });
    // Incremental: one frame dirty after a warm solve.
    let mut engine = LayoutEngine::new();
    engine.solve(&g, root);
    let some = g.get(root).unwrap().children[0];
    c.bench_function("layout_1k_autolayout_frames_one_dirty", |b| {
        b.iter(|| {
            engine.mark_dirty(&g, some);
            black_box(engine.solve(&g, root))
        });
    });
}

criterion_group!(benches, layout_1k_frames);
criterion_main!(benches);
