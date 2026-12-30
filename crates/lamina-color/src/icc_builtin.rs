//! Built-in ICC profiles, generated from numbers in this repository.
//!
//! This is the single source of the generic profiles. `lamina-export` embeds them in PDFs and
//! [`crate::icc::Profile::generic_cmyk`] parses the same bytes for conversion.
//!
//! Both profiles are generated from numbers in this repository, so nothing third-party is
//! redistributed:
//!
//! - [`srgb_profile`]: an ICC v2 matrix/TRC profile with the sRGB (IEC 61966-2-1) primaries
//!   adapted to D50 and the sRGB transfer curve sampled at 1024 points.
//! - [`generic_cmyk_profile`]: an ICC v2 output-class profile whose A2B0/B2A0 tables sample
//!   `lamina_color::cmyk_to_rgb` and `rgb_to_cmyk`. It describes exactly the conversion this
//!   exporter applies to RGB colours, so the numbers in the file and the OutputIntent agree. It
//!   is not a characterisation of a real press. Supply `lamina_export::OutputIntentSource::Custom`
//!   with a licensed press profile for a real print run.

use crate::space::srgb_to_linear;
use crate::{cmyk_to_rgb, lab_to_rgb, rgb_to_cmyk, rgb_to_lab, Cmyk, Lab, Rgb};

const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

fn s15(v: f64) -> [u8; 4] {
    ((v * 65536.0).round() as i32).to_be_bytes()
}

fn desc_tag(text: &str) -> Vec<u8> {
    let mut b = b"desc".to_vec();
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&((text.len() + 1) as u32).to_be_bytes());
    b.extend_from_slice(text.as_bytes());
    b.push(0);
    b.extend_from_slice(&[0; 8]); // Unicode language code and count
    b.extend_from_slice(&[0; 3]); // ScriptCode code and count
    b.extend_from_slice(&[0; 67]);
    b
}

fn text_tag(text: &str) -> Vec<u8> {
    let mut b = b"text".to_vec();
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(text.as_bytes());
    b.push(0);
    b
}

fn xyz_tag(v: [f64; 3]) -> Vec<u8> {
    let mut b = b"XYZ ".to_vec();
    b.extend_from_slice(&[0; 4]);
    for c in v {
        b.extend_from_slice(&s15(c));
    }
    b
}

fn curv_tag(samples: &[u16]) -> Vec<u8> {
    let mut b = b"curv".to_vec();
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_be_bytes());
    }
    b
}

/// A `mft2` lookup table with identity input and output curves.
fn mft2(inputs: u8, outputs: u8, grid: u8, clut: &[u16]) -> Vec<u8> {
    let mut b = b"mft2".to_vec();
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&[inputs, outputs, grid, 0]);
    for i in 0..9 {
        b.extend_from_slice(&s15(if i % 4 == 0 { 1.0 } else { 0.0 }));
    }
    b.extend_from_slice(&2u16.to_be_bytes());
    b.extend_from_slice(&2u16.to_be_bytes());
    for _ in 0..inputs {
        b.extend_from_slice(&0u16.to_be_bytes());
        b.extend_from_slice(&65535u16.to_be_bytes());
    }
    for v in clut {
        b.extend_from_slice(&v.to_be_bytes());
    }
    for _ in 0..outputs {
        b.extend_from_slice(&0u16.to_be_bytes());
        b.extend_from_slice(&65535u16.to_be_bytes());
    }
    b
}

struct Spec<'a> {
    class: &'a [u8; 4],
    space: &'a [u8; 4],
    pcs: &'a [u8; 4],
    /// Tag signature and index into `blobs`. Tags may share a blob.
    tags: Vec<([u8; 4], usize)>,
    blobs: Vec<Vec<u8>>,
}

fn assemble(spec: Spec<'_>) -> Vec<u8> {
    let table_len = 4 + 12 * spec.tags.len();
    let mut offsets = Vec::new();
    let mut pos = 128 + table_len;
    for b in &spec.blobs {
        offsets.push(pos);
        pos += b.len().div_ceil(4) * 4;
    }
    let mut out = vec![0u8; 128];
    out[0..4].copy_from_slice(&(pos as u32).to_be_bytes());
    out[8..12].copy_from_slice(&0x0210_0000u32.to_be_bytes());
    out[12..16].copy_from_slice(spec.class);
    out[16..20].copy_from_slice(spec.space);
    out[20..24].copy_from_slice(spec.pcs);
    // Creation date 2026-01-01 00:00:00.
    out[24..26].copy_from_slice(&2026u16.to_be_bytes());
    out[26..28].copy_from_slice(&1u16.to_be_bytes());
    out[28..30].copy_from_slice(&1u16.to_be_bytes());
    out[36..40].copy_from_slice(b"acsp");
    for (i, v) in D50.iter().enumerate() {
        out[68 + 4 * i..72 + 4 * i].copy_from_slice(&s15(*v));
    }
    out.extend_from_slice(&(spec.tags.len() as u32).to_be_bytes());
    for (sig, idx) in &spec.tags {
        out.extend_from_slice(sig);
        out.extend_from_slice(&(offsets[*idx] as u32).to_be_bytes());
        out.extend_from_slice(&(spec.blobs[*idx].len() as u32).to_be_bytes());
    }
    for b in &spec.blobs {
        out.extend_from_slice(b);
        out.resize(out.len().div_ceil(4) * 4, 0);
    }
    out
}

