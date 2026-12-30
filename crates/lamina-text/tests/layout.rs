use std::sync::Arc;

use kurbo::{Shape, Size};
use lamina_scene::lamina_geom::{Anchor, SubPath};
use lamina_scene::{
    AutoSize, AxisSetting, ColumnSpec, DropCap, FeatureSetting, StylePatch, StyleRun, TextAlign, TextContent,
    TextMode, VerticalAlign,
};
use lamina_text::{bez_to_subpaths, layout_text, layout_to_subpaths, placed_outline, FontStore, FrameSpec, MemoryFonts, SystemFonts};

const ARABIC: &str = "مرحبا";
const HEBREW: &str = "שלום";
const DEVANAGARI: &str = "नमस्ते";

fn fonts_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fonts")
}

fn store() -> FontStore {
    let s = FontStore::new();
    let mem = MemoryFonts::new();
    assert_eq!(mem.scan_dir(&fonts_dir()), 3, "three script fixtures load");
    s.add_provider(Arc::new(mem));
    s
}

fn area(text: &str, w: f64, h: f64) -> TextContent {
    TextContent::new(text, TextMode::Area { size: Size::new(w, h) })
}

fn point(text: &str) -> TextContent {
    TextContent::new(text, TextMode::Point)
}

fn with_family(mut c: TextContent, family: &str) -> TextContent {
    c.base.family = family.into();
    c
}

fn fixed() -> FrameSpec {
    FrameSpec::default()
}

fn width_of(c: &TextContent) -> f64 {
    layout_text(&store(), c, &fixed()).glyphs.iter().map(|g| g.advance).sum()
}

#[test]
fn latin_clusters_one_per_character() {
    let l = layout_text(&store(), &point("Hello"), &fixed());
    assert_eq!(l.glyphs.len(), 5);
    assert_eq!(l.cluster_count(), 5);
    assert!(l.missing_fonts.is_empty());
    assert!(l.glyphs.windows(2).all(|w| w[1].x > w[0].x), "LTR glyphs advance rightwards");
}

#[test]
fn arabic_runs_right_to_left_and_joins() {
    let c = with_family(point(ARABIC), "Noto Sans Arabic");
    let l = layout_text(&store(), &c, &fixed());
    assert_eq!(l.cluster_count(), ARABIC.chars().count());
    assert!(l.missing_fonts.is_empty(), "{:?}", l.missing_fonts);
    assert!(l.glyphs.iter().all(|g| g.rtl));
    // Logical first letter is the rightmost glyph.
    let mut by_cluster: Vec<_> = l.glyphs.iter().map(|g| (g.cluster, g.x)).collect();
    by_cluster.sort_by_key(|c| c.0);
    assert!(by_cluster.windows(2).all(|w| w[0].1 > w[1].1), "{by_cluster:?}");
    // Shaping substitutes contextual forms, so glyph ids differ from the isolated letters.
    let isolated: Vec<u16> = ARABIC
        .chars()
        .map(|ch| layout_text(&store(), &with_family(point(&ch.to_string()), "Noto Sans Arabic"), &fixed()).glyphs[0].glyph_id)
        .collect();
    let joined: Vec<u16> = {
        let mut g = l.glyphs.clone();
        g.sort_by_key(|g| g.cluster);
        g.iter().map(|g| g.glyph_id).collect()
    };
    assert_ne!(isolated, joined);
}

#[test]
fn hebrew_is_rtl_and_mixed_text_keeps_embedded_order() {
    let c = with_family(point(HEBREW), "Noto Sans Hebrew");
    let l = layout_text(&store(), &c, &fixed());
    assert_eq!(l.cluster_count(), 4);
    let mut g: Vec<_> = l.glyphs.iter().map(|g| (g.cluster, g.x)).collect();
    g.sort_by_key(|c| c.0);
    assert!(g.windows(2).all(|w| w[0].1 > w[1].1));

    // "ab " + Hebrew in a left-to-right paragraph: Latin first, Hebrew visually reversed after it.
    let mixed = format!("ab {HEBREW}");
    let mut c = point(&mixed);
    c.runs.push(StyleRun {
        start: 3,
        end: mixed.len(),
        patch: StylePatch { family: Some("Noto Sans Hebrew".into()), ..Default::default() },
    });
    let l = layout_text(&store(), &c, &fixed());
    assert_eq!(l.cluster_count(), 7);
    let latin_max = l.glyphs.iter().filter(|g| !g.rtl).map(|g| g.x).fold(f64::MIN, f64::max);
    let hebrew_min = l.glyphs.iter().filter(|g| g.rtl).map(|g| g.x).fold(f64::MAX, f64::min);
    assert!(hebrew_min > latin_max);
    let mut heb: Vec<_> = l.glyphs.iter().filter(|g| g.rtl).map(|g| (g.cluster, g.x)).collect();
    heb.sort_by_key(|c| c.0);
    assert!(heb.windows(2).all(|w| w[0].1 > w[1].1));
}

