//! `.hurl/settings.json` is read as JSONC, like VS Code's own `settings.json`: `//` and
//! `/* */` comments, trailing commas and a UTF-8 byte order mark are accepted. Everything
//! else stays strict JSON (no single quotes, unquoted keys or missing commas).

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

#[cfg(test)]
mod tests {
    use super::parse;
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
}
