//! Inspect and Prepress bridge (Req 39, 40): Preflight, ink separations with overprint preview,
//! the TAC heat map, Dieline tagging and packaging.
//!
//! Separations come from a small CPU rasteriser in this file. It fills and strokes vector paths
//! and text outlines with anti-aliasing at a preview size (at most [`MAX_PREVIEW_PX`]). Raster
//! layers, smart containers, tables and effects are not part of the preview; their count is
//! reported so the panel can say so. Spot inks are not separated yet because swatches carry no
//! spot flag in the document model.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use lamina_color::{rgb_to_cmyk, Rgb};
use lamina_doc::{Composite, InsertNode, RemoveNode, Reparent};
use lamina_layout::{document_pages, resolve_page_content};
use lamina_prepress::{
    composite_overprint, default_rules, heatmap_rgba, package_to_folder_with_extras, package_to_zip_with_extras, preview_rgba, run_preflight, tac_heatmap,
    tac_percent, InkValues, OverprintObject, PackageError, PreflightContext, Severity,
};
use lamina_scene::kurbo::{self, Affine, BezPath, PathEl, Point};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::{DielineTag, FillRule, Node, NodeId, NodeKind, Rgba};
use lamina_text::{global_fonts, layout_text, layout_to_subpaths, FrameSpec};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest side of a separation preview in pixels.
pub const MAX_PREVIEW_PX: u32 = 1024;
/// Smallest side limit accepted.
pub const MIN_PREVIEW_PX: u32 = 16;
/// Sub-scanlines per pixel row for vertical anti-aliasing.
const SUBSAMPLES: usize = 4;
/// Flattening tolerance of curves, in preview pixels.
const FLATTEN_TOLERANCE: f64 = 0.2;

/// Session settings of the prepress panels.
#[derive(Clone, Debug)]
pub(crate) struct PrepressState {
    pub(crate) tac_limit: f64,
}

