//! `.hurl/settings.json` is read as JSONC, like VS Code's own `settings.json`: `//` and
//! `/* */` comments, trailing commas and a UTF-8 byte order mark are accepted. Everything
//! else stays strict JSON (no single quotes, unquoted keys or missing commas).

use anyhow::Context;
use jsonc_parser::cst::{CstInputValue, CstNode, CstRootNode};
use jsonc_parser::ParseOptions;
use serde_json::Value;

/// Why JSONC text did not parse, and where (1-based line and column).
#[derive(Debug, Clone)]
pub struct Error {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Parses JSONC `text` into a JSON value, or a message with the line and column.
pub fn parse(text: &str) -> Result<Value, String> {
    parse_at(text).map_err(|e| e.message)
}

/// Parses JSONC `text` into `T` (a settings struct, say).
pub fn parse_into<T: serde::de::DeserializeOwned>(text: &str) -> anyhow::Result<T> {
    Ok(serde_json::from_value(
        parse(text).map_err(anyhow::Error::msg)?,
    )?)
}

/// Like [`parse`], with the error's position for editors.
pub fn parse_at(text: &str) -> Result<Value, Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let options = ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    jsonc_parser::parse_to_serde_value::<Value>(text, &options).map_err(|e| Error {
        message: e.to_string(),
        line: e.line_display(),
        column: e.column_display(),
    })
}

/// `text` with `item` in the array at `path` (made when missing): in place of the first
/// element that `replaces` picks, else at the end. Comments and formatting are kept.
pub fn put_in_array(
    text: &str,
    path: &[&str],
    item: &Value,
    replaces: impl Fn(&Value) -> bool,
) -> anyhow::Result<String> {
    let bom = text.strip_prefix('\u{feff}').map_or("", |_| "\u{feff}");
    let body = &text[bom.len()..];
    // The same strictness as reading.
    parse(body).map_err(anyhow::Error::msg)?;
    let body = if body.trim().is_empty() { "{}\n" } else { body };
    let root =
        CstRootNode::parse(body, &ParseOptions::default()).map_err(|e| anyhow::anyhow!("{e}"))?;
    let (last, parents) = path.split_last().context("no path")?;
    let not = |what: &str, kind: &str| format!("\"{what}\" is not {kind}");
    let mut object = root
        .object_value_or_create()
        .context("settings are not a JSON object")?;
    for name in parents {
        object = object
            .object_value_or_create(name)
            .with_context(|| not(name, "an object"))?;
    }
    let array = object
        .array_value_or_create(last)
        .with_context(|| not(last, "a list"))?;
    let old = array
        .elements()
        .into_iter()
        .find(|e| parse(&e.to_string()).is_ok_and(|v| replaces(&v)));
    match old.as_ref().and_then(CstNode::as_object) {
        Some(o) => {
            o.replace_with(input(item));
        }
        None => {
            array.ensure_multiline();
            array.append(input(item));
        }
    }
    Ok(format!("{bom}{root}"))
}

fn input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(b) => CstInputValue::Bool(*b),
        Value::Number(n) => CstInputValue::Number(n.to_string()),
        Value::String(s) => CstInputValue::String(s.clone()),
        Value::Array(a) => CstInputValue::Array(a.iter().map(input).collect()),
        Value::Object(o) => {
            CstInputValue::Object(o.iter().map(|(k, v)| (k.clone(), input(v))).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comments_trailing_commas_and_bom_are_accepted() {
        let text = "\u{feff}{\n  // the API\n  \"variables\": { \"inline\": { \"host\": \"http://a//b\", }, },\n  /* off */ \"insecure\": true,\n}\n";
        assert_eq!(
            parse(text).unwrap(),
            json!({"variables": {"inline": {"host": "http://a//b"}}, "insecure": true})
        );
    }

    #[test]
    fn plain_json_is_unchanged_and_errors_say_where() {
        assert_eq!(
            parse(r#"{"a": [1, 2.5, null]}"#).unwrap(),
            json!({"a": [1, 2.5, null]})
        );
        let err = parse("{\n  \"a\": 1\n  \"b\": 2\n}").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        assert!(parse("{'a': 1}").is_err());
        assert!(parse("{a: 1}").is_err());
    }

    #[test]
    fn puts_an_item_in_an_array_and_keeps_the_rest() {
        let named = |n: &'static str| move |v: &Value| v["name"] == n;
        let item = serde_json::json!({ "name": "b", "from": "b.json" });
        let text = "{\n  // mine\n  \"http\": {}, /* c */\n  \"sync\": {\n    \"sources\": [\n      { \"name\": \"a\" } // first\n    ]\n  }\n}\n";
        let path = ["sync", "sources"];
        let out = put_in_array(text, &path, &item, named("b")).unwrap();
        assert!(out.contains("// mine") && out.contains("/* c */") && out.contains("// first"));
        assert_eq!(parse(&out).unwrap()["sync"]["sources"][1], item);
        // Once more replaces it.
        let again = put_in_array(&out, &path, &item, named("b")).unwrap();
        assert_eq!(parse(&again).unwrap(), parse(&out).unwrap());

        let made = put_in_array("", &path, &item, named("b")).unwrap();
        assert_eq!(parse(&made).unwrap()["sync"]["sources"][0], item);
        assert!(put_in_array("{ \"sync\": 1 }", &path, &item, named("b")).is_err());
        assert!(put_in_array("{ \"sync\": ", &path, &item, named("b")).is_err());
    }
}