#[test]
fn devanagari_conjuncts_merge_clusters() {
    let c = with_family(point(DEVANAGARI), "Noto Sans Devanagari");
    let l = layout_text(&store(), &c, &fixed());
    assert!(l.missing_fonts.is_empty(), "{:?}", l.missing_fonts);
    let chars = DEVANAGARI.chars().count();
    assert_eq!(chars, 6);
    // Reordering and the sa+virama+ta conjunct group code points into fewer clusters.
    assert!(l.cluster_count() < chars, "clusters {}", l.cluster_count());
    assert!(l.cluster_count() >= 3);
    assert!(l.glyphs.iter().all(|g| g.glyph_id != 0), "no .notdef glyphs");
    assert!(l.glyphs.windows(2).all(|w| w[1].x >= w[0].x));
}

#[test]
fn variable_axes_change_widths() {
    let regular = width_of(&point("Hamburgefons"));
    let mut bold = point("Hamburgefons");
    bold.base.axes = vec![AxisSetting::new("wght", 800.0)];
    assert!(width_of(&bold) > regular * 1.02);
    let mut narrow = point("Hamburgefons");
    narrow.base.axes = vec![AxisSetting::new("wdth", 75.0)];
    assert!(width_of(&narrow) < regular * 0.98);
    // Axes the font lacks are ignored.
    let mut slant = point("Hamburgefons");
    slant.base.axes = vec![AxisSetting::new("slnt", -10.0), AxisSetting::new("opsz", 24.0)];
    assert!((width_of(&slant) - regular).abs() < 1e-9);
}

fn ids(c: &TextContent) -> Vec<u16> {
    layout_text(&store(), c, &fixed()).glyphs.iter().map(|g| g.glyph_id).collect()
}

#[test]
fn opentype_features_apply() {
    let plain = point("fi 0123");
    let mut off = plain.clone();
    off.base.features = vec![FeatureSetting::off("liga")];
    assert_eq!(ids(&plain).len() + 1, ids(&off).len(), "liga merges f+i");

    let mut sc = point("abc");
    sc.base.features = vec![FeatureSetting::on("smcp")];
    assert_ne!(ids(&point("abc")), ids(&sc));
    let mut onum = point("0123");
    onum.base.features = vec![FeatureSetting::on("onum")];
    assert_ne!(ids(&point("0123")), ids(&onum));

    let mut tnum = point("1");
    tnum.base.features = vec![FeatureSetting::on("tnum")];
    let w1 = width_of(&tnum);
    tnum.text = "8".into();
    assert!((width_of(&tnum) - w1).abs() < 1e-9, "tabular figures share one width");

    // Kerning is on by default and can be switched off.
    let kerned = width_of(&point("AVAV"));
    let mut nokern = point("AVAV");
    nokern.base.features = vec![FeatureSetting::off("kern")];
    assert!(width_of(&nokern) > kerned);
}

#[test]
fn tracking_and_baseline_shift() {
    let base = width_of(&point("abcd"));
    let mut t = point("abcd");
    t.base.tracking = 100.0;
    assert!((width_of(&t) - base - 4.0 * 0.1 * t.base.size).abs() < 1e-6);
    let mut s = point("abcd");
    s.base.baseline_shift = 3.0;
    let l = layout_text(&store(), &s, &fixed());
    assert!(l.glyphs.iter().all(|g| (g.y + 3.0).abs() < 1e-9), "shift moves glyphs up");
}

const LOREM: &str = "The quick brown fox jumps over the lazy dog and keeps running through the forest until night falls.";

#[test]
fn area_text_wraps_inside_the_frame() {
    let l = layout_text(&store(), &area(LOREM, 150.0, 1000.0), &fixed());
    assert!(l.lines.len() > 3);
    assert!(!l.overset);
    for line in &l.lines {
        assert!(line.width <= 150.0 + 1e-6, "{line:?}");
    }
    assert!(l.glyphs.iter().all(|g| g.x >= -1e-9 && g.x <= 150.0));
}

#[test]
fn justified_lines_fill_the_column() {
    let mut c = area(LOREM, 220.0, 1000.0);
    c.paragraph.align = TextAlign::Justify;
    let l = layout_text(&store(), &c, &fixed());
    assert!(l.lines.len() > 2);
    for line in &l.lines[..l.lines.len() - 1] {
        assert!((line.width - 220.0).abs() < 1e-6, "{line:?}");
    }
    assert!(l.lines.last().unwrap().width < 220.0);
}

