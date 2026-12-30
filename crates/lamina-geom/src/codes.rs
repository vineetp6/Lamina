//! QR code and barcode generator (Req 20).
//!
//! QR symbols come from the spec-conformant `qrcode` crate. Code 128, EAN-13 and UPC-A are
//! written from their published encodings. The output is modules merged into closed
//! rectangular [`SubPath`]s, so it is plain vector geometry.

use std::collections::HashMap;
use std::fmt;

use kurbo::Point;
use qrcode::types::QrError;
use qrcode::{Color, EcLevel, QrCode};
use serde::{Deserialize, Serialize};

use crate::{Anchor, SubPath};

/// Longest accepted input, in bytes. QR capacity is lower; this bounds the other kinds.
pub const MAX_TEXT_LEN: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeKind {
    Qr,
    Code128,
    Ean13,
    UpcA,
}

/// QR error correction level (Req 20.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EccLevel {
    L,
    #[default]
    M,
    Q,
    H,
}

impl From<EccLevel> for EcLevel {
    fn from(l: EccLevel) -> Self {
        match l {
            EccLevel::L => EcLevel::L,
            EccLevel::M => EcLevel::M,
            EccLevel::Q => EcLevel::Q,
            EccLevel::H => EcLevel::H,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeSpec {
    pub kind: CodeKind,
    pub text: String,
    /// Used by QR only.
    pub ecc: EccLevel,
    /// Side of one module in document units.
    pub module_size: f64,
    /// Bar height in modules (1D codes only).
    pub bar_height: f64,
    /// Include the quiet zone as empty margin around the symbol.
    pub quiet_zone: bool,
}

impl CodeSpec {
    pub fn new(kind: CodeKind, text: impl Into<String>) -> Self {
        Self { kind, text: text.into(), ecc: EccLevel::M, module_size: 1.0, bar_height: 40.0, quiet_zone: true }
    }

    pub fn with_ecc(mut self, ecc: EccLevel) -> Self {
        self.ecc = ecc;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeError {
    Empty,
    TooLong,
    /// A character the chosen kind cannot encode.
    InvalidChar { index: usize, ch: char },
    /// Wrong digit count for EAN-13 or UPC-A.
    BadLength { expected: &'static str, got: usize },
    /// The supplied check digit does not match the payload.
    BadCheckDigit { expected: u8 },
    /// The text does not fit in any QR version at this level.
    QrCapacity,
    InvalidSize,
}

impl fmt::Display for CodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodeError::Empty => write!(f, "enter the text to encode"),
            CodeError::TooLong => write!(f, "the text is too long"),
            CodeError::InvalidChar { index, ch } => {
                write!(f, "character {ch:?} at position {} cannot be encoded in this code type", index + 1)
            }
            CodeError::BadLength { expected, got } => write!(f, "expected {expected} digits, got {got}"),
            CodeError::BadCheckDigit { expected } => write!(f, "wrong check digit, expected {expected}"),
            CodeError::QrCapacity => write!(f, "the text does not fit in a QR code at this error correction level"),
            CodeError::InvalidSize => write!(f, "module size and bar height must be positive numbers"),
        }
    }
}

impl std::error::Error for CodeError {}

/// Generated geometry. `width` and `height` include the quiet zone when requested.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeOutput {
    pub paths: Vec<SubPath>,
    pub width: f64,
    pub height: f64,
}

/// Generate the vector paths for `spec`. Invalid input returns an error and no geometry.
pub fn generate(spec: &CodeSpec) -> Result<CodeOutput, CodeError> {
    if spec.text.is_empty() {
        return Err(CodeError::Empty);
    }
    if spec.text.len() > MAX_TEXT_LEN {
        return Err(CodeError::TooLong);
    }
    let positive = |v: f64| v.is_finite() && v > 0.0;
    if !positive(spec.module_size) || (spec.kind != CodeKind::Qr && !positive(spec.bar_height)) {
        return Err(CodeError::InvalidSize);
    }
    match spec.kind {
        CodeKind::Qr => {
            let (modules, n) = qr_modules(&spec.text, spec.ecc)?;
            let quiet = if spec.quiet_zone { 4 } else { 0 };
            Ok(grid_output(&modules, n, n, quiet, quiet, spec.module_size))
        }
        kind => {
            let bars = match kind {
                CodeKind::Code128 => code128_modules(&spec.text)?,
                CodeKind::Ean13 => ean13_modules(&ean13_digits(&spec.text)?),
                _ => ean13_modules(&upca_digits(&spec.text)?),
            };
            let quiet = match (spec.quiet_zone, kind) {
                (false, _) => 0,
                (true, CodeKind::Code128) => 10,
                (true, _) => 11,
            };
            Ok(bars_output(&bars, quiet, spec.module_size, spec.bar_height))
        }
    }
}

// ----- QR ------------------------------------------------------------------------------------

fn qr_modules(text: &str, ecc: EccLevel) -> Result<(Vec<bool>, usize), CodeError> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), ecc.into()).map_err(|e| match e {
        QrError::DataTooLong => CodeError::QrCapacity,
        _ => CodeError::InvalidChar { index: 0, ch: text.chars().next().unwrap_or(' ') },
    })?;
    let n = code.width();
    Ok((code.to_colors().into_iter().map(|c| c == Color::Dark).collect(), n))
}

