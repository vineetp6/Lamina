//! Embedded subset fonts: Type 0 composite fonts with an Identity-H encoding, a ToUnicode map
//! and a subsetted TrueType (`FontFile2`) or CFF (`FontFile3`) program.

use std::collections::BTreeMap;
use std::sync::Arc;

use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Filter, Name, Pdf, Rect, Ref, Str};
use subsetter::GlyphRemapper;
use ttf_parser::{Face, GlyphId, RawFace, Tag};

use lamina_text::FontFace;

/// Compresses a stream with zlib.
pub(crate) fn deflate(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

/// Object ids of one font.
pub(crate) struct FontRefs {
    pub type0: Ref,
    pub cid: Ref,
    pub descriptor: Ref,
    pub file: Ref,
    pub to_unicode: Ref,
}

/// A font face with the glyphs that the document uses.
pub(crate) struct FontEntry {
    pub face: Arc<FontFace>,
    /// Resource name, `F1`, `F2`, ...
    pub name: String,
    pub refs: FontRefs,
    remap: GlyphRemapper,
    /// Original glyph ids in the order they were assigned a new id.
    used: Vec<u16>,
    unicode: BTreeMap<u16, String>,
}

impl FontEntry {
    pub fn new(face: Arc<FontFace>, name: String, refs: FontRefs) -> Self {
        let mut e = Self { face, name, refs, remap: GlyphRemapper::new(), used: Vec::new(), unicode: BTreeMap::new() };
        e.encode(0);
        e
    }

    /// The id the glyph has in the subset, which is also its CID.
    pub fn encode(&mut self, old: u16) -> u16 {
        if let Some(n) = self.remap.get(old) {
            return n;
        }
        self.used.push(old);
        self.remap.remap(old)
    }

    /// Records the text a glyph stands for. The first text recorded wins.
    pub fn note_text(&mut self, old: u16, text: &str) {
        if !text.is_empty() {
            self.unicode.entry(old).or_insert_with(|| text.to_string());
        }
    }
}

fn subset_tag(face_id: u64, used: &[u16]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ face_id;
    for g in used {
        h = (h ^ u64::from(*g)).wrapping_mul(0x100_0000_01b3);
    }
    (0..6)
        .map(|_| {
            let c = (b'A' + (h % 26) as u8) as char;
            h /= 26;
            c
        })
        .collect()
}

fn ps_name(family: &str) -> String {
    let s: String = family.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if s.is_empty() {
        "Font".into()
    } else {
        s
    }
}

/// Writes the font objects. Returns the PostScript name of the subset.
pub(crate) fn write_font(pdf: &mut Pdf, e: &FontEntry) -> Result<String, String> {
    let data = e.face.data();
    let sub = subsetter::subset(data, e.face.index, &e.remap).map_err(|err| format!("could not subset font \"{}\": {err}", e.face.family))?;
    let raw_orig = RawFace::parse(data, e.face.index).map_err(|_| format!("font \"{}\" cannot be parsed", e.face.family))?;
    let is_cff = raw_orig.table(Tag::from_bytes(b"CFF ")).is_some();
    let face = Face::parse(data, e.face.index).map_err(|_| format!("font \"{}\" cannot be parsed", e.face.family))?;
    let upem = f32::from(face.units_per_em().max(1));
    let k = 1000.0 / upem;

    let base = format!("{}+{}", subset_tag(e.face.id, &e.used), ps_name(&e.face.family));
    let base_name = Name(base.as_bytes());

    // Font program.
    let (program, cff) = if is_cff {
        let sub_raw = RawFace::parse(&sub, 0).map_err(|_| "the subsetted CFF font cannot be parsed".to_string())?;
        let table = sub_raw.table(Tag::from_bytes(b"CFF ")).ok_or("the subsetted font has no CFF table")?;
        (table.to_vec(), true)
    } else {
        (sub, false)
    };
    let packed = deflate(&program);
    {
        let mut s = pdf.stream(e.refs.file, &packed);
        s.filter(Filter::FlateDecode);
        if cff {
            s.pair(Name(b"Subtype"), Name(b"CIDFontType0C"));
        } else {
            s.pair(Name(b"Length1"), program.len() as i32);
        }
    }

    // Descriptor.
    let bb = face.global_bounding_box();
    let mut flags = FontFlags::NON_SYMBOLIC;
    if face.is_italic() {
        flags |= FontFlags::ITALIC;
    }
    if face.is_monospaced() {
        flags |= FontFlags::FIXED_PITCH;
    }
    {
        let mut d = pdf.font_descriptor(e.refs.descriptor);
        d.name(base_name)
            .flags(flags)
            .bbox(Rect::new(f32::from(bb.x_min) * k, f32::from(bb.y_min) * k, f32::from(bb.x_max) * k, f32::from(bb.y_max) * k))
            .italic_angle(face.italic_angle())
            .ascent(f32::from(face.ascender()) * k)
            .descent(f32::from(face.descender()) * k)
            .cap_height(face.capital_height().map_or(f32::from(face.ascender()) * k * 0.7, |c| f32::from(c) * k))
            .stem_v(80.0);
        if cff {
            d.font_file3(e.refs.file);
        } else {
            d.font_file2(e.refs.file);
        }
    }

    // CID font with widths.
    {
        let mut cid = pdf.cid_font(e.refs.cid);
        cid.subtype(if cff { CidFontType::Type0 } else { CidFontType::Type2 });
        cid.base_font(base_name);
        cid.system_info(SystemInfo { registry: Str(b"Adobe"), ordering: Str(b"Identity"), supplement: 0 });
        cid.font_descriptor(e.refs.descriptor);
        cid.default_width(0.0);
        {
            let mut w = cid.widths();
            for old in &e.used {
                if let Some(new) = e.remap.get(*old) {
                    let adv = face.glyph_hor_advance(GlyphId(*old)).unwrap_or(0);
                    w.consecutive(new, [f32::from(adv) * k]);
                }
            }
        }
        if !cff {
            cid.cid_to_gid_map_predefined(Name(b"Identity"));
        }
    }

    // Type 0 wrapper.
    {
        let mut t0 = pdf.type0_font(e.refs.type0);
        t0.base_font(base_name);
        t0.encoding_predefined(Name(b"Identity-H"));
        t0.descendant_font(e.refs.cid);
        t0.to_unicode(e.refs.to_unicode);
    }

    // ToUnicode.
    let mut cmap = UnicodeCmap::new(Name(b"Adobe-Identity-UCS"), SystemInfo { registry: Str(b"Adobe"), ordering: Str(b"UCS"), supplement: 0 });
    for (old, text) in &e.unicode {
        if let Some(new) = e.remap.get(*old) {
            cmap.pair_with_multiple(new, text.chars());
        }
    }
    let buf = cmap.finish();
    let packed = deflate(buf.as_slice());
    pdf.stream(e.refs.to_unicode, &packed).filter(Filter::FlateDecode);
    Ok(base)
}