/// sRGB IEC61966-2.1 equivalent matrix profile, generated.
pub fn srgb_profile() -> Vec<u8> {
    let trc: Vec<u16> = (0..1024)
        .map(|i| (srgb_to_linear(f64::from(i) / 1023.0) * 65535.0).round().clamp(0.0, 65535.0) as u16)
        .collect();
    assemble(Spec {
        class: b"mntr",
        space: b"RGB ",
        pcs: b"XYZ ",
        tags: vec![
            (*b"desc", 0),
            (*b"cprt", 1),
            (*b"wtpt", 2),
            (*b"rXYZ", 3),
            (*b"gXYZ", 4),
            (*b"bXYZ", 5),
            (*b"rTRC", 6),
            (*b"gTRC", 6),
            (*b"bTRC", 6),
        ],
        blobs: vec![
            desc_tag("Lamina sRGB (generated, IEC 61966-2.1 primaries)"),
            text_tag("Generated by Lamina. No copyright claimed."),
            xyz_tag(D50),
            xyz_tag([0.436_074_7, 0.222_504_5, 0.013_932_2]),
            xyz_tag([0.385_064_9, 0.716_878_6, 0.097_104_5]),
            xyz_tag([0.143_080_4, 0.060_616_9, 0.714_173_3]),
            curv_tag(&trc),
        ],
    })
}

const CMYK_GRID: usize = 9;
const LAB_GRID: usize = 17;

fn lab16(l: &Lab) -> [u16; 3] {
    let enc = |v: f64| v.round().clamp(0.0, 65535.0) as u16;
    [enc(l.l / 100.0 * 65280.0), enc((l.a + 128.0) * 256.0), enc((l.b + 128.0) * 256.0)]
}

/// Generic CMYK output profile (ICC v2, class `prtr`, PCS Lab), generated.
pub fn generic_cmyk_profile() -> Vec<u8> {
    let g = CMYK_GRID;
    let mut a2b = Vec::with_capacity(g * g * g * g * 3);
    for c in 0..g {
        for m in 0..g {
            for y in 0..g {
                for k in 0..g {
                    let f = |i: usize| i as f64 / (g - 1) as f64;
                    let rgb = cmyk_to_rgb(Cmyk { c: f(c), m: f(m), y: f(y), k: f(k) });
                    a2b.extend_from_slice(&lab16(&rgb_to_lab(rgb)));
                }
            }
        }
    }
    let n = LAB_GRID;
    let mut b2a = Vec::with_capacity(n * n * n * 4);
    for l in 0..n {
        for a in 0..n {
            for b in 0..n {
                let enc = |i: usize| i as f64 / (n - 1) as f64 * 65535.0;
                let lab = Lab { l: enc(l) / 65280.0 * 100.0, a: enc(a) / 256.0 - 128.0, b: enc(b) / 256.0 - 128.0 };
                let rgb = lab_to_rgb(lab);
                let cmyk = rgb_to_cmyk(Rgb::new(rgb.r, rgb.g, rgb.b).clamped());
                for v in [cmyk.c, cmyk.m, cmyk.y, cmyk.k] {
                    b2a.push((v.clamp(0.0, 1.0) * 65535.0).round() as u16);
                }
            }
        }
    }
    assemble(Spec {
        class: b"prtr",
        space: b"CMYK",
        pcs: b"Lab ",
        tags: vec![
            (*b"desc", 0),
            (*b"cprt", 1),
            (*b"wtpt", 2),
            (*b"A2B0", 3),
            (*b"A2B1", 3),
            (*b"A2B2", 3),
            (*b"B2A0", 4),
            (*b"B2A1", 4),
            (*b"B2A2", 4),
        ],
        blobs: vec![
            desc_tag("Lamina Generic CMYK (generated)"),
            text_tag("Generated by Lamina. No copyright claimed."),
            xyz_tag(D50),
            mft2(4, 3, CMYK_GRID as u8, &a2b),
            mft2(3, 4, LAB_GRID as u8, &b2a),
        ],
    })
}

/// What the header of a profile says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IccInfo {
    /// Colour space signature, for example `RGB ` or `CMYK`.
    pub space: [u8; 4],
    /// Number of colour components.
    pub components: u8,
}

/// Checks the header of a caller-supplied profile.
pub fn inspect(profile: &[u8]) -> Result<IccInfo, String> {
    if profile.len() < 132 {
        return Err("the ICC profile is shorter than its header".into());
    }
    if &profile[36..40] != b"acsp" {
        return Err("the ICC profile does not carry the acsp signature".into());
    }
    let declared = u32::from_be_bytes([profile[0], profile[1], profile[2], profile[3]]) as usize;
    if declared != profile.len() {
        return Err(format!("the ICC profile declares {declared} bytes but has {}", profile.len()));
    }
    let space: [u8; 4] = [profile[16], profile[17], profile[18], profile[19]];
    let components = match &space {
        b"GRAY" => 1,
        b"RGB " | b"Lab " | b"XYZ " => 3,
        b"CMYK" => 4,
        _ => return Err(format!("unsupported ICC colour space {}", String::from_utf8_lossy(&space))),
    };
    Ok(IccInfo { space, components })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_profiles_have_valid_headers() {
        let rgb = inspect(&srgb_profile()).unwrap();
        assert_eq!((&rgb.space, rgb.components), (b"RGB ", 3));
        let cmyk = inspect(&generic_cmyk_profile()).unwrap();
        assert_eq!((&cmyk.space, cmyk.components), (b"CMYK", 4));
    }

    #[test]
    fn inspect_rejects_garbage() {
        assert!(inspect(&[0; 200]).is_err());
        assert!(inspect(&[1, 2, 3]).is_err());
    }
}
