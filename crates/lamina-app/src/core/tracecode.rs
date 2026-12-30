//! Image Trace and Code Generator bridge (Req 19, 20).
//!
//! The UI decodes the bitmap and sends RGBA pixels, so the Rust side stays independent of
//! image formats. Each apply is one history step.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::{CreateCode, SetCode, TraceImage, TraceLayerData};
use lamina_scene::kurbo::Affine;
use lamina_scene::lamina_geom::codes::{CodeKind, CodeSpec, EccLevel};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::lamina_geom::trace::{trace, TraceLayer, TracePreset};
use lamina_scene::{GeometryOp, NodeId};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TraceKindDto {
    Monochrome,
    Posterized,
    Logo,
}

/// Trace preset. `threshold` applies to Monochrome and `levels` (2 to 8) to Posterized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TracePresetDto {
    pub kind: TraceKindDto,
    pub threshold: u8,
    pub levels: u8,
}

impl From<TracePresetDto> for TracePreset {
    fn from(p: TracePresetDto) -> Self {
        match p.kind {
            TraceKindDto::Monochrome => TracePreset::Monochrome { threshold: p.threshold },
            TraceKindDto::Posterized => TracePreset::Posterized { levels: p.levels },
            TraceKindDto::Logo => TracePreset::Logo,
        }
    }
}

