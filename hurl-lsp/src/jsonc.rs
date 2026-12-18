//! `.hurl/settings.json` is JSONC, like VS Code's own settings: comments, trailing commas
//! and a byte order mark are accepted. The same rules as `hurl_runner::jsonc`.

use jsonc_parser::ParseOptions;
use serde_json::Value;

/// Parses JSONC `text` into a JSON value, or a message with the line and column.
pub fn parse(text: &str) -> Result<Value, String> {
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
    jsonc_parser::parse_to_serde_value::<Value>(text, &options).map_err(|e| e.to_string())
}
