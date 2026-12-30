//! The PDF writer proper: walks the exported pages, builds content streams and shared
//! resources, then writes the document structure.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use lamina_color::{rgb_to_cmyk, Cmyk, Intent, Profile, Rgb, Transform, WorkingSpace};
use lamina_prepress::embedding_forbidden;
use lamina_scene::kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Size};
use lamina_scene::lamina_geom::stroke::{stroke_outline, Arrowhead, StrokeAlign};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::lamina_geom::width::variable_width_outline;
use lamina_scene::{
    AppearanceItem, BlendMode, Cap, ContentRef, DielineTag, DocumentModel, FillRule, ItemKind, Join, MaskKind, Node,
    NodeId, NodeKind, Rgba, TextMode,
};
use lamina_text::styles::resolve_content;
use lamina_text::thread::{layout_thread, thread_head, ThreadedLayout};
use lamina_text::{layout_text, placed_outline, FontFace, FrameSpec, PlacedGlyph};
use pdf_writer::types::{
    ColorSpaceOperand, LineCapStyle, LineJoinStyle, OutputIntentSubtype, TabOrder, TrappingStatus,
};
use pdf_writer::writers::StructTreeRoot;
use pdf_writer::{Content, Date, Filter, Name, Pdf, Rect as PdfRect, Ref, Str, TextStr};

use crate::fonts::{deflate, write_font, FontEntry, FontRefs};
use crate::icc;
use crate::options::{
    ExportError, ExportOptions, ExportReport, ExportResources, OutputIntentSource, PdfProfile, RasterImage, Timestamp,
};
use crate::targets::{render_children, targets, Target, MAX_DEPTH};
use crate::validate::struct_role;
use crate::xmp;

/// Default CMYK alternates of the Dieline spot inks. `ExportOptions::spots` overrides them.
fn dieline_alternate(tag: DielineTag) -> [f32; 4] {
    match tag {
        DielineTag::Cut => [0.0, 1.0, 0.0, 0.0],
        DielineTag::Crease => [1.0, 0.0, 0.0, 0.0],
        DielineTag::Perforation => [0.0, 0.0, 1.0, 0.0],
        DielineTag::Fold => [1.0, 0.0, 1.0, 0.0],
        DielineTag::Foil => [0.0, 0.3, 1.0, 0.2],
        DielineTag::Emboss => [0.5, 0.5, 0.0, 0.0],
        DielineTag::SpotUv => [0.0, 0.0, 0.0, 0.5],
    }
}

