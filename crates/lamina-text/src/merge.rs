//! Data Merge (Req 38.3, 38.5): records from CSV or JSON are substituted into a template with
//! `{{field}}` placeholders. One output per record. A placeholder with no value in the record
//! becomes empty text and adds one report entry.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

/// One data record: field name to value. A field absent from the map is missing.
pub type Record = BTreeMap<String, String>;

/// A source file that could not be read as records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    Csv(String),
    Json(String),
    /// The caller asked to stop.
    Cancelled,
}

/// Callback for long loops: receives the progress (0..1) and returns `false` to stop.
pub type Checkpoint<'a> = &'a dyn Fn(f64) -> bool;

/// Records between two checkpoints while parsing.
const CHECK_EVERY: usize = 256;

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeError::Csv(e) => write!(f, "invalid CSV: {e}"),
            MergeError::Json(e) => write!(f, "invalid JSON: {e}"),
            MergeError::Cancelled => write!(f, "the merge was cancelled"),
        }
    }
}

impl std::error::Error for MergeError {}

/// Reads CSV with a header row. Rows shorter than the header leave their trailing fields
/// missing; extra cells are ignored. Rows with no cells at all are skipped.
pub fn parse_csv(src: &str) -> Result<Vec<Record>, MergeError> {
    parse_csv_with(src, &|_| true)
}

/// Like [`parse_csv`], and calls `checkpoint` every few hundred rows with the share of
/// `src` read. When it returns `false` the parse stops with [`MergeError::Cancelled`].
pub fn parse_csv_with(src: &str, checkpoint: Checkpoint<'_>) -> Result<Vec<Record>, MergeError> {
    let total = src.len().max(1) as f64;
    let mut rd = csv::ReaderBuilder::new().flexible(true).from_reader(src.trim_start_matches('\u{feff}').as_bytes());
    let headers: Vec<String> =
        rd.headers().map_err(|e| MergeError::Csv(e.to_string()))?.iter().map(|h| h.trim().to_owned()).collect();
    let mut out = Vec::new();
    for row in rd.records() {
        let row = row.map_err(|e| MergeError::Csv(e.to_string()))?;
        if out.len() % CHECK_EVERY == 0 && !checkpoint(row.position().map_or(0, |p| p.byte()) as f64 / total) {
            return Err(MergeError::Cancelled);
        }
        if row.iter().all(str::is_empty) {
            continue;
        }
        let mut rec = Record::new();
        for (h, v) in headers.iter().zip(row.iter()) {
            if !h.is_empty() {
                rec.insert(h.clone(), v.to_owned());
            }
        }
        out.push(rec);
    }
    Ok(out)
}

/// Reads JSON: an array of objects (or one object). Strings are used as they are, numbers and
/// booleans as their text, nested values as JSON text. `null` counts as missing.
pub fn parse_json(src: &str) -> Result<Vec<Record>, MergeError> {
    parse_json_with(src, &|_| true)
}

/// Like [`parse_json`], and calls `checkpoint` before the document is parsed and every few
/// hundred records after that. When it returns `false` the parse stops with
/// [`MergeError::Cancelled`].
pub fn parse_json_with(src: &str, checkpoint: Checkpoint<'_>) -> Result<Vec<Record>, MergeError> {
    use serde_json::Value;
    if !checkpoint(0.0) {
        return Err(MergeError::Cancelled);
    }
    let v: Value = serde_json::from_str(src).map_err(|e| MergeError::Json(e.to_string()))?;
    let items = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        _ => return Err(MergeError::Json("expected an array of objects".into())),
    };
    let count = items.len().max(1) as f64;
    items
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            if i % CHECK_EVERY == 0 && !checkpoint(0.5 + 0.5 * i as f64 / count) {
                return Err(MergeError::Cancelled);
            }
            let Value::Object(map) = item else {
                return Err(MergeError::Json("every record must be an object".into()));
            };
            Ok(map
                .into_iter()
                .filter_map(|(k, v)| {
                    let s = match v {
                        Value::Null => return None,
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    Some((k, s))
                })
                .collect())
        })
        .collect()
}

/// A piece of a parsed template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    Literal(String),
    Field(String),
}

/// Splits a template at `{{field}}` placeholders. The field name is trimmed; an empty name or
/// an unclosed `{{` stays literal text.
pub fn parse_template(template: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        let after = &rest[open + 2..];
        match after.find("}}") {
            Some(close) if !after[..close].trim().is_empty() && !after[..close].contains("{{") => {
                lit.push_str(&rest[..open]);
                if !lit.is_empty() {
                    out.push(Segment::Literal(std::mem::take(&mut lit)));
                }
                out.push(Segment::Field(after[..close].trim().to_owned()));
                rest = &after[close + 2..];
            }
            _ => {
                lit.push_str(&rest[..open + 2]);
                rest = after;
            }
        }
    }
    lit.push_str(rest);
    if !lit.is_empty() {
        out.push(Segment::Literal(lit));
    }
    out
}

/// Names of the fields a template uses, in order of first use.
pub fn placeholders(template: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for s in parse_template(template) {
        if let Segment::Field(f) = s {
            if !seen.contains(&f) {
                seen.push(f);
            }
        }
    }
    seen
}

