//! JSON schemas of a project: loading, matching a request, and what they say about a property.

use crate::context::{find_current_entry_method, find_current_entry_url};
use crate::{log, payloads, query_params, HurlLanguageServer};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use tower_lsp::lsp_types::*;

/// Schema mapping configuration for request/response bodies
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SchemaMapping {
    /// URL pattern (glob or regex) to match against request URLs
    pub(crate) url_pattern: String,
    /// Content-Type to match (e.g., "application/json")
    #[serde(default)]
    pub(crate) content_type: Option<String>,
    /// HTTP method to match (e.g., "POST", "PUT"). None matches any method.
    #[serde(default)]
    pub(crate) http_method: Option<String>,
    /// Path to schema file relative to .hurl/schemas/
    pub(crate) schema: String,
}

/// Schema mappings file structure (.hurl/schemas/mappings.json)
#[derive(Debug, Clone, Deserialize)]
struct SchemaMappingsFile {
    #[serde(default)]
    request: Vec<SchemaMapping>,
    #[serde(default)]
    response: Vec<SchemaMapping>,
}

/// Loaded schema with compiled validator and raw schema for snippet generation
pub(crate) struct LoadedSchema {
    /// The compiled JSON schema validator
    pub(crate) validator: jsonschema::Validator,
    /// Raw schema JSON for snippet generation
    pub(crate) schema_json: serde_json::Value,
    /// Source file path for error messages
    pub(crate) path: PathBuf,
}

impl std::fmt::Debug for LoadedSchema {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedSchema")
            .field("path", &self.path)
            .finish()
    }
}

