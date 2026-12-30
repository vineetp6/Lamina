//! Asset slice export (Req 56.1): renders each slice output to RGBA8 through a
//! [`SliceRasterizer`], encodes it as PNG, JPG, WebP or AVIF and writes it atomically.
//!
//! # Rendering
//!
//! The app renders with Vello on a headless wgpu device when an adapter exists. When none does,
//! [`SvgRasterizer`] draws the slice on the CPU: it exports the region with `lamina-svg`
//! (text outlined) and rasterises that with `resvg`. The CPU path draws vector paths, groups,
//! appearance stacks and text. It does not draw raster layers, smart containers, tables,
//! effects, adjustments or masks, so a slice that contains them differs from the viewport.
//!
//! # Formats
//!
//! | Format | Encoder | Notes |
//! | --- | --- | --- |
//! | PNG | `image` | RGBA8, lossless |
//! | JPG | `image` | quality 1 to 100, transparent pixels are flattened onto white |
//! | WebP | `image` | lossless only. Lossy WebP needs libwebp, which is not bundled, so `lossless: false` fails with [`SliceError::Unavailable`] |
//! | AVIF | `image` (`ravif`, pure Rust) | quality 1 to 100, speed 8 |

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use image::{codecs, ExtendedColorType, ImageEncoder};
use lamina_scene::kurbo::Rect;
use lamina_scene::{output_size, SceneGraph, Slice, SliceFormat, SliceOutput};
use serde::Serialize;

use crate::write_atomic;

#[derive(Debug)]
pub enum SliceError {
    /// The slice or output cannot be exported as described (bad size, scale or name).
    Invalid(String),
    /// The requested format or mode needs an encoder this build does not have.
    Unavailable(String),
    Render(String),
    Io(String),
    Cancelled,
}

impl std::fmt::Display for SliceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SliceError::Invalid(m) | SliceError::Unavailable(m) | SliceError::Render(m) => write!(f, "{m}"),
            SliceError::Io(m) => write!(f, "could not write the file: {m}"),
            SliceError::Cancelled => write!(f, "the export was cancelled"),
        }
    }
}

impl std::error::Error for SliceError {}

/// Draws a world-space rectangle to straight (not premultiplied) RGBA8 at an exact pixel size.
pub trait SliceRasterizer {
    fn render(&mut self, region: Rect, width: u32, height: u32) -> Result<Vec<u8>, String>;
}

/// CPU rasteriser: `lamina-svg` plus `resvg`. See the module notes for what it leaves out.
pub struct SvgRasterizer<'a> {
    pub graph: &'a SceneGraph,
}

impl SliceRasterizer for SvgRasterizer<'_> {
    fn render(&mut self, region: Rect, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let opts = lamina_svg::SvgOptions { outline_text: true, precision: 4, ..Default::default() };
        let svg = lamina_svg::export_region(self.graph, region, &opts, &|_| true).map_err(|e| e.to_string())?;
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default())
            .map_err(|e| format!("the slice could not be drawn: {e}"))?;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).ok_or("the image size is not supported")?;
        let t = resvg::tiny_skia::Transform::from_scale(
            (f64::from(width) / region.width()) as f32,
            (f64::from(height) / region.height()) as f32,
        );
        resvg::render(&tree, t, &mut pixmap.as_mut());
        let mut out = Vec::with_capacity(pixmap.data().len());
        for p in pixmap.pixels() {
            let c = p.demultiply();
            out.extend([c.red(), c.green(), c.blue(), c.alpha()]);
        }
        Ok(out)
    }
}

/// A slice with its source resolved to a world rectangle.
#[derive(Clone, Debug)]
pub struct ResolvedSlice {
    pub slice: Slice,
    pub region: Rect,
}

/// One file written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SliceFile {
    pub slice: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SliceReport {
    pub files: Vec<SliceFile>,
}

