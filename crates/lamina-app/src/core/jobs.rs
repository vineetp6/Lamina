//! Long operations as background jobs (Req 58.4, 58.5).
//!
//! Image Trace, Package, Data Merge, PDF export, SVG export and token export run on the
//! [`JobRunner`]'s workers. Each `*_job` method checks what it can on the caller's thread,
//! copies the inputs the worker needs, queues the job and returns its id at once. The worker
//! never touches the document. When it succeeds, [`AppCore::jobs_pump`] applies the result as
//! one command on the calling thread. A cancelled or failed job leaves the document unchanged.
//!
//! The payload of a finished job is JSON of the DTO the matching synchronous call returns.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::path::{Path, PathBuf};
use std::time::Duration;

use lamina_doc::jobs::{JobContext, JobError, JobInfo, JobOutput, JobState, OnceJob, PreparedCommand};
use lamina_doc::{Document, RunDataMerge, TraceImage, TraceLayerData};
use lamina_export::{export_pdf_to_path_with, ExportError, ExportResources};
use lamina_scene::kurbo::Affine;
use lamina_scene::lamina_geom::trace::{trace_with, TraceError};
use lamina_scene::{DocumentModel, NodeId};
use lamina_svg::{write_artboard_with, SvgError, SvgOptions};
use lamina_text::global_fonts;
use serde::{Deserialize, Serialize};
use specta::Type;

use super::pdfexport::{pdf_outcome, to_options, PdfExportOptionsDto, StoreImages};
use super::prepress::package_report_dto;
use super::tables::{load_records, merge_report_dto, read_merge};
use super::tokens::{write_files_with, PlatformDto};
use super::tracecode::{finite_scale, BitmapDto, TracePresetDto};
use super::{model, AppCore};
use crate::dto::{node_id_in, node_id_out, NodeIdDto, SvgOptionsDto};
use crate::error::BridgeError;
use crate::events::BridgeEvent;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum JobStateDto {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl From<JobState> for JobStateDto {
    fn from(s: JobState) -> Self {
        match s {
            JobState::Queued => Self::Queued,
            JobState::Running => Self::Running,
            JobState::Done => Self::Done,
            JobState::Failed => Self::Failed,
            JobState::Cancelled => Self::Cancelled,
        }
    }
}

/// One job as the jobs tray shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct JobInfoDto {
    pub id: u32,
    pub label: String,
    pub state: JobStateDto,
    /// 0 to 1.
    pub fraction: f64,
    pub message: String,
    /// Why a `Failed` job failed.
    pub error: Option<String>,
    /// JSON result of a `Done` job. Empty for jobs that return nothing.
    pub payload: Option<String>,
}

fn job_id_out(id: u64) -> u32 {
    u32::try_from(id).unwrap_or(u32::MAX)
}

impl From<JobInfo> for JobInfoDto {
    fn from(i: JobInfo) -> Self {
        Self {
            id: job_id_out(i.id),
            label: i.label,
            state: i.state.into(),
            fraction: i.fraction,
            message: i.message,
            error: i.error,
            payload: i.payload,
        }
    }
}

fn job_err(e: BridgeError) -> JobError {
    JobError::failed(e.message)
}

fn json<T: Serialize>(v: &T) -> std::result::Result<String, JobError> {
    serde_json::to_string(v).map_err(|e| JobError::failed(e.to_string()))
}

fn trace_err(e: TraceError) -> JobError {
    match e {
        TraceError::Cancelled => JobError::Cancelled,
        other => JobError::failed(other.to_string()),
    }
}

fn pdf_dest(dest: &Path) -> PathBuf {
    if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        dest.to_path_buf()
    } else {
        dest.with_extension("pdf")
    }
}

impl AppCore {
    /// Queues `f` on the worker pool. Returns the job id.
    pub(super) fn start_job(
        &mut self,
        label: &str,
        f: impl FnOnce(&JobContext) -> std::result::Result<JobOutput, JobError> + Send + 'static,
    ) -> u32 {
        let id = self.jobs.submit(OnceJob::new(label, f));
        let info = self.jobs.info(id).map(JobInfoDto::from);
        if let Some(info) = info {
            self.events.push(BridgeEvent::JobProgress(info));
        }
        job_id_out(id)
    }