impl LoadedSchema {
    /// Generate a JSON snippet from the schema with VSCode snippet placeholders
    pub(crate) fn generate_snippet(
        &self,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> String {
        let mut placeholder_idx = 1;

        self.schema_to_snippet(&self.schema_json, &mut placeholder_idx, 0, type_defaults)
    }

    /// Convert schema to JSON snippet with placeholders
    fn schema_to_snippet(
        &self,
        schema: &serde_json::Value,
        idx: &mut u32,
        indent: usize,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> String {
        let indent_str = "  ".repeat(indent);
        let inner_indent = "  ".repeat(indent + 1);

        // Check for default/example first
        if let Some(default) = schema.get("default") {
            return self.value_to_snippet(default, idx, indent);
        }
        if let Some(example) = schema.get("example") {
            return self.value_to_snippet(example, idx, indent);
        }

        // An enum: a choice of its values (one value: that value).
        if let Some(enum_values) = schema.get("enum").and_then(|v| v.as_array()) {
            let i = *idx;
            if let Some(choice) = enum_choice(i, enum_values) {
                *idx += 1;
                return choice;
            }
            if let Some(first) = enum_values.first() {
                return self.value_to_snippet(first, idx, indent);
            }
        }

        // Check for const
        if let Some(const_val) = schema.get("const") {
            return self.value_to_snippet(const_val, idx, indent);
        }

        // Handle by type
        let schema_type = schema.get("type").and_then(|v| v.as_str());

        match schema_type {
            Some("object") => {
                let properties = schema.get("properties").and_then(|v| v.as_object());
                let required = schema
                    .get("required")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>())
                    .unwrap_or_default();

                if let Some(props) = properties {
                    // Sort: required fields first, then alphabetical
                    let mut prop_names: Vec<&String> = props.keys().collect();
                    prop_names.sort_by(|a, b| {
                        let a_req = required.contains(&a.as_str());
                        let b_req = required.contains(&b.as_str());
                        match (a_req, b_req) {
                            (true, false) => std::cmp::Ordering::Less,
                            (false, true) => std::cmp::Ordering::Greater,
                            _ => a.cmp(b),
                        }
                    });

                    let mut parts = Vec::new();
                    for name in prop_names {
                        if let Some(prop_schema) = props.get(name) {
                            let value =
                                self.schema_to_snippet(prop_schema, idx, indent + 1, type_defaults);
                            parts.push(format!("{}\"{}\": {}", inner_indent, name, value));
                        }
                    }

                    if parts.is_empty() {
                        format!("{{${}}}", {
                            let i = *idx;
                            *idx += 1;
                            i
                        })
                    } else {
                        format!("{{\n{}\n{}}}", parts.join(",\n"), indent_str)
                    }
                } else {
                    format!("{{${}}}", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                }
            }

            Some("array") => {
                let items = schema.get("items");
                if let Some(item_schema) = items {
                    let item = self.schema_to_snippet(item_schema, idx, indent + 1, type_defaults);
                    format!("[\n{}{}\n{}]", inner_indent, item, indent_str)
                } else {
                    format!("[${}]", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                }
            }

            Some("string") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                let default_str = lookup_type_default(type_defaults, "string", format)
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let i = *idx;
                *idx += 1;
                format!("\"${{{}:{}}}\"", i, default_str)
            }

            Some("number") | Some("integer") => {
                let type_name = schema_type.unwrap_or("number");
                let format = schema.get("format").and_then(|v| v.as_str());
                let default_num = lookup_type_default(type_defaults, type_name, format)
                    .and_then(|v| v.as_i64())
                    .or_else(|| schema.get("minimum").and_then(|v| v.as_i64()))
                    .unwrap_or(0);
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, default_num)
            }

            Some("boolean") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                let default_bool = lookup_type_default(type_defaults, "boolean", format)
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, default_bool)
            }

            Some("null") => "null".to_string(),

            _ => {
                // Unknown type - provide empty placeholder
                let i = *idx;
                *idx += 1;
                format!("${}", i)
            }
        }
    }

    /// Convert a concrete JSON value to snippet format
    fn value_to_snippet(&self, value: &serde_json::Value, idx: &mut u32, indent: usize) -> String {
        match value {
            serde_json::Value::String(s) => {
                let i = *idx;
                *idx += 1;
                format!("\"${{{}:{}}}\"", i, s.replace('"', "\\\""))
            }
            serde_json::Value::Number(n) => {
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, n)
            }
            serde_json::Value::Bool(b) => {
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, b)
            }
            serde_json::Value::Null => "null".to_string(),
            serde_json::Value::Array(arr) => {
                if arr.is_empty() {
                    format!("[${}]", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                } else {
                    let inner_indent = "  ".repeat(indent + 1);
                    let indent_str = "  ".repeat(indent);
                    let items: Vec<String> = arr
                        .iter()
                        .map(|v| {
                            format!(
                                "{}{}",
                                inner_indent,
                                self.value_to_snippet(v, idx, indent + 1)
                            )
                        })
                        .collect();
                    format!("[\n{}\n{}]", items.join(",\n"), indent_str)
                }
            }
            serde_json::Value::Object(obj) => {
                if obj.is_empty() {
                    format!("{{${}}}", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                } else {
                    let inner_indent = "  ".repeat(indent + 1);
                    let indent_str = "  ".repeat(indent);
                    let items: Vec<String> = obj
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "{}\"{}\": {}",
                                inner_indent,
                                k,
                                self.value_to_snippet(v, idx, indent + 1)
                            )
                        })
                        .collect();
                    format!("{{\n{}\n{}}}", items.join(",\n"), indent_str)
                }
            }
        }
    }

    /// Generate plain JSON (no snippets) for preview
    pub(crate) fn generate_example_json(
        &self,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> String {
        let json = self.schema_to_example(&self.schema_json, type_defaults);
        serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".to_string())
    }

    /// Convert schema to example JSON value
    fn schema_to_example(
        &self,
        schema: &serde_json::Value,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> serde_json::Value {
        // Check for default/example first
        if let Some(default) = schema.get("default") {
            return default.clone();
        }
        if let Some(example) = schema.get("example") {
            return example.clone();
        }

        // Check for enum
        if let Some(enum_values) = schema.get("enum").and_then(|v| v.as_array()) {
            if let Some(first) = enum_values.first() {
                return first.clone();
            }
        }

        let schema_type = schema.get("type").and_then(|v| v.as_str());

        match schema_type {
            Some("object") => {
                let mut obj = serde_json::Map::new();
                if let Some(props) = schema.get("properties").and_then(|v| v.as_object()) {
                    for (name, prop_schema) in props {
                        obj.insert(
                            name.clone(),
                            self.schema_to_example(prop_schema, type_defaults),
                        );
                    }
                }
                serde_json::Value::Object(obj)
            }
            Some("array") => {
                if let Some(items) = schema.get("items") {
                    serde_json::Value::Array(vec![self.schema_to_example(items, type_defaults)])
                } else {
                    serde_json::Value::Array(vec![])
                }
            }
            Some("string") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "string", format) {
                    return val.clone();
                }
                serde_json::Value::String(String::new())
            }
            Some("number") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "number", format) {
                    return val.clone();
                }
                serde_json::json!(0)
            }
            Some("integer") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "integer", format) {
                    return val.clone();
                }
                serde_json::json!(0)
            }
            Some("boolean") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "boolean", format) {
                    return val.clone();
                }
                serde_json::json!(true)
            }
            Some("null") => serde_json::Value::Null,
            _ => serde_json::Value::Null,
        }
    }
}

