//! Keys and values in a JSON body, from the schema that matches the request.

use super::{edit, item, on_line, snippet};
use crate::context::{
    find_current_entry_method, find_current_entry_url, find_defined_json_keys, JSON_PROP_KEY_RE,
};
use crate::schemas::{
    build_schema_detail_summary, build_schema_property_docs, enum_choice, lookup_type_default,
    LoadedSchema, SchemaCache,
};
use crate::text::{byte_col, utf16_col};
use crate::HurlLanguageServer;
use serde_json::{Map, Value};
use std::path::Path;
use tower_lsp::lsp_types::*;

/// End of the edit for the whole-body JSON snippet: the cursor, or the end of
/// the line when all that follows the cursor is the `}` the editor auto-closed.
pub(super) fn json_body_start_end(line: &str, position: Position) -> Position {
    let units: Vec<u16> = line.encode_utf16().collect();
    let cursor = (position.character as usize).min(units.len());
    let after = String::from_utf16_lossy(&units[cursor..]);
    if after.trim() == "}" {
        Position {
            line: position.line,
            character: units.len() as u32,
        }
    } else {
        position
    }
}

/// Where in the body the cursor is.
struct Place {
    /// The key whose value is being typed; none when it is a key.
    key: Option<String>,
    /// An opening quote of the value is typed already.
    quoted: bool,
    /// What a completion replaces: the word's quotes, on both sides of the cursor.
    range: Range,
    position: Position,
}

impl Place {
    fn at(line: &str, position: Position) -> Self {
        let col = byte_col(line, position.character);
        let bytes = line.as_bytes();
        let mut start = col;
        while start > 0 && bytes.get(start - 1) == Some(&b'"') {
            start -= 1;
        }
        let closes = bytes.get(col) == Some(&b'"');
        let before = &line[..col];
        let key = JSON_PROP_KEY_RE
            .captures(before)
            .and_then(|caps| caps.get(1).map(|m| m.as_str().to_string()));
        let quoted = key.is_some()
            && before
                .rfind(':')
                .is_some_and(|colon| before[colon + 1..].trim_start().starts_with('"'));
        Self {
            key,
            quoted,
            range: on_line(
                position.line,
                utf16_col(line, start),
                position.character + u32::from(closes),
            ),
            position,
        }
    }
}

/// `value` as label and text; without quotes when the user typed one, where only text fits.
fn literal(value: &Value, quoted: bool) -> Option<String> {
    match value {
        Value::String(s) if quoted => Some(s.clone()),
        Value::String(s) => Some(format!("\"{s}\"")),
        Value::Number(_) | Value::Bool(_) | Value::Null if !quoted => Some(value.to_string()),
        _ => None,
    }
}

/// `value` as a placeholder that is selected after inserting it.
fn placeholder(value: &Value) -> String {
    match value {
        Value::String(s) => format!("\"${{1:{s}}}\""),
        Value::Number(_) | Value::Bool(_) => format!("${{1:{value}}}"),
        Value::Null => "null".to_string(),
        _ => "$0".to_string(),
    }
}

/// The values a schema names for a property: its enum, const, default and example, or
/// else the default for its type.
fn value_items(
    place: &Place,
    property: &Value,
    type_defaults: Option<&Map<String, Value>>,
    schema_name: &str,
) -> Vec<CompletionItem> {
    // After a typed `"` the text goes behind it, so the edit doesn't back up over it.
    let range = if place.quoted {
        Range {
            start: place.position,
            end: place.range.end,
        }
    } else {
        place.range
    };
    let mut items = Vec::new();
    let mut offer = |value: &Value, kind, what: &str, sort: String| {
        if let Some(text) = literal(value, place.quoted) {
            items.push(CompletionItem {
                text_edit: edit(range, text.clone()),
                sort_text: Some(sort),
                ..item(text, kind, format!("{what} — {schema_name}"))
            });
        }
    };
    let values = property.get("enum").and_then(|v| v.as_array());
    for (i, value) in values.into_iter().flatten().enumerate() {
        let kind = CompletionItemKind::ENUM_MEMBER;
        offer(value, kind, "enum value", format!("!{i}"));
    }
    for (what, kind, sort) in [
        ("const", CompletionItemKind::CONSTANT, "!0"),
        ("default", CompletionItemKind::VALUE, "!0"),
        ("example", CompletionItemKind::VALUE, "!1"),
    ] {
        if let Some(value) = property.get(what) {
            offer(value, kind, what, sort.to_string());
        }
    }
    let specific = ["enum", "const", "default", "example"]
        .iter()
        .any(|k| property.get(k).is_some());
    if !specific {
        let kind = property.get("type").and_then(|v| v.as_str());
        let format = property.get("format").and_then(|v| v.as_str());
        if let Some(value) = lookup_type_default(type_defaults, kind.unwrap_or(""), format) {
            let what = format!("{} default", format.or(kind).unwrap_or("type"));
            let sort = "!2".to_string();
            offer(value, CompletionItemKind::VALUE, &what, sort);
        }
    }
    items
}