// ----- Code 128 ------------------------------------------------------------------------------

/// Bar and space widths for each symbol value 0..=105, as six digits.
const CODE128_PATTERNS: [&str; 106] = [
    "212222", "222122", "222221", "121223", "121322", "131222", "122213", "122312", "132212", "221213", "221312",
    "231212", "112232", "122132", "122231", "113222", "123122", "123221", "223211", "221132", "221231", "213212",
    "223112", "312131", "311222", "321122", "321221", "312212", "322112", "322211", "212123", "212321", "232121",
    "111323", "131123", "131321", "112313", "132113", "132311", "211313", "231113", "231311", "112133", "112331",
    "132131", "113123", "113321", "133121", "313121", "211331", "231131", "213113", "213311", "213131", "311123",
    "311321", "331121", "312113", "312311", "332111", "314111", "221411", "431111", "111224", "111422", "121124",
    "121421", "141122", "141221", "112214", "112412", "122114", "122411", "142112", "142211", "241211", "221114",
    "413111", "241112", "134111", "111242", "121142", "121241", "114212", "124112", "124211", "411212", "421112",
    "421211", "212141", "214121", "412121", "111143", "111341", "131141", "114113", "114311", "411113", "411311",
    "113141", "114131", "311141", "411131", "211412", "211214", "211232",
];
const CODE128_STOP: &str = "2331112";
const START_B: usize = 104;
const START_C: usize = 105;

/// Symbol values for `text`: subset C when it is all digits with an even count, else subset B.
fn code128_symbols(text: &str) -> Result<Vec<usize>, CodeError> {
    for (index, ch) in text.chars().enumerate() {
        if !(' '..='~').contains(&ch) {
            return Err(CodeError::InvalidChar { index, ch });
        }
    }
    let bytes = text.as_bytes();
    let mut syms = Vec::with_capacity(bytes.len() + 3);
    if bytes.len() & 1 == 0 && bytes.iter().all(u8::is_ascii_digit) {
        syms.push(START_C);
        syms.extend(bytes.chunks(2).map(|p| usize::from(p[0] - b'0') * 10 + usize::from(p[1] - b'0')));
    } else {
        syms.push(START_B);
        syms.extend(bytes.iter().map(|b| usize::from(b - b' ')));
    }
    let sum: usize = syms[0] + syms.iter().skip(1).enumerate().map(|(i, v)| (i + 1) * v).sum::<usize>();
    syms.push(sum % 103);
    Ok(syms)
}

/// Run-length string to modules, starting with a bar.
fn runs_to_modules(widths: &str, out: &mut Vec<bool>) {
    let mut bar = true;
    for w in widths.bytes() {
        out.extend(std::iter::repeat_n(bar, usize::from(w - b'0')));
        bar = !bar;
    }
}

fn code128_modules(text: &str) -> Result<Vec<bool>, CodeError> {
    let syms = code128_symbols(text)?;
    let mut out = Vec::with_capacity(syms.len() * 11 + 13);
    for s in syms {
        runs_to_modules(CODE128_PATTERNS[s], &mut out);
    }
    runs_to_modules(CODE128_STOP, &mut out);
    Ok(out)
}

// ----- EAN-13 and UPC-A ----------------------------------------------------------------------

