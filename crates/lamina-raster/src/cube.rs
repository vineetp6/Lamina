//! Strict `.cube` 3D LUT parser and trilinear sampler (Req 27.1, 27.4).
//!
//! Accepted syntax (Adobe/Resolve `.cube`): `#` comments, `TITLE "..."`, `LUT_3D_SIZE n`,
//! `DOMAIN_MIN r g b`, `DOMAIN_MAX r g b`, then exactly `n^3` lines of three floats with the
//! red index varying fastest. Anything else is an error carrying its 1-based line number:
//! unknown keywords, `LUT_1D_SIZE`, duplicated headers, data before `LUT_3D_SIZE`, wrong
//! value counts, non-finite numbers, an empty domain and a wrong number of data rows.

use std::fmt;

use lamina_scene::{Lut3d, MAX_LUT_SIZE};

/// Why a `.cube` file was rejected. `line` is 1-based, or 0 for whole-file problems.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CubeError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for CubeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "invalid .cube file: {}", self.message)
        } else {
            write!(f, "invalid .cube file, line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for CubeError {}

fn err<T>(line: usize, message: impl Into<String>) -> Result<T, CubeError> {
    Err(CubeError { line, message: message.into() })
}

fn parse_floats<const N: usize>(line: usize, toks: &[&str]) -> Result<[f32; N], CubeError> {
    if toks.len() != N {
        return err(line, format!("expected {N} numbers, found {}", toks.len()));
    }
    let mut out = [0.0; N];
    for (o, t) in out.iter_mut().zip(toks) {
        let v: f32 = t.parse().map_err(|_| CubeError { line, message: format!("'{t}' is not a number") })?;
        if !v.is_finite() {
            return err(line, format!("'{t}' is not finite"));
        }
        *o = v;
    }
    Ok(out)
}

/// Parses a `.cube` file.
pub fn parse_cube(text: &str) -> Result<Lut3d, CubeError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut title: Option<String> = None;
    let mut size: Option<u32> = None;
    let mut dmin: Option<[f32; 3]> = None;
    let mut dmax: Option<[f32; 3]> = None;
    let mut data: Vec<f32> = Vec::new();
    let mut rows = 0usize;
    let mut last_line = 0usize;

    for (i, raw) in text.lines().enumerate() {
        let ln = i + 1;
        last_line = ln;
        let body = raw.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let first = body.chars().next().unwrap_or(' ');
        if first.is_ascii_alphabetic() {
            let mut it = body.split_whitespace();
            let key = it.next().unwrap_or("");
            let rest: Vec<&str> = it.collect();
            if size.is_some() && rows > 0 {
                return err(ln, format!("header '{key}' after table data"));
            }
            match key {
                "TITLE" => {
                    if title.is_some() {
                        return err(ln, "duplicate TITLE");
                    }
                    let arg = body[key.len()..].trim();
                    if arg.len() < 2 || !arg.starts_with('"') || !arg.ends_with('"') {
                        return err(ln, "TITLE needs a quoted string");
                    }
                    title = Some(arg[1..arg.len() - 1].to_string());
                }
                "LUT_3D_SIZE" => {
                    if size.is_some() {
                        return err(ln, "duplicate LUT_3D_SIZE");
                    }
                    let [v] = rest.as_slice() else {
                        return err(ln, "LUT_3D_SIZE needs one integer");
                    };
                    let n: u32 = v.parse().map_err(|_| CubeError { line: ln, message: format!("'{v}' is not an integer") })?;
                    if !(2..=MAX_LUT_SIZE).contains(&n) {
                        return err(ln, format!("LUT_3D_SIZE must be within 2..={MAX_LUT_SIZE}"));
                    }
                    size = Some(n);
                    data.reserve((n as usize).pow(3) * 3);
                }
                "LUT_1D_SIZE" => return err(ln, "1D LUTs are not supported"),
                "DOMAIN_MIN" => {
                    if dmin.is_some() {
                        return err(ln, "duplicate DOMAIN_MIN");
                    }
                    dmin = Some(parse_floats::<3>(ln, &rest)?);
                }
                "DOMAIN_MAX" => {
                    if dmax.is_some() {
                        return err(ln, "duplicate DOMAIN_MAX");
                    }
                    dmax = Some(parse_floats::<3>(ln, &rest)?);
                }
                _ => return err(ln, format!("unknown keyword '{key}'")),
            }
            continue;
        }
        let Some(n) = size else {
            return err(ln, "table data before LUT_3D_SIZE");
        };
        let toks: Vec<&str> = body.split_whitespace().collect();
        let row = parse_floats::<3>(ln, &toks)?;
        if rows == (n as usize).pow(3) {
            return err(ln, "more table rows than LUT_3D_SIZE^3");
        }
        data.extend_from_slice(&row);
        rows += 1;
    }

    let Some(size) = size else {
        return err(0, "missing LUT_3D_SIZE");
    };
    let expected = (size as usize).pow(3);
    if rows != expected {
        return err(last_line.max(1), format!("expected {expected} table rows, found {rows}"));
    }
    let domain_min = dmin.unwrap_or([0.0; 3]);
    let domain_max = dmax.unwrap_or([1.0; 3]);
    if (0..3).any(|i| domain_max[i] <= domain_min[i]) {
        return err(0, "DOMAIN_MAX must be above DOMAIN_MIN on every channel");
    }
    Ok(Lut3d { title, size, domain_min, domain_max, data })
}

/// Samples the LUT with trilinear interpolation. Input is clamped to the LUT domain.
pub fn sample_lut(lut: &Lut3d, rgb: [f32; 3]) -> [f32; 3] {
    let n = lut.size as usize;
    let last = (n - 1) as f32;
    let mut idx0 = [0usize; 3];
    let mut idx1 = [0usize; 3];
    let mut f = [0.0f32; 3];
    for c in 0..3 {
        let span = lut.domain_max[c] - lut.domain_min[c];
        let t = ((rgb[c] - lut.domain_min[c]) / span).clamp(0.0, 1.0) * last;
        let lo = (t.floor() as usize).min(n - 1);
        idx0[c] = lo;
        idx1[c] = (lo + 1).min(n - 1);
        f[c] = t - lo as f32;
    }
    let at = |r: usize, g: usize, b: usize, ch: usize| lut.data[((b * n + g) * n + r) * 3 + ch];
    let mut out = [0.0f32; 3];
    for (ch, o) in out.iter_mut().enumerate() {
        let c00 = at(idx0[0], idx0[1], idx0[2], ch) * (1.0 - f[0]) + at(idx1[0], idx0[1], idx0[2], ch) * f[0];
        let c10 = at(idx0[0], idx1[1], idx0[2], ch) * (1.0 - f[0]) + at(idx1[0], idx1[1], idx0[2], ch) * f[0];
        let c01 = at(idx0[0], idx0[1], idx1[2], ch) * (1.0 - f[0]) + at(idx1[0], idx0[1], idx1[2], ch) * f[0];
        let c11 = at(idx0[0], idx1[1], idx1[2], ch) * (1.0 - f[0]) + at(idx1[0], idx1[1], idx1[2], ch) * f[0];
        let c0 = c00 * (1.0 - f[1]) + c10 * f[1];
        let c1 = c01 * (1.0 - f[1]) + c11 * f[1];
        *o = c0 * (1.0 - f[2]) + c1 * f[2];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: u32) -> String {
        let mut s = format!("# c\nTITLE \"t\"\nLUT_3D_SIZE {size}\n");
        let l = Lut3d::identity(size);
        for t in l.data.chunks(3) {
            s += &format!("{} {} {}\n", t[0], t[1], t[2]);
        }
        s
    }

    #[test]
    fn parses_identity_and_samples() {
        let l = parse_cube(&cube(3)).unwrap();
        assert_eq!(l.title.as_deref(), Some("t"));
        assert_eq!(l, { let mut i = Lut3d::identity(3); i.title = Some("t".into()); i });
        let o = sample_lut(&l, [0.3, 0.6, 0.9]);
        for (a, b) in o.iter().zip([0.3, 0.6, 0.9]) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn rejects_malformed_with_line_numbers() {
        let e = parse_cube("LUT_3D_SIZE 2\n0 0 0\n0 0\n").unwrap_err();
        assert_eq!(e.line, 3);
        assert_eq!(parse_cube("0 0 0\n").unwrap_err().line, 1);
        assert_eq!(parse_cube("FOO 1\n").unwrap_err().line, 1);
        assert!(parse_cube("LUT_3D_SIZE 2\n0 0 0\n").is_err());
        assert!(parse_cube(&(cube(2) + "1 1 1\n")).is_err());
        assert!(parse_cube("LUT_1D_SIZE 4\n").is_err());
        assert!(parse_cube("LUT_3D_SIZE 1\n").is_err());
        assert!(parse_cube(&cube(2).replace("0 0 0", "0 x 0")).is_err());
        assert!(parse_cube("").is_err());
        let bad_domain = format!("DOMAIN_MIN 1 1 1\nDOMAIN_MAX 0 0 0\n{}", cube(2));
        assert!(parse_cube(&bad_domain).is_err());
    }
}