/// The value written after a new key, and whether it has places to fill in.
fn value_for_key(
    property: &Value,
    kind: &str,
    type_defaults: Option<&Map<String, Value>>,
) -> (String, InsertTextFormat) {
    if let Some(values) = property.get("enum").and_then(|v| v.as_array()) {
        let choices: Vec<String> = values.iter().filter_map(|v| literal(v, false)).collect();
        if let [only] = choices.as_slice() {
            return (only.clone(), InsertTextFormat::PLAIN_TEXT);
        }
        let choice = enum_choice(1, values).unwrap_or_default();
        return (choice, InsertTextFormat::SNIPPET);
    }
    if let Some(value) = property.get("const") {
        let text = literal(value, false).unwrap_or_else(|| value.to_string());
        return (text, InsertTextFormat::PLAIN_TEXT);
    }
    let format = property.get("format").and_then(|v| v.as_str());
    let named = property
        .get("default")
        .or_else(|| property.get("example"))
        .map(placeholder)
        .or_else(|| {
            // `null` isn't a useful value for a whole type.
            lookup_type_default(type_defaults, kind, format).map(|v| match v {
                Value::Null => "$0".to_string(),
                v => placeholder(v),
            })
        });
    let text = named.unwrap_or_else(|| match kind {
        "string" => "\"$1\"".to_string(),
        "integer" | "number" => {
            let min = property.get("minimum").and_then(|v| v.as_i64());
            format!("${{1:{}}}", min.unwrap_or(0))
        }
        "boolean" => "${1:true}".to_string(),
        "array" => "[$1]".to_string(),
        "object" => "{$1}".to_string(),
        _ => "$0".to_string(),
    });
    (text, InsertTextFormat::SNIPPET)
}

/// The properties of `schema` that the body doesn't have yet.
fn key_items(
    place: &Place,
    schema: &LoadedSchema,
    type_defaults: Option<&Map<String, Value>>,
    schema_name: &str,
    defined: &[String],
) -> Vec<CompletionItem> {
    let json = &schema.schema_json;
    let Some(properties) = json.get("properties").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let required: Vec<&str> = json
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    properties
        .iter()
        // A key is written once, whatever its type.
        .filter(|(name, _)| !defined.contains(name))
        .map(|(name, property)| {
            let is_required = required.contains(&name.as_str());
            let kind = property
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("any");
            let (value, format) = value_for_key(property, kind, type_defaults);
            let star = if is_required { "*" } else { "" };
            CompletionItem {
                documentation: Some(Documentation::MarkupContent(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: build_schema_property_docs(name, property, schema_name, is_required),
                })),
                text_edit: edit(place.range, format!("\"{name}\": {value}")),
                insert_text_format: Some(format),
                sort_text: Some(if is_required { "!1" } else { "!2" }.to_string()),
                ..item(
                    format!("\"{name}\"{star} ({kind})"),
                    CompletionItemKind::PROPERTY,
                    build_schema_detail_summary(property, schema_name),
                )
            }
        })
        .collect()
}