/// One replaced placeholder: its byte range in the template and the range of its value in the output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// A template filled from one record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Substitution {
    pub text: String,
    pub edits: Vec<Edit>,
    /// Placeholders with no value, one per occurrence.
    pub missing: Vec<String>,
}

/// Fills `template` from `record`. Missing fields give empty text.
pub fn substitute(template: &str, record: &Record) -> Substitution {
    let mut text = String::new();
    let mut edits = Vec::new();
    let mut missing = Vec::new();
    let mut old_pos = 0;
    for seg in parse_template(template) {
        match seg {
            Segment::Literal(l) => {
                old_pos += l.len();
                text.push_str(&l);
            }
            Segment::Field(f) => {
                // The original placeholder text is found again so surrounding spaces count.
                let start = old_pos;
                let end = start + original_len(&template[start..]);
                let value = record.get(&f);
                if value.is_none() {
                    missing.push(f);
                }
                let at = text.len();
                text.push_str(value.map_or("", String::as_str));
                edits.push(Edit { old: start..end, new: at..text.len() });
                old_pos = end;
            }
        }
    }
    Substitution { text, edits, missing }
}

/// Length of the `{{ ... }}` placeholder at the start of `s`.
fn original_len(s: &str) -> usize {
    s.find("}}").map_or(s.len(), |i| i + 2)
}

/// Maps a byte offset in the template to the output. Offsets inside a placeholder go to the
/// start of its value.
pub fn map_offset(edits: &[Edit], p: usize) -> usize {
    let mut delta: isize = 0;
    for e in edits {
        if p >= e.old.end {
            delta = e.new.end as isize - e.old.end as isize;
        } else if p <= e.old.start {
            break;
        } else {
            return e.new.start;
        }
    }
    (p as isize + delta) as usize
}

/// One missing value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportEntry {
    /// Index of the record.
    pub record: usize,
    pub field: String,
}

/// Result of merging one template with all records.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct MergeOutput {
    /// One text per record, in record order.
    pub texts: Vec<String>,
    pub report: Vec<ReportEntry>,
}

/// Merges `template` with every record: one output per record, one report entry for each
/// placeholder that has no value (Req 38.3, 38.5).
pub fn merge(template: &str, records: &[Record]) -> MergeOutput {
    let mut out = MergeOutput::default();
    for (i, r) in records.iter().enumerate() {
        let s = substitute(template, r);
        out.report.extend(s.missing.into_iter().map(|field| ReportEntry { record: i, field }));
        out.texts.push(s.text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(pairs: &[(&str, &str)]) -> Record {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn csv_records_use_header_names() {
        let r = parse_csv("name,city\nAda,London\nGrace\n\n").unwrap();
        assert_eq!(r, vec![rec(&[("name", "Ada"), ("city", "London")]), rec(&[("name", "Grace")])]);
    }

    #[test]
    fn json_records_accept_scalars_and_skip_null() {
        let r = parse_json(r#"[{"a":"x","n":3,"b":true,"z":null}]"#).unwrap();
        assert_eq!(r, vec![rec(&[("a", "x"), ("n", "3"), ("b", "true")])]);
        assert!(parse_json("[1]").is_err());
        assert!(parse_json("{").is_err());
    }

    #[test]
    fn merge_gives_one_output_per_record_and_reports_missing() {
        let records = vec![rec(&[("name", "Ada")]), rec(&[("name", "Bo"), ("city", "Rome")]), rec(&[])];
        let out = merge("Hi {{name}} from {{ city }}, {{name}}!", &records);
        assert_eq!(out.texts, vec!["Hi Ada from , Ada!", "Hi Bo from Rome, Bo!", "Hi  from , !"]);
        let missing: Vec<_> = out.report.iter().map(|e| (e.record, e.field.as_str())).collect();
        assert_eq!(missing, vec![(0, "city"), (2, "name"), (2, "city"), (2, "name")]);
    }

    #[test]
    fn malformed_placeholders_stay_literal() {
        let out = merge("a {{ }} b {{x", &[rec(&[])]);
        assert_eq!(out.texts, vec!["a {{ }} b {{x"]);
        assert!(out.report.is_empty());
    }

    #[test]
    fn offsets_follow_substitution() {
        let s = substitute("ab{{x}}cd", &rec(&[("x", "WXYZ")]));
        assert_eq!(s.text, "abWXYZcd");
        assert_eq!(map_offset(&s.edits, 2), 2);
        assert_eq!(map_offset(&s.edits, 4), 2);
        assert_eq!(map_offset(&s.edits, 7), 6);
        assert_eq!(map_offset(&s.edits, 9), 8);
    }

    #[test]
    fn checkpoint_stops_csv_and_json_parsing() {
        assert_eq!(parse_csv_with("a\n1\n2\n", &|_| false), Err(MergeError::Cancelled));
        assert_eq!(parse_json_with("[{\"a\":\"1\"}]", &|_| false), Err(MergeError::Cancelled));
        assert_eq!(parse_csv_with("a\n1\n", &|_| true), parse_csv("a\n1\n"));
        assert_eq!(parse_json_with("[{\"a\":1}]", &|f| f <= 1.0), parse_json("[{\"a\":1}]"));
    }

    #[test]
    fn placeholders_are_listed_once() {
        assert_eq!(placeholders("{{a}} {{b}} {{a}}"), vec!["a", "b"]);
    }
}
