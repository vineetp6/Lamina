//! Structural tests: the output is parsed back with `lopdf` and checked object by object.

use std::collections::BTreeMap;

use lamina_scene::kurbo::{Point, Size};
use lamina_scene::lamina_geom::{Anchor, SubPath};
use lamina_scene::{
    AutoSize, BlobRef, ColumnSpec, DielineTag, DocumentModel, Fill, FillRule, Node, NodeId, NodeKind, Rgba, Stroke,
    StoryId, TextContent, TextMode, TileMeta,
};
use lamina_text::FontStore;
use lopdf::{Dictionary, Document, Object};

use crate::*;

fn rect_path(x: f64, y: f64, w: f64, h: f64) -> SubPath {
    SubPath::new(
        vec![
            Anchor::corner(Point::new(x, y)),
            Anchor::corner(Point::new(x + w, y)),
            Anchor::corner(Point::new(x + w, y + h)),
            Anchor::corner(Point::new(x, y + h)),
        ],
        true,
    )
}

fn fill(r: f32, g: f32, b: f32, a: f32) -> Fill {
    Fill { color: Rgba::new(r, g, b, a), rule: FillRule::NonZero }
}

/// A 200x100 artboard.
fn base_doc() -> (DocumentModel, NodeId) {
    let mut doc = DocumentModel::new();
    let ab = doc.graph.insert(doc.graph.root(), 0, Node::artboard("Board", Size::new(200.0, 100.0))).unwrap();
    (doc, ab)
}

fn add_shape(doc: &mut DocumentModel, parent: NodeId, f: Fill) -> NodeId {
    let mut n = Node::vector_path("shape", vec![rect_path(10.0, 10.0, 50.0, 30.0)]);
    n.kind = NodeKind::VectorPath {
        subpaths: vec![rect_path(10.0, 10.0, 50.0, 30.0)],
        fill: Some(f),
        stroke: Some(Stroke::new(Rgba::BLACK, 2.0)),
    };
    doc.graph.insert(parent, 0, n).unwrap()
}

fn add_text(doc: &mut DocumentModel, parent: NodeId, s: &str) -> NodeId {
    let mut n = Node::new(
        "text",
        NodeKind::TextFrame { story: StoryId(1), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None },
    );
    n.text = Some(TextContent::new(s, TextMode::Point));
    n.transform = lamina_scene::kurbo::Affine::translate((20.0, 70.0));
    doc.graph.insert(parent, 0, n).unwrap()
}

fn res<'a>(fonts: &'a FontStore, images: &'a dyn ImageProvider) -> ExportResources<'a> {
    ExportResources { fonts, images }
}

fn opts(profile: PdfProfile) -> ExportOptions {
    ExportOptions {
        timestamp: Some(Timestamp { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5 }),
        ..ExportOptions::new(profile, "Test document")
    }
}

fn export(doc: &DocumentModel, o: &ExportOptions) -> (Vec<u8>, ExportReport) {
    let fonts = FontStore::new();
    export_pdf(doc, o, &res(&fonts, &NoImages)).expect("export succeeds")
}

fn load(bytes: &[u8]) -> Document {
    Document::load_mem(bytes).expect("output parses")
}

fn deref<'a>(d: &'a Document, o: &'a Object) -> &'a Object {
    d.dereference(o).map(|(_, o)| o).unwrap_or(o)
}

fn dict<'a>(d: &'a Document, o: &'a Object) -> &'a Dictionary {
    deref(d, o).as_dict().expect("dictionary")
}

fn get<'a>(d: &'a Document, from: &'a Dictionary, key: &str) -> Option<&'a Object> {
    from.get(key.as_bytes()).ok().map(|o| deref(d, o))
}

fn name(o: &Object) -> String {
    String::from_utf8_lossy(o.as_name().expect("name")).into_owned()
}

fn nums(o: &Object) -> Vec<f32> {
    o.as_array().expect("array").iter().map(|x| x.as_float().unwrap_or_else(|_| x.as_i64().unwrap() as f32)).collect()
}

fn first_page(d: &Document) -> &Dictionary {
    let (_, id) = d.get_pages().into_iter().next().unwrap();
    d.get_dictionary(id).unwrap()
}

fn page_content(d: &Document) -> String {
    let (_, id) = d.get_pages().into_iter().next().unwrap();
    String::from_utf8_lossy(&d.get_page_content(id)).into_owned()
}

