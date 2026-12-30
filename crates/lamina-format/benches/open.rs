//! Req 15.4: time to open a 10,000-node `.lamina` file (load half of first-frame time).

use criterion::{criterion_group, criterion_main, Criterion};
use lamina_doc::Document;
use lamina_geom::{Anchor, SplineSolver, SubPath};
use lamina_scene::kurbo::{Point, Size};
use lamina_scene::{Fill, FillRule, Node, NodeKind, Rgba, Stroke};
use std::hint::black_box;

fn doc_with_paths(n: usize) -> Document {
    let mut doc = Document::new();
    let root = doc.graph.root();
    let ab = doc.graph.insert(root, 0, Node::artboard("Artboard", Size::new(2000.0, 2000.0))).unwrap();
    for i in 0..n {
        let (x, y) = ((i % 100) as f64 * 20.0, (i / 100) as f64 * 20.0);
        let mut sp = SubPath::new(
            vec![
                Anchor::smooth(Point::new(x, y)),
                Anchor::smooth(Point::new(x + 15.0, y + 3.0)),
                Anchor::smooth(Point::new(x + 8.0, y + 15.0)),
            ],
            true,
        );
        SplineSolver::solve_all(&mut sp);
        let node = Node::new(
            format!("p{i}"),
            NodeKind::VectorPath {
                subpaths: vec![sp],
                fill: Some(Fill { color: Rgba::new(0.2, 0.4, 0.8, 1.0), rule: FillRule::NonZero }),
                stroke: Some(Stroke::new(Rgba::BLACK, 1.0)),
            },
        );
        doc.graph.insert(ab, i, node).unwrap();
    }
    doc
}

fn open_10k(c: &mut Criterion) {
    let doc = doc_with_paths(10_000);
    let path = std::env::temp_dir().join(format!("lamina-bench-{}.lamina", std::process::id()));
    lamina_format::save(&doc, &path).unwrap();
    c.bench_function("open_10k_nodes", |b| {
        b.iter(|| black_box(lamina_format::open(&path).unwrap()));
    });
    let _ = std::fs::remove_file(&path);
}

/// Save of a 10,000-node document (Req 58).
fn save_10k(c: &mut Criterion) {
    let doc = doc_with_paths(10_000);
    let path = std::env::temp_dir().join(format!("lamina-bench-save-{}.lamina", std::process::id()));
    let mut g = c.benchmark_group("save");
    g.sample_size(10);
    g.bench_function("save_10k_nodes", |b| {
        b.iter(|| lamina_format::save(black_box(&doc), &path).unwrap());
    });
    g.finish();
    let _ = std::fs::remove_file(&path);
}

criterion_group!(benches, open_10k, save_10k);
criterion_main!(benches);
