//! Token import and export (Req 45): platform snapshots, DTCG round trip, malformed input.

use lamina_scene::{TokenCollection, TokenValue};
use lamina_system::dtcg::{export_dtcg, import_dtcg};
use lamina_system::export::{export_platform, Platform};

const FIXTURE: &str = r##"{
  "$extensions": {
    "lamina.modes": ["Light", "Dark"]
  },
  "color": {
    "$type": "color",
    "$description": "Brand colors",
    "brand": {
      "primary": {
        "$value": { "colorSpace": "srgb", "components": [0.1, 0.2, 0.4] },
        "$description": "Main brand color",
        "$extensions": {
          "lamina.modes": { "Dark": { "colorSpace": "srgb", "components": [0.6, 0.7, 0.9] } },
          "com.example.tag": { "owner": "design" }
        }
      },
      "overlay": { "$value": { "colorSpace": "srgb", "components": [0, 0, 0], "alpha": 0.5 } }
    },
    "accent": { "$value": "{color.brand.primary}" },
    "legacy": { "$value": "#ff8800" }
  },
  "spacing": {
    "$type": "dimension",
    "sm": { "$value": { "value": 8, "unit": "px" } },
    "lg": { "$value": { "value": 1.5, "unit": "rem" } }
  },
  "radius": {
    "md": { "$type": "dimension", "$value": { "value": 6, "unit": "px" } }
  },
  "typography": {
    "$type": "typography",
    "body": {
      "$value": {
        "fontFamily": ["Inter", "sans-serif"],
        "fontSize": { "value": 16, "unit": "px" },
        "fontWeight": 400,
        "letterSpacing": { "value": 0.5, "unit": "px" },
        "lineHeight": 1.5
      }
    },
    "heading": {
      "$value": {
        "fontFamily": "{font.display}",
        "fontSize": { "value": 2, "unit": "rem" },
        "fontWeight": "bold",
        "letterSpacing": { "value": 0, "unit": "px" },
        "lineHeight": { "value": 40, "unit": "px" }
      }
    },
    "caption": { "$type": "typography", "$value": "{typography.body}" }
  },
  "font": {
    "display": { "$type": "fontFamily", "$value": "Playfair Display" },
    "mono": { "$type": "fontFamily", "$value": ["JetBrains Mono", "monospace"] }
  },
  "shadow": {
    "card": {
      "$type": "shadow",
      "$value": [
        { "color": "{color.brand.overlay}", "offsetX": { "value": 0, "unit": "px" }, "offsetY": { "value": 2, "unit": "px" }, "blur": { "value": 8, "unit": "px" }, "spread": { "value": 0, "unit": "px" } },
        { "color": { "colorSpace": "srgb", "components": [1, 1, 1] }, "offsetX": { "value": 0, "unit": "px" }, "offsetY": { "value": 1, "unit": "px" }, "blur": { "value": 0, "unit": "px" }, "spread": { "value": 0, "unit": "px" }, "inset": true }
      ]
    }
  },
  "border": {
    "hairline": {
      "$type": "border",
      "$value": { "color": "{color.brand.primary}", "width": { "value": 1, "unit": "px" }, "style": "solid" }
    }
  },
  "gradient": {
    "hero": {
      "$type": "gradient",
      "$value": [
        { "color": "{color.brand.primary}", "position": 0 },
        { "color": { "colorSpace": "srgb", "components": [1, 1, 1] }, "position": 1 }
      ]
    }
  },
  "motion": {
    "duration": { "fast": { "$type": "duration", "$value": { "value": 0.2, "unit": "s" } } },
    "easing": { "standard": { "$type": "cubicBezier", "$value": [0.2, 0, 0, 1] } },
    "fade": {
      "$type": "transition",
      "$value": { "duration": "{motion.duration.fast}", "delay": { "value": 0, "unit": "ms" }, "timingFunction": "{motion.easing.standard}" }
    },
    "dash": { "$type": "strokeStyle", "$value": { "dashArray": [{ "value": 4, "unit": "px" }, { "value": 2, "unit": "px" }], "lineCap": "round" } }
  },
  "scale": { "ratio": { "$type": "number", "$value": 1.25 } },
  "label": { "title": { "$value": "Lamina" } },
  "brand": {
    "$extends": "{color.brand}",
    "$description": "Brand shortcut",
    "secondary": { "$type": "color", "$value": "#336699" }
  }
}"##;

fn fixture() -> TokenCollection {
    import_dtcg(FIXTURE).expect("fixture is valid DTCG")
}

