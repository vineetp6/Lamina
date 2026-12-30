//! Adjustment Layer bridge (Req 27).
//!
//! The UI edits parameters through [`AdjustmentDto`]. A Color Lookup adjustment carries its
//! 3D LUT only inside the document: the DTO reports the title and size, and the table is set
//! by importing a `.cube` file. Each edit is one history step.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::adjustment_cmd::{CreateAdjustment, SetAdjustmentParams};
use lamina_raster::cube::parse_cube;
use lamina_scene::{AdjustmentKind, ColorRange, GradientStop, NodeId, NodeKind, SelectiveRange};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest `.cube` file read from disk (a 65 point LUT is about 5 MB of text).
const MAX_CUBE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ColorRangeDto {
    Reds,
    Yellows,
    Greens,
    Cyans,
    Blues,
    Magentas,
}

impl From<ColorRangeDto> for ColorRange {
    fn from(r: ColorRangeDto) -> Self {
        match r {
            ColorRangeDto::Reds => ColorRange::Reds,
            ColorRangeDto::Yellows => ColorRange::Yellows,
            ColorRangeDto::Greens => ColorRange::Greens,
            ColorRangeDto::Cyans => ColorRange::Cyans,
            ColorRangeDto::Blues => ColorRange::Blues,
            ColorRangeDto::Magentas => ColorRange::Magentas,
        }
    }
}

