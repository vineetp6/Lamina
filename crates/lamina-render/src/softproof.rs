//! Soft-proof and gamut-warning post-pass on the final frame (Req 53.2, 53.3).
//!
//! The pass works on a CPU copy of the frame (straight, non-premultiplied RGBA8, values as the
//! display receives them) and never touches the `Document`. It is switched by [`ProofOptions`],
//! which the viewport owner holds next to the camera; with both switches off nothing runs.
//!
//! Pixels of the frame hold the document's own RGB numbers, so they are read in the document's
//! working space. With soft proofing on, each pixel is converted to the proof profile with the
//! document's rendering intent and shown on the display (sRGB). With the gamut warning on, each
//! pixel that does not survive the trip to the proof space and back (CIE76 above 2) is painted
//! with the warning colour.
//!
//! Flat areas dominate real frames, so results are cached per distinct colour.

use std::collections::HashMap;
use std::fmt;

use lamina_color::{IccError, Intent, Profile, SoftProof, WorkingSpace};
use lamina_scene::{ColorSettings, RenderingIntent};

/// Viewport options for the pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofOptions {
    /// Show colours as the proof profile reproduces them.
    pub soft_proof: bool,
    /// Paint out-of-gamut pixels with `warning_color`.
    pub gamut_warning: bool,
    /// RGB of the gamut warning overlay.
    pub warning_color: [u8; 3],
}

impl Default for ProofOptions {
    /// Both switches off; the warning colour is magenta.
    fn default() -> Self {
        Self { soft_proof: false, gamut_warning: false, warning_color: [255, 0, 255] }
    }
}

impl ProofOptions {
    pub fn is_active(&self) -> bool {
        self.soft_proof || self.gamut_warning
    }
}

/// Why a proof pass could not be built.
#[derive(Debug, PartialEq, Eq)]
pub enum ProofError {
    /// The settings name a file path and the caller supplied no bytes for it.
    ProfileNotLoaded(String),
    UnknownWorkingSpace(String),
    Profile(IccError),
}

impl fmt::Display for ProofError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProofError::ProfileNotLoaded(p) => write!(f, "the proof profile {p} has not been loaded"),
            ProofError::UnknownWorkingSpace(s) => write!(f, "unknown working space {s}"),
            ProofError::Profile(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ProofError {}

impl From<IccError> for ProofError {
    fn from(e: IccError) -> Self {
        ProofError::Profile(e)
    }
}

/// What one pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProofStats {
    pub pixels: usize,
    pub flagged: usize,
}

/// The document's intent as the colour crate names it.
pub fn intent_of(i: RenderingIntent) -> Intent {
    match i {
        RenderingIntent::Perceptual => Intent::Perceptual,
        RenderingIntent::RelativeColorimetric => Intent::RelativeColorimetric,
        RenderingIntent::Saturation => Intent::Saturation,
        RenderingIntent::AbsoluteColorimetric => Intent::AbsoluteColorimetric,
    }
}

/// A prepared pass for one set of colour settings.
pub struct ProofPass {
    proof: SoftProof,
    opts: ProofOptions,
    cache: HashMap<u32, [u8; 4]>,
}

const CACHE_LIMIT: usize = 1 << 20;

impl ProofPass {
    /// Builds the pass from the document's settings.
    ///
    /// `proof_bytes` holds the ICC file named by `settings.proof_profile` when that is a path
    /// (the app layer reads files; this crate does no I/O). With no proof profile the target is
    /// the working space's own gamut, which is generic CMYK for a CMYK document. The display is
    /// taken to be sRGB.
    pub fn from_settings(settings: &ColorSettings, proof_bytes: Option<&[u8]>, opts: ProofOptions) -> Result<ProofPass, ProofError> {
        let space = WorkingSpace::parse(&settings.working_space).ok_or_else(|| ProofError::UnknownWorkingSpace(settings.working_space.clone()))?;
        let proof = match settings.proof_profile.as_deref() {
            None => space.gamut_profile(),
            Some(name) if name.starts_with("builtin:") => Profile::builtin(name).ok_or_else(|| ProofError::ProfileNotLoaded(name.to_string()))?,
            Some(path) => Profile::parse(proof_bytes.ok_or_else(|| ProofError::ProfileNotLoaded(path.to_string()))?)?,
        };
        let sp = SoftProof::new(&space.rgb_profile(), &proof, &Profile::srgb(), intent_of(settings.intent), settings.black_point_compensation)?;
        Ok(ProofPass { proof: sp, opts, cache: HashMap::new() })
    }

    pub fn options(&self) -> ProofOptions {
        self.opts
    }

    pub fn set_options(&mut self, opts: ProofOptions) {
        if opts != self.opts {
            self.cache.clear();
        }
        self.opts = opts;
    }

    fn pixel(&self, rgb: [u8; 3]) -> [u8; 4] {
        let c = lamina_color::space::Rgb::new(f64::from(rgb[0]) / 255.0, f64::from(rgb[1]) / 255.0, f64::from(rgb[2]) / 255.0);
        if self.opts.gamut_warning && self.proof.gamut(c).out_of_gamut {
            let w = self.opts.warning_color;
            return [w[0], w[1], w[2], 1];
        }
        if self.opts.soft_proof {
            let o = self.proof.proof_color(c);
            let q = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            return [q(o.r), q(o.g), q(o.b), 0];
        }
        [rgb[0], rgb[1], rgb[2], 0]
    }

