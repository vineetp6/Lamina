//! Open-format checks (Req 57, 58): shipped names carry no trademarks, and the SVG, PDF and
//! W3C DTCG outputs are read back by independent parsers.

use std::path::{Path, PathBuf};

use lamina_export::{export_pdf, ExportOptions, ExportResources, NoImages, PdfProfile, Timestamp, UaProfile};
use lamina_scene::kurbo::{Point, Size};
use lamina_scene::lamina_geom::{Anchor, SubPath};
use lamina_scene::{DocumentModel, Fill, FillRule, Node, NodeKind, Rgba, Stroke};
use lamina_svg::{export_artboard, SvgOptions};
use lamina_system::dtcg::{export_dtcg, import_dtcg};
use lamina_text::FontStore;

/// Trademarked names that must not appear in shipped swatch books, fonts, profiles, bezels or
/// UI text. Matching is case-sensitive on whole words.
const DENYLIST: &[&str] = &[
    "Pantone",
    "PANTONE",
    "Adobe",
    "Photoshop",
    "Illustrator",
    "InDesign",
    "Acrobat",
    "Figma",
    "Sketch",
    "Canva",
    "iPhone",
    "iPad",
    "iMac",
    "MacBook",
    "Apple",
    "Samsung",
    "Helvetica",
    "Arial",
    "Calibri",
    "Segoe",
];

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The denylisted words contained in `text`.
fn trademarks_in(text: &str) -> Vec<&'static str> {
    let bytes = text.as_bytes();
    DENYLIST
        .iter()
        .copied()
        .filter(|term| {
            text.match_indices(term).any(|(i, _)| {
                let before = i == 0 || !is_word_byte(bytes[i - 1]);
                let after = bytes.get(i + term.len()).is_none_or(|b| !is_word_byte(*b));
                before && after
            })
        })
        .collect()
}

fn assert_clean(what: &str, text: &str) {
    let hits = trademarks_in(text);
    assert!(hits.is_empty(), "{what} contains trademarked names {hits:?}: {text:?}");
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

#[test]
fn denylist_matches_whole_words_only() {
    assert_eq!(trademarks_in("Adobe RGB"), vec!["Adobe"]);
    assert_eq!(trademarks_in("Sketch"), vec!["Sketch"]);
    assert!(trademarks_in("Sketchy pixel-perfect Pixelate").is_empty());
}

#[test]
fn shipped_swatch_books_are_free_of_trademarks() {
    let books = lamina_color::swatch::builtin_books();
    assert!(!books.is_empty());
    for book in &books {
        assert_clean("swatch book name", &book.name);
        for s in &book.swatches {
            assert_clean("swatch name", &s.name);
        }
    }
}

#[test]
fn builtin_profile_descriptions_are_free_of_trademarks() {
    for id in ["builtin:srgb", "builtin:display-p3", "builtin:generic-cmyk"] {
        let p = lamina_color::icc::Profile::builtin(id).expect("built-in profile");
        assert_clean("profile description", &p.description);
    }
}

#[test]
fn bundled_font_names_are_free_of_trademarks() {
    let data = std::fs::read(repo_root().join("crates/lamina-text/fonts/NotoSans-Subset.ttf")).unwrap();
    let face = ttf_parser::Face::parse(&data, 0).unwrap();
    let mut seen = 0;
    for n in face.names() {
        // Name ids 1 family, 2 subfamily, 4 full name, 6 PostScript name.
        if matches!(n.name_id, 1 | 2 | 4 | 6) {
            if let Some(s) = n.to_string() {
                assert_clean("font name", &s);
                seen += 1;
            }
        }
    }
    assert!(seen > 0, "the bundled font has readable names");
}

#[test]
fn bezel_and_ui_strings_are_free_of_trademarks() {
    let root = repo_root();
    // Bezels are drawn from paths; the source documents that and names no devices.
    let bezels = std::fs::read_to_string(root.join("crates/lamina-render/src/play_draw.rs")).unwrap();
    assert_clean("bezel source", &bezels);

    let mut files = vec![root.join("ui/index.html"), root.join("ui/play.html")];
    for e in std::fs::read_dir(root.join("ui/src")).unwrap() {
        let p = e.unwrap().path();
        if matches!(p.extension().and_then(|e| e.to_str()), Some("ts" | "css" | "html")) {
            files.push(p);
        }
    }
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        for (n, line) in text.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
                continue; // comments are not shipped UI strings
            }
            assert_clean(&format!("{}:{}", f.display(), n + 1), line);
        }
    }
}

