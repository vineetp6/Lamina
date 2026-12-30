//! Separations, overprint preview and TAC (Req 40.1, 40.2, 40.3).
//!
//! Planes hold ink amounts as `f32` in `0.0..=1.0`; [`Separations::plane_u8`] and
//! [`Separations::plane_u16`] give the 8 and 16 bit forms.

use lamina_color::{rgb_to_cmyk, Rgb};

/// Default TAC limit in percent (Req 40.2).
pub const DEFAULT_TAC_LIMIT: f32 = 300.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepressError {
    /// A buffer length does not match `width * height`.
    SizeMismatch { expected: usize, got: usize },
}

impl std::fmt::Display for PrepressError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrepressError::SizeMismatch { expected, got } => write!(f, "buffer has {got} entries, expected {expected}"),
        }
    }
}

impl std::error::Error for PrepressError {}

/// One spot ink plane.
#[derive(Clone, Debug, PartialEq)]
pub struct SpotPlane {
    pub name: String,
    pub data: Vec<f32>,
}

/// Ink planes of an image: C, M, Y, K and one plane per spot.
#[derive(Clone, Debug, PartialEq)]
pub struct Separations {
    pub width: u32,
    pub height: u32,
    pub c: Vec<f32>,
    pub m: Vec<f32>,
    pub y: Vec<f32>,
    pub k: Vec<f32>,
    pub spots: Vec<SpotPlane>,
}

impl Separations {
    /// Blank (no ink) planes with the given spot inks.
    pub fn blank(width: u32, height: u32, spot_names: &[String]) -> Self {
        let n = width as usize * height as usize;
        Self {
            width,
            height,
            c: vec![0.0; n],
            m: vec![0.0; n],
            y: vec![0.0; n],
            k: vec![0.0; n],
            spots: spot_names.iter().map(|s| SpotPlane { name: s.clone(), data: vec![0.0; n] }).collect(),
        }
    }

    pub fn pixel_count(&self) -> usize {
        self.width as usize * self.height as usize
    }

    /// A plane as 8-bit values.
    pub fn plane_u8(plane: &[f32]) -> Vec<u8> {
        plane.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
    }

    /// A plane as 16-bit values.
    pub fn plane_u16(plane: &[f32]) -> Vec<u16> {
        plane.iter().map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16).collect()
    }
}

/// A spot ink with its per-pixel coverage (0 = none, 255 = full tint).
#[derive(Clone, Copy, Debug)]
pub struct SpotCoverage<'a> {
    pub name: &'a str,
    pub coverage: &'a [u8],
}

fn check_len(got: usize, expected: usize) -> Result<(), PrepressError> {
    if got == expected {
        Ok(())
    } else {
        Err(PrepressError::SizeMismatch { expected, got })
    }
}

/// Splits straight-alpha RGBA8 pixels into C, M, Y, K planes using the generic conversion from
/// `lamina-color`, plus one plane per spot from its coverage. Transparent areas carry no ink.
pub fn separate(
    rgba: &[u8],
    width: u32,
    height: u32,
    spots: &[SpotCoverage<'_>],
) -> Result<Separations, PrepressError> {
    let n = width as usize * height as usize;
    check_len(rgba.len(), n * 4)?;
    for s in spots {
        check_len(s.coverage.len(), n)?;
    }
    let mut out = Separations::blank(width, height, &[]);
    for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let a = f64::from(px[3]) / 255.0;
        // Composite over white paper, then convert.
        let ch = |v: u8| f64::from(v) / 255.0 * a + (1.0 - a);
        let cmyk = rgb_to_cmyk(Rgb::new(ch(px[0]), ch(px[1]), ch(px[2])));
        out.c[i] = cmyk.c as f32;
        out.m[i] = cmyk.m as f32;
        out.y[i] = cmyk.y as f32;
        out.k[i] = cmyk.k as f32;
    }
    out.spots = spots
        .iter()
        .map(|s| SpotPlane { name: s.name.to_string(), data: s.coverage.iter().map(|&v| f32::from(v) / 255.0).collect() })
        .collect();
    Ok(out)
}

/// Ink amounts of one object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InkValues {
    pub c: f32,
    pub m: f32,
    pub y: f32,
    pub k: f32,
    pub spots: Vec<(String, f32)>,
}

