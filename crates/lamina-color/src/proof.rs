//! Working spaces, conversion between them, soft-proofing and gamut warning (Req 53).

use crate::icc::{lab_to_xyz_d50, xyz_to_lab_d50, IccError, Intent, Profile, Transform};
use crate::space::{delta_e76, Cmyk, Rgb};

/// CIE76 difference above which a colour is flagged as out of gamut.
pub const GAMUT_DELTA_E: f64 = 2.0;

/// The colour spaces a document can work in (Req 53.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkingSpace {
    Srgb,
    DisplayP3,
    /// Generic CMYK. Stored colours are still RGB triplets (sRGB); the space sets the gamut
    /// that proofing targets by default.
    Cmyk,
}

impl WorkingSpace {
    /// Parses the name stored in `ColorSettings::working_space`.
    pub fn parse(name: &str) -> Option<WorkingSpace> {
        match name.trim().to_ascii_lowercase().as_str() {
            "srgb" => Some(WorkingSpace::Srgb),
            "display p3" | "display-p3" | "p3" => Some(WorkingSpace::DisplayP3),
            "cmyk" | "generic cmyk" => Some(WorkingSpace::Cmyk),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            WorkingSpace::Srgb => "sRGB",
            WorkingSpace::DisplayP3 => "Display P3",
            WorkingSpace::Cmyk => "CMYK",
        }
    }

    /// The RGB profile that gives meaning to stored RGB values.
    pub fn rgb_profile(self) -> Profile {
        match self {
            WorkingSpace::DisplayP3 => Profile::display_p3(),
            WorkingSpace::Srgb | WorkingSpace::Cmyk => Profile::srgb(),
        }
    }

    /// The profile that describes the space's own gamut.
    pub fn gamut_profile(self) -> Profile {
        match self {
            WorkingSpace::Cmyk => Profile::generic_cmyk(),
            other => other.rgb_profile(),
        }
    }
}

/// Converts an RGB colour between working spaces with an intent. A CMYK target returns the
/// colour as it reproduces in generic CMYK, expressed in sRGB.
pub fn convert_working(c: Rgb, from: WorkingSpace, to: WorkingSpace, intent: Intent, bpc: bool) -> Rgb {
    let (src, dst) = (from.rgb_profile(), to.rgb_profile());
    let Ok(t) = Transform::new(&src, &dst, intent, bpc) else { return c };
    let out = t.convert_rgb(c);
    if to != WorkingSpace::Cmyk {
        return out;
    }
    let Ok(to_cmyk) = Transform::new(&dst, &Profile::generic_cmyk(), intent, bpc) else { return out };
    let Ok(back) = Transform::new(&Profile::generic_cmyk(), &dst, intent, bpc) else { return out };
    let k = to_cmyk.convert([out.r, out.g, out.b, 0.0]);
    let r = back.convert(k);
    Rgb::new(r[0], r[1], r[2])
}

/// Converts an RGB colour of `rgb` to device CMYK of `cmyk` with an intent.
pub fn rgb_to_cmyk_with_profile(c: Rgb, rgb: &Profile, cmyk: &Profile, intent: Intent, bpc: bool) -> Result<Cmyk, IccError> {
    let t = Transform::new(rgb, cmyk, intent, bpc)?;
    let o = t.convert([c.r, c.g, c.b, 0.0]);
    Ok(Cmyk { c: o[0], m: o[1], y: o[2], k: o[3] })
}

/// The outcome of the gamut test for one colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GamutCheck {
    /// CIE76 difference between the colour and its round trip through the proof space.
    pub delta_e: f64,
    pub out_of_gamut: bool,
}

/// Soft proof: how document colours look when reproduced on a proof device, shown on a display.
#[derive(Clone, Debug)]
pub struct SoftProof {
    working: Profile,
    to_proof: Transform,
    from_proof: Transform,
    proof_to_display: Transform,
    working_to_display: Transform,
}

impl SoftProof {
    /// `working` gives meaning to the document's RGB values, `proof` is the device being
    /// simulated and `display` is the profile of the screen that shows the result.
    ///
    /// The display leg uses relative colorimetric with black point compensation, except for
    /// absolute colorimetric proofs where it is absolute too, so paper white is simulated.
    pub fn new(working: &Profile, proof: &Profile, display: &Profile, intent: Intent, bpc: bool) -> Result<SoftProof, IccError> {
        let to_proof = Transform::new(working, proof, intent, bpc)?;
        let from_proof = Transform::new(proof, working, intent, bpc)?;
        let (leg, leg_bpc) = if intent == Intent::AbsoluteColorimetric { (intent, false) } else { (Intent::RelativeColorimetric, true) };
        let proof_to_display = Transform::new(proof, display, leg, leg_bpc)?;
        let working_to_display = Transform::new(working, display, Intent::RelativeColorimetric, false)?;
        Ok(SoftProof { working: working.clone(), to_proof, from_proof, proof_to_display, working_to_display })
    }

    /// Document colour as it appears when proofed, in display RGB.
    pub fn proof_color(&self, c: Rgb) -> Rgb {
        let c = c.clamped();
        let dev = self.to_proof.convert([c.r, c.g, c.b, 0.0]);
        let o = self.proof_to_display.convert(dev);
        Rgb::new(o[0], o[1], o[2])
    }

    /// Document colour as it appears without proofing, in display RGB.
    pub fn plain_color(&self, c: Rgb) -> Rgb {
        self.working_to_display.convert_rgb(c.clamped())
    }