fn square(x: f64, y: f64, s: f64) -> SubPath {
    SubPath::new(
        vec![
            Anchor::corner(Point::new(x, y)),
            Anchor::corner(Point::new(x + s, y)),
            Anchor::corner(Point::new(x + s, y + s)),
            Anchor::corner(Point::new(x, y + s)),
        ],
        true,
    )
}

fn sample_doc() -> (DocumentModel, lamina_scene::NodeId) {
    let mut doc = DocumentModel::new();
    let ab = doc.graph.insert(doc.graph.root(), 0, Node::artboard("Board", Size::new(200.0, 100.0))).unwrap();
    let mut n = Node::vector_path("shape", vec![square(10.0, 10.0, 40.0)]);
    n.kind = NodeKind::VectorPath {
        subpaths: vec![square(10.0, 10.0, 40.0)],
        fill: Some(Fill { color: Rgba::new(0.2, 0.4, 0.8, 1.0), rule: FillRule::NonZero }),
        stroke: Some(Stroke::new(Rgba::BLACK, 2.0)),
    };
    n.a11y.alt = Some("A blue square".into());
    doc.graph.insert(ab, 0, n).unwrap();
    (doc, ab)
}

#[test]
fn exported_svg_parses_with_usvg() {
    let (doc, ab) = sample_doc();
    let svg = export_artboard(&doc.graph, ab, &SvgOptions::default()).unwrap();
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default()).expect("usvg parses the export");
    assert_eq!((tree.size().width(), tree.size().height()), (200.0, 100.0));
    assert!(!tree.root().children().is_empty());
}

fn pdf_options(profile: PdfProfile, ua: Option<UaProfile>) -> ExportOptions {
    ExportOptions {
        ua,
        timestamp: Some(Timestamp { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5 }),
        ..ExportOptions::new(profile, "Open format check")
    }
}

fn xmp(d: &lopdf::Document) -> String {
    let cat = d.catalog().unwrap();
    let (_, meta) = d.dereference(cat.get(b"Metadata").unwrap()).unwrap();
    String::from_utf8_lossy(&meta.as_stream().unwrap().content).into_owned()
}

#[test]
fn exported_pdf_x_and_ua_metadata_parse_with_lopdf() {
    let (doc, _) = sample_doc();
    let fonts = FontStore::new();
    let res = ExportResources { fonts: &fonts, images: &NoImages };

    let (x4, _) = export_pdf(&doc, &pdf_options(PdfProfile::X4, None), &res).unwrap();
    let d = lopdf::Document::load_mem(&x4).expect("lopdf parses PDF/X-4");
    let x = xmp(&d);
    assert!(x.contains("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>"), "{x}");
    assert!(d.catalog().unwrap().get(b"OutputIntents").is_ok());

    let (ua, _) = export_pdf(&doc, &pdf_options(PdfProfile::Standard, Some(UaProfile::Ua1)), &res).unwrap();
    let d = lopdf::Document::load_mem(&ua).expect("lopdf parses PDF/UA");
    assert!(xmp(&d).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let cat = d.catalog().unwrap();
    assert!(cat.get(b"StructTreeRoot").is_ok());
    assert!(cat.get(b"Lang").is_ok());
}

#[test]
fn dtcg_import_export_round_trips() {
    let src = r##"{
      "color": { "$type": "color",
        "brand": { "$value": { "colorSpace": "srgb", "components": [0.1, 0.2, 0.4] } },
        "link": { "$value": "{color.brand}" } },
      "space": { "$type": "dimension", "sm": { "$value": { "value": 8, "unit": "px" } } }
    }"##;
    let first = import_dtcg(src).expect("valid DTCG");
    let json = export_dtcg(&first);
    serde_json::from_str::<serde_json::Value>(&json).expect("export is JSON");
    let second = import_dtcg(&json).expect("export is valid DTCG");
    assert_eq!(first, second);
}
