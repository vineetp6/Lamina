//! Glyph Picker data (Req 36.5): the glyphs of a font face with their names and code points.

use std::collections::BTreeMap;

use crate::fonts::FontFace;

/// One glyph of a face.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphEntry {
    pub glyph_id: u16,
    /// Name from the font's `post` table, or `gid<N>` when the font has none.
    pub name: String,
    /// Smallest Unicode code point that maps to this glyph, if any.
    pub codepoint: Option<u32>,
}

/// Lists every glyph of `face` in glyph id order. Returns an empty list when the font data
/// cannot be parsed.
pub fn list_glyphs(face: &FontFace) -> Vec<GlyphEntry> {
    let Some(f) = face.parse() else { return Vec::new() };
    let mut by_glyph: BTreeMap<u16, u32> = BTreeMap::new();
    if let Some(cmap) = f.tables().cmap {
        for sub in cmap.subtables.into_iter().filter(|s| s.is_unicode()) {
            sub.codepoints(|cp| {
                if let Some(gid) = sub.glyph_index(cp) {
                    let e = by_glyph.entry(gid.0).or_insert(cp);
                    *e = (*e).min(cp);
                }
            });
        }
    }
    (0..f.number_of_glyphs())
        .map(|id| GlyphEntry {
            glyph_id: id,
            name: f.glyph_name(rustybuzz::ttf_parser::GlyphId(id)).map_or_else(|| format!("gid{id}"), str::to_string),
            codepoint: by_glyph.get(&id).copied(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::global_fonts;

    #[test]
    fn lists_glyphs_with_names_and_codepoints() {
        let face = global_fonts().fallback().clone();
        let glyphs = list_glyphs(&face);
        assert!(glyphs.len() > 50);
        let a = glyphs.iter().find(|g| g.codepoint == Some(u32::from('A'))).expect("glyph for A");
        assert!(!a.name.is_empty());
        assert!(glyphs.windows(2).all(|w| w[0].glyph_id < w[1].glyph_id));
    }
}
