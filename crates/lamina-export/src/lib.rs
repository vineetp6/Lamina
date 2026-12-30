//! lamina-export: headless export. This crate holds the PDF writer (Req 39.4, 55).
//!
//! # PDF writer
//!
//! [`export_pdf`] turns a [`DocumentModel`] into PDF bytes and [`export_pdf_to_path`] writes
//! them atomically. Both run [`validate`] first. If the chosen profile is violated, the
//! result is [`ExportError::Violations`] listing every broken rule, and no file is written
//! (Req 55.4).
//!
//! | Profile | PDF version | Colour | Transparency | Optional content |
//! | --- | --- | --- | --- | --- |
//! | [`PdfProfile::Standard`] | 1.7 | DeviceRGB | live | Dieline layers |
//! | [`PdfProfile::X1a`] | 1.4 | DeviceCMYK and Separation | rejected | none |
//! | [`PdfProfile::X4`] | 1.6 | ICCBased sRGB, Separation | live | Dieline layers |
//!
//! PDF/X-1a is the 2003 edition, which is based on PDF 1.4, and PDF/X-4 is based on PDF 1.6, so
//! the header version follows the profile. Transparency is rejected for X-1a rather than
//! flattened.
//!
//! - **Pages.** One PDF page per layout Page (Parent Page items resolved), or per Artboard when
//!   the document has no Pages. MediaBox, CropBox, TrimBox and BleedBox are written; marks
//!   (crop, bleed, trim, registration) sit in the slug and print in the `All` separation.
//! - **Content.** Paths with fills (non-zero or even-odd), strokes, dashes, caps and joins;
//!   groups as `q`/`cm` scopes; layer opacity, fill opacity, blend modes and overprint as
//!   ExtGState entries. Group opacity is multiplied into each descendant (no transparency
//!   group XObjects), so overlapping children of a translucent group blend with each other.
//! - **Text.** Glyphs are laid out by `lamina-text`, and each face is subsetted with the
//!   `subsetter` crate and embedded as a Type 0 font with a ToUnicode map. A face whose OS/2
//!   `fsType` forbids embedding (checked by `lamina-prepress`), and variable-font instances,
//!   are drawn as outlines instead and are listed in [`ExportReport::fonts_outlined`].
//! - **Images.** Raster layers and smart containers come from an [`ImageProvider`] and are
//!   written as Flate image XObjects, with a soft mask when they have alpha.
//! - **Colour.** RGB colours convert to CMYK for X-1a with `lamina_color::rgb_to_cmyk`, which is
//!   exactly the built-in generic CMYK profile. A Display P3 document is converted to sRGB first, and a
//!   custom CMYK output-intent profile converts with the document's rendering intent and black
//!   point compensation (`DocumentModel::color`). Nodes
//!   whose swatch is mapped in [`ExportOptions::swatch_spots`] print as Separation colours.
//!   Dieline nodes are removed from the artwork and written once per tag as a Separation spot
//!   ink named after the tag, inside an optional content group of the same name.
//! - **OutputIntent.** PDF/X profiles embed an ICC profile. By default it is the generic CMYK
//!   profile generated in [`icc`], which describes this crate's own CMYK conversion and is not
//!   a press characterisation; pass [`OutputIntentSource::Custom`] with a licensed profile for
//!   a real press run. No third-party profile is redistributed.
//! - **Tagged PDF.** With [`ExportOptions::ua`] (or `tagged`) the writer adds a StructTreeRoot,
//!   MarkInfo, Lang, Title, marked content and XMP `pdfuaid:part` 1 or 2. Reading order is
//!   top to bottom, then left to right, by the bounding box of each tagged item. Nodes with
//!   alt text become Figures, decorative nodes become Artifacts, text frames become `P` or the
//!   structure type named by the node's `role`. Plain vector shapes without alt text become
//!   Artifacts with a warning, and images without alt text are a UA violation. PDF/UA-2 is
//!   defined on PDF 2.0; this writer targets the same PDF 1.x structure features for both
//!   parts and differs only in the identification metadata.

pub mod animation;
pub mod icc;
pub mod slices;
mod fonts;
mod options;
mod targets;
mod validate;
mod writer;
mod xmp;

use std::io::Write;
use std::path::{Path, PathBuf};

use lamina_scene::DocumentModel;

pub use options::{
    ExportError, ExportOptions, ExportReport, ExportResources, ImageProvider, MarkSettings, NoImages, OutputIntentSource,
    PdfProfile, RasterImage, Timestamp, UaProfile, Violation,
};
pub use validate::validate;

/// Writes `doc` as a PDF and returns the bytes with a report.
///
/// Fails with [`ExportError::Violations`] when [`validate`] finds problems.
pub fn export_pdf(
    doc: &DocumentModel,
    opts: &ExportOptions,
    res: &ExportResources<'_>,
) -> Result<(Vec<u8>, ExportReport), ExportError> {
    export_pdf_with(doc, opts, res, &|_| true)
}

/// Callback for long loops: receives the progress (0..1) and returns `false` to stop.
pub type Checkpoint<'a> = &'a dyn Fn(f64) -> bool;

/// Like [`export_pdf`], and calls `checkpoint` before validation, before each page and before
/// the fonts are written. When it returns `false` the export stops with
/// [`ExportError::Cancelled`].
pub fn export_pdf_with(
    doc: &DocumentModel,
    opts: &ExportOptions,
    res: &ExportResources<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<(Vec<u8>, ExportReport), ExportError> {
    if !checkpoint(0.0) {
        return Err(ExportError::Cancelled);
    }
    // Draw resolved Instances and token-bound values rather than the raw component subtrees.
    let flat = lamina_system::flatten::flatten_for_export(doc);
    let doc = flat.as_ref().unwrap_or(doc);
    let violations = validate(doc, opts, res);
    if !violations.is_empty() {
        return Err(ExportError::Violations(violations));
    }
    writer::build(doc, opts, res, checkpoint)
}

/// Like [`export_pdf`], and writes the result to `path` atomically: the bytes go to a temporary
/// file in the same folder, which replaces `path` only after it has been flushed to disk. On any
/// error an existing file at `path` is left unchanged.
pub fn export_pdf_to_path(
    doc: &DocumentModel,
    opts: &ExportOptions,
    res: &ExportResources<'_>,
    path: &Path,
) -> Result<ExportReport, ExportError> {
    export_pdf_to_path_with(doc, opts, res, path, &|_| true)
}

/// Like [`export_pdf_to_path`], with the checkpoints of [`export_pdf_with`] and one more just
/// before the file is written.
pub fn export_pdf_to_path_with(
    doc: &DocumentModel,
    opts: &ExportOptions,
    res: &ExportResources<'_>,
    path: &Path,
    checkpoint: Checkpoint<'_>,
) -> Result<ExportReport, ExportError> {
    let (bytes, report) = export_pdf_with(doc, opts, res, checkpoint)?;
    if !checkpoint(0.95) {
        return Err(ExportError::Cancelled);
    }
    write_atomic(path, &bytes)?;
    Ok(report)
}

fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().map_or_else(|| "export".to_string(), |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

/// Writes `bytes` to `path` through a temporary file in the same folder.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = temp_path(path);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests;