/// Schema cache indexed by workspace root
#[derive(Debug, Default)]
pub(crate) struct SchemaCache {
    /// Request body schemas: (url_pattern, content_type) -> schema
    pub(crate) request_schemas: Vec<(SchemaMapping, LoadedSchema)>,
    /// Response body schemas: (url_pattern, content_type) -> schema
    pub(crate) response_schemas: Vec<(SchemaMapping, LoadedSchema)>,
    /// User-configurable type/format defaults from defaults.schema.json
    pub(crate) type_defaults: Option<serde_json::Map<String, serde_json::Value>>,
}

fn url_matches_pattern(url: &str, pattern: &str) -> bool {
    // Extract path from URL for matching
    let path = url.split('?').next().unwrap_or(url);
    let path = path
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let path = path.split('/').skip(1).collect::<Vec<_>>().join("/");

    // Simple pattern matching: ** matches anything, * matches single segment
    let pattern_parts: Vec<&str> = pattern.split('/').collect();
    let path_parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

    match_pattern_parts(&pattern_parts, &path_parts)
}

pub(crate) fn match_pattern_parts(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }

    let p = pattern[0];
    if p == "**" {
        // ** matches zero or more segments
        for i in 0..=path.len() {
            if match_pattern_parts(&pattern[1..], &path[i..]) {
                return true;
            }
        }
        false
    } else if path.is_empty() {
        false
    } else if p == "*" || p == path[0] {
        match_pattern_parts(&pattern[1..], &path[1..])
    } else {
        false
    }
}

/// A snippet choice of an enum's values (None with fewer than two). When every value is a
/// string the quotes go outside the choice, so typing over it still gives a JSON string.
pub(crate) fn enum_choice(idx: u32, values: &[serde_json::Value]) -> Option<String> {
    let esc = |t: &str| {
        t.replace('\\', "\\\\")
            .replace(',', "\\,")
            .replace('|', "\\|")
            .replace('$', "\\$")
    };
    let values: Vec<&serde_json::Value> = values
        .iter()
        .filter(|v| !v.is_object() && !v.is_array())
        .collect();
    if values.len() < 2 {
        return None;
    }
    if values.iter().all(|v| v.is_string()) {
        let inner: Vec<String> = values
            .iter()
            .map(|v| {
                let json = v.to_string();
                esc(&json[1..json.len() - 1])
            })
            .collect();
        return Some(format!("\"${{{}|{}|}}\"", idx, inner.join(",")));
    }
    let all: Vec<String> = values.iter().map(|v| esc(&v.to_string())).collect();
    Some(format!("${{{}|{}|}}", idx, all.join(",")))
}