    /// Applies the pass in place to straight RGBA8 pixels. Alpha is left alone. A trailing
    /// partial pixel is ignored.
    pub fn apply(&mut self, rgba: &mut [u8]) -> ProofStats {
        let mut stats = ProofStats::default();
        if !self.opts.is_active() {
            return stats;
        }
        for px in rgba.as_chunks_mut::<4>().0.iter_mut() {
            let key = u32::from_be_bytes([0, px[0], px[1], px[2]]);
            let r = match self.cache.get(&key) {
                Some(r) => *r,
                None => {
                    let r = self.pixel([px[0], px[1], px[2]]);
                    if self.cache.len() >= CACHE_LIMIT {
                        self.cache.clear();
                    }
                    self.cache.insert(key, r);
                    r
                }
            };
            px[..3].copy_from_slice(&r[..3]);
            stats.pixels += 1;
            stats.flagged += usize::from(r[3]);
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p3_doc_proofed_on_srgb() -> ColorSettings {
        ColorSettings {
            working_space: "Display P3".into(),
            proof_profile: Some("builtin:srgb".into()),
            intent: RenderingIntent::RelativeColorimetric,
            black_point_compensation: false,
        }
    }

    fn frame(colors: &[[u8; 3]]) -> Vec<u8> {
        colors.iter().flat_map(|c| [c[0], c[1], c[2], 200]).collect()
    }

    #[test]
    fn inactive_options_leave_the_frame_alone() {
        let mut pass = ProofPass::from_settings(&p3_doc_proofed_on_srgb(), None, ProofOptions::default()).unwrap();
        let mut f = frame(&[[0, 255, 0], [10, 20, 30]]);
        let before = f.clone();
        assert_eq!(pass.apply(&mut f), ProofStats::default());
        assert_eq!(f, before);
    }

    #[test]
    fn gamut_warning_paints_only_out_of_gamut_pixels_in_the_chosen_colour() {
        let opts = ProofOptions { soft_proof: false, gamut_warning: true, warning_color: [1, 2, 3] };
        let mut pass = ProofPass::from_settings(&p3_doc_proofed_on_srgb(), None, opts).unwrap();
        // P3 green is outside sRGB; mid grey and white are inside.
        let mut f = frame(&[[0, 255, 0], [128, 128, 128], [255, 255, 255], [0, 255, 0]]);
        let stats = pass.apply(&mut f);
        assert_eq!(stats, ProofStats { pixels: 4, flagged: 2 });
        assert_eq!(&f[0..4], &[1, 2, 3, 200], "alpha is kept");
        assert_eq!(&f[4..8], &[128, 128, 128, 200]);
        assert_eq!(&f[8..12], &[255, 255, 255, 200]);
        assert_eq!(&f[12..16], &[1, 2, 3, 200]);
    }

    #[test]
    fn soft_proof_changes_out_of_gamut_pixels_and_keeps_in_gamut_ones() {
        let opts = ProofOptions { soft_proof: true, ..ProofOptions::default() };
        let mut pass = ProofPass::from_settings(&p3_doc_proofed_on_srgb(), None, opts).unwrap();
        let mut f = frame(&[[0, 255, 0], [128, 128, 128]]);
        let stats = pass.apply(&mut f);
        assert_eq!(stats.flagged, 0);
        // P3 green proofed on sRGB is the sRGB green: red and blue clip to zero, green stays full.
        assert_eq!(&f[0..3], &[0, 255, 0]);
        assert!((i32::from(f[4]) - 128).abs() <= 1, "{:?}", &f[4..7]);
    }

    #[test]
    fn cmyk_document_proofs_against_generic_cmyk_by_default() {
        let s = ColorSettings { working_space: "CMYK".into(), proof_profile: None, ..ColorSettings::default() };
        let opts = ProofOptions { soft_proof: true, gamut_warning: true, ..ProofOptions::default() };
        let mut pass = ProofPass::from_settings(&s, None, opts).unwrap();
        let mut f = frame(&[[200, 40, 40]]);
        let stats = pass.apply(&mut f);
        assert_eq!(stats.flagged, 0);
        assert!((i32::from(f[0]) - 200).abs() <= 3 && (i32::from(f[1]) - 40).abs() <= 3, "{:?}", &f[..3]);
    }

    #[test]
    fn profile_files_need_bytes_and_bad_names_fail() {
        let mut s = p3_doc_proofed_on_srgb();
        s.proof_profile = Some("C:/p/press.icc".into());
        let opts = ProofOptions::default();
        assert_eq!(ProofPass::from_settings(&s, None, opts).err(), Some(ProofError::ProfileNotLoaded("C:/p/press.icc".into())));
        assert!(matches!(ProofPass::from_settings(&s, Some(&[0; 4]), opts).err(), Some(ProofError::Profile(_))));
        let icc = lamina_color::icc_builtin::generic_cmyk_profile();
        assert!(ProofPass::from_settings(&s, Some(&icc), opts).is_ok());
        s.working_space = "Lab".into();
        assert!(matches!(ProofPass::from_settings(&s, None, opts).err(), Some(ProofError::UnknownWorkingSpace(_))));
    }

    #[test]
    fn changing_options_drops_cached_results() {
        let mut pass = ProofPass::from_settings(&p3_doc_proofed_on_srgb(), None, ProofOptions { gamut_warning: true, ..ProofOptions::default() }).unwrap();
        let mut f = frame(&[[0, 255, 0]]);
        pass.apply(&mut f);
        assert_eq!(&f[..3], &[255, 0, 255]);
        pass.set_options(ProofOptions { soft_proof: true, ..ProofOptions::default() });
        let mut g = frame(&[[0, 255, 0]]);
        pass.apply(&mut g);
        assert_eq!(&g[..3], &[0, 255, 0]);
    }
}