#[test]
fn hyphenation_splits_long_words() {
    let mut c = area("internationalization internationalization", 90.0, 1000.0);
    c.paragraph.hyphenate = true;
    let l = layout_text(&store(), &c, &fixed());
    let chars = c.text.chars().filter(|ch| *ch != ' ').count();
    let drawn = l.glyphs.len();
    assert!(drawn > chars, "hyphen glyphs were added ({drawn} vs {chars})");
    c.paragraph.hyphenate = false;
    let plain = layout_text(&store(), &c, &fixed());
    assert_eq!(plain.glyphs.len(), chars);
}

#[test]
fn drop_cap_spans_lines_and_indents_them() {
    let mut c = area(LOREM, 200.0, 1000.0);
    c.paragraph.drop_cap = Some(DropCap { lines: 3, chars: 1 });
    let l = layout_text(&store(), &c, &fixed());
    let cap = l.glyphs.iter().find(|g| g.cluster == 0).unwrap();
    assert!(cap.size > c.base.size * 2.0, "cap size {}", cap.size);
    let l0 = &l.lines[0];
    let l3 = &l.lines[3];
    assert!(l0.x > l3.x + 5.0, "first lines are indented ({} vs {})", l0.x, l3.x);
    assert!((l.lines[1].x - l0.x).abs() < 1e-6);
    // The cap sits on the third line's baseline.
    assert!((cap.y - l.lines[2].baseline).abs() < 1e-6);
}

#[test]
fn optical_margin_hangs_punctuation() {
    let mut c = area("\u{201c}Quoted text goes here\u{201d}", 400.0, 100.0);
    let plain = layout_text(&store(), &c, &fixed());
    c.paragraph.optical_margin = true;
    let opt = layout_text(&store(), &c, &fixed());
    assert!(plain.lines[0].x.abs() < 1e-9);
    assert!(opt.lines[0].x < -1.0);
}

#[test]
fn point_text_origin_and_alignment() {
    let mut c = point("Hello");
    let left = layout_text(&store(), &c, &fixed());
    assert!(left.glyphs[0].x.abs() < 1e-9);
    assert!(left.glyphs.iter().all(|g| g.y.abs() < 1e-9), "first baseline at y = 0");
    c.paragraph.align = TextAlign::Center;
    let centered = layout_text(&store(), &c, &fixed());
    let w = left.size.width;
    assert!((centered.glyphs[0].x + w / 2.0).abs() < 1e-6);
    c.paragraph.align = TextAlign::Right;
    let right = layout_text(&store(), &c, &fixed());
    assert!((right.glyphs[0].x + w).abs() < 1e-6);
}

#[test]
fn auto_size_overset_and_vertical_alignment() {
    let c = area(LOREM, 150.0, 40.0);
    let fixed_l = layout_text(&store(), &c, &fixed());
    assert!(fixed_l.overset);
    assert!(fixed_l.lines.iter().any(|l| !l.visible));
    assert!(fixed_l.glyphs.iter().all(|g| fixed_l.lines[g.line].visible));

    let auto = layout_text(&store(), &c, &FrameSpec { auto_size: AutoSize::Height, ..Default::default() });
    assert!(!auto.overset);
    assert!(auto.size.height > 40.0);
    assert_eq!(auto.size.width, 150.0);

    let wh = layout_text(&store(), &c, &FrameSpec { auto_size: AutoSize::WidthAndHeight, ..Default::default() });
    assert_eq!(wh.lines.len(), 1, "no wrapping when the width is automatic");
    assert!((wh.size.width - wh.lines[0].width).abs() < 1e-6);

    let mut b = area("One line", 200.0, 100.0);
    let top = layout_text(&store(), &b, &fixed()).lines[0].baseline;
    b.vertical_align = VerticalAlign::Bottom;
    let bottom = layout_text(&store(), &b, &fixed()).lines[0].baseline;
    b.vertical_align = VerticalAlign::Center;
    let center = layout_text(&store(), &b, &fixed()).lines[0].baseline;
    assert!(top < center && center < bottom && bottom < 100.0);
}

#[test]
fn columns_flow_left_to_right() {
    let c = area(LOREM, 200.0, 40.0);
    let frame = FrameSpec { columns: ColumnSpec { count: 2, gutter: 20.0 }, ..Default::default() };
    let l = layout_text(&store(), &c, &frame);
    assert!(l.lines.iter().any(|ln| ln.column == 1 && ln.visible));
    let col_w = 90.0;
    for ln in l.lines.iter().filter(|ln| ln.visible) {
        assert!(ln.width <= col_w + 1e-6);
        if ln.column == 1 {
            assert!(ln.x >= col_w + 20.0 - 1e-6);
        }
    }
    assert!(l.overset, "text remains after the last column");
}