/// Look up a default value from user-configurable type defaults.
/// Tries `type:format` first (e.g. `string:email`), then `type` alone.
pub(crate) fn lookup_type_default<'a>(
    defaults: Option<&'a serde_json::Map<String, serde_json::Value>>,
    type_name: &str,
    format: Option<&str>,
) -> Option<&'a serde_json::Value> {
    let map = defaults?;
    if let Some(fmt) = format {
        let key = format!("{}:{}", type_name, fmt);
        if let Some(val) = map.get(&key) {
            return Some(val);
        }
    }
    map.get(type_name)
}

/// Build a Markdown documentation string from schema property metadata.
/// Used by both completion `documentation` and hover content.
pub(crate) fn build_schema_property_docs(
    prop_name: &str,
    prop_schema: &serde_json::Value,
    schema_name: &str,
    is_required: bool,
) -> String {
    let mut parts = Vec::new();

    // Header: **"email"** — `string` (`email`)
    let prop_type = prop_schema
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("any");
    let format = prop_schema.get("format").and_then(|v| v.as_str());
    let header = if let Some(fmt) = format {
        format!("**\"{}\"** — `{}` (`{}`)", prop_name, prop_type, fmt)
    } else {
        format!("**\"{}\"** — `{}`", prop_name, prop_type)
    };
    parts.push(header);

    // Description or title
    if let Some(desc) = prop_schema.get("description").and_then(|v| v.as_str()) {
        parts.push(String::new());
        parts.push(desc.to_string());
    } else if let Some(title) = prop_schema.get("title").and_then(|v| v.as_str()) {
        parts.push(String::new());
        parts.push(title.to_string());
    }

    // Required status
    parts.push(String::new());
    parts.push(format!(
        "**Required:** {}",
        if is_required { "yes" } else { "no" }
    ));

    // Constraints
    let mut constraints = Vec::new();
    if let Some(v) = prop_schema.get("minLength").and_then(|v| v.as_u64()) {
        constraints.push(format!("minLength: {}", v));
    }
    if let Some(v) = prop_schema.get("maxLength").and_then(|v| v.as_u64()) {
        constraints.push(format!("maxLength: {}", v));
    }
    if let Some(v) = prop_schema.get("minimum") {
        if let Some(n) = v.as_f64() {
            if n == (n as i64) as f64 {
                constraints.push(format!("minimum: {}", n as i64));
            } else {
                constraints.push(format!("minimum: {}", n));
            }
        }
    }
    if let Some(v) = prop_schema.get("maximum") {
        if let Some(n) = v.as_f64() {
            if n == (n as i64) as f64 {
                constraints.push(format!("maximum: {}", n as i64));
            } else {
                constraints.push(format!("maximum: {}", n));
            }
        }
    }
    if let Some(pat) = prop_schema.get("pattern").and_then(|v| v.as_str()) {
        constraints.push(format!("pattern: `{}`", pat));
    }
    if !constraints.is_empty() {
        parts.push(format!("**Constraints:** {}", constraints.join(", ")));
    }

    // Enum values
    if let Some(enum_vals) = prop_schema.get("enum").and_then(|v| v.as_array()) {
        let vals: Vec<String> = enum_vals
            .iter()
            .filter_map(|v| match v {
                serde_json::Value::String(s) => Some(format!("`\"{}\"`", s)),
                serde_json::Value::Number(n) => Some(format!("`{}`", n)),
                serde_json::Value::Bool(b) => Some(format!("`{}`", b)),
                serde_json::Value::Null => Some("`null`".to_string()),
                _ => None,
            })
            .collect();
        parts.push(format!("**Enum:** {}", vals.join(", ")));
    }

    // Array items
    if prop_type == "array" {
        if let Some(items) = prop_schema.get("items") {
            let item_type = items.get("type").and_then(|v| v.as_str()).unwrap_or("any");
            let item_fmt = items.get("format").and_then(|v| v.as_str());
            if let Some(fmt) = item_fmt {
                parts.push(format!("**Items:** `{}` (`{}`)", item_type, fmt));
            } else {
                parts.push(format!("**Items:** `{}`", item_type));
            }
        }
    }

    // Default value
    if let Some(default) = prop_schema.get("default") {
        let val_str = match default {
            serde_json::Value::String(s) => format!("`\"{}\"`", s),
            other => format!("`{}`", other),
        };
        parts.push(format!("**Default:** {}", val_str));
    }

    // Example
    if let Some(example) = prop_schema.get("example") {
        let val_str = match example {
            serde_json::Value::String(s) => format!("`\"{}\"`", s),
            other => format!("`{}`", other),
        };
        parts.push(format!("**Example:** {}", val_str));
    }

    // Source schema
    parts.push(String::new());
    parts.push(format!("*from {}.schema.json*", schema_name));

    parts.join("\n")
}

