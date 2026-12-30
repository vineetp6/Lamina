//! lamina-svg: SVG exporter for Artboards.
//!
//! [`export_artboard`] writes one Artboard as an SVG document. The `viewBox` is the
//! Artboard's world-space bounds. Content is emitted in the Artboard's local space inside
//! a `<g transform>` wrapper when the Artboard itself is transformed, so the output
//! renders the same as the Viewport. Hidden Nodes and their descendants are omitted.

use std::fmt::{self, Write as _};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use kurbo::{Affine, PathEl, Rect, Shape};
use lamina_geom::stroke::{stroke_outline, Arrowhead, StrokeAlign};
use lamina_scene::{AppearanceItem, Cap, FillRule, Join, Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke};

/// Export options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SvgOptions {
    /// Omit whitespace, default attribute values and empty groups.
    pub minify: bool,
    /// Decimal places for coordinates, `0..=6`.
    pub precision: u8,
    /// Round coordinates to the nearest 0.5 for pixel-aligned Nodes.
    ///
    /// A Node is pixel-aligned when its world transform is a pure translation by whole
    /// pixels (unit scale, no rotation or skew).
    pub pixel_snap: bool,
    /// Write each node's name as a sanitised, unique `id` (Req 56.2). The Artboard's name
    /// becomes the id of the `<svg>` element. A node that writes several paths puts the id on
    /// the first one.
    pub preserve_ids: bool,
    /// Draw text as filled glyph outlines from `lamina-text` instead of live `<text>` (Req 56.2).
    pub outline_text: bool,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self { minify: false, precision: 3, pixel_snap: false, preserve_ids: false, outline_text: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SvgError {
    MissingNode(NodeId),
    NotAnArtboard(NodeId),
    /// Precision outside `0..=6`.
    InvalidPrecision(u8),
    /// A coordinate, transform or size was NaN or infinite.
    NonFinite,
    /// The destination could not be written. Holds the I/O error message.
    Io(String),
    /// The caller asked to stop. Nothing was written.
    Cancelled,
}

impl fmt::Display for SvgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SvgError::MissingNode(id) => write!(f, "node {} does not exist", id.0),
            SvgError::NotAnArtboard(id) => write!(f, "node {} is not an artboard", id.0),
            SvgError::InvalidPrecision(p) => write!(f, "precision {p} is outside 0..=6"),
            SvgError::NonFinite => write!(f, "geometry contains a non-finite value"),
            SvgError::Io(msg) => write!(f, "cannot write SVG: {msg}"),
            SvgError::Cancelled => write!(f, "the export was cancelled"),
        }
    }
}

impl std::error::Error for SvgError {}

pub type Result<T> = std::result::Result<T, SvgError>;

/// Export `artboard` as an SVG document string.
pub fn export_artboard(g: &SceneGraph, artboard: NodeId, opts: &SvgOptions) -> Result<String> {
    export_artboard_with(g, artboard, opts, &|_| true)
}

/// Callback for long loops: receives the progress (0..1) and returns `false` to stop.
pub type Checkpoint<'a> = &'a dyn Fn(f64) -> bool;

/// Like [`export_artboard`], and calls `checkpoint` for every node it writes. When it returns
/// `false` the export stops with [`SvgError::Cancelled`].
pub fn export_artboard_with(g: &SceneGraph, artboard: NodeId, opts: &SvgOptions, checkpoint: Checkpoint<'_>) -> Result<String> {
    if opts.precision > 6 {
        return Err(SvgError::InvalidPrecision(opts.precision));
    }
    let node = g.get(artboard).ok_or(SvgError::MissingNode(artboard))?;
    let NodeKind::Artboard { size } = &node.kind else {
        return Err(SvgError::NotAnArtboard(artboard));
    };
    if !size.width.is_finite() || !size.height.is_finite() {
        return Err(SvgError::NonFinite);
    }
    let world = g.world_transform(artboard);
    if !world.as_coeffs().iter().all(|c| c.is_finite()) {
        return Err(SvgError::NonFinite);
    }
    let bounds: Rect = (world * Rect::from_origin_size((0.0, 0.0), *size).to_path(0.1)).bounding_box();

    let mut w = Writer {
        out: String::new(),
        opts: *opts,
        depth: 0,
        checkpoint,
        done: 0,
        total: g.iter().count().max(1),
        pending_id: None,
        used_ids: Default::default(),
    };
    let p = opts.precision;
    let root_id = if opts.preserve_ids { format!(" id=\"{}\"", w.unique_id(&node.name)) } else { String::new() };
    let _ = write!(
        w.out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\"{root_id} viewBox=\"{} {} {} {}\"",
        num(bounds.x0, p),
        num(bounds.y0, p),
        num(bounds.width(), p),
        num(bounds.height(), p)
    );
    if !opts.minify {
        let _ = write!(w.out, " width=\"{}\" height=\"{}\"", num(bounds.width(), p), num(bounds.height(), p));
    }
    w.out.push('>');
    w.depth = 1;

    let wrap = world != Affine::IDENTITY;
    if wrap {
        w.open_g(&world);
    }
    if node.visible {
        for c in &node.children {
            w.node(g, *c, world)?;
        }
    }
    if wrap {
        w.close_g();
    }
    w.depth = 0;
    w.nl();
    w.out.push_str("</svg>");
    if !opts.minify {
        w.out.push('\n');
    }
    Ok(w.out)
}