fn blend_name(b: BlendMode) -> Option<&'static str> {
    Some(match b {
        BlendMode::Normal | BlendMode::LinearBurn => return None,
        BlendMode::Multiply => "Multiply",
        BlendMode::Screen => "Screen",
        BlendMode::Overlay => "Overlay",
        BlendMode::Darken => "Darken",
        BlendMode::Lighten => "Lighten",
        BlendMode::ColorDodge => "ColorDodge",
        BlendMode::ColorBurn => "ColorBurn",
        BlendMode::HardLight => "HardLight",
        BlendMode::SoftLight => "SoftLight",
        BlendMode::Difference => "Difference",
        BlendMode::Exclusion => "Exclusion",
        BlendMode::Hue => "Hue",
        BlendMode::Saturation => "Saturation",
        BlendMode::Color => "Color",
        BlendMode::Luminosity => "Luminosity",
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Paint {
    Rgb([f32; 3]),
    /// sRGB through the ICCBased colour space `CsRGB`.
    IccRgb([f32; 3]),
    Cmyk([f32; 4]),
    /// Tint of the spot ink at this index.
    Spot(usize, f32),
    /// Tint of the `All` separation (printer's marks).
    All(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct GsKey {
    fill: u16,
    stroke: u16,
    blend: Option<&'static str>,
    op_fill: bool,
    op_stroke: bool,
}

impl GsKey {
    fn is_default(&self) -> bool {
        *self == GsKey { fill: 1000, stroke: 1000, blend: None, op_fill: false, op_stroke: false }
    }
}

fn q(a: f32) -> u16 {
    (a.clamp(0.0, 1.0) * 1000.0).round() as u16
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagState {
    /// The document is not tagged.
    Off,
    /// Content here still needs tagging.
    Free,
    /// Inside a marked-content sequence that already tags it.
    Inside,
}

#[derive(Clone, Copy)]
struct Ctx {
    opacity: f32,
    fill_opacity: f32,
    blend: BlendMode,
    dieline: Option<DielineTag>,
    tag: TagState,
}

struct Deferred {
    id: NodeId,
    local: Affine,
    parent: Affine,
    tag: DielineTag,
}

struct SpotInk {
    name: String,
    id: Ref,
}

struct UnitRec {
    page: usize,
    mcid: i32,
    /// `Figure`, `P`, `H1`, ...
    role: &'static str,
    alt: Option<String>,
    lang: Option<String>,
    bbox: Rect,
    elem: Ref,
    /// Explicit reading order of the node (`A11yMeta::reading_order`).
    explicit: Option<u32>,
}

/// Shared resources, named identically on every page.
#[derive(Default)]
struct Reg {
    fonts: Vec<FontEntry>,
    font_by_face: BTreeMap<u64, usize>,
    outlined: BTreeMap<u64, String>,
    embeddable: BTreeMap<u64, bool>,
    gs: BTreeMap<GsKey, (String, Ref)>,
    spots: Vec<SpotInk>,
    images: BTreeMap<String, (String, Ref, u32, u32)>,
    srgb: Option<Ref>,
    all_cs: Option<Ref>,
    ocgs: Vec<(DielineTag, String, Ref)>,
}

struct Geom {
    s: f32,
    ext: f32,
    w: f32,
    h: f32,
    bleed: f32,
}

struct PageOut {
    content: Ref,
    geom: Geom,
    media: (f32, f32),
}

fn affine6(a: Affine) -> [f32; 6] {
    let c = a.as_coeffs();
    [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32, c[4] as f32, c[5] as f32]
}

fn put_path(c: &mut Content, p: &BezPath) {
    let mut cur = Point::ZERO;
    let mut start = Point::ZERO;
    for el in p.elements() {
        match *el {
            PathEl::MoveTo(a) => {
                c.move_to(a.x as f32, a.y as f32);
                cur = a;
                start = a;
            }
            PathEl::LineTo(a) => {
                c.line_to(a.x as f32, a.y as f32);
                cur = a;
            }
            PathEl::QuadTo(p1, p2) => {
                let c1 = cur + (p1 - cur) * (2.0 / 3.0);
                let c2 = p2 + (p1 - p2) * (2.0 / 3.0);
                c.cubic_to(c1.x as f32, c1.y as f32, c2.x as f32, c2.y as f32, p2.x as f32, p2.y as f32);
                cur = p2;
            }
            PathEl::CurveTo(a, b, d) => {
                c.cubic_to(a.x as f32, a.y as f32, b.x as f32, b.y as f32, d.x as f32, d.y as f32);
                cur = d;
            }
            PathEl::ClosePath => {
                c.close_path();
                cur = start;
            }
        }
    }
}

fn union(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.union(b)),
        (a, None) => a,
        (None, b) => b,
    }
}

/// How RGB colours become CMYK for PDF/X-1a.
///
/// The built-in generic CMYK profile is exactly `rgb_to_cmyk`, so every intent gives the same
/// numbers for it. The document intent and black point compensation matter when the output
/// intent carries a real CMYK profile, and a Display P3 document is first converted to sRGB.
struct CmykConv {
    /// From the working RGB space to sRGB, when they differ.
    pre: Option<Transform>,
    /// From the working RGB space to the custom CMYK output profile.
    icc: Option<Transform>,
}

impl CmykConv {
    fn new(doc: &DocumentModel, intent: &OutputIntentSource) -> (CmykConv, Option<String>) {
        let c = &doc.color;
        let space = WorkingSpace::parse(&c.working_space).unwrap_or(WorkingSpace::Srgb);
        let rgb = space.rgb_profile();
        let i = match c.intent {
            lamina_scene::RenderingIntent::Perceptual => Intent::Perceptual,
            lamina_scene::RenderingIntent::RelativeColorimetric => Intent::RelativeColorimetric,
            lamina_scene::RenderingIntent::Saturation => Intent::Saturation,
            lamina_scene::RenderingIntent::AbsoluteColorimetric => Intent::AbsoluteColorimetric,
        };
        let bpc = c.black_point_compensation;
        let mut warning = None;
        if let OutputIntentSource::Custom { profile, .. } = intent {
            match Profile::parse(profile).and_then(|p| if p.channels() == 4 { Transform::new(&rgb, &p, i, bpc) } else { Err(lamina_color::IccError::Unsupported("not a CMYK profile".into())) }) {
                Ok(t) => return (CmykConv { pre: None, icc: Some(t) }, None),
                Err(e) => warning = Some(format!("the output intent profile could not be used for colour conversion ({e}); generic CMYK was used")),
            }
        }
        let pre = (space == WorkingSpace::DisplayP3).then(|| Transform::new(&rgb, &Profile::srgb(), i, bpc).ok()).flatten();
        (CmykConv { pre, icc: None }, warning)
    }

    fn convert(&self, r: f64, g: f64, b: f64) -> Cmyk {
        if let Some(t) = &self.icc {
            let o = t.convert([r, g, b, 0.0]);
            return Cmyk { c: o[0], m: o[1], y: o[2], k: o[3] };
        }
        let c = match &self.pre {
            Some(t) => t.convert_rgb(Rgb::new(r, g, b)),
            None => Rgb::new(r, g, b),
        };
        rgb_to_cmyk(c)
    }
}

struct Builder<'a> {
    doc: &'a DocumentModel,
    opts: &'a ExportOptions,
    res: &'a ExportResources<'a>,
    pdf: Pdf,
    next_ref: i32,
    reg: Reg,
    warnings: BTreeSet<String>,
    units: Vec<UnitRec>,
    /// Explicit reading order of the node being tagged.
    cur_order: Option<u32>,
    layouts: BTreeMap<NodeId, Option<ThreadedLayout>>,
    mcid: i32,
    page_idx: usize,
    unlabelled_shapes: usize,
    cmyk: CmykConv,
}

impl<'a> Builder<'a> {
    fn new_ref(&mut self) -> Ref {
        self.next_ref += 1;
        Ref::new(self.next_ref)
    }

    fn warn(&mut self, m: impl Into<String>) {
        self.warnings.insert(m.into());
    }

    fn tagged(&self) -> bool {
        self.opts.is_tagged()
    }

    // ---- colour ----------------------------------------------------------------------------

    fn srgb_ref(&mut self) -> Ref {
        if let Some(r) = self.reg.srgb {
            return r;
        }
        let r = self.new_ref();
        let profile = icc::srgb_profile();
        let packed = deflate(&profile);
        {
            let mut p = self.pdf.icc_profile(r, &packed);
            p.n(3).alternate_name(Name(b"DeviceRGB"));
            p.filter(Filter::FlateDecode);
        }
        self.reg.srgb = Some(r);
        r
    }

    fn all_ref(&mut self) -> Ref {
        if let Some(r) = self.reg.all_cs {
            return r;
        }
        let r = self.new_ref();
        {
            let mut sep = self.pdf.color_space(r).separation(Name(b"All"));
            sep.alternate_color_space().device_cmyk();
            sep.tint_exponential().domain([0.0, 1.0]).c0([0.0; 4]).c1([1.0; 4]).n(1.0);
        }
        self.reg.all_cs = Some(r);
        r
    }

    /// Index of the spot ink `name`, registering it on first use.
    fn spot(&mut self, name: &str) -> usize {
        if let Some(i) = self.reg.spots.iter().position(|s| s.name == name) {
            return i;
        }
        let from_opts = self
            .opts
            .spots
            .iter()
            .find(|s| s.name == name)
            .map(|s| [s.cmyk.c as f32, s.cmyk.m as f32, s.cmyk.y as f32, s.cmyk.k as f32]);
        let cmyk = from_opts
            .or_else(|| DielineTag::ALL.iter().find(|t| t.name() == name).map(|t| dieline_alternate(*t)))
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let id = self.new_ref();
        {
            let mut sep = self.pdf.color_space(id).separation(Name(name.as_bytes()));
            sep.alternate_color_space().device_cmyk();
            sep.tint_exponential().domain([0.0, 1.0]).c0([0.0; 4]).c1(cmyk).n(1.0);
        }
        self.reg.spots.push(SpotInk { name: name.to_string(), id });
        self.reg.spots.len() - 1
    }

    fn paint_rgba(&mut self, c: Rgba) -> Paint {
        let (r, g, b) = (c.r.clamp(0.0, 1.0), c.g.clamp(0.0, 1.0), c.b.clamp(0.0, 1.0));
        match self.opts.profile {
            PdfProfile::X1a => {
                let k = self.cmyk.convert(f64::from(r), f64::from(g), f64::from(b));
                Paint::Cmyk([k.c as f32, k.m as f32, k.y as f32, k.k as f32])
            }
            PdfProfile::X4 => {
                self.srgb_ref();
                Paint::IccRgb([r, g, b])
            }
            PdfProfile::Standard => Paint::Rgb([r, g, b]),
        }
    }

    /// The spot ink bound to `property` of `node` through a swatch, if any.
    fn bound_spot(&mut self, node: &Node, property: &str) -> Option<usize> {
        let b = node.swatch_bindings.iter().find(|b| b.property == property)?;
        let name = self.opts.swatch_spots.get(&b.swatch)?.clone();
        Some(self.spot(&name))
    }

    fn set_color(&mut self, c: &mut Content, p: Paint, stroke: bool) {
        let names;
        match p {
            Paint::Rgb([r, g, b]) => {
                if stroke {
                    c.set_stroke_rgb(r, g, b);
                } else {
                    c.set_fill_rgb(r, g, b);
                }
            }
            Paint::Cmyk([cy, m, y, k]) => {
                if stroke {
                    c.set_stroke_cmyk(cy, m, y, k);
                } else {
                    c.set_fill_cmyk(cy, m, y, k);
                }
            }
            Paint::IccRgb(v) => {
                if stroke {
                    c.set_stroke_color_space(ColorSpaceOperand::Named(Name(b"CsRGB"))).set_stroke_color(v);
                } else {
                    c.set_fill_color_space(ColorSpaceOperand::Named(Name(b"CsRGB"))).set_fill_color(v);
                }
            }
            Paint::Spot(i, t) => {
                names = format!("Sp{i}");
                let n = Name(names.as_bytes());
                if stroke {
                    c.set_stroke_color_space(ColorSpaceOperand::Named(n)).set_stroke_color([t]);
                } else {
                    c.set_fill_color_space(ColorSpaceOperand::Named(n)).set_fill_color([t]);
                }
            }
            Paint::All(t) => {
                self.all_ref();
                if stroke {
                    c.set_stroke_color_space(ColorSpaceOperand::Named(Name(b"CsAll"))).set_stroke_color([t]);
                } else {
                    c.set_fill_color_space(ColorSpaceOperand::Named(Name(b"CsAll"))).set_fill_color([t]);
                }
            }
        }
    }

    fn apply_gs(&mut self, c: &mut Content, key: GsKey) {
        if key.is_default() {
            return;
        }
        let id = match self.reg.gs.get(&key) {
            Some((_, r)) => *r,
            None => {
                let r = self.new_ref();
                let name = format!("GS{}", self.reg.gs.len());
                {
                    let mut g = self.pdf.ext_graphics(r);
                    g.pair(Name(b"ca"), f32::from(key.fill) / 1000.0);
                    g.pair(Name(b"CA"), f32::from(key.stroke) / 1000.0);
                    if let Some(b) = key.blend {
                        g.pair(Name(b"BM"), Name(b.as_bytes()));
                    }
                    if key.op_fill || key.op_stroke {
                        g.pair(Name(b"op"), key.op_fill);
                        g.pair(Name(b"OP"), key.op_stroke);
                        g.pair(Name(b"OPM"), 1i32);
                    }
                }
                self.reg.gs.insert(key, (name, r));
                r
            }
        };
        let name = self.reg.gs.values().find(|(_, r)| *r == id).map(|(n, _)| n.clone()).unwrap_or_default();
        c.set_parameters(Name(name.as_bytes()));
    }

    fn gs_key(&mut self, ctx: &Ctx, node: Option<&Node>, fill_alpha: f32, stroke_alpha: f32) -> GsKey {
        let blend = blend_name(ctx.blend);
        if ctx.blend == BlendMode::LinearBurn {
            self.warn("Linear Burn has no PDF blend mode; it is written as Normal");
        }
        let (op_fill, op_stroke) = match (ctx.dieline, node) {
            (Some(_), _) => (true, true),
            (None, Some(n)) => (n.overprint.fill, n.overprint.stroke),
            _ => (false, false),
        };
        GsKey {
            fill: q(fill_alpha * ctx.opacity * ctx.fill_opacity),
            stroke: q(stroke_alpha * ctx.opacity),
            blend,
            op_fill,
            op_stroke,
        }
    }

    // ---- images ----------------------------------------------------------------------------

    fn image_xobject(&mut self, key: String, img: &RasterImage) -> Option<(String, u32, u32)> {
        if let Some((n, _, w, h)) = self.reg.images.get(&key) {
            return Some((n.clone(), *w, *h));
        }
        if !img.is_valid() {
            self.warn(format!("image {key} has inconsistent dimensions and was skipped"));
            return None;
        }
        let px = (img.width as usize) * (img.height as usize);
        let profile = self.opts.profile;
        let srgb = if profile == PdfProfile::X4 { Some(self.srgb_ref()) } else { None };
        let mut colour = Vec::with_capacity(px * if profile == PdfProfile::X1a { 4 } else { 3 });
        for p in img.rgba.as_chunks::<4>().0 {
            if profile == PdfProfile::X1a {
                let k = self.cmyk.convert(f64::from(p[0]) / 255.0, f64::from(p[1]) / 255.0, f64::from(p[2]) / 255.0);
                for v in [k.c, k.m, k.y, k.k] {
                    colour.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            } else {
                colour.extend_from_slice(&p[..3]);
            }
        }
        let alpha: Option<Vec<u8>> = img.has_alpha().then(|| img.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect());
        let smask = alpha.map(|a| {
            let r = self.new_ref();
            let packed = deflate(&a);
            {
                let mut s = self.pdf.image_xobject(r, &packed);
                s.filter(Filter::FlateDecode);
                s.width(img.width as i32).height(img.height as i32);
                s.color_space().device_gray();
                s.bits_per_component(8);
            }
            r
        });
        let id = self.new_ref();
        let packed = deflate(&colour);
        {
            let mut x = self.pdf.image_xobject(id, &packed);
            x.filter(Filter::FlateDecode);
            x.width(img.width as i32).height(img.height as i32);
            match (profile, srgb) {
                (PdfProfile::X1a, _) => x.color_space().device_cmyk(),
                (PdfProfile::X4, Some(r)) => x.color_space().icc_based(r),
                _ => x.color_space().device_rgb(),
            }
            x.bits_per_component(8);
            if let Some(m) = smask {
                x.s_mask(m);
            }
        }
        let name = format!("Im{}", self.reg.images.len());
        self.reg.images.insert(key, (name.clone(), id, img.width, img.height));
        Some((name, img.width, img.height))
    }

    // ---- fonts -----------------------------------------------------------------------------

    fn face_embeddable(&mut self, face: &Arc<FontFace>) -> bool {
        if let Some(b) = self.reg.embeddable.get(&face.id) {
            return *b;
        }
        let ok = !embedding_forbidden(face.data(), face.index);
        self.reg.embeddable.insert(face.id, ok);
        if !ok {
            self.reg.outlined.insert(face.id, face.family.clone());
            self.warn(format!(
                "font \"{}\" does not allow embedding (OS/2 fsType); its text is drawn as outlines",
                face.family
            ));
        }
        ok
    }

    fn font_index(&mut self, face: &Arc<FontFace>) -> usize {
        if let Some(i) = self.reg.font_by_face.get(&face.id) {
            return *i;
        }
        let refs = FontRefs {
            type0: self.new_ref(),
            cid: self.new_ref(),
            descriptor: self.new_ref(),
            file: self.new_ref(),
            to_unicode: self.new_ref(),
        };
        let name = format!("F{}", self.reg.fonts.len());
        self.reg.fonts.push(FontEntry::new(face.clone(), name, refs));
        let i = self.reg.fonts.len() - 1;
        self.reg.font_by_face.insert(face.id, i);
        i
    }

    // ---- tagging ---------------------------------------------------------------------------

    fn open_unit(&mut self, c: &mut Content, role: &'static str, alt: Option<String>, lang: Option<String>, bbox: Rect) {
        let mcid = self.mcid;
        self.mcid += 1;
        let elem = self.new_ref();
        let explicit = self.cur_order;
        self.units.push(UnitRec { page: self.page_idx, mcid, role, alt, lang, bbox, elem, explicit });
        c.begin_marked_content_with_properties(Name(role.as_bytes())).properties().identify(mcid);
    }

    fn open_artifact(c: &mut Content) {
        c.begin_marked_content(Name(b"Artifact"));
    }

    // ---- geometry helpers ------------------------------------------------------------------

    fn bbox_of(&self, id: NodeId, world: Affine, depth: usize) -> Option<Rect> {
        let node = self.doc.graph.get(id)?;
        if !node.visible || depth > MAX_DEPTH {
            return None;
        }
        let world = world * node.transform;
        let mut r = match &node.kind {
            NodeKind::VectorPath { subpaths, .. } => {
                let mut bp = BezPath::new();
                for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                    bp.extend(to_bez_path(sp).elements().iter().copied());
                }
                (!bp.elements().is_empty()).then(|| (world * bp).bounding_box())
            }
            NodeKind::TextFrame { .. } => match node.text.as_ref().map(|t| &t.mode) {
                Some(TextMode::Area { size }) => Some(world.transform_rect_bbox(Rect::new(0.0, 0.0, size.width, size.height))),
                _ => Some(world.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0))),
            },
            NodeKind::RasterLayer { tiles, .. } => {
                Some(world.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(tiles.width), f64::from(tiles.height))))
            }
            _ => None,
        };
        for c in render_children(self.doc, node) {
            r = union(r, self.bbox_of(c, world, depth + 1));
        }
        r
    }

    // ---- drawing ---------------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn draw_node(
        &mut self,
        c: &mut Content,
        id: NodeId,
        local: Affine,
        parent_world: Affine,
        ctx: Ctx,
        depth: usize,
        deferred: &mut Vec<Deferred>,
    ) {
        let doc = self.doc;
        let Some(node) = doc.graph.get(id) else { return };
        if !node.visible || depth > MAX_DEPTH {
            return;
        }
        if let NodeKind::Dieline { tag } = node.kind {
            if !self.opts.include_dielines {
                return;
            }
            if ctx.dieline.is_none() {
                deferred.push(Deferred { id, local, parent: parent_world, tag });
                return;
            }
        }
        let world = parent_world * local;
        let mut ctx = ctx;
        ctx.opacity *= node.opacity;
        ctx.fill_opacity *= node.fill_opacity;
        if node.blend != BlendMode::Normal {
            ctx.blend = node.blend;
        }

        // Text is laid out first: a frame without glyphs draws and tags nothing.
        let glyphs = match node.kind {
            NodeKind::TextFrame { .. } => {
                let (g, t) = self.text_glyphs(node);
                if g.is_empty() {
                    return;
                }
                Some((g, t))
            }
            _ => None,
        };

        // Tagging decides how the subtree is wrapped.
        let mut opened = false;
        self.cur_order = node.a11y.reading_order;
        if ctx.tag == TagState::Free {
            let bbox = || self.bbox_of(id, parent_world, depth).unwrap_or(Rect::ZERO);
            if node.a11y.decorative {
                Self::open_artifact(c);
                opened = true;
                ctx.tag = TagState::Inside;
            } else if node.a11y.alt.as_deref().is_some_and(|a| !a.trim().is_empty()) {
                let bb = bbox();
                let alt = node.a11y.alt.clone();
                self.open_unit(c, "Figure", alt, None, bb);
                opened = true;
                ctx.tag = TagState::Inside;
            } else if let Some((g, _)) = &glyphs {
                let (role, lang) = self.text_role(node);
                let bb = world.transform_rect_bbox(glyph_bbox(g));
                self.open_unit(c, role, None, lang, bb);
                opened = true;
                ctx.tag = TagState::Inside;
            } else {
                match &node.kind {
                    NodeKind::RasterLayer { .. } => {
                        let bb = bbox();
                        self.open_unit(c, "Figure", None, None, bb);
                        opened = true;
                        ctx.tag = TagState::Inside;
                        self.warn("an image has no alternative text");
                    }
                    NodeKind::SmartContainer { content, .. } if !matches!(content, ContentRef::Empty | ContentRef::Node(_)) => {
                        let bb = bbox();
                        self.open_unit(c, "Figure", None, None, bb);
                        opened = true;
                        ctx.tag = TagState::Inside;
                        self.warn("an image has no alternative text");
                    }
                    NodeKind::VectorPath { .. } | NodeKind::Connector { .. } | NodeKind::Table { .. } => {
                        Self::open_artifact(c);
                        opened = true;
                        ctx.tag = TagState::Inside;
                        if matches!(node.kind, NodeKind::VectorPath { .. }) {
                            self.unlabelled_shapes += 1;
                        }
                    }
                    _ => {}
                }
            }
        }

        c.save_state();
        c.transform(affine6(local));
        self.apply_clip(c, node, world);

        match &node.kind {
            NodeKind::VectorPath { subpaths, .. } => self.draw_vector(c, node, subpaths, &ctx),
            NodeKind::TextFrame { .. } => {
                if let Some((g, t)) = &glyphs {
                    self.draw_text(c, node, g, t, &ctx);
                }
            }
            NodeKind::RasterLayer { image, .. } => match self.res.images.image(image) {
                Some(img) => self.draw_image(c, format!("blob:{}", image.0), &img, node, &ctx),
                None => self.warn(format!("raster layer \"{}\" has no pixel data and was skipped", node.name)),
            },
            NodeKind::SmartContainer { content, filters, warp } => {
                if filters.iter().any(|f| f.enabled) || warp.is_some() {
                    self.warn(format!("smart container \"{}\": filters and warps are not applied in PDF export", node.name));
                }
                match content {
                    ContentRef::Blob(b) => match self.res.images.image(b) {
                        Some(img) => self.draw_image(c, format!("blob:{}", b.0), &img, node, &ctx),
                        None => self.warn(format!("smart container \"{}\" has no pixel data and was skipped", node.name)),
                    },
                    ContentRef::Linked(p) => match self.res.images.linked(p) {
                        Some(img) => self.draw_image(c, format!("link:{p}"), &img, node, &ctx),
                        None => self.warn(format!("linked file {p} could not be read and was skipped")),
                    },
                    ContentRef::Node(n) => {
                        self.draw_node(c, *n, Affine::IDENTITY, world, Ctx { tag: ctx.tag, ..ctx }, depth + 1, deferred);
                    }
                    ContentRef::Empty => {}
                }
            }
            NodeKind::Adjustment { .. } => self.warn("adjustment layers are not applied in PDF export"),
            NodeKind::Connector { .. } => self.warn("connectors are not exported to PDF"),
            NodeKind::Table { .. } => self.warn("tables are not exported to PDF"),
            NodeKind::SymbolInstance { tint, overrides, .. } if tint.is_some() || !overrides.is_empty() => {
                self.warn(format!("symbol instance \"{}\": tint and overrides are not applied in PDF export", node.name));
            }
            _ => {}
        }

        for ch in render_children(doc, node) {
            let t = doc.graph.get(ch).map_or(Affine::IDENTITY, |n| n.transform);
            self.draw_node(c, ch, t, world, ctx, depth + 1, deferred);
        }
        c.restore_state();
        if opened {
            c.end_marked_content();
        }
    }

    fn apply_clip(&mut self, c: &mut Content, node: &Node, world: Affine) {
        let _ = world;
        if let NodeKind::Frame { size, clip: true, .. } = &node.kind {
            c.rect(0.0, 0.0, size.width as f32, size.height as f32).clip_nonzero().end_path();
        }
        if let Some(m) = &node.mask {
            match (&m.kind, m.inverted) {
                (MaskKind::Vector(mid), false) => {
                    let g = &self.doc.graph;
                    let nw = g.world_transform(node.id);
                    let det = nw.determinant();
                    if let (Some(mn), true) = (g.get(*mid), det.is_finite() && det.abs() > 1e-12) {
                        if let NodeKind::VectorPath { subpaths, .. } = &mn.kind {
                            let rel = nw.inverse() * g.world_transform(*mid);
                            let mut bp = BezPath::new();
                            for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                                bp.extend(to_bez_path(sp).elements().iter().copied());
                            }
                            let bp = rel * bp;
                            if bp.is_finite() && !bp.elements().is_empty() {
                                put_path(c, &bp);
                                c.clip_nonzero().end_path();
                                return;
                            }
                        }
                    }
                    self.warn(format!("mask of \"{}\" could not be applied", node.name));
                }
                _ => self.warn(format!("mask of \"{}\": only non-inverted vector masks are exported", node.name)),
            }
        }
    }

    fn draw_vector(&mut self, c: &mut Content, node: &Node, subpaths: &[lamina_scene::lamina_geom::SubPath], ctx: &Ctx) {
        let mut bez = BezPath::new();
        for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
            bez.extend(to_bez_path(sp).elements().iter().copied());
        }
        if bez.elements().is_empty() || !bez.is_finite() {
            return;
        }
        // Paint items with their swatch property path.
        struct Item {
            item: AppearanceItem,
            property: String,
        }
        let mut items: Vec<Item> = Vec::new();
        let (legacy_fill, legacy_stroke) = match &node.kind {
            NodeKind::VectorPath { fill, stroke, .. } => (*fill, *stroke),
            _ => (None, None),
        };
        if node.appearance.has_paint() {
            for r in node.appearance.ordered() {
                match r.kind {
                    ItemKind::Fill => {
                        if let Some(f) = node.appearance.fills.get(r.index) {
                            items.push(Item { item: AppearanceItem::Fill(*f), property: format!("fills.{}", r.index) });
                        }
                    }
                    ItemKind::Stroke => {
                        if let Some(s) = node.appearance.strokes.get(r.index) {
                            items.push(Item { item: AppearanceItem::Stroke(s.clone()), property: format!("strokes.{}", r.index) });
                        }
                    }
                }
            }
        } else {
            if let Some(f) = legacy_fill {
                items.push(Item { item: AppearanceItem::Fill(f), property: "fill".into() });
            }
            if let Some(s) = legacy_stroke {
                items.push(Item {
                    item: AppearanceItem::Stroke(lamina_scene::AppearanceStroke::new(s)),
                    property: "stroke".into(),
                });
            }
        }
        if !node.appearance.patterns.is_empty() {
            self.warn(format!("\"{}\": pattern fills are not exported to PDF", node.name));
        }
        if !node.appearance.effects.is_empty() || !node.appearance.styles.is_empty() {
            self.warn(format!("\"{}\": effects and layer styles are not exported to PDF", node.name));
        }

        let dieline_spot = ctx.dieline.map(|t| self.spot(t.name()));
        if dieline_spot.is_some() && items.is_empty() {
            items.push(Item {
                item: AppearanceItem::Stroke(lamina_scene::AppearanceStroke::new(lamina_scene::Stroke::new(Rgba::BLACK, 0.25))),
                property: "stroke".into(),
            });
        }

        for it in items {
            match it.item {
                AppearanceItem::Fill(f) => {
                    let paint = match dieline_spot.or_else(|| self.bound_spot(node, &it.property)) {
                        Some(i) => Paint::Spot(i, 1.0),
                        None => self.paint_rgba(f.color),
                    };
                    let key = self.gs_key(ctx, Some(node), f.color.a, 1.0);
                    c.save_state();
                    self.apply_gs(c, key);
                    self.set_color(c, paint, false);
                    put_path(c, &bez);
                    match f.rule {
                        FillRule::NonZero => c.fill_nonzero(),
                        FillRule::EvenOdd => c.fill_even_odd(),
                    };
                    c.restore_state();
                }
                AppearanceItem::Stroke(s) => {
                    let st = s.stroke;
                    let paint = match dieline_spot.or_else(|| self.bound_spot(node, &it.property)) {
                        Some(i) => Paint::Spot(i, 1.0),
                        None => self.paint_rgba(st.color),
                    };
                    let key = self.gs_key(ctx, Some(node), 1.0, st.color.a);
                    c.save_state();
                    self.apply_gs(c, key);
                    let outline = if let Some(wp) = &node.width_profile {
                        Some(variable_width_outline(&bez, wp, &st.outline_style(), 0.1))
                    } else if s.align != StrokeAlign::Centre || s.start_arrow != Arrowhead::None || s.end_arrow != Arrowhead::None {
                        let g = stroke_outline(&bez, &s.spec(), 0.1);
                        let mut all = g.body;
                        all.extend(g.heads.elements().iter().copied());
                        Some(all)
                    } else {
                        None
                    };
                    if let Some(o) = outline {
                        // Variable-width, aligned and arrowed strokes are filled outlines.
                        self.set_color(c, paint, false);
                        put_path(c, &o);
                        c.fill_nonzero();
                    } else {
                        self.set_color(c, paint, true);
                        c.set_line_width(st.width.max(0.0) as f32);
                        c.set_line_cap(match st.cap {
                            Cap::Butt => LineCapStyle::ButtCap,
                            Cap::Round => LineCapStyle::RoundCap,
                            Cap::Square => LineCapStyle::ProjectingSquareCap,
                        });
                        c.set_line_join(match st.join {
                            Join::Miter => LineJoinStyle::MiterJoin,
                            Join::Round => LineJoinStyle::RoundJoin,
                            Join::Bevel => LineJoinStyle::BevelJoin,
                        });
                        c.set_miter_limit(st.miter_limit.max(1.0) as f32);
                        if s.dashes.iter().all(|d| d.is_finite() && *d >= 0.0) && s.dashes.iter().sum::<f64>() > 0.0 {
                            c.set_dash_pattern(s.dashes.iter().map(|d| *d as f32), s.dash_offset as f32);
                        }
                        put_path(c, &bez);
                        c.stroke();
                    }
                    c.restore_state();
                }
            }
        }
    }

    fn draw_image(&mut self, c: &mut Content, key: String, img: &RasterImage, node: &Node, ctx: &Ctx) {
        let Some((name, w, h)) = self.image_xobject(key, img) else { return };
        let k = self.gs_key(ctx, Some(node), 1.0, 1.0);
        c.save_state();
        self.apply_gs(c, k);
        c.transform([w as f32, 0.0, 0.0, -(h as f32), 0.0, h as f32]);
        c.x_object(Name(name.as_bytes()));
        c.restore_state();
    }

    // ---- text ------------------------------------------------------------------------------

    fn text_role(&mut self, node: &Node) -> (&'static str, Option<String>) {
        let role = match node.a11y.role.as_deref() {
            Some(r) => match struct_role(r) {
                Some(s) => s,
                None => {
                    self.warn(format!("unknown structure role \"{r}\" on \"{}\"; written as P", node.name));
                    "P"
                }
            },
            None => "P",
        };
        let lang = node
            .text
            .as_ref()
            .and_then(|t| t.base.language.clone())
            .filter(|l| !l.eq_ignore_ascii_case(&self.opts.language));
        (role, lang)
    }

    /// Glyphs of a text frame and the story text their clusters index into.
    fn text_glyphs(&mut self, node: &Node) -> (Vec<PlacedGlyph>, String) {
        let doc = self.doc;
        let (Some(content), NodeKind::TextFrame { column, auto_size, .. }) = (&node.text, &node.kind) else {
            return (Vec::new(), String::new());
        };
        if matches!(content.mode, TextMode::Area { .. }) {
            let head = thread_head(&doc.graph, node.id);
            let store = self.res.fonts;
            let tl = self
                .layouts
                .entry(head)
                .or_insert_with(|| layout_thread(store, &doc.graph, head, &doc.styles));
            if let Some(tl) = tl {
                if let Some(f) = tl.frames.iter().find(|f| f.id == node.id) {
                    return (f.layout.glyphs.clone(), tl.text.clone());
                }
            }
        }
        let resolved = resolve_content(&doc.styles, content);
        let lay = layout_text(self.res.fonts, &resolved, &FrameSpec { columns: *column, auto_size: *auto_size });
        (lay.glyphs, resolved.text)
    }

    fn draw_text(&mut self, c: &mut Content, node: &Node, glyphs: &[PlacedGlyph], text: &str, ctx: &Ctx) {
        let mut starts: Vec<usize> = glyphs.iter().map(|g| g.cluster).collect();
        starts.sort_unstable();
        starts.dedup();
        let mut noted: BTreeSet<(u64, u16)> = BTreeSet::new();

        let mut in_text = false;
        let mut cur_font: Option<(usize, u32)> = None;
        let mut last_paint: Option<Paint> = None;
        let mut last_key: Option<GsKey> = None;

        for g in glyphs {
            let paint = self.paint_rgba(g.fill);
            let key = self.gs_key(ctx, Some(node), g.fill.a, 1.0);
            let embed = g.var.axes.is_empty() && self.face_embeddable(&g.face);
            if embed {
                let fi = self.font_index(&g.face);
                if !in_text {
                    c.begin_text();
                    in_text = true;
                    cur_font = None;
                }
                if last_key != Some(key) {
                    self.apply_gs(c, key);
                    last_key = Some(key);
                }
                if last_paint != Some(paint) {
                    self.set_color(c, paint, false);
                    last_paint = Some(paint);
                }
                let cid = self.reg.fonts[fi].encode(g.glyph_id);
                if noted.insert((g.face.id, g.glyph_id)) {
                    let next = starts.iter().copied().find(|s| *s > g.cluster).unwrap_or(text.len());
                    let slice = text.get(g.cluster..next).or_else(|| text.get(g.cluster..).and_then(|t| t.get(..t.chars().next().map_or(0, char::len_utf8))));
                    if let Some(t) = slice {
                        let t: String = t.chars().take(8).collect();
                        self.reg.fonts[fi].note_text(g.glyph_id, &t);
                    }
                }
                let size_key = (g.size * 100.0).round() as u32;
                if cur_font != Some((fi, size_key)) {
                    let name = self.reg.fonts[fi].name.clone();
                    c.set_font(Name(name.as_bytes()), g.size as f32);
                    cur_font = Some((fi, size_key));
                }
                let (s, co) = g.rotation.sin_cos();
                c.set_text_matrix([co as f32, s as f32, s as f32, -co as f32, g.x as f32, g.y as f32]);
                c.show(Str(&cid.to_be_bytes()));
            } else {
                if in_text {
                    c.end_text();
                    in_text = false;
                }
                if let std::collections::btree_map::Entry::Vacant(e) = self.reg.outlined.entry(g.face.id) {
                    e.insert(g.face.family.clone());
                    self.warn(format!("font \"{}\" is a variable-font instance; its text is drawn as outlines", g.face.family));
                }
                if let Some(path) = placed_outline(g) {
                    c.save_state();
                    self.apply_gs(c, key);
                    self.set_color(c, paint, false);
                    put_path(c, &path);
                    c.fill_nonzero();
                    c.restore_state();
                }
            }
        }
        if in_text {
            c.end_text();
        }
    }

    // ---- pages -----------------------------------------------------------------------------

    fn geom(&self, size: Size) -> Geom {
        let s = (72.0 / self.opts.units_per_inch) as f32;
        let bleed = self.opts.bleed as f32 * s;
        let ext = match &self.opts.marks {
            Some(m) => bleed + (m.offset + m.length) as f32 * s,
            None => bleed,
        };
        Geom { s, ext, w: size.width as f32 * s, h: size.height as f32 * s, bleed }
    }

    fn draw_page(&mut self, t: &Target, idx: usize) -> PageOut {
        let geom = self.geom(t.size);
        self.page_idx = idx;
        self.mcid = 0;
        let mut c = Content::new();
        let tagged = self.tagged();
        let base = Ctx {
            opacity: 1.0,
            fill_opacity: 1.0,
            blend: BlendMode::Normal,
            dieline: None,
            tag: if tagged { TagState::Free } else { TagState::Off },
        };

        c.save_state();
        c.rect(geom.ext - geom.bleed, geom.ext - geom.bleed, geom.w + 2.0 * geom.bleed, geom.h + 2.0 * geom.bleed)
            .clip_nonzero()
            .end_path();
        c.transform([geom.s, 0.0, 0.0, -geom.s, geom.ext, geom.ext + geom.h]);
        let mut deferred = Vec::new();
        for (id, tf) in &t.items {
            self.draw_node(&mut c, *id, *tf, Affine::IDENTITY, base, 0, &mut deferred);
        }
        for tag in DielineTag::ALL {
            let group: Vec<&Deferred> = deferred.iter().filter(|d| d.tag == tag).collect();
            if group.is_empty() {
                continue;
            }
            let ocg_name = if self.opts.profile == PdfProfile::X1a { None } else { Some(self.ocg(tag)) };
            if let Some(n) = &ocg_name {
                c.begin_marked_content_with_properties(Name(b"OC")).properties_named(Name(n.as_bytes()));
            }
            if tagged {
                Self::open_artifact(&mut c);
            }
            for d in group {
                let ctx = Ctx { dieline: Some(tag), tag: if tagged { TagState::Inside } else { TagState::Off }, ..base };
                c.save_state();
                c.transform(affine6(d.parent * d.local));
                let doc = self.doc;
                if let Some(node) = doc.graph.get(d.id) {
                    for ch in &node.children {
                        let tf = doc.graph.get(*ch).map_or(Affine::IDENTITY, |n| n.transform);
                        let mut nested = Vec::new();
                        self.draw_node(&mut c, *ch, tf, d.parent * d.local, ctx, 1, &mut nested);
                    }
                }
                c.restore_state();
            }
            if tagged {
                c.end_marked_content();
            }
            if ocg_name.is_some() {
                c.end_marked_content();
            }
        }
        c.restore_state();

        if let Some(m) = self.opts.marks {
            if tagged {
                Self::open_artifact(&mut c);
            }
            self.draw_marks(&mut c, &geom, &m);
            if tagged {
                c.end_marked_content();
            }
        }

        let buf = c.finish();
        let packed = deflate(buf.as_slice());
        let id = self.new_ref();
        self.pdf.stream(id, &packed).filter(Filter::FlateDecode);
        let media = (geom.w + 2.0 * geom.ext, geom.h + 2.0 * geom.ext);
        PageOut { content: id, geom, media }
    }

    fn ocg(&mut self, tag: DielineTag) -> String {
        if let Some((_, n, _)) = self.reg.ocgs.iter().find(|(t, _, _)| *t == tag) {
            return n.clone();
        }
        let id = self.new_ref();
        let name = format!("oc{}", self.reg.ocgs.len());
        {
            let mut d = self.pdf.indirect(id).dict();
            d.pair(Name(b"Type"), Name(b"OCG"));
            d.pair(Name(b"Name"), TextStr(tag.name()));
        }
        self.reg.ocgs.push((tag, name.clone(), id));
        name
    }

    fn draw_marks(&mut self, c: &mut Content, g: &Geom, m: &crate::options::MarkSettings) {
        let s = g.s;
        let gap = g.bleed + m.offset as f32 * s;
        let len = m.length as f32 * s;
        let (x0, y0, x1, y1) = (g.ext, g.ext, g.ext + g.w, g.ext + g.h);
        c.save_state();
        self.set_color(c, Paint::All(1.0), true);
        self.set_color(c, Paint::All(1.0), false);
        c.set_line_width((m.weight as f32 * s).max(0.01));
        let line = |c: &mut Content, ax: f32, ay: f32, bx: f32, by: f32| {
            c.move_to(ax, ay).line_to(bx, by).stroke();
        };
        for (cx, dx) in [(x0, -1.0f32), (x1, 1.0)] {
            for (cy, dy) in [(y0, -1.0f32), (y1, 1.0)] {
                if m.crop {
                    line(c, cx + dx * gap, cy, cx + dx * (gap + len), cy);
                    line(c, cx, cy + dy * gap, cx, cy + dy * (gap + len));
                }
                if m.bleed && g.bleed > 0.0 {
                    let (bx, by) = (cx + dx * g.bleed, cy + dy * g.bleed);
                    line(c, cx + dx * gap, by, cx + dx * (gap + len), by);
                    line(c, bx, cy + dy * gap, bx, cy + dy * (gap + len));
                }
            }
        }
        let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        if m.trim {
            let t = len * 0.25;
            line(c, x0 - gap, my, x0 - gap - t, my);
            line(c, x1 + gap, my, x1 + gap + t, my);
            line(c, mx, y0 - gap, mx, y0 - gap - t);
            line(c, mx, y1 + gap, mx, y1 + gap + t);
        }
        if m.registration {
            let r = len * 0.3;
            let d = gap + len * 0.6;
            for (cx, cy) in [(x0 - d, my), (x1 + d, my), (mx, y0 - d), (mx, y1 + d)] {
                let k = 0.552_284_8 * r;
                c.move_to(cx + r, cy);
                c.cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r);
                c.cubic_to(cx - k, cy + r, cx - r, cy + k, cx - r, cy);
                c.cubic_to(cx - r, cy - k, cx - k, cy - r, cx, cy - r);
                c.cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy);
                c.stroke();
                line(c, cx - r * 1.4, cy, cx + r * 1.4, cy);
                line(c, cx, cy - r * 1.4, cx, cy + r * 1.4);
            }
        }
        c.restore_state();
    }
}