/// Build a concise one-liner for completion `detail` field.
/// Examples: `string (email) — users`, `integer [1..12] — payment`, `string enum(3) — payment`
pub(crate) fn build_schema_detail_summary(
    prop_schema: &serde_json::Value,
    schema_name: &str,
) -> String {
    let prop_type = prop_schema
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("any");
    let format = prop_schema.get("format").and_then(|v| v.as_str());
    let enum_vals = prop_schema.get("enum").and_then(|v| v.as_array());
    let minimum = prop_schema.get("minimum").and_then(|v| v.as_f64());
    let maximum = prop_schema.get("maximum").and_then(|v| v.as_f64());

    let type_part = if let Some(enum_arr) = enum_vals {
        format!("{} enum({})", prop_type, enum_arr.len())
    } else if let (Some(min), Some(max)) = (minimum, maximum) {
        let min_str = if min == (min as i64) as f64 {
            format!("{}", min as i64)
        } else {
            format!("{}", min)
        };
        let max_str = if max == (max as i64) as f64 {
            format!("{}", max as i64)
        } else {
            format!("{}", max)
        };
        format!("{} [{}..{}]", prop_type, min_str, max_str)
    } else if let Some(fmt) = format {
        format!("{} ({})", prop_type, fmt)
    } else {
        prop_type.to_string()
    };

    format!("{}\u{2003}\u{2014} {}", type_part, schema_name)
}

/// Completion items for the keys under the typed path, from the entry's last response body.
/// A JSON value with the shape a schema describes: each object property, one item
/// per array, and a sample scalar of each type. Local `$ref`s, `allOf` and the first
/// `oneOf`/`anyOf` branch are followed.
pub(crate) fn schema_skeleton(
    schema: &serde_json::Value,
    root: &serde_json::Value,
    depth: usize,
) -> serde_json::Value {
    use serde_json::{json, Map, Value};
    if depth > 10 {
        return Value::Null;
    }
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        if let Some(target) = r.strip_prefix('#').and_then(|p| root.pointer(p)) {
            return schema_skeleton(target, root, depth + 1);
        }
        return Value::Null;
    }
    if let Some(all) = schema.get("allOf").and_then(Value::as_array) {
        let mut merged = Map::new();
        for part in all {
            if let Value::Object(m) = schema_skeleton(part, root, depth + 1) {
                merged.extend(m);
            }
        }
        if let Value::Object(m) = schema_skeleton(
            &json!({"properties": schema.get("properties").cloned().unwrap_or(Value::Null)}),
            root,
            depth + 1,
        ) {
            merged.extend(m);
        }
        return Value::Object(merged);
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(first) = schema
            .get(key)
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        {
            return schema_skeleton(first, root, depth + 1);
        }
    }
    let ty = schema.get("type").and_then(|t| match t {
        Value::String(s) => Some(s.as_str()),
        Value::Array(a) => a.iter().filter_map(Value::as_str).find(|s| *s != "null"),
        _ => None,
    });
    match ty {
        Some("array") => Value::Array(vec![schema_skeleton(
            schema.get("items").unwrap_or(&Value::Null),
            root,
            depth + 1,
        )]),
        Some("string") => Value::String(String::new()),
        Some("integer") | Some("number") => json!(0),
        Some("boolean") => Value::Bool(true),
        _ => match schema.get("properties").and_then(Value::as_object) {
            Some(props) => Value::Object(
                props
                    .iter()
                    .map(|(k, v)| (k.clone(), schema_skeleton(v, root, depth + 1)))
                    .collect(),
            ),
            None if ty == Some("object") => Value::Object(Map::new()),
            None => Value::Null,
        },
    }
}