/// Export the part of the document inside the world-space `region` as an SVG whose `viewBox`
/// is `region`. Every top-level node is drawn: Artboards contribute their content (without a
/// background) and other nodes are drawn as they are. Used for raster export when no GPU is
/// available.
pub fn export_region(g: &SceneGraph, region: Rect, opts: &SvgOptions, checkpoint: Checkpoint<'_>) -> Result<String> {
    if opts.precision > 6 {
        return Err(SvgError::InvalidPrecision(opts.precision));
    }
    if ![region.x0, region.y0, region.x1, region.y1].iter().all(|v| v.is_finite()) {
        return Err(SvgError::NonFinite);
    }
    let mut w = Writer {
        out: String::new(),
        opts: *opts,
        depth: 1,
        checkpoint,
        done: 0,
        total: g.iter().count().max(1),
        pending_id: None,
        used_ids: Default::default(),
    };
    let p = opts.precision;
    let _ = write!(
        w.out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}\" height=\"{}\">",
        num(region.x0, p),
        num(region.y0, p),
        num(region.width(), p),
        num(region.height(), p),
        num(region.width(), p),
        num(region.height(), p)
    );
    let top: Vec<NodeId> = g.get(g.root()).map(|r| r.children.clone()).unwrap_or_default();
    for id in top {
        let Some(n) = g.get(id) else { continue };
        if !n.visible {
            continue;
        }
        if matches!(n.kind, NodeKind::Artboard { .. }) {
            let world = g.world_transform(id);
            w.open_g(&world);
            for c in &n.children {
                w.node(g, *c, world)?;
            }
            w.close_g();
        } else {
            w.node(g, id, Affine::IDENTITY)?;
        }
    }
    w.depth = 0;
    w.nl();
    w.out.push_str("</svg>");
    Ok(w.out)
}

/// Export `artboard` and write it to `dest` atomically.
///
/// The SVG is generated first, so an export error creates no file. The bytes are written
/// to a temp file in the destination folder, synced, then renamed over `dest`. On any
/// failure the temp file is removed and `dest` is left untouched.
pub fn write_artboard(g: &SceneGraph, artboard: NodeId, opts: &SvgOptions, dest: &Path) -> Result<()> {
    write_artboard_with(g, artboard, opts, dest, &|_| true)
}

/// Like [`write_artboard`], with the checkpoints of [`export_artboard_with`] and one more just
/// before the file is written.
pub fn write_artboard_with(g: &SceneGraph, artboard: NodeId, opts: &SvgOptions, dest: &Path, checkpoint: Checkpoint<'_>) -> Result<()> {
    let svg = export_artboard_with(g, artboard, opts, checkpoint)?;
    if !checkpoint(0.95) {
        return Err(SvgError::Cancelled);
    }
    write_atomic(dest, svg.as_bytes()).map_err(|e| SvgError::Io(e.to_string()))
}

/// Write `bytes` to `dest` through a temp file in the same folder plus a rename.
pub fn write_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = dest
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "destination has no file name"))?;
    let dir = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut tmp_name = name.to_os_string();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    let tmp = dir.join(tmp_name);

    let result = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, dest)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

struct Writer<'a> {
    out: String,
    opts: SvgOptions,
    depth: usize,
    checkpoint: Checkpoint<'a>,
    done: usize,
    total: usize,
    /// Id of the node being written, taken by its first element.
    pending_id: Option<String>,
    used_ids: std::collections::HashSet<String>,
}

