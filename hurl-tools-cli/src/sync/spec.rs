//! Reads an API description (OpenAPI 3.0/3.1 or Swagger 2.0, JSON or YAML) into a list
//! of operations with their `$ref`s resolved. Swagger 2.0 is upgraded to the OpenAPI 3
//! shape in memory, so everything after loading sees one format.

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// HTTP methods an OpenAPI path item can hold, in the order operations are listed.
const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// One API operation, ready to turn into a request.
#[derive(Debug, Clone)]
pub struct Operation {
    /// `operationId`, or one derived from the method and path.
    pub id: String,
    pub method: String,
    pub path: String,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub deprecated: bool,
    pub parameters: Vec<Parameter>,
    pub request: Option<Body>,
    pub responses: Vec<Response>,
    pub security: Vec<Security>,
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    /// `path`, `query`, `header` or `cookie`.
    pub location: String,
    pub required: bool,
    pub schema: Value,
    pub description: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Body {
    pub content_type: String,
    pub schema: Value,
    pub example: Option<Value>,
    pub required: bool,
}

#[derive(Debug, Clone)]
pub struct Response {
    /// `200`, `2XX` or `default`.
    pub status: String,
    pub content_type: Option<String>,
    pub schema: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Security {
    Bearer,
    Basic,
    ApiKeyHeader(String),
    ApiKeyQuery(String),
    ApiKeyCookie(String),
}

/// Parses a description from text: JSON, else YAML.
pub fn parse(text: &str) -> Result<Value> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        return serde_json::from_str(text).context("Invalid JSON");
    }
    serde_yaml::from_str::<Value>(text).context("Invalid YAML")
}

/// Brings a Swagger 2.0 or OpenAPI 3.x document to the OpenAPI 3 shape.
pub fn normalize(doc: Value) -> Result<Value> {
    if doc.get("openapi").and_then(Value::as_str).is_some() {
        return Ok(doc);
    }
    if doc.get("swagger").and_then(Value::as_str) == Some("2.0") {
        return Ok(upgrade_swagger2(doc));
    }
    bail!(
        "Not an OpenAPI 3.x or Swagger 2.0 document (no \"openapi\" or \"swagger\": \"2.0\" field)"
    )
}

/// The operations of a normalized document, in path then method order.
pub fn operations(doc: &Value) -> Vec<Operation> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    let global_security = doc.get("security").cloned();
    let Some(paths) = doc.get("paths").and_then(Value::as_object) else {
        return out;
    };
    for (path, item) in paths {
        let item = resolve(doc, item);
        let shared = item
            .get("parameters")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for method in METHODS {
            let Some(op) = item.get(method) else {
                continue;
            };
            let mut id = op
                .get("operationId")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| derived_id(method, path));
            // Operation ids are meant to be unique, but specs in the wild repeat them.
            // Letter case alone doesn't tell files apart on macOS and Windows.
            if !ids.insert(id.to_lowercase()) {
                let base = format!("{id}_{method}");
                id = base.clone();
                let mut n = 2;
                while !ids.insert(id.to_lowercase()) {
                    id = format!("{base}_{n}");
                    n += 1;
                }
            }
            out.push(operation(
                doc,
                path,
                method,
                op,
                &shared,
                &global_security,
                id,
            ));
        }
    }
    out
}

