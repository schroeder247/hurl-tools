//! Schema management commands.
//!
//! Supports pulling JSON schemas from OpenAPI 3.x specifications
//! and listing schemas in the current project.

use anyhow::{Context, Result};
use openapiv3::{OpenAPI, ReferenceOr, Schema, SchemaKind, Type};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::sync::generate::file_stem;

/// Pull schemas from an OpenAPI/Swagger specification.
pub fn pull_schemas(from: &str, output: &Path) -> Result<()> {
    let content = if from.starts_with("http://") || from.starts_with("https://") {
        crate::sync::fetch(from, &[])
            .with_context(|| format!("Failed to download OpenAPI spec: {}", from))?
    } else {
        fs::read_to_string(from)
            .with_context(|| format!("Failed to read OpenAPI spec: {}", from))?
    };

    let yaml =
        from.ends_with(".yaml") || from.ends_with(".yml") || !content.trim_start().starts_with('{');
    let spec: OpenAPI = if yaml {
        serde_yaml::from_str(&content)
            .with_context(|| format!("Failed to parse YAML OpenAPI spec: {}", from))?
    } else {
        serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse JSON OpenAPI spec: {}", from))?
    };

    fs::create_dir_all(output)
        .with_context(|| format!("Failed to create output directory: {}", output.display()))?;

    let mut generated = 0;
    let mut registry_defs = BTreeMap::new();
    let mut names = BTreeSet::new();

    for (path, path_item) in &spec.paths.paths {
        let path_item = match path_item {
            ReferenceOr::Item(item) => item,
            ReferenceOr::Reference { .. } => continue,
        };

        // Process each operation that has a request body
        let operations = [
            ("post", &path_item.post),
            ("put", &path_item.put),
            ("patch", &path_item.patch),
            ("delete", &path_item.delete),
        ];

        for (method, op) in &operations {
            let op = match op {
                Some(op) => op,
                None => continue,
            };

            let request_body = match &op.request_body {
                Some(ReferenceOr::Item(body)) => body,
                Some(ReferenceOr::Reference { reference }) => {
                    // Try to resolve component reference
                    if let Some(body) = resolve_request_body_ref(&spec, reference) {
                        body
                    } else {
                        continue;
                    }
                }
                None => continue,
            };

            // Extract JSON schema from request body
            let json_content = request_body.content.get("application/json");
            let content_entry = json_content.or_else(|| {
                request_body
                    .content
                    .iter()
                    .find(|(k, _)| k.contains("json"))
                    .map(|(_, v)| v)
            });

            let media_type = match content_entry {
                Some(mt) => mt,
                None => continue,
            };

            let schema = match &media_type.schema {
                Some(schema) => schema,
                None => continue,
            };

            // Resolve the schema to JSON
            let json_schema = resolve_schema_to_json(&spec, schema, &mut Refs::default());

            if json_schema.is_null() {
                continue;
            }

            // Build the output schema with x-url and x-content-type
            let url_pattern = path_to_url_pattern(path);
            // `/v1/users` and `/v2/users` would both be `users`.
            // An id such as `../../x` must not lead out of the folder.
            let base = file_stem(&derive_schema_name(path, method, &op.operation_id));
            let mut schema_name = base.clone();
            let mut n = 2;
            while !names.insert(schema_name.to_lowercase()) {
                schema_name = format!("{base}-{n}");
                n += 1;
            }

            let mut output_schema = serde_json::Map::new();
            output_schema.insert(
                "$schema".to_string(),
                serde_json::Value::String(
                    "https://json-schema.org/draft/2020-12/schema".to_string(),
                ),
            );
            output_schema.insert("x-url".to_string(), serde_json::Value::String(url_pattern));
            output_schema.insert(
                "x-content-type".to_string(),
                serde_json::Value::String("application/json".to_string()),
            );

            // Merge the resolved schema properties
            if let serde_json::Value::Object(props) = json_schema {
                for (k, v) in props {
                    if k != "$schema" {
                        output_schema.insert(k, v);
                    }
                }
            }

            let filename = format!("{}.schema.json", schema_name);
            let output_path = output.join(&filename);
            let pretty = serde_json::to_string_pretty(&serde_json::Value::Object(output_schema))?;
            fs::write(&output_path, format!("{}\n", pretty))?;
            println!("  Created: {}", output_path.display());
            generated += 1;

            registry_defs.insert(
                schema_name.clone(),
                serde_json::json!({ "$ref": format!("request/{}", filename) }),
            );
        }
    }

    if generated == 0 {
        println!("No request body schemas found in the OpenAPI spec.");
        return Ok(());
    }

    // Update or create the master schema registry
    let registry_path = output
        .parent()
        .unwrap_or(Path::new("."))
        .join("schemas.json");

    let mut registry = if registry_path.exists() {
        let content = fs::read_to_string(&registry_path)?;
        // Never replace a registry that has a typo with an empty one.
        serde_json::from_str::<serde_json::Value>(&content)
            .with_context(|| format!("{} is not valid JSON", registry_path.display()))?
    } else {
        serde_json::json!({})
    };

    // Merge new defs into existing registry
    let registry_obj = registry
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Schema registry is not a JSON object"))?;
    registry_obj.entry("$schema").or_insert_with(|| {
        serde_json::Value::String("https://json-schema.org/draft/2020-12/schema".to_string())
    });
    registry_obj
        .entry("title")
        .or_insert_with(|| serde_json::Value::String("Hurl Schema Registry".to_string()));
    registry_obj.entry("description").or_insert_with(|| {
        serde_json::Value::String("Master index of all schemas for this project".to_string())
    });

    let defs = registry_obj
        .entry("$defs")
        .or_insert_with(|| serde_json::json!({}));

    if let serde_json::Value::Object(defs_map) = defs {
        for (name, ref_val) in &registry_defs {
            defs_map.insert(name.clone(), ref_val.clone());
        }
    }

    let pretty = serde_json::to_string_pretty(&registry)?;
    fs::write(&registry_path, format!("{}\n", pretty))?;

    println!("\n  Generated {} schema(s) from {}", generated, from);
    println!("  Updated registry: {}", registry_path.display());

    Ok(())
}