impl Writer<'_> {
    /// A valid, unique XML id made from a node name.
    fn unique_id(&mut self, name: &str) -> String {
        let base = sanitize_id(name);
        let mut id = base.clone();
        let mut n = 1;
        while !self.used_ids.insert(id.clone()) {
            n += 1;
            id = format!("{base}-{n}");
        }
        id
    }

    /// ` id="..."` for the first element of the current node, then nothing.
    fn take_id(&mut self) -> String {
        self.pending_id.take().map(|i| format!(" id=\"{i}\"")).unwrap_or_default()
    }

    fn nl(&mut self) {
        if !self.opts.minify {
            self.out.push('\n');
            for _ in 0..self.depth {
                self.out.push_str("  ");
            }
        }
    }

    fn open_g(&mut self, t: &Affine) {
        self.nl();
        let id = self.take_id();
        self.out.push_str("<g");
        self.out.push_str(&id);
        self.transform_attr(t);
        self.out.push('>');
        self.depth += 1;
    }

    fn close_g(&mut self) {
        self.depth -= 1;
        self.nl();
        self.out.push_str("</g>");
    }

    fn transform_attr(&mut self, t: &Affine) {
        if *t == Affine::IDENTITY {
            return;
        }
        let c = t.as_coeffs();
        let p = self.opts.precision;
        if c[0] == 1.0 && c[1] == 0.0 && c[2] == 0.0 && c[3] == 1.0 {
            let _ = write!(self.out, " transform=\"translate({} {})\"", num(c[4], p), num(c[5], p));
        } else {
            // Matrix coefficients keep full precision; only the translation follows `precision`.
            let _ = write!(
                self.out,
                " transform=\"matrix({} {} {} {} {} {})\"",
                num(c[0], 6),
                num(c[1], 6),
                num(c[2], 6),
                num(c[3], 6),
                num(c[4], p),
                num(c[5], p)
            );
        }
    }

    fn node(&mut self, g: &SceneGraph, id: NodeId, parent_world: Affine) -> Result<()> {
        let named = self.opts.preserve_ids
            && g.get(id).is_some_and(|n| n.visible && !matches!(n.kind, NodeKind::Artboard { .. } | NodeKind::Dieline { .. }));
        if named {
            let name = g.get(id).map(|n| n.name.clone()).unwrap_or_default();
            self.pending_id = Some(self.unique_id(&name));
        }
        let result = self.node_body(g, id, parent_world);
        self.pending_id = None;
        result
    }

    fn node_body(&mut self, g: &SceneGraph, id: NodeId, parent_world: Affine) -> Result<()> {
        self.done += 1;
        if !(self.checkpoint)(0.9 * self.done as f64 / self.total as f64) {
            return Err(SvgError::Cancelled);
        }
        let Some(n) = g.get(id) else { return Err(SvgError::MissingNode(id)) };
        if !n.visible {
            return Ok(());
        }
        if !n.transform.as_coeffs().iter().all(|c| c.is_finite()) {
            return Err(SvgError::NonFinite);
        }
        let world = parent_world * n.transform;
        match &n.kind {
            NodeKind::Artboard { .. } => Ok(()),
            NodeKind::Group => {
                if self.opts.minify && !has_visible_content(g, n) {
                    return Ok(());
                }
                self.open_g(&n.transform);
                for c in &n.children {
                    self.node(g, *c, world)?;
                }
                self.close_g();
                Ok(())
            }
            NodeKind::VectorPath { subpaths, fill, stroke } => {
                let snap = self.opts.pixel_snap && is_pixel_aligned(&world);
                let p = self.opts.precision;
                let mut d = String::new();
                for sp in subpaths {
                    if sp.anchors.is_empty() {
                        continue;
                    }
                    let bp = lamina_geom::to_bez_path(sp);
                    for el in bp.elements() {
                        self.path_el(&mut d, el, snap, p)?;
                    }
                }
                if d.is_empty() {
                    return Ok(());
                }
                if n.appearance.has_paint() {
                    return self.appearance_items(n, subpaths, &d, snap, p);
                }
                // A variable-width stroke is exported as a filled outline (Req 13.5).
                let variable = n.width_profile.as_ref().filter(|w| !w.is_empty()).zip(stroke.as_ref());
                if fill.is_some() || variable.is_none() {
                    self.nl();
                    let id = self.take_id();
                    let _ = write!(self.out, "<path{id} d=\"{d}\"");
                    self.transform_attr(&n.transform);
                    self.paint_attrs(fill.as_ref(), if variable.is_some() { None } else { stroke.as_ref() });
                    self.out.push_str("/>");
                }
                if let Some((profile, s)) = variable {
                    let outline = self.width_outline(subpaths, profile, s, snap, p)?;
                    if !outline.is_empty() {
                        self.nl();
                        let id = self.take_id();
                        let _ = write!(self.out, "<path{id} d=\"{outline}\"");
                        self.transform_attr(&n.transform);
                        let paint = lamina_scene::Fill { color: s.color, rule: FillRule::NonZero };
                        self.paint_attrs(Some(&paint), None);
                        self.out.push_str("/>");
                    }
                }
                Ok(())
            }
            // Production layers (Dielines) and everything in them stay out of artwork (Req 39.3).
            NodeKind::Dieline { .. } => Ok(()),
            NodeKind::TextFrame { column, auto_size, .. } => {
                self.text(n, column, auto_size);
                Ok(())
            }
            // Extended kinds are not exported yet.
            _ => Ok(()),
        }
    }

    /// Text frames. With `outline_text` every glyph becomes a filled path (one `<path>` per fill
    /// colour); otherwise each laid-out line is a live `<text>` in the frame's base style. Run
    /// styles and named text styles are not applied to live text, because only the scene graph
    /// is available here.
    fn text(&mut self, n: &Node, column: &lamina_scene::ColumnSpec, auto_size: &lamina_scene::AutoSize) {
        let Some(content) = n.text.as_ref() else { return };
        let frame = lamina_text::FrameSpec { columns: *column, auto_size: *auto_size };
        let layout = lamina_text::layout_text(lamina_text::global_fonts(), content, &frame);
        let p = self.opts.precision;
        if self.opts.outline_text {
            let mut groups: Vec<(Rgba, kurbo::BezPath)> = Vec::new();
            for g in &layout.glyphs {
                let Some(outline) = lamina_text::placed_outline(g) else { continue };
                match groups.iter_mut().find(|(c, _)| *c == g.fill) {
                    Some((_, path)) => path.extend(outline.elements().iter().copied()),
                    None => groups.push((g.fill, outline)),
                }
            }
            for (color, path) in groups {
                let mut d = String::new();
                for el in path.elements() {
                    if self.path_el(&mut d, el, false, p).is_err() {
                        d.clear();
                        break;
                    }
                }
                if d.is_empty() {
                    continue;
                }
                let paint = lamina_scene::Fill { color, rule: FillRule::NonZero };
                self.emit_path(&d, &n.transform, Some(&paint), None, "");
            }
            return;
        }
        let base = &content.base;
        for line in layout.lines.iter().filter(|l| l.visible) {
            let Some(s) = content.text.get(line.start..line.end) else { continue };
            let s = s.trim_end_matches(['\n', '\r']);
            if s.is_empty() {
                continue;
            }
            self.nl();
            let id = self.take_id();
            let _ = write!(
                self.out,
                "<text{id} x=\"{}\" y=\"{}\" font-family=\"{}\" font-size=\"{}\"",
                num(line.x, p),
                num(line.baseline, p),
                xml_escape(&base.family),
                num(base.size, p)
            );
            self.transform_attr(&n.transform);
            let _ = write!(self.out, " fill=\"{}\"", hex(&base.fill));
            if base.fill.a < 1.0 {
                let _ = write!(self.out, " fill-opacity=\"{}\"", num(base.fill.a.clamp(0.0, 1.0) as f64, 3));
            }
            let _ = write!(self.out, " xml:space=\"preserve\">{}</text>", xml_escape(s));
        }
    }

    /// Writes one `<path>` with the given paint. `extra` is appended to the attributes.
    fn emit_path(&mut self, d: &str, t: &Affine, fill: Option<&lamina_scene::Fill>, stroke: Option<&Stroke>, extra: &str) {
        self.nl();
        let id = self.take_id();
        let _ = write!(self.out, "<path{id} d=\"{d}\"");
        self.transform_attr(t);
        self.paint_attrs(fill, stroke);
        self.out.push_str(extra);
        self.out.push_str("/>");
    }

    fn bez_d(&self, bp: &kurbo::BezPath, snap: bool, p: u8) -> Result<String> {
        let mut d = String::new();
        for el in bp.elements() {
            self.path_el(&mut d, el, snap, p)?;
        }
        Ok(d)
    }

    /// Exports the Appearance Stack in paint order (Req 12): one `<path>` per fill, and per
    /// stroke either a native SVG stroke (centred, optionally dashed) or a filled outline
    /// (inside or outside alignment, arrowheads, variable width).
    fn appearance_items(&mut self, n: &Node, subpaths: &[lamina_geom::SubPath], d: &str, snap: bool, p: u8) -> Result<()> {
        let widths = n.width_profile.as_ref().filter(|w| !w.is_empty());
        let mut path = kurbo::BezPath::new();
        for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
        }
        for item in n.appearance.items() {
            match item {
                AppearanceItem::Fill(f) => self.emit_path(d, &n.transform, Some(&f), None, ""),
                AppearanceItem::Stroke(s) => {
                    let paint = lamina_scene::Fill { color: s.stroke.color, rule: FillRule::NonZero };
                    if let Some(w) = widths {
                        let outline = self.width_outline(subpaths, w, &s.stroke, snap, p)?;
                        if !outline.is_empty() {
                            self.emit_path(&outline, &n.transform, Some(&paint), None, "");
                        }
                    } else if s.is_plain() || (s.align == StrokeAlign::Centre && s.start_arrow == Arrowhead::None && s.end_arrow == Arrowhead::None) {
                        let mut extra = String::new();
                        let spec = s.spec();
                        if spec.dashes_valid() {
                            let list: Vec<String> = s.dashes.iter().map(|v| num(*v, 6)).collect();
                            let _ = write!(extra, " stroke-dasharray=\"{}\"", list.join(" "));
                            if s.dash_offset != 0.0 {
                                let _ = write!(extra, " stroke-dashoffset=\"{}\"", num(s.dash_offset, 6));
                            }
                        }
                        self.emit_path(d, &n.transform, None, Some(&s.stroke), &extra);
                    } else {
                        let geo = stroke_outline(&path, &s.spec(), 0.01);
                        for part in [&geo.body, &geo.heads] {
                            if !part.elements().is_empty() {
                                let od = self.bez_d(part, snap, p)?;
                                self.emit_path(&od, &n.transform, Some(&paint), None, "");
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
    /// Path data of the filled outline of a variable-width stroke.
    fn width_outline(
        &self,
        subpaths: &[lamina_geom::SubPath],
        profile: &lamina_geom::width::WidthProfile,
        stroke: &Stroke,
        snap: bool,
        p: u8,
    ) -> Result<String> {
        let mut path = kurbo::BezPath::new();
        for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
        }
        let outline = lamina_geom::width::variable_width_outline(&path, profile, &stroke.outline_style(), 0.01);
        let mut d = String::new();
        for el in outline.elements() {
            self.path_el(&mut d, el, snap, p)?;
        }
        Ok(d)
    }

    fn path_el(&self, d: &mut String, el: &PathEl, snap: bool, p: u8) -> Result<()> {
        let min = self.opts.minify;
        let pt = |v: f64| -> Result<String> {
            if !v.is_finite() {
                return Err(SvgError::NonFinite);
            }
            Ok(num(if snap { (v * 2.0).round() / 2.0 } else { v }, p))
        };
        let sep = if min { "" } else { " " };
        if !min && !d.is_empty() {
            d.push(' ');
        }
        match el {
            PathEl::MoveTo(a) => {
                let _ = write!(d, "M{sep}{} {}", pt(a.x)?, pt(a.y)?);
            }
            PathEl::LineTo(a) => {
                let _ = write!(d, "L{sep}{} {}", pt(a.x)?, pt(a.y)?);
            }
            PathEl::CurveTo(a, b, c) => {
                let _ = write!(
                    d,
                    "C{sep}{} {} {} {} {} {}",
                    pt(a.x)?,
                    pt(a.y)?,
                    pt(b.x)?,
                    pt(b.y)?,
                    pt(c.x)?,
                    pt(c.y)?
                );
            }
            PathEl::QuadTo(a, b) => {
                let _ = write!(d, "Q{sep}{} {} {} {}", pt(a.x)?, pt(a.y)?, pt(b.x)?, pt(b.y)?);
            }
            PathEl::ClosePath => d.push('Z'),
        }
        Ok(())
    }

    fn paint_attrs(&mut self, fill: Option<&lamina_scene::Fill>, stroke: Option<&Stroke>) {
        let min = self.opts.minify;
        match fill {
            Some(f) => {
                let _ = write!(self.out, " fill=\"{}\"", hex(&f.color));
                if f.color.a < 1.0 {
                    let _ = write!(self.out, " fill-opacity=\"{}\"", num(f.color.a.clamp(0.0, 1.0) as f64, 3));
                }
                if f.rule == FillRule::EvenOdd {
                    self.out.push_str(" fill-rule=\"evenodd\"");
                } else if !min {
                    self.out.push_str(" fill-rule=\"nonzero\"");
                }
            }
            // SVG's default fill is black, so "no fill" must always be explicit.
            None => self.out.push_str(" fill=\"none\""),
        }
        match stroke {
            Some(s) => {
                let _ = write!(self.out, " stroke=\"{}\"", hex(&s.color));
                if s.color.a < 1.0 {
                    let _ = write!(self.out, " stroke-opacity=\"{}\"", num(s.color.a.clamp(0.0, 1.0) as f64, 3));
                }
                if !min || s.width != 1.0 {
                    let _ = write!(self.out, " stroke-width=\"{}\"", num(s.width, 6));
                }
                match s.cap {
                    Cap::Butt if min => {}
                    Cap::Butt => self.out.push_str(" stroke-linecap=\"butt\""),
                    Cap::Round => self.out.push_str(" stroke-linecap=\"round\""),
                    Cap::Square => self.out.push_str(" stroke-linecap=\"square\""),
                }
                match s.join {
                    Join::Miter if min => {}
                    Join::Miter => self.out.push_str(" stroke-linejoin=\"miter\""),
                    Join::Round => self.out.push_str(" stroke-linejoin=\"round\""),
                    Join::Bevel => self.out.push_str(" stroke-linejoin=\"bevel\""),
                }
                if !min || s.miter_limit != 4.0 {
                    let _ = write!(self.out, " stroke-miterlimit=\"{}\"", num(s.miter_limit, 6));
                }
            }
            None => {
                if !min {
                    self.out.push_str(" stroke=\"none\"");
                }
            }
        }
    }
}

/// Whether a Group has at least one visible descendant that would produce output.
fn has_visible_content(g: &SceneGraph, n: &Node) -> bool {
    n.children.iter().filter_map(|c| g.get(*c)).any(|c| {
        c.visible
            && match &c.kind {
                NodeKind::VectorPath { subpaths, .. } => subpaths.iter().any(|s| !s.anchors.is_empty()),
                NodeKind::Group => has_visible_content(g, c),
                NodeKind::TextFrame { .. } => c.text.is_some(),
                _ => false,
            }
    })
}

/// A valid XML id from a node name: ASCII letters, digits, `-`, `_` and `.`, starting with a
/// letter or `_`. Runs of other characters become one `-`. An empty result is `node`.
fn sanitize_id(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    match out.chars().next() {
        None => "node".into(),
        Some(c) if c.is_ascii_alphabetic() || c == '_' => out,
        Some(_) => format!("n-{out}"),
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && !matches!(c, '\t') => {}
            c => out.push(c),
        }
    }
    out
}

fn is_pixel_aligned(w: &Affine) -> bool {
    let c = w.as_coeffs();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    near(c[0], 1.0) && near(c[1], 0.0) && near(c[2], 0.0) && near(c[3], 1.0) && near(c[4], c[4].round()) && near(c[5], c[5].round())
}

fn hex(c: &Rgba) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

/// Format with at most `p` decimals, trimming trailing zeros and avoiding `-0`.
fn num(v: f64, p: u8) -> String {
    let mut s = format!("{:.*}", p as usize, v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Point, Size, Vec2};
    use lamina_geom::{Anchor, SubPath};
    use lamina_scene::{Fill, Stroke};

    fn setup() -> (SceneGraph, NodeId) {
        let mut g = SceneGraph::new();
        let a = g.insert(g.root(), 0, Node::artboard("A", Size::new(200.0, 100.0))).unwrap();
        (g, a)
    }

    fn rect_path(name: &str) -> Node {
        let pts = [(0.0, 0.0), (10.25, 0.0), (10.25, 10.0), (0.0, 10.0)];
        let sp = SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true);
        let mut n = Node::vector_path(name, vec![sp]);
        if let NodeKind::VectorPath { fill, stroke, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::new(1.0, 0.0, 0.0, 1.0), rule: FillRule::EvenOdd });
            *stroke = Some(Stroke::new(Rgba::BLACK, 2.0));
        }
        n
    }

    #[test]
    fn variable_width_stroke_exports_as_filled_outline() {
        let (mut g, a) = setup();
        let sp = SubPath::new(vec![Anchor::corner(Point::new(0.0, 10.0)), Anchor::corner(Point::new(50.0, 10.0))], false);
        let mut n = Node::vector_path("V", vec![sp]);
        if let NodeKind::VectorPath { stroke, .. } = &mut n.kind {
            *stroke = Some(Stroke::new(Rgba::new(0.0, 0.0, 1.0, 1.0), 2.0));
        }
        n.width_profile = Some(lamina_geom::width::WidthProfile::new([(0.0, 2.0), (1.0, 10.0)]));
        g.insert(a, 0, n).unwrap();
        let svg = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        assert!(!svg.contains("stroke-width"), "{svg}");
        assert!(svg.contains("fill=\"#0000ff\"") && svg.contains('Z'), "{svg}");
        assert!(svg.contains("M 0 11 L 50 15 L 50 5 L 0 9 Z"), "{svg}");
        assert_eq!(svg.matches("<path").count(), 1, "{svg}");
    }

    #[test]
    fn appearance_stack_exports_items_in_order() {
        use lamina_geom::stroke::StrokeAlign;
        use lamina_scene::{AppearanceItem, AppearanceStroke};
        let (mut g, a) = setup();
        let id = g.insert(a, 0, rect_path("r")).unwrap();
        let mut dashed = AppearanceStroke::new(Stroke::new(Rgba::new(0.0, 0.0, 1.0, 1.0), 2.0));
        dashed.dashes = vec![4.0, 2.0];
        let mut inside = AppearanceStroke::new(Stroke::new(Rgba::new(0.0, 1.0, 0.0, 1.0), 2.0));
        inside.align = StrokeAlign::Inside;
        let red = Fill { color: Rgba::new(1.0, 0.0, 0.0, 1.0), rule: FillRule::NonZero };
        let n = g.get_mut(id).unwrap();
        n.appearance.set_items(vec![
            AppearanceItem::Stroke(dashed),
            AppearanceItem::Fill(red),
            AppearanceItem::Stroke(inside),
        ]);
        let svg = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        assert_eq!(svg.matches("<path").count(), 3, "{svg}");
        let dash = svg.find("stroke-dasharray=\"4 2\"").expect("dashed stroke");
        let fill = svg.find("fill=\"#ff0000\"").expect("fill");
        let inner = svg.find("fill=\"#00ff00\"").expect("outline fill of the inside stroke");
        assert!(dash < fill && fill < inner, "{svg}");
    }

    #[test]
    fn view_box_equals_artboard_bounds() {
        let (mut g, a) = setup();
        g.get_mut(a).unwrap().transform = Affine::translate(Vec2::new(50.0, -20.0));
        let svg = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        assert!(svg.contains("viewBox=\"50 -20 200 100\""), "{svg}");
        assert!(svg.contains("transform=\"translate(50 -20)\""), "{svg}");
    }

    #[test]
    fn path_has_fill_stroke_and_rule() {
        let (mut g, a) = setup();
        g.insert(a, 0, rect_path("r")).unwrap();
        let svg = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        assert!(svg.contains("fill=\"#ff0000\""));
        assert!(svg.contains("fill-rule=\"evenodd\""));
        assert!(svg.contains("stroke=\"#000000\""));
        assert!(svg.contains("stroke-width=\"2\""));
        assert!(svg.contains("d=\"M 0 0 L 10.25 0 L 10.25 10 L 0 10 L 0 0 Z\""), "{svg}");
    }

    #[test]
    fn group_transform_and_hidden_nodes() {
        let (mut g, a) = setup();
        let grp = g.insert(a, 0, Node::group("g")).unwrap();
        g.get_mut(grp).unwrap().transform = Affine::translate(Vec2::new(5.0, 6.0));
        g.insert(grp, 0, rect_path("shown")).unwrap();
        let hidden = g.insert(grp, 1, rect_path("hidden")).unwrap();
        g.get_mut(hidden).unwrap().visible = false;
        let hg = g.insert(a, 1, Node::group("hg")).unwrap();
        g.insert(hg, 0, rect_path("inside")).unwrap();
        g.get_mut(hg).unwrap().visible = false;
        let svg = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        assert!(svg.contains("<g transform=\"translate(5 6)\">"));
        assert_eq!(svg.matches("<path").count(), 1);
        assert_eq!(svg.matches("<g").count(), 1);
    }

    #[test]
    fn minify_is_shorter_and_drops_defaults_and_empty_groups() {
        let (mut g, a) = setup();
        let mut n = rect_path("r");
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::BLACK, rule: FillRule::NonZero });
        }
        g.insert(a, 0, n).unwrap();
        g.insert(a, 1, Node::group("empty")).unwrap();
        let full = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        let min = export_artboard(&g, a, &SvgOptions { minify: true, ..Default::default() }).unwrap();
        assert!(min.len() < full.len());
        assert!(!min.contains('\n') && !min.contains("fill-rule") && !min.contains("<g"));
        assert!(!min.contains("linecap") && !min.contains("miterlimit"));
    }

    #[test]
    fn precision_and_snap() {
        let (mut g, a) = setup();
        let id = g.insert(a, 0, rect_path("r")).unwrap();
        let svg0 = export_artboard(&g, a, &SvgOptions { precision: 0, ..Default::default() }).unwrap();
        assert!(svg0.contains("L 10 0"), "{svg0}");
        let snap = SvgOptions { precision: 2, pixel_snap: true, ..Default::default() };
        assert!(export_artboard(&g, a, &snap).unwrap().contains("L 10.5 0"));
        // Not pixel-aligned: no snapping.
        g.get_mut(id).unwrap().transform = Affine::translate(Vec2::new(0.3, 0.0));
        assert!(export_artboard(&g, a, &snap).unwrap().contains("L 10.25 0"));
    }

    #[test]
    fn dielines_are_excluded_from_artwork_export() {
        let (mut g, a) = setup();
        g.insert(a, 0, rect_path("art")).unwrap();
        let grp = g.insert(a, 1, Node::group("g")).unwrap();
        g.insert(grp, 0, rect_path("art 2")).unwrap();
        let without = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        let d = g.insert(a, 2, Node::new("die", NodeKind::Dieline { tag: lamina_scene::DielineTag::Cut })).unwrap();
        g.insert(d, 0, rect_path("cut")).unwrap();
        let d2 = g.insert(grp, 1, Node::new("foil", NodeKind::Dieline { tag: lamina_scene::DielineTag::Foil })).unwrap();
        g.insert(d2, 0, rect_path("foil line")).unwrap();
        assert_eq!(export_artboard(&g, a, &SvgOptions::default()).unwrap(), without);
    }

    #[test]
    fn errors() {
        let (g, a) = setup();
        assert_eq!(
            export_artboard(&g, a, &SvgOptions { precision: 7, ..Default::default() }),
            Err(SvgError::InvalidPrecision(7))
        );
        assert_eq!(export_artboard(&g, g.root(), &SvgOptions::default()), Err(SvgError::NotAnArtboard(g.root())));
        assert_eq!(export_artboard(&g, NodeId(99), &SvgOptions::default()), Err(SvgError::MissingNode(NodeId(99))));
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lamina-svg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn atomic_write_replaces_file_and_leaves_no_temp() {
        let (mut g, a) = setup();
        g.insert(a, 0, rect_path("r")).unwrap();
        let dir = temp_dir("ok");
        let dest = dir.join("out.svg");
        std::fs::write(&dest, "old").unwrap();
        write_artboard(&g, a, &SvgOptions::default(), &dest).unwrap();
        let content = std::fs::read_to_string(&dest).unwrap();
        assert!(content.starts_with("<svg"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwritable_destination_leaves_no_file() {
        let (g, a) = setup();
        let dir = temp_dir("bad");
        let dest = dir.join("missing-folder").join("out.svg");
        assert!(matches!(write_artboard(&g, a, &SvgOptions::default(), &dest), Err(SvgError::Io(_))));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        // Rename onto a directory fails; the temp file must be cleaned up.
        let target = dir.join("dir.svg");
        std::fs::create_dir(&target).unwrap();
        assert!(matches!(write_artboard(&g, a, &SvgOptions::default(), &target), Err(SvgError::Io(_))));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelled_export_writes_no_file() {
        let (mut g, a) = setup();
        g.insert(a, 0, rect_path("r")).unwrap();
        assert_eq!(export_artboard_with(&g, a, &SvgOptions::default(), &|_| false), Err(SvgError::Cancelled));
        let dir = std::env::temp_dir().join(format!("lamina-svg-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("out.svg");
        assert_eq!(write_artboard_with(&g, a, &SvgOptions::default(), &target, &|f| f < 0.95), Err(SvgError::Cancelled));
        assert!(!target.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn text_node(name: &str, s: &str) -> Node {
        use lamina_scene::{AutoSize, ColumnSpec, StoryId, TextContent, TextMode};
        let mut n = Node::new(
            name,
            NodeKind::TextFrame { story: StoryId(0), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None },
        );
        n.text = Some(TextContent::new(s, TextMode::Point));
        n
    }

    #[test]
    fn ids_are_sanitised_unique_and_off_by_default() {
        let (mut g, a) = setup();
        let grp = g.insert(a, 0, Node::group("Icon set")).unwrap();
        g.insert(grp, 0, rect_path("Logo mark")).unwrap();
        g.insert(a, 1, rect_path("Logo mark")).unwrap();
        g.insert(a, 2, rect_path("1 <bad> & name")).unwrap();
        g.insert(a, 3, rect_path("")).unwrap();
        let plain = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        assert!(!plain.contains(" id="), "{plain}");
        let opts = SvgOptions { preserve_ids: true, minify: true, ..Default::default() };
        let svg = export_artboard(&g, a, &opts).unwrap();
        for id in ["id=\"A\"", "id=\"Icon-set\"", "id=\"Logo-mark\"", "id=\"Logo-mark-2\"", "id=\"n-1-bad-name\"", "id=\"node\""] {
            assert!(svg.contains(id), "{id} in {svg}");
        }
        assert_eq!(svg.matches(" id=").count(), 6, "{svg}");
    }

    #[test]
    fn text_is_live_by_default_and_outlined_on_request() {
        let (mut g, a) = setup();
        g.insert(a, 0, text_node("Title", "Hi & <you>")).unwrap();
        let live = export_artboard(&g, a, &SvgOptions::default()).unwrap();
        assert!(live.contains("<text") && live.contains("Hi &amp; &lt;you&gt;"), "{live}");
        let outlined = export_artboard(&g, a, &SvgOptions { outline_text: true, preserve_ids: true, ..Default::default() }).unwrap();
        assert!(!outlined.contains("<text"), "{outlined}");
        assert!(outlined.contains("<path id=\"Title\"") && (outlined.contains('Q') || outlined.contains('C')), "{outlined}");
    }

    #[test]
    fn number_formatting() {
        assert_eq!(num(-0.0001, 2), "0");
        assert_eq!(num(1.500, 3), "1.5");
        assert_eq!(num(12.0, 0), "12");
    }
}
