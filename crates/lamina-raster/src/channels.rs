//! Channels (Req 25): RGB and CMYK channel extraction, channel visibility for the viewport, and
//! alpha channels that store a selection and give it back exactly.

use crate::mask::Mask;
use crate::tiled::{RasterError, RasterImage};

/// A channel of a raster image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Red,
    Green,
    Blue,
    Alpha,
    Cyan,
    Magenta,
    Yellow,
    Black,
}

impl Channel {
    pub const RGB: [Channel; 3] = [Channel::Red, Channel::Green, Channel::Blue];
    pub const CMYK: [Channel; 4] = [Channel::Cyan, Channel::Magenta, Channel::Yellow, Channel::Black];
}

/// Naive RGB to CMYK, each `0..=255`: `K = 255 - max`, the rest scaled by what K leaves.
pub fn rgb_to_cmyk(r: u8, g: u8, b: u8) -> [u8; 4] {
    let k = 255 - r.max(g).max(b);
    if k == 255 {
        return [0, 0, 0, 255];
    }
    let d = 255.0 - f32::from(k);
    let c = |v: u8| ((255.0 - f32::from(v) - f32::from(k)) / d * 255.0).round().clamp(0.0, 255.0) as u8;
    [c(r), c(g), c(b), k]
}

/// One channel of `img` as a grayscale mask of the same size. CMYK channels are derived from
/// the RGB values with [`rgb_to_cmyk`].
pub fn extract_channel(img: &RasterImage, ch: Channel) -> Mask {
    let bytes: Vec<u8> = img
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| match ch {
            Channel::Red => p[0],
            Channel::Green => p[1],
            Channel::Blue => p[2],
            Channel::Alpha => p[3],
            Channel::Cyan => rgb_to_cmyk(p[0], p[1], p[2])[0],
            Channel::Magenta => rgb_to_cmyk(p[0], p[1], p[2])[1],
            Channel::Yellow => rgb_to_cmyk(p[0], p[1], p[2])[2],
            Channel::Black => rgb_to_cmyk(p[0], p[1], p[2])[3],
        })
        .collect();
    // Sizes come from a valid image, so the lengths always agree.
    Mask::from_bytes(img.width(), img.height(), &bytes).expect("image sizes are non-zero")
}

/// Which of the red, green and blue channels the viewport shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelVisibility {
    pub red: bool,
    pub green: bool,
    pub blue: bool,
}

impl Default for ChannelVisibility {
    fn default() -> Self {
        Self { red: true, green: true, blue: true }
    }
}

/// The image as the viewport shows it: hidden colour channels read as zero, alpha is kept.
pub fn channel_view(img: &RasterImage, vis: ChannelVisibility) -> Result<RasterImage, RasterError> {
    let mut out = img.rgba().to_vec();
    for p in out.as_chunks_mut::<4>().0.iter_mut() {
        if !vis.red {
            p[0] = 0;
        }
        if !vis.green {
            p[1] = 0;
        }
        if !vis.blue {
            p[2] = 0;
        }
    }
    RasterImage::from_rgba(img.width(), img.height(), out)
}

/// A named selection stored in the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlphaChannel {
    pub name: String,
    pub mask: Mask,
}

/// Stores a selection (an 8-bit mask) as an alpha channel (Req 25.2).
pub fn save_selection(name: impl Into<String>, selection: &Mask) -> AlphaChannel {
    AlphaChannel { name: name.into(), mask: selection.clone() }
}

/// The selection an alpha channel holds, identical to the one saved (Req 25.3).
pub fn load_selection(ch: &AlphaChannel) -> Mask {
    ch.mask.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img() -> RasterImage {
        RasterImage::from_rgba(2, 1, vec![255, 128, 0, 200, 0, 0, 0, 255]).unwrap()
    }

    #[test]
    fn extracts_rgb_alpha_and_cmyk() {
        let i = img();
        assert_eq!(extract_channel(&i, Channel::Green).to_bytes(), vec![128, 0]);
        assert_eq!(extract_channel(&i, Channel::Alpha).to_bytes(), vec![200, 255]);
        assert_eq!(rgb_to_cmyk(255, 128, 0), [0, 127, 255, 0]);
        assert_eq!(extract_channel(&i, Channel::Black).to_bytes(), vec![0, 255]);
        assert_eq!(rgb_to_cmyk(255, 255, 255), [0, 0, 0, 0]);
    }

    #[test]
    fn hidden_channels_read_as_zero_and_alpha_is_kept() {
        let v = channel_view(&img(), ChannelVisibility { red: false, green: true, blue: true }).unwrap();
        assert_eq!(v.pixel(0, 0), [0, 128, 0, 200]);
        assert_eq!(channel_view(&img(), ChannelVisibility::default()).unwrap(), img());
    }

    #[test]
    fn a_saved_selection_loads_back_exactly_even_through_a_blob() {
        let mut sel = Mask::new(300, 40, 0).unwrap();
        sel.paint_dab(150.0, 20.0, 12.0, 0.4, 255, 0.9);
        let ch = save_selection("Sky", &sel);
        let reread = AlphaChannel { name: ch.name.clone(), mask: Mask::decode(&ch.mask.encode()).unwrap() };
        assert_eq!(load_selection(&reread), sel);
    }
}
