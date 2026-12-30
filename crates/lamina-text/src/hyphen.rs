//! Hyphenation with the TeX (Liang) patterns of the `hyphenation` crate. Only the en-US
//! pattern set is embedded, to keep the binary small (Req 36.6).

use std::sync::OnceLock;

use hyphenation::{Hyphenator, Language, Load, Standard};

fn english() -> Option<&'static Standard> {
    static DICT: OnceLock<Option<Standard>> = OnceLock::new();
    DICT.get_or_init(|| Standard::from_embedded(Language::EnglishUS).ok()).as_ref()
}

/// Whether patterns exist for `lang` (a BCP 47 tag; `None` means English).
pub fn supports(lang: Option<&str>) -> bool {
    lang.is_none_or(|l| l.len() >= 2 && l[..2].eq_ignore_ascii_case("en"))
}

/// Byte offsets inside `text` where a hyphen may be inserted. Offsets are relative to `text`.
pub fn break_points(text: &str, lang: Option<&str>) -> Vec<usize> {
    let mut out = Vec::new();
    if !supports(lang) {
        return out;
    }
    let Some(dict) = english() else { return out };
    let mut word_start: Option<usize> = None;
    let flush = |s: usize, e: usize, out: &mut Vec<usize>| {
        let w = &text[s..e];
        if w.len() >= 5 && w.chars().all(|c| c.is_ascii_alphabetic()) {
            out.extend(dict.hyphenate(w).breaks.into_iter().map(|b| s + b));
        }
    };
    for (i, c) in text.char_indices() {
        if c.is_alphabetic() {
            word_start.get_or_insert(i);
        } else if let Some(s) = word_start.take() {
            flush(s, i, &mut out);
        }
    }
    if let Some(s) = word_start {
        flush(s, text.len(), &mut out);
    }
    out
}