/// List schemas in the current project.
pub fn list_schemas() -> Result<()> {
    let schemas_dir = Path::new(".hurl/schemas/request");

    if !schemas_dir.exists() {
        println!("No schemas directory found at .hurl/schemas/request/");
        println!("\nTo add schemas, create .hurl/schemas/request/<name>.schema.json files.");
        return Ok(());
    }

    let mut found = false;
    for entry in fs::read_dir(schemas_dir)?.flatten() {
        let path = entry.path();
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        if filename.ends_with(".schema.json") {
            if !found {
                println!("Schemas in .hurl/schemas/request/:\n");
                found = true;
            }

            let name = filename.trim_end_matches(".schema.json");

            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(schema) = serde_json::from_str::<serde_json::Value>(&content) {
                    let url = schema
                        .get("x-url")
                        .and_then(|u| u.as_str())
                        .unwrap_or("(no x-url)");
                    let content_type = schema
                        .get("x-content-type")
                        .and_then(|c| c.as_str())
                        .unwrap_or("application/json");
                    println!("  {} -> {} [{}]", name, url, content_type);
                    continue;
                }
            }

            println!("  {}", name);
        }
    }

    if !found {
        println!("No .schema.json files found in .hurl/schemas/request/");
    }

    Ok(())
}

/// Convert an OpenAPI path to a glob URL pattern.
///
/// `/users` → `**/users`
/// `/users/{id}` → `**/users/*`
/// `/api/v1/posts/{postId}/comments` → `**/api/v1/posts/*/comments`
fn path_to_url_pattern(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let pattern_segments: Vec<String> = segments
        .iter()
        .map(|s| {
            if s.starts_with('{') && s.ends_with('}') {
                "*".to_string()
            } else {
                s.to_string()
            }
        })
        .collect();

    format!("**/{}", pattern_segments.join("/"))
}