fn operation(
    doc: &Value,
    path: &str,
    method: &str,
    op: &Value,
    shared: &[Value],
    global_security: &Option<Value>,
    id: String,
) -> Operation {
    // Operation parameters override path-level ones with the same name and location.
    let mut params: Vec<Parameter> = Vec::new();
    for p in shared.iter().chain(
        op.get("parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten(),
    ) {
        let p = resolve(doc, p);
        let (Some(name), Some(location)) = (
            p.get("name").and_then(Value::as_str),
            p.get("in").and_then(Value::as_str),
        ) else {
            continue;
        };
        params.retain(|x| !(x.name == name && x.location == location));
        params.push(Parameter {
            name: name.to_string(),
            location: location.to_string(),
            required: location == "path"
                || p.get("required").and_then(Value::as_bool).unwrap_or(false),
            schema: p
                .get("schema")
                .map(|s| inline(doc, s))
                .unwrap_or_else(|| json!({})),
            description: p
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }

    let request = op
        .get("requestBody")
        .map(|b| resolve(doc, b))
        .and_then(|b| {
            let content = b.get("content")?.as_object()?;
            let (content_type, media) = preferred_media(content)?;
            let media = resolve(doc, media);
            Some(Body {
                content_type: content_type.to_string(),
                schema: media
                    .get("schema")
                    .map(|s| inline(doc, s))
                    .unwrap_or_else(|| json!({})),
                example: media_example(doc, &media),
                required: b.get("required").and_then(Value::as_bool).unwrap_or(false),
            })
        });

    let mut responses = Vec::new();
    if let Some(map) = op.get("responses").and_then(Value::as_object) {
        for (status, r) in map {
            let r = resolve(doc, r);
            let media = r
                .get("content")
                .and_then(Value::as_object)
                .and_then(preferred_media);
            responses.push(Response {
                status: status.clone(),
                content_type: media.map(|(t, _)| t.to_string()),
                schema: media
                    .and_then(|(_, m)| resolve(doc, m).get("schema").cloned())
                    .map(|s| inline(doc, &s)),
            });
        }
    }

    let security = op
        .get("security")
        .or(global_security.as_ref())
        .map(|s| security(doc, s))
        .unwrap_or_default();

    Operation {
        id,
        method: method.to_uppercase(),
        path: path.to_string(),
        summary: op
            .get("summary")
            .or_else(|| op.get("description"))
            .and_then(Value::as_str)
            .map(|s| s.lines().next().unwrap_or("").trim().to_string())
            .filter(|s| !s.is_empty()),
        tags: op
            .get("tags")
            .and_then(Value::as_array)
            .map(|t| {
                t.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        deprecated: op
            .get("deprecated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        parameters: params,
        request,
        responses,
        security,
    }
}

/// JSON first, then form encodings, then whatever comes first.
fn preferred_media(content: &Map<String, Value>) -> Option<(&str, &Value)> {
    let rank = |t: &str| {
        let t = t.to_ascii_lowercase();
        if t == "application/json" {
            0
        } else if t.ends_with("+json") || t.contains("json") {
            1
        } else if t == "application/x-www-form-urlencoded" {
            2
        } else if t == "multipart/form-data" {
            3
        } else {
            4
        }
    };
    content
        .iter()
        .min_by_key(|(t, _)| rank(t))
        .map(|(t, m)| (t.as_str(), m))
}

fn media_example(doc: &Value, media: &Value) -> Option<Value> {
    if let Some(e) = media.get("example") {
        return Some(e.clone());
    }
    let first = media.get("examples")?.as_object()?.values().next()?;
    resolve(doc, first).get("value").cloned()
}

/// The first security requirement the operation accepts, as Hurl can send it.
fn security(doc: &Value, requirements: &Value) -> Vec<Security> {
    let schemes = doc.pointer("/components/securitySchemes");
    let Some(first) = requirements.as_array().and_then(|r| r.first()) else {
        return Vec::new();
    };
    let Some(names) = first.as_object() else {
        return Vec::new();
    };
    names
        .keys()
        .filter_map(|name| {
            let scheme = resolve(doc, schemes?.get(name)?);
            match scheme.get("type").and_then(Value::as_str)? {
                "http" => match scheme
                    .get("scheme")
                    .and_then(Value::as_str)?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "bearer" => Some(Security::Bearer),
                    "basic" => Some(Security::Basic),
                    _ => None,
                },
                "apiKey" => {
                    let key = scheme.get("name").and_then(Value::as_str)?.to_string();
                    match scheme.get("in").and_then(Value::as_str)? {
                        "header" => Some(Security::ApiKeyHeader(key)),
                        "query" => Some(Security::ApiKeyQuery(key)),
                        "cookie" => Some(Security::ApiKeyCookie(key)),
                        _ => None,
                    }
                }
                "oauth2" | "openIdConnect" => Some(Security::Bearer),
                _ => None,
            }
        })
        .collect()
}

/// `get_pets_petId` for `GET /pets/{petId}`.
fn derived_id(method: &str, path: &str) -> String {
    let parts: Vec<String> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.trim_matches(|c| c == '{' || c == '}')
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect()
        })
        .collect();
    if parts.is_empty() {
        format!("{method}_root")
    } else {
        format!("{method}_{}", parts.join("_"))
    }
}

/// Follows a top-level `$ref` (one level at a time, a few times at most).
pub fn resolve(doc: &Value, value: &Value) -> Value {
    let mut current = value.clone();
    for _ in 0..8 {
        let Some(target) = current
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix('#'))
            .and_then(|p| doc.pointer(p))
        else {
            break;
        };
        current = target.clone();
    }
    current
}

/// How deep `$ref`s are followed when a schema is inlined: the operation's own schema,
/// and up to this many levels of the schemas it refers to.
const INLINE_DEPTH: usize = 4;
/// How much schema text one inlined schema may copy in through `$ref`s. Stripe's spec
/// refers from almost every object to almost every other (`expandable` fields): without a
/// budget one schema grows to gigabytes. The first levels, which completion and validation
/// use most, always fit.
const INLINE_BUDGET: usize = 16 * 1024;

/// A schema with local `$ref`s replaced by their targets, so the generated file stands on
/// its own. A schema that refers to itself stops at the second visit; past
/// [`INLINE_DEPTH`] levels or [`INLINE_BUDGET`] expansions a `$ref` becomes an open schema
/// that names it, so the result stays small for any description.
pub fn inline(doc: &Value, schema: &Value) -> Value {
    struct State {
        stack: Vec<String>,
        budget: usize,
        sizes: std::collections::HashMap<String, usize>,
    }
    fn stub(r: &str, why: &str) -> Value {
        let name = r.rsplit('/').next().unwrap_or(r);
        json!({ "description": format!("({why}: {name})") })
    }
    fn go(doc: &Value, v: &Value, st: &mut State) -> Value {
        match v {
            Value::Object(map) => {
                if let Some(r) = map.get("$ref").and_then(Value::as_str) {
                    if st.stack.iter().any(|s| s == r) {
                        return stub(r, "recursive");
                    }
                    let Some(target) = r.strip_prefix('#').and_then(|p| doc.pointer(p)) else {
                        return v.clone();
                    };
                    let size = *st
                        .sizes
                        .entry(r.to_string())
                        .or_insert_with(|| target.to_string().len());
                    // The operation's own schema is always expanded.
                    if !st.stack.is_empty() && (st.stack.len() >= INLINE_DEPTH || size > st.budget)
                    {
                        return stub(r, "not expanded");
                    }
                    st.budget = st.budget.saturating_sub(size);
                    st.stack.push(r.to_string());
                    let mut out = go(doc, target, st);
                    st.stack.pop();
                    // Sibling keywords next to $ref (allowed in 3.1) are kept.
                    if let Value::Object(o) = &mut out {
                        for (k, val) in map.iter().filter(|(k, _)| *k != "$ref") {
                            o.insert(k.clone(), go(doc, val, st));
                        }
                    }
                    return out;
                }
                Value::Object(
                    map.iter()
                        .map(|(k, val)| (k.clone(), go(doc, val, st)))
                        .collect(),
                )
            }
            Value::Array(items) => Value::Array(items.iter().map(|i| go(doc, i, st)).collect()),
            other => other.clone(),
        }
    }
    go(
        doc,
        schema,
        &mut State {
            stack: Vec::new(),
            budget: INLINE_BUDGET,
            sizes: Default::default(),
        },
    )
}

/// The server URL of a normalized document, if it names one.
pub fn server_url(doc: &Value) -> Option<String> {
    doc.pointer("/servers/0/url")
        .and_then(Value::as_str)
        .map(|s| s.trim_end_matches('/').to_string())
}

// ─── Swagger 2.0 → OpenAPI 3 ───────────────────────────────────────────────────────────

fn upgrade_swagger2(doc: Value) -> Value {
    let doc = rewrite_refs(doc);
    let consumes = strings(doc.get("consumes"));
    let produces = strings(doc.get("produces"));
    let mut paths = Map::new();
    for (path, item) in doc
        .get("paths")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let item = resolve(&doc, item);
        let mut out = Map::new();
        if let Some(p) = item.get("parameters").and_then(Value::as_array) {
            out.insert(
                "parameters".into(),
                Value::Array(
                    p.iter()
                        .map(|p| resolve(&doc, p))
                        .filter(|p| {
                            !matches!(
                                p.get("in").and_then(Value::as_str),
                                Some("body" | "formData")
                            )
                        })
                        .map(|p| parameter3(&p))
                        .collect(),
                ),
            );
        }
        let shared_body: Vec<Value> = item
            .get("parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|p| resolve(&doc, p))
            .filter(|p| {
                matches!(
                    p.get("in").and_then(Value::as_str),
                    Some("body" | "formData")
                )
            })
            .collect();
        for method in METHODS {
            let Some(op) = item.get(method) else {
                continue;
            };
            let mut op3 = op.as_object().cloned().unwrap_or_default();
            let params: Vec<Value> = op
                .get("parameters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|p| resolve(&doc, p))
                .collect();
            let op_consumes = strings(op.get("consumes"));
            let op_produces = strings(op.get("produces"));
            let consumes = if op_consumes.is_empty() {
                &consumes
            } else {
                &op_consumes
            };
            let produces = if op_produces.is_empty() {
                &produces
            } else {
                &op_produces
            };

            let body_params: Vec<&Value> = shared_body
                .iter()
                .chain(params.iter())
                .filter(|p| {
                    matches!(
                        p.get("in").and_then(Value::as_str),
                        Some("body" | "formData")
                    )
                })
                .collect();
            if let Some(body) = request_body3(&body_params, consumes) {
                op3.insert("requestBody".into(), body);
            }
            op3.insert(
                "parameters".into(),
                Value::Array(
                    params
                        .iter()
                        .filter(|p| {
                            !matches!(
                                p.get("in").and_then(Value::as_str),
                                Some("body" | "formData")
                            )
                        })
                        .map(parameter3)
                        .collect(),
                ),
            );
            if let Some(responses) = op.get("responses").and_then(Value::as_object) {
                let media = produces
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "application/json".into());
                let mut r3 = Map::new();
                for (status, r) in responses {
                    let r = resolve(&doc, r);
                    let mut o = Map::new();
                    o.insert(
                        "description".into(),
                        r.get("description").cloned().unwrap_or(json!("")),
                    );
                    if let Some(schema) = r.get("schema") {
                        o.insert(
                            "content".into(),
                            json!({ media.clone(): { "schema": schema } }),
                        );
                    }
                    r3.insert(status.clone(), Value::Object(o));
                }
                op3.insert("responses".into(), Value::Object(r3));
            }
            out.insert(method.into(), Value::Object(op3));
        }
        paths.insert(path.clone(), Value::Object(out));
    }

    let mut schemes = Map::new();
    for (name, s) in doc
        .get("securityDefinitions")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let s3 = match s.get("type").and_then(Value::as_str) {
            Some("basic") => json!({ "type": "http", "scheme": "basic" }),
            Some("apiKey") => json!({ "type": "apiKey", "name": s.get("name"), "in": s.get("in") }),
            Some("oauth2") => json!({ "type": "oauth2" }),
            _ => continue,
        };
        schemes.insert(name.clone(), s3);
    }

    let host = doc.get("host").and_then(Value::as_str);
    let base = doc.get("basePath").and_then(Value::as_str).unwrap_or("");
    // https when the API offers it, whatever order `schemes` lists.
    let protocols = strings(doc.get("schemes"));
    let scheme = if protocols.is_empty() || protocols.iter().any(|s| s == "https") {
        "https".to_string()
    } else {
        protocols[0].clone()
    };
    let servers = host
        .map(|h| json!([{ "url": format!("{scheme}://{h}{base}") }]))
        .unwrap_or_else(|| json!([{ "url": base }]));

    json!({
        "openapi": "3.0.0",
        "info": doc.get("info").cloned().unwrap_or(json!({})),
        "servers": servers,
        "paths": paths,
        "security": doc.get("security").cloned().unwrap_or(Value::Null),
        "components": {
            "schemas": doc.get("definitions").cloned().unwrap_or(json!({})),
            "securitySchemes": schemes,
        },
    })
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// A Swagger 2 non-body parameter, with its type fields moved under `schema`.
fn parameter3(p: &Value) -> Value {
    let mut schema = Map::new();
    for key in [
        "type", "format", "enum", "items", "default", "minimum", "maximum", "pattern",
    ] {
        if let Some(v) = p.get(key) {
            schema.insert(key.into(), v.clone());
        }
    }
    json!({
        "name": p.get("name"),
        "in": p.get("in"),
        "required": p.get("required").cloned().unwrap_or(json!(false)),
        "description": p.get("description"),
        "schema": schema,
    })
}

fn request_body3(params: &[&Value], consumes: &[String]) -> Option<Value> {
    if let Some(body) = params
        .iter()
        .find(|p| p.get("in").and_then(Value::as_str) == Some("body"))
    {
        let media = consumes
            .iter()
            .find(|c| c.contains("json"))
            .or(consumes.first())
            .cloned()
            .unwrap_or_else(|| "application/json".into());
        return Some(json!({
            "required": body.get("required").cloned().unwrap_or(json!(false)),
            "content": { media: { "schema": body.get("schema").cloned().unwrap_or(json!({})) } },
        }));
    }
    let form: Vec<&&Value> = params
        .iter()
        .filter(|p| p.get("in").and_then(Value::as_str) == Some("formData"))
        .collect();
    if form.is_empty() {
        return None;
    }
    let multipart = form
        .iter()
        .any(|p| p.get("type").and_then(Value::as_str) == Some("file"))
        || consumes.iter().any(|c| c == "multipart/form-data");
    let mut props = Map::new();
    let mut required = Vec::new();
    for p in &form {
        let name = p.get("name").and_then(Value::as_str).unwrap_or("field");
        let mut s = parameter3(p)["schema"].clone();
        if s.get("type").and_then(Value::as_str) == Some("file") {
            s = json!({ "type": "string", "format": "binary" });
        }
        props.insert(name.into(), s);
        if p.get("required").and_then(Value::as_bool).unwrap_or(false) {
            required.push(json!(name));
        }
    }
    let media = if multipart {
        "multipart/form-data"
    } else {
        "application/x-www-form-urlencoded"
    };
    Some(json!({
        "content": { media: { "schema": { "type": "object", "properties": props, "required": required } } },
    }))
}

/// `#/definitions/X` → `#/components/schemas/X`, everywhere.
fn rewrite_refs(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, val)| {
                    if k == "$ref" {
                        if let Value::String(s) = &val {
                            if let Some(rest) = s.strip_prefix("#/definitions/") {
                                return (k, Value::String(format!("#/components/schemas/{rest}")));
                            }
                        }
                    }
                    (k, rewrite_refs(val))
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(rewrite_refs).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inlines_refs_and_stops_at_cycles() {
        let doc = json!({ "components": { "schemas": {
            "Node": { "type": "object", "properties": { "next": { "$ref": "#/components/schemas/Node" }, "name": { "type": "string" } } }
        }}});
        let s = inline(&doc, &json!({ "$ref": "#/components/schemas/Node" }));
        assert_eq!(s["properties"]["name"]["type"], "string");
        assert!(s["properties"]["next"]["description"]
            .as_str()
            .unwrap()
            .contains("recursive"));
    }

    #[test]
    fn inlining_stays_small_when_every_schema_refers_to_every_other() {
        // Stripe-like: 30 objects, each with an expandable field to each of the others.
        let mut schemas = serde_json::Map::new();
        for i in 0..30 {
            let props: serde_json::Map<String, Value> = (0..30)
                .filter(|j| *j != i)
                .map(|j| {
                    (
                        format!("f{j}"),
                        json!({ "anyOf": [{ "type": "string" }, { "$ref": format!("#/components/schemas/S{j}") }] }),
                    )
                })
                .collect();
            schemas.insert(
                format!("S{i}"),
                json!({ "type": "object", "properties": props }),
            );
        }
        let doc = json!({ "components": { "schemas": schemas } });
        let s = inline(&doc, &json!({ "$ref": "#/components/schemas/S0" }));
        let size = s.to_string().len();
        assert!(size < 2_000_000, "{size} bytes");
        // The first levels are there for completion and validation.
        assert_eq!(s["properties"]["f1"]["anyOf"][1]["type"], "object");
        assert!(s.to_string().contains("not expanded"));
    }

    #[test]
    fn upgrades_swagger2_bodies_params_and_refs() {
        let doc = json!({
            "swagger": "2.0", "host": "api.example.com", "basePath": "/v1", "schemes": ["https"],
            "securityDefinitions": { "key": { "type": "apiKey", "name": "X-Key", "in": "header" } },
            "security": [{ "key": [] }],
            "paths": { "/pets/{id}": { "put": {
                "operationId": "updatePet",
                "parameters": [
                    { "name": "id", "in": "path", "required": true, "type": "integer" },
                    { "name": "body", "in": "body", "required": true, "schema": { "$ref": "#/definitions/Pet" } }
                ],
                "responses": { "200": { "description": "ok", "schema": { "$ref": "#/definitions/Pet" } } }
            }}},
            "definitions": { "Pet": { "type": "object", "required": ["name"], "properties": { "name": { "type": "string" } } } }
        });
        let doc = normalize(doc).unwrap();
        assert_eq!(
            server_url(&doc).as_deref(),
            Some("https://api.example.com/v1")
        );
        let ops = operations(&doc);
        assert_eq!(ops.len(), 1);
        let op = &ops[0];
        assert_eq!((op.id.as_str(), op.method.as_str()), ("updatePet", "PUT"));
        assert_eq!(op.parameters[0].schema["type"], "integer");
        let body = op.request.as_ref().unwrap();
        assert_eq!(body.content_type, "application/json");
        assert_eq!(body.schema["properties"]["name"]["type"], "string");
        assert_eq!(
            op.responses[0].schema.as_ref().unwrap()["required"][0],
            "name"
        );
        assert_eq!(op.security, vec![Security::ApiKeyHeader("X-Key".into())]);
    }

    #[test]
    fn derives_ids_and_keeps_them_unique() {
        let doc = json!({ "openapi": "3.1.0", "paths": {
            "/a/{id}": { "get": {}, "delete": { "operationId": "x" } },
            "/b": { "post": { "operationId": "x" } }
        }});
        let ids: Vec<String> = operations(&doc).into_iter().map(|o| o.id).collect();
        assert_eq!(ids, ["get_a_id", "x", "x_post"]);
    }
}