/// Params of `hurl/requestSchema`: the request at `line` (0-based) of `uri`.
#[derive(Debug, serde::Deserialize)]
pub struct RequestSchemaParams {
    pub uri: Url,
    pub line: u32,
}

impl HurlLanguageServer {
    /// Reload schemas for the workspace that contains the given file path.
    /// Clears the cached schemas so they are re-read from disk on next use.
    pub(crate) async fn reload_schemas(&self, changed_path: &str) {
        // Find which workspace root owns this path and clear its cache
        let matching_root: Option<String> = self
            .schemas
            .iter()
            .find(|entry| changed_path.starts_with(entry.key().as_str()))
            .map(|entry| entry.key().clone());

        if let Some(root_key) = matching_root {
            self.schemas.remove(&root_key);
            log(&format!("Schema cache cleared for workspace: {}", root_key));
        } else {
            // Fallback: clear all schema caches
            self.schemas.clear();
            log("Schema cache cleared (all workspaces)");
        }
        self.client
            .log_message(MessageType::INFO, "Schemas reloaded")
            .await;
    }

    /// Load JSON schemas from .hurl/schemas/ directory
    pub(crate) fn load_schemas(&self, root: &Path) -> SchemaCache {
        let mut cache = SchemaCache::default();
        let schemas_dir = root.join(".hurl/schemas");

        if !schemas_dir.exists() {
            return cache;
        }

        // Load request schemas from .hurl/schemas/request/
        let request_dir = schemas_dir.join("request");
        if request_dir.exists() {
            self.load_schemas_from_dir(&request_dir, &mut cache.request_schemas);
        }

        // Load response schemas from .hurl/schemas/response/
        let response_dir = schemas_dir.join("response");
        if response_dir.exists() {
            self.load_schemas_from_dir(&response_dir, &mut cache.response_schemas);
        }

        // Schemas written by `hurl-tools sync`: `<source>.<op>.request.schema.json` for
        // request bodies, `<source>.<op>.<status>.schema.json` for responses.
        let generated_dir = schemas_dir.join("generated");
        if let Ok(entries) = fs::read_dir(&generated_dir) {
            let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            files.sort();
            for path in files {
                let name = path
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default();
                if !name.ends_with(".schema.json") {
                    continue;
                }
                if let Some(pair) = self.load_schema_with_metadata(&path) {
                    if name.ends_with(".request.schema.json") {
                        cache.request_schemas.push(pair);
                    } else {
                        cache.response_schemas.push(pair);
                    }
                }
            }
        }

        // Also check for a mapping file: .hurl/schemas/mappings.json
        let mappings_path = schemas_dir.join("mappings.json");
        if mappings_path.exists() {
            if let Ok(content) = fs::read_to_string(&mappings_path) {
                if let Ok(mappings) = serde_json::from_str::<SchemaMappingsFile>(&content) {
                    for mapping in mappings.request {
                        let schema_path = schemas_dir.join(&mapping.schema);
                        if let Some(loaded) = self.load_schema_file(&schema_path) {
                            cache.request_schemas.push((mapping, loaded));
                        }
                    }
                    for mapping in mappings.response {
                        let schema_path = schemas_dir.join(&mapping.schema);
                        if let Some(loaded) = self.load_schema_file(&schema_path) {
                            cache.response_schemas.push((mapping, loaded));
                        }
                    }
                }
            }
        }

        // Load user-configurable type defaults from defaults.schema.json
        let defaults_path = schemas_dir.join("defaults.schema.json");
        if defaults_path.exists() {
            if let Ok(content) = fs::read_to_string(&defaults_path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(map) = val.as_object() {
                        cache.type_defaults = Some(map.clone());
                    }
                }
            }
        }