/// Derive a schema filename from the path and method.
///
/// Prefers operation_id if available, otherwise builds from path.
fn derive_schema_name(path: &str, method: &str, operation_id: &Option<String>) -> String {
    if let Some(op_id) = operation_id {
        // Convert camelCase/PascalCase to kebab-case, handling consecutive uppercase (e.g. "HTTP" -> "http")
        let mut result = String::new();
        let chars: Vec<char> = op_id.chars().collect();
        for (i, &ch) in chars.iter().enumerate() {
            if ch.is_uppercase() && i > 0 {
                let prev_upper = chars[i - 1].is_uppercase();
                let next_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
                // Insert hyphen before: lowercase->uppercase, or end of uppercase run before lowercase
                if !prev_upper || next_lower {
                    result.push('-');
                }
            }
            result.push(ch.to_ascii_lowercase());
        }
        return result;
    }

    // Build from path: /api/v1/users/{id} → users
    let segments: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty() && !s.starts_with('{'))
        .collect();

    let base = segments.last().unwrap_or(&"unknown");

    // If method is not POST (the typical "create" method), prefix with method
    if method != "post" {
        format!("{}-{}", method, base)
    } else {
        base.to_string()
    }
}

/// How deep `$ref`s are followed. Specs whose schemas all refer to each other would grow
/// without end otherwise.
const REF_DEPTH: usize = 5;
/// How many `$ref`s one schema may copy in.
const REF_BUDGET: usize = 500;

/// The `$ref`s being followed, and how many were.
#[derive(Default)]
struct Refs {
    open: Vec<String>,
    followed: usize,
}

/// Resolve a schema reference or inline schema to a JSON value. A schema that contains
/// itself becomes an open one, which takes any value, at its second visit.
fn resolve_schema_to_json(
    spec: &OpenAPI,
    schema_ref: &ReferenceOr<Schema>,
    refs: &mut Refs,
) -> serde_json::Value {
    match schema_ref {
        ReferenceOr::Reference { reference } => {
            let Some(schema) = resolve_schema_ref(spec, reference) else {
                return serde_json::Value::Null;
            };
            if refs.open.contains(reference)
                || refs.open.len() >= REF_DEPTH
                || refs.followed >= REF_BUDGET
            {
                let name = reference.rsplit('/').next().unwrap_or(reference);
                return serde_json::json!({ "description": format!("(see {name})") });
            }
            refs.followed += 1;
            refs.open.push(reference.clone());
            let json = schema_to_json_schema(spec, schema, refs);
            refs.open.pop();
            json
        }
        ReferenceOr::Item(schema) => schema_to_json_schema(spec, schema, refs),
    }
}

/// Resolve a $ref string like "#/components/schemas/User" to a Schema.
fn resolve_schema_ref<'a>(spec: &'a OpenAPI, reference: &str) -> Option<&'a Schema> {
    let prefix = "#/components/schemas/";
    if let Some(name) = reference.strip_prefix(prefix) {
        if let Some(ReferenceOr::Item(schema)) = spec.components.as_ref()?.schemas.get(name) {
            return Some(schema);
        }
    }
    None
}

/// Resolve a request body $ref.
fn resolve_request_body_ref<'a>(
    spec: &'a OpenAPI,
    reference: &str,
) -> Option<&'a openapiv3::RequestBody> {
    let prefix = "#/components/requestBodies/";
    if let Some(name) = reference.strip_prefix(prefix) {
        if let Some(ReferenceOr::Item(body)) = spec.components.as_ref()?.request_bodies.get(name) {
            return Some(body);
        }
    }
    None
}

