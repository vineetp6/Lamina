//! Digital export bridge (Req 56): asset slices, raster export and animation export.
//!
//! Slices are document data (`DocumentModel::slices`) edited with `lamina-doc` model commands,
//! so each edit is undoable and saved with the document. Export runs as a background job. The
//! worker renders with Vello on a headless GPU device when the machine has an adapter and with
//! the CPU rasteriser of `lamina-export` otherwise. The report says which one drew the files.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::path::{Path, PathBuf};

use lamina_doc::jobs::{JobContext, JobError, JobOutput};
use lamina_doc::slice_cmd::{AddSlice, EditSlice, RemoveSlice};
use lamina_export::animation::{export_animation, AnimationFormat};
use lamina_export::slices::{export_slices, render_output, ResolvedSlice, SliceError, SliceRasterizer, SvgRasterizer};
use lamina_render::{OffscreenRenderer, SceneBuilder};
use lamina_scene::kurbo::{Rect, Shape as _};
use lamina_scene::{
    output_size, DocumentModel, NodeId, NodeKind, SceneGraph, Slice, SliceFormat, SliceId, SliceOutput, SliceScale, SliceSource,
};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, ModelProbe};
use super::raster::{attach_raster_to, SharedRaster};
use super::smartcontainer::attach_mockups_to;
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::dialog::SaveFormatDto;
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum SliceSourceDto {
    /// The bounds of a node, resolved when exporting.
    Node(NodeIdDto),
    Rect { x: f64, y: f64, width: f64, height: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum SliceScaleDto {
    X1,
    X2,
    X3,
    /// 72 DPI is 1x.
    Dpi(f64),
    /// Exact width in pixels.
    Width(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SliceFormatDto {
    Png,
    Jpg { quality: u8 },
    /// Only lossless WebP is available; `lossless: false` fails when exporting.
    WebP { lossless: bool, quality: u8 },
    Avif { quality: u8 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SliceOutputDto {
    pub scale: SliceScaleDto,
    pub format: SliceFormatDto,
    /// Added to the file name before the extension, for example `@2x`.
    pub suffix: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PixelSizeDto {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SliceDto {
    pub id: u32,
    pub name: String,
    pub source: SliceSourceDto,
    pub outputs: Vec<SliceOutputDto>,
    /// World-space size of the slice. Null when its node is gone or has no bounds.
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// Pixel size of each output, in the order of `outputs`. Null when it cannot be computed.
    pub sizes: Vec<Option<PixelSizeDto>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SliceFileDto {
    pub slice: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: f64,
}

/// Payload of a finished slice export job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SliceExportReportDto {
    pub folder: String,
    pub files: Vec<SliceFileDto>,
    /// `GPU (<adapter>)` or `CPU`.
    pub renderer: String,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AnimationFormatDto {
    Css,
    Json,
}

impl From<AnimationFormatDto> for AnimationFormat {
    fn from(f: AnimationFormatDto) -> Self {
        match f {
            AnimationFormatDto::Css => AnimationFormat::Css,
            AnimationFormatDto::Json => AnimationFormat::Json,
        }
    }
}

fn id32(v: u64) -> Result<u32> {
    u32::try_from(v).map_err(|_| BridgeError::internal("an id does not fit in 32 bits"))
}

fn source_in(s: SliceSourceDto) -> SliceSource {
    match s {
        SliceSourceDto::Node(n) => SliceSource::Node(node_id_in(n)),
        SliceSourceDto::Rect { x, y, width, height } => SliceSource::Rect { x, y, width, height },
    }
}

fn source_out(s: SliceSource) -> Result<SliceSourceDto> {
    Ok(match s {
        SliceSource::Node(n) => SliceSourceDto::Node(node_id_out(n)?),
        SliceSource::Rect { x, y, width, height } => SliceSourceDto::Rect { x, y, width, height },
    })
}

fn output_in(o: &SliceOutputDto) -> SliceOutput {
    SliceOutput {
        scale: match o.scale {
            SliceScaleDto::X1 => SliceScale::X1,
            SliceScaleDto::X2 => SliceScale::X2,
            SliceScaleDto::X3 => SliceScale::X3,
            SliceScaleDto::Dpi(d) => SliceScale::Dpi(d),
            SliceScaleDto::Width(w) => SliceScale::Width(w),
        },
        format: match o.format {
            SliceFormatDto::Png => SliceFormat::Png,
            SliceFormatDto::Jpg { quality } => SliceFormat::Jpg { quality },
            SliceFormatDto::WebP { lossless, quality } => SliceFormat::WebP { lossless, quality },
            SliceFormatDto::Avif { quality } => SliceFormat::Avif { quality },
        },
        suffix: o.suffix.clone(),
    }
}

fn output_out(o: &SliceOutput) -> SliceOutputDto {
    SliceOutputDto {
        scale: match o.scale {
            SliceScale::X1 => SliceScaleDto::X1,
            SliceScale::X2 => SliceScaleDto::X2,
            SliceScale::X3 => SliceScaleDto::X3,
            SliceScale::Dpi(d) => SliceScaleDto::Dpi(d),
            SliceScale::Width(w) => SliceScaleDto::Width(w),
        },
        format: match o.format {
            SliceFormat::Png => SliceFormatDto::Png,
            SliceFormat::Jpg { quality } => SliceFormatDto::Jpg { quality },
            SliceFormat::WebP { lossless, quality } => SliceFormatDto::WebP { lossless, quality },
            SliceFormat::Avif { quality } => SliceFormatDto::Avif { quality },
        },
        suffix: o.suffix.clone(),
    }
}

/// The world rectangle a slice covers. An Artboard is its full size; other nodes use the bounds
/// of their vector content. `None` when the node is gone or has no bounds (a text frame or an
/// empty group).
pub fn slice_region(g: &SceneGraph, source: &SliceSource) -> Option<Rect> {
    match source {
        SliceSource::Rect { x, y, width, height } => Some(Rect::new(*x, *y, x + width, y + height)),
        SliceSource::Node(id) => {
            let n = g.get(*id)?;
            match &n.kind {
                NodeKind::Artboard { size } => Some((g.world_transform(*id) * Rect::from_origin_size((0.0, 0.0), *size).to_path(0.1)).bounding_box()),
                _ => lamina_editor::select::node_bounds(g, *id),
            }
        }
    }
}

/// Draws on the GPU when it can and on the CPU otherwise.
struct AutoRaster<'a> {
    gpu: Option<OffscreenRenderer>,
    builder: SceneBuilder,
    graph: &'a SceneGraph,
    gpu_used: bool,
    cpu_used: bool,
    warnings: Vec<String>,
}

impl SliceRasterizer for AutoRaster<'_> {
    fn render(&mut self, region: Rect, width: u32, height: u32) -> std::result::Result<Vec<u8>, String> {
        if let Some(gpu) = self.gpu.as_mut() {
            match gpu.render_region(&mut self.builder, self.graph, region, width, height) {
                Ok(px) => {
                    self.gpu_used = true;
                    return Ok(px);
                }
                Err(e) => {
                    let msg = format!("GPU rendering failed ({e}); the CPU renderer drew the rest");
                    if !self.warnings.contains(&msg) {
                        self.warnings.push(msg);
                    }
                }
            }
        }
        self.cpu_used = true;
        SvgRasterizer { graph: self.graph }.render(region, width, height)
    }
}

/// What the Save As image export draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ImageScopeDto {
    /// The artboard that holds the selection, or the first artboard when nothing is selected.
    Artboard,
    /// The combined bounds of the selected nodes.
    Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ImageBackgroundDto {
    White,
    Transparent,
}

/// Options of an image export from Save As or Export. The format comes from the file extension.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ImageExportOptionsDto {
    /// 1, 2 or 3 times the artboard size.
    pub scale: SliceScaleDto,
    /// JPEG and AVIF quality, 1 to 100. Ignored by PNG and WebP.
    pub quality: u8,
    pub background: ImageBackgroundDto,
    pub scope: ImageScopeDto,
}

/// Draws over an opaque white page.
struct OnWhite<'a, 'b>(&'a mut AutoRaster<'b>);

impl SliceRasterizer for OnWhite<'_, '_> {
    fn render(&mut self, region: Rect, width: u32, height: u32) -> std::result::Result<Vec<u8>, String> {
        let mut px = self.0.render(region, width, height)?;
        #[allow(clippy::chunks_exact_to_as_chunks)]
        for p in px.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
            p[3] = 255;
        }
        Ok(px)
    }
}

fn slice_job_err(e: SliceError) -> JobError {
    match e {
        SliceError::Cancelled => JobError::Cancelled,
        other => JobError::failed(other.to_string()),
    }
}

impl AppCore {
    fn slice_ref(&self, id: u32) -> Result<&Slice> {
        self.model.model.slices.iter().find(|s| s.id.0 == u64::from(id)).ok_or_else(|| BridgeError::invalid("the slice does not exist"))
    }

    /// Every slice with its resolved size and the pixel size of each output.
    pub fn slices_list(&self) -> Result<Vec<SliceDto>> {
        let g = &self.doc.graph;
        self.model
            .model
            .slices
            .iter()
            .map(|s| {
                let region = slice_region(g, &s.source);
                Ok(SliceDto {
                    id: id32(s.id.0)?,
                    name: s.name.clone(),
                    source: source_out(s.source)?,
                    outputs: s.outputs.iter().map(output_out).collect(),
                    width: region.map(|r| r.width()),
                    height: region.map(|r| r.height()),
                    sizes: s
                        .outputs
                        .iter()
                        .map(|o| {
                            let r = region?;
                            output_size(r.width(), r.height(), o.scale).map(|(width, height)| PixelSizeDto { width, height })
                        })
                        .collect(),
                })
            })
            .collect()
    }

    pub fn slice_add(&mut self, name: String, source: SliceSourceDto, outputs: Vec<SliceOutputDto>) -> Result<u32> {
        let cmd = AddSlice::new(name, source_in(source), outputs.iter().map(output_in).collect());
        let (probe, out) = ModelProbe::new(cmd, |c: &AddSlice| c.slice_id());
        self.run_model_cmd(Box::new(probe))?;
        id32(take(&out).flatten().ok_or_else(|| BridgeError::internal("the slice was not created"))?.0)
    }

    pub fn slice_edit(&mut self, id: u32, name: String, source: SliceSourceDto, outputs: Vec<SliceOutputDto>) -> Result<()> {
        self.slice_ref(id)?;
        let cmd = EditSlice::new(SliceId(u64::from(id)), name, source_in(source), outputs.iter().map(output_in).collect());
        self.run_model_cmd(Box::new(cmd))
    }

    pub fn slice_remove(&mut self, id: u32) -> Result<()> {
        self.slice_ref(id)?;
        self.run_model_cmd(Box::new(RemoveSlice::new(SliceId(u64::from(id)))))
    }

    /// Folder offered by the export dialog: next to the saved document, or the working folder.
    pub fn slices_default_dir(&self) -> PathBuf {
        let base = self.save_dialog_default(crate::dialog::FileKind::Document);
        let stem = base.file_stem().map_or_else(|| "export".to_string(), |s| s.to_string_lossy().into_owned());
        base.parent().map(Path::to_path_buf).unwrap_or_default().join(format!("{stem} slices"))
    }

    /// Exports the slices with the given ids (all when `ids` is `None`) into `dir` in the
    /// background. The payload is a `SliceExportReportDto`.
    pub fn slices_export_job(&mut self, ids: Option<Vec<u32>>, dir: &Path) -> Result<u32> {
        let mut model = self.job_model_snapshot();
        let wanted: Vec<Slice> = match &ids {
            None => model.slices.clone(),
            Some(list) => list.iter().map(|id| self.slice_ref(*id).cloned()).collect::<Result<_>>()?,
        };
        if wanted.is_empty() {
            return Err(BridgeError::invalid("there are no slices to export"));
        }
        model.slices.clear();
        let dir = dir.to_path_buf();
        let raster: SharedRaster = self.raster.clone();
        Ok(self.start_job("Export slices", move |ctx| run_slice_export(ctx, &model, &wanted, &dir, &raster)))
    }

    /// Same as [`slices_export_job`](Self::slices_export_job), for the folder the dialog
    /// returned. `None` (dialog cancelled) starts nothing.
    pub fn slices_export_picked_job(&mut self, ids: Option<Vec<u32>>, picked: Option<PathBuf>) -> Result<Option<u32>> {
        match picked {
            Some(dir) => self.slices_export_job(ids, &dir).map(Some),
            None => Ok(None),
        }
    }

    /// The world rectangle an image export draws, or an error saying what is missing.
    fn image_export_source(&self, scope: ImageScopeDto) -> Result<SliceSource> {
        let g = &self.doc.graph;
        let selected = self.select.selection().to_vec();
        match scope {
            ImageScopeDto::Selection => {
                let r = selected
                    .iter()
                    .filter_map(|id| lamina_editor::select::node_bounds(g, *id))
                    .reduce(|a, b| a.union(b))
                    .filter(|r| r.width() > 0.0 && r.height() > 0.0)
                    .ok_or_else(|| BridgeError::invalid("select something with a visible area to export the selection"))?;
                Ok(SliceSource::Rect { x: r.x0, y: r.y0, width: r.width(), height: r.height() })
            }
            ImageScopeDto::Artboard => {
                let is_board = |id: NodeId| matches!(g.get(id).map(|n| &n.kind), Some(NodeKind::Artboard { .. }));
                let from_selection = selected.first().and_then(|first| {
                    let mut cur = Some(*first);
                    while let Some(id) = cur {
                        if is_board(id) {
                            return Some(id);
                        }
                        cur = g.get(id).and_then(|n| n.parent);
                    }
                    None
                });
                let board = from_selection
                    .or_else(|| g.get(g.root()).and_then(|r| r.children.iter().copied().find(|c| is_board(*c))))
                    .ok_or_else(|| BridgeError::invalid("the document has no artboard to export"))?;
                Ok(SliceSource::Node(board))
            }
        }
    }

    /// Renders the active artboard or the selection with the slice exporter and writes it to
    /// `dest` (PNG, JPEG, WebP or AVIF by extension) in the background. This is an export: the
    /// document path and the dirty flag stay as they are. The payload is a
    /// [`SliceExportReportDto`] with one file.
    pub fn image_export_job(&mut self, dest: &Path, options: &ImageExportOptionsDto) -> Result<u32> {
        let format = match SaveFormatDto::from_path(dest) {
            Some(SaveFormatDto::Png) => SliceFormat::Png,
            Some(SaveFormatDto::Jpeg) => SliceFormat::Jpg { quality: options.quality.clamp(1, 100) },
            Some(SaveFormatDto::WebP) => SliceFormat::WebP { lossless: true, quality: 100 },
            Some(SaveFormatDto::Avif) => SliceFormat::Avif { quality: options.quality.clamp(1, 100) },
            _ => return Err(BridgeError::invalid("the file name must end in .png, .jpg, .jpeg, .webp or .avif")),
        };
        let scale = match options.scale {
            SliceScaleDto::X1 => SliceScale::X1,
            SliceScaleDto::X2 => SliceScale::X2,
            SliceScaleDto::X3 => SliceScale::X3,
            _ => return Err(BridgeError::invalid("the scale must be 1x, 2x or 3x")),
        };
        let source = self.image_export_source(options.scope)?;
        let output = SliceOutput { scale, format, suffix: String::new() };
        let model = self.job_model_snapshot();
        let white = options.background == ImageBackgroundDto::White;
        let dest = dest.to_path_buf();
        let raster: SharedRaster = self.raster.clone();
        Ok(self.start_job("Export image", move |ctx| run_image_export(ctx, &model, source, output, white, &dest, &raster)))
    }

    /// File name offered for the animation export.
    pub fn animation_default_path(&self, format: AnimationFormatDto) -> PathBuf {
        let f: AnimationFormat = format.into();
        self.save_dialog_default(crate::dialog::FileKind::Document).with_extension(f.extension())
    }

    /// Writes the prototype transitions as CSS or JSON in the background. The payload is the
    /// written path as a JSON string.
    pub fn animation_export_job(&mut self, dest: &Path, format: AnimationFormatDto) -> Result<u32> {
        let model = self.job_model_snapshot();
        let f: AnimationFormat = format.into();
        let dest = if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case(f.extension())) { dest.to_path_buf() } else { dest.with_extension(f.extension()) };
        Ok(self.start_job("Export animation", move |ctx| {
            ctx.progress(0.2, "Building keyframes");
            let text = export_animation(&model, f);
            if !ctx.step(0.7, "Writing") {
                return Err(JobError::Cancelled);
            }
            lamina_export::write_atomic(&dest, text.as_bytes()).map_err(|e| JobError::failed(format!("{}: {e}", dest.display())))?;
            let path = dest.to_string_lossy().into_owned();
            Ok(JobOutput::payload(serde_json::to_string(&path).map_err(|e| JobError::failed(e.to_string()))?))
        }))
    }

    pub fn animation_export_picked_job(&mut self, picked: Option<PathBuf>, format: AnimationFormatDto) -> Result<Option<u32>> {
        match picked {
            Some(p) => self.animation_export_job(&p, format).map(Some),
            None => Ok(None),
        }
    }
}

/// The worker side of a slice export.
fn run_slice_export(
    ctx: &JobContext,
    model: &DocumentModel,
    wanted: &[Slice],
    dir: &Path,
    raster: &SharedRaster,
) -> std::result::Result<JobOutput, JobError> {
    ctx.check()?;
    // Draw resolved Instances and token-bound values.
    let flat = lamina_system::flatten::flatten_for_export(model);
    let graph = &flat.as_ref().unwrap_or(model).graph;
    let mut resolved = Vec::with_capacity(wanted.len());
    for s in wanted {
        let region = slice_region(graph, &s.source)
            .filter(|r| r.width() > 0.0 && r.height() > 0.0)
            .ok_or_else(|| JobError::failed(format!("slice \"{}\" has no area: its node is missing or has no bounds", s.name)))?;
        resolved.push(ResolvedSlice { slice: s.clone(), region });
    }
    ctx.progress(0.05, "Preparing renderer");
    let mut builder = SceneBuilder::new();
    builder.set_text_styles(model.styles.clone());
    attach_raster_to(&mut builder, raster);
    attach_mockups_to(&mut builder, raster);
    let gpu = OffscreenRenderer::try_new();
    let adapter = gpu.as_ref().map(|g| g.adapter_name().to_string());
    let mut auto = AutoRaster { gpu, builder, graph, gpu_used: false, cpu_used: false, warnings: Vec::new() };
    if auto.gpu.is_none() {
        auto.warnings.push("No GPU adapter is available; the CPU renderer drew the slices. Raster layers, smart containers, tables and effects are not drawn.".into());
    }
    let report = export_slices(&resolved, dir, &mut auto, &|f| ctx.step(0.1 + 0.9 * f, "Exporting slices")).map_err(slice_job_err)?;
    let renderer = match (auto.gpu_used, auto.cpu_used) {
        (true, false) => format!("GPU ({})", adapter.unwrap_or_default()),
        (true, true) => format!("GPU ({}) and CPU", adapter.unwrap_or_default()),
        _ => "CPU".to_string(),
    };
    let out = SliceExportReportDto {
        folder: dir.to_string_lossy().into_owned(),
        files: report
            .files
            .into_iter()
            .map(|f| SliceFileDto { slice: f.slice, path: f.path, width: f.width, height: f.height, bytes: f.bytes as f64 })
            .collect(),
        renderer,
        warnings: auto.warnings,
    };
    Ok(JobOutput::payload(serde_json::to_string(&out).map_err(|e| JobError::failed(e.to_string()))?))
}

/// The worker side of a Save As image export.
fn run_image_export(
    ctx: &JobContext,
    model: &DocumentModel,
    source: SliceSource,
    output: SliceOutput,
    white: bool,
    dest: &Path,
    raster: &SharedRaster,
) -> std::result::Result<JobOutput, JobError> {
    ctx.check()?;
    let flat = lamina_system::flatten::flatten_for_export(model);
    let graph = &flat.as_ref().unwrap_or(model).graph;
    let region = slice_region(graph, &source)
        .filter(|r| r.width() > 0.0 && r.height() > 0.0)
        .ok_or_else(|| JobError::failed("the area to export is empty"))?;
    let name = dest.file_stem().map_or_else(|| "image".to_string(), |s| s.to_string_lossy().into_owned());
    let resolved = ResolvedSlice { slice: Slice { id: SliceId(0), name, source, outputs: vec![output.clone()] }, region };
    ctx.progress(0.1, "Preparing renderer");
    let mut builder = SceneBuilder::new();
    builder.set_text_styles(model.styles.clone());
    attach_raster_to(&mut builder, raster);
    attach_mockups_to(&mut builder, raster);
    let gpu = OffscreenRenderer::try_new();
    let adapter = gpu.as_ref().map(|g| g.adapter_name().to_string());
    let mut auto = AutoRaster { gpu, builder, graph, gpu_used: false, cpu_used: false, warnings: Vec::new() };
    if auto.gpu.is_none() {
        auto.warnings.push("No GPU adapter is available; the CPU renderer drew the image. Raster layers, smart containers, tables and effects are not drawn.".into());
    }
    ctx.progress(0.3, "Rendering");
    let (bytes, width, height) = if white {
        render_output(&mut OnWhite(&mut auto), &resolved, &output)
    } else {
        render_output(&mut auto, &resolved, &output)
    }
    .map_err(slice_job_err)?;
    if !ctx.step(0.9, "Writing") {
        return Err(JobError::Cancelled);
    }
    lamina_export::write_atomic(dest, &bytes).map_err(|e| JobError::failed(format!("could not write {}: {e}", dest.display())))?;
    let renderer = match (auto.gpu_used, auto.cpu_used) {
        (true, false) => format!("GPU ({})", adapter.unwrap_or_default()),
        (true, true) => format!("GPU ({}) and CPU", adapter.unwrap_or_default()),
        _ => "CPU".to_string(),
    };
    let file = SliceFileDto { slice: resolved.slice.name, path: dest.to_string_lossy().into_owned(), width, height, bytes: bytes.len() as f64 };
    let out = SliceExportReportDto {
        folder: dest.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        files: vec![file],
        renderer,
        warnings: auto.warnings,
    };
    Ok(JobOutput::payload(serde_json::to_string(&out).map_err(|e| JobError::failed(e.to_string()))?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::jobs::JobStateDto;
    use lamina_scene::kurbo::Rect;
    use std::time::Duration;

    const T: Duration = Duration::from_secs(60);

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lamina-slice-app-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(scale: SliceScaleDto, suffix: &str) -> SliceOutputDto {
        SliceOutputDto { scale, format: SliceFormatDto::Png, suffix: suffix.into() }
    }

    fn rect_slice() -> SliceSourceDto {
        SliceSourceDto::Rect { x: 0.0, y: 0.0, width: 30.0, height: 20.0 }
    }

    #[test]
    fn slice_edits_are_undoable_and_list_pixel_sizes() {
        let mut c = AppCore::new();
        let id = c.slice_add("Logo".into(), rect_slice(), vec![png(SliceScaleDto::X2, "@2x"), png(SliceScaleDto::Width(45), "@w")]).unwrap();
        let s = &c.slices_list().unwrap()[0];
        assert_eq!((s.id, s.name.as_str(), s.width, s.height), (id, "Logo", Some(30.0), Some(20.0)));
        assert_eq!(s.sizes, [Some(PixelSizeDto { width: 60, height: 40 }), Some(PixelSizeDto { width: 45, height: 30 })]);
        c.slice_edit(id, "Mark".into(), rect_slice(), vec![png(SliceScaleDto::X1, "")]).unwrap();
        assert_eq!(c.slices_list().unwrap()[0].name, "Mark");
        assert!(c.undo_any().unwrap());
        assert_eq!(c.slices_list().unwrap()[0].name, "Logo");
        c.slice_remove(id).unwrap();
        assert!(c.slices_list().unwrap().is_empty());
        assert!(c.undo_any().unwrap());
        assert_eq!(c.slices_list().unwrap().len(), 1);
        assert!(c.slice_add(" ".into(), rect_slice(), vec![png(SliceScaleDto::X1, "")]).is_err());
        assert!(c.slice_edit(999, "x".into(), rect_slice(), vec![png(SliceScaleDto::X1, "")]).is_err());
        assert!(c.slice_remove(999).is_err());
    }

    #[test]
    fn slices_survive_save_and_reopen() {
        let mut c = AppCore::new();
        c.slice_add("Icon".into(), rect_slice(), vec![png(SliceScaleDto::Dpi(144.0), "@2x")]).unwrap();
        let dir = temp("persist");
        let path = dir.join("doc.lamina").to_string_lossy().into_owned();
        c.save_document(Some(&path)).unwrap();
        let mut d = AppCore::new();
        d.open_document(&path).unwrap();
        let s = d.slices_list().unwrap();
        assert_eq!((s.len(), s[0].name.as_str()), (1, "Icon"));
        assert_eq!(s[0].outputs[0].scale, SliceScaleDto::Dpi(144.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_job_writes_files_of_the_scaled_size_and_reports_the_renderer() {
        let mut c = AppCore::new();
        c.slice_add(
            "Card".into(),
            rect_slice(),
            vec![
                png(SliceScaleDto::X1, ""),
                png(SliceScaleDto::X3, "@3x"),
                SliceOutputDto { scale: SliceScaleDto::Width(50), format: SliceFormatDto::Jpg { quality: 90 }, suffix: "@w".into() },
            ],
        )
        .unwrap();
        let dir = temp("export");
        let id = c.slices_export_job(None, &dir.join("out")).unwrap();
        let info = c.jobs_wait(id, T).unwrap();
        assert_eq!(info.state, JobStateDto::Done, "{:?}", info.error);
        let report: SliceExportReportDto = serde_json::from_str(info.payload.as_deref().unwrap()).unwrap();
        assert!(report.renderer.starts_with("GPU") || report.renderer == "CPU", "{}", report.renderer);
        let sizes: Vec<(u32, u32)> = report.files.iter().map(|f| (f.width, f.height)).collect();
        assert_eq!(sizes, [(30, 20), (90, 60), (50, 33)]);
        for f in &report.files {
            let img = image::open(&f.path).unwrap();
            assert_eq!((img.width(), img.height()), (f.width, f.height));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_errors_leave_files_alone_and_missing_nodes_fail_clearly() {
        let mut c = AppCore::new();
        assert!(c.slices_export_job(None, Path::new("x")).is_err(), "no slices");
        let board = c.document().graph.iter().find(|n| matches!(n.kind, NodeKind::Artboard { .. })).map(|n| n.id);
        let src = board.map_or_else(rect_slice, |b| SliceSourceDto::Node(node_id_out(b).unwrap()));
        let id = c.slice_add("Board".into(), src, vec![png(SliceScaleDto::X1, "")]).unwrap();
        let dir = temp("blocked");
        let blocker = dir.join("file");
        std::fs::write(&blocker, "keep").unwrap();
        let job = c.slices_export_job(Some(vec![id]), &blocker).unwrap();
        let info = c.jobs_wait(job, T).unwrap();
        assert_eq!(info.state, JobStateDto::Failed);
        assert_eq!(std::fs::read_to_string(&blocker).unwrap(), "keep");
        assert!(c.slices_export_job(Some(vec![4242]), &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn board_size(c: &AppCore) -> (u32, u32) {
        let s = c.document().graph.iter().find_map(|n| if let NodeKind::Artboard { size } = &n.kind { Some(*size) } else { None }).unwrap();
        (s.width as u32, s.height as u32)
    }

    fn image_opts(scale: SliceScaleDto, background: ImageBackgroundDto) -> ImageExportOptionsDto {
        ImageExportOptionsDto { scale, quality: 90, background, scope: ImageScopeDto::Artboard }
    }

    #[test]
    fn image_export_matches_artboard_size_times_scale_and_is_not_a_save() {
        let _gpu = crate::gpu_guard::force_cpu();
        let mut c = AppCore::new();
        let dir = temp("image");
        let saved = dir.join("doc.lamina");
        c.save_document(Some(&saved.to_string_lossy())).unwrap();
        let (path_before, dirty_before) = (c.current_path().map(Path::to_path_buf), c.is_dirty());
        let (bw, bh) = board_size(&c);
        for (ext, scale, k, bg) in [
            ("png", SliceScaleDto::X1, 1, ImageBackgroundDto::Transparent),
            ("png", SliceScaleDto::X2, 2, ImageBackgroundDto::White),
            ("jpg", SliceScaleDto::X1, 1, ImageBackgroundDto::White),
            ("jpeg", SliceScaleDto::X1, 1, ImageBackgroundDto::White),
            ("webp", SliceScaleDto::X1, 1, ImageBackgroundDto::Transparent),
        ] {
            let dest = dir.join(format!("out-{k}.{ext}"));
            let id = c.image_export_job(&dest, &image_opts(scale, bg)).unwrap();
            let info = c.jobs_wait(id, T).unwrap();
            assert_eq!(info.state, JobStateDto::Done, "{ext}: {:?}", info.error);
            let img = image::open(&dest).unwrap();
            assert_eq!((img.width(), img.height()), (bw * k, bh * k), "{ext} x{k}");
            if bg == ImageBackgroundDto::White {
                assert_eq!(img.to_rgba8().get_pixel(0, 0)[3], 255);
            }
        }
        assert_eq!(c.current_path().map(Path::to_path_buf), path_before);
        assert_eq!(c.is_dirty(), dirty_before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_export_rejects_bad_requests_and_leaves_files_unchanged() {
        let _gpu = crate::gpu_guard::force_cpu();
        let mut c = AppCore::new();
        let dir = temp("image-bad");
        let opts = image_opts(SliceScaleDto::X1, ImageBackgroundDto::White);
        assert!(c.image_export_job(&dir.join("a.svg"), &opts).is_err(), "not an image format");
        assert!(c.image_export_job(&dir.join("a.png"), &ImageExportOptionsDto { scale: SliceScaleDto::Dpi(144.0), ..opts }).is_err());
        assert!(c.image_export_job(&dir.join("a.png"), &ImageExportOptionsDto { scope: ImageScopeDto::Selection, ..opts }).is_err(), "nothing selected");
        // The destination is a folder holding a file: the write fails and the file stays.
        let blocked = dir.join("taken.png");
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::write(blocked.join("keep"), "keep").unwrap();
        let id = c.image_export_job(&blocked, &opts).unwrap();
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Failed);
        assert_eq!(std::fs::read_to_string(blocked.join("keep")).unwrap(), "keep");
        assert!(!c.is_dirty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn animation_job_writes_css_and_json() {
        let mut c = AppCore::new();
        let dir = temp("anim");
        for (fmt, ext) in [(AnimationFormatDto::Css, "css"), (AnimationFormatDto::Json, "json")] {
            let id = c.animation_export_job(&dir.join("proto"), fmt).unwrap();
            assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Done);
            assert!(dir.join(format!("proto.{ext}")).is_file());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regions_of_artboards_and_rects() {
        let c = AppCore::new();
        let g = &c.document().graph;
        let r = slice_region(g, &SliceSource::Rect { x: 1.0, y: 2.0, width: 3.0, height: 4.0 });
        assert_eq!(r, Some(Rect::new(1.0, 2.0, 4.0, 6.0)));
        assert_eq!(slice_region(g, &SliceSource::Node(lamina_scene::NodeId(9999))), None);
    }
}