/// A bitmap as straight-alpha RGBA8 rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BitmapDto {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// One colour layer of the trace preview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TraceLayerDto {
    /// `#rrggbb`.
    pub color: String,
    /// SVG path data, one entry per outline, in pixel units scaled by the request.
    pub paths: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CodeKindDto {
    Qr,
    Code128,
    Ean13,
    UpcA,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum EccLevelDto {
    L,
    M,
    Q,
    H,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CodeSpecDto {
    pub kind: CodeKindDto,
    pub text: String,
    /// QR error correction level.
    pub ecc: EccLevelDto,
    pub module_size: f64,
    /// Bar height in modules, for barcodes.
    pub bar_height: f64,
    pub quiet_zone: bool,
}

impl From<CodeSpecDto> for CodeSpec {
    fn from(d: CodeSpecDto) -> Self {
        Self {
            kind: match d.kind {
                CodeKindDto::Qr => CodeKind::Qr,
                CodeKindDto::Code128 => CodeKind::Code128,
                CodeKindDto::Ean13 => CodeKind::Ean13,
                CodeKindDto::UpcA => CodeKind::UpcA,
            },
            text: d.text,
            ecc: match d.ecc {
                EccLevelDto::L => EccLevel::L,
                EccLevelDto::M => EccLevel::M,
                EccLevelDto::Q => EccLevel::Q,
                EccLevelDto::H => EccLevel::H,
            },
            module_size: d.module_size,
            bar_height: d.bar_height,
            quiet_zone: d.quiet_zone,
        }
    }
}

impl From<&CodeSpec> for CodeSpecDto {
    fn from(s: &CodeSpec) -> Self {
        Self {
            kind: match s.kind {
                CodeKind::Qr => CodeKindDto::Qr,
                CodeKind::Code128 => CodeKindDto::Code128,
                CodeKind::Ean13 => CodeKindDto::Ean13,
                CodeKind::UpcA => CodeKindDto::UpcA,
            },
            text: s.text.clone(),
            ecc: match s.ecc {
                EccLevel::L => EccLevelDto::L,
                EccLevel::M => EccLevelDto::M,
                EccLevel::Q => EccLevelDto::Q,
                EccLevel::H => EccLevelDto::H,
            },
            module_size: s.module_size,
            bar_height: s.bar_height,
            quiet_zone: s.quiet_zone,
        }
    }
}

fn run_trace(bitmap: &BitmapDto, preset: TracePresetDto) -> Result<Vec<TraceLayer>> {
    trace(bitmap.width as usize, bitmap.height as usize, &bitmap.rgba, preset.into())
        .map_err(|e| BridgeError::invalid(e.to_string()))
}

pub(super) fn finite_scale(scale: f64) -> Result<f64> {
    if scale.is_finite() && scale > 0.0 {
        Ok(scale)
    } else {
        Err(BridgeError::invalid("scale must be a positive number"))
    }
}

impl AppCore {
    pub(super) fn first_artboard(&self) -> Result<NodeId> {
        let g = &self.doc.graph;
        g.get(g.root())
            .and_then(|r| r.children.first().copied())
            .ok_or_else(|| BridgeError::invalid("the document has no artboard"))
    }

    /// Outlines for the live trace preview while a preset parameter changes (Req 19.3).
    /// The document is unchanged.
    pub fn trace_preview(&self, bitmap: &BitmapDto, preset: TracePresetDto, scale: f64) -> Result<Vec<TraceLayerDto>> {
        let scale = finite_scale(scale)?;
        let a = Affine::scale(scale);
        Ok(run_trace(bitmap, preset)?
            .into_iter()
            .map(|l| TraceLayerDto {
                color: format!("#{:02x}{:02x}{:02x}", l.color[0], l.color[1], l.color[2]),
                paths: l.paths.iter().map(|p| (a * to_bez_path(p)).to_svg()).collect(),
            })
            .collect())
    }

    /// Inserts the traced paths into the first artboard as one group at `(x, y)`. Returns the
    /// group.
    pub fn trace_apply(&mut self, bitmap: &BitmapDto, preset: TracePresetDto, x: f64, y: f64, scale: f64) -> Result<NodeIdDto> {
        let scale = finite_scale(scale)?;
        if !x.is_finite() || !y.is_finite() {
            return Err(BridgeError::invalid("position must be finite"));
        }
        let layers = run_trace(bitmap, preset)?
            .into_iter()
            .map(|l| TraceLayerData { color: l.color, paths: l.paths })
            .collect();
        let parent = self.first_artboard()?;
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let transform = Affine::translate((x, y)) * Affine::scale(scale);
        let before = self.marker();
        let result = self.doc.execute(Box::new(TraceImage::new(parent, index, "Image Trace", layers, transform)));
        self.after_edit(before);
        result?;
        // The executed command is boxed, so read the new group from the graph.
        let group = self.doc.graph.get(parent).and_then(|n| n.children.get(index).copied());
        node_id_out(group.ok_or_else(|| BridgeError::internal("trace group was not inserted"))?)
    }

    /// Adds a QR code or barcode to the first artboard with its top-left corner at `(x, y)`.
    /// Invalid input returns an error and adds nothing.
    pub fn code_create(&mut self, spec: CodeSpecDto, x: f64, y: f64) -> Result<NodeIdDto> {
        if !x.is_finite() || !y.is_finite() {
            return Err(BridgeError::invalid("position must be finite"));
        }
        let parent = self.first_artboard()?;
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let before = self.marker();
        let cmd = CreateCode::new(parent, index, spec.into()).with_transform(Affine::translate((x, y)));
        let result = self.doc.execute(Box::new(cmd));
        self.after_edit(before);
        result?;
        let id = self
            .doc
            .graph
            .get(parent)
            .and_then(|n| n.children.get(index).copied())
            .ok_or_else(|| BridgeError::internal("code was not inserted"))?;
        node_id_out(id)
    }

    /// Regenerates a Code node after an edit. Invalid input returns an error and the node
    /// keeps its previous code (Req 20.2, 20.4).
    pub fn code_update(&mut self, id: NodeIdDto, spec: CodeSpecDto) -> Result<()> {
        let before = self.marker();
        let result = self.doc.execute(Box::new(SetCode::new(node_id_in(id), spec.into())));
        self.after_edit(before);
        result.map_err(Into::into)
    }

    /// The generator settings of a Code node.
    pub fn code_get(&self, id: NodeIdDto) -> Result<CodeSpecDto> {
        match self.doc.graph.get(node_id_in(id)).map(|n| &n.geometry_op) {
            Some(GeometryOp::Code { spec }) => Ok(spec.into()),
            _ => Err(BridgeError::invalid("node is not a code")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(kind: CodeKindDto, text: &str) -> CodeSpecDto {
        CodeSpecDto { kind, text: text.into(), ecc: EccLevelDto::M, module_size: 2.0, bar_height: 30.0, quiet_zone: true }
    }

    #[test]
    fn code_create_update_and_invalid_edit_keeps_previous() {
        let mut c = AppCore::new();
        let id = c.code_create(spec(CodeKindDto::Qr, "hello"), 10.0, 20.0).unwrap();
        assert_eq!(c.code_get(id).unwrap().text, "hello");
        c.code_update(id, spec(CodeKindDto::Qr, "world")).unwrap();
        let before = c.doc.graph.get(node_id_in(id)).unwrap().clone();
        assert!(c.code_update(id, spec(CodeKindDto::Ean13, "nope")).is_err());
        assert_eq!(c.doc.graph.get(node_id_in(id)).unwrap(), &before);
        assert_eq!(c.code_get(id).unwrap().text, "world");
        assert_eq!(before.transform.translation(), lamina_scene::kurbo::Vec2::new(10.0, 20.0));
    }

    #[test]
    fn trace_previews_and_applies() {
        let mut c = AppCore::new();
        let mut rgba = vec![255u8; 12 * 12 * 4];
        for y in 3..9 {
            for x in 3..9 {
                rgba[(y * 12 + x) * 4..][..3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let bmp = BitmapDto { width: 12, height: 12, rgba };
        let preset = TracePresetDto { kind: TraceKindDto::Monochrome, threshold: 128, levels: 4 };
        let layers = c.trace_preview(&bmp, preset, 2.0).unwrap();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].color, "#000000");
        let group = c.trace_apply(&bmp, preset, 5.0, 5.0, 2.0).unwrap();
        assert_eq!(c.doc.graph.get(node_id_in(group)).unwrap().children.len(), 1);
        assert!(c.trace_preview(&bmp, preset, 0.0).is_err());
        let bad = BitmapDto { width: 3, height: 3, rgba: vec![0; 5] };
        assert!(c.trace_apply(&bad, preset, 0.0, 0.0, 1.0).is_err());
    }
}
