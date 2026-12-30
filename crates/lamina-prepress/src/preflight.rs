//! Preflight: independent rules, each producing `{rule, severity, node, message}` (Req 40.4, 40.5).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lamina_color::{rgb_to_cmyk, Cmyk, Rgb};
use lamina_scene::{ContentRef, DocumentModel, Node, NodeId, NodeKind, Rgba, TextContent, TextStyle};
use lamina_text::{layout_text, FontStore, FrameSpec};

use crate::ink::{is_registration, is_rich_black};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// One Preflight finding.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub rule: String,
    pub severity: Severity,
    pub node: Option<NodeId>,
    pub message: String,
}

/// A named spot ink with its CMYK value.
#[derive(Clone, Debug, PartialEq)]
pub struct SpotSwatch {
    pub name: String,
    pub cmyk: Cmyk,
}

#[derive(Clone, Debug)]
pub struct PreflightOptions {
    /// Minimum effective resolution (Req 40.4).
    pub min_ppi: f64,
    /// Document units per inch (72 for point-based documents).
    pub units_per_inch: f64,
    /// Text at or below this size counts as body text.
    pub body_text_max_size: f64,
    /// Folder that relative link paths resolve against (usually the `.lamina` file's folder).
    pub base_dir: Option<PathBuf>,
}

impl Default for PreflightOptions {
    fn default() -> Self {
        Self { min_ppi: 300.0, units_per_inch: 72.0, body_text_max_size: 14.0, base_dir: None }
    }
}

/// Everything a rule may look at.
pub struct PreflightContext<'a> {
    pub doc: &'a DocumentModel,
    pub fonts: &'a FontStore,
    pub options: PreflightOptions,
    /// Colours set directly in CMYK on a node (the document stores RGB only). Used by the
    /// text colour rules; without an entry the RGB fill is converted.
    pub ink_overrides: BTreeMap<NodeId, Cmyk>,
    /// Spot inks in use.
    pub spots: Vec<SpotSwatch>,
    /// Pixel sizes of images keyed by blob reference or link path, for images that cannot be
    /// read from disk.
    pub image_sizes: BTreeMap<String, (u32, u32)>,
}

impl<'a> PreflightContext<'a> {
    pub fn new(doc: &'a DocumentModel, fonts: &'a FontStore) -> Self {
        Self {
            doc,
            fonts,
            options: PreflightOptions::default(),
            ink_overrides: BTreeMap::new(),
            spots: Vec::new(),
            image_sizes: BTreeMap::new(),
        }
    }

    pub(crate) fn resolve_path(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        match (&self.options.base_dir, path.is_relative()) {
            (Some(base), true) => base.join(path),
            _ => path.to_path_buf(),
        }
    }
}

/// A single independent check.
pub trait PreflightRule {
    fn id(&self) -> &'static str;
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue>;
}

/// All built-in rules.
pub fn default_rules() -> Vec<Box<dyn PreflightRule>> {
    vec![
        Box::new(OversetText),
        Box::new(MissingFonts),
        Box::new(BrokenLinks),
        Box::new(LowPpi),
        Box::new(SpotConflict),
        Box::new(RegistrationText),
        Box::new(RichBlackBodyText),
    ]
}

/// Runs `rules` and returns their issues, most severe first. Each rule runs independently.
pub fn run_preflight(cx: &PreflightContext<'_>, rules: &[Box<dyn PreflightRule>]) -> Vec<Issue> {
    let mut all: Vec<Issue> = rules.iter().flat_map(|r| r.check(cx)).collect();
    all.sort_by_key(|a| std::cmp::Reverse(a.severity));
    all
}

fn issue(rule: &str, severity: Severity, node: Option<NodeId>, message: String) -> Issue {
    Issue { rule: rule.to_string(), severity, node, message }
}

fn text_frames<'a>(cx: &'a PreflightContext<'_>) -> impl Iterator<Item = (&'a Node, &'a TextContent, FrameSpec)> {
    cx.doc.graph.iter().filter_map(|n| match (&n.kind, &n.text) {
        (NodeKind::TextFrame { column, auto_size, .. }, Some(t)) => {
            Some((n, t, FrameSpec { columns: *column, auto_size: *auto_size }))
        }
        _ => None,
    })
}

