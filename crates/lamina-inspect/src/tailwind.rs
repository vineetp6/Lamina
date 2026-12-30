//! Tailwind CSS classes (Req 54.4), derived from the same declarations as the CSS snippet.
//!
//! A value that sits on the default Tailwind scale becomes a scale class (`p-4`, `text-lg`,
//! `rounded-lg`). Any other value becomes an arbitrary value (`w-[13px]`). A value backed by a
//! Token becomes a reference to the Token's CSS variable (`bg-[color:var(--color-brand-primary)]`),
//! with the same variable names the CSS token export uses.

use crate::css::Decl;

/// Spacing scale steps, in units of 4px.
const SPACING: &[f64] = &[
    0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 20.0, 24.0, 28.0, 32.0, 36.0,
    40.0, 44.0, 48.0, 52.0, 56.0, 60.0, 64.0, 72.0, 80.0, 96.0,
];

/// Words of a token path: split at non-alphanumerics and lower-to-upper changes.
fn words(path: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in path.chars() {
        if !ch.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if ch.is_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = ch.is_lowercase() || ch.is_ascii_digit();
        cur.extend(ch.to_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The CSS custom property a token is exported as: `color.brand.primary` is
/// `--color-brand-primary`.
pub fn token_var(path: &str) -> String {
    format!("--{}", words(path).join("-"))
}

fn parse_px(v: &str) -> Option<f64> {
    if v == "0" {
        return Some(0.0);
    }
    v.strip_suffix("px")?.parse().ok()
}

fn fmt_n(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        format!("{n:.1}")
    }
}

/// Spacing scale name of a pixel value: `px` for 1px, `4` for 16px, `0.5` for 2px.
fn spacing(px: f64) -> Option<String> {
    if (px - 1.0).abs() < 1e-9 {
        return Some("px".into());
    }
    let n = px / 4.0;
    SPACING.iter().find(|k| (n - **k).abs() < 1e-9).map(|k| fmt_n(*k))
}

/// An arbitrary value: spaces become underscores, and the space after a comma is dropped.
fn esc(v: &str) -> String {
    v.replace(", ", ",").replace(' ', "_")
}

fn var_ref(d: &Decl) -> Option<String> {
    d.token.as_deref().map(|t| format!("var({})", token_var(t)))
}

/// `prefix-4`, `prefix-[13px]` or `prefix-[var(--token)]`.
fn sized(prefix: &str, d: &Decl) -> String {
    sized_value(prefix, &d.value, var_ref(d))
}

fn sized_value(prefix: &str, value: &str, var: Option<String>) -> String {
    if let Some(v) = var {
        return format!("{prefix}-[{v}]");
    }
    match parse_px(value) {
        Some(p) => spacing(p).map_or_else(|| format!("{prefix}-[{value}]"), |s| format!("{prefix}-{s}")),
        None => format!("{prefix}-[{}]", esc(value)),
    }
}

/// A colour utility: `bg-white`, `bg-[#1a2b3c]`, `bg-[rgba(0,0,0,0.5)]` or
/// `bg-[color:var(--token)]`.
fn color_class(prefix: &str, d: &Decl) -> String {
    if let Some(v) = var_ref(d) {
        return format!("{prefix}-[color:{v}]");
    }
    match d.value.as_str() {
        "#000000" if matches!(prefix, "bg" | "text" | "border") => format!("{prefix}-black"),
        "#ffffff" if matches!(prefix, "bg" | "text" | "border") => format!("{prefix}-white"),
        v => format!("{prefix}-[{}]", esc(v)),
    }
}

fn scale_or<'a>(value: f64, table: &'a [(f64, &'a str)]) -> Option<&'a str> {
    table.iter().find(|(v, _)| (value - v).abs() < 1e-9).map(|(_, n)| *n)
}

fn radius(d: &Decl) -> String {
    if d.value == "50%" {
        return "rounded-full".into();
    }
    let table = [(0.0, "rounded-none"), (2.0, "rounded-sm"), (4.0, "rounded"), (6.0, "rounded-md"), (8.0, "rounded-lg"), (12.0, "rounded-xl"), (16.0, "rounded-2xl"), (24.0, "rounded-3xl")];
    parse_px(&d.value).and_then(|p| scale_or(p, &table)).map_or_else(|| format!("rounded-[{}]", esc(&d.value)), str::to_string)
}

fn border_width(prefix: &str, d: &Decl) -> String {
    if let Some(v) = var_ref(d) {
        return format!("{prefix}-[length:{v}]");
    }
    let n = parse_px(&d.value);
    let step = |s: &str| if s.is_empty() { prefix.to_string() } else { format!("{prefix}-{s}") };
    match n {
        Some(p) if (p - 1.0).abs() < 1e-9 => step(""),
        Some(p) => scale_or(p, &[(0.0, "0"), (2.0, "2"), (4.0, "4"), (8.0, "8")]).map_or_else(|| format!("{prefix}-[{}]", d.value), step),
        None => format!("{prefix}-[{}]", esc(&d.value)),
    }
}

fn opacity(d: &Decl) -> String {
    if let Some(v) = var_ref(d) {
        return format!("opacity-[{v}]");
    }
    let table = [0, 5, 10, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90, 95, 100];
    match d.value.parse::<f64>() {
        Ok(v) => {
            let pct = (v * 100.0).round();
            if (v * 100.0 - pct).abs() < 1e-6 && table.contains(&(pct as i64)) {
                format!("opacity-{}", pct as i64)
            } else {
                format!("opacity-[{}]", d.value)
            }
        }
        Err(_) => format!("opacity-[{}]", esc(&d.value)),
    }
}

fn font_size(d: &Decl) -> String {
    if let Some(v) = var_ref(d) {
        return format!("text-[length:{v}]");
    }
    let table = [
        (12.0, "text-xs"),
        (14.0, "text-sm"),
        (16.0, "text-base"),
        (18.0, "text-lg"),
        (20.0, "text-xl"),
        (24.0, "text-2xl"),
        (30.0, "text-3xl"),
        (36.0, "text-4xl"),
        (48.0, "text-5xl"),
        (60.0, "text-6xl"),
        (72.0, "text-7xl"),
        (96.0, "text-8xl"),
        (128.0, "text-9xl"),
    ];
    parse_px(&d.value).and_then(|p| scale_or(p, &table)).map_or_else(|| format!("text-[{}]", esc(&d.value)), str::to_string)
}

fn font_weight(d: &Decl) -> String {
    if let Some(v) = var_ref(d) {
        return format!("font-[weight:{v}]");
    }
    let table = [
        (100.0, "font-thin"),
        (200.0, "font-extralight"),
        (300.0, "font-light"),
        (400.0, "font-normal"),
        (500.0, "font-medium"),
        (600.0, "font-semibold"),
        (700.0, "font-bold"),
        (800.0, "font-extrabold"),
        (900.0, "font-black"),
    ];
    d.value.parse::<f64>().ok().and_then(|p| scale_or(p, &table)).map_or_else(|| format!("font-[{}]", d.value), str::to_string)
}

fn letter_spacing(d: &Decl) -> String {
    if let Some(v) = var_ref(d) {
        return format!("tracking-[{v}]");
    }
    let table = [(-0.05, "tracking-tighter"), (-0.025, "tracking-tight"), (0.0, "tracking-normal"), (0.025, "tracking-wide"), (0.05, "tracking-wider"), (0.1, "tracking-widest")];
    d.value.strip_suffix("em").and_then(|n| n.parse::<f64>().ok()).and_then(|p| scale_or(p, &table)).map_or_else(|| format!("tracking-[{}]", d.value), str::to_string)
}

fn blur(d: &Decl) -> String {
    let inner = d.value.strip_prefix("blur(").and_then(|v| v.strip_suffix(')')).unwrap_or(&d.value);
    let table = [(4.0, "blur-sm"), (8.0, "blur"), (12.0, "blur-md"), (16.0, "blur-lg"), (24.0, "blur-xl"), (40.0, "blur-2xl"), (64.0, "blur-3xl")];
    parse_px(inner).and_then(|p| scale_or(p, &table)).map_or_else(|| format!("blur-[{inner}]"), str::to_string)
}

fn gap(d: &Decl) -> Vec<String> {
    let parts: Vec<&str> = d.value.split(' ').collect();
    match parts.as_slice() {
        [one] => vec![sized_value("gap", one, None)],
        [row, col] => vec![sized_value("gap-y", row, None), sized_value("gap-x", col, None)],
        _ => vec![format!("[gap:{}]", esc(&d.value))],
    }
}

fn padding(d: &Decl) -> Vec<String> {
    let p: Vec<&str> = d.value.split(' ').collect();
    let s = |prefix: &str, v: &str| sized_value(prefix, v, None);
    match p.as_slice() {
        [a] => vec![s("p", a)],
        [v, h] => vec![s("py", v), s("px", h)],
        [t, r, b, l] => vec![s("pt", t), s("pr", r), s("pb", b), s("pl", l)],
        _ => vec![format!("[padding:{}]", esc(&d.value))],
    }
}

fn grid_template(prefix: &str, max: usize, d: &Decl) -> String {
    let rep = d.value.strip_prefix("repeat(").and_then(|v| v.strip_suffix(", 1fr)")).and_then(|n| n.parse::<usize>().ok());
    match rep {
        Some(n) if (1..=max).contains(&n) => format!("{prefix}-{n}"),
        _ => format!("{prefix}-[{}]", esc(&d.value)),
    }
}

fn placement(prefix: &str, d: &Decl) -> Vec<String> {
    match d.value.split_once(" / span ") {
        Some((start, span)) => vec![format!("{prefix}-start-{start}"), format!("{prefix}-span-{span}")],
        None => vec![format!("{prefix}-start-{}", d.value)],
    }
}

fn arbitrary(d: &Decl) -> String {
    match var_ref(d) {
        Some(v) => format!("[{}:{v}]", d.prop),
        None => format!("[{}:{}]", d.prop, esc(&d.value)),
    }
}

/// Classes for one declaration.
pub fn classes_for(d: &Decl) -> Vec<String> {
    let v = d.value.as_str();
    let one = |s: String| vec![s];
    match d.prop.as_str() {
        "position" => one(v.to_string()),
        "left" | "top" | "right" | "bottom" => {
            let p = d.prop.as_str();
            one(sized(p, d))
        }
        "width" => one(sized("w", d)),
        "height" => one(sized("h", d)),
        "min-width" => one(sized("min-w", d)),
        "max-width" => one(sized("max-w", d)),
        "min-height" => one(sized("min-h", d)),
        "max-height" => one(sized("max-h", d)),
        "background" if v.contains("linear-gradient") => one(format!("[background:{}]", esc(v))),
        "background" => one(color_class("bg", d)),
        "background-image" => one(format!("[background-image:{}]", esc(v))),
        "color" => one(color_class("text", d)),
        "border-width" => one(border_width("border", d)),
        "border-style" => one(format!("border-{v}")),
        "border-color" => one(color_class("border", d)),
        "outline-width" => one(border_width("outline", d)),
        "outline-style" if v == "solid" => vec![],
        "outline-style" => one(format!("outline-{v}")),
        "outline-color" => one(color_class("outline", d)),
        "border-radius" => one(radius(d)),
        "box-shadow" => one(format!("shadow-[{}]", esc(v))),
        "text-shadow" => one(format!("[text-shadow:{}]", esc(v))),
        "filter" if v.starts_with("blur(") => one(blur(d)),
        "opacity" => one(opacity(d)),
        "mix-blend-mode" => one(format!("mix-blend-{v}")),
        "overflow" => one(format!("overflow-{v}")),
        "display" => one(v.to_string()),
        "flex-direction" => one(if v == "column" { "flex-col".into() } else { "flex-row".into() }),
        "flex-wrap" => one("flex-wrap".into()),
        "gap" => gap(d),
        "padding" => padding(d),
        "justify-content" => one(match v {
            "flex-start" => "justify-start".into(),
            "flex-end" => "justify-end".into(),
            "space-between" => "justify-between".into(),
            other => format!("justify-{other}"),
        }),
        "align-items" => one(match v {
            "flex-start" | "start" => "items-start".into(),
            "flex-end" | "end" => "items-end".into(),
            other => format!("items-{other}"),
        }),
        "justify-items" => one(format!("justify-items-{v}")),
        "grid-template-columns" => one(grid_template("grid-cols", 12, d)),
        "grid-template-rows" => one(grid_template("grid-rows", 6, d)),
        "grid-column" => placement("col", d),
        "grid-row" => placement("row", d),
        "flex" => match v {
            "1 1 0%" => one("flex-1".into()),
            "0 0 auto" => one("flex-none".into()),
            other => match other.strip_prefix("0 0 ") {
                Some(basis) => vec!["shrink-0".into(), sized_value("basis", basis, None)],
                None => one(format!("flex-[{}]", esc(other))),
            },
        },
        "align-self" => one(format!("self-{v}")),
        "justify-self" => one(format!("justify-self-{v}")),
        "z-index" => match v.parse::<i32>() {
            Ok(z @ (0 | 10 | 20 | 30 | 40 | 50)) => one(format!("z-{z}")),
            _ => one(format!("z-[{v}]")),
        },
        "font-family" => {
            let name = v.trim_matches('"');
            match var_ref(d) {
                Some(r) => one(format!("font-[family-name:{r}]")),
                None => one(format!("font-['{}']", name.replace(' ', "_"))),
            }
        }
        "font-size" => one(font_size(d)),
        "font-weight" => one(font_weight(d)),
        "font-style" => one(v.to_string()),
        "line-height" => one(sized_value("leading", v, var_ref(d))),
        "letter-spacing" => one(letter_spacing(d)),
        "text-align" => one(format!("text-{v}")),
        "direction" => one(v.to_string()),
        _ => one(arbitrary(d)),
    }
}

/// All classes for a node, in declaration order, separated by spaces.
pub fn classes(decls: &[Decl]) -> String {
    decls.iter().flat_map(classes_for).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cls(prop: &str, value: &str) -> String {
        classes(&[Decl::new(prop, value)])
    }

    #[test]
    fn scale_values_use_scale_classes() {
        assert_eq!(cls("padding", "16px"), "p-4");
        assert_eq!(cls("padding", "8px 16px"), "py-2 px-4");
        assert_eq!(cls("gap", "8px 4px"), "gap-y-2 gap-x-1");
        assert_eq!(cls("font-size", "18px"), "text-lg");
        assert_eq!(cls("border-radius", "8px"), "rounded-lg");
        assert_eq!(cls("opacity", "0.5"), "opacity-50");
        assert_eq!(cls("width", "1px"), "w-px");
        assert_eq!(cls("flex", "1 1 0%"), "flex-1");
    }

    #[test]
    fn off_scale_values_use_arbitrary_values() {
        assert_eq!(cls("width", "13px"), "w-[13px]");
        assert_eq!(cls("border-radius", "5px"), "rounded-[5px]");
        assert_eq!(cls("opacity", "0.37"), "opacity-[0.37]");
        assert_eq!(cls("box-shadow", "0 4px 8px rgba(0, 0, 0, 0.25)"), "shadow-[0_4px_8px_rgba(0,0,0,0.25)]");
        assert_eq!(cls("grid-template-columns", "120px 1fr auto"), "grid-cols-[120px_1fr_auto]");
        assert_eq!(cls("unknown-prop", "a b"), "[unknown-prop:a_b]");
    }

    #[test]
    fn token_backed_values_reference_the_css_variable() {
        let d = Decl::new("background", "#ff0000").with_token(Some("color.brand.primary".into()));
        assert_eq!(classes(&[d]), "bg-[color:var(--color-brand-primary)]");
        let d = Decl::new("width", "320px").with_token(Some("size.cardWidth".into()));
        assert_eq!(classes(&[d]), "w-[var(--size-card-width)]");
    }
}