fn glyph_bbox(g: &[PlacedGlyph]) -> Rect {
    let mut r: Option<Rect> = None;
    for p in g {
        let b = Rect::new(p.x, p.y - p.size, p.x + p.advance.max(0.0), p.y + p.size * 0.25);
        r = Some(r.map_or(b, |a| a.union(b)));
    }
    r.unwrap_or(Rect::ZERO)
}

fn pdf_date(t: &Timestamp) -> Date {
    Date::new(t.year).month(t.month).day(t.day).hour(t.hour).minute(t.minute).second(t.second)
}

/// Builds the whole document in memory.
pub(crate) fn build(
    doc: &DocumentModel,
    opts: &ExportOptions,
    res: &ExportResources<'_>,
    checkpoint: &dyn Fn(f64) -> bool,
) -> Result<(Vec<u8>, ExportReport), ExportError> {
    let tg = targets(doc);
    let (maj, min) = opts.profile.version();
    let mut pdf = Pdf::new();
    pdf.set_version(maj, min);
    let (cmyk, cmyk_warning) = CmykConv::new(doc, &opts.output_intent);
    let mut b = Builder {
        doc,
        opts,
        res,
        pdf,
        next_ref: 4,
        reg: Reg::default(),
        warnings: BTreeSet::new(),
        units: Vec::new(),
        cur_order: None,
        layouts: BTreeMap::new(),
        mcid: 0,
        page_idx: 0,
        unlabelled_shapes: 0,
        cmyk,
    };
    if let Some(w) = cmyk_warning {
        b.warn(w);
    }
    let catalog_ref = Ref::new(1);
    let pages_ref = Ref::new(2);
    let info_ref = Ref::new(3);
    let meta_ref = Ref::new(4);
    let now = opts.timestamp.unwrap_or_else(Timestamp::now);

    let mut outs: Vec<PageOut> = Vec::new();
    let mut page_refs: Vec<Ref> = Vec::new();
    for (i, t) in tg.iter().enumerate() {
        // Pages take most of the time: they own 0.1..0.7 of the progress.
        if !checkpoint(0.1 + 0.6 * i as f64 / tg.len().max(1) as f64) {
            return Err(ExportError::Cancelled);
        }
        let out = b.draw_page(t, i);
        page_refs.push(b.new_ref());
        outs.push(out);
    }

    // Fonts.
    if !checkpoint(0.7) {
        return Err(ExportError::Cancelled);
    }
    let mut embedded = Vec::new();
    for e in &b.reg.fonts {
        if !checkpoint(0.7 + 0.2 * embedded.len() as f64 / b.reg.fonts.len().max(1) as f64) {
            return Err(ExportError::Cancelled);
        }
        write_font(&mut b.pdf, e).map_err(ExportError::Internal)?;
        if !embedded.contains(&e.face.family) {
            embedded.push(e.face.family.clone());
        }
    }

    // Output intent.
    let intent_ref = b.new_ref();
    let (intent_id, intent_info, intent_n, intent_bytes) = match &opts.output_intent {
        OutputIntentSource::GenericCmyk => ("Lamina Generic CMYK".to_string(), "Generic CMYK profile generated by Lamina".to_string(), 4, icc::generic_cmyk_profile()),
        OutputIntentSource::Srgb => ("sRGB (Lamina generated)".to_string(), "sRGB profile generated by Lamina".to_string(), 3, icc::srgb_profile()),
        OutputIntentSource::Custom { profile, identifier } => {
            let info = icc::inspect(profile).map_err(ExportError::Internal)?;
            (identifier.clone(), identifier.clone(), i32::from(info.components), profile.clone())
        }
    };
    let write_intent = opts.profile.is_x();
    if write_intent {
        let packed = deflate(&intent_bytes);
        let mut p = b.pdf.icc_profile(intent_ref, &packed);
        p.n(intent_n);
        p.filter(Filter::FlateDecode);
    }

    // Graphics states have been written as they were created; resources are by reference.
    let tagged = opts.is_tagged();

    // Structure tree.
    let mut doc_elem = None;
    let mut root_ref = None;
    if tagged {
        let root = b.new_ref();
        let de = b.new_ref();
        root_ref = Some(root);
        doc_elem = Some(de);
        // Reading order of each page: explicit values first, then rows top to bottom (lamina-a11y).
        let mut order: Vec<usize> = Vec::with_capacity(b.units.len());
        for p in 0..tg.len() {
            let items: Vec<lamina_a11y::OrderItem> = b
                .units
                .iter()
                .enumerate()
                .filter(|(_, u)| u.page == p)
                .map(|(i, u)| lamina_a11y::OrderItem { id: lamina_scene::NodeId(i as u64), explicit: u.explicit, rect: u.bbox })
                .collect();
            order.extend(lamina_a11y::order_items(&items, lamina_a11y::WritingDirection::Ltr).into_iter().map(|n| n.0 as usize));
        }
        {
            let mut e = b.pdf.struct_element(de);
            e.custom_kind(Name(b"Document"));
            e.parent(root);
            let mut ch = e.children();
            for i in &order {
                ch.struct_element(b.units[*i].elem);
            }
        }
        for u in &b.units {
            let mut e = b.pdf.struct_element(u.elem);
            e.custom_kind(Name(u.role.as_bytes()));
            e.parent(de);
            e.page(page_refs[u.page]);
            if let Some(a) = &u.alt {
                e.alt(TextStr(a));
            }
            if let Some(l) = &u.lang {
                e.lang(TextStr(l));
            }
            e.children().marked_content_id(u.mcid);
        }
        // Parent tree: one array per page, indexed by marked-content id.
        let mut arrays: Vec<(i32, Ref)> = Vec::new();
        for p in 0..tg.len() {
            let mut elems: Vec<(i32, Ref)> = b.units.iter().filter(|u| u.page == p).map(|u| (u.mcid, u.elem)).collect();
            if elems.is_empty() {
                continue;
            }
            elems.sort_by_key(|e| e.0);
            let arr = b.new_ref();
            b.pdf.indirect(arr).array().items(elems.iter().map(|e| e.1));
            arrays.push((p as i32, arr));
        }
        let mut r = b.pdf.indirect(root).start::<StructTreeRoot>();
        r.child(de);
        {
            let mut tree = r.parent_tree();
            let mut nums = tree.nums();
            for (k, a) in &arrays {
                nums.insert(*k, *a);
            }
        }
        r.parent_tree_next_key(tg.len() as i32);
    }
    let have_struct = tagged && doc_elem.is_some();

    // Pages.
    {
        let mut pages = b.pdf.pages(pages_ref);
        pages.kids(page_refs.iter().copied()).count(page_refs.len() as i32);
    }
    let has_struct_page: Vec<bool> = (0..tg.len()).map(|p| b.units.iter().any(|u| u.page == p)).collect();
    for (i, out) in outs.iter().enumerate() {
        let g = &out.geom;
        let media = PdfRect::new(0.0, 0.0, out.media.0, out.media.1);
        let trim = PdfRect::new(g.ext, g.ext, g.ext + g.w, g.ext + g.h);
        let bleed = PdfRect::new(
            (g.ext - g.bleed).max(0.0),
            (g.ext - g.bleed).max(0.0),
            (g.ext + g.w + g.bleed).min(out.media.0),
            (g.ext + g.h + g.bleed).min(out.media.1),
        );
        let mut page = b.pdf.page(page_refs[i]);
        page.parent(pages_ref).media_box(media).crop_box(media).trim_box(trim).bleed_box(bleed).contents(out.content);
        if opts.profile == PdfProfile::X4 {
            let mut grp = page.group();
            grp.transparency();
            match opts.output_intent {
                OutputIntentSource::Srgb => grp.color_space().device_rgb(),
                _ => grp.color_space().device_cmyk(),
            }
        }
        if have_struct {
            page.tab_order(TabOrder::StructureOrder);
            if has_struct_page[i] {
                page.struct_parents(i as i32);
            }
        }
        let mut r = page.resources();
        let reg = &b.reg;
        if !reg.fonts.is_empty() {
            let mut d = r.fonts();
            for f in &reg.fonts {
                d.pair(Name(f.name.as_bytes()), f.refs.type0);
            }
        }
        if !reg.gs.is_empty() {
            let mut d = r.ext_g_states();
            for (n, id) in reg.gs.values() {
                d.pair(Name(n.as_bytes()), *id);
            }
        }
        if !reg.images.is_empty() {
            let mut d = r.x_objects();
            for (n, id, _, _) in reg.images.values() {
                d.pair(Name(n.as_bytes()), *id);
            }
        }
        if !reg.spots.is_empty() || reg.srgb.is_some() || reg.all_cs.is_some() {
            let mut d = r.color_spaces();
            for (i, s) in reg.spots.iter().enumerate() {
                d.pair(Name(format!("Sp{i}").as_bytes()), s.id);
            }
            if opts.profile == PdfProfile::X4 {
                if let Some(id) = reg.srgb {
                    d.insert(Name(b"CsRGB")).array().item(Name(b"ICCBased")).item(id);
                }
            }
            if let Some(id) = reg.all_cs {
                d.pair(Name(b"CsAll"), id);
            }
        }
        if !reg.ocgs.is_empty() {
            // The typed property dictionary cannot hold plain references; write it directly.
            let mut props = r.insert(Name(b"Properties")).dict();
            for (_, n, id) in &reg.ocgs {
                props.pair(Name(n.as_bytes()), *id);
            }
        }
    }

    // Metadata.
    let xmp = xmp::packet(opts, &now);
    {
        let mut m = b.pdf.metadata(meta_ref, &xmp);
        let _ = &mut m;
    }
    {
        let mut info = b.pdf.document_info(info_ref);
        info.title(TextStr(&opts.title));
        if let Some(a) = &opts.author {
            info.author(TextStr(a));
        }
        if let Some(s) = &opts.subject {
            info.subject(TextStr(s));
        }
        info.creator(TextStr("Lamina"));
        info.producer(TextStr("Lamina lamina-export"));
        info.creation_date(pdf_date(&now));
        info.modified_date(pdf_date(&now));
        info.trapped(TrappingStatus::NotTrapped);
        if let Some(v) = opts.profile.gts_version() {
            info.pair(Name(b"GTS_PDFXVersion"), TextStr(v));
            if opts.profile == PdfProfile::X1a {
                info.pair(Name(b"GTS_PDFXConformance"), TextStr(v));
            }
        }
    }

    // Catalog.
    {
        let mut cat = b.pdf.catalog(catalog_ref);
        cat.pages(pages_ref);
        cat.lang(TextStr(&opts.language));
        cat.metadata(meta_ref);
        if tagged {
            cat.mark_info().marked(true);
            if let Some(r) = root_ref {
                cat.pair(Name(b"StructTreeRoot"), r);
            }
            cat.viewer_preferences().display_doc_title(true);
        }
        if write_intent {
            let mut arr = cat.output_intents();
            let mut oi = arr.push();
            oi.subtype(OutputIntentSubtype::PDFX);
            oi.output_condition_identifier(TextStr(&intent_id));
            oi.output_condition(TextStr(&intent_id));
            oi.info(TextStr(&intent_info));
            oi.dest_output_profile(intent_ref);
        }
        if !b.reg.ocgs.is_empty() {
            let refs: Vec<Ref> = b.reg.ocgs.iter().map(|(_, _, r)| *r).collect();
            let mut ocp = cat.insert(Name(b"OCProperties")).dict();
            ocp.insert(Name(b"OCGs")).array().items(refs.iter().copied());
            let mut d = ocp.insert(Name(b"D")).dict();
            d.pair(Name(b"BaseState"), Name(b"ON"));
            d.insert(Name(b"Order")).array().items(refs.iter().copied());
        }
    }

    // File identifier.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in opts.title.bytes().chain(now.iso().bytes()).chain(page_refs.len().to_le_bytes()) {
        h = (h ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    }
    let mut id = h.to_be_bytes().to_vec();
    id.extend_from_slice(&h.rotate_left(32).to_be_bytes());
    b.pdf.set_file_id((id.clone(), id));

    if b.unlabelled_shapes > 0 {
        let n = b.unlabelled_shapes;
        b.warn(format!("{n} vector shape(s) without alt text were tagged as artifacts"));
    }
    if opts.profile == PdfProfile::X1a && b.reg.spots.iter().any(|s| DielineTag::ALL.iter().any(|t| t.name() == s.name)) {
        b.warn("PDF/X-1a does not allow optional content: Dieline layers are written as Separation colours without layer groups");
    }

    let mut warnings: Vec<String> = b.warnings.iter().cloned().collect();
    warnings.sort();
    let mut outlined: Vec<String> = b.reg.outlined.values().cloned().collect();
    outlined.sort();
    outlined.dedup();
    let report = ExportReport {
        pages: tg.len(),
        fonts_embedded: embedded,
        fonts_outlined: outlined,
        spot_inks: b.reg.spots.iter().map(|s| s.name.clone()).collect(),
        dieline_layers: DielineTag::ALL
            .iter()
            .filter(|t| b.reg.ocgs.iter().any(|(x, _, _)| x == *t))
            .map(|t| t.name().to_string())
            .collect(),
        warnings,
        bytes: 0,
    };
    let bytes = b.pdf.finish();
    let mut report = report;
    report.bytes = bytes.len();
    Ok((bytes, report))
}