    /// The entity model with the current graph, for a worker to read.
    pub(super) fn job_model_snapshot(&self) -> DocumentModel {
        let mut m = self.model.model.clone();
        m.graph = self.doc.graph.clone();
        m
    }

    // ----- bridge ---------------------------------------------------------------------------

    /// Every job this session, oldest first.
    pub fn jobs_list(&self) -> Vec<JobInfoDto> {
        self.jobs.list().into_iter().map(Into::into).collect()
    }

    /// Asks a job to stop. Returns false when it is unknown or already finished.
    pub fn job_cancel(&mut self, id: u32) -> bool {
        self.jobs.cancel(u64::from(id))
    }

    /// Forgets the jobs that finished.
    pub fn jobs_clear_finished(&mut self) {
        self.jobs.clear_finished();
    }

    /// Whether a job is queued or running, so the pump keeps polling.
    pub fn jobs_active(&self) -> bool {
        self.jobs.is_active()
    }

    /// Collects worker reports, applies the results of finished jobs to the document as one
    /// command each, and queues a `JobProgress` event per changed job.
    pub fn jobs_pump(&mut self) {
        let before = self.marker();
        let changed = self.jobs.pump(&mut self.doc);
        self.after_edit(before);
        self.events.extend(changed.into_iter().map(|i| BridgeEvent::JobProgress(i.into())));
    }