/// Convert an OpenAPI Schema to a JSON Schema value.
fn schema_to_json_schema(spec: &OpenAPI, schema: &Schema, refs: &mut Refs) -> serde_json::Value {
    let mut result = serde_json::Map::new();

    // Add description if present
    if let Some(ref desc) = schema.schema_data.description {
        result.insert(
            "description".to_string(),
            serde_json::Value::String(desc.clone()),
        );
    }

    // Add title if present
    if let Some(ref title) = schema.schema_data.title {
        result.insert(
            "title".to_string(),
            serde_json::Value::String(title.clone()),
        );
    }

    // Add example if present
    if let Some(ref example) = schema.schema_data.example {
        result.insert("example".to_string(), example.clone());
    }

    // Add default if present
    if let Some(ref default) = schema.schema_data.default {
        result.insert("default".to_string(), default.clone());
    }

    match &schema.schema_kind {
        SchemaKind::Type(Type::Object(obj)) => {
            result.insert(
                "type".to_string(),
                serde_json::Value::String("object".to_string()),
            );

            if !obj.properties.is_empty() {
                let mut props = serde_json::Map::new();
                for (name, prop_schema) in &obj.properties {
                    let unboxed = prop_schema.clone().unbox();
                    let prop_json = resolve_schema_to_json(spec, &unboxed, refs);
                    if !prop_json.is_null() {
                        props.insert(name.clone(), prop_json);
                    }
                }
                if !props.is_empty() {
                    result.insert("properties".to_string(), serde_json::Value::Object(props));
                }
            }

            if !obj.required.is_empty() {
                let required: Vec<serde_json::Value> = obj
                    .required
                    .iter()
                    .map(|s| serde_json::Value::String(s.clone()))
                    .collect();
                result.insert("required".to_string(), serde_json::Value::Array(required));
            }

            if let Some(ref additional) = obj.additional_properties {
                match additional {
                    openapiv3::AdditionalProperties::Any(b) => {
                        result.insert(
                            "additionalProperties".to_string(),
                            serde_json::Value::Bool(*b),
                        );
                    }
                    openapiv3::AdditionalProperties::Schema(s) => {
                        let additional_json = resolve_schema_to_json(spec, s, refs);
                        if !additional_json.is_null() {
                            result.insert("additionalProperties".to_string(), additional_json);
                        }
                    }
                }
            }
        }
        SchemaKind::Type(Type::Array(arr)) => {
            result.insert(
                "type".to_string(),
                serde_json::Value::String("array".to_string()),
            );
            if let Some(ref items) = arr.items {
                let unboxed = items.clone().unbox();
                let items_json = resolve_schema_to_json(spec, &unboxed, refs);
                if !items_json.is_null() {
                    result.insert("items".to_string(), items_json);
                }
            }
            if let Some(min) = arr.min_items {
                result.insert("minItems".to_string(), serde_json::json!(min));
            }
            if let Some(max) = arr.max_items {
                result.insert("maxItems".to_string(), serde_json::json!(max));
            }
        }
        SchemaKind::Type(Type::String(s)) => {
            result.insert(
                "type".to_string(),
                serde_json::Value::String("string".to_string()),
            );
            match &s.format {
                openapiv3::VariantOrUnknownOrEmpty::Item(format) => {
                    let format_str = match format {
                        openapiv3::StringFormat::DateTime => "date-time",
                        openapiv3::StringFormat::Date => "date",
                        openapiv3::StringFormat::Password => "password",
                        openapiv3::StringFormat::Byte => "byte",
                        openapiv3::StringFormat::Binary => "binary",
                    };
                    result.insert(
                        "format".to_string(),
                        serde_json::Value::String(format_str.to_string()),
                    );
                }
                openapiv3::VariantOrUnknownOrEmpty::Unknown(format) => {
                    result.insert(
                        "format".to_string(),
                        serde_json::Value::String(format.clone()),
                    );
                }
                openapiv3::VariantOrUnknownOrEmpty::Empty => {}
            }
            if let Some(min) = s.min_length {
                result.insert("minLength".to_string(), serde_json::json!(min));
            }
            if let Some(max) = s.max_length {
                result.insert("maxLength".to_string(), serde_json::json!(max));
            }
            if let Some(ref pattern) = s.pattern {
                result.insert(
                    "pattern".to_string(),
                    serde_json::Value::String(pattern.clone()),
                );
            }
            if !s.enumeration.is_empty() {
                let values: Vec<serde_json::Value> = s
                    .enumeration
                    .iter()
                    .filter_map(|v| v.as_ref().map(|s| serde_json::Value::String(s.clone())))
                    .collect();
                if !values.is_empty() {
                    result.insert("enum".to_string(), serde_json::Value::Array(values));
                }
            }
        }
        SchemaKind::Type(Type::Number(n)) => {
            result.insert(
                "type".to_string(),
                serde_json::Value::String("number".to_string()),
            );
            if let Some(min) = n.minimum {
                result.insert("minimum".to_string(), serde_json::json!(min));
            }
            if let Some(max) = n.maximum {
                result.insert("maximum".to_string(), serde_json::json!(max));
            }
        }
        SchemaKind::Type(Type::Integer(i)) => {
            result.insert(
                "type".to_string(),
                serde_json::Value::String("integer".to_string()),
            );
            if let Some(min) = i.minimum {
                result.insert("minimum".to_string(), serde_json::json!(min));
            }
            if let Some(max) = i.maximum {
                result.insert("maximum".to_string(), serde_json::json!(max));
            }
            if !i.enumeration.is_empty() {
                let values: Vec<serde_json::Value> = i
                    .enumeration
                    .iter()
                    .filter_map(|v| v.map(|n| serde_json::json!(n)))
                    .collect();
                if !values.is_empty() {
                    result.insert("enum".to_string(), serde_json::Value::Array(values));
                }
            }
        }
        SchemaKind::Type(Type::Boolean(_)) => {
            result.insert(
                "type".to_string(),
                serde_json::Value::String("boolean".to_string()),
            );
        }
        SchemaKind::OneOf { one_of } => {
            let variants: Vec<serde_json::Value> = one_of
                .iter()
                .map(|s| resolve_schema_to_json(spec, s, refs))
                .filter(|v| !v.is_null())
                .collect();
            if !variants.is_empty() {
                result.insert("oneOf".to_string(), serde_json::Value::Array(variants));
            }
        }
        SchemaKind::AnyOf { any_of } => {
            let variants: Vec<serde_json::Value> = any_of
                .iter()
                .map(|s| resolve_schema_to_json(spec, s, refs))
                .filter(|v| !v.is_null())
                .collect();
            if !variants.is_empty() {
                result.insert("anyOf".to_string(), serde_json::Value::Array(variants));
            }
        }
        SchemaKind::AllOf { all_of } => {
            // Merge allOf into a single object schema
            let mut merged_props = serde_json::Map::new();
            let mut merged_required = Vec::new();

            for sub in all_of {
                let sub_json = resolve_schema_to_json(spec, sub, refs);
                if let serde_json::Value::Object(obj) = sub_json {
                    if let Some(serde_json::Value::Object(props)) = obj.get("properties") {
                        for (k, v) in props {
                            merged_props.insert(k.clone(), v.clone());
                        }
                    }
                    if let Some(serde_json::Value::Array(req)) = obj.get("required") {
                        for r in req {
                            merged_required.push(r.clone());
                        }
                    }
                }
            }

            result.insert(
                "type".to_string(),
                serde_json::Value::String("object".to_string()),
            );
            if !merged_props.is_empty() {
                result.insert(
                    "properties".to_string(),
                    serde_json::Value::Object(merged_props),
                );
            }
            if !merged_required.is_empty() {
                result.insert(
                    "required".to_string(),
                    serde_json::Value::Array(merged_required),
                );
            }
        }
        SchemaKind::Not { .. } => {
            // Skip not schemas - too complex for simple conversion
        }
        SchemaKind::Any(_) => {
            // Generic schema without specific type constraints
        }
    }

    if result.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::Value::Object(result)
    }
}