impl From<ColorRange> for ColorRangeDto {
    fn from(r: ColorRange) -> Self {
        match r {
            ColorRange::Reds => ColorRangeDto::Reds,
            ColorRange::Yellows => ColorRangeDto::Yellows,
            ColorRange::Greens => ColorRangeDto::Greens,
            ColorRange::Cyans => ColorRangeDto::Cyans,
            ColorRange::Blues => ColorRangeDto::Blues,
            ColorRange::Magentas => ColorRangeDto::Magentas,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SelectiveRangeDto {
    pub range: ColorRangeDto,
    pub cyan: f32,
    pub magenta: f32,
    pub yellow: f32,
    pub black: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GradientStopDto {
    pub pos: f32,
    /// Straight RGBA, four values in `0..=1`.
    pub color: Vec<f32>,
}

/// Adjustment parameters as the UI sees them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum AdjustmentDto {
    BrightnessContrast { brightness: f32, contrast: f32 },
    Curves { rgb: Vec<(f32, f32)>, red: Vec<(f32, f32)>, green: Vec<(f32, f32)>, blue: Vec<(f32, f32)> },
    Levels { black: f32, white: f32, gamma: f32, out_black: f32, out_white: f32 },
    HueSaturation { hue: f32, saturation: f32, lightness: f32 },
    SelectiveColor { ranges: Vec<SelectiveRangeDto> },
    Exposure { exposure: f32, offset: f32, gamma: f32 },
    /// Six weights: reds, yellows, greens, cyans, blues, magentas.
    BlackAndWhite { weights: Vec<f32> },
    /// Read only: the table comes from a `.cube` import.
    ColorLookup { title: Option<String>, size: u32 },
    GradientMap { stops: Vec<GradientStopDto> },
    Invert,
}

impl From<&AdjustmentKind> for AdjustmentDto {
    fn from(k: &AdjustmentKind) -> Self {
        match k {
            AdjustmentKind::BrightnessContrast { brightness, contrast } => {
                Self::BrightnessContrast { brightness: *brightness, contrast: *contrast }
            }
            AdjustmentKind::Curves { rgb, red, green, blue } => {
                Self::Curves { rgb: rgb.clone(), red: red.clone(), green: green.clone(), blue: blue.clone() }
            }
            AdjustmentKind::Levels { black, white, gamma, out_black, out_white } => Self::Levels {
                black: *black,
                white: *white,
                gamma: *gamma,
                out_black: *out_black,
                out_white: *out_white,
            },
            AdjustmentKind::HueSaturation { hue, saturation, lightness } => {
                Self::HueSaturation { hue: *hue, saturation: *saturation, lightness: *lightness }
            }
            AdjustmentKind::SelectiveColor { ranges } => Self::SelectiveColor {
                ranges: ranges
                    .iter()
                    .map(|r| SelectiveRangeDto {
                        range: r.range.into(),
                        cyan: r.cyan,
                        magenta: r.magenta,
                        yellow: r.yellow,
                        black: r.black,
                    })
                    .collect(),
            },
            AdjustmentKind::Exposure { exposure, offset, gamma } => {
                Self::Exposure { exposure: *exposure, offset: *offset, gamma: *gamma }
            }
            AdjustmentKind::BlackAndWhite { weights } => Self::BlackAndWhite { weights: weights.to_vec() },
            AdjustmentKind::ColorLookup { lut } => Self::ColorLookup { title: lut.title.clone(), size: lut.size },
            AdjustmentKind::GradientMap { stops } => Self::GradientMap {
                stops: stops.iter().map(|s| GradientStopDto { pos: s.pos, color: s.color.to_vec() }).collect(),
            },
            AdjustmentKind::Invert => Self::Invert,
        }
    }
}

impl AdjustmentDto {
    /// Converts to scene parameters. `current` supplies the LUT for Color Lookup.
    fn into_kind(self, current: Option<&AdjustmentKind>) -> Result<AdjustmentKind> {
        Ok(match self {
            Self::BrightnessContrast { brightness, contrast } => AdjustmentKind::BrightnessContrast { brightness, contrast },
            Self::Curves { rgb, red, green, blue } => AdjustmentKind::Curves { rgb, red, green, blue },
            Self::Levels { black, white, gamma, out_black, out_white } => {
                AdjustmentKind::Levels { black, white, gamma, out_black, out_white }
            }
            Self::HueSaturation { hue, saturation, lightness } => AdjustmentKind::HueSaturation { hue, saturation, lightness },
            Self::SelectiveColor { ranges } => AdjustmentKind::SelectiveColor {
                ranges: ranges
                    .into_iter()
                    .map(|r| SelectiveRange {
                        range: r.range.into(),
                        cyan: r.cyan,
                        magenta: r.magenta,
                        yellow: r.yellow,
                        black: r.black,
                    })
                    .collect(),
            },
            Self::Exposure { exposure, offset, gamma } => AdjustmentKind::Exposure { exposure, offset, gamma },
            Self::BlackAndWhite { weights } => {
                let weights: [f32; 6] =
                    weights.try_into().map_err(|_| BridgeError::invalid("black and white needs six weights"))?;
                AdjustmentKind::BlackAndWhite { weights }
            }
            Self::ColorLookup { .. } => match current {
                Some(k @ AdjustmentKind::ColorLookup { .. }) => k.clone(),
                _ => return Err(BridgeError::invalid("import a .cube file to create a color lookup")),
            },
            Self::GradientMap { stops } => {
                let mut out = Vec::with_capacity(stops.len());
                for s in stops {
                    let color: [f32; 4] =
                        s.color.try_into().map_err(|_| BridgeError::invalid("a gradient stop colour needs four values"))?;
                    out.push(GradientStop { pos: s.pos, color });
                }
                AdjustmentKind::GradientMap { stops: out }
            }
            Self::Invert => AdjustmentKind::Invert,
        })
    }
}

fn read_cube(path: &str) -> Result<lamina_scene::Lut3d> {
    let p = std::path::Path::new(path);
    let io = |e: std::io::Error| BridgeError::new(ErrorCode::File, format!("could not read {}: {e}", p.display()));
    if std::fs::metadata(p).map_err(io)?.len() > MAX_CUBE_BYTES {
        return Err(BridgeError::new(ErrorCode::File, ".cube file is larger than 16 MB"));
    }
    let bytes = std::fs::read(p).map_err(io)?;
    let text = String::from_utf8(bytes).map_err(|_| BridgeError::new(ErrorCode::File, ".cube file is not valid UTF-8"))?;
    parse_cube(&text).map_err(|e| BridgeError::new(ErrorCode::File, e.to_string()))
}

impl AppCore {
    fn adjustment_kind_of(&self, id: NodeId) -> Result<&AdjustmentKind> {
        match self.doc.graph.get(id).map(|n| &n.kind) {
            Some(NodeKind::Adjustment { kind }) => Ok(kind),
            Some(_) => Err(BridgeError::invalid("node is not an adjustment")),
            None => Err(BridgeError::invalid("node does not exist")),
        }
    }

    /// Neutral parameters for an adjustment type name (`curves`, `levels`, ...).
    pub fn adjustment_default(&self, name: &str) -> Result<AdjustmentDto> {
        AdjustmentKind::default_for(name)
            .map(|k| AdjustmentDto::from(&k))
            .ok_or_else(|| BridgeError::invalid(format!("unknown adjustment '{name}'")))
    }

    fn insert_adjustment(&mut self, name: &str, kind: AdjustmentKind) -> Result<NodeIdDto> {
        let g = &self.doc.graph;
        let parent = g
            .get(g.root())
            .and_then(|r| r.children.first().copied())
            .ok_or_else(|| BridgeError::invalid("the document has no artboard"))?;
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let before = self.marker();
        let result = self.doc.execute(Box::new(CreateAdjustment::new(parent, index, name, kind)));
        self.after_edit(before);
        result?;
        let id = self
            .doc
            .graph
            .get(parent)
            .and_then(|n| n.children.get(index).copied())
            .ok_or_else(|| BridgeError::internal("adjustment was not inserted"))?;
        node_id_out(id)
    }

    /// Adds an adjustment on top of the first artboard. Color Lookup cannot be created here;
    /// use [`adjustment_import_cube`](Self::adjustment_import_cube).
    pub fn adjustment_create(&mut self, name: &str, params: AdjustmentDto) -> Result<NodeIdDto> {
        let kind = params.into_kind(None)?;
        self.insert_adjustment(name, kind)
    }

    pub fn adjustment_get(&self, id: NodeIdDto) -> Result<AdjustmentDto> {
        Ok(self.adjustment_kind_of(node_id_in(id))?.into())
    }

    /// Replaces the parameters of an adjustment. Invalid values return an error and change
    /// nothing.
    pub fn adjustment_set(&mut self, id: NodeIdDto, params: AdjustmentDto) -> Result<()> {
        let id = node_id_in(id);
        let kind = params.into_kind(Some(self.adjustment_kind_of(id)?))?;
        let before = self.marker();
        let result = self.doc.execute(Box::new(SetAdjustmentParams::new(id, kind)));
        self.after_edit(before);
        result.map_err(Into::into)
    }

    /// Reads a `.cube` file. With `target` the LUT replaces that Color Lookup's table, without
    /// it a new Color Lookup is added. A malformed file is rejected with its line number and
    /// the document is unchanged (Req 27.4).
    pub fn adjustment_import_cube(&mut self, path: &str, target: Option<NodeIdDto>) -> Result<NodeIdDto> {
        let lut = read_cube(path)?;
        let kind = AdjustmentKind::ColorLookup { lut: lut.clone() };
        match target {
            Some(t) => {
                if !matches!(self.adjustment_kind_of(node_id_in(t))?, AdjustmentKind::ColorLookup { .. }) {
                    return Err(BridgeError::invalid("node is not a color lookup"));
                }
                let before = self.marker();
                let result = self.doc.execute(Box::new(SetAdjustmentParams::new(node_id_in(t), kind)));
                self.after_edit(before);
                result?;
                Ok(t)
            }
            None => {
                let name = lut.title.clone().unwrap_or_else(|| "Color Lookup".into());
                self.insert_adjustment(&name, kind)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_set_and_undo() {
        let mut c = AppCore::new();
        let params = c.adjustment_default("exposure").unwrap();
        let id = c.adjustment_create("Exposure", params).unwrap();
        c.adjustment_set(id, AdjustmentDto::Exposure { exposure: 1.0, offset: 0.0, gamma: 1.0 }).unwrap();
        assert!(c.adjustment_set(id, AdjustmentDto::Exposure { exposure: 50.0, offset: 0.0, gamma: 1.0 }).is_err());
        match c.adjustment_get(id).unwrap() {
            AdjustmentDto::Exposure { exposure, .. } => assert_eq!(exposure, 1.0),
            other => panic!("{other:?}"),
        }
        assert!(c.adjustment_create("x", AdjustmentDto::ColorLookup { title: None, size: 2 }).is_err());
    }

    #[test]
    fn malformed_cube_is_rejected_with_line() {
        let dir = std::env::temp_dir().join(format!("lamina-cube-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.cube");
        std::fs::write(&bad, "LUT_3D_SIZE 2\n0 0 0\n1 x 0\n").unwrap();
        let mut c = AppCore::new();
        let err = c.adjustment_import_cube(&bad.to_string_lossy(), None).unwrap_err();
        assert!(err.message.contains("line 3"), "{}", err.message);

        let good = dir.join("good.cube");
        let mut s = String::from("TITLE \"T\"\nLUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    s += &format!("{r} {g} {b}\n");
                }
            }
        }
        std::fs::write(&good, s).unwrap();
        let id = c.adjustment_import_cube(&good.to_string_lossy(), None).unwrap();
        assert_eq!(c.adjustment_get(id).unwrap(), AdjustmentDto::ColorLookup { title: Some("T".into()), size: 2 });
        std::fs::remove_dir_all(&dir).ok();
    }
}
