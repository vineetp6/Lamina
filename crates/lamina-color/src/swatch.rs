//! Open swatch books: JSON, authored by us, no trademarked names (Req 21.2, 21.3, 21.4, 57.1).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::space::{cmyk_to_rgb, lab_to_rgb, rgb_to_lab, Cmyk, Lab, Rgb};

/// Current `version` written to book files.
pub const BOOK_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwatchKind {
    Process,
    Spot,
}

/// One book entry. Every entry stores a Lab (D50) value and a CMYK value; for spot colours the
/// CMYK value is the fallback used when the spot ink is unavailable (Req 21.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BookSwatch {
    pub name: String,
    pub kind: SwatchKind,
    pub lab: Lab,
    pub cmyk: Cmyk,
}

impl BookSwatch {
    /// Spot swatch from a Lab value; the CMYK fallback comes from the generic conversion.
    pub fn spot_from_lab(name: &str, lab: Lab) -> Self {
        let cmyk = crate::space::rgb_to_cmyk(lab_to_rgb(lab).clamped());
        Self { name: name.into(), kind: SwatchKind::Spot, lab, cmyk }
    }

    /// Spot swatch from CMYK values; the Lab value comes from the generic conversion.
    pub fn spot_from_cmyk(name: &str, cmyk: Cmyk) -> Self {
        let lab = rgb_to_lab(cmyk_to_rgb(cmyk));
        Self { name: name.into(), kind: SwatchKind::Spot, lab, cmyk }
    }

    /// Screen colour (sRGB, clamped) derived from the Lab value.
    pub fn to_rgb(&self) -> Rgb {
        lab_to_rgb(self.lab).clamped()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SwatchBook {
    pub version: u32,
    pub name: String,
    pub swatches: Vec<BookSwatch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookError {
    /// The text is not valid book JSON.
    Parse(String),
    UnsupportedVersion(u32),
    /// A swatch has an empty name, a non-finite or out-of-range value.
    InvalidSwatch(String),
}

impl fmt::Display for BookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BookError::Parse(e) => write!(f, "invalid swatch book: {e}"),
            BookError::UnsupportedVersion(v) => write!(f, "unsupported swatch book version {v}"),
            BookError::InvalidSwatch(n) => write!(f, "invalid swatch \"{n}\""),
        }
    }
}

impl std::error::Error for BookError {}

fn valid(s: &BookSwatch) -> bool {
    let unit = |v: f64| (0.0..=1.0).contains(&v);
    !s.name.trim().is_empty()
        && [s.lab.l, s.lab.a, s.lab.b].iter().all(|v| v.is_finite())
        && (0.0..=100.0).contains(&s.lab.l)
        && [s.cmyk.c, s.cmyk.m, s.cmyk.y, s.cmyk.k].iter().all(|v| unit(*v))
}

impl SwatchBook {
    pub fn new(name: impl Into<String>, swatches: Vec<BookSwatch>) -> Self {
        Self { version: BOOK_VERSION, name: name.into(), swatches }
    }

    /// Pretty-printed JSON.
    pub fn export_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Parses and validates a book. Importing the output of [`export_json`](Self::export_json)
    /// gives an equal book.
    pub fn import_json(text: &str) -> Result<Self, BookError> {
        let book: SwatchBook = serde_json::from_str(text).map_err(|e| BookError::Parse(e.to_string()))?;
        if book.version != BOOK_VERSION {
            return Err(BookError::UnsupportedVersion(book.version));
        }
        if let Some(bad) = book.swatches.iter().find(|s| !valid(s)) {
            return Err(BookError::InvalidSwatch(bad.name.clone()));
        }
        Ok(book)
    }
}

fn lab(l: f64, a: f64, b: f64) -> Lab {
    Lab { l, a, b }
}

fn cmyk(c: f64, m: f64, y: f64, k: f64) -> Cmyk {
    Cmyk { c, m, y, k }
}

/// The books shipped with Lamina: a Lab spot book and a CMYK spot book. All names are our own.
pub fn builtin_books() -> Vec<SwatchBook> {
    let lab_book = [
        ("Ember", lab(52.0, 68.0, 52.0)),
        ("Marigold", lab(82.0, 12.0, 82.0)),
        ("Fern", lab(58.0, -52.0, 40.0)),
        ("Lagoon", lab(62.0, -38.0, -22.0)),
        ("Harbor", lab(38.0, 8.0, -52.0)),
        ("Plum", lab(34.0, 48.0, -34.0)),
        ("Blush", lab(78.0, 28.0, 8.0)),
        ("Slate", lab(45.0, -2.0, -8.0)),
        ("Sand", lab(80.0, 3.0, 22.0)),
        ("Graphite", lab(22.0, 0.0, 0.0)),
    ]
    .into_iter()
    .map(|(n, l)| BookSwatch::spot_from_lab(&format!("Lamina Lab {n}"), l))
    .collect();
    let cmyk_book = [
        ("Cherry", cmyk(0.05, 1.0, 0.85, 0.05)),
        ("Tangerine", cmyk(0.0, 0.6, 1.0, 0.0)),
        ("Lemon", cmyk(0.0, 0.05, 0.95, 0.0)),
        ("Meadow", cmyk(0.65, 0.0, 0.95, 0.05)),
        ("Teal", cmyk(1.0, 0.1, 0.45, 0.2)),
        ("Sky", cmyk(0.6, 0.15, 0.0, 0.0)),
        ("Indigo", cmyk(1.0, 0.85, 0.0, 0.1)),
        ("Orchid", cmyk(0.45, 0.85, 0.0, 0.0)),
        ("Clay", cmyk(0.2, 0.55, 0.65, 0.25)),
        ("Charcoal", cmyk(0.0, 0.0, 0.0, 0.85)),
    ]
    .into_iter()
    .map(|(n, c)| BookSwatch::spot_from_cmyk(&format!("Lamina CMYK {n}"), c))
    .collect();
    vec![SwatchBook::new("Lamina Spot Lab", lab_book), SwatchBook::new("Lamina Spot CMYK", cmyk_book)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_books_round_trip_and_are_untrademarked() {
        let books = builtin_books();
        assert_eq!(books.len(), 2);
        for b in &books {
            assert!(!b.swatches.is_empty());
            assert_eq!(SwatchBook::import_json(&b.export_json()).as_ref(), Ok(b));
            for s in &b.swatches {
                assert_eq!(s.kind, SwatchKind::Spot);
                assert!(!s.name.to_lowercase().contains("pantone"));
                assert!(valid(s), "{}", s.name);
            }
        }
    }

    #[test]
    fn import_rejects_bad_input() {
        assert!(matches!(SwatchBook::import_json("nope"), Err(BookError::Parse(_))));
        let mut b = builtin_books().remove(0);
        b.version = 9;
        assert_eq!(SwatchBook::import_json(&b.export_json()), Err(BookError::UnsupportedVersion(9)));
        let mut b = builtin_books().remove(0);
        b.swatches[0].cmyk.c = 2.0;
        assert!(matches!(SwatchBook::import_json(&b.export_json()), Err(BookError::InvalidSwatch(_))));
    }
}
