//! XMP packet with the identification schemas (`pdfxid` for PDF/X, `pdfuaid` for PDF/UA).

use crate::options::{ExportOptions, Timestamp};

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => o.push(c),
        }
    }
    o
}

/// Builds the metadata stream content.
pub(crate) fn packet(opts: &ExportOptions, now: &Timestamp) -> Vec<u8> {
    let date = now.iso();
    let mut s = String::new();
    s.push_str("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n");
    s.push_str("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n");
    s.push_str("<rdf:Description rdf:about=\"\"\n");
    s.push_str(" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n");
    s.push_str(" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"\n");
    s.push_str(" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n");
    if opts.profile.is_x() {
        s.push_str(" xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\"\n");
    }
    if opts.ua.is_some() {
        s.push_str(" xmlns:pdfuaid=\"http://www.aiim.org/pdfua/ns/id/\"\n");
    }
    s.push_str(">\n");
    s.push_str(&format!(
        " <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>\n",
        esc(&opts.title)
    ));
    if let Some(a) = &opts.author {
        s.push_str(&format!(" <dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>\n", esc(a)));
    }
    if let Some(a) = &opts.subject {
        s.push_str(&format!(
            " <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:description>\n",
            esc(a)
        ));
    }
    s.push_str(&format!(" <dc:language><rdf:Bag><rdf:li>{}</rdf:li></rdf:Bag></dc:language>\n", esc(&opts.language)));
    s.push_str(" <pdf:Producer>Lamina lamina-export</pdf:Producer>\n");
    s.push_str(" <xmp:CreatorTool>Lamina</xmp:CreatorTool>\n");
    s.push_str(&format!(" <xmp:CreateDate>{date}</xmp:CreateDate>\n <xmp:ModifyDate>{date}</xmp:ModifyDate>\n <xmp:MetadataDate>{date}</xmp:MetadataDate>\n"));
    if let Some(v) = opts.profile.gts_version() {
        s.push_str(&format!(" <pdfxid:GTS_PDFXVersion>{v}</pdfxid:GTS_PDFXVersion>\n"));
    }
    if let Some(ua) = opts.ua {
        s.push_str(&format!(" <pdfuaid:part>{}</pdfuaid:part>\n", ua.part()));
    }
    s.push_str("</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>");
    s.into_bytes()
}