#[cfg(test)]
mod tests {
    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use super::*;
    use serde_json::json;

    // ── helpers ──────────────────────────────────────────────────────────

    fn empty_spec() -> OpenAPI {
        serde_json::from_value(json!({
            "openapi": "3.0.0",
            "info": { "title": "Test", "version": "1.0" },
            "paths": {}
        }))
        .unwrap()
    }

    fn spec_with_user_schema() -> OpenAPI {
        serde_json::from_value(json!({
            "openapi": "3.0.0",
            "info": { "title": "Test", "version": "1.0" },
            "paths": {},
            "components": {
                "schemas": {
                    "User": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" }
                        }
                    }
                }
            }
        }))
        .unwrap()
    }

    // ── path_to_url_pattern ─────────────────────────────────────────────

    #[test]
    fn path_to_url_pattern_simple_path() {
        assert_eq!(path_to_url_pattern("/users"), "**/users");
    }

    #[test]
    fn path_to_url_pattern_with_param() {
        assert_eq!(path_to_url_pattern("/users/{id}"), "**/users/*");
    }

    #[test]
    fn path_to_url_pattern_nested_with_param() {
        assert_eq!(
            path_to_url_pattern("/api/v1/posts/{postId}/comments"),
            "**/api/v1/posts/*/comments"
        );
    }

    #[test]
    fn path_to_url_pattern_root_path() {
        assert_eq!(path_to_url_pattern("/"), "**/");
    }

    #[test]
    fn path_to_url_pattern_multiple_params() {
        assert_eq!(
            path_to_url_pattern("/org/{orgId}/team/{teamId}"),
            "**/org/*/team/*"
        );
    }

    #[test]
    fn path_to_url_pattern_no_leading_slash() {
        assert_eq!(path_to_url_pattern("users"), "**/users");
    }

    #[test]
    fn path_to_url_pattern_trailing_slash() {
        assert_eq!(path_to_url_pattern("/users/"), "**/users");
    }

    // ── derive_schema_name ──────────────────────────────────────────────

    #[test]
    fn derive_schema_name_post_with_op_id() {
        assert_eq!(
            derive_schema_name("/users", "post", &Some("createUser".to_string())),
            "create-user"
        );
    }

    #[test]
    fn derive_schema_name_post_without_op_id() {
        assert_eq!(derive_schema_name("/users", "post", &None), "users");
    }

    #[test]
    fn derive_schema_name_put_without_op_id() {
        assert_eq!(derive_schema_name("/users/{id}", "put", &None), "put-users");
    }

    #[test]
    fn derive_schema_name_patch_without_op_id() {
        assert_eq!(
            derive_schema_name("/users/{id}", "patch", &None),
            "patch-users"
        );
    }

    #[test]
    fn derive_schema_name_delete_without_op_id() {
        assert_eq!(
            derive_schema_name("/users/{id}", "delete", &None),
            "delete-users"
        );
    }

    #[test]
    fn derive_schema_name_pascal_case_op_id() {
        assert_eq!(
            derive_schema_name("/x", "post", &Some("CreateNewUser".to_string())),
            "create-new-user"
        );
    }

    #[test]
    fn derive_schema_name_nested_path_no_op_id() {
        assert_eq!(
            derive_schema_name("/api/v1/posts/{id}/comments", "post", &None),
            "comments"
        );
    }

    #[test]
    fn derive_schema_name_single_segment() {
        assert_eq!(derive_schema_name("/health", "post", &None), "health");
    }

    // ── schema_to_json_schema ───────────────────────────────────────────

    #[test]
    fn schema_string_basic() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({"type": "string"})).unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "string");
    }

    #[test]
    fn schema_string_with_format() {
        let spec = empty_spec();
        let schema: Schema =
            serde_json::from_value(json!({"type": "string", "format": "email"})).unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "string");
        assert_eq!(result["format"], "email");
    }

    #[test]
    fn schema_string_with_enum() {
        let spec = empty_spec();
        let schema: Schema =
            serde_json::from_value(json!({"type": "string", "enum": ["a", "b", "c"]})).unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "string");
        assert_eq!(result["enum"], json!(["a", "b", "c"]));
    }

    #[test]
    fn schema_string_with_constraints() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 100,
            "pattern": "^[a-z]+$"
        }))
        .unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "string");
        assert_eq!(result["minLength"], 1);
        assert_eq!(result["maxLength"], 100);
        assert_eq!(result["pattern"], "^[a-z]+$");
    }

    #[test]
    fn schema_integer_basic() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({"type": "integer"})).unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "integer");
    }

    #[test]
    fn schema_integer_with_bounds() {
        let spec = empty_spec();
        let schema: Schema =
            serde_json::from_value(json!({"type": "integer", "minimum": 0, "maximum": 100}))
                .unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "integer");
        assert_eq!(result["minimum"], 0);
        assert_eq!(result["maximum"], 100);
    }

    #[test]
    fn schema_number_basic() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({"type": "number"})).unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "number");
    }

    #[test]
    fn schema_boolean() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({"type": "boolean"})).unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "boolean");
    }

    #[test]
    fn schema_object_with_properties() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "age": {"type": "integer"}
            },
            "required": ["name"]
        }))
        .unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "object");
        assert!(result["properties"]["name"].is_object());
        assert!(result["properties"]["age"].is_object());
        assert_eq!(result["required"], json!(["name"]));
    }

    #[test]
    fn schema_array_with_items() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({
            "type": "array",
            "items": {"type": "string"}
        }))
        .unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["type"], "array");
        assert_eq!(result["items"]["type"], "string");
    }

    #[test]
    fn schema_with_description_title() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({
            "type": "string",
            "description": "A user name",
            "title": "UserName"
        }))
        .unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["description"], "A user name");
        assert_eq!(result["title"], "UserName");
    }

    #[test]
    fn schema_with_example_default() {
        let spec = empty_spec();
        let schema: Schema = serde_json::from_value(json!({
            "type": "string",
            "example": "alice",
            "default": "bob"
        }))
        .unwrap();
        let result = schema_to_json_schema(&spec, &schema, &mut Refs::default());
        assert_eq!(result["example"], "alice");
        assert_eq!(result["default"], "bob");
    }

    // ── resolve_schema_ref ──────────────────────────────────────────────

    #[test]
    fn resolve_schema_ref_valid() {
        let spec = spec_with_user_schema();
        assert!(resolve_schema_ref(&spec, "#/components/schemas/User").is_some());
    }

    #[test]
    fn resolve_schema_ref_missing() {
        let spec = spec_with_user_schema();
        assert!(resolve_schema_ref(&spec, "#/components/schemas/Missing").is_none());
    }

    #[test]
    fn resolve_schema_ref_invalid_prefix() {
        let spec = spec_with_user_schema();
        assert!(resolve_schema_ref(&spec, "#/other/User").is_none());
    }

    // ── resolve_schema_to_json ──────────────────────────────────────────

    #[test]
    fn resolve_inline_schema() {
        let spec = empty_spec();
        let string_schema: Schema = serde_json::from_value(json!({"type": "string"})).unwrap();
        let schema_ref = ReferenceOr::Item(string_schema);
        let result = resolve_schema_to_json(&spec, &schema_ref, &mut Refs::default());
        assert_eq!(result["type"], "string");
    }

    #[test]
    fn resolve_ref_schema() {
        let spec = spec_with_user_schema();
        let schema_ref = ReferenceOr::Reference {
            reference: "#/components/schemas/User".to_string(),
        };
        let result = resolve_schema_to_json(&spec, &schema_ref, &mut Refs::default());
        assert_eq!(result["type"], "object");
    }

    // ── pull_schemas integration ────────────────────────────────────────

    #[test]
    fn pull_schemas_from_json_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let spec_path = dir.path().join("openapi.json");
        let output_dir = dir.path().join("schemas").join("request");

        let spec = json!({
            "openapi": "3.0.0",
            "info": { "title": "Test API", "version": "1.0" },
            "paths": {
                "/users": {
                    "post": {
                        "operationId": "createUser",
                        "requestBody": {
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "name": { "type": "string" },
                                            "email": { "type": "string" }
                                        },
                                        "required": ["name", "email"]
                                    }
                                }
                            }
                        },
                        "responses": {}
                    }
                }
            }
        });

        fs::write(&spec_path, serde_json::to_string_pretty(&spec).unwrap()).unwrap();

        pull_schemas(spec_path.to_str().unwrap(), &output_dir).unwrap();

        // Verify schema file was created
        let schema_file = output_dir.join("create-user.schema.json");
        assert!(schema_file.exists(), "create-user.schema.json should exist");

        let content: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&schema_file).unwrap()).unwrap();
        assert_eq!(content["x-url"], "**/users");
        assert_eq!(content["type"], "object");

        // Verify registry was updated
        let registry_path = dir.path().join("schemas").join("schemas.json");
        assert!(registry_path.exists(), "schemas.json registry should exist");

        let registry: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&registry_path).unwrap()).unwrap();
        assert!(registry["$defs"]["create-user"].is_object());
    }

    #[test]
    fn pull_schemas_from_an_unreachable_url_says_it_could_not_download() {
        let dir = tempfile::TempDir::new().unwrap();
        let output_dir = dir.path().join("schemas").join("request");

        let result = pull_schemas("http://127.0.0.1:9/api.json", &output_dir);
        let err_msg = format!("{:#}", result.unwrap_err());
        assert!(err_msg.contains("Failed to download"), "{err_msg}");
    }

    #[test]
    fn pull_schemas_no_request_bodies() {
        let dir = tempfile::TempDir::new().unwrap();
        let spec_path = dir.path().join("openapi.json");
        let output_dir = dir.path().join("schemas").join("request");

        let spec = json!({
            "openapi": "3.0.0",
            "info": { "title": "Test API", "version": "1.0" },
            "paths": {
                "/health": {
                    "get": {
                        "responses": {
                            "200": {
                                "description": "OK"
                            }
                        }
                    }
                }
            }
        });

        fs::write(&spec_path, serde_json::to_string_pretty(&spec).unwrap()).unwrap();

        let result = pull_schemas(spec_path.to_str().unwrap(), &output_dir);
        assert!(
            result.is_ok(),
            "Should succeed without error for GET-only spec"
        );
    }

    #[test]
    fn schemas_that_contain_each_other_end() {
        let all: serde_json::Map<String, serde_json::Value> = (0..12)
            .map(|i| {
                let props: serde_json::Map<String, serde_json::Value> = (0..12)
                    .map(|j| {
                        let to = format!("#/components/schemas/N{j}");
                        (format!("p{j}"), serde_json::json!({ "$ref": to }))
                    })
                    .collect();
                let schema = serde_json::json!({ "type": "object", "properties": props });
                (format!("N{i}"), schema)
            })
            .collect();
        let spec: OpenAPI = serde_json::from_value(serde_json::json!({
            "openapi": "3.0.0", "info": { "title": "t", "version": "1" }, "paths": {},
            "components": { "schemas": all }
        }))
        .unwrap();
        let node = ReferenceOr::Reference {
            reference: "#/components/schemas/N0".to_string(),
        };
        let json = resolve_schema_to_json(&spec, &node, &mut Refs::default());
        assert_eq!(json["properties"]["p0"]["description"], "(see N0)");
        assert_eq!(json["properties"]["p1"]["type"], "object");
        assert!(json.to_string().len() < 1_000_000);
    }

    #[test]
    fn every_operation_gets_a_file_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let body = serde_json::json!({
            "requestBody": { "content": { "application/json": { "schema": { "type": "object" } } } },
            "responses": {}
        });
        let mut evil = body.clone();
        evil["operationId"] = "../../../evil".into();
        let spec = serde_json::json!({
            "openapi": "3.0.3", "info": { "title": "t", "version": "1" },
            "paths": { "/v1/users": { "post": body }, "/v2/users": { "post": body }, "/x": { "post": evil } }
        });
        let from = dir.path().join("api.json");
        fs::write(&from, spec.to_string()).unwrap();
        let out = dir.path().join("a/b/schemas/request");
        pull_schemas(from.to_str().unwrap(), &out).unwrap();
        let mut files: Vec<String> = fs::read_dir(&out)
            .unwrap()
            .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(
            files,
            [
                "evil.schema.json",
                "users-2.schema.json",
                "users.schema.json"
            ]
        );

        // A registry with a typo is left as it is.
        let registry = out.parent().unwrap().join("schemas.json");
        fs::write(&registry, "{ \"mine\": 1, ").unwrap();
        assert!(pull_schemas(from.to_str().unwrap(), &out).is_err());
        assert_eq!(fs::read_to_string(&registry).unwrap(), "{ \"mine\": 1, ");
    }
}