#[cfg(test)]
mod cmyk_conv_tests {
    use super::*;
    use crate::icc;

    fn doc(space: &str) -> DocumentModel {
        let mut d = DocumentModel::new();
        d.color.working_space = space.into();
        d
    }

    #[test]
    fn srgb_documents_use_the_exact_generic_conversion() {
        let (c, w) = CmykConv::new(&doc("sRGB"), &OutputIntentSource::GenericCmyk);
        assert!(w.is_none());
        assert_eq!(c.convert(0.25, 0.5, 0.75), rgb_to_cmyk(Rgb::new(0.25, 0.5, 0.75)));
    }

    #[test]
    fn display_p3_documents_convert_to_srgb_before_cmyk() {
        let (c, _) = CmykConv::new(&doc("Display P3"), &OutputIntentSource::GenericCmyk);
        let (p3, direct) = (c.convert(0.5, 0.5, 0.9), rgb_to_cmyk(Rgb::new(0.5, 0.5, 0.9)));
        assert!((p3.c - direct.c).abs() + (p3.m - direct.m).abs() + (p3.k - direct.k).abs() > 0.005, "{p3:?} {direct:?}");
    }

    #[test]
    fn custom_cmyk_profiles_convert_through_the_profile_and_bad_ones_warn() {
        let custom = OutputIntentSource::Custom { profile: icc::generic_cmyk_profile(), identifier: "X".into() };
        let (c, w) = CmykConv::new(&doc("sRGB"), &custom);
        assert!(w.is_none() && c.icc.is_some());
        let red = c.convert(1.0, 0.0, 0.0);
        assert!(red.m > 0.75 && red.y > 0.75 && red.c < 0.2, "{red:?}");
        let bad = OutputIntentSource::Custom { profile: icc::srgb_profile(), identifier: "X".into() };
        let (c, w) = CmykConv::new(&doc("sRGB"), &bad);
        assert!(w.is_some() && c.icc.is_none());
    }
}