fn xmp_text(d: &Document) -> String {
    let cat = d.catalog().unwrap();
    let m = get(d, cat, "Metadata").expect("Metadata");
    String::from_utf8_lossy(&m.as_stream().unwrap().content).into_owned()
}

#[test]
fn multi_page_from_layout_pages_with_boxes_and_marks() {
    let mut doc = DocumentModel::new();
    for i in 0..2 {
        let page = Node::new("p", NodeKind::Page { spread: None, parent_page: None, overrides: vec![] });
        let id = doc.graph.insert(doc.graph.root(), i, page).unwrap();
        add_shape(&mut doc, id, fill(1.0, 0.0, 0.0, 1.0));
    }
    let mut o = opts(PdfProfile::Standard);
    o.bleed = 9.0;
    o.marks = Some(MarkSettings::default());
    let (bytes, report) = export(&doc, &o);
    assert!(bytes.starts_with(b"%PDF-1.7"));
    assert_eq!(report.pages, 2);

    let d = load(&bytes);
    assert_eq!(d.get_pages().len(), 2);
    let p = first_page(&d);
    // Default page 595x842, bleed 9 and slug 3 + 18 on each side: 30 pt around the trim.
    assert_eq!(nums(get(&d, p, "MediaBox").unwrap()), vec![0.0, 0.0, 655.0, 902.0]);
    assert_eq!(nums(get(&d, p, "TrimBox").unwrap()), vec![30.0, 30.0, 625.0, 872.0]);
    assert_eq!(nums(get(&d, p, "BleedBox").unwrap()), vec![21.0, 21.0, 634.0, 881.0]);
    assert_eq!(nums(get(&d, p, "CropBox").unwrap()), vec![0.0, 0.0, 655.0, 902.0]);
    let content = page_content(&d);
    assert!(content.contains("/CsAll cs"), "marks use the All separation");
}

#[test]
fn x4_writes_output_intent_icc_and_transparency() {
    let (mut doc, ab) = base_doc();
    let s = add_shape(&mut doc, ab, fill(0.2, 0.4, 0.6, 0.5));
    doc.graph.get_mut(s).unwrap().opacity = 0.5;
    let (bytes, _) = export(&doc, &opts(PdfProfile::X4));
    assert!(bytes.starts_with(b"%PDF-1.6"));
    let d = load(&bytes);
    let cat = d.catalog().unwrap();
    let intents = get(&d, cat, "OutputIntents").unwrap().as_array().unwrap();
    assert_eq!(intents.len(), 1);
    let oi = dict(&d, &intents[0]);
    assert_eq!(name(oi.get(b"S").unwrap()), "GTS_PDFX");
    let profile = get(&d, oi, "DestOutputProfile").unwrap().as_stream().unwrap();
    assert_eq!(profile.dict.get(b"N").unwrap().as_i64().unwrap(), 4);
    let raw = profile.decompressed_content().unwrap();
    assert_eq!(&raw[36..40], b"acsp");
    assert_eq!(&raw[16..20], b"CMYK");
    let info = d.trailer.get(b"Info").and_then(|o| d.dereference(o)).unwrap().1.as_dict().unwrap();
    assert_eq!(info.get(b"GTS_PDFXVersion").unwrap().as_str().unwrap(), b"PDF/X-4");
    assert!(xmp_text(&d).contains("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>"));
    // Live transparency: an ExtGState with ca < 1 and the sRGB ICCBased colour space.
    let content = page_content(&d);
    assert!(content.contains(" gs"));
    assert!(content.contains("/CsRGB cs"));
    assert!(bytes.windows(7).any(|w| w == b"/ca 0.5") || bytes.windows(6).any(|w| w == b"/ca 0."));
}

