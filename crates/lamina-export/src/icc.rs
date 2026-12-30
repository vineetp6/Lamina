//! ICC profiles written by this crate.
//!
//! The profiles are generated in `lamina_color::icc_builtin`, the one shared source, so that
//! the OutputIntent embedded in a PDF and the profile used for conversion are the same bytes.
//! This module re-exports them under their original names.

pub use lamina_color::icc_builtin::{generic_cmyk_profile, inspect, srgb_profile, IccInfo};
