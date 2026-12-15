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
use lamina_scene::{Cap, FillRule, Join, Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke};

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
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self { minify: false, precision: 3, pixel_snap: false }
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
}

impl fmt::Display for SvgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SvgError::MissingNode(id) => write!(f, "node {} does not exist", id.0),
            SvgError::NotAnArtboard(id) => write!(f, "node {} is not an artboard", id.0),
            SvgError::InvalidPrecision(p) => write!(f, "precision {p} is outside 0..=6"),
            SvgError::NonFinite => write!(f, "geometry contains a non-finite value"),
            SvgError::Io(msg) => write!(f, "cannot write SVG: {msg}"),
        }
    }
}

impl std::error::Error for SvgError {}

pub type Result<T> = std::result::Result<T, SvgError>;

/// Export `artboard` as an SVG document string.
pub fn export_artboard(g: &SceneGraph, artboard: NodeId, opts: &SvgOptions) -> Result<String> {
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

    let mut w = Writer { out: String::new(), opts: *opts, depth: 0 };
    let p = opts.precision;
    let _ = write!(
        w.out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\"",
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

/// Export `artboard` and write it to `dest` atomically.
///
/// The SVG is generated first, so an export error creates no file. The bytes are written
/// to a temp file in the destination folder, synced, then renamed over `dest`. On any
/// failure the temp file is removed and `dest` is left untouched.
pub fn write_artboard(g: &SceneGraph, artboard: NodeId, opts: &SvgOptions, dest: &Path) -> Result<()> {
    let svg = export_artboard(g, artboard, opts)?;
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

struct Writer {
    out: String,
    opts: SvgOptions,
    depth: usize,
}

impl Writer {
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
        self.out.push_str("<g");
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
                self.nl();
                let _ = write!(self.out, "<path d=\"{d}\"");
                self.transform_attr(&n.transform);
                self.paint_attrs(fill.as_ref(), stroke.as_ref());
                self.out.push_str("/>");
                Ok(())
            }
        }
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
                NodeKind::Artboard { .. } => false,
            }
    })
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
    fn number_formatting() {
        assert_eq!(num(-0.0001, 2), "0");
        assert_eq!(num(1.500, 3), "1.5");
        assert_eq!(num(12.0, 0), "12");
    }
}