/// GS1 check digit for `payload` (the digits before the check digit). The rightmost payload
/// digit has weight 3, then 1, 3, 1, and so on.
pub fn gs1_check_digit(payload: &[u8]) -> u8 {
    let sum: u32 = payload
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| u32::from(*d) * if i % 2 == 0 { 3 } else { 1 })
        .sum();
    ((10 - sum % 10) % 10) as u8
}

fn parse_digits(text: &str) -> Result<Vec<u8>, CodeError> {
    text.chars()
        .enumerate()
        .map(|(index, ch)| ch.to_digit(10).map(|d| d as u8).filter(|_| ch.is_ascii()).ok_or(CodeError::InvalidChar { index, ch }))
        .collect()
}

/// Digits of an EAN-13 (13 digits, check digit appended when 12 are given).
fn gs1_digits(text: &str, total: usize, expected: &'static str) -> Result<Vec<u8>, CodeError> {
    let mut d = parse_digits(text)?;
    if d.len() == total - 1 {
        d.push(gs1_check_digit(&d));
    } else if d.len() == total {
        let want = gs1_check_digit(&d[..total - 1]);
        if d[total - 1] != want {
            return Err(CodeError::BadCheckDigit { expected: want });
        }
    } else {
        return Err(CodeError::BadLength { expected, got: d.len() });
    }
    Ok(d)
}

/// 13 EAN digits from 12 or 13 input digits.
pub fn ean13_digits(text: &str) -> Result<Vec<u8>, CodeError> {
    gs1_digits(text, 13, "12 or 13")
}

/// UPC-A digits as the 13 EAN digits with a leading zero, from 11 or 12 input digits.
pub fn upca_digits(text: &str) -> Result<Vec<u8>, CodeError> {
    let mut d = gs1_digits(text, 12, "11 or 12")?;
    d.insert(0, 0);
    Ok(d)
}

const EAN_L: [&str; 10] = [
    "0001101", "0011001", "0010011", "0111101", "0100011", "0110001", "0101111", "0111011", "0110111", "0001011",
];
/// Parity of the six left digits, chosen by the first digit. `true` is the G set.
const EAN_PARITY: [&str; 10] = [
    "LLLLLL", "LLGLGG", "LLGGLG", "LLGGGL", "LGLLGG", "LGGLLG", "LGGGLL", "LGLGLG", "LGLGGL", "LGGLGL",
];

fn pattern_bits(p: &str) -> impl Iterator<Item = bool> + '_ {
    p.bytes().map(|b| b == b'1')
}

/// The 95 modules of an EAN-13 symbol for 13 digits.
fn ean13_modules(d: &[u8]) -> Vec<bool> {
    let mut out = vec![true, false, true];
    let parity = EAN_PARITY[usize::from(d[0])].as_bytes();
    for (i, &digit) in d[1..7].iter().enumerate() {
        let l = EAN_L[usize::from(digit)];
        if parity[i] == b'L' {
            out.extend(pattern_bits(l));
        } else {
            // G set: the R pattern (complement of L) reversed.
            out.extend(pattern_bits(l).map(|b| !b).collect::<Vec<_>>().into_iter().rev());
        }
    }
    out.extend([false, true, false, true, false]);
    for &digit in &d[7..13] {
        out.extend(pattern_bits(EAN_L[usize::from(digit)]).map(|b| !b));
    }
    out.extend([true, false, true]);
    out
}

// ----- geometry ------------------------------------------------------------------------------

/// A closed rectangle as a four-corner sub-path.
fn rect_path(x0: f64, y0: f64, x1: f64, y1: f64) -> SubPath {
    SubPath::new(
        vec![
            Anchor::corner(Point::new(x0, y0)),
            Anchor::corner(Point::new(x1, y0)),
            Anchor::corner(Point::new(x1, y1)),
            Anchor::corner(Point::new(x0, y1)),
        ],
        true,
    )
}

