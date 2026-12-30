//! Req 57/58: parameter-update latency of the CPU reference paths on a 2048x2048 layer
//! (50 ms budget), and tile decode.

use criterion::{criterion_group, criterion_main, Criterion};
use image::RgbaImage;
use lamina_raster::filters::{gaussian_blur, unsharp_mask};
use lamina_raster::styles::{apply_styles, StyleEffect};
use lamina_raster::{adjust::apply_adjustment, MemTileStore, RasterImage, TileKey, TiledImage};
use lamina_scene::AdjustmentKind;
use std::hint::black_box;
use std::time::Instant;

const SIZE: u32 = 2048;
const BUDGET_MS: f64 = 50.0;

fn rgba_image() -> RgbaImage {
    RgbaImage::from_fn(SIZE, SIZE, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]))
}

fn report_budget<R>(name: &str, mut f: impl FnMut() -> R) {
    let mut ms: Vec<f64> = (0..5)
        .map(|_| {
            let t = Instant::now();
            black_box(f());
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    ms.sort_by(|a, b| a.total_cmp(b));
    let med = ms[ms.len() / 2];
    let verdict = if med <= BUDGET_MS { "within" } else { "OVER" };
    eprintln!("budget {name}: median {med:.3} ms, budget {BUDGET_MS} ms ({verdict})");
}

fn updates(c: &mut Criterion) {
    let img = rgba_image();
    let px: Vec<[f32; 4]> = img.pixels().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, 1.0]).collect();
    let kinds = [
        ("adjustment_hue_saturation", AdjustmentKind::HueSaturation { hue: 20.0, saturation: 0.2, lightness: 0.0 }),
        ("adjustment_levels", AdjustmentKind::Levels { black: 0.05, white: 0.95, gamma: 1.1, out_black: 0.0, out_white: 1.0 }),
    ];
    let mut g = c.benchmark_group("update_2048");
    g.sample_size(10);
    for (name, kind) in &kinds {
        report_budget(name, || {
            let mut p = px.clone();
            apply_adjustment(kind, &mut p, None).unwrap();
            p
        });
        g.bench_function(*name, |b| {
            b.iter(|| {
                let mut p = px.clone();
                apply_adjustment(kind, &mut p, None).unwrap();
                black_box(p)
            })
        });
    }
    let styles = [
        StyleEffect::DropShadow { dx: 6.0, dy: 6.0, blur: 8.0, color: [0.0, 0.0, 0.0, 0.5] },
        StyleEffect::ColorOverlay { color: [1.0, 0.0, 0.0, 0.3] },
    ];
    report_budget("layer_styles", || apply_styles(&img, &styles));
    g.bench_function("layer_styles", |b| b.iter(|| black_box(apply_styles(&img, &styles))));
    report_budget("filter_gaussian_blur_r4", || gaussian_blur(&img, 4.0));
    g.bench_function("filter_gaussian_blur_r4", |b| b.iter(|| black_box(gaussian_blur(&img, 4.0))));
    report_budget("filter_unsharp_mask", || unsharp_mask(&img, 0.8, 2.0, 0.0));
    g.bench_function("filter_unsharp_mask", |b| b.iter(|| black_box(unsharp_mask(&img, 0.8, 2.0, 0.0))));
    g.finish();
}

fn tile_decode(c: &mut Criterion) {
    let base = RasterImage::from_rgba(SIZE, SIZE, rgba_image().into_raw()).unwrap();
    let mut tiled = TiledImage::new(base);
    let store = MemTileStore::new();
    tiled.persist(&store, "bench").unwrap();
    c.bench_function("tile_decode_256px", |b| {
        b.iter(|| black_box(TiledImage::load_tile(&store, "bench", SIZE, SIZE, TileKey { level: 0, x: 3, y: 3 }).unwrap()));
    });
}

criterion_group!(benches, updates, tile_decode);
criterion_main!(benches);
