//! Minimal JSON reader and writer for the token importers and exporters.
//!
//! The reader keeps the byte offset of every value and the key order of every object, so a
//! schema error can be reported with its line and column (Req 45.5). The writer prints
//! objects in the order given, which keeps the exported files deterministic.

/// A parsed JSON value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Val {
    Null,
    Bool(bool),
    /// The number as written, so `f32` and `f64` readers each parse the original text.
    Num(String),
    Str(String),
    Arr(Vec<Node>),
    Obj(Vec<(String, Node)>),
}

/// A value and the byte offset where it starts in the source (0 for built values).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Node {
    pub pos: usize,
    pub val: Val,
}

impl Node {
    pub fn new(val: Val) -> Self {
        Self { pos: 0, val }
    }
    pub fn str(s: impl Into<String>) -> Self {
        Self::new(Val::Str(s.into()))
    }
    pub fn num(n: f64) -> Self {
        Self::new(Val::Num(fmt_f64(n)))
    }
    pub fn num_f32(n: f32) -> Self {
        Self::new(Val::Num(if n.is_finite() { n.to_string() } else { "0".into() }))
    }
    pub fn uint(n: u64) -> Self {
        Self::new(Val::Num(n.to_string()))
    }
    pub fn arr(items: Vec<Node>) -> Self {
        Self::new(Val::Arr(items))
    }
    pub fn obj(entries: Vec<(&str, Node)>) -> Self {
        Self::new(Val::Obj(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
    }
    pub fn get(&self, key: &str) -> Option<&Node> {
        match &self.val {
            Val::Obj(e) => e.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

pub(crate) fn fmt_f64(n: f64) -> String {
    if n.is_finite() {
        n.to_string()
    } else {
        "0".into()
    }
}

/// A syntax error with the JSON path of the value being read and the byte offset.
#[derive(Debug)]
pub(crate) struct SyntaxError {
    pub path: String,
    pub offset: usize,
    pub message: String,
}

/// Line and column (both 1-based, the column counts characters) of a byte offset.
pub(crate) fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let bytes = src.as_bytes();
    let end = offset.min(bytes.len());
    let before = &bytes[..end];
    let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
    let start = before.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let col = before[start..].iter().filter(|&&b| b & 0xC0 != 0x80).count() + 1;
    (line, col)
}

const MAX_DEPTH: usize = 128;

enum Seg {
    Key(String),
    Idx(usize),
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    path: Vec<Seg>,
}

pub(crate) fn parse(src: &str) -> Result<Node, SyntaxError> {
    let mut p = Parser { s: src.as_bytes(), i: 0, path: Vec::new() };
    if p.s.starts_with(&[0xEF, 0xBB, 0xBF]) {
        p.i = 3;
    }
    let v = p.value()?;
    p.ws();
    if p.i < p.s.len() {
        return p.err("unexpected characters after the top-level value");
    }
    Ok(v)
}

impl Parser<'_> {
    fn err<T>(&self, message: impl Into<String>) -> Result<T, SyntaxError> {
        let mut path = String::from("$");
        for s in &self.path {
            match s {
                Seg::Key(k) => {
                    path.push('.');
                    path.push_str(k);
                }
                Seg::Idx(i) => path.push_str(&format!("[{i}]")),
            }
        }
        Err(SyntaxError { path, offset: self.i, message: message.into() })
    }

    fn ws(&mut self) {
        while matches!(self.s.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Result<Node, SyntaxError> {
        self.ws();
        let pos = self.i;
        let val = match self.s.get(self.i) {
            None => return self.err("unexpected end of input, expected a value"),
            Some(b'{') => self.object()?,
            Some(b'[') => self.array()?,
            Some(b'"') => Val::Str(self.string()?),
            Some(b't') => self.literal("true", Val::Bool(true))?,
            Some(b'f') => self.literal("false", Val::Bool(false))?,
            Some(b'n') => self.literal("null", Val::Null)?,
            Some(b'-' | b'0'..=b'9') => self.number()?,
            Some(_) => return self.err("unexpected character, expected a value"),
        };
        Ok(Node { pos, val })
    }

    fn literal(&mut self, word: &str, v: Val) -> Result<Val, SyntaxError> {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(v)
        } else {
            self.err(format!("invalid literal, expected {word}"))
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.i;
        while matches!(self.s.get(self.i), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        self.i - start
    }

    fn number(&mut self) -> Result<Val, SyntaxError> {
        let start = self.i;
        if self.s[self.i] == b'-' {
            self.i += 1;
        }
        match self.s.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return self.err("invalid number, expected a digit"),
        }
        if self.s.get(self.i) == Some(&b'.') {
            self.i += 1;
            if self.digits() == 0 {
                return self.err("invalid number, expected a digit after the decimal point");
            }
        }
        if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.s.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if self.digits() == 0 {
                return self.err("invalid number, expected a digit in the exponent");
            }
        }
        Ok(Val::Num(String::from_utf8_lossy(&self.s[start..self.i]).into_owned()))
    }

    fn hex4(&mut self) -> Result<u32, SyntaxError> {
        let mut n = 0u32;
        for _ in 0..4 {
            let d = match self.s.get(self.i) {
                Some(&c) if c.is_ascii_hexdigit() => (c as char).to_digit(16).unwrap_or(0),
                _ => return self.err("invalid \\u escape, expected four hex digits"),
            };
            n = n * 16 + d;
            self.i += 1;
        }
        Ok(n)
    }

    fn string(&mut self) -> Result<String, SyntaxError> {
        self.i += 1; // opening quote
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.s.get(self.i) else {
                return self.err("unterminated string");
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
                0..=0x1F => return self.err("control character in string"),
                b'\\' => {
                    self.i += 1;
                    let Some(&e) = self.s.get(self.i) else {
                        return self.err("unterminated string");
                    };
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) {
                                if self.s[self.i..].starts_with(b"\\u") {
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    if !(0xDC00..0xE000).contains(&lo) {
                                        return self.err("invalid low surrogate");
                                    }
                                    0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                                } else {
                                    return self.err("lone high surrogate");
                                }
                            } else {
                                hi
                            };
                            match char::from_u32(code) {
                                Some(c) => c,
                                None => return self.err("invalid unicode escape"),
                            }
                        }
                        _ => {
                            self.i -= 1;
                            return self.err("invalid escape sequence");
                        }
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn enter(&mut self) -> Result<(), SyntaxError> {
        if self.path.len() >= MAX_DEPTH {
            return self.err("nesting is too deep");
        }
        Ok(())
    }

    fn object(&mut self) -> Result<Val, SyntaxError> {
        self.enter()?;
        self.i += 1;
        let mut entries: Vec<(String, Node)> = Vec::new();
        self.ws();
        if self.s.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(Val::Obj(entries));
        }
        loop {
            self.ws();
            if self.s.get(self.i) != Some(&b'"') {
                return self.err("expected a string key");
            }
            let key_pos = self.i;
            let key = self.string()?;
            self.path.push(Seg::Key(key.clone()));
            if entries.iter().any(|(k, _)| *k == key) {
                self.i = key_pos;
                return self.err("duplicate key");
            }
            self.ws();
            if self.s.get(self.i) != Some(&b':') {
                return self.err("expected ':' after the key");
            }
            self.i += 1;
            let v = self.value()?;
            self.path.pop();
            entries.push((key, v));
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Val::Obj(entries));
                }
                _ => return self.err("expected ',' or '}'"),
            }
        }
    }

    fn array(&mut self) -> Result<Val, SyntaxError> {
        self.enter()?;
        self.i += 1;
        let mut items: Vec<Node> = Vec::new();
        self.ws();
        if self.s.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(Val::Arr(items));
        }
        loop {
            self.path.push(Seg::Idx(items.len()));
            let v = self.value()?;
            self.path.pop();
            items.push(v);
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Val::Arr(items));
                }
                _ => return self.err("expected ',' or ']'"),
            }
        }
    }
}

fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn scalar(n: &Node) -> bool {
    match &n.val {
        Val::Arr(a) => a.is_empty(),
        Val::Obj(e) => e.is_empty(),
        _ => true,
    }
}

/// Compact form without whitespace.
pub(crate) fn write_compact(n: &Node) -> String {
    let mut out = String::new();
    compact(&mut out, n);
    out
}

fn compact(out: &mut String, n: &Node) {
    match &n.val {
        Val::Null => out.push_str("null"),
        Val::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Val::Num(t) => out.push_str(t),
        Val::Str(s) => write_str(out, s),
        Val::Arr(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                compact(out, x);
            }
            out.push(']');
        }
        Val::Obj(e) => {
            out.push('{');
            for (i, (k, x)) in e.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_str(out, k);
                out.push(':');
                compact(out, x);
            }
            out.push('}');
        }
    }
}

/// Indented form (two spaces). Arrays of scalars stay on one line.
pub(crate) fn write_pretty(n: &Node) -> String {
    let mut out = String::new();
    pretty(&mut out, n, 0);
    out.push('\n');
    out
}

fn pretty(out: &mut String, n: &Node, depth: usize) {
    let pad = |out: &mut String, d: usize| out.push_str(&"  ".repeat(d));
    match &n.val {
        Val::Arr(a) if !a.is_empty() && a.iter().all(scalar) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                pretty(out, x, depth);
            }
            out.push(']');
        }
        Val::Arr(a) if !a.is_empty() => {
            out.push_str("[\n");
            for (i, x) in a.iter().enumerate() {
                pad(out, depth + 1);
                pretty(out, x, depth + 1);
                out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push(']');
        }
        Val::Obj(e) if !e.is_empty() => {
            out.push_str("{\n");
            for (i, (k, x)) in e.iter().enumerate() {
                pad(out, depth + 1);
                write_str(out, k);
                out.push_str(": ");
                pretty(out, x, depth + 1);
                out.push_str(if i + 1 < e.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push('}');
        }
        _ => compact(out, n),
    }
}