    /// Pumps until the job finished or `timeout` passed. For tests and blocking callers.
    pub fn jobs_wait(&mut self, id: u32, timeout: Duration) -> Option<JobInfoDto> {
        let end = std::time::Instant::now() + timeout;
        loop {
            self.jobs_pump();
            let info = self.jobs.info(u64::from(id))?;
            if info.state.is_finished() || std::time::Instant::now() >= end {
                return Some(info.into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    // ----- Image Trace ----------------------------------------------------------------------

    /// Traces the bitmap in the background and inserts the result as one group on the first
    /// artboard when it finishes. The payload is the group's `NodeIdDto`.
    pub fn trace_apply_job(&mut self, bitmap: BitmapDto, preset: TracePresetDto, x: f64, y: f64, scale: f64) -> Result<u32> {
        let scale = finite_scale(scale)?;
        if !x.is_finite() || !y.is_finite() {
            return Err(BridgeError::invalid("position must be finite"));
        }
        self.first_artboard()?;
        Ok(self.start_job("Image Trace", move |ctx| {
            let layers = trace_with(bitmap.width as usize, bitmap.height as usize, &bitmap.rgba, preset.into(), &|f| ctx.step(f, "Tracing"))
                .map_err(trace_err)?;
            ctx.check()?;
            let layers: Vec<TraceLayerData> = layers.into_iter().map(|l| TraceLayerData { color: l.color, paths: l.paths }).collect();
            let transform = Affine::translate((x, y)) * Affine::scale(scale);
            Ok(JobOutput {
                payload: String::new(),
                // Parent and index are chosen when the result is applied, so edits made while
                // the trace ran cannot make them stale.
                apply: Some(Box::new(move |doc: &Document| {
                    let g = &doc.graph;
                    let parent = g
                        .get(g.root())
                        .and_then(|r| r.children.first().copied())
                        .ok_or_else(|| JobError::failed("the document has no artboard"))?;
                    let index = g.get(parent).map_or(0, |n| n.children.len());
                    Ok(PreparedCommand {
                        command: Box::new(TraceImage::new(parent, index, "Image Trace", layers, transform)),
                        payload: Some(Box::new(move |d: &Document| {
                            let group = d.graph.get(parent).and_then(|n| n.children.get(index).copied());
                            group.and_then(|id| node_id_out(id).ok()).and_then(|id| serde_json::to_string(&id).ok()).unwrap_or_default()
                        })),
                    })
                })),
            })
        }))
    }

    // ----- Package --------------------------------------------------------------------------

    /// Packages the saved document in the background. The payload is a `PackageReportDto`.
    pub fn package_job(&mut self, dest: &Path, zip: bool) -> Result<u32> {
        let file = self.package_source()?;
        let model = self.job_model_snapshot();
        let dest = dest.to_path_buf();
        let extras = super::prepress::token_files(&model);
        Ok(self.start_job("Package", move |ctx| {
            let step = |f: f64| ctx.step(f, "Packaging");
            let report = if zip {
                lamina_prepress::package_to_zip_with_extras(&model, &file, global_fonts(), &dest, &extras, &step)
            } else {
                lamina_prepress::package_to_folder_with_extras(&model, &file, global_fonts(), &dest, &extras, &step)
            };
            match report {
                Ok(r) => Ok(JobOutput::payload(json(&package_report_dto(r, &dest, zip))?)),
                Err(lamina_prepress::PackageError::Cancelled) => Err(JobError::Cancelled),
                Err(e) => Err(JobError::failed(e.to_string())),
            }
        }))
    }

    // ----- Data Merge -----------------------------------------------------------------------

    /// Reads the data file in the background, then merges it into copies of `template` as one
    /// command. The payload is a `MergeReportDto`. The copying itself runs when the result is
    /// applied and cannot be cancelled.
    pub fn data_merge_job(&mut self, template: NodeIdDto, path: &Path) -> Result<u32> {
        let template = node_id_in(template);
        let path = path.to_path_buf();
        Ok(self.start_job("Data Merge", move |ctx| {
            let records = load_records(&path, &|f| ctx.step(f, "Reading data")).map_err(job_err)?.ok_or(JobError::Cancelled)?;
            ctx.check()?;
            let count = u32::try_from(records.len()).unwrap_or(u32::MAX);
            Ok(JobOutput {
                payload: String::new(),
                apply: Some(Box::new(move |_: &Document| {
                    let (probe, out) = model::Probe::new(RunDataMerge::new(template, records), read_merge);
                    Ok(PreparedCommand {
                        command: Box::new(probe),
                        payload: Some(Box::new(move |_: &Document| {
                            let (issues, created): (_, Vec<NodeId>) = model::take(&out).unwrap_or_default();
                            merge_report_dto(count, issues, created).ok().and_then(|r| serde_json::to_string(&r).ok()).unwrap_or_default()
                        })),
                    })
                })),
            })
        }))
    }

    // ----- PDF export -----------------------------------------------------------------------

    /// Writes the document as PDF in the background. The payload is a `PdfExportOutcomeDto`,
    /// which lists broken profile rules instead of a report when nothing was written.
    pub fn export_pdf_job(&mut self, dest: &Path, options: &PdfExportOptionsDto) -> Result<u32> {
        let mut opts = to_options(options)?;
        if opts.title.is_empty() {
            opts.title = self.doc.meta.name.clone();
        }
        let dest = pdf_dest(dest);
        let images = StoreImages { raster: self.raster.clone(), base_dir: self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf) };
        let model = self.job_model_snapshot();
        Ok(self.start_job("Export PDF", move |ctx| {
            let res = ExportResources { fonts: global_fonts(), images: &images };
            let result = export_pdf_to_path_with(&model, &opts, &res, &dest, &|f| ctx.step(f, "Writing PDF"));
            if matches!(result, Err(ExportError::Cancelled)) {
                return Err(JobError::Cancelled);
            }
            let outcome = pdf_outcome(result, &dest).map_err(job_err)?;
            Ok(JobOutput::payload(json(&outcome)?))
        }))
    }

    /// Asks where to save is the caller's business; this exports to a path the dialog
    /// returned. `None` (dialog cancelled) starts nothing.
    pub fn export_pdf_picked_job(&mut self, picked: Option<PathBuf>, options: &PdfExportOptionsDto) -> Result<Option<u32>> {
        match picked {
            Some(p) => self.export_pdf_job(&p, options).map(Some),
            None => Ok(None),
        }
    }

    // ----- SVG export -----------------------------------------------------------------------

    /// Exports an artboard (the first when `artboard` is `None`) in the background. The payload
    /// is the written path as a JSON string. A failure leaves no partial file (Req 14.8).
    pub fn export_svg_job(&mut self, artboard: Option<NodeIdDto>, dest: &str, opts: &SvgOptionsDto) -> Result<u32> {
        let model = self.job_model_snapshot();
        let opts: SvgOptions = (*opts).into();
        let artboard = artboard.map(node_id_in);
        let dest = PathBuf::from(dest);
        Ok(self.start_job("Export SVG", move |ctx| {
            ctx.check()?;
            // Export resolved Instances and token-bound values.
            let flat = lamina_system::flatten::flatten_for_export(&model);
            let g = &flat.as_ref().unwrap_or(&model).graph;
            let id = match artboard {
                Some(id) => id,
                None => g
                    .get(g.root())
                    .and_then(|r| r.children.first().copied())
                    .ok_or_else(|| JobError::failed("the document has no artboard"))?,
            };
            match write_artboard_with(g, id, &opts, &dest, &|f| ctx.step(0.05 + 0.95 * f, "Writing SVG")) {
                Ok(()) => Ok(JobOutput::payload(json(&dest.to_string_lossy())?)),
                Err(SvgError::Cancelled) => Err(JobError::Cancelled),
                Err(e) => Err(JobError::failed(e.to_string())),
            }
        }))
    }

    /// Exports to the path the Export dialog returned, adding `.svg` when missing. `None`
    /// (dialog cancelled) starts nothing.
    pub fn export_svg_picked_job(&mut self, artboard: Option<NodeIdDto>, picked: Option<PathBuf>, opts: &SvgOptionsDto) -> Result<Option<u32>> {
        let Some(p) = picked else { return Ok(None) };
        let dest = crate::dialog::with_extension(p, crate::dialog::FileKind::Svg).to_string_lossy().into_owned();
        self.export_svg_job(artboard, &dest, opts).map(Some)
    }

    // ----- Token export ---------------------------------------------------------------------

    /// Writes a collection as DTCG JSON in the background. The payload is the path as a JSON
    /// string.
    pub fn tokens_export_dtcg_job(&mut self, collection: u32, path: &Path) -> Result<u32> {
        let c = self.tok_collection(collection)?.clone();
        let path = path.to_path_buf();
        Ok(self.start_job("Export design tokens", move |ctx| {
            ctx.progress(0.1, "Converting");
            let text = lamina_system::dtcg::export_dtcg(&c);
            if !ctx.step(0.8, "Writing") {
                return Err(JobError::Cancelled);
            }
            std::fs::write(&path, text).map_err(|e| JobError::failed(format!("{}: {e}", path.display())))?;
            Ok(JobOutput::payload(json(&path.to_string_lossy())?))
        }))
    }

    /// Writes the platform files of a collection into `dest` in the background. The payload is
    /// the written paths as a JSON array.
    pub fn tokens_export_platform_job(&mut self, collection: u32, platform: PlatformDto, dest: &Path) -> Result<u32> {
        let c = self.tok_collection(collection)?.clone();
        let dest = dest.to_path_buf();
        Ok(self.start_job("Export design tokens", move |ctx| {
            ctx.progress(0.05, "Converting");
            let files = lamina_system::export::export_platform(&c, platform.platform());
            let written = write_files_with(&dest, &files, &|f| ctx.step(0.1 + 0.9 * f, "Writing")).map_err(job_err)?;
            Ok(JobOutput::payload(json(&written.ok_or(JobError::Cancelled)?)?))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::pdfexport::PdfProfileDto;
    use crate::core::tracecode::{BitmapDto, TraceKindDto};

    fn mono() -> TracePresetDto {
        TracePresetDto { kind: TraceKindDto::Monochrome, threshold: 128, levels: 4 }
    }

    fn logo() -> TracePresetDto {
        TracePresetDto { kind: TraceKindDto::Logo, threshold: 128, levels: 4 }
    }

    const T: Duration = Duration::from_secs(30);

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lamina-jobs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn checker(size: u32) -> BitmapDto {
        let mut rgba = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let v = if (x / 4 + y / 4) % 2 == 0 { 0 } else { 255 };
                rgba.extend([v, v, v, 255]);
            }
        }
        BitmapDto { width: size, height: size, rgba }
    }

    fn history_len(c: &AppCore) -> usize {
        c.doc.history.done().len()
    }

    #[test]
    fn trace_job_applies_one_undoable_command_and_returns_the_group() {
        let mut c = AppCore::new();
        let before = history_len(&c);
        let id = c.trace_apply_job(checker(32), mono(), 5.0, 6.0, 1.0).unwrap();
        let info = c.jobs_wait(id, T).unwrap();
        assert_eq!(info.state, JobStateDto::Done, "{:?}", info.error);
        assert_eq!(history_len(&c), before + 1);
        let group: NodeIdDto = serde_json::from_str(info.payload.as_deref().unwrap()).unwrap();
        assert!(c.doc.graph.get(node_id_in(group)).is_some());
        assert!(c.take_events().iter().any(|e| matches!(e, BridgeEvent::JobProgress(i) if i.state == JobStateDto::Done)));
        c.undo().unwrap();
        assert!(c.doc.graph.get(node_id_in(group)).is_none());
    }

    #[test]
    fn cancelled_trace_job_leaves_the_document_untouched() {
        let mut c = AppCore::new();
        let before = (history_len(&c), c.doc.graph.iter().count());
        let id = c.trace_apply_job(checker(512), logo(), 0.0, 0.0, 1.0).unwrap();
        assert!(c.job_cancel(id));
        let info = c.jobs_wait(id, T).unwrap();
        assert_eq!(info.state, JobStateDto::Cancelled);
        assert_eq!((history_len(&c), c.doc.graph.iter().count()), before);
        assert!(!c.job_cancel(id));
        assert!(!c.is_dirty());
    }

    #[test]
    fn failed_trace_job_reports_the_reason() {
        let mut c = AppCore::new();
        let bad = BitmapDto { width: 4, height: 4, rgba: vec![0; 3] };
        let id = c.trace_apply_job(bad, logo(), 0.0, 0.0, 1.0).unwrap();
        let info = c.jobs_wait(id, T).unwrap();
        assert_eq!(info.state, JobStateDto::Failed);
        assert!(info.error.is_some());
        assert_eq!(history_len(&c), 0);
        assert!(c.trace_apply_job(checker(8), logo(), f64::NAN, 0.0, 1.0).is_err());
    }

    #[test]
    fn svg_job_writes_the_file_and_a_cancelled_one_leaves_none() {
        let mut c = AppCore::new();
        let dir = temp("svg");
        let dest = dir.join("a.svg");
        let opts = SvgOptionsDto { minify: false, precision: 3, pixel_snap: false, preserve_ids: false, outline_text: false };
        let id = c.export_svg_job(None, &dest.to_string_lossy(), &opts).unwrap();
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Done);
        assert!(dest.is_file());
        let gone = dir.join("b.svg");
        let id = c.export_svg_job(None, &gone.to_string_lossy(), &opts).unwrap();
        c.job_cancel(id);
        // The cancel can arrive after the worker wrote the file. Then the job really is done.
        // What must never happen is a job reported as cancelled that left its file behind.
        let state = c.jobs_wait(id, T).unwrap().state;
        assert!(matches!(state, JobStateDto::Cancelled | JobStateDto::Done), "{state:?}");
        assert_eq!(gone.exists(), state == JobStateDto::Done);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdf_job_writes_a_pdf() {
        let mut c = AppCore::new();
        let dir = temp("pdf");
        let opts = PdfExportOptionsDto {
            profile: PdfProfileDto::Standard,
            ua: None,
            title: String::new(),
            language: "en-US".into(),
            bleed: 0.0,
            marks: false,
            include_dielines: true,
        };
        let id = c.export_pdf_job(&dir.join("out"), &opts).unwrap();
        let info = c.jobs_wait(id, T).unwrap();
        assert_eq!(info.state, JobStateDto::Done, "{:?}", info.error);
        assert!(std::fs::read(dir.join("out.pdf")).unwrap().starts_with(b"%PDF-"));
        let outcome: crate::core::pdfexport::PdfExportOutcomeDto = serde_json::from_str(info.payload.as_deref().unwrap()).unwrap();
        assert!(outcome.report.is_some());
        let id = c.export_pdf_job(&dir.join("never"), &opts).unwrap();
        c.job_cancel(id);
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Cancelled);
        assert!(!dir.join("never.pdf").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn package_job_needs_a_saved_document_and_writes_the_package() {
        let mut c = AppCore::new();
        let dir = temp("package");
        assert!(c.package_job(&dir.join("p"), false).is_err());
        c.save_document(Some(&dir.join("doc.lamina").to_string_lossy())).unwrap();
        let id = c.package_job(&dir.join("p.zip"), true).unwrap();
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Done);
        assert!(dir.join("p.zip").is_file());
        let id = c.package_job(&dir.join("folder"), false).unwrap();
        c.job_cancel(id);
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Cancelled);
        assert!(!dir.join("folder").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_merge_job_reads_in_the_background_and_applies_one_command() {
        let mut c = AppCore::new();
        let dir = temp("merge");
        let csv = dir.join("d.csv");
        std::fs::write(&csv, "name\nAda\nGrace\n").unwrap();
        let table = c.table_create(None, 0.0, 0.0, 1, 1).unwrap();
        c.table_edit_cell(table, 0, 0, "Hi {{name}}").unwrap();
        let before = history_len(&c);
        let id = c.data_merge_job(table, &csv).unwrap();
        let info = c.jobs_wait(id, T).unwrap();
        assert_eq!(info.state, JobStateDto::Done, "{:?}", info.error);
        assert_eq!(history_len(&c), before + 1);
        let report: crate::core::tables::MergeReportDto = serde_json::from_str(info.payload.as_deref().unwrap()).unwrap();
        assert_eq!((report.records, report.created.len()), (2, 2));
        c.undo().unwrap();

        let id = c.data_merge_job(table, &csv).unwrap();
        c.job_cancel(id);
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Cancelled);
        assert_eq!(history_len(&c), before);
        let id = c.data_merge_job(table, &dir.join("missing.csv")).unwrap();
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn token_export_jobs_write_files() {
        let mut c = AppCore::new();
        let dir = temp("tokens");
        let col = c.token_collection_create("Theme".into()).unwrap();
        let mode = c.tokens_list().unwrap()[0].modes[0].id;
        c.token_value_set(col, None, Some("color.bg".into()), mode, Some("color".into()), "\"#ffffff\"".into()).unwrap();
        let id = c.tokens_export_dtcg_job(col, &dir.join("t.json")).unwrap();
        assert_eq!(c.jobs_wait(id, T).unwrap().state, JobStateDto::Done);
        assert!(std::fs::read_to_string(dir.join("t.json")).unwrap().contains("color"));
        let out = dir.join("css");
        let id = c.tokens_export_platform_job(col, PlatformDto::Css, &out).unwrap();
        let info = c.jobs_wait(id, T).unwrap();
        assert_eq!(info.state, JobStateDto::Done, "{:?}", info.error);
        let written: Vec<String> = serde_json::from_str(info.payload.as_deref().unwrap()).unwrap();
        assert!(!written.is_empty() && written.iter().all(|p| Path::new(p).is_file()));
        assert!(c.tokens_export_dtcg_job(999, &dir.join("x.json")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jobs_list_and_clear_follow_job_states() {
        let mut c = AppCore::new();
        let id = c.trace_apply_job(checker(8), logo(), 0.0, 0.0, 1.0).unwrap();
        assert_eq!(c.jobs_list().len(), 1);
        assert!(c.jobs_active());
        c.jobs_wait(id, T).unwrap();
        assert!(!c.jobs_active());
        c.jobs_clear_finished();
        assert!(c.jobs_list().is_empty());
    }
}
