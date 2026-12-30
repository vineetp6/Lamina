//! lamina-color: headless colour maths, open swatch books and Recolor.
//!
//! ICC profiles, rendering intents, soft-proofing and gamut warning live in [icc] and [proof].
//!
//! No internal dependencies. Colours are plain `f64` structs; `lamina-scene` types are mapped
//! to and from these by the callers (see `lamina-doc`).

pub mod contrast;
pub mod icc;
pub mod icc_builtin;
pub mod proof;
pub mod recolor;
pub mod space;
pub mod swatch;

pub use contrast::{contrast_ratio, relative_luminance, suggest_lightness};
pub use icc::{IccError, Intent, Profile, Transform};
pub use proof::{convert_working, GamutCheck, SoftProof, WorkingSpace, GAMUT_DELTA_E};
pub use recolor::{harmony_hues, recolor_palette, unique_colors, ContrastPair, Harmony, HarmonyMove};
pub use space::{
    cmyk_to_rgb, delta_e76, lab_to_rgb, oklab_to_rgb, oklch_to_rgb_in_gamut, p3_to_srgb, rgb_to_cmyk, rgb_to_lab,
    rgb_to_oklab, rgb_to_oklch, srgb_to_p3, Cmyk, Lab, Oklab, Oklch, P3, Rgb,
};
pub use swatch::{builtin_books, BookError, BookSwatch, SwatchBook, SwatchKind};
