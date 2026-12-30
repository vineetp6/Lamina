//! ICC profile parsing and colour transforms (Req 53).
//!
//! # Scope
//!
//! This is a small, dependency-free reader and evaluator, written for this repository. It
//! reads ICC v2 and v4 profiles whose device space is RGB or CMYK:
//!
//! - **Matrix/TRC RGB profiles**: `rXYZ`, `gXYZ`, `bXYZ` with `rTRC`, `gTRC`, `bTRC` (`curv`
//!   and `para` curves).
//! - **LUT profiles**: `A2B0..2` and `B2A0..2` of type `mft1` (lut8), `mft2` (lut16), `mAB `
//!   and `mBA `, with Lab or XYZ PCS. Lookups use multilinear interpolation.
//!
//! Gray, named-colour, link and abstract profiles are rejected with [`IccError::Unsupported`].
//!
//! Why not `lcms2` or `moxcms`: `lcms2` builds C code and needs a C toolchain plus the system
//! build setup on every platform. `moxcms` is pure Rust, but this crate has no other
//! dependencies on purpose (it is also compiled for headless tests). The subset above covers
//! the profiles Lamina reads, so the extra dependency was not taken.
//!
//! # Rendering intents
//!
//! Intents choose the table (`A0` perceptual, `A1` relative, `A2` saturation, `A1` for
//! absolute) and, for absolute colorimetric, scale by the ratio of the media white points.
//! Matrix profiles have one rendering, so Perceptual, Relative and Saturation are the same for
//! them. Black point compensation applies to the three non-absolute intents.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::space::{
    linear_to_srgb, mul, srgb_to_linear, Mat, D50_TO_D65, D65_TO_D50, P3_TO_XYZ, SRGB_TO_XYZ, XYZ_TO_SRGB,
};
use crate::{cmyk_to_rgb, rgb_to_cmyk, Cmyk, Lab, Rgb};

/// The ICC profile connection space white point (D50), as written in profile headers.
pub const PCS_WHITE: [f64; 3] = [0.9642, 1.0, 0.8249];

/// The rendering intent of a conversion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Intent {
    #[default]
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl Intent {
    fn table(self) -> usize {
        match self {
            Intent::Perceptual => 0,
            Intent::RelativeColorimetric | Intent::AbsoluteColorimetric => 1,
            Intent::Saturation => 2,
        }
    }
}

/// Why a profile could not be read or used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IccError {
    TooShort,
    BadSignature,
    Unsupported(String),
    MissingTag(&'static str),
    Malformed(String),
}

impl fmt::Display for IccError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IccError::TooShort => write!(f, "the ICC profile is shorter than its header"),
            IccError::BadSignature => write!(f, "the ICC profile does not carry the acsp signature"),
            IccError::Unsupported(s) => write!(f, "unsupported ICC profile: {s}"),
            IccError::MissingTag(t) => write!(f, "the ICC profile has no {t} tag"),
            IccError::Malformed(s) => write!(f, "malformed ICC profile: {s}"),
        }
    }
}

impl std::error::Error for IccError {}

type Res<T> = Result<T, IccError>;

fn bad<T>(msg: &str) -> Res<T> {
    Err(IccError::Malformed(msg.into()))
}

/// Device colour space of a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceSpace {
    Rgb,
    Cmyk,
}

impl DeviceSpace {
    pub fn channels(self) -> usize {
        match self {
            DeviceSpace::Rgb => 3,
            DeviceSpace::Cmyk => 4,
        }
    }
}

/// Profile connection space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pcs {
    Xyz,
    Lab,
}

// ---- curves -------------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Curve {
    Identity,
    Gamma(f64),
    Table(Vec<f64>),
    /// Parametric curve type `0..=4` with parameters `g, a, b, c, d, e, f`.
    Param(u16, [f64; 7]),
}

