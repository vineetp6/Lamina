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
use lamina_export::slices::{export_slices, ResolvedSlice, SliceError, SliceRasterizer, SvgRasterizer};
use lamina_render::{OffscreenRenderer, SceneBuilder};
use lamina_scene::kurbo::{Rect, Shape as _};
use lamina_scene::{
    output_size, DocumentModel, NodeKind, SceneGraph, Slice, SliceFormat, SliceId, SliceOutput, SliceScale, SliceSource,
};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, ModelProbe};
use super::raster::{attach_raster_to, SharedRaster};
use super::smartcontainer::attach_mockups_to;
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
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