/// An object to composite in the overprint preview.
#[derive(Clone, Debug)]
pub struct OverprintObject {
    /// Per-pixel coverage, `width * height` entries.
    pub coverage: Vec<u8>,
    pub ink: InkValues,
    pub overprint: bool,
}

/// Composites objects bottom to top. An overprinting object multiplies its inks into the planes
/// below and leaves planes it does not use unchanged. Other objects knock out: every plane under
/// their coverage is replaced by the object's amount, which is 0 for unused inks.
pub fn composite_overprint(
    width: u32,
    height: u32,
    spot_names: &[String],
    objects: &[OverprintObject],
) -> Result<Separations, PrepressError> {
    let n = width as usize * height as usize;
    let mut out = Separations::blank(width, height, spot_names);
    for o in objects {
        check_len(o.coverage.len(), n)?;
        let spot_value = |name: &str| o.ink.spots.iter().find(|(s, _)| s == name).map_or(0.0, |(_, v)| *v);
        let apply = |plane: &mut [f32], v: f32| {
            for (p, &cov) in plane.iter_mut().zip(&o.coverage) {
                let a = f32::from(cov) / 255.0;
                if a == 0.0 {
                    continue;
                }
                let target = if o.overprint {
                    if v > 0.0 {
                        1.0 - (1.0 - *p) * (1.0 - v)
                    } else {
                        *p
                    }
                } else {
                    v
                };
                *p += a * (target - *p);
            }
        };
        apply(&mut out.c, o.ink.c);
        apply(&mut out.m, o.ink.m);
        apply(&mut out.y, o.ink.y);
        apply(&mut out.k, o.ink.k);
        for sp in &mut out.spots {
            let v = spot_value(&sp.name);
            apply(&mut sp.data, v);
        }
    }
    Ok(out)
}