        cache
    }

    /// Load schemas from a directory, extracting URL pattern from schema metadata
    fn load_schemas_from_dir(&self, dir: &Path, schemas: &mut Vec<(SchemaMapping, LoadedSchema)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let filename = path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default();
            if filename.ends_with(".schema.json") {
                if let Some((mapping, loaded)) = self.load_schema_with_metadata(&path) {
                    schemas.push((mapping, loaded));
                }
            }
        }
    }

    /// Load schema file and extract mapping from metadata fields
    ///
    /// Supports these fields in the schema:
    /// - `x-url`: URL pattern (glob) to match against request URLs
    /// - `x-content-type`: Content-Type to match (optional, defaults to application/json)
    ///
    /// Falls back to filename as URL pattern if `x-url` not specified.
    fn load_schema_with_metadata(&self, path: &Path) -> Option<(SchemaMapping, LoadedSchema)> {
        let content = fs::read_to_string(path).ok()?;
        let schema_value: serde_json::Value = serde_json::from_str(&content).ok()?;

        // Extract metadata from schema
        let url_pattern = schema_value
            .get("x-url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                // Fallback: use filename as pattern (strip .schema.json suffix)
                let pattern = path
                    .file_name()
                    .map(|s| {
                        let name = s.to_string_lossy().to_string();
                        name.trim_end_matches(".schema.json")
                            .trim_end_matches(".json")
                            .to_string()
                    })
                    .unwrap_or_default();
                format!("**/{}", pattern)
            });

        let content_type = schema_value
            .get("x-content-type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| Some("application/json".to_string()));

        // `x-method` is what `hurl-tools sync` writes; `x-http-method` the older name.
        let http_method = schema_value
            .get("x-http-method")
            .or_else(|| schema_value.get("x-method"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_uppercase());

        let validator = jsonschema::validator_for(&schema_value).ok()?;

        let mapping = SchemaMapping {
            url_pattern,
            content_type,
            http_method,
            schema: path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
        };

        Some((
            mapping,
            LoadedSchema {
                validator,
                schema_json: schema_value,
                path: path.to_path_buf(),
            },
        ))
    }

    /// Load and compile a single schema file (without metadata extraction)
    fn load_schema_file(&self, path: &Path) -> Option<LoadedSchema> {
        let content = fs::read_to_string(path).ok()?;
        let schema_value: serde_json::Value = serde_json::from_str(&content).ok()?;
        let validator = jsonschema::validator_for(&schema_value).ok()?;
        Some(LoadedSchema {
            validator,
            schema_json: schema_value,
            path: path.to_path_buf(),
        })
    }

    /// Find matching schema for a URL, content type, and HTTP method
    pub(crate) fn find_schema<'a>(
        &self,
        schemas: &'a [(SchemaMapping, LoadedSchema)],
        url: &str,
        content_type: Option<&str>,
        http_method: Option<&str>,
    ) -> Option<&'a LoadedSchema> {
        for (mapping, schema) in schemas {
            // Check content type if specified
            if let Some(ref ct) = mapping.content_type {
                if let Some(actual_ct) = content_type {
                    if !actual_ct.contains(ct) {
                        continue;
                    }
                }
            }

            // Check HTTP method filter
            match (&mapping.http_method, http_method) {
                (None, _) => {}              // No method filter on schema — matches all methods
                (Some(_), None) => continue, // Schema requires specific method but request has none
                (Some(expected), Some(actual)) => {
                    if !expected.eq_ignore_ascii_case(actual) {
                        continue;
                    }
                }
            }

            // Check URL pattern (simple glob matching)
            if url_matches_pattern(url, &mapping.url_pattern) {
                return Some(schema);
            }
        }
        None
    }

    /// Find the line number of a property definition in a schema file.
    /// Searches for `"propertyName"` within a `"properties"` block first,
    /// then falls back to finding it anywhere in the file.
    /// Returns a 0-indexed line number.
    pub(crate) fn find_property_line_in_schema(
        schema_path: &Path,
        property_name: &str,
    ) -> Option<u32> {
        let content = fs::read_to_string(schema_path).ok()?;
        let target = format!("\"{}\"", property_name);
        let mut in_properties = false;

        // First pass: find within "properties" block
        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.contains("\"properties\"") && trimmed.contains('{') {
                in_properties = true;
                continue;
            }
            if trimmed == "\"properties\": {" || trimmed == "\"properties\":{" {
                in_properties = true;
                continue;
            }
            // Also handle "properties" on one line and { on the next
            if trimmed == "\"properties\":" {
                in_properties = true;
                continue;
            }
            if in_properties && trimmed.contains(&target) {
                return Some(i as u32);
            }
        }

        // Fallback: find anywhere in the file
        for (i, line) in content.lines().enumerate() {
            if line.contains(&target) {
                return Some(i as u32);
            }
        }

        None
    }

    /// `hurl/requestSchema`: what the project's schemas say about the request at a line,
    /// for the request form. `form` and `multipart` are the JSON schemas matched by URL and
    /// media type (`name`, `path`, `required`, `properties`); `query` lists the synced
    /// operation's query parameters. Missing parts are null.
    pub async fn request_schema(
        &self,
        params: RequestSchemaParams,
    ) -> tower_lsp::jsonrpc::Result<serde_json::Value> {
        let content = match self.documents.get(&params.uri.to_string()) {
            Some(c) => c.clone(),
            None => params
                .uri
                .to_file_path()
                .ok()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default(),
        };
        Ok(self.request_schema_for(&params.uri, &content, params.line as usize))
    }

    pub(crate) fn request_schema_for(
        &self,
        uri: &Url,
        content: &str,
        line: usize,
    ) -> serde_json::Value {
        let lines: Vec<&str> = content.lines().collect();
        let (Some(root), Some(url)) = (
            self.get_workspace_root(uri),
            find_current_entry_url(&lines, line.min(lines.len().saturating_sub(1))),
        ) else {
            return serde_json::json!({ "form": null, "multipart": null, "json": null, "query": null });
        };
        let method = find_current_entry_method(&lines, line);
        let root_key = root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key)
            .or_insert_with(|| self.load_schemas(&root));
        let pick = |media: &str| -> serde_json::Value {
            match self.find_schema(
                &schemas.request_schemas,
                &url,
                Some(media),
                method.as_deref(),
            ) {
                Some(s) => serde_json::json!({
                    "name": payloads::schema_name(&s.path),
                    "path": s.path.to_string_lossy(),
                    "required": s.schema_json.get("required").cloned().unwrap_or(serde_json::json!([])),
                    "additionalProperties": s.schema_json.get("additionalProperties").cloned().unwrap_or(serde_json::Value::Null),
                    "properties": s.schema_json.get("properties").cloned().unwrap_or(serde_json::json!({})),
                }),
                None => serde_json::Value::Null,
            }
        };
        let form = pick("application/x-www-form-urlencoded");
        let multipart = pick("multipart/form-data");
        // A JSON body: the same snippet as typing `{` gives, to insert and Tab through.
        let json = match self.find_schema(
            &schemas.request_schemas,
            &url,
            Some("application/json"),
            method.as_deref(),
        ) {
            Some(s) => serde_json::json!({
                "name": payloads::schema_name(&s.path),
                "path": s.path.to_string_lossy(),
                "snippet": s.generate_snippet(schemas.type_defaults.as_ref()),
            }),
            None => serde_json::Value::Null,
        };
        drop(schemas);
        let ops = query_params::operations(&root);
        let query = method
            .as_deref()
            .and_then(|m| query_params::match_operation(&ops, m, &url))
            .map(|op| {
                serde_json::json!({
                    "operation": op.id,
                    "params": op.query.iter().map(|p| serde_json::json!({
                        "name": p.name,
                        "required": p.required,
                        "schema": p.schema,
                        "description": p.description,
                    })).collect::<Vec<_>>(),
                })
            })
            .unwrap_or(serde_json::Value::Null);
        serde_json::json!({ "form": form, "multipart": multipart, "json": json, "query": query })
    }
}

#[cfg(test)]
mod tests;