    /// Converts to the proof space and back, and flags a CIE76 difference above
    /// [`GAMUT_DELTA_E`].
    pub fn gamut(&self, c: Rgb) -> GamutCheck {
        let c = c.clamped();
        let dev = self.to_proof.convert([c.r, c.g, c.b, 0.0]);
        let back = self.from_proof.convert(dev);
        let a = xyz_to_lab_d50(self.working.to_xyz([c.r, c.g, c.b, 0.0], Intent::RelativeColorimetric));
        let b = xyz_to_lab_d50(self.working.to_xyz(back, Intent::RelativeColorimetric));
        let delta_e = delta_e76(a, b);
        GamutCheck { delta_e, out_of_gamut: delta_e > GAMUT_DELTA_E }
    }
}

/// Lab (D50) of an RGB colour in `profile`, for callers that report colours.
pub fn rgb_lab(profile: &Profile, c: Rgb) -> crate::Lab {
    let c = c.clamped();
    xyz_to_lab_d50(profile.to_xyz([c.r, c.g, c.b, 0.0], Intent::RelativeColorimetric))
}

/// Inverse of [`rgb_lab`].
pub fn lab_rgb(profile: &Profile, lab: crate::Lab) -> Rgb {
    let o = profile.from_xyz(lab_to_xyz_d50(lab), Intent::RelativeColorimetric);
    Rgb::new(o[0], o[1], o[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proof(working: WorkingSpace, proof: &Profile) -> SoftProof {
        SoftProof::new(&working.rgb_profile(), proof, &Profile::srgb(), Intent::RelativeColorimetric, false).unwrap()
    }

    #[test]
    fn working_space_names_round_trip() {
        for s in [WorkingSpace::Srgb, WorkingSpace::DisplayP3, WorkingSpace::Cmyk] {
            assert_eq!(WorkingSpace::parse(s.name()), Some(s));
        }
        assert_eq!(WorkingSpace::parse("Adobe RGB"), None);
    }

    #[test]
    fn srgb_colours_are_in_gamut_of_display_p3_and_of_generic_cmyk() {
        let p3 = proof(WorkingSpace::Srgb, &Profile::display_p3());
        let cmyk = proof(WorkingSpace::Srgb, &Profile::generic_cmyk());
        for c in [Rgb::new(1.0, 0.0, 0.0), Rgb::new(0.2, 0.55, 0.9), Rgb::new(0.0, 1.0, 0.0), Rgb::WHITE, Rgb::BLACK] {
            assert!(!p3.gamut(c).out_of_gamut, "{c:?} {:?}", p3.gamut(c));
            assert!(!cmyk.gamut(c).out_of_gamut, "{c:?} {:?}", cmyk.gamut(c));
        }
    }

    #[test]
    fn saturated_p3_green_is_out_of_srgb_gamut_but_p3_white_is_not() {
        let sp = proof(WorkingSpace::DisplayP3, &Profile::srgb());
        assert!(sp.gamut(Rgb::new(0.0, 1.0, 0.0)).out_of_gamut);
        assert!(!sp.gamut(Rgb::WHITE).out_of_gamut);
        assert!(!sp.gamut(Rgb::new(0.5, 0.5, 0.5)).out_of_gamut);
    }

    #[test]
    fn soft_proof_shows_the_clipped_colour() {
        let sp = proof(WorkingSpace::DisplayP3, &Profile::srgb());
        let p3_green = Rgb::new(0.0, 1.0, 0.0);
        let proofed = sp.proof_color(p3_green);
        let plain = sp.plain_color(p3_green);
        // Plain display conversion of P3 green leaves the display gamut and clips; the proof
        // result is the in-gamut sRGB green, so the two agree after clipping.
        assert!(proofed.in_gamut() && plain.in_gamut());
        // A colour inside the proof gamut is unchanged by proofing.
        let c = Rgb::new(0.4, 0.5, 0.6);
        let (a, b) = (sp.proof_color(c), sp.plain_color(c));
        assert!((a.r - b.r).abs() < 1e-3 && (a.g - b.g).abs() < 1e-3 && (a.b - b.b).abs() < 1e-3, "{a:?} {b:?}");
    }

    #[test]
    fn working_space_conversion_follows_the_intent_and_round_trips() {
        let c = Rgb::new(0.2, 0.55, 0.9);
        let p3 = convert_working(c, WorkingSpace::Srgb, WorkingSpace::DisplayP3, Intent::Perceptual, false);
        let back = convert_working(p3, WorkingSpace::DisplayP3, WorkingSpace::Srgb, Intent::Perceptual, false);
        assert!((back.r - c.r).abs() < 1e-6 && (back.b - c.b).abs() < 1e-6);
        let cmyk = convert_working(c, WorkingSpace::Srgb, WorkingSpace::Cmyk, Intent::RelativeColorimetric, true);
        assert!((cmyk.r - c.r).abs() < 0.02 && (cmyk.g - c.g).abs() < 0.02 && (cmyk.b - c.b).abs() < 0.02, "{cmyk:?}");
    }

    #[test]
    fn rgb_to_cmyk_uses_the_given_profile() {
        let k = rgb_to_cmyk_with_profile(Rgb::BLACK, &Profile::srgb(), &Profile::generic_cmyk(), Intent::Perceptual, true).unwrap();
        assert!(k.k > 0.99);
    }
}
