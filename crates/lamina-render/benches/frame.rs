//! Req 1.6 (10,000-node frame time), 6.3 (500-anchor preview latency, 16 ms budget)
//! and 15.4 (first-frame time on open, CPU side of the scene build).

use criterion::{criterion_group, criterion_main, Criterion};
use lamina_render::{PreviewOverlay, RenderOptions, SceneBuilder, Viewport};
use lamina_scene::kurbo::{BezPath, Point, Size};
use lamina_scene::lamina_geom::{Anchor, SplineSolver, SubPath};
use lamina_scene::{Fill, FillRule, Node, NodeKind, Rgba, SceneGraph, Stroke};
use std::hint::black_box;

fn graph_with_paths(n: usize) -> SceneGraph {
    let mut g = SceneGraph::new();
    let root = g.root();
    let ab = g.insert(root, 0, Node::artboard("Artboard", Size::new(2000.0, 2000.0))).unwrap();
    let cols = 100usize;
    for i in 0..n {
        let (x, y) = ((i % cols) as f64 * 20.0, (i / cols) as f64 * 20.0);
        let mut sp = SubPath::new(
            vec![
                Anchor::smooth(Point::new(x, y)),
                Anchor::smooth(Point::new(x + 15.0, y + 3.0)),
                Anchor::smooth(Point::new(x + 8.0, y + 15.0)),
            ],
            true,
        );
        SplineSolver::solve_all(&mut sp);
        let mut node = Node::vector_path(format!("p{i}"), vec![sp]);
        node.kind = NodeKind::VectorPath {
            subpaths: match node.kind {
                NodeKind::VectorPath { subpaths, .. } => subpaths,
                _ => unreachable!(),
            },
            fill: Some(Fill { color: Rgba::new(0.2, 0.4, 0.8, 1.0), rule: FillRule::NonZero }),
            stroke: Some(Stroke::new(Rgba::BLACK, 1.0)),
        };
        g.insert(ab, i, node).unwrap();
    }
    g
}

fn viewport() -> Viewport {
    let mut vp = Viewport::new(Size::new(1920.0, 1080.0));
    vp.zoom = 0.5; // whole 2000x2000 artboard is (almost) visible: worst case
    vp
}

fn frame_10k(c: &mut Criterion) {
    let g = graph_with_paths(10_000);
    let vp = viewport();
    let opts = RenderOptions::default();
    let mut b = SceneBuilder::new();
    b.build(&g, &vp, &opts, None); // warm the path cache
    c.bench_function("frame_10k_nodes_warm", |bn| {
        bn.iter(|| black_box(b.build(&g, &vp, &opts, None)));
    });
}

fn first_frame_10k(c: &mut Criterion) {
    let g = graph_with_paths(10_000);
    let vp = viewport();
    let opts = RenderOptions::default();
    c.bench_function("first_frame_10k_nodes_cold", |bn| {
        bn.iter(|| {
            let mut b = SceneBuilder::new();
            black_box(b.build(&g, &vp, &opts, None))
        });
    });
}

fn preview_500(c: &mut Criterion) {
    let anchors: Vec<Anchor> = (0..500)
        .map(|i| Anchor::smooth(Point::new(i as f64 * 3.0, ((i * 37) % 200) as f64)))
        .collect();
    let mut sp = SubPath::new(anchors, false);
    SplineSolver::solve_all(&mut sp);
    let g = graph_with_paths(1);
    let vp = viewport();
    let opts = RenderOptions::default();
    let mut b = SceneBuilder::new();
    c.bench_function("preview_500_anchors_frame", |bn| {
        bn.iter(|| {
            let (seg, _) = SplineSolver::preview_segment(&sp, Point::new(900.0, 100.0));
            let mut preview = BezPath::new();
            preview.move_to(seg.p0);
            preview.curve_to(seg.p1, seg.p2, seg.p3);
            let overlay = PreviewOverlay { committed: vec![sp.clone()], preview };
            black_box(b.build(&g, &vp, &opts, Some(&overlay)))
        });
    });
}

criterion_group!(benches, frame_10k, first_frame_10k, preview_500);
criterion_main!(benches);
