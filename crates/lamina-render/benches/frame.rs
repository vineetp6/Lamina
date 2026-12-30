//! Req 1.6 (10,000-node frame time), 6.3 (500-anchor preview latency, 16 ms budget)
//! and 15.4 (first-frame time on open, CPU side of the scene build).

use criterion::{criterion_group, criterion_main, Criterion};
use lamina_render::{PreviewOverlay, RenderOptions, SceneBuilder, Viewport};
use lamina_scene::kurbo::{BezPath, Point, Size};
use lamina_scene::lamina_geom::{Anchor, SplineSolver, SubPath};
use lamina_scene::{AutoLayout, Fill, FillRule, Node, NodeKind, Rgba, SceneGraph, Stroke, VariantSel};
use std::hint::black_box;
use std::time::Instant;

/// Frame budgets in milliseconds: 60 Hz and 120 Hz.
const BUDGET_60HZ_MS: f64 = 16.6;
const BUDGET_120HZ_MS: f64 = 8.3;

/// Median wall time of `f` over 15 runs, printed against `budget_ms`. Criterion measures the
/// distribution; this line states the pass or miss for the README table.
fn report_budget<R>(name: &str, budget_ms: f64, mut f: impl FnMut() -> R) {
    let mut ms: Vec<f64> = (0..15)
        .map(|_| {
            let t = Instant::now();
            black_box(f());
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    ms.sort_by(|a, b| a.total_cmp(b));
    let med = ms[ms.len() / 2];
    let verdict = if med <= budget_ms { "within" } else { "OVER" };
    eprintln!("budget {name}: median {med:.3} ms, budget {budget_ms} ms ({verdict})");
}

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

fn frame_10k_budgets(c: &mut Criterion) {
    let g = graph_with_paths(10_000);
    let vp = viewport();
    let opts = RenderOptions::default();
    let mut b = SceneBuilder::new();
    b.build(&g, &vp, &opts, None);
    report_budget("frame_10k_nodes_warm vs 60 Hz", BUDGET_60HZ_MS, || b.build(&g, &vp, &opts, None));
    report_budget("frame_10k_nodes_warm vs 120 Hz", BUDGET_120HZ_MS, || b.build(&g, &vp, &opts, None));
    c.bench_function("frame_10k_nodes_warm_120hz_budget_8.3ms", |bn| {
        bn.iter(|| black_box(b.build(&g, &vp, &opts, None)));
    });
}

/// 1,000 auto-layout frames of 5 squares each, plus 1,000 instances of one component
/// (about 7,000 nodes).
fn graph_with_layout_and_instances() -> SceneGraph {
    let mut g = SceneGraph::new();
    let ab = g.insert(g.root(), 0, Node::artboard("Artboard", Size::new(2000.0, 2000.0))).unwrap();
    let square = |name: &str| {
        let sp = SubPath::new(
            [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(),
            true,
        );
        let mut n = Node::vector_path(name, vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::new(0.2, 0.4, 0.8, 1.0), rule: FillRule::NonZero });
        }
        n
    };
    let comp = g
        .insert(ab, 0, Node::new("C", NodeKind::Component { variants: Default::default(), props: vec![], slots: vec![] }))
        .unwrap();
    g.insert(comp, 0, square("s")).unwrap();
    for i in 0..1000usize {
        let (x, y) = ((i % 40) as f64 * 50.0, (i / 40) as f64 * 40.0);
        let al = AutoLayout { gap: 2.0, padding: 2.0, ..Default::default() };
        let mut f = Node::new("f", NodeKind::Frame { size: Size::new(48.0, 14.0), clip: false, constraints: None, layout: Some(al) });
        f.transform = lamina_scene::kurbo::Affine::translate((x, y));
        let f = g.insert(ab, i + 1, f).unwrap();
        for k in 0..5 {
            g.insert(f, k, square("c")).unwrap();
        }
    }
    for i in 0..1000usize {
        let mut inst = Node::new(
            "i",
            NodeKind::Instance { component: comp, variant: VariantSel::default(), overrides: vec![], prop_values: vec![], slots: vec![] },
        );
        inst.transform = lamina_scene::kurbo::Affine::translate(((i % 40) as f64 * 50.0, 1000.0 + (i / 40) as f64 * 20.0));
        g.insert(ab, 1001 + i, inst).unwrap();
    }
    g
}

fn frame_layout_and_instances(c: &mut Criterion) {
    let g = graph_with_layout_and_instances();
    let vp = viewport();
    let opts = RenderOptions::default();
    let mut b = SceneBuilder::new();
    b.build(&g, &vp, &opts, None);
    report_budget("frame_autolayout_and_instances vs 60 Hz", BUDGET_60HZ_MS, || b.build(&g, &vp, &opts, None));
    c.bench_function("frame_1k_autolayout_1k_instances_warm", |bn| {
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

criterion_group!(benches, frame_10k, frame_10k_budgets, frame_layout_and_instances, first_frame_10k, preview_500);
criterion_main!(benches);