/// Overset text (Req 40.4).
pub struct OversetText;

impl PreflightRule for OversetText {
    fn id(&self) -> &'static str {
        "overset-text"
    }
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue> {
        text_frames(cx)
            .filter(|(_, t, f)| layout_text(cx.fonts, t, f).overset)
            .map(|(n, _, _)| issue(self.id(), Severity::Error, Some(n.id), format!("Text in \"{}\" does not fit its frame", n.name)))
            .collect()
    }
}

/// Fonts that are not installed (Req 40.4).
pub struct MissingFonts;

impl PreflightRule for MissingFonts {
    fn id(&self) -> &'static str {
        "missing-font"
    }
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue> {
        let mut out = Vec::new();
        for (n, t, f) in text_frames(cx) {
            for fam in layout_text(cx.fonts, t, &f).missing_fonts {
                out.push(issue(self.id(), Severity::Error, Some(n.id), format!("Font \"{fam}\" used in \"{}\" is missing", n.name)));
            }
        }
        out
    }
}

/// Linked files that no longer exist (Req 40.4).
pub struct BrokenLinks;

impl PreflightRule for BrokenLinks {
    fn id(&self) -> &'static str {
        "broken-link"
    }
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue> {
        let mut out = Vec::new();
        for n in cx.doc.graph.iter() {
            if let NodeKind::SmartContainer { content: ContentRef::Linked(p), .. } = &n.kind {
                if !cx.resolve_path(p).is_file() {
                    out.push(issue(self.id(), Severity::Error, Some(n.id), format!("Linked file \"{p}\" of \"{}\" is missing", n.name)));
                }
            }
        }
        for a in &cx.doc.assets.assets {
            if let Some(p) = &a.link_path {
                if !cx.resolve_path(p).is_file() {
                    out.push(issue(self.id(), Severity::Error, None, format!("Linked asset \"{p}\" is missing")));
                }
            }
        }
        out
    }
}

/// Images placed below the minimum resolution (Req 40.4): `image_px / placed_inches`.
pub struct LowPpi;

impl LowPpi {
    fn pixel_size(cx: &PreflightContext<'_>, n: &Node) -> Option<(u32, u32)> {
        match &n.kind {
            NodeKind::RasterLayer { image, tiles, .. } => cx
                .image_sizes
                .get(&image.0)
                .copied()
                .or((tiles.width > 0 && tiles.height > 0).then_some((tiles.width, tiles.height))),
            NodeKind::SmartContainer { content: ContentRef::Linked(p), .. } => cx
                .image_sizes
                .get(p)
                .copied()
                .or_else(|| image::ImageReader::open(cx.resolve_path(p)).ok()?.with_guessed_format().ok()?.into_dimensions().ok()),
            NodeKind::SmartContainer { content: ContentRef::Blob(b), .. } => cx.image_sizes.get(&b.0).copied(),
            _ => None,
        }
    }
}

impl PreflightRule for LowPpi {
    fn id(&self) -> &'static str {
        "low-ppi"
    }
    /// An image occupies one document unit per pixel at scale 1, so the placed width in inches
    /// is `px * scale / units_per_inch`.
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue> {
        let mut out = Vec::new();
        for n in cx.doc.graph.iter() {
            let Some((px_w, _)) = Self::pixel_size(cx, n) else { continue };
            let m = cx.doc.graph.world_transform(n.id).as_coeffs();
            let scale = m[0].hypot(m[1]);
            let inches = f64::from(px_w) * scale / cx.options.units_per_inch;
            if px_w == 0 || inches <= 0.0 || !inches.is_finite() {
                continue;
            }
            let ppi = f64::from(px_w) / inches;
            if ppi < cx.options.min_ppi {
                out.push(issue(
                    self.id(),
                    Severity::Warning,
                    Some(n.id),
                    format!("\"{}\" has an effective resolution of {ppi:.0} PPI, below {:.0}", n.name, cx.options.min_ppi),
                ));
            }
        }
        out
    }
}

/// Spot colours that share a name but differ in value (Req 40.4).
pub struct SpotConflict;