impl Curve {
    fn eval(&self, x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        let y = match self {
            Curve::Identity => x,
            Curve::Gamma(g) => x.powf(*g),
            Curve::Table(t) => {
                if t.len() == 1 {
                    t[0]
                } else {
                    let p = x * (t.len() - 1) as f64;
                    let i = (p.floor() as usize).min(t.len() - 2);
                    let f = p - i as f64;
                    t[i] * (1.0 - f) + t[i + 1] * f
                }
            }
            Curve::Param(ty, p) => {
                let [g, a, b, c, d, e, f] = *p;
                let pw = |v: f64| v.max(0.0).powf(g);
                match ty {
                    0 => x.powf(g),
                    1 => {
                        if a != 0.0 && x >= -b / a {
                            pw(a * x + b)
                        } else {
                            0.0
                        }
                    }
                    2 => {
                        if a != 0.0 && x >= -b / a {
                            pw(a * x + b) + c
                        } else {
                            c
                        }
                    }
                    3 => {
                        if x >= d {
                            pw(a * x + b)
                        } else {
                            c * x
                        }
                    }
                    _ => {
                        if x >= d {
                            pw(a * x + b) + e
                        } else {
                            c * x + f
                        }
                    }
                }
            }
        };
        if y.is_finite() {
            y.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Inverse of a non-decreasing curve.
    fn inverse(&self, y: f64) -> f64 {
        let y = y.clamp(0.0, 1.0);
        match self {
            Curve::Identity => y,
            Curve::Gamma(g) if *g > 0.0 => y.powf(1.0 / g),
            _ => {
                let (mut lo, mut hi) = (0.0, 1.0);
                for _ in 0..48 {
                    let mid = 0.5 * (lo + hi);
                    if self.eval(mid) < y {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                0.5 * (lo + hi)
            }
        }
    }

    fn srgb() -> Curve {
        // IEC 61966-2-1 as ICC parametric type 3.
        Curve::Param(3, [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045, 0.0, 0.0])
    }
}

// ---- LUT pipelines ------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Clut {
    grid: Vec<usize>,
    out: usize,
    data: Vec<f32>,
}

impl Clut {
    fn eval(&self, input: &[f64; 4]) -> [f64; 4] {
        let n = self.grid.len();
        let mut stride = [0usize; 4];
        let mut s = self.out;
        for d in (0..n).rev() {
            stride[d] = s;
            s *= self.grid[d];
        }
        let mut i0 = [0usize; 4];
        let mut frac = [0.0f64; 4];
        for d in 0..n {
            let g = self.grid[d];
            if g >= 2 {
                let p = input[d].clamp(0.0, 1.0) * (g - 1) as f64;
                let i = (p.floor() as usize).min(g - 2);
                i0[d] = i;
                frac[d] = p - i as f64;
            }
        }
        let mut out = [0.0f64; 4];
        for corner in 0..(1usize << n) {
            let mut w = 1.0;
            let mut off = 0usize;
            for d in 0..n {
                let bit = (corner >> d) & 1;
                w *= if bit == 1 { frac[d] } else { 1.0 - frac[d] };
                off += (i0[d] + bit) * stride[d];
            }
            if w == 0.0 {
                continue;
            }
            for (o, v) in out.iter_mut().zip(&self.data[off..off + self.out]) {
                *o += w * f64::from(*v);
            }
        }
        out
    }
}

#[derive(Clone, Debug)]
enum Stage {
    Curves(Vec<Curve>),
    /// Row-major 3x3 followed by three offsets.
    Matrix([f64; 12]),
    Clut(Clut),
}

impl Stage {
    fn apply(&self, v: [f64; 4]) -> [f64; 4] {
        match self {
            Stage::Curves(cs) => {
                let mut o = v;
                for (i, c) in cs.iter().enumerate().take(4) {
                    o[i] = c.eval(v[i]);
                }
                o
            }
            Stage::Matrix(m) => {
                let mut o = v;
                for i in 0..3 {
                    o[i] = m[3 * i] * v[0] + m[3 * i + 1] * v[1] + m[3 * i + 2] * v[2] + m[9 + i];
                }
                o
            }
            Stage::Clut(c) => c.eval(&v),
        }
    }
}

/// How the three PCS values are encoded in `0..=1`.
#[derive(Clone, Copy, Debug)]
enum Enc {
    LabLegacy16,
    LabV4,
    Xyz,
}

impl Enc {
    fn decode(self, v: [f64; 4]) -> [f64; 3] {
        match self {
            Enc::LabLegacy16 => {
                [v[0] * 65535.0 / 65280.0 * 100.0, v[1] * 65535.0 / 256.0 - 128.0, v[2] * 65535.0 / 256.0 - 128.0]
            }
            Enc::LabV4 => [v[0] * 100.0, v[1] * 255.0 - 128.0, v[2] * 255.0 - 128.0],
            Enc::Xyz => [v[0] * 65535.0 / 32768.0, v[1] * 65535.0 / 32768.0, v[2] * 65535.0 / 32768.0],
        }
    }

    fn encode(self, c: [f64; 3]) -> [f64; 4] {
        let e = match self {
            Enc::LabLegacy16 => [c[0] / 100.0 * 65280.0 / 65535.0, (c[1] + 128.0) * 256.0 / 65535.0, (c[2] + 128.0) * 256.0 / 65535.0],
            Enc::LabV4 => [c[0] / 100.0, (c[1] + 128.0) / 255.0, (c[2] + 128.0) / 255.0],
            Enc::Xyz => [c[0] * 32768.0 / 65535.0, c[1] * 32768.0 / 65535.0, c[2] * 32768.0 / 65535.0],
        };
        [e[0].clamp(0.0, 1.0), e[1].clamp(0.0, 1.0), e[2].clamp(0.0, 1.0), 0.0]
    }
}

#[derive(Clone, Debug)]
struct Lut {
    stages: Vec<Stage>,
    enc: Enc,
    /// `mft1`/`mft2` matrix, applied to XYZ before encoding in the PCS to device direction.
    pre_matrix: Option<Mat>,
}

impl Lut {
    fn run(&self, input: [f64; 4]) -> [f64; 4] {
        self.stages.iter().fold(input, |v, s| s.apply(v))
    }
}

#[derive(Clone, Debug)]
struct LutModel {
    a2b: [Option<Lut>; 3],
    b2a: [Option<Lut>; 3],
}

fn pick(arr: &[Option<Lut>; 3], i: usize) -> Option<&Lut> {
    arr[i].as_ref().or(arr[0].as_ref()).or_else(|| arr.iter().flatten().next())
}

#[derive(Clone, Debug)]
struct MatrixTrc {
    m: Mat,
    inv: Mat,
    trc: [Curve; 3],
}

#[derive(Clone, Debug)]
enum Model {
    Matrix(Box<MatrixTrc>),
    Lut(Box<LutModel>),
    /// The built-in generic CMYK conversion, evaluated analytically.
    GenericCmyk,
}

// ---- profile ------------------------------------------------------------------------------

/// A parsed ICC profile, or one of the built-in profiles.
#[derive(Clone, Debug)]
pub struct Profile {
    pub description: String,
    pub space: DeviceSpace,
    pub pcs: Pcs,
    /// ICC version as `(major, minor)`.
    pub version: (u8, u8),
    /// Media white point in PCS XYZ (D50 relative).
    pub white: [f64; 3],
    model: Model,
}

fn invert3(m: &Mat) -> Option<Mat> {
    let c = |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let det = m[0][0] * c(1, 2, 1, 2) - m[0][1] * c(1, 2, 0, 2) + m[0][2] * c(1, 2, 0, 1);
    if det.abs() < 1e-12 {
        return None;
    }
    let d = 1.0 / det;
    Some([
        [c(1, 2, 1, 2) * d, -c(0, 2, 1, 2) * d, c(0, 1, 1, 2) * d],
        [-c(1, 2, 0, 2) * d, c(0, 2, 0, 2) * d, -c(0, 1, 0, 2) * d],
        [c(1, 2, 0, 1) * d, -c(0, 2, 0, 1) * d, c(0, 1, 0, 1) * d],
    ])
}

fn matmul(a: &Mat, b: &Mat) -> Mat {
    let mut o = [[0.0; 3]; 3];
    for (i, row) in o.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

/// D50-relative XYZ to CIELAB.
pub fn xyz_to_lab_d50(xyz: [f64; 3]) -> Lab {
    const E: f64 = 216.0 / 24389.0;
    const K: f64 = 24389.0 / 27.0;
    let f = |t: f64| if t > E { t.cbrt() } else { (K * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(xyz[0] / PCS_WHITE[0]), f(xyz[1] / PCS_WHITE[1]), f(xyz[2] / PCS_WHITE[2]));
    Lab { l: 116.0 * fy - 16.0, a: 500.0 * (fx - fy), b: 200.0 * (fy - fz) }
}

/// CIELAB to D50-relative XYZ.
pub fn lab_to_xyz_d50(lab: Lab) -> [f64; 3] {
    const E: f64 = 216.0 / 24389.0;
    const K: f64 = 24389.0 / 27.0;
    let fy = (lab.l + 16.0) / 116.0;
    let fx = fy + lab.a / 500.0;
    let fz = fy - lab.b / 200.0;
    let inv = |f: f64| if f * f * f > E { f * f * f } else { (116.0 * f - 16.0) / K };
    [inv(fx) * PCS_WHITE[0], inv(fy) * PCS_WHITE[1], inv(fz) * PCS_WHITE[2]]
}

impl Profile {
    /// sRGB (IEC 61966-2-1), as a matrix profile with analytic curves.
    pub fn srgb() -> Profile {
        Self::matrix_profile("sRGB", matmul(&D65_TO_D50, &SRGB_TO_XYZ))
    }

    /// Display P3 (D65 white, sRGB transfer curve), as a matrix profile.
    pub fn display_p3() -> Profile {
        Self::matrix_profile("Display P3", matmul(&D65_TO_D50, &P3_TO_XYZ))
    }

    fn matrix_profile(name: &str, m: Mat) -> Profile {
        Profile {
            description: name.into(),
            space: DeviceSpace::Rgb,
            pcs: Pcs::Xyz,
            version: (4, 3),
            white: PCS_WHITE,
            model: Model::Matrix(Box::new(MatrixTrc {
                m,
                inv: invert3(&m).expect("primaries matrix is invertible"),
                trc: [Curve::srgb(), Curve::srgb(), Curve::srgb()],
            })),
        }
    }

    /// The built-in generic CMYK profile.
    ///
    /// It evaluates [`cmyk_to_rgb`] and [`rgb_to_cmyk`] directly, so it is exact. The ICC file
    /// that describes the same conversion is [`crate::icc_builtin::generic_cmyk_profile`], which
    /// `lamina-export` embeds in PDF/X files. Parsing those bytes with [`Profile::parse`]
    /// gives the same colours within table interpolation error.
    pub fn generic_cmyk() -> Profile {
        Profile {
            description: "Lamina Generic CMYK".into(),
            space: DeviceSpace::Cmyk,
            pcs: Pcs::Lab,
            version: (2, 1),
            white: PCS_WHITE,
            model: Model::GenericCmyk,
        }
    }

    /// A built-in profile by name: `builtin:srgb`, `builtin:display-p3` or `builtin:generic-cmyk`.
    pub fn builtin(name: &str) -> Option<Profile> {
        match name {
            "builtin:srgb" => Some(Self::srgb()),
            "builtin:display-p3" => Some(Self::display_p3()),
            "builtin:generic-cmyk" => Some(Self::generic_cmyk()),
            _ => None,
        }
    }

    pub fn channels(&self) -> usize {
        self.space.channels()
    }

    /// Parses an ICC v2 or v4 profile.
    pub fn parse(data: &[u8]) -> Res<Profile> {
        if data.len() < 132 {
            return Err(IccError::TooShort);
        }
        if &data[36..40] != b"acsp" {
            return Err(IccError::BadSignature);
        }
        let class = &data[12..16];
        if matches!(class, b"link" | b"nmcl" | b"abst") {
            return Err(IccError::Unsupported(format!("profile class {}", String::from_utf8_lossy(class))));
        }
        let space = match &data[16..20] {
            b"RGB " => DeviceSpace::Rgb,
            b"CMYK" => DeviceSpace::Cmyk,
            other => return Err(IccError::Unsupported(format!("device space {}", String::from_utf8_lossy(other)))),
        };
        let pcs = match &data[20..24] {
            b"XYZ " => Pcs::Xyz,
            b"Lab " => Pcs::Lab,
            other => return Err(IccError::Unsupported(format!("PCS {}", String::from_utf8_lossy(other)))),
        };
        let r = Rd(data);
        let count = r.u32(128)? as usize;
        if count > 4096 {
            return bad("too many tags");
        }
        let mut tags: Vec<TagEntry> = Vec::with_capacity(count);
        for i in 0..count {
            let o = 132 + 12 * i;
            let s = r.slice(o, 4)?;
            tags.push(([s[0], s[1], s[2], s[3]], r.u32(o + 4)? as usize, r.u32(o + 8)? as usize));
        }
        let find = |sig: &[u8; 4]| find_tag(&r, &tags, sig);
        let white = match find(b"wtpt")? {
            Some(t) => read_xyz(t, 0)?,
            None => PCS_WHITE,
        };
        let description = find(b"desc")?.map(parse_text).unwrap_or_default();
        let version = (data[8], data[9] >> 4);

        let model = if find(b"A2B0")?.is_some() || find(b"A2B1")?.is_some() || find(b"A2B2")?.is_some() {
            let mut a2b: [Option<Lut>; 3] = [None, None, None];
            let mut b2a: [Option<Lut>; 3] = [None, None, None];
            for i in 0..3 {
                let a = [b'A', b'2', b'B', b'0' + i as u8];
                let b = [b'B', b'2', b'A', b'0' + i as u8];
                if let Some(t) = find(&a)? {
                    a2b[i] = Some(parse_lut(t, true, space, pcs)?);
                }
                if let Some(t) = find(&b)? {
                    b2a[i] = Some(parse_lut(t, false, space, pcs)?);
                }
            }
            Model::Lut(Box::new(LutModel { a2b, b2a }))
        } else if space == DeviceSpace::Rgb && find(b"rXYZ")?.is_some() {
            let col = |sig: &[u8; 4]| -> Res<[f64; 3]> {
                read_xyz(find(sig)?.ok_or(IccError::MissingTag("rXYZ/gXYZ/bXYZ"))?, 0)
            };
            let (rx, gx, bx) = (col(b"rXYZ")?, col(b"gXYZ")?, col(b"bXYZ")?);
            let m = [[rx[0], gx[0], bx[0]], [rx[1], gx[1], bx[1]], [rx[2], gx[2], bx[2]]];
            let inv = invert3(&m).ok_or_else(|| IccError::Malformed("the primaries matrix is singular".into()))?;
            let curve = |sig: &[u8; 4]| -> Res<Curve> {
                let t = find(sig)?.ok_or(IccError::MissingTag("rTRC/gTRC/bTRC"))?;
                Ok(parse_curve(t, 0)?.0)
            };
            Model::Matrix(Box::new(MatrixTrc { m, inv, trc: [curve(b"rTRC")?, curve(b"gTRC")?, curve(b"bTRC")?] }))
        } else {
            return Err(IccError::MissingTag("A2B0"));
        };
        Ok(Profile { description, space, pcs, version, white, model })
    }

    /// Device values (`0..=1`, unused channels ignored) to D50-relative XYZ.
    pub fn to_xyz(&self, dev: [f64; 4], intent: Intent) -> [f64; 3] {
        let d = [dev[0].clamp(0.0, 1.0), dev[1].clamp(0.0, 1.0), dev[2].clamp(0.0, 1.0), dev[3].clamp(0.0, 1.0)];
        match &self.model {
            Model::Matrix(m) => {
                let lin = [m.trc[0].eval(d[0]), m.trc[1].eval(d[1]), m.trc[2].eval(d[2])];
                mul(&m.m, lin)
            }
            Model::GenericCmyk => {
                let rgb = cmyk_to_rgb(Cmyk { c: d[0], m: d[1], y: d[2], k: d[3] });
                let lin = [srgb_to_linear(rgb.r), srgb_to_linear(rgb.g), srgb_to_linear(rgb.b)];
                mul(&D65_TO_D50, mul(&SRGB_TO_XYZ, lin))
            }
            Model::Lut(l) => match pick(&l.a2b, intent.table()) {
                Some(lut) => {
                    let out = lut.enc.decode(lut.run(d));
                    match self.pcs {
                        Pcs::Lab => lab_to_xyz_d50(Lab { l: out[0], a: out[1], b: out[2] }),
                        Pcs::Xyz => out,
                    }
                }
                None => [0.0; 3],
            },
        }
    }

    /// D50-relative XYZ to device values, clipped to `0..=1`.
    pub fn from_xyz(&self, xyz: [f64; 3], intent: Intent) -> [f64; 4] {
        let clip = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        match &self.model {
            Model::Matrix(m) => {
                let lin = mul(&m.inv, xyz);
                [clip(m.trc[0].inverse(clip(lin[0]))), clip(m.trc[1].inverse(clip(lin[1]))), clip(m.trc[2].inverse(clip(lin[2]))), 0.0]
            }
            Model::GenericCmyk => {
                let lin = mul(&XYZ_TO_SRGB, mul(&D50_TO_D65, xyz));
                let rgb = Rgb::new(
                    linear_to_srgb(lin[0].clamp(0.0, 1.0)),
                    linear_to_srgb(lin[1].clamp(0.0, 1.0)),
                    linear_to_srgb(lin[2].clamp(0.0, 1.0)),
                );
                let k = rgb_to_cmyk(rgb);
                [clip(k.c), clip(k.m), clip(k.y), clip(k.k)]
            }
            Model::Lut(l) => match pick(&l.b2a, intent.table()) {
                Some(lut) => {
                    let xyz = match lut.pre_matrix {
                        Some(pm) => mul(&pm, xyz),
                        None => xyz,
                    };
                    let pcs = match self.pcs {
                        Pcs::Lab => {
                            let lab = xyz_to_lab_d50(xyz);
                            [lab.l, lab.a, lab.b]
                        }
                        Pcs::Xyz => xyz,
                    };
                    let o = lut.run(lut.enc.encode(pcs));
                    [clip(o[0]), clip(o[1]), clip(o[2]), clip(o[3])]
                }
                None => [0.0; 4],
            },
        }
    }

    /// Whether [`Profile::from_xyz`] has a table to use.
    pub fn can_convert_from_xyz(&self) -> bool {
        match &self.model {
            Model::Lut(l) => l.b2a.iter().any(Option::is_some),
            _ => true,
        }
    }

    /// The darkest colour the profile reproduces, as D50-relative XYZ.
    pub fn black_point(&self, intent: Intent) -> [f64; 3] {
        let clip = |v: [f64; 3]| [v[0].max(0.0), v[1].max(0.0), v[2].max(0.0)];
        match self.space {
            DeviceSpace::Rgb => clip(self.to_xyz([0.0; 4], intent)),
            DeviceSpace::Cmyk => {
                let mut best: Option<[f64; 3]> = None;
                for bits in 0..16u8 {
                    let dev = [f64::from(bits & 1), f64::from(bits >> 1 & 1), f64::from(bits >> 2 & 1), f64::from(bits >> 3 & 1)];
                    let xyz = self.to_xyz(dev, intent);
                    if best.is_none_or(|b| xyz[1] < b[1]) {
                        best = Some(xyz);
                    }
                }
                clip(best.unwrap_or([0.0; 3]))
            }
        }
    }
}

// ---- transform ----------------------------------------------------------------------------

/// A conversion from one profile to another with a rendering intent.
#[derive(Clone, Debug)]
pub struct Transform {
    src: Profile,
    dst: Profile,
    intent: Intent,
    /// Per-channel `(scale, offset)` for black point compensation or absolute scaling.
    adjust: Option<([f64; 3], [f64; 3])>,
}

impl Transform {
    /// Builds a transform. Black point compensation is ignored for absolute colorimetric.
    pub fn new(src: &Profile, dst: &Profile, intent: Intent, bpc: bool) -> Res<Transform> {
        if !dst.can_convert_from_xyz() {
            return Err(IccError::MissingTag("B2A0"));
        }
        let adjust = if intent == Intent::AbsoluteColorimetric {
            let s = [src.white[0] / dst.white[0], src.white[1] / dst.white[1], src.white[2] / dst.white[2]];
            Some((s, [0.0; 3]))
        } else if bpc {
            let (sb, db) = (src.black_point(intent), dst.black_point(intent));
            let mut a = [1.0; 3];
            let mut b = [0.0; 3];
            for i in 0..3 {
                let w = PCS_WHITE[i];
                if w - sb[i] > 1e-9 {
                    a[i] = (w - db[i]) / (w - sb[i]);
                    b[i] = db[i] - a[i] * sb[i];
                }
            }
            Some((a, b))
        } else {
            None
        };
        Ok(Transform { src: src.clone(), dst: dst.clone(), intent, adjust })
    }

    pub fn intent(&self) -> Intent {
        self.intent
    }

    /// Converts device values of the source profile to device values of the destination.
    pub fn convert(&self, input: [f64; 4]) -> [f64; 4] {
        let mut xyz = self.src.to_xyz(input, self.intent);
        if let Some((a, b)) = self.adjust {
            for i in 0..3 {
                xyz[i] = a[i] * xyz[i] + b[i];
            }
        }
        self.dst.from_xyz(xyz, self.intent)
    }

    /// RGB to RGB convenience for transforms between RGB profiles.
    pub fn convert_rgb(&self, c: Rgb) -> Rgb {
        let o = self.convert([c.r, c.g, c.b, 0.0]);
        Rgb::new(o[0], o[1], o[2])
    }
}

// ---- reading helpers ----------------------------------------------------------------------

struct Rd<'a>(&'a [u8]);

impl<'a> Rd<'a> {
    fn slice(&self, off: usize, len: usize) -> Res<&'a [u8]> {
        off.checked_add(len).and_then(|end| self.0.get(off..end)).ok_or_else(|| IccError::Malformed("data runs past the end of the profile".into()))
    }

    fn u16(&self, off: usize) -> Res<u16> {
        let s = self.slice(off, 2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    fn u32(&self, off: usize) -> Res<u32> {
        let s = self.slice(off, 4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn s15(&self, off: usize) -> Res<f64> {
        let s = self.slice(off, 4)?;
        Ok(f64::from(i32::from_be_bytes([s[0], s[1], s[2], s[3]])) / 65536.0)
    }
}

type TagEntry = ([u8; 4], usize, usize);

fn find_tag<'a>(r: &Rd<'a>, tags: &[TagEntry], sig: &[u8; 4]) -> Res<Option<&'a [u8]>> {
    match tags.iter().find(|t| &t.0 == sig) {
        Some(&(_, off, size)) => Ok(Some(r.slice(off, size)?)),
        None => Ok(None),
    }
}

fn read_xyz(t: &[u8], at: usize) -> Res<[f64; 3]> {
    let r = Rd(t);
    if r.slice(at, 4)? != b"XYZ " {
        return bad("expected an XYZ tag");
    }
    Ok([r.s15(at + 8)?, r.s15(at + 12)?, r.s15(at + 16)?])
}

fn parse_text(t: &[u8]) -> String {
    let r = Rd(t);
    let Ok(sig) = r.slice(0, 4) else { return String::new() };
    match sig {
        b"desc" => {
            let n = r.u32(8).unwrap_or(0) as usize;
            r.slice(12, n.saturating_sub(1)).map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default()
        }
        b"mluc" => {
            let (Ok(len), Ok(off)) = (r.u32(20), r.u32(24)) else { return String::new() };
            let Ok(s) = r.slice(off as usize, len as usize) else { return String::new() };
            let units: Vec<u16> = s.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::new(),
    }
}

/// Parses a `curv` or `para` element at `off` and returns it with its unpadded length.
fn parse_curve(t: &[u8], off: usize) -> Res<(Curve, usize)> {
    let r = Rd(t);
    match r.slice(off, 4)? {
        b"curv" => {
            let n = r.u32(off + 8)? as usize;
            let len = 12 + 2 * n;
            let curve = match n {
                0 => Curve::Identity,
                1 => Curve::Gamma(f64::from(r.u16(off + 12)?) / 256.0),
                _ => {
                    r.slice(off + 12, 2 * n)?;
                    let mut v = Vec::with_capacity(n);
                    for i in 0..n {
                        v.push(f64::from(r.u16(off + 12 + 2 * i)?) / 65535.0);
                    }
                    Curve::Table(v)
                }
            };
            Ok((curve, len))
        }
        b"para" => {
            let ty = r.u16(off + 8)?;
            let n = *[1usize, 3, 4, 5, 7].get(usize::from(ty)).ok_or_else(|| IccError::Malformed("unknown parametric curve type".into()))?;
            let mut p = [0.0; 7];
            for (i, slot) in p.iter_mut().enumerate().take(n) {
                *slot = r.s15(off + 12 + 4 * i)?;
            }
            Ok((Curve::Param(ty, p), 12 + 4 * n))
        }
        _ => bad("expected a curve element"),
    }
}

fn parse_curve_set(t: &[u8], off: usize, n: usize) -> Res<Vec<Curve>> {
    let mut at = off;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let (c, len) = parse_curve(t, at)?;
        out.push(c);
        at += len.div_ceil(4) * 4;
    }
    Ok(out)
}

const MAX_CLUT: usize = 1 << 24;

fn clut_len(grid: &[usize], out: usize) -> Res<usize> {
    let mut n = out;
    for &g in grid {
        n = n.checked_mul(g).filter(|n| *n <= MAX_CLUT).ok_or_else(|| IccError::Malformed("the colour table is too large".into()))?;
    }
    Ok(n)
}

fn parse_lut(t: &[u8], a2b: bool, space: DeviceSpace, pcs: Pcs) -> Res<Lut> {
    let r = Rd(t);
    let dev = space.channels();
    let (cin, cout) = (usize::from(*t.get(8).ok_or(IccError::TooShort)?), usize::from(*t.get(9).ok_or(IccError::TooShort)?));
    let ok = if a2b { cin == dev && cout == 3 } else { cin == 3 && cout == dev };
    if !ok {
        return bad("LUT channel counts do not match the profile");
    }
    match r.slice(0, 4)? {
        sig @ (b"mft1" | b"mft2") => {
            let wide = sig == b"mft2";
            let grid = usize::from(t[10]);
            if grid == 0 {
                return bad("LUT grid has no points");
            }
            let mut m = [[0.0; 3]; 3];
            for (i, row) in m.iter_mut().enumerate() {
                for (j, v) in row.iter_mut().enumerate() {
                    *v = r.s15(12 + 4 * (3 * i + j))?;
                }
            }
            let identity = (0..3).all(|i| (0..3).all(|j| (m[i][j] - if i == j { 1.0 } else { 0.0 }).abs() < 1e-6));
            let (n_in, n_out, mut p) = if wide {
                (usize::from(r.u16(48)?), usize::from(r.u16(50)?), 52)
            } else {
                (256, 256, 48)
            };
            if n_in < 2 || n_out < 2 {
                return bad("LUT curve tables are too short");
            }
            let bytes = if wide { 2 } else { 1 };
            let sample = |p: &mut usize| -> Res<f64> {
                let v = if wide { f64::from(r.u16(*p)?) / 65535.0 } else { f64::from(*r.slice(*p, 1)?.first().unwrap_or(&0)) / 255.0 };
                *p += bytes;
                Ok(v)
            };
            let mut ins = Vec::new();
            for _ in 0..cin {
                let mut tab = Vec::with_capacity(n_in);
                for _ in 0..n_in {
                    tab.push(sample(&mut p)?);
                }
                ins.push(Curve::Table(tab));
            }
            let grids = vec![grid; cin];
            let n = clut_len(&grids, cout)?;
            r.slice(p, n * bytes)?;
            let mut data = Vec::with_capacity(n);
            for _ in 0..n {
                data.push(sample(&mut p)? as f32);
            }
            let mut outs = Vec::new();
            for _ in 0..cout {
                let mut tab = Vec::with_capacity(n_out);
                for _ in 0..n_out {
                    tab.push(sample(&mut p)?);
                }
                outs.push(Curve::Table(tab));
            }
            let enc = match (pcs, wide) {
                (Pcs::Xyz, _) => Enc::Xyz,
                (Pcs::Lab, true) => Enc::LabLegacy16,
                (Pcs::Lab, false) => Enc::LabV4,
            };
            Ok(Lut {
                stages: vec![Stage::Curves(ins), Stage::Clut(Clut { grid: grids, out: cout, data }), Stage::Curves(outs)],
                enc,
                pre_matrix: (!a2b && pcs == Pcs::Xyz && !identity).then_some(m),
            })
        }
        b"mAB " | b"mBA " => {
            let off = |i: usize| -> Res<usize> { Ok(r.u32(12 + 4 * i)? as usize) };
            let (b_off, mat_off, m_off, clut_off, a_off) = (off(0)?, off(1)?, off(2)?, off(3)?, off(4)?);
            let dev_ch = if a2b { cin } else { cout };
            let b = if b_off != 0 { Some(parse_curve_set(t, b_off, 3)?) } else { None };
            let m = if m_off != 0 { Some(parse_curve_set(t, m_off, 3)?) } else { None };
            let a = if a_off != 0 { Some(parse_curve_set(t, a_off, dev_ch)?) } else { None };
            let matrix = if mat_off != 0 {
                let mut v = [0.0; 12];
                for (i, slot) in v.iter_mut().enumerate() {
                    *slot = r.s15(mat_off + 4 * i)?;
                }
                Some(v)
            } else {
                None
            };
            let clut = if clut_off != 0 {
                let grid: Vec<usize> = r.slice(clut_off, 16)?[..cin].iter().map(|g| usize::from(*g)).collect();
                if grid.contains(&0) {
                    return bad("CLUT grid has no points");
                }
                let prec = *r.slice(clut_off + 16, 1)?.first().unwrap_or(&0);
                let n = clut_len(&grid, cout)?;
                let base = clut_off + 20;
                let mut data = Vec::with_capacity(n);
                match prec {
                    1 => {
                        for &v in r.slice(base, n)? {
                            data.push(f32::from(v) / 255.0);
                        }
                    }
                    2 => {
                        r.slice(base, 2 * n)?;
                        for i in 0..n {
                            data.push(f32::from(r.u16(base + 2 * i)?) / 65535.0);
                        }
                    }
                    _ => return bad("CLUT precision must be 1 or 2 bytes"),
                }
                Some(Clut { grid, out: cout, data })
            } else {
                if (a2b && cin != 3) || (!a2b && cout != 3) {
                    return bad("a LUT without a CLUT must be 3 channels to 3 channels");
                }
                None
            };
            let mut stages = Vec::new();
            let push_curves = |s: &mut Vec<Stage>, c: Option<Vec<Curve>>| {
                if let Some(c) = c {
                    s.push(Stage::Curves(c));
                }
            };
            if a2b {
                push_curves(&mut stages, a);
                stages.extend(clut.map(Stage::Clut));
                push_curves(&mut stages, m);
                stages.extend(matrix.map(Stage::Matrix));
                push_curves(&mut stages, b);
            } else {
                push_curves(&mut stages, b);
                stages.extend(matrix.map(Stage::Matrix));
                push_curves(&mut stages, m);
                stages.extend(clut.map(Stage::Clut));
                push_curves(&mut stages, a);
            }
            Ok(Lut { stages, enc: if pcs == Pcs::Xyz { Enc::Xyz } else { Enc::LabV4 }, pre_matrix: None })
        }
        other => Err(IccError::Unsupported(format!("LUT type {}", String::from_utf8_lossy(other)))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icc_builtin::{generic_cmyk_profile, srgb_profile};
    use crate::space::{delta_e76, rgb_to_lab, srgb_to_p3};

    fn lab_of(p: &Profile, dev: [f64; 4]) -> Lab {
        xyz_to_lab_d50(p.to_xyz(dev, Intent::RelativeColorimetric))
    }

    #[test]
    fn builtin_srgb_matches_the_analytic_conversion() {
        let p = Profile::srgb();
        let c = Rgb::new(0.2, 0.55, 0.9);
        let got = lab_of(&p, [c.r, c.g, c.b, 0.0]);
        assert!(delta_e76(got, rgb_to_lab(c)) < 0.1, "{got:?}");
        assert!(lab_of(&p, [1.0, 1.0, 1.0, 0.0]).l > 99.9);
    }

    #[test]
    fn parsed_generated_srgb_matches_builtin() {
        let parsed = Profile::parse(&srgb_profile()).unwrap();
        let built = Profile::srgb();
        assert_eq!(parsed.space, DeviceSpace::Rgb);
        assert!(parsed.description.contains("sRGB"), "{}", parsed.description);
        for c in [[0.1, 0.5, 0.9, 0.0], [0.02, 0.02, 0.02, 0.0], [1.0, 0.0, 0.3, 0.0]] {
            let (a, b) = (lab_of(&parsed, c), lab_of(&built, c));
            assert!(delta_e76(a, b) < 0.5, "{c:?}: {a:?} vs {b:?}");
        }
    }

    #[test]
    fn parsed_generated_cmyk_lut_matches_analytic_profile() {
        let parsed = Profile::parse(&generic_cmyk_profile()).unwrap();
        let built = Profile::generic_cmyk();
        assert_eq!(parsed.space, DeviceSpace::Cmyk);
        // Grid nodes are exact; the tables are 9 points per channel.
        for dev in [[0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.25, 0.5, 0.75, 0.0], [1.0, 1.0, 0.0, 0.0]] {
            let (a, b) = (lab_of(&parsed, dev), lab_of(&built, dev));
            assert!(delta_e76(a, b) < 1.5, "{dev:?}: {a:?} vs {b:?}");
        }
        // And back through B2A.
        let t = Transform::new(&Profile::srgb(), &parsed, Intent::RelativeColorimetric, false).unwrap();
        let red = t.convert([1.0, 0.0, 0.0, 0.0]);
        assert!(red[0] < 0.2 && red[1] > 0.75 && red[2] > 0.75 && red[3] < 0.2, "{red:?}");
    }

    #[test]
    fn srgb_to_p3_matches_space_module_and_round_trips() {
        let (s, p) = (Profile::srgb(), Profile::display_p3());
        let fwd = Transform::new(&s, &p, Intent::RelativeColorimetric, false).unwrap();
        let back = Transform::new(&p, &s, Intent::RelativeColorimetric, false).unwrap();
        let c = Rgb::new(0.2, 0.55, 0.9);
        let o = fwd.convert_rgb(c);
        let want = srgb_to_p3(c);
        assert!((o.r - want.r).abs() < 2e-3 && (o.g - want.g).abs() < 2e-3 && (o.b - want.b).abs() < 2e-3, "{o:?} {want:?}");
        let r = back.convert_rgb(o);
        assert!((r.r - c.r).abs() < 1e-6 && (r.g - c.g).abs() < 1e-6 && (r.b - c.b).abs() < 1e-6, "{r:?}");
    }

    #[test]
    fn p3_green_clips_when_converted_to_srgb() {
        let t = Transform::new(&Profile::display_p3(), &Profile::srgb(), Intent::RelativeColorimetric, false).unwrap();
        let o = t.convert_rgb(Rgb::new(0.0, 1.0, 0.0));
        assert!(o.in_gamut() && o.r < 1e-9 && o.b < 1e-9, "{o:?}");
    }

    /// Assembles a profile with the given tags for parser tests.
    fn assemble(space: &[u8; 4], pcs: &[u8; 4], tags: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out[8] = 4;
        out[9] = 0x20;
        out[12..16].copy_from_slice(b"prtr");
        out[16..20].copy_from_slice(space);
        out[20..24].copy_from_slice(pcs);
        out[36..40].copy_from_slice(b"acsp");
        out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
        let mut pos = 132 + 12 * tags.len();
        let mut table = Vec::new();
        let mut body = Vec::new();
        for (sig, data) in tags {
            table.extend_from_slice(*sig);
            table.extend_from_slice(&(pos as u32).to_be_bytes());
            table.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let padded = data.len().div_ceil(4) * 4;
            body.extend_from_slice(data);
            body.resize(body.len() + padded - data.len(), 0);
            pos += padded;
        }
        out.extend_from_slice(&table);
        out.extend_from_slice(&body);
        let len = out.len() as u32;
        out[0..4].copy_from_slice(&len.to_be_bytes());
        out
    }

    fn mab(a2b: bool, clut: &[u8]) -> Vec<u8> {
        // 3 -> 3 channels, B curves (identity) and a 2-point CLUT, 1 byte precision.
        let mut t = Vec::new();
        t.extend_from_slice(if a2b { b"mAB " } else { b"mBA " });
        t.extend_from_slice(&[0; 4]);
        t.extend_from_slice(&[3, 3, 0, 0]);
        // B, matrix, M, CLUT, A offsets.
        let b_off = 32u32;
        let clut_off = b_off + 3 * 12;
        for off in [b_off, 0, 0, clut_off, 0] {
            t.extend_from_slice(&off.to_be_bytes());
        }
        for _ in 0..3 {
            t.extend_from_slice(b"curv");
            t.extend_from_slice(&[0; 8]);
        }
        let mut grid = [0u8; 16];
        grid[..3].fill(2);
        t.extend_from_slice(&grid);
        t.extend_from_slice(&[1, 0, 0, 0]);
        t.extend_from_slice(clut);
        t
    }

    #[test]
    fn mab_and_mba_with_lab_pcs_are_evaluated() {
        // A2B: device RGB corners to Lab (V4 encoding): L from the sum of channels, a/b neutral.
        let mut a2b = Vec::new();
        for i in 0..8u32 {
            let (r, g, b) = (i >> 2 & 1, i >> 1 & 1, i & 1);
            let l = (r + g + b) as f64 / 3.0;
            a2b.extend_from_slice(&[(l * 255.0).round() as u8, 128, 128]);
        }
        // B2A: Lab corners to RGB; only lightness matters, so output grey from L.
        let mut b2a = Vec::new();
        for i in 0..8u32 {
            let l = (i >> 2 & 1) as u8 * 255; // first PCS axis is L
            b2a.extend_from_slice(&[l, l, l]);
        }
        let bytes = assemble(b"RGB ", b"Lab ", &[(b"A2B0", mab(true, &a2b)), (b"B2A0", mab(false, &b2a))]);
        let p = Profile::parse(&bytes).unwrap();
        let white = lab_of(&p, [1.0, 1.0, 1.0, 0.0]);
        assert!((white.l - 100.0).abs() < 0.5 && white.a.abs() < 1.5, "{white:?}");
        let mid = lab_of(&p, [0.5, 0.5, 0.5, 0.0]);
        assert!((mid.l - 50.0).abs() < 1.5, "{mid:?}");
        let back = p.from_xyz(p.to_xyz([0.5, 0.5, 0.5, 0.0], Intent::Perceptual), Intent::Perceptual);
        assert!((back[0] - 0.5).abs() < 0.03 && (back[0] - back[2]).abs() < 1e-6, "{back:?}");
    }

    #[test]
    fn mft1_lut8_is_evaluated() {
        // 3 -> 3, grid 2, identity curves, CLUT maps corner to Lab8 (L=255 for white).
        let mut t = Vec::new();
        t.extend_from_slice(b"mft1");
        t.extend_from_slice(&[0; 4]);
        t.extend_from_slice(&[3, 3, 2, 0]);
        for i in 0..9 {
            t.extend_from_slice(&(if i % 4 == 0 { 65536i32 } else { 0 }).to_be_bytes());
        }
        let ramp: Vec<u8> = (0..=255).collect();
        for _ in 0..3 {
            t.extend_from_slice(&ramp);
        }
        for i in 0..8u32 {
            let l = if i == 7 { 255 } else { 0 };
            t.extend_from_slice(&[l, 128, 128]);
        }
        for _ in 0..3 {
            t.extend_from_slice(&ramp);
        }
        let bytes = assemble(b"RGB ", b"Lab ", &[(b"A2B0", t)]);
        let p = Profile::parse(&bytes).unwrap();
        assert!((lab_of(&p, [1.0, 1.0, 1.0, 0.0]).l - 100.0).abs() < 0.5);
        assert!(lab_of(&p, [0.0, 0.0, 0.0, 0.0]).l < 0.5);
        assert!(Transform::new(&Profile::srgb(), &p, Intent::Perceptual, false).is_err(), "no B2A table");
    }

    #[test]
    fn parser_rejects_bad_input_without_panicking() {
        assert_eq!(Profile::parse(&[1, 2, 3]).unwrap_err(), IccError::TooShort);
        assert_eq!(Profile::parse(&[0; 200]).unwrap_err(), IccError::BadSignature);
        let good = generic_cmyk_profile();
        for cut in [140, 300, 1000, good.len() - 10] {
            let _ = Profile::parse(&good[..cut]);
        }
        let mut gray = good.clone();
        gray[16..20].copy_from_slice(b"GRAY");
        assert!(matches!(Profile::parse(&gray), Err(IccError::Unsupported(_))));
    }

    #[test]
    fn bpc_maps_source_black_to_destination_black() {
        // A destination whose black is lifted: simulate with a CMYK LUT profile whose darkest
        // Lab is not zero. The generic profile has black 0, so use it as source.
        let src = Profile::srgb();
        let dst = Profile::generic_cmyk();
        let t = Transform::new(&src, &dst, Intent::RelativeColorimetric, true).unwrap();
        let k = t.convert([0.0, 0.0, 0.0, 0.0]);
        assert!(k[3] > 0.99, "{k:?}");
        assert!(Transform::new(&src, &dst, Intent::AbsoluteColorimetric, true).is_ok());
    }

    #[test]
    fn absolute_intent_scales_by_media_white() {
        let mut paper = Profile::srgb();
        paper.white = [PCS_WHITE[0] * 0.9, PCS_WHITE[1] * 0.9, PCS_WHITE[2] * 0.9];
        let rel = Transform::new(&paper, &Profile::srgb(), Intent::RelativeColorimetric, false).unwrap();
        let abs = Transform::new(&paper, &Profile::srgb(), Intent::AbsoluteColorimetric, false).unwrap();
        let w = rel.convert([1.0, 1.0, 1.0, 0.0]);
        let a = abs.convert([1.0, 1.0, 1.0, 0.0]);
        assert!(w[0] > 0.999, "{w:?}");
        // Paper white at 90 % of D50 is linear 0.9, which sRGB encodes as about 0.95.
        assert!(a[0] > 0.93 && a[0] < 0.97, "{a:?}");
    }
}