#[test]
fn import_builds_tokens_modes_and_groups() {
    let c = fixture();
    assert_eq!(c.modes.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["Light", "Dark"]);
    let primary = c.tokens.iter().find(|t| t.name == "color.brand.primary").unwrap();
    assert_eq!(primary.values.len(), 2);
    assert_eq!(primary.description.as_deref(), Some("Main brand color"));
    assert_eq!(primary.extensions, vec![("com.example.tag".to_string(), "{\"owner\":\"design\"}".to_string())]);
    let accent = c.tokens.iter().find(|t| t.name == "color.accent").unwrap();
    assert_eq!(accent.values[0].1, TokenValue::AliasPath("color.brand.primary".into()));
    let fast = c.tokens.iter().find(|t| t.name == "motion.duration.fast").unwrap();
    assert_eq!(fast.values[0].1, TokenValue::Duration(200.0));
    assert_eq!(c.groups.len(), 2);
    assert_eq!(c.groups[1].extends.as_deref(), Some("color.brand"));
}

#[test]
fn export_then_import_gives_an_equal_collection() {
    let c = fixture();
    let json = export_dtcg(&c);
    let back = import_dtcg(&json).expect("export is valid DTCG");
    assert_eq!(back, c);
    assert_eq!(export_dtcg(&back), json, "export is deterministic");
}

#[test]
fn round_trip_keeps_token_order_across_groups() {
    let mut c = fixture();
    c.tokens.swap(0, 5);
    c.tokens.swap(2, 9);
    let back = import_dtcg(&export_dtcg(&c)).unwrap();
    assert_eq!(back, c);
}

#[test]
fn snapshot_dtcg() {
    insta::assert_snapshot!(export_dtcg(&fixture()));
}

fn files(p: Platform) -> String {
    export_platform(&fixture(), p).iter().map(|f| format!("=== {} ===\n{}", f.path, f.contents)).collect::<Vec<_>>().join("\n")
}

#[test]
fn snapshot_css() {
    insta::assert_snapshot!(files(Platform::Css));
}

#[test]
fn snapshot_tailwind() {
    insta::assert_snapshot!(files(Platform::Tailwind));
}

#[test]
fn snapshot_swiftui() {
    insta::assert_snapshot!(files(Platform::SwiftUi));
}

#[test]
fn snapshot_compose() {
    insta::assert_snapshot!(files(Platform::Compose));
}

#[test]
fn snapshot_android_xml() {
    insta::assert_snapshot!(files(Platform::AndroidXml));
}

// -- malformed input ----------------------------------------------------------------------

fn fail(src: &str) -> lamina_system::dtcg::DtcgError {
    import_dtcg(src).expect_err("input must be rejected")
}

#[test]
fn syntax_error_reports_line_column_and_path() {
    let e = fail("{\n  \"color\": {\n    \"a\": { \"$type\": \"color\", \"$value\": ,}\n  }\n}");
    assert_eq!((e.line, e.column), (3, 40));
    assert_eq!(e.path, "$.color.a.$value");
}

#[test]
fn trailing_comma_is_rejected_at_the_closing_brace() {
    let e = fail("{\n  \"a\": 1,\n}");
    assert_eq!((e.line, e.column), (3, 1));
}

#[test]
fn unterminated_document_and_empty_input() {
    assert_eq!(fail("").line, 1);
    let e = fail("{\"a\": [1, 2");
    assert_eq!((e.line, e.column), (1, 12));
    assert_eq!(e.path, "$.a");
}

#[test]
fn schema_error_reports_the_value_location() {
    let src = "{\n  \"c\": {\n    \"x\": { \"$type\": \"color\", \"$value\": { \"colorSpace\": \"srgb\", \"components\": [0, \"a\", 1] } }\n  }\n}";
    let e = fail(src);
    assert_eq!(e.path, "$.c.x.$value.components[1]");
    assert_eq!((e.line, e.column), (3, 82));
}

#[test]
fn unknown_type_and_missing_type_are_rejected() {
    let e = fail("{\n \"a\": { \"$type\": \"colour\", \"$value\": \"#fff\" }\n}");
    assert_eq!((e.line, e.column, e.path.as_str()), (2, 18, "$.a.$type"));
    let e = fail("{\n \"a\": { \"$value\": 3 }\n}");
    assert_eq!((e.line, e.column, e.path.as_str()), (2, 19, "$.a.$value"));
}

#[test]
fn alias_to_missing_token_is_rejected() {
    let e = fail("{\n \"a\": { \"$type\": \"color\", \"$value\": \"{nope.x}\" }\n}");
    assert_eq!((e.line, e.column, e.path.as_str()), (2, 37, "$.a.$value"));
}

#[test]
fn non_object_root_and_duplicate_keys_are_rejected() {
    assert_eq!((fail("[1]").line, fail("[1]").column), (1, 1));
    let e = fail("{\"a\": 1,\n \"a\": 2}");
    assert_eq!((e.line, e.column), (2, 2));
}