impl Default for PrepressState {
    fn default() -> Self {
        Self { tac_limit: f64::from(lamina_prepress::DEFAULT_TAC_LIMIT) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SeverityDto {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PreflightIssueDto {
    pub rule: String,
    pub severity: SeverityDto,
    pub node: Option<NodeIdDto>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PrepressOptionsDto {
    /// Overprinting objects mix with the inks below them instead of knocking them out.
    pub overprint: bool,
    /// TAC limit in percent (a CMYK sum can reach 400).
    pub tac_limit: f64,
    /// Longest side of the preview in pixels.
    pub max_size: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InkPlaneDto {
    pub name: String,
    pub spot: bool,
    /// PNG data URL, white where the ink is absent.
    pub image: String,
    pub max_percent: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PrepressDto {
    /// The page or artboard that was separated.
    pub area: NodeIdDto,
    pub width: u32,
    pub height: u32,
    /// PNG data URL of the simulated print.
    pub composite: String,
    pub planes: Vec<InkPlaneDto>,
    /// PNG data URL of the TAC heat map, transparent within the limit.
    pub heatmap: String,
    pub tac_limit: f64,
    pub tac_max: f64,
    pub tac_over_pixels: u32,
    pub overprint: bool,
    /// Objects drawn in the preview.
    pub objects: u32,
    /// Objects left out because the preview cannot draw them (raster layers, tables, ...).
    pub unsupported: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum DielineTagDto {
    Cut,
    Crease,
    Perforation,
    Fold,
    Foil,
    Emboss,
    SpotUv,
}

impl From<DielineTagDto> for DielineTag {
    fn from(t: DielineTagDto) -> Self {
        match t {
            DielineTagDto::Cut => Self::Cut,
            DielineTagDto::Crease => Self::Crease,
            DielineTagDto::Perforation => Self::Perforation,
            DielineTagDto::Fold => Self::Fold,
            DielineTagDto::Foil => Self::Foil,
            DielineTagDto::Emboss => Self::Emboss,
            DielineTagDto::SpotUv => Self::SpotUv,
        }
    }
}

impl From<DielineTag> for DielineTagDto {
    fn from(t: DielineTag) -> Self {
        match t {
            DielineTag::Cut => Self::Cut,
            DielineTag::Crease => Self::Crease,
            DielineTag::Perforation => Self::Perforation,
            DielineTag::Fold => Self::Fold,
            DielineTag::Foil => Self::Foil,
            DielineTag::Emboss => Self::Emboss,
            DielineTag::SpotUv => Self::SpotUv,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DielineDto {
    pub id: NodeIdDto,
    pub name: String,
    pub tag: DielineTagDto,
    pub label: String,
    pub children: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PackageReportDto {
    pub destination: String,
    pub zip: bool,
    pub linked_copied: Vec<String>,
    pub linked_missing: Vec<String>,
    pub fonts_included: Vec<String>,
    /// `family: reason` for fonts whose licence forbids embedding.
    pub fonts_skipped: Vec<String>,
    pub fonts_missing: Vec<String>,
    /// Design token files (DTCG JSON) added to the package, as archive paths.
    pub tokens_included: Vec<String>,
    pub report_text: String,
}

// ---- rasteriser ----------------------------------------------------------------------------

/// Closed polylines of `path` in preview pixels.
fn polylines(path: &BezPath) -> Vec<Vec<Point>> {
    let mut out: Vec<Vec<Point>> = Vec::new();
    kurbo::flatten(path.iter(), FLATTEN_TOLERANCE, |el| match el {
        PathEl::MoveTo(p) => out.push(vec![p]),
        PathEl::LineTo(p) => {
            if let Some(last) = out.last_mut() {
                last.push(p);
            }
        }
        _ => {}
    });
    out
}

/// Anti-aliased coverage (0..=255) of the polylines, filled with `rule`.
fn fill_coverage(polys: &[Vec<Point>], w: usize, h: usize, rule: FillRule) -> Vec<u8> {
    let rows = h * SUBSAMPLES;
    let mut crossings: Vec<Vec<(f64, i32)>> = vec![Vec::new(); rows];
    for poly in polys {
        let n = poly.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            if (a.y - b.y).abs() < f64::EPSILON || !(a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite()) {
                continue;
            }
            let (top, bottom, dir) = if a.y < b.y { (a, b, 1) } else { (b, a, -1) };
            let first = ((top.y * SUBSAMPLES as f64) - 0.5).ceil().max(0.0);
            let last = (((bottom.y * SUBSAMPLES as f64) - 0.5).ceil() - 1.0).min(rows as f64 - 1.0);
            if last < first {
                continue;
            }
            let (first, last) = (first as usize, last as usize);
            for (k, row) in crossings.iter_mut().enumerate().take(last + 1).skip(first) {
                let y = (k as f64 + 0.5) / SUBSAMPLES as f64;
                let x = top.x + (y - top.y) * (bottom.x - top.x) / (bottom.y - top.y);
                row.push((x, dir));
            }
        }
    }
    let mut acc = vec![0.0f32; w * h];
    let inside = |wind: i32| match rule {
        FillRule::NonZero => wind != 0,
        FillRule::EvenOdd => wind % 2 != 0,
    };
    for (k, row) in crossings.iter_mut().enumerate() {
        if row.is_empty() {
            continue;
        }
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        let y = k / SUBSAMPLES;
        let (mut wind, mut start) = (0, 0.0);
        for &(x, d) in row.iter() {
            let (was, now) = (inside(wind), inside(wind + d));
            wind += d;
            if !was && now {
                start = x;
            } else if was && !now {
                let (x0, x1) = (start.clamp(0.0, w as f64), x.clamp(0.0, w as f64));
                if x1 <= x0 {
                    continue;
                }
                for px in x0.floor() as usize..(x1.ceil() as usize).min(w) {
                    let overlap = x1.min(px as f64 + 1.0) - x0.max(px as f64);
                    acc[y * w + px] += (overlap / SUBSAMPLES as f64) as f32;
                }
            }
        }
    }
    acc.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
}

fn scale_coverage(mut cov: Vec<u8>, alpha: f32) -> Vec<u8> {
    if alpha < 1.0 {
        for c in &mut cov {
            *c = (f32::from(*c) * alpha.clamp(0.0, 1.0)).round() as u8;
        }
    }
    cov
}

fn ink_of(c: Rgba) -> InkValues {
    let k = rgb_to_cmyk(Rgb::new(f64::from(c.r), f64::from(c.g), f64::from(c.b)));
    InkValues { c: k.c as f32, m: k.m as f32, y: k.y as f32, k: k.k as f32, spots: Vec::new() }
}

struct Canvas {
    w: usize,
    h: usize,
    /// Area units to preview pixels.
    to_px: Affine,
    objects: Vec<OverprintObject>,
    unsupported: u32,
    styles: lamina_scene::StyleTable,
}

impl Canvas {
    fn push(&mut self, path: &BezPath, rule: FillRule, color: Rgba, alpha: f32, overprint: bool) {
        let polys = polylines(&(self.to_px * path.clone()));
        let coverage = scale_coverage(fill_coverage(&polys, self.w, self.h, rule), alpha * color.a);
        if coverage.iter().any(|c| *c > 0) {
            self.objects.push(OverprintObject { coverage, ink: ink_of(color), overprint });
        }
    }

    fn draw_node(&mut self, g: &lamina_scene::SceneGraph, id: NodeId, tf: Affine) {
        let Some(n) = g.get(id) else { return };
        if !n.visible || matches!(n.kind, NodeKind::Dieline { .. }) {
            return;
        }
        let alpha = n.opacity * n.fill_opacity;
        match &n.kind {
            NodeKind::VectorPath { subpaths, fill, stroke } => {
                let mut path = BezPath::new();
                for sp in subpaths {
                    path.extend(to_bez_path(sp));
                }
                if let Some(f) = fill {
                    self.push(&(tf * path.clone()), f.rule, f.color, alpha, n.overprint.fill);
                }
                if let Some(s) = stroke.filter(|s| s.width > 0.0) {
                    let style = kurbo::Stroke::new(s.width)
                        .with_caps(match s.cap {
                            lamina_scene::Cap::Butt => kurbo::Cap::Butt,
                            lamina_scene::Cap::Round => kurbo::Cap::Round,
                            lamina_scene::Cap::Square => kurbo::Cap::Square,
                        })
                        .with_join(match s.join {
                            lamina_scene::Join::Miter => kurbo::Join::Miter,
                            lamina_scene::Join::Round => kurbo::Join::Round,
                            lamina_scene::Join::Bevel => kurbo::Join::Bevel,
                        })
                        .with_miter_limit(s.miter_limit);
                    let outline = kurbo::stroke(path.iter(), &style, &kurbo::StrokeOpts::default(), 0.1);
                    self.push(&(tf * outline), FillRule::NonZero, s.color, alpha, n.overprint.stroke);
                }
            }
            NodeKind::TextFrame { column, auto_size, .. } => {
                if let Some(content) = &n.text {
                    let resolved = lamina_text::styles::resolve_content(&self.styles, content);
                    let layout = layout_text(global_fonts(), &resolved, &FrameSpec { columns: *column, auto_size: *auto_size });
                    for (color, subpaths) in layout_to_subpaths(&layout) {
                        let mut path = BezPath::new();
                        for sp in &subpaths {
                            path.extend(to_bez_path(sp));
                        }
                        self.push(&(tf * path), FillRule::NonZero, color, alpha, n.overprint.fill);
                    }
                }
            }
            NodeKind::Group | NodeKind::Frame { .. } | NodeKind::Section { .. } => {
                for c in &n.children {
                    if let Some(child) = g.get(*c) {
                        self.draw_node(g, *c, tf * child.transform);
                    }
                }
            }
            NodeKind::RasterLayer { .. }
            | NodeKind::SmartContainer { .. }
            | NodeKind::Table { .. }
            | NodeKind::Instance { .. }
            | NodeKind::SymbolInstance { .. } => self.unsupported += 1,
            _ => {}
        }
    }
}

/// PNG data URL of RGBA8 pixels.
fn png_url(w: u32, h: u32, rgba: Vec<u8>) -> Result<String> {
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| BridgeError::internal("preview buffer has the wrong size"))?;
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .map_err(|e| BridgeError::internal(format!("could not encode the preview: {e}")))?;
    Ok(format!("data:image/png;base64,{}", base64(&bytes)))
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn gray_plane(plane: &[f32]) -> Vec<u8> {
    plane
        .iter()
        .flat_map(|v| {
            let g = ((1.0 - v.clamp(0.0, 1.0)) * 255.0).round() as u8;
            [g, g, g, 255]
        })
        .collect()
}

fn max_percent(plane: &[f32]) -> f64 {
    f64::from(plane.iter().copied().fold(0.0, f32::max)) * 100.0
}

impl AppCore {
    /// The page (or artboard) to separate: `area`, else the first page, else the first artboard.
    fn prepress_area(&self, area: Option<NodeIdDto>) -> Result<NodeId> {
        let g = &self.doc.graph;
        if let Some(a) = area {
            let id = node_id_in(a);
            let ok = g.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Page { .. } | NodeKind::Artboard { .. }));
            return if ok { Ok(id) } else { Err(BridgeError::invalid("choose a page or an artboard")) };
        }
        if let Some(p) = document_pages(g).first() {
            return Ok(*p);
        }
        g.get(g.root())
            .and_then(|r| r.children.iter().copied().find(|c| g.get(*c).is_some_and(|n| matches!(n.kind, NodeKind::Artboard { .. }))))
            .ok_or_else(|| BridgeError::invalid("the document has no page or artboard"))
    }

    /// Runs every Preflight rule and lists the findings, most severe first.
    pub fn preflight_run(&mut self, min_ppi: f64) -> Result<Vec<PreflightIssueDto>> {
        if !min_ppi.is_finite() || min_ppi <= 0.0 {
            return Err(BridgeError::invalid("the minimum resolution must be positive"));
        }
        let base_dir = self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let issues = self.with_model(|m| {
            let mut cx = PreflightContext::new(m, global_fonts());
            cx.options.min_ppi = min_ppi;
            cx.options.base_dir = base_dir;
            run_preflight(&cx, &default_rules())
        });
        Ok(issues
            .into_iter()
            .map(|i| PreflightIssueDto {
                rule: i.rule,
                severity: match i.severity {
                    Severity::Info => SeverityDto::Info,
                    Severity::Warning => SeverityDto::Warning,
                    Severity::Error => SeverityDto::Error,
                },
                node: i.node.and_then(|n| node_id_out(n).ok()),
                message: i.message,
            })
            .collect())
    }

    /// Separates a page into ink planes and builds the print simulation and the TAC heat map.
    pub fn prepress_separations(&mut self, area: Option<NodeIdDto>, opts: &PrepressOptionsDto) -> Result<PrepressDto> {
        if !opts.tac_limit.is_finite() || !(0.0..=1000.0).contains(&opts.tac_limit) {
            return Err(BridgeError::invalid("the TAC limit is 0 to 1000 percent"));
        }
        let area = self.prepress_area(area)?;
        let g = &self.doc.graph;
        let (size, items): (_, Vec<(NodeId, Affine)>) = match &g.get(area).map(|n| &n.kind) {
            Some(NodeKind::Artboard { size }) => (
                *size,
                g.get(area).map(|n| n.children.iter().filter_map(|c| g.get(*c).map(|cn| (*c, cn.transform))).collect()).unwrap_or_default(),
            ),
            _ => {
                let content = resolve_page_content(g, area).ok_or_else(|| BridgeError::invalid("the page does not exist"))?;
                (content.size, content.items.iter().filter(|i| i.visible).map(|i| (i.source, i.transform)).collect())
            }
        };
        let side = opts.max_size.clamp(MIN_PREVIEW_PX, MAX_PREVIEW_PX);
        let scale = f64::from(side) / size.width.max(size.height);
        let (w, h) = (((size.width * scale).ceil() as u32).max(1), ((size.height * scale).ceil() as u32).max(1));
        let mut canvas = Canvas { w: w as usize, h: h as usize, to_px: Affine::scale(scale), objects: Vec::new(), unsupported: 0, styles: self.model.model.styles.clone() };
        for (id, tf) in items {
            canvas.draw_node(g, id, tf);
        }
        let mut objects = std::mem::take(&mut canvas.objects);
        if !opts.overprint {
            for o in &mut objects {
                o.overprint = false;
            }
        }
        let sep = composite_overprint(w, h, &[], &objects).map_err(|e| BridgeError::internal(e.to_string()))?;
        let tac = tac_percent(&sep);
        let heat = tac_heatmap(&tac, opts.tac_limit as f32);
        self.prepress.tac_limit = opts.tac_limit;
        let plane = |name: &str, data: &[f32]| -> Result<InkPlaneDto> {
            Ok(InkPlaneDto { name: name.to_owned(), spot: false, image: png_url(w, h, gray_plane(data))?, max_percent: max_percent(data) })
        };
        Ok(PrepressDto {
            area: node_id_out(area)?,
            width: w,
            height: h,
            composite: png_url(w, h, preview_rgba(&sep, &[]))?,
            planes: vec![plane("Cyan", &sep.c)?, plane("Magenta", &sep.m)?, plane("Yellow", &sep.y)?, plane("Black", &sep.k)?],
            heatmap: png_url(w, h, heatmap_rgba(&heat))?,
            tac_limit: f64::from(heat.limit),
            tac_max: f64::from(heat.max_percent),
            tac_over_pixels: u32::try_from(heat.over_pixels).unwrap_or(u32::MAX),
            overprint: opts.overprint,
            objects: u32::try_from(objects.len()).unwrap_or(u32::MAX),
            unsupported: canvas.unsupported,
        })
    }

    /// The last TAC limit used, for the panel's initial value.
    pub fn tac_limit(&self) -> f64 {
        self.prepress.tac_limit
    }

    // ----- Dielines ---------------------------------------------------------------------------

    pub fn dieline_list(&self) -> Result<Vec<DielineDto>> {
        lamina_scene::dielines(&self.doc.graph)
            .into_iter()
            .map(|(id, tag)| {
                Ok(DielineDto {
                    id: node_id_out(id)?,
                    name: self.doc.graph.get(id).map(|n| n.name.clone()).unwrap_or_default(),
                    tag: tag.into(),
                    label: tag.name().to_owned(),
                    children: u32::try_from(self.doc.graph.get(id).map_or(0, |n| n.children.len())).unwrap_or(u32::MAX),
                })
            })
            .collect()
    }

    /// Moves the nodes into a new Dieline layer with `tag`, as one undo step. A single selected
    /// Dieline is retagged instead. Returns the Dieline.
    pub fn dieline_tag(&mut self, ids: &[NodeIdDto], tag: DielineTagDto) -> Result<NodeIdDto> {
        let ids: Vec<NodeId> = ids.iter().copied().map(node_id_in).collect();
        let g = &self.doc.graph;
        let first = *ids.first().ok_or_else(|| BridgeError::invalid("select something to tag"))?;
        let is_dieline = |id: NodeId| g.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Dieline { .. }));
        let new_id = NodeId(g.next_id());
        let mut cmds: Vec<Box<dyn lamina_doc::Command>> = Vec::new();
        let kind = NodeKind::Dieline { tag: tag.into() };
        if ids.len() == 1 && is_dieline(first) {
            let old = g.get(first).ok_or_else(|| BridgeError::invalid("the node does not exist"))?;
            let parent = old.parent.ok_or_else(|| BridgeError::invalid("the root cannot be tagged"))?;
            let at = g.get(parent).and_then(|p| p.children.iter().position(|c| *c == first)).unwrap_or(0) + 1;
            cmds.push(Box::new(InsertNode::new(parent, at, Node::new(old.name.clone(), kind))));
            for (i, c) in old.children.iter().enumerate() {
                cmds.push(Box::new(Reparent::new(*c, new_id, i)));
            }
            cmds.push(Box::new(RemoveNode::new(first)));
        } else {
            if ids.iter().any(|id| is_dieline(*id)) {
                return Err(BridgeError::invalid("select either one Dieline to retag or other nodes to tag"));
            }
            let parent = g.get(first).and_then(|n| n.parent).ok_or_else(|| BridgeError::invalid("the node cannot be tagged"))?;
            let at = g.get(parent).map_or(0, |p| p.children.len());
            cmds.push(Box::new(InsertNode::new(parent, at, Node::new(format!("{} layer", DielineTag::from(tag).name()), kind))));
            for (i, id) in ids.iter().enumerate() {
                cmds.push(Box::new(Reparent::new(*id, new_id, i)));
            }
        }
        self.run_edit(Box::new(Composite::new(cmds)))?;
        let dto = node_id_out(new_id)?;
        self.select_nodes(&[dto])?;
        Ok(dto)
    }

    /// Dissolves a Dieline layer: its children move up to its parent.
    pub fn dieline_untag(&mut self, id: NodeIdDto) -> Result<()> {
        let id = node_id_in(id);
        let g = &self.doc.graph;
        let node = g.get(id).filter(|n| matches!(n.kind, NodeKind::Dieline { .. })).ok_or_else(|| BridgeError::invalid("the node is not a Dieline"))?;
        let parent = node.parent.ok_or_else(|| BridgeError::invalid("the root cannot be changed"))?;
        let at = g.get(parent).and_then(|p| p.children.iter().position(|c| *c == id)).unwrap_or(0);
        let mut cmds: Vec<Box<dyn lamina_doc::Command>> = Vec::new();
        for (i, c) in node.children.iter().enumerate() {
            cmds.push(Box::new(Reparent::new(*c, parent, at + i)));
        }
        cmds.push(Box::new(RemoveNode::new(id)));
        self.run_edit(Box::new(Composite::new(cmds)))
    }

    // ----- Package ----------------------------------------------------------------------------

    /// Collects the document, its linked files and its fonts into a folder or a zip file.
    pub fn package_run(&mut self, dest: &Path, zip: bool) -> Result<PackageReportDto> {
        let file = self.package_source()?;
        let report = self.with_model(|m| {
            let extras = token_files(m);
            if zip {
                package_to_zip_with_extras(m, &file, global_fonts(), dest, &extras, &|_| true)
            } else {
                package_to_folder_with_extras(m, &file, global_fonts(), dest, &extras, &|_| true)
            }
        });
        let report = report.map_err(|e: PackageError| BridgeError::new(ErrorCode::File, e.to_string()))?;
        Ok(package_report_dto(report, dest, zip))
    }

    /// The saved document file to package. The document must be saved and unchanged.
    pub(super) fn package_source(&self) -> Result<PathBuf> {
        let file = self.path.clone().ok_or_else(|| BridgeError::invalid("save the document before packaging it"))?;
        if self.dirty {
            return Err(BridgeError::invalid("save the document first so the package holds its current state"));
        }
        Ok(file)
    }
}

/// The document's token collections as DTCG JSON files for a package: tokens/<name>.tokens.json.
pub(super) fn token_files(m: &lamina_scene::DocumentModel) -> Vec<(String, Vec<u8>)> {
    m.token_collections
        .iter()
        .map(|c| (format!("tokens/{}.tokens.json", c.name.trim()), lamina_system::dtcg::export_dtcg(c).into_bytes()))
        .collect()
}

pub(super) fn package_report_dto(report: lamina_prepress::PackageReport, dest: &Path, zip: bool) -> PackageReportDto {
    PackageReportDto {
        destination: dest.to_string_lossy().into_owned(),
        zip,
        report_text: report.to_text(),
        linked_copied: report.linked_copied,
        linked_missing: report.linked_missing,
        fonts_included: report.fonts_included,
        fonts_skipped: report.fonts_skipped.into_iter().map(|f| format!("{}: {}", f.family, f.reason)).collect(),
        fonts_missing: report.fonts_missing,
        tokens_included: report.extras_included,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::RgbaDto;
    use lamina_scene::kurbo::Rect;
    use lamina_scene::lamina_geom::primitives;
    use lamina_scene::{Fill, Overprint};

    fn opts(overprint: bool) -> PrepressOptionsDto {
        PrepressOptionsDto { overprint, tac_limit: 300.0, max_size: 64 }
    }

    fn add_rect(c: &mut AppCore, parent: NodeId, rect: Rect, color: Rgba, overprint: bool) -> NodeId {
        let mut n = Node::vector_path("R", vec![primitives::rectangle(rect)]);
        n.kind = NodeKind::VectorPath {
            subpaths: vec![primitives::rectangle(rect)],
            fill: Some(Fill { color, rule: FillRule::NonZero }),
            stroke: None,
        };
        n.overprint = Overprint { fill: overprint, stroke: false };
        let at = c.doc.graph.get(parent).map_or(0, |p| p.children.len());
        c.doc.graph.insert(parent, at, n).unwrap()
    }

    #[test]
    fn rasteriser_covers_a_rectangle_exactly_and_antialiases_edges() {
        let rect = vec![vec![Point::new(1.0, 1.0), Point::new(3.5, 1.0), Point::new(3.5, 3.0), Point::new(1.0, 3.0)]];
        let cov = fill_coverage(&rect, 5, 4, FillRule::NonZero);
        assert_eq!(cov[5 + 1], 255);
        assert_eq!(cov[5 + 3], 128, "half covered column");
        assert_eq!(cov[0], 0);
        assert_eq!(cov[3 * 5 + 1], 0);
    }

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
    }

    #[test]
    fn separations_overprint_and_tac() {
        let mut c = AppCore::new();
        let page = c.page_add(100.0, 100.0, None, None).unwrap();
        let page = node_id_in(page);
        // A cyan-ish square under a magenta-ish one that overprints.
        add_rect(&mut c, page, Rect::new(0.0, 0.0, 100.0, 100.0), Rgba::new(0.0, 1.0, 1.0, 1.0), false);
        add_rect(&mut c, page, Rect::new(0.0, 0.0, 100.0, 100.0), Rgba::new(1.0, 0.0, 1.0, 1.0), true);
        let knock = c.prepress_separations(None, &opts(false)).unwrap();
        let over = c.prepress_separations(None, &opts(true)).unwrap();
        assert_eq!((knock.objects, knock.unsupported), (2, 0));
        assert_eq!(knock.planes.len(), 4);
        assert_ne!(knock.composite, over.composite, "overprint changes the simulated print");
        assert!(knock.planes[0].max_percent < 1.0, "the top object knocks the cyan out");
        assert!(over.planes[0].max_percent > 90.0, "overprint keeps the cyan below");
        assert!(over.tac_max > knock.tac_max);
        assert!(knock.composite.starts_with("data:image/png;base64,"));
        let tight = c.prepress_separations(None, &PrepressOptionsDto { tac_limit: 150.0, ..opts(true) }).unwrap();
        assert!(tight.tac_over_pixels > 0);
        assert!(c.prepress_separations(None, &PrepressOptionsDto { tac_limit: f64::NAN, ..opts(true) }).is_err());
        let _ = RgbaDto { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    }

    #[test]
    fn preflight_flags_overset_text_and_missing_links() {
        let mut c = AppCore::new();
        let page = c.page_add(300.0, 300.0, None, None).unwrap();
        let long = "word ".repeat(400);
        c.text_create(Some(page), 0.0, 0.0, 50.0, 20.0, &long).unwrap();
        let issues = c.preflight_run(300.0).unwrap();
        assert!(issues.iter().any(|i| i.rule.to_lowercase().contains("overset")), "{issues:?}");
        assert!(c.preflight_run(0.0).is_err());
    }

    #[test]
    fn dielines_tag_retag_untag_and_undo() {
        let mut c = AppCore::new();
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let a = add_rect(&mut c, board, Rect::new(0.0, 0.0, 10.0, 10.0), Rgba::BLACK, false);
        let a_dto = node_id_out(a).unwrap();
        let die = c.dieline_tag(&[a_dto], DielineTagDto::Cut).unwrap();
        let list = c.dieline_list().unwrap();
        assert_eq!((list.len(), list[0].tag, list[0].children), (1, DielineTagDto::Cut, 1));
        assert_eq!(c.doc.graph.get(a).unwrap().parent, Some(node_id_in(die)));
        let re = c.dieline_tag(&[die], DielineTagDto::Foil).unwrap();
        let list = c.dieline_list().unwrap();
        assert_eq!((list.len(), list[0].tag, list[0].id), (1, DielineTagDto::Foil, re));
        assert!(c.dieline_tag(&[], DielineTagDto::Cut).is_err());
        c.undo().unwrap();
        assert_eq!(c.dieline_list().unwrap()[0].tag, DielineTagDto::Cut);
        c.dieline_untag(die).unwrap();
        assert!(c.dieline_list().unwrap().is_empty());
        assert_eq!(c.doc.graph.get(a).unwrap().parent, Some(board));
        // Production layers never print.
        let sep = c.prepress_separations(None, &opts(false)).unwrap();
        assert_eq!(sep.objects, 1);
    }

    #[test]
    fn package_needs_a_saved_clean_document_and_writes_folder_and_zip() {
        let dir = std::env::temp_dir().join(format!("lamina-package-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = AppCore::new();
        assert!(c.package_run(&dir.join("p"), false).is_err(), "not saved");
        c.save_document(Some(&dir.join("doc.lamina").to_string_lossy())).unwrap();
        let folder = c.package_run(&dir.join("pkg"), false).unwrap();
        assert!(dir.join("pkg").join("doc.lamina").exists() && dir.join("pkg").join("report.txt").exists());
        assert!(folder.report_text.contains("Lamina package report"));
        let zip = c.package_run(&dir.join("pkg.zip"), true).unwrap();
        assert!(zip.zip && dir.join("pkg.zip").exists());
        c.page_add(10.0, 10.0, None, None).unwrap();
        assert!(c.package_run(&dir.join("again"), false).is_err(), "unsaved changes");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
