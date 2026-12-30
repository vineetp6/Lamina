//! Profile validation (Req 55.4). Every rule that the Document breaks is listed, and the
//! writer refuses to produce a file while the list is not empty.

use std::collections::BTreeSet;

use lamina_scene::{BlendMode, DocumentModel, Node, NodeKind};

use crate::icc;
use crate::options::{ExportOptions, ExportResources, OutputIntentSource, PdfProfile, Violation};
use crate::targets::{is_labelled, targets, walk};

/// Canonical structure type for an `A11yMeta::role` string, if it is one this writer emits.
pub(crate) fn struct_role(role: &str) -> Option<&'static str> {
    const ROLES: [&str; 17] = [
        "P", "H", "H1", "H2", "H3", "H4", "H5", "H6", "Caption", "BlockQuote", "Code", "Quote", "Span", "Note",
        "Figure", "Formula", "Sect",
    ];
    ROLES.iter().copied().find(|r| r.eq_ignore_ascii_case(role.trim()))
}

fn v(rule: &'static str, node: Option<&Node>, message: impl Into<String>) -> Violation {
    Violation { rule, node: node.map(|n| n.id), message: message.into() }
}

fn describe(n: &Node) -> String {
    format!("\"{}\"", n.name)
}

/// Why `n` would need live transparency, if it does.
fn transparency_reasons(n: &Node, res: &ExportResources<'_>) -> Vec<String> {
    let mut out = Vec::new();
    if n.opacity < 1.0 {
        out.push(format!("layer opacity {:.0}%", n.opacity * 100.0));
    }
    if n.fill_opacity < 1.0 {
        out.push(format!("fill opacity {:.0}%", n.fill_opacity * 100.0));
    }
    if n.blend != BlendMode::Normal {
        out.push(format!("blend mode {:?}", n.blend));
    }
    if n.mask.is_some() {
        out.push("mask".into());
    }
    if !n.appearance.effects.is_empty()
        || !n.appearance.styles.is_empty()
        || n.appearance.layer_styles.iter().any(|s| !s.effects.is_empty())
    {
        out.push("effects (shadows, glows or layer styles)".into());
    }
    match &n.kind {
        NodeKind::VectorPath { fill, stroke, .. } => {
            let legacy = fill.iter().map(|f| f.color.a).chain(stroke.iter().map(|s| s.color.a));
            let stack = n
                .appearance
                .fills
                .iter()
                .map(|f| f.color.a)
                .chain(n.appearance.strokes.iter().map(|s| s.stroke.color.a));
            if legacy.chain(stack).any(|a| a < 1.0) {
                out.push("a fill or stroke colour with alpha below 100%".into());
            }
        }
        NodeKind::TextFrame { .. } => {
            if let Some(t) = &n.text {
                if t.base.fill.a < 1.0 || t.runs.iter().any(|r| r.patch.fill.is_some_and(|c| c.a < 1.0)) {
                    out.push("text colour with alpha below 100%".into());
                }
            }
        }
        NodeKind::RasterLayer { image, .. } => {
            if res.images.image(image).is_some_and(|i| i.has_alpha()) {
                out.push("an image with an alpha channel".into());
            }
        }
        NodeKind::SmartContainer { content, .. } => {
            let img = match content {
                lamina_scene::ContentRef::Blob(b) => res.images.image(b),
                lamina_scene::ContentRef::Linked(p) => res.images.linked(p),
                _ => None,
            };
            if img.is_some_and(|i| i.has_alpha()) {
                out.push("an image with an alpha channel".into());
            }
        }
        _ => {}
    }
    out
}