impl PreflightRule for SpotConflict {
    fn id(&self) -> &'static str {
        "spot-conflict"
    }
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue> {
        let mut first: BTreeMap<&str, Cmyk> = BTreeMap::new();
        let mut reported: Vec<&str> = Vec::new();
        let mut out = Vec::new();
        let differs = |a: Cmyk, b: Cmyk| {
            (a.c - b.c).abs() > 1e-4 || (a.m - b.m).abs() > 1e-4 || (a.y - b.y).abs() > 1e-4 || (a.k - b.k).abs() > 1e-4
        };
        for s in &cx.spots {
            match first.get(s.name.as_str()) {
                None => {
                    first.insert(&s.name, s.cmyk);
                }
                Some(&v) if differs(v, s.cmyk) && !reported.contains(&s.name.as_str()) => {
                    reported.push(&s.name);
                    out.push(issue(self.id(), Severity::Error, None, format!("Spot colour \"{}\" is defined with different values", s.name)));
                }
                _ => {}
            }
        }
        out
    }
}

fn rgba_cmyk(c: Rgba) -> Cmyk {
    rgb_to_cmyk(Rgb::new(f64::from(c.r), f64::from(c.g), f64::from(c.b)))
}

/// Effective styles of a story: the base style plus each run's patch.
fn effective_styles(t: &TextContent) -> Vec<TextStyle> {
    let mut v = vec![t.base.clone()];
    for r in &t.runs {
        let mut s = t.base.clone();
        r.patch.apply(&mut s);
        v.push(s);
    }
    v
}

fn text_inks(cx: &PreflightContext<'_>, n: &Node, t: &TextContent) -> Vec<(TextStyle, Cmyk)> {
    effective_styles(t)
        .into_iter()
        .map(|s| {
            let c = cx.ink_overrides.get(&n.id).copied().unwrap_or_else(|| rgba_cmyk(s.fill));
            (s, c)
        })
        .collect()
}

/// Text set in registration colour (Req 40.4).
pub struct RegistrationText;

impl PreflightRule for RegistrationText {
    fn id(&self) -> &'static str {
        "registration-text"
    }
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue> {
        text_frames(cx)
            .filter(|(n, t, _)| text_inks(cx, n, t).iter().any(|(_, c)| is_registration(*c)))
            .map(|(n, _, _)| issue(self.id(), Severity::Error, Some(n.id), format!("Text in \"{}\" uses the registration colour", n.name)))
            .collect()
    }
}

/// Body text in a rich black, which misregisters at small sizes (Req 40.4).
pub struct RichBlackBodyText;

