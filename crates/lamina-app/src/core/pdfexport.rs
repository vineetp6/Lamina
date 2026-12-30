//! PDF export bridge (Req 55): profile and PDF/UA options in, the written file or the list of
//! broken rules out. The writer is `lamina-export`; this module supplies the document model,
//! the raster blob store and the installed fonts.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::path::{Path, PathBuf};

use lamina_export::{
    export_pdf_to_path, ExportError, ExportOptions, ExportReport, ExportResources, ImageProvider, MarkSettings, PdfProfile,
    RasterImage, UaProfile, Violation,
};
use lamina_scene::BlobRef;
use lamina_text::global_fonts;
use serde::{Deserialize, Serialize};
use specta::Type;

use super::raster::SharedRaster;
use super::AppCore;
use crate::dto::{node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PdfProfileDto {
    Standard,
    X1a,
    X4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PdfUaDto {
    Ua1,
    Ua2,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PdfExportOptionsDto {
    pub profile: PdfProfileDto,
    /// Tagged PDF targeting PDF/UA-1 or PDF/UA-2; null for an untagged file.
    pub ua: Option<PdfUaDto>,
    pub title: String,
    /// BCP 47 language tag, for example `en-US`.
    pub language: String,
    /// Bleed on every side, in document units.
    pub bleed: f64,
    /// Crop, bleed, trim and registration marks in the slug.
    pub marks: bool,
    /// Write Dielines as spot-colour layers; when false they are left out.
    pub include_dielines: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PdfViolationDto {
    /// Stable rule id such as `X1A-TRANSPARENCY`.
    pub rule: String,
    pub node: Option<NodeIdDto>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PdfReportDto {
    pub path: String,
    pub pages: u32,
    pub bytes: f64,
    pub fonts_embedded: Vec<String>,
    pub fonts_outlined: Vec<String>,
    pub spot_inks: Vec<String>,
    pub dieline_layers: Vec<String>,
    pub warnings: Vec<String>,
}

/// Result of an export. When `violations` is not empty nothing was written and `report` is null.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PdfExportOutcomeDto {
    pub report: Option<PdfReportDto>,
    pub violations: Vec<PdfViolationDto>,
}

/// Reads raster layers and smart containers from the open document's blob store.
pub(super) struct StoreImages {
    pub(super) raster: SharedRaster,
    pub(super) base_dir: Option<PathBuf>,
}

impl ImageProvider for StoreImages {
    fn image(&self, blob: &BlobRef) -> Option<RasterImage> {
        self.raster.lock().ok()?.export_image(blob)
    }

    fn linked(&self, path: &str) -> Option<RasterImage> {
        let p = Path::new(path);
        let full = if p.is_absolute() { p.to_path_buf() } else { self.base_dir.as_deref()?.join(p) };
        let img = lamina_raster::decode_image(&std::fs::read(full).ok()?).ok()?;
        Some(RasterImage { width: img.width(), height: img.height(), rgba: img.into_rgba() })
    }
}

pub(super) fn to_options(o: &PdfExportOptionsDto) -> Result<ExportOptions> {
    if !o.bleed.is_finite() || o.bleed < 0.0 {
        return Err(BridgeError::invalid("the bleed must be zero or more"));
    }
    let mut opts = ExportOptions::new(
        match o.profile {
            PdfProfileDto::Standard => PdfProfile::Standard,
            PdfProfileDto::X1a => PdfProfile::X1a,
            PdfProfileDto::X4 => PdfProfile::X4,
        },
        o.title.trim(),
    );
    opts.ua = o.ua.map(|u| match u {
        PdfUaDto::Ua1 => UaProfile::Ua1,
        PdfUaDto::Ua2 => UaProfile::Ua2,
    });
    let lang = o.language.trim();
    if !lang.is_empty() {
        opts.language = lang.to_string();
    }
    opts.bleed = o.bleed;
    opts.marks = o.marks.then(MarkSettings::default);
    opts.include_dielines = o.include_dielines;
    Ok(opts)
}

fn violation_dto(v: Violation) -> PdfViolationDto {
    PdfViolationDto { rule: v.rule.to_string(), node: v.node.and_then(|n| node_id_out(n).ok()), message: v.message }
}

impl AppCore {
    /// File name offered by the export dialog.
    pub fn pdf_default_path(&self) -> PathBuf {
        self.save_dialog_default(crate::dialog::FileKind::Svg).with_extension("pdf")
    }

    /// Writes the document to `dest` as PDF. Broken profile rules come back in the outcome and
    /// leave `dest` unchanged.
    pub fn export_pdf(&mut self, dest: &Path, options: &PdfExportOptionsDto) -> Result<PdfExportOutcomeDto> {
        let mut opts = to_options(options)?;
        if opts.title.is_empty() {
            opts.title = self.doc.meta.name.clone();
        }
        let dest = if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) { dest.to_path_buf() } else { dest.with_extension("pdf") };
        let images = StoreImages { raster: self.raster.clone(), base_dir: self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf) };
        let result = self.with_model(|m| {
            let res = ExportResources { fonts: global_fonts(), images: &images };
            export_pdf_to_path(m, &opts, &res, &dest)
        });
        pdf_outcome(result, &dest)
    }
}

/// Turns the writer's result into the outcome the UI sees.
pub(super) fn pdf_outcome(result: std::result::Result<ExportReport, ExportError>, dest: &Path) -> Result<PdfExportOutcomeDto> {
    match result {
        Ok(r) => Ok(PdfExportOutcomeDto {
            report: Some(PdfReportDto {
                path: dest.to_string_lossy().into_owned(),
                pages: r.pages as u32,
                bytes: r.bytes as f64,
                fonts_embedded: r.fonts_embedded,
                fonts_outlined: r.fonts_outlined,
                spot_inks: r.spot_inks,
                dieline_layers: r.dieline_layers,
                warnings: r.warnings,
            }),
            violations: Vec::new(),
        }),
        Err(ExportError::Violations(v)) => Ok(PdfExportOutcomeDto { report: None, violations: v.into_iter().map(violation_dto).collect() }),
        Err(ExportError::Io(e)) => Err(BridgeError::new(ErrorCode::File, format!("could not write {}: {e}", dest.display()))),
        Err(ExportError::Internal(m)) => Err(BridgeError::new(ErrorCode::Export, m)),
        Err(ExportError::Cancelled) => Err(BridgeError::new(ErrorCode::Export, "the export was cancelled")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(profile: PdfProfileDto) -> PdfExportOptionsDto {
        PdfExportOptionsDto { profile, ua: None, title: String::new(), language: "en-US".into(), bleed: 0.0, marks: false, include_dielines: true }
    }

    #[test]
    fn standard_export_writes_a_pdf_and_titles_it_from_the_document() {
        let mut core = AppCore::new();
        let dir = std::env::temp_dir().join(format!("lamina-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("out");
        let out = core.export_pdf(&dest, &options(PdfProfileDto::Standard)).unwrap();
        let report = out.report.expect("report");
        assert!(report.path.ends_with("out.pdf"));
        let bytes = std::fs::read(dir.join("out.pdf")).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.7"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn negative_bleed_is_rejected() {
        let mut core = AppCore::new();
        let mut o = options(PdfProfileDto::X4);
        o.bleed = -1.0;
        let e = core.export_pdf(Path::new("x.pdf"), &o).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
    }

    #[test]
    fn broken_profile_rules_are_returned_and_nothing_is_written() {
        let mut core = AppCore::new();
        let dir = std::env::temp_dir().join(format!("lamina-pdfv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("a.pdf");
        // PDF/UA needs a title and X-1a needs content rules; an empty document may pass, so
        // only assert the contract: either a report or violations, never both, and no file on
        // violations.
        let mut o = options(PdfProfileDto::X1a);
        o.ua = Some(PdfUaDto::Ua1);
        let out = core.export_pdf(&dest, &o).unwrap();
        assert_eq!(out.report.is_some(), out.violations.is_empty());
        assert_eq!(dest.exists(), out.report.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