#[test]
fn x1a_rejects_transparency_lists_every_violation_and_writes_nothing() {
    let (mut doc, ab) = base_doc();
    let a = add_shape(&mut doc, ab, fill(1.0, 0.0, 0.0, 0.5));
    let b = add_shape(&mut doc, ab, fill(0.0, 1.0, 0.0, 1.0));
    doc.graph.get_mut(b).unwrap().opacity = 0.7;
    let o = opts(PdfProfile::X1a);
    let fonts = FontStore::new();
    let err = export_pdf(&doc, &o, &res(&fonts, &NoImages)).unwrap_err();
    let ExportError::Violations(v) = err else { panic!("expected violations") };
    assert_eq!(v.len(), 2);
    assert!(v.iter().all(|x| x.rule == "X1A-TRANSPARENCY"));
    let nodes: Vec<NodeId> = v.iter().filter_map(|x| x.node).collect();
    assert!(nodes.contains(&a) && nodes.contains(&b));

    // Nothing is written, and an existing file stays as it was.
    let dir = std::env::temp_dir().join(format!("lamina-export-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.pdf");
    std::fs::write(&path, b"previous").unwrap();
    assert!(matches!(export_pdf_to_path(&doc, &o, &res(&fonts, &NoImages), &path), Err(ExportError::Violations(_))));
    assert_eq!(std::fs::read(&path).unwrap(), b"previous");
    let missing = dir.join("never.pdf");
    assert!(export_pdf_to_path(&doc, &o, &res(&fonts, &NoImages), &missing).is_err());
    assert!(!missing.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn x1a_valid_document_is_cmyk_only_without_optional_content() {
    let (mut doc, ab) = base_doc();
    add_shape(&mut doc, ab, fill(1.0, 0.0, 0.0, 1.0));
    add_text(&mut doc, ab, "Print me");
    let die = doc.graph.insert(ab, 2, Node::new("die", NodeKind::Dieline { tag: DielineTag::Cut })).unwrap();
    doc.graph.insert(die, 0, Node::vector_path("line", vec![rect_path(0.0, 0.0, 200.0, 100.0)])).unwrap();

    let (bytes, report) = export(&doc, &opts(PdfProfile::X1a));
    assert!(bytes.starts_with(b"%PDF-1.4"));
    let d = load(&bytes);
    let cat = d.catalog().unwrap();
    assert!(cat.get(b"OCProperties").is_err(), "X-1a has no optional content");
    assert!(report.dieline_layers.is_empty());
    assert!(report.warnings.iter().any(|w| w.contains("optional content")));
    let content = page_content(&d);
    assert!(content.contains(" k\n") || content.contains(" k "), "colours are DeviceCMYK");
    assert!(!content.contains(" rg") && !content.contains(" RG"), "no RGB operators");
    let info = d.trailer.get(b"Info").and_then(|o| d.dereference(o)).unwrap().1.as_dict().unwrap();
    assert_eq!(info.get(b"GTS_PDFXVersion").unwrap().as_str().unwrap(), b"PDF/X-1a:2003");
    assert!(report.fonts_embedded.iter().any(|f| !f.is_empty()));
}

#[test]
fn x_profiles_require_a_title_and_a_cmyk_intent_for_x1a() {
    let (mut doc, ab) = base_doc();
    add_shape(&mut doc, ab, fill(1.0, 0.0, 0.0, 1.0));
    let mut o = opts(PdfProfile::X1a);
    o.title.clear();
    o.output_intent = OutputIntentSource::Srgb;
    let fonts = FontStore::new();
    let v = validate(&doc, &o, &res(&fonts, &NoImages));
    let rules: Vec<&str> = v.iter().map(|x| x.rule).collect();
    assert!(rules.contains(&"X-TITLE") && rules.contains(&"X1A-OUTPUT-INTENT"), "{rules:?}");
}

#[test]
fn dielines_become_separation_spot_layers_in_optional_content_groups() {
    let (mut doc, ab) = base_doc();
    let art = add_shape(&mut doc, ab, fill(0.0, 0.5, 0.0, 1.0));
    for (i, tag) in [DielineTag::Cut, DielineTag::SpotUv].into_iter().enumerate() {
        let die = doc.graph.insert(ab, i + 1, Node::new("die", NodeKind::Dieline { tag })).unwrap();
        doc.graph.insert(die, 0, Node::vector_path("line", vec![rect_path(5.0, 5.0, 100.0, 50.0)])).unwrap();
    }
    let _ = art;
    let (bytes, report) = export(&doc, &opts(PdfProfile::X4));
    assert_eq!(report.dieline_layers, vec!["Cut", "Spot UV"]);
    assert_eq!(report.spot_inks, vec!["Cut", "Spot UV"]);

    let d = load(&bytes);
    let cat = d.catalog().unwrap();
    let ocp = dict(&d, cat.get(b"OCProperties").unwrap());
    let ocgs = get(&d, ocp, "OCGs").unwrap().as_array().unwrap();
    let names: Vec<String> = ocgs
        .iter()
        .map(|o| String::from_utf8_lossy(dict(&d, o).get(b"Name").unwrap().as_str().unwrap()).into_owned())
        .collect();
    assert_eq!(names, vec!["Cut", "Spot UV"]);
    assert!(dict(&d, ocp.get(b"D").unwrap()).get(b"Order").is_ok());

    // Each spot ink is a Separation colour space with a CMYK alternate.
    let res_dict = dict(&d, first_page(&d).get(b"Resources").unwrap());
    let spaces = dict(&d, res_dict.get(b"ColorSpace").unwrap());
    let mut seps = Vec::new();
    for (_, v) in spaces.iter() {
        if let Ok(a) = deref(&d, v).as_array() {
            if a.first().and_then(|x| x.as_name().ok()) == Some(b"Separation") {
                seps.push(name(&a[1]));
                assert_eq!(name(deref(&d, &a[2])), "DeviceCMYK");
            }
        }
    }
    seps.sort();
    assert_eq!(seps, vec!["Cut", "Spot UV"]);
    // The layers are referenced from the page content, and the artwork has no spot colour.
    let props = dict(&d, res_dict.get(b"Properties").unwrap());
    assert_eq!(props.len(), 2);
    let content = page_content(&d);
    assert_eq!(content.matches("/OC /oc").count(), 2);
}

#[test]
fn dielines_do_not_change_artwork_when_excluded() {
    let (mut doc, ab) = base_doc();
    add_shape(&mut doc, ab, fill(0.0, 0.5, 0.0, 1.0));
    let (without, _) = export(&doc, &opts(PdfProfile::Standard));
    let die = doc.graph.insert(ab, 1, Node::new("die", NodeKind::Dieline { tag: DielineTag::Fold })).unwrap();
    doc.graph.insert(die, 0, Node::vector_path("line", vec![rect_path(0.0, 0.0, 10.0, 10.0)])).unwrap();
    let mut o = opts(PdfProfile::Standard);
    o.include_dielines = false;
    let (excluded, report) = export(&doc, &o);
    assert!(report.dieline_layers.is_empty());
    assert_eq!(load(&without).get_pages().len(), load(&excluded).get_pages().len());
    assert_eq!(page_content(&load(&without)), page_content(&load(&excluded)));
}

#[test]
fn text_is_embedded_as_a_subset_with_to_unicode() {
    let (mut doc, ab) = base_doc();
    add_text(&mut doc, ab, "Hello");
    let (bytes, report) = export(&doc, &opts(PdfProfile::Standard));
    assert_eq!(report.fonts_embedded.len(), 1);
    assert!(report.fonts_outlined.is_empty());

    let d = load(&bytes);
    let res_dict = dict(&d, first_page(&d).get(b"Resources").unwrap());
    let fonts = dict(&d, res_dict.get(b"Font").unwrap());
    assert_eq!(fonts.len(), 1);
    let font = dict(&d, fonts.iter().next().unwrap().1);
    assert_eq!(name(font.get(b"Subtype").unwrap()), "Type0");
    assert_eq!(name(font.get(b"Encoding").unwrap()), "Identity-H");
    let base = name(font.get(b"BaseFont").unwrap());
    assert_eq!(base.as_bytes()[6], b'+', "subset tag prefix in {base}");
    let tu = get(&d, font, "ToUnicode").unwrap().as_stream().unwrap().decompressed_content().unwrap();
    let tu = String::from_utf8_lossy(&tu);
    assert!(tu.contains("beginbfchar") || tu.contains("beginbfrange"));
    let descendants = deref(&d, font.get(b"DescendantFonts").unwrap()).as_array().unwrap();
    let cid = dict(&d, &descendants[0]);
    let desc = dict(&d, cid.get(b"FontDescriptor").unwrap());
    let file = get(&d, desc, "FontFile2").or_else(|| get(&d, desc, "FontFile3")).expect("embedded program");
    let program = file.as_stream().unwrap().decompressed_content().unwrap();
    let full = lamina_text::FontStore::new().fallback().data().len();
    assert!(!program.is_empty() && program.len() < full, "subset ({}) is smaller than the font ({full})", program.len());
    // 5 glyphs are shown, 2 bytes each.
    assert!(page_content(&d).matches(" Tj").count() >= 5);
}

#[test]
fn ua_tagged_pdf_has_struct_tree_alt_artifacts_and_identification() {
    let (mut doc, ab) = base_doc();
    // Reading order is by position: the figure sits below the heading in the document order
    // but above it on the page.
    let heading = add_text(&mut doc, ab, "Heading");
    doc.graph.get_mut(heading).unwrap().a11y.role = Some("h1".into());
    let fig = add_shape(&mut doc, ab, fill(0.0, 0.0, 1.0, 1.0));
    doc.graph.get_mut(fig).unwrap().a11y.alt = Some("A blue rectangle".into());
    let deco = add_shape(&mut doc, ab, fill(0.5, 0.5, 0.5, 1.0));
    doc.graph.get_mut(deco).unwrap().a11y.decorative = true;

    for (ua, part) in [(UaProfile::Ua1, 1), (UaProfile::Ua2, 2)] {
        let mut o = opts(PdfProfile::Standard);
        o.ua = Some(ua);
        o.language = "en-GB".into();
        let (bytes, _) = export(&doc, &o);
        let d = load(&bytes);
        let cat = d.catalog().unwrap();
        assert_eq!(cat.get(b"Lang").unwrap().as_str().unwrap(), b"en-GB");
        assert!(get(&d, cat, "MarkInfo").unwrap().as_dict().unwrap().get(b"Marked").unwrap().as_bool().unwrap());
        assert!(get(&d, cat, "ViewerPreferences").unwrap().as_dict().unwrap().get(b"DisplayDocTitle").unwrap().as_bool().unwrap());
        let x = xmp_text(&d);
        assert!(x.contains(&format!("<pdfuaid:part>{part}</pdfuaid:part>")), "{x}");
        assert!(x.contains("Test document"));
        let info = d.trailer.get(b"Info").and_then(|o| d.dereference(o)).unwrap().1.as_dict().unwrap();
        assert_eq!(info.get(b"Title").unwrap().as_str().unwrap(), b"Test document");

        let root = dict(&d, cat.get(b"StructTreeRoot").unwrap());
        let document = dict(&d, root.get(b"K").unwrap());
        assert_eq!(name(document.get(b"S").unwrap()), "Document");
        let kids = deref(&d, document.get(b"K").unwrap()).as_array().unwrap().clone();
        let elems: Vec<&Dictionary> = kids.iter().map(|k| dict(&d, k)).collect();
        let roles: Vec<String> = elems.iter().map(|e| name(e.get(b"S").unwrap())).collect();
        // Figure (top of the page) comes before the heading, and the artifact is not tagged.
        assert_eq!(roles, vec!["Figure", "H1"]);
        assert_eq!(elems[0].get(b"Alt").unwrap().as_str().unwrap(), b"A blue rectangle");
        assert!(elems[0].get(b"Pg").is_ok());
        // The parent tree maps each page's marked content ids back to the elements.
        let pt = dict(&d, root.get(b"ParentTree").unwrap());
        assert!(pt.get(b"Nums").is_ok());
        assert_eq!(first_page(&d).get(b"StructParents").unwrap().as_i64().unwrap(), 0);
        let content = page_content(&d);
        assert!(content.contains("/Figure <</MCID") || content.contains("/Figure <<\n/MCID") || content.contains("/MCID"));
        assert!(content.contains("/Artifact BMC"));
    }
}

#[test]
fn ua_flags_images_without_alt_and_missing_title() {
    let (mut doc, ab) = base_doc();
    let mut img = Node::new("photo", NodeKind::RasterLayer { image: BlobRef("a".into()), tiles: TileMeta::default(), alpha_lock: false });
    img.transform = lamina_scene::kurbo::Affine::IDENTITY;
    let id = doc.graph.insert(ab, 0, img).unwrap();
    let mut o = opts(PdfProfile::Standard);
    o.ua = Some(UaProfile::Ua1);
    o.title.clear();
    let fonts = FontStore::new();
    let v = validate(&doc, &o, &res(&fonts, &NoImages));
    let rules: Vec<&str> = v.iter().map(|x| x.rule).collect();
    assert!(rules.contains(&"UA-TITLE") && rules.contains(&"UA-FIGURE-ALT"), "{rules:?}");
    assert!(v.iter().any(|x| x.node == Some(id)));
    // Alt text on the image clears the rule.
    doc.graph.get_mut(id).unwrap().a11y.alt = Some("Photo".into());
    o.title = "T".into();
    assert!(validate(&doc, &o, &res(&fonts, &NoImages)).is_empty());
}

#[test]
fn raster_layers_are_flate_image_xobjects_with_soft_mask() {
    let (mut doc, ab) = base_doc();
    let blob = BlobRef("img".into());
    let n = Node::new("photo", NodeKind::RasterLayer { image: blob.clone(), tiles: TileMeta::default(), alpha_lock: false });
    doc.graph.insert(ab, 0, n).unwrap();
    let mut images: BTreeMap<BlobRef, RasterImage> = BTreeMap::new();
    let mut px = Vec::new();
    for i in 0..4u8 {
        px.extend_from_slice(&[i * 60, 10, 200, if i == 0 { 0 } else { 255 }]);
    }
    images.insert(blob, RasterImage { width: 2, height: 2, rgba: px });
    let fonts = FontStore::new();
    let (bytes, _) = export_pdf(&doc, &opts(PdfProfile::Standard), &res(&fonts, &images)).unwrap();
    let d = load(&bytes);
    let res_dict = dict(&d, first_page(&d).get(b"Resources").unwrap());
    let xo = dict(&d, res_dict.get(b"XObject").unwrap());
    let img = deref(&d, xo.iter().next().unwrap().1).as_stream().unwrap();
    assert_eq!(name(img.dict.get(b"Subtype").unwrap()), "Image");
    assert_eq!(name(img.dict.get(b"Filter").unwrap()), "FlateDecode");
    assert_eq!(img.decompressed_content().unwrap().len(), 12);
    let mask = get(&d, &img.dict, "SMask").unwrap().as_stream().unwrap();
    assert_eq!(mask.decompressed_content().unwrap(), vec![0, 255, 255, 255]);

    // X-1a rejects the alpha channel.
    let v = validate(&doc, &opts(PdfProfile::X1a), &res(&fonts, &images));
    assert!(v.iter().any(|x| x.rule == "X1A-IMAGE-ALPHA"));
}

#[test]
fn spot_swatches_print_as_separation_colours() {
    let (mut doc, ab) = base_doc();
    let sw = doc.add_swatch("Brand", Rgba::new(0.9, 0.1, 0.1, 1.0));
    let s = add_shape(&mut doc, ab, fill(0.9, 0.1, 0.1, 1.0));
    doc.graph
        .get_mut(s)
        .unwrap()
        .swatch_bindings
        .push(lamina_scene::SwatchBinding { property: "fill".into(), swatch: sw });
    let mut o = opts(PdfProfile::X1a);
    o.spots.push(lamina_prepress::SpotSwatch { name: "Brand Red".into(), cmyk: lamina_color::Cmyk { c: 0.0, m: 0.9, y: 0.8, k: 0.0 } });
    o.swatch_spots.insert(sw, "Brand Red".into());
    let (bytes, report) = export(&doc, &o);
    assert_eq!(report.spot_inks, vec!["Brand Red"]);
    let d = load(&bytes);
    assert!(page_content(&d).contains("/Sp0 cs"));

    // A mapping to an undefined ink is reported.
    o.spots.clear();
    let fonts = FontStore::new();
    let v = validate(&doc, &o, &res(&fonts, &NoImages));
    assert!(v.iter().any(|x| x.rule == "SPOT-UNDEFINED"));
}

#[test]
fn atomic_write_replaces_the_file() {
    let (mut doc, ab) = base_doc();
    add_shape(&mut doc, ab, fill(1.0, 0.0, 0.0, 1.0));
    let dir = std::env::temp_dir().join(format!("lamina-export-write-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.pdf");
    std::fs::write(&path, b"old").unwrap();
    let fonts = FontStore::new();
    let report = export_pdf_to_path(&doc, &opts(PdfProfile::Standard), &res(&fonts, &NoImages), &path).unwrap();
    let written = std::fs::read(&path).unwrap();
    assert_eq!(written.len(), report.bytes);
    assert!(written.starts_with(b"%PDF-"));
    let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
    assert!(leftovers.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn empty_document_is_rejected() {
    let doc = DocumentModel::new();
    let fonts = FontStore::new();
    let v = validate(&doc, &opts(PdfProfile::Standard), &res(&fonts, &NoImages));
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].rule, "PDF-NO-PAGES");
}

#[test]
fn cancelled_export_stops_and_writes_no_file() {
    let (mut doc, ab) = base_doc();
    add_shape(&mut doc, ab, fill(1.0, 0.0, 0.0, 1.0));
    let fonts = FontStore::new();
    let o = opts(PdfProfile::Standard);
    let dir = std::env::temp_dir().join(format!("lamina-export-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("out.pdf");
    // Stop at the first page checkpoint, and again at the last one before the file is written.
    for limit in [0.05, 0.9] {
        let r = export_pdf_to_path_with(&doc, &o, &res(&fonts, &NoImages), &dest, &|f| f < limit);
        assert!(matches!(r, Err(ExportError::Cancelled)), "limit {limit}");
        assert!(!dest.exists());
    }
    let ok = export_pdf_to_path_with(&doc, &o, &res(&fonts, &NoImages), &dest, &|_| true);
    assert!(ok.is_ok() && dest.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