/// Shapes of a property, for a body without a schema.
fn generic_items(range: Range) -> Vec<CompletionItem> {
    [
        ("\"value\"", "String property", "\"${2:value}\""),
        ("{}", "Object property", "{\n  $0\n}"),
        ("[]", "Array property", "[$0]"),
        ("0", "Number property", "${2:0}"),
        ("true", "Boolean property", "${2|true,false|}"),
    ]
    .map(|(value, detail, text)| CompletionItem {
        insert_text: None,
        text_edit: edit(range, format!("\"${{1:key}}\": {text}")),
        ..snippet(format!("\"key\": {value}"), detail, "")
    })
    .into()
}

impl HurlLanguageServer {
    /// Calls `with` for the schema of the request around `line`, if there is one.
    fn with_body_schema<T>(
        &self,
        uri: &Url,
        lines: &[&str],
        line: usize,
        with: impl FnOnce(&LoadedSchema, &SchemaCache, &Path) -> T,
    ) -> Option<T> {
        let root = self.get_workspace_root(uri)?;
        let schemas = self
            .schemas
            .entry(root.to_string_lossy().to_string())
            .or_insert_with(|| self.load_schemas(&root));
        let url = find_current_entry_url(lines, line)?;
        let method = find_current_entry_method(lines, line);
        let schema = self.find_schema(
            &schemas.request_schemas,
            &url,
            Some("application/json"),
            method.as_deref(),
        )?;
        Some(with(schema, &schemas, &root))
    }

    /// Keys, or the values of the key before the cursor.
    pub(super) fn json_body_items(
        &self,
        uri: &Url,
        content: &str,
        position: Position,
    ) -> Vec<CompletionItem> {
        let lines: Vec<&str> = content.lines().collect();
        let line = position.line as usize;
        let place = Place::at(lines.get(line).copied().unwrap_or(""), position);
        let from_schema = self.with_body_schema(uri, &lines, line, |schema, schemas, _| {
            let type_defaults = schemas.type_defaults.as_ref();
            let stem = schema.path.file_stem().map(|s| s.to_string_lossy());
            let name = stem.as_deref().unwrap_or("schema");
            let name = name.trim_end_matches(".schema");
            let Some(key) = &place.key else {
                let defined = find_defined_json_keys(&lines, line);
                return key_items(&place, schema, type_defaults, name, &defined);
            };
            schema
                .schema_json
                .get("properties")
                .and_then(|p| p.get(key))
                .map(|property| value_items(&place, property, type_defaults, name))
                .unwrap_or_default()
        });
        match from_schema {
            Some(items) => items,
            None if place.key.is_some() => Vec::new(),
            None => generic_items(place.range),
        }
    }

    /// After the `{` that starts a body: the whole body, if there is a schema. Without one,
    /// the editor's own closing brace is enough.
    pub(super) fn json_body_start_items(
        &self,
        uri: &Url,
        content: &str,
        position: Position,
    ) -> Vec<CompletionItem> {
        let lines: Vec<&str> = content.lines().collect();
        let line = position.line as usize;
        self.with_body_schema(uri, &lines, line, |schema, schemas, root| {
            let type_defaults = schemas.type_defaults.as_ref();
            let file = schema.path.file_name().map(|s| s.to_string_lossy());
            let name = file.as_deref().unwrap_or("schema");
            let name = name
                .trim_end_matches(".schema.json")
                .trim_end_matches(".json");
            let path = schema.path.strip_prefix(root).unwrap_or(&schema.path);
            let text = schema.generate_snippet(type_defaults);
            // The edit replaces the typed `{`, and the `}` the editor closed it with.
            let range = Range {
                start: Position::new(position.line, 0),
                end: json_body_start_end(lines.get(line).copied().unwrap_or(""), position),
            };
            CompletionItem {
                documentation: Some(Documentation::String(
                    schema.generate_example_json(type_defaults),
                )),
                text_edit: edit(range, text.clone()),
                sort_text: Some("!0".to_string()),
                preselect: Some(true),
                ..snippet(
                    format!("{{...}} JSON {name} ({})", path.display()),
                    "Insert full JSON body from schema",
                    text,
                )
            }
        })
        .into_iter()
        .collect()
    }
}