impl PreflightRule for RichBlackBodyText {
    fn id(&self) -> &'static str {
        "rich-black-body-text"
    }
    fn check(&self, cx: &PreflightContext<'_>) -> Vec<Issue> {
        text_frames(cx)
            .filter(|(n, t, _)| {
                text_inks(cx, n, t).iter().any(|(s, c)| s.size <= cx.options.body_text_max_size && is_rich_black(*c))
            })
            .map(|(n, _, _)| issue(self.id(), Severity::Warning, Some(n.id), format!("Body text in \"{}\" uses a rich black", n.name)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{AutoSize, BlobRef, ColumnSpec, StylePatch, StyleRun, TextMode, TileMeta};
    use lamina_scene::kurbo::{Affine, Size};

    fn story(text: &str, mode: TextMode) -> TextContent {
        TextContent::new(text, mode)
    }

    fn add_text(doc: &mut DocumentModel, name: &str, t: TextContent) -> NodeId {
        let root = doc.graph.root();
        let ab = doc.graph.insert(root, 0, Node::artboard("ab", Size::new(1000.0, 1000.0))).unwrap();
        let mut n = Node::new(
            name,
            NodeKind::TextFrame { story: lamina_scene::StoryId(0), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None },
        );
        n.text = Some(t);
        doc.graph.insert(ab, 0, n).unwrap()
    }

    fn ids(issues: &[Issue], rule: &str) -> Vec<Option<NodeId>> {
        issues.iter().filter(|i| i.rule == rule).map(|i| i.node).collect()
    }

    #[test]
    fn overset_and_missing_font() {
        let mut doc = DocumentModel::new();
        let mut t = story(&"word ".repeat(400), TextMode::Area { size: Size::new(60.0, 20.0) });
        t.base.family = "No Such Family".into();
        let id = add_text(&mut doc, "t", t);
        let fonts = FontStore::new();
        let cx = PreflightContext::new(&doc, &fonts);
        let issues = run_preflight(&cx, &default_rules());
        assert_eq!(ids(&issues, "overset-text"), vec![Some(id)]);
        assert_eq!(ids(&issues, "missing-font"), vec![Some(id)]);
        assert_eq!(issues[0].severity, Severity::Error);
    }

    #[test]
    fn clean_text_has_no_issues() {
        let mut doc = DocumentModel::new();
        add_text(&mut doc, "t", story("Hello", TextMode::Area { size: Size::new(400.0, 100.0) }));
        let fonts = FontStore::new();
        assert!(run_preflight(&PreflightContext::new(&doc, &fonts), &default_rules()).is_empty());
    }

    #[test]
    fn broken_links_and_ppi() {
        let mut doc = DocumentModel::new();
        let root = doc.graph.root();
        let ab = doc.graph.insert(root, 0, Node::artboard("ab", Size::new(1000.0, 1000.0))).unwrap();
        let sc = Node::new(
            "photo",
            NodeKind::SmartContainer { content: ContentRef::Linked("nope/missing.png".into()), filters: vec![], warp: None },
        );
        let sc = doc.graph.insert(ab, 0, sc).unwrap();
        let mut r = Node::new("raster", NodeKind::RasterLayer { image: BlobRef("b".into()), tiles: TileMeta { width: 300, height: 300, tile_size: 256 }, alpha_lock: false });
        // 300 px across 72 units = 1 inch at scale 1 (300 PPI is fine); scale 2 gives 150 PPI.
        r.transform = Affine::scale(2.0);
        let r = doc.graph.insert(ab, 1, r).unwrap();
        let fine = Node::new("fine", NodeKind::RasterLayer { image: BlobRef("c".into()), tiles: TileMeta { width: 300, height: 300, tile_size: 256 }, alpha_lock: false });
        doc.graph.insert(ab, 2, fine).unwrap();
        let fonts = FontStore::new();
        let mut cx = PreflightContext::new(&doc, &fonts);
        cx.options.units_per_inch = 300.0;
        let issues = run_preflight(&cx, &default_rules());
        assert_eq!(ids(&issues, "broken-link"), vec![Some(sc)]);
        assert_eq!(ids(&issues, "low-ppi"), vec![Some(r)]);
    }

    #[test]
    fn spot_conflict_reported_once() {
        let doc = DocumentModel::new();
        let fonts = FontStore::new();
        let mut cx = PreflightContext::new(&doc, &fonts);
        let sp = |n: &str, c: f64| SpotSwatch { name: n.into(), cmyk: Cmyk { c, m: 0.0, y: 0.0, k: 0.0 } };
        cx.spots = vec![sp("A", 0.1), sp("A", 0.2), sp("A", 0.3), sp("B", 0.5), sp("B", 0.5)];
        let issues = SpotConflict.check(&cx);
        assert_eq!(issues.len(), 1);
        assert!(issues[0].message.contains('A'));
    }

    #[test]
    fn registration_and_rich_black_text() {
        let mut doc = DocumentModel::new();
        let reg = add_text(&mut doc, "reg", story("x", TextMode::Point));
        let rich = add_text(&mut doc, "rich", {
            let mut t = story("x", TextMode::Point);
            t.base.size = 10.0;
            t
        });
        let big = add_text(&mut doc, "big", {
            let mut t = story("x", TextMode::Point);
            t.runs.push(StyleRun { start: 0, end: 1, patch: StylePatch { size: Some(48.0), ..Default::default() } });
            t.base.size = 48.0;
            t
        });
        let fonts = FontStore::new();
        let mut cx = PreflightContext::new(&doc, &fonts);
        cx.ink_overrides.insert(reg, Cmyk { c: 1.0, m: 1.0, y: 1.0, k: 1.0 });
        cx.ink_overrides.insert(rich, Cmyk { c: 0.6, m: 0.4, y: 0.4, k: 1.0 });
        cx.ink_overrides.insert(big, Cmyk { c: 0.6, m: 0.4, y: 0.4, k: 1.0 });
        let issues = run_preflight(&cx, &default_rules());
        assert_eq!(ids(&issues, "registration-text"), vec![Some(reg)]);
        assert_eq!(ids(&issues, "rich-black-body-text"), vec![Some(rich)]);
    }
}