/// Merge dark modules of a `w` by `h` row-major grid into the fewest axis-aligned rectangles
/// that a row-run plus identical-run-stack merge finds.
fn grid_output(modules: &[bool], w: usize, h: usize, qx: usize, qy: usize, s: f64) -> CodeOutput {
    let mut paths = Vec::new();
    // Open rectangles keyed by their x run, with the row they started on.
    let mut open: HashMap<(usize, usize), usize> = HashMap::new();
    let emit = |paths: &mut Vec<SubPath>, (x0, x1): (usize, usize), y0: usize, y1: usize| {
        paths.push(rect_path(
            (qx + x0) as f64 * s,
            (qy + y0) as f64 * s,
            (qx + x1) as f64 * s,
            (qy + y1) as f64 * s,
        ));
    };
    for y in 0..=h {
        let mut runs: Vec<(usize, usize)> = Vec::new();
        if y < h {
            let mut x = 0;
            while x < w {
                if modules[y * w + x] {
                    let start = x;
                    while x < w && modules[y * w + x] {
                        x += 1;
                    }
                    runs.push((start, x));
                } else {
                    x += 1;
                }
            }
        }
        let mut closed: Vec<((usize, usize), usize)> = open.iter().filter(|(r, _)| !runs.contains(r)).map(|(r, y0)| (*r, *y0)).collect();
        closed.sort_unstable();
        for (r, y0) in closed {
            open.remove(&r);
            emit(&mut paths, r, y0, y);
        }
        for r in runs {
            open.entry(r).or_insert(y);
        }
    }
    CodeOutput { paths, width: (w + 2 * qx) as f64 * s, height: (h + 2 * qy) as f64 * s }
}