/// Simulates the printed result as opaque RGBA8: each ink darkens the paper like a filter.
/// `spot_rgb` gives the on-screen colour of each spot ink; unlisted spots print as mid grey.
pub fn preview_rgba(sep: &Separations, spot_rgb: &[(String, Rgb)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sep.pixel_count() * 4);
    for i in 0..sep.pixel_count() {
        let mut rgb = [1.0f32; 3];
        let mut ink = |amount: f32, color: [f32; 3]| {
            for ch in 0..3 {
                rgb[ch] *= 1.0 - amount.clamp(0.0, 1.0) * (1.0 - color[ch]);
            }
        };
        ink(sep.c[i], [0.0, 1.0, 1.0]);
        ink(sep.m[i], [1.0, 0.0, 1.0]);
        ink(sep.y[i], [1.0, 1.0, 0.0]);
        ink(sep.k[i], [0.0, 0.0, 0.0]);
        for sp in &sep.spots {
            let c = spot_rgb.iter().find(|(n, _)| *n == sp.name).map_or([0.5; 3], |(_, c)| [c.r as f32, c.g as f32, c.b as f32]);
            ink(sp.data[i], c);
        }
        out.extend(rgb.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        out.push(255);
    }
    out
}

/// Total area coverage per pixel in percent: the sum of every ink plane (`0..=400` for CMYK).
pub fn tac_percent(sep: &Separations) -> Vec<f32> {
    (0..sep.pixel_count())
        .map(|i| {
            let spots: f32 = sep.spots.iter().map(|s| s.data[i]).sum();
            (sep.c[i] + sep.m[i] + sep.y[i] + sep.k[i] + spots) * 100.0
        })
        .collect()
}

/// Areas over a TAC limit.
#[derive(Clone, Debug, PartialEq)]
pub struct TacHeatmap {
    pub limit: f32,
    /// 0 where TAC is within the limit, otherwise 1..=255 growing with the excess.
    pub mask: Vec<u8>,
    pub max_percent: f32,
    pub over_pixels: usize,
}

/// Builds the heat-map mask for pixels whose TAC exceeds `limit` percent.
pub fn tac_heatmap(tac: &[f32], limit: f32) -> TacHeatmap {
    let mut max = 0.0f32;
    let mut over = 0;
    let mask = tac
        .iter()
        .map(|&t| {
            max = max.max(t);
            if t > limit + 1e-3 {
                over += 1;
                // Full intensity is reached 100 points over the limit.
                (1.0 + ((t - limit) / 100.0).min(1.0) * 254.0).round() as u8
            } else {
                0
            }
        })
        .collect();
    TacHeatmap { limit, mask, max_percent: max, over_pixels: over }
}

/// Overlay for the heat map: transparent where within the limit, yellow to red above it.
pub fn heatmap_rgba(map: &TacHeatmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(map.mask.len() * 4);
    for &m in &map.mask {
        if m == 0 {
            out.extend([0, 0, 0, 0]);
        } else {
            let t = f32::from(m) / 255.0;
            out.extend([255, (255.0 * (1.0 - t)).round() as u8, 0, 160]);
        }
    }
    out
}

/// Registration colour: 100% of every process ink (Req 40.4).
pub fn is_registration(c: lamina_color::Cmyk) -> bool {
    [c.c, c.m, c.y, c.k].iter().all(|v| *v >= 0.99)
}

/// Rich black: a heavy black plus a significant amount of the other inks (Req 40.4).
pub fn is_rich_black(c: lamina_color::Cmyk) -> bool {
    c.k >= 0.9 && c.c + c.m + c.y >= 0.3 && !is_registration(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_pure_colours() {
        // red, white, transparent
        let px = [255, 0, 0, 255, 255, 255, 255, 255, 10, 20, 30, 0];
        let s = separate(&px, 3, 1, &[]).unwrap();
        assert_eq!((s.c[0], s.m[0], s.y[0], s.k[0]), (0.0, 1.0, 1.0, 0.0));
        assert_eq!(tac_percent(&s)[1], 0.0);
        assert_eq!(tac_percent(&s)[2], 0.0);
    }

    #[test]
    fn spot_plane_and_size_check() {
        let px = [0u8, 0, 0, 255];
        let s = separate(&px, 1, 1, &[SpotCoverage { name: "PMS", coverage: &[128] }]).unwrap();
        assert_eq!(s.spots[0].name, "PMS");
        assert_eq!(Separations::plane_u8(&s.k), vec![255]);
        assert_eq!(Separations::plane_u16(&s.spots[0].data), vec![32896]);
        assert!(separate(&px, 2, 1, &[]).is_err());
    }

    fn obj(cov: u8, c: f32, k: f32, overprint: bool) -> OverprintObject {
        OverprintObject { coverage: vec![cov], ink: InkValues { c, k, ..Default::default() }, overprint }
    }

    #[test]
    fn knockout_replaces_and_overprint_multiplies() {
        let ko = composite_overprint(1, 1, &[], &[obj(255, 1.0, 0.0, false), obj(255, 0.0, 1.0, false)]).unwrap();
        assert_eq!((ko.c[0], ko.k[0]), (0.0, 1.0));
        let op = composite_overprint(1, 1, &[], &[obj(255, 0.5, 0.0, false), obj(255, 0.5, 1.0, true)]).unwrap();
        assert!((op.c[0] - 0.75).abs() < 1e-6);
        assert_eq!(op.k[0], 1.0);
        let keep = composite_overprint(1, 1, &[], &[obj(255, 0.5, 0.0, false), obj(255, 0.0, 1.0, true)]).unwrap();
        assert_eq!(keep.c[0], 0.5);
        let px = preview_rgba(&op, &[]);
        assert_eq!(&px[..3], &[0, 0, 0]);
    }

    #[test]
    fn heatmap_flags_only_over_limit() {
        let h = tac_heatmap(&[100.0, 300.0, 301.0, 400.0], DEFAULT_TAC_LIMIT);
        assert_eq!(h.mask[0], 0);
        assert_eq!(h.mask[1], 0);
        assert!(h.mask[2] > 0 && h.mask[3] == 255);
        assert_eq!(h.over_pixels, 2);
        assert_eq!(h.max_percent, 400.0);
        assert_eq!(heatmap_rgba(&h).len(), 16);
    }

    #[test]
    fn registration_and_rich_black() {
        use lamina_color::Cmyk;
        assert!(is_registration(Cmyk { c: 1.0, m: 1.0, y: 1.0, k: 1.0 }));
        assert!(is_rich_black(Cmyk { c: 0.6, m: 0.4, y: 0.4, k: 1.0 }));
        assert!(!is_rich_black(Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 }));
    }
}
