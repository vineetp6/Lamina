//! Asset Slices (Req 56.1): named export regions with one or more raster outputs.
//!
//! A slice is document data. It covers either a node's bounds (resolved when it is exported, so
//! the slice follows the node) or a free rectangle in world space. Each output has a scale, a
//! format and a file name suffix.

use serde::{Deserialize, Serialize};

use crate::types::entity_id;
use crate::NodeId;

entity_id!(
    /// Identifies an asset slice.
    SliceId
);

/// Pixels per document unit at 1x are 72 per inch, so a custom DPI of `d` scales by `d / 72`.
pub const BASE_DPI: f64 = 72.0;
/// Largest output side in pixels. Bigger images do not fit a GPU texture or a reasonable file.
pub const MAX_OUTPUT_SIDE: u32 = 16_384;

/// What a slice covers.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SliceSource {
    /// The world-space bounds of a node.
    Node(NodeId),
    /// A free rectangle in world space.
    Rect { x: f64, y: f64, width: f64, height: f64 },
}

/// How an output is scaled.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SliceScale {
    X1,
    X2,
    X3,
    /// Custom resolution. 72 DPI is 1x.
    Dpi(f64),
    /// Exact output width in pixels. The height follows the slice's aspect ratio.
    Width(u32),
}

/// Raster format of an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SliceFormat {
    Png,
    /// `quality` is 1 to 100.
    Jpg { quality: u8 },
    /// Lossless only is available with the bundled encoder; `lossless: false` is rejected when
    /// exporting.
    WebP { lossless: bool, quality: u8 },
    Avif { quality: u8 },
}

impl SliceFormat {
    /// File extension without the dot.
    pub fn extension(&self) -> &'static str {
        match self {
            SliceFormat::Png => "png",
            SliceFormat::Jpg { .. } => "jpg",
            SliceFormat::WebP { .. } => "webp",
            SliceFormat::Avif { .. } => "avif",
        }
    }
}

/// One file a slice produces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SliceOutput {
    pub scale: SliceScale,
    pub format: SliceFormat,
    /// Appended to the slice name, for example `@2x`. May be empty.
    pub suffix: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slice {
    pub id: SliceId,
    pub name: String,
    pub source: SliceSource,
    pub outputs: Vec<SliceOutput>,
}

impl SliceScale {
    /// The scale factor for a slice of width `slice_width`. `None` when the scale is invalid.
    pub fn factor(&self, slice_width: f64) -> Option<f64> {
        let f = match self {
            SliceScale::X1 => 1.0,
            SliceScale::X2 => 2.0,
            SliceScale::X3 => 3.0,
            SliceScale::Dpi(d) => d / BASE_DPI,
            SliceScale::Width(w) => f64::from(*w) / slice_width,
        };
        (f.is_finite() && f > 0.0).then_some(f)
    }
}

/// Pixel size of an output: the slice size times the scale, rounded to whole pixels and at
/// least 1 (Req 56.1). A `Width` scale gives exactly that width. `None` for an invalid slice
/// size or scale, or when a side exceeds [`MAX_OUTPUT_SIDE`].
pub fn output_size(width: f64, height: f64, scale: SliceScale) -> Option<(u32, u32)> {
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    let f = scale.factor(width)?;
    let side = |v: f64| {
        let r = (v * f).round().max(1.0);
        (r <= f64::from(MAX_OUTPUT_SIDE)).then_some(r as u32)
    };
    let w = match scale {
        SliceScale::Width(w) => (1..=MAX_OUTPUT_SIDE).contains(&w).then_some(w)?,
        _ => side(width)?,
    };
    Some((w, side(height)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_round_to_whole_pixels() {
        assert_eq!(output_size(10.4, 20.6, SliceScale::X1), Some((10, 21)));
        assert_eq!(output_size(10.0, 5.0, SliceScale::X3), Some((30, 15)));
        assert_eq!(output_size(10.5, 3.0, SliceScale::X2), Some((21, 6)));
        assert_eq!(output_size(100.0, 50.0, SliceScale::Dpi(144.0)), Some((200, 100)));
        assert_eq!(output_size(100.0, 50.0, SliceScale::Width(64)), Some((64, 32)));
        assert_eq!(output_size(0.1, 0.1, SliceScale::X1), Some((1, 1)));
    }

    #[test]
    fn invalid_sizes_and_scales_are_rejected() {
        assert_eq!(output_size(0.0, 5.0, SliceScale::X1), None);
        assert_eq!(output_size(f64::NAN, 5.0, SliceScale::X1), None);
        assert_eq!(output_size(5.0, 5.0, SliceScale::Dpi(0.0)), None);
        assert_eq!(output_size(5.0, 5.0, SliceScale::Dpi(f64::INFINITY)), None);
        assert_eq!(output_size(5.0, 5.0, SliceScale::Width(0)), None);
        assert_eq!(output_size(5.0, 5.0, SliceScale::Width(MAX_OUTPUT_SIDE + 1)), None);
        assert_eq!(output_size(10_000.0, 5.0, SliceScale::X3), None);
    }
}