#[test]
fn text_on_a_path_follows_direction() {
    let mut line = SubPath::new(vec![Anchor::corner((0.0, 50.0).into()), Anchor::corner((300.0, 50.0).into())], false);
    line.closed = false;
    let c = TextContent::new("Along", TextMode::OnPath { path: vec![line], offset: 10.0 });
    let l = layout_text(&store(), &c, &fixed());
    assert_eq!(l.glyphs.len(), 5);
    assert!(l.glyphs.iter().all(|g| (g.y - 50.0).abs() < 1e-6 && g.rotation.abs() < 1e-9));
    assert!((l.glyphs[0].x - 10.0).abs() < 1e-6);

    let down = SubPath::new(vec![Anchor::corner((20.0, 0.0).into()), Anchor::corner((20.0, 300.0).into())], false);
    let c = TextContent::new("Down", TextMode::OnPath { path: vec![down], offset: 0.0 });
    let l = layout_text(&store(), &c, &fixed());
    assert!(l.glyphs.iter().all(|g| (g.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-9));
    assert!(l.glyphs.windows(2).all(|w| w[1].y > w[0].y));

    let short = SubPath::new(vec![Anchor::corner((0.0, 0.0).into()), Anchor::corner((20.0, 0.0).into())], false);
    let c = TextContent::new("Much too long for it", TextMode::OnPath { path: vec![short], offset: 0.0 });
    let l = layout_text(&store(), &c, &fixed());
    assert!(l.overset && l.glyphs.len() < 20);
}

#[test]
fn missing_font_falls_back_and_is_flagged() {
    let c = with_family(point("Hello"), "No Such Family");
    let l = layout_text(&store(), &c, &fixed());
    assert_eq!(l.missing_fonts, vec!["No Such Family".to_string()]);
    assert_eq!(l.glyphs.len(), 5);
    assert!(l.glyphs.iter().all(|g| g.glyph_id != 0));
}

#[test]
fn script_without_font_coverage_uses_a_covering_font() {
    // The run asks for Noto Sans, which has no Hebrew; the provider's Hebrew face covers it.
    let l = layout_text(&store(), &point(HEBREW), &fixed());
    assert!(l.glyphs.iter().all(|g| g.glyph_id != 0));
    assert!(l.glyphs.iter().all(|g| g.face.family.contains("Hebrew")));
}

#[test]
fn convert_to_outlines_matches_glyph_geometry() {
    let c = point("Hg");
    let l = layout_text(&store(), &c, &fixed());
    let groups = layout_to_subpaths(&l);
    assert_eq!(groups.len(), 1);
    let subs = &groups[0].1;
    assert!(subs.len() >= 2 && subs.iter().all(|s| s.closed));
    // Re-flattening the sub-paths reproduces the glyph outlines.
    let mut from_subs = kurbo::BezPath::new();
    for s in subs {
        from_subs.extend(lamina_scene::lamina_geom::to_bez_path(s));
    }
    let mut direct = kurbo::BezPath::new();
    for g in &l.glyphs {
        direct.extend(placed_outline(g).unwrap());
    }
    let (a, b) = (from_subs.bounding_box(), direct.bounding_box());
    assert!((a.x0 - b.x0).abs() < 1e-6 && (a.x1 - b.x1).abs() < 1e-6 && (a.y0 - b.y0).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6);
    let (sa, sb) = (from_subs.area(), direct.area());
    assert!((sa - sb).abs() < 1e-6 * sb.abs().max(1.0), "{sa} vs {sb}");
    // Baseline at y = 0: the "H" extends above and "g" below.
    assert!(b.y0 < -5.0 && b.y1 > 1.0);
    assert!(!bez_to_subpaths(&direct).is_empty());
}

#[test]
fn multiple_fills_produce_one_group_per_colour() {
    let mut c = point("ab");
    c.runs.push(StyleRun {
        start: 1,
        end: 2,
        patch: StylePatch { fill: Some(lamina_scene::Rgba::new(1.0, 0.0, 0.0, 1.0)), ..Default::default() },
    });
    let groups = layout_to_subpaths(&layout_text(&store(), &c, &fixed()));
    assert_eq!(groups.len(), 2);
}

#[test]
fn system_font_scan_is_safe() {
    let sys = SystemFonts::scan();
    use lamina_text::FontProvider;
    assert!(sys.find("Definitely Not Installed 12345", 400, false).is_none());
    let _ = sys.len();
}