/// Replaces characters that are not allowed in file names and avoids Windows device names.
pub fn sanitize_file_stem(name: &str) -> String {
    let mut s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    s = s.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if s.is_empty() {
        s = "slice".into();
    }
    let upper = s.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    let reserved = matches!(stem, "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    s
}

/// File name of an output: the slice name, the suffix and the format's extension.
pub fn output_file_name(slice_name: &str, o: &SliceOutput) -> String {
    format!("{}{}.{}", sanitize_file_stem(slice_name), o.suffix, o.format.extension())
}

/// Encodes straight RGBA8 pixels.
pub fn encode(rgba: &[u8], width: u32, height: u32, format: SliceFormat) -> Result<Vec<u8>, SliceError> {
    if rgba.len() != width as usize * height as usize * 4 {
        return Err(SliceError::Render("the rendered image has the wrong size".into()));
    }
    let mut out = Vec::new();
    let fail = |e: image::ImageError| SliceError::Render(e.to_string());
    match format {
        SliceFormat::Png => {
            codecs::png::PngEncoder::new(&mut out).write_image(rgba, width, height, ExtendedColorType::Rgba8).map_err(fail)?;
        }
        SliceFormat::Jpg { quality } => {
            let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
            #[allow(clippy::chunks_exact_to_as_chunks)]
            for p in rgba.chunks_exact(4) {
                let a = u32::from(p[3]);
                for c in &p[..3] {
                    rgb.push(((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8);
                }
            }
            codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
                .write_image(&rgb, width, height, ExtendedColorType::Rgb8)
                .map_err(fail)?;
        }
        SliceFormat::WebP { lossless, .. } => {
            if !lossless {
                return Err(SliceError::Unavailable(
                    "lossy WebP is not available in this build (the bundled encoder is lossless only); choose lossless WebP, AVIF or JPG".into(),
                ));
            }
            codecs::webp::WebPEncoder::new_lossless(&mut out).write_image(rgba, width, height, ExtendedColorType::Rgba8).map_err(fail)?;
        }
        SliceFormat::Avif { quality } => {
            codecs::avif::AvifEncoder::new_with_speed_quality(&mut out, 8, quality.clamp(1, 100))
                .write_image(rgba, width, height, ExtendedColorType::Rgba8)
                .map_err(fail)?;
        }
    }
    Ok(out)
}

/// Renders and encodes one output of a slice.
pub fn render_output(
    r: &mut dyn SliceRasterizer,
    s: &ResolvedSlice,
    o: &SliceOutput,
) -> Result<(Vec<u8>, u32, u32), SliceError> {
    let (rw, rh) = (s.region.width(), s.region.height());
    let (w, h) = output_size(rw, rh, o.scale)
        .ok_or_else(|| SliceError::Invalid(format!("slice \"{}\" has an invalid size or scale", s.slice.name)))?;
    // Fail early for formats that cannot be encoded, before the slow render.
    if matches!(o.format, SliceFormat::WebP { lossless: false, .. }) {
        encode(&[], 0, 0, o.format)?;
    }
    let rgba = r.render(s.region, w, h).map_err(SliceError::Render)?;
    Ok((encode(&rgba, w, h, o.format)?, w, h))
}

/// Exports every output of `slices` into `dir`, creating it when needed. Each file is written
/// atomically, so an unwritable destination fails with [`SliceError::Io`] and leaves existing
/// files unchanged. File names that collide get `-2`, `-3`, ... before the suffix.
/// `checkpoint` receives the progress (0..1) and returns `false` to stop.
pub fn export_slices(
    slices: &[ResolvedSlice],
    dir: &Path,
    rasterizer: &mut dyn SliceRasterizer,
    checkpoint: &dyn Fn(f64) -> bool,
) -> Result<SliceReport, SliceError> {
    let total: usize = slices.iter().map(|s| s.slice.outputs.len()).sum::<usize>().max(1);
    if !checkpoint(0.0) {
        return Err(SliceError::Cancelled);
    }
    std::fs::create_dir_all(dir).map_err(|e| SliceError::Io(format!("{}: {e}", dir.display())))?;
    let mut report = SliceReport::default();
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut done = 0usize;
    for s in slices {
        for o in &s.slice.outputs {
            if !checkpoint(0.95 * done as f64 / total as f64) {
                return Err(SliceError::Cancelled);
            }
            let (bytes, w, h) = render_output(rasterizer, s, o)?;
            let mut name = output_file_name(&s.slice.name, o);
            let mut n = 1;
            while !used.insert(name.to_lowercase()) {
                n += 1;
                let mut renamed = s.slice.clone();
                renamed.name = format!("{}-{n}", s.slice.name);
                name = output_file_name(&renamed.name, o);
            }
            let path: PathBuf = dir.join(&name);
            write_atomic(&path, &bytes).map_err(|e| SliceError::Io(format!("{}: {e}", path.display())))?;
            report.files.push(SliceFile {
                slice: s.slice.name.clone(),
                path: path.to_string_lossy().into_owned(),
                width: w,
                height: h,
                bytes: bytes.len() as u64,
            });
            done += 1;
        }
    }
    checkpoint(1.0);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Point, Size};
    use lamina_scene::lamina_geom::{Anchor, SubPath};
    use lamina_scene::{Fill, FillRule, Node, NodeKind, Rgba, SliceId, SliceScale, SliceSource};

    fn graph() -> SceneGraph {
        let mut g = SceneGraph::new();
        let a = g.insert(g.root(), 0, Node::artboard("A", Size::new(40.0, 20.0))).unwrap();
        let pts = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
        let sp = SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true);
        let mut n = Node::vector_path("r", vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::new(1.0, 0.0, 0.0, 1.0), rule: FillRule::NonZero });
        }
        g.insert(a, 0, n).unwrap();
        g
    }

    fn slice(name: &str, outputs: Vec<SliceOutput>) -> ResolvedSlice {
        ResolvedSlice {
            slice: Slice {
                id: SliceId(1),
                name: name.into(),
                source: SliceSource::Rect { x: 0.0, y: 0.0, width: 40.0, height: 20.0 },
                outputs,
            },
            region: Rect::new(0.0, 0.0, 40.0, 20.0),
        }
    }

    fn out(scale: SliceScale, format: SliceFormat, suffix: &str) -> SliceOutput {
        SliceOutput { scale, format, suffix: suffix.into() }
    }

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lamina-slices-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn cpu_render_matches_the_requested_size_and_colours() {
        let g = graph();
        let mut r = SvgRasterizer { graph: &g };
        let px = r.render(Rect::new(0.0, 0.0, 40.0, 20.0), 80, 40).unwrap();
        assert_eq!(px.len(), 80 * 40 * 4);
        let at = |x: usize, y: usize| &px[(y * 80 + x) * 4..(y * 80 + x) * 4 + 4];
        assert_eq!(at(10, 10), [255, 0, 0, 255]);
        assert_eq!(at(70, 10)[3], 0, "outside the square stays transparent");
    }

    #[test]
    fn outputs_have_the_scaled_rounded_size_in_every_available_format() {
        let g = graph();
        let dir = temp("formats");
        let s = slice(
            "Hero/1",
            vec![
                out(SliceScale::X1, SliceFormat::Png, ""),
                out(SliceScale::X2, SliceFormat::Png, "@2x"),
                out(SliceScale::Dpi(108.0), SliceFormat::Jpg { quality: 85 }, "@108"),
                out(SliceScale::Width(30), SliceFormat::WebP { lossless: true, quality: 90 }, "@w30"),
                out(SliceScale::X1, SliceFormat::Avif { quality: 60 }, ""),
            ],
        );
        let report = export_slices(&[s], &dir, &mut SvgRasterizer { graph: &g }, &|_| true).unwrap();
        let sizes: Vec<(u32, u32)> = report.files.iter().map(|f| (f.width, f.height)).collect();
        assert_eq!(sizes, [(40, 20), (80, 40), (60, 30), (30, 15), (40, 20)]);
        let names: Vec<String> = report.files.iter().map(|f| Path::new(&f.path).file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["Hero_1.png", "Hero_1@2x.png", "Hero_1@108.jpg", "Hero_1@w30.webp", "Hero_1.avif"]);
        for f in &report.files {
            let bytes = std::fs::read(&f.path).unwrap();
            assert_eq!(bytes.len() as u64, f.bytes);
            if !f.path.ends_with(".avif") {
                let img = image::load_from_memory(&bytes).unwrap();
                assert_eq!((img.width(), img.height()), (f.width, f.height), "{}", f.path);
            } else {
                assert_eq!(&bytes[4..8], b"ftyp");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lossy_webp_is_a_clear_error_and_writes_nothing() {
        let g = graph();
        let dir = temp("lossy");
        let s = slice("a", vec![out(SliceScale::X1, SliceFormat::WebP { lossless: false, quality: 80 }, "")]);
        let e = export_slices(&[s], &dir, &mut SvgRasterizer { graph: &g }, &|_| true).unwrap_err();
        assert!(matches!(e, SliceError::Unavailable(_)), "{e}");
        assert!(e.to_string().contains("lossy WebP"));
        assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwritable_destination_errors_and_keeps_existing_files() {
        let g = graph();
        let dir = temp("io");
        std::fs::create_dir_all(&dir).unwrap();
        // A file where the export folder should be.
        let blocker = dir.join("blocked");
        std::fs::write(&blocker, "keep").unwrap();
        let s = slice("a", vec![out(SliceScale::X1, SliceFormat::Png, "")]);
        let e = export_slices(std::slice::from_ref(&s), &blocker, &mut SvgRasterizer { graph: &g }, &|_| true).unwrap_err();
        assert!(matches!(e, SliceError::Io(_)), "{e}");
        assert_eq!(std::fs::read_to_string(&blocker).unwrap(), "keep");
        // A directory where the output file should be: the rename fails and the folder stays.
        let out_dir = dir.join("out");
        std::fs::create_dir_all(out_dir.join("a.png")).unwrap();
        let e = export_slices(&[s], &out_dir, &mut SvgRasterizer { graph: &g }, &|_| true).unwrap_err();
        assert!(matches!(e, SliceError::Io(_)), "{e}");
        assert!(out_dir.join("a.png").is_dir());
        assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), 1, "no temp file is left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overwrites_atomically_and_dedupes_colliding_names_and_cancels() {
        let g = graph();
        let dir = temp("dupe");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), "old").unwrap();
        let o = || vec![out(SliceScale::X1, SliceFormat::Png, "")];
        let report = export_slices(&[slice("a", o()), slice("A", o())], &dir, &mut SvgRasterizer { graph: &g }, &|_| true).unwrap();
        assert_ne!(std::fs::read(dir.join("a.png")).unwrap(), b"old");
        assert!(report.files[1].path.ends_with("A-2.png"), "{:?}", report.files);
        let e = export_slices(&[slice("b", o())], &dir, &mut SvgRasterizer { graph: &g }, &|_| false).unwrap_err();
        assert!(matches!(e, SliceError::Cancelled));
        assert!(!dir.join("b.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_stems_are_safe() {
        assert_eq!(sanitize_file_stem("a/b:c"), "a_b_c");
        assert_eq!(sanitize_file_stem("  .. "), "slice");
        assert_eq!(sanitize_file_stem("con"), "_con");
        assert_eq!(sanitize_file_stem("LPT1"), "_LPT1");
    }
}