/// Lists every rule the Document breaks for `opts`. An empty list means the export can run.
pub fn validate(doc: &DocumentModel, opts: &ExportOptions, res: &ExportResources<'_>) -> Vec<Violation> {
    let mut out = Vec::new();
    let tg = targets(doc);

    if tg.is_empty() {
        out.push(v("PDF-NO-PAGES", None, "the document has no Pages or Artboards to export"));
    }
    for (i, t) in tg.iter().enumerate() {
        if !(t.size.width.is_finite() && t.size.height.is_finite() && t.size.width > 0.0 && t.size.height > 0.0) {
            out.push(v("PDF-PAGE-SIZE", None, format!("page {} (\"{}\") has no usable size", i + 1, t.label)));
        }
    }
    if !(opts.units_per_inch.is_finite() && opts.units_per_inch > 0.0) {
        out.push(v("PDF-UNITS", None, "units per inch must be a positive number"));
    }
    if !(opts.bleed.is_finite() && opts.bleed >= 0.0) {
        out.push(v("PDF-BLEED", None, "bleed must be zero or more"));
    }
    if let Some(m) = &opts.marks {
        let ok = [m.offset, m.length, m.weight].iter().all(|x| x.is_finite() && *x >= 0.0) && m.weight > 0.0;
        if !ok {
            out.push(v("PDF-MARKS", None, "mark offset, length and weight must be positive numbers"));
        }
    }

    // Spot inks.
    let mut names = BTreeSet::new();
    for s in &opts.spots {
        if s.name.trim().is_empty() {
            out.push(v("SPOT-NAME", None, "a spot ink has an empty name"));
        } else if !names.insert(s.name.as_str()) {
            out.push(v("SPOT-DUPLICATE", None, format!("spot ink \"{}\" is defined twice", s.name)));
        }
    }
    for (sw, name) in &opts.swatch_spots {
        if !names.contains(name.as_str()) {
            out.push(v("SPOT-UNDEFINED", None, format!("swatch {} refers to spot ink \"{name}\", which is not defined", sw.0)));
        }
    }

    if opts.profile.is_x() {
        if opts.title.trim().is_empty() {
            out.push(v("X-TITLE", None, "PDF/X requires a document title"));
        }
        match &opts.output_intent {
            OutputIntentSource::GenericCmyk => {}
            OutputIntentSource::Srgb => {
                if opts.profile == PdfProfile::X1a {
                    out.push(v("X1A-OUTPUT-INTENT", None, "PDF/X-1a requires a CMYK output intent, not sRGB"));
                }
            }
            OutputIntentSource::Custom { profile, identifier } => {
                if identifier.trim().is_empty() {
                    out.push(v("X-OUTPUT-INTENT", None, "the output condition identifier is empty"));
                }
                match icc::inspect(profile) {
                    Err(e) => out.push(v("X-OUTPUT-INTENT", None, e)),
                    Ok(info) => {
                        if opts.profile == PdfProfile::X1a && &info.space != b"CMYK" {
                            out.push(v("X1A-OUTPUT-INTENT", None, "PDF/X-1a requires a CMYK output profile"));
                        }
                    }
                }
            }
        }
    }

    if opts.ua.is_some() {
        if opts.title.trim().is_empty() {
            out.push(v("UA-TITLE", None, "PDF/UA requires a document title"));
        }
        let lang_ok = !opts.language.is_empty()
            && opts.language.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && opts.language.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
        if !lang_ok {
            out.push(v("UA-LANG", None, format!("\"{}\" is not a valid language tag", opts.language)));
        }
    }

    for t in &tg {
        walk(doc, t, opts.include_dielines, &mut |n, _tag, covered| {
            if opts.profile == PdfProfile::X1a {
                let why = transparency_reasons(n, res);
                if !why.is_empty() {
                    let rule = if why.iter().any(|w| w.contains("alpha channel")) { "X1A-IMAGE-ALPHA" } else { "X1A-TRANSPARENCY" };
                    out.push(v(rule, Some(n), format!("{} uses {}; PDF/X-1a forbids transparency", describe(n), why.join(", "))));
                }
            }
            if opts.ua.is_some() && !covered && !is_labelled(n) {
                let is_image = match &n.kind {
                    NodeKind::RasterLayer { .. } => true,
                    NodeKind::SmartContainer { content, .. } => !matches!(content, lamina_scene::ContentRef::Empty),
                    _ => false,
                };
                if is_image {
                    out.push(v("UA-FIGURE-ALT", Some(n), format!("image {} has no alternative text and is not marked decorative", describe(n))));
                }
            }
        });
    }
    out
}