fn bars_output(bars: &[bool], quiet: usize, s: f64, bar_height: f64) -> CodeOutput {
    let n = bars.len();
    let mut out = grid_output(bars, n, 1, quiet, 0, s);
    // Stretch the single module row to the bar height.
    let k = bar_height;
    for p in &mut out.paths {
        for a in &mut p.anchors {
            a.pos.y *= k;
        }
    }
    out.height = s * k;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    fn dark_at(out: &CodeOutput, x: f64, y: f64) -> bool {
        out.paths.iter().any(|p| crate::to_bez_path(p).contains(Point::new(x, y)))
    }

    /// Greyscale raster of the output, `scale` pixels per module (module size 1).
    fn raster(out: &CodeOutput, scale: usize) -> (usize, usize, Vec<u8>) {
        let w = out.width as usize * scale;
        let h = out.height as usize * scale;
        let mut px = vec![255u8; w * h];
        for y in 0..h {
            for x in 0..w {
                if dark_at(out, (x as f64 + 0.5) / scale as f64, (y as f64 + 0.5) / scale as f64) {
                    px[y * w + x] = 0;
                }
            }
        }
        (w, h, px)
    }

    fn decode(out: &CodeOutput) -> Vec<(rqrr::MetaData, String)> {
        let (w, h, px) = raster(out, 4);
        let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| px[y * w + x]);
        img.detect_grids().into_iter().filter_map(|g| g.decode().ok()).collect()
    }

    #[test]
    fn qr_round_trips_at_every_level() {
        for ecc in [EccLevel::L, EccLevel::M, EccLevel::Q, EccLevel::H] {
            for text in ["hello", "https://example.com/a?b=c&d=é", "0123456789"] {
                let out = generate(&CodeSpec::new(CodeKind::Qr, text).with_ecc(ecc)).unwrap();
                let got = decode(&out);
                assert_eq!(got.len(), 1, "{ecc:?} {text}");
                assert_eq!(got[0].1, text);
            }
        }
    }

    #[test]
    fn qr_level_is_applied() {
        let l = generate(&CodeSpec::new(CodeKind::Qr, "level check").with_ecc(EccLevel::L)).unwrap();
        let h = generate(&CodeSpec::new(CodeKind::Qr, "level check").with_ecc(EccLevel::H)).unwrap();
        assert_ne!(l, h);
        // rqrr numbers the levels M=0, L=1, H=2, Q=3.
        assert_eq!(decode(&l)[0].0.ecc_level, 1);
        assert_eq!(decode(&h)[0].0.ecc_level, 2);
    }

    #[test]
    fn qr_modules_are_merged() {
        let out = generate(&CodeSpec::new(CodeKind::Qr, "merge me")).unwrap();
        let (m, n) = qr_modules("merge me", EccLevel::M).unwrap();
        assert!(out.paths.len() < m.iter().filter(|b| **b).count());
        assert_eq!(out.width, (n + 8) as f64);
        assert!(out.paths.iter().all(|p| p.closed && p.anchors.len() == 4));
    }

    #[test]
    fn invalid_input_is_an_error() {
        let g = |k, t: &str| generate(&CodeSpec::new(k, t));
        assert_eq!(g(CodeKind::Qr, "").unwrap_err(), CodeError::Empty);
        assert_eq!(g(CodeKind::Qr, &"x".repeat(MAX_TEXT_LEN)).unwrap_err(), CodeError::QrCapacity);
        assert!(matches!(g(CodeKind::Code128, "tab\t").unwrap_err(), CodeError::InvalidChar { index: 3, .. }));
        assert!(matches!(g(CodeKind::Ean13, "12345").unwrap_err(), CodeError::BadLength { got: 5, .. }));
        assert!(matches!(g(CodeKind::Ean13, "12345678901a").unwrap_err(), CodeError::InvalidChar { index: 11, .. }));
        assert_eq!(g(CodeKind::Ean13, "4006381333932").unwrap_err(), CodeError::BadCheckDigit { expected: 1 });
        assert_eq!(g(CodeKind::UpcA, "036000291453").unwrap_err(), CodeError::BadCheckDigit { expected: 2 });
        let mut bad = CodeSpec::new(CodeKind::Qr, "x");
        bad.module_size = 0.0;
        assert_eq!(generate(&bad).unwrap_err(), CodeError::InvalidSize);
    }

    #[test]
    fn gs1_check_digits_match_published_examples() {
        assert_eq!(ean13_digits("400638133393").unwrap().last(), Some(&1));
        assert_eq!(ean13_digits("5901234123457").unwrap()[12], 7);
        assert_eq!(upca_digits("03600029145").unwrap()[12], 2);
        assert_eq!(upca_digits("036000291452").unwrap(), vec![0, 0, 3, 6, 0, 0, 0, 2, 9, 1, 4, 5, 2]);
    }

    #[test]
    fn ean13_layout_matches_the_standard() {
        let bits = ean13_modules(&ean13_digits("5901234123457").unwrap());
        assert_eq!(bits.len(), 95);
        let s: String = bits.iter().map(|b| if *b { '1' } else { '0' }).collect();
        // Start guard, first left digit 9 (L set), centre guard and end guard.
        assert_eq!(&s[..3], "101");
        assert_eq!(&s[3..10], "0001011");
        assert_eq!(&s[45..50], "01010");
        assert_eq!(&s[92..], "101");
        // Right digits use the complement of the L set: 7 is 1000100.
        assert_eq!(&s[85..92], "1000100");
        // UPC-A is EAN-13 with a leading zero.
        assert_eq!(ean13_modules(&upca_digits("036000291452").unwrap()), ean13_modules(&ean13_digits("0036000291452").unwrap()));
    }

    #[test]
    fn code128_patterns_are_well_formed() {
        for p in CODE128_PATTERNS {
            assert_eq!(p.bytes().map(|b| usize::from(b - b'0')).sum::<usize>(), 11);
            assert_eq!(p.len(), 6);
        }
        assert_eq!(CODE128_STOP.bytes().map(|b| usize::from(b - b'0')).sum::<usize>(), 13);
        let mut sorted = CODE128_PATTERNS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 106);
    }

    #[test]
    fn code128_checksum_and_subsets() {
        // Start B (104) + 'A' (33) * 1 = 137 mod 103.
        assert_eq!(code128_symbols("A").unwrap(), vec![104, 33, 34]);
        // Start C (105) + 12 * 1 + 34 * 2 = 185 mod 103.
        assert_eq!(code128_symbols("1234").unwrap(), vec![105, 12, 34, 82]);
        // Odd digit counts fall back to subset B.
        assert_eq!(code128_symbols("123").unwrap()[0], 104);
        // 11 modules per symbol, 13 for the stop: start, 1 data, check, stop.
        assert_eq!(code128_modules("A").unwrap().len(), 3 * 11 + 13);
    }

    #[test]
    fn barcode_output_is_bars_with_requested_size() {
        let mut spec = CodeSpec::new(CodeKind::Ean13, "5901234123457");
        spec.module_size = 2.0;
        spec.bar_height = 30.0;
        let out = generate(&spec).unwrap();
        assert_eq!(out.width, (95 + 22) as f64 * 2.0);
        assert_eq!(out.height, 60.0);
        // First guard bar starts after the 11-module quiet zone.
        assert!(dark_at(&out, 23.0, 30.0));
        assert!(!dark_at(&out, 21.0, 30.0));
        assert!(!dark_at(&out, 25.0, 30.0));
    }
}
