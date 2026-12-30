//! PNG, JPEG and WebP import (Requirement 23.4). Decoding uses the `image` crate with only
//! those three codecs enabled.

use crate::tiled::RasterImage;
use image::{ImageFormat, ImageReader, Limits};
use std::fmt;
use std::io::Cursor;

/// Largest accepted width or height in pixels.
pub const MAX_DIMENSION: u32 = 32_768;
/// Decoder allocation cap in bytes.
const MAX_ALLOC: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// The bytes are not a PNG, JPEG or WebP image.
    UnsupportedFormat,
    /// The decoder failed (corrupt data, over a limit).
    Decode(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat => write!(f, "unsupported image format; use PNG, JPEG or WebP"),
            Self::Decode(e) => write!(f, "could not decode the image: {e}"),
        }
    }
}

impl std::error::Error for ImportError {}

/// MIME type of the source file bytes, used as the codec label of the stored original.
pub fn source_mime(bytes: &[u8]) -> &'static str {
    match image::guess_format(bytes) {
        Ok(ImageFormat::Png) => "image/png",
        Ok(ImageFormat::Jpeg) => "image/jpeg",
        Ok(ImageFormat::WebP) => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Decodes PNG, JPEG or WebP bytes to straight-alpha RGBA8.
pub fn decode_image(bytes: &[u8]) -> Result<RasterImage, ImportError> {
    let mut reader =
        ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| ImportError::Decode(e.to_string()))?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)) {
        return Err(ImportError::UnsupportedFormat);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let rgba = reader.decode().map_err(|e| ImportError::Decode(e.to_string()))?.into_rgba8();
    let (w, h) = rgba.dimensions();
    RasterImage::from_rgba(w, h, rgba.into_raw()).map_err(|e| ImportError::Decode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs, ExtendedColorType, ImageEncoder};

    fn sample(w: u32, h: u32) -> Vec<u8> {
        (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 13) as u8 * 19, 7, 255]).collect()
    }

    #[test]
    fn png_round_trips_exactly() {
        let px = sample(5, 3);
        let mut out = Vec::new();
        codecs::png::PngEncoder::new(&mut out).write_image(&px, 5, 3, ExtendedColorType::Rgba8).unwrap();
        let img = decode_image(&out).unwrap();
        assert_eq!((img.width(), img.height()), (5, 3));
        assert_eq!(img.rgba(), &px[..]);
    }

    #[test]
    fn jpeg_and_webp_decode() {
        let rgb: Vec<u8> = sample(8, 8).chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mut jpg = Vec::new();
        codecs::jpeg::JpegEncoder::new(&mut jpg).write_image(&rgb, 8, 8, ExtendedColorType::Rgb8).unwrap();
        let img = decode_image(&jpg).unwrap();
        assert_eq!((img.width(), img.height()), (8, 8));
        assert_eq!(img.pixel(0, 0)[3], 255);

        let mut webp = Vec::new();
        codecs::webp::WebPEncoder::new_lossless(&mut webp).write_image(&sample(4, 4), 4, 4, ExtendedColorType::Rgba8).unwrap();
        let img = decode_image(&webp).unwrap();
        assert_eq!(img.rgba(), &sample(4, 4)[..]);
    }

    #[test]
    fn garbage_is_rejected() {
        assert_eq!(decode_image(b"not an image"), Err(ImportError::UnsupportedFormat));
        let mut png = Vec::new();
        codecs::png::PngEncoder::new(&mut png).write_image(&sample(4, 4), 4, 4, ExtendedColorType::Rgba8).unwrap();
        png.truncate(png.len() / 2);
        assert!(matches!(decode_image(&png), Err(ImportError::Decode(_))));
    }
}
