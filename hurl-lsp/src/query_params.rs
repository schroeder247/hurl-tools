//! Query parameters from synced API descriptions: `hurl-tools sync` writes every operation
//! with its parameters to `.hurl/schemas/operations.json`. A request whose method and URL
//! match an operation gets its query parameters suggested in `[Query]`, and literal values
//! checked against each parameter's schema (type, enum, range, length) and required ones
//! reported when missing.

use once_cell::sync::Lazy;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tower_lsp::lsp_types::*;

#[derive(Debug, Clone)]
pub struct QueryParam {
    pub name: String,
    pub required: bool,
    pub schema: Value,
    pub description: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Operation {
    pub id: String,
    pub method: String,
    /// `/pets/{id}`.
    pub path: String,
    pub query: Vec<QueryParam>,
    /// The variable that holds its source's host (`sources[].hostVariable`).
    pub host_variable: Option<String>,
    pub summary: Option<String>,
}

type Cached = (SystemTime, Arc<Vec<Operation>>);
static CACHE: Lazy<Mutex<HashMap<PathBuf, Cached>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// The operations of the project at `root`, read again only when the file changes.
pub fn operations(root: &Path) -> Arc<Vec<Operation>> {
    let file = root.join(".hurl/schemas/operations.json");
    let Ok(modified) = std::fs::metadata(&file).and_then(|m| m.modified()) else {
        return Arc::new(Vec::new());
    };
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, ops)) = cache.get(&file) {
        if *at == modified {
            return ops.clone();
        }
    }
    let ops = Arc::new(
        std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|v| parse(&v))
            .unwrap_or_default(),
    );
    cache.insert(file, (modified, ops.clone()));
    ops
}

/// Operations from operations.json: `{ "operations": [...] }` or a bare array.
pub fn parse(v: &Value) -> Vec<Operation> {
    let list = v
        .get("operations")
        .and_then(Value::as_array)
        .or_else(|| v.as_array());
    let hosts: HashMap<&str, &str> = v
        .get("sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| Some((s.get("name")?.as_str()?, s.get("hostVariable")?.as_str()?)))
        .collect();
    list.into_iter()
        .flatten()
        .filter_map(|o| {
            Some(Operation {
                host_variable: o
                    .get("source")
                    .and_then(Value::as_str)
                    .and_then(|s| hosts.get(s))
                    .map(|h| h.to_string()),
                summary: o.get("summary").and_then(Value::as_str).map(str::to_string),
                id: o.get("id")?.as_str()?.to_string(),
                method: o.get("method")?.as_str()?.to_uppercase(),
                path: o.get("path")?.as_str()?.to_string(),
                query: o
                    .get("parameters")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|p| p.get("in").and_then(Value::as_str) == Some("query"))
                    .filter_map(|p| {
                        Some(QueryParam {
                            name: p.get("name")?.as_str()?.to_string(),
                            required: p.get("required").and_then(Value::as_bool) == Some(true),
                            schema: p.get("schema").cloned().unwrap_or(Value::Null),
                            description: p
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        })
                    })
                    .collect(),
            })
        })
        .collect()
}

/// The path segments of a request URL: without scheme and host, query or fragment, and
/// without a leading `{{host}}`-style variable (which may carry a base path).
fn url_segments(url: &str) -> Vec<&str> {
    let mut rest = url.trim();
    rest = rest.split(['?', '#']).next().unwrap_or("");
    if let Some(i) = rest.find("://") {
        rest = &rest[i + 3..];
        rest = rest.find('/').map(|j| &rest[j..]).unwrap_or("");
    } else if rest.starts_with("{{") {
        rest = rest.find("}}").map(|j| &rest[j + 2..]).unwrap_or("");
    }
    rest.split('/').filter(|s| !s.is_empty()).collect()
}

/// The operation for a request: same method, and the operation's path template matches the
/// end of the URL's path (`{id}` matches any segment). The longest template wins.
pub fn match_operation<'a>(ops: &'a [Operation], method: &str, url: &str) -> Option<&'a Operation> {
    let segs = url_segments(url);
    ops.iter()
        .filter(|o| o.method.eq_ignore_ascii_case(method))
        .filter(|o| {
            let tpl: Vec<&str> = o.path.split('/').filter(|s| !s.is_empty()).collect();
            tpl.len() <= segs.len()
                && (!tpl.is_empty() || segs.is_empty())
                && tpl
                    .iter()
                    .zip(&segs[segs.len() - tpl.len()..])
                    .all(|(t, s)| (t.starts_with('{') && t.ends_with('}')) || t == s)
        })
        .max_by_key(|o| {
            let fixed = o
                .path
                .split('/')
                .filter(|s| !s.is_empty() && !s.starts_with('{'))
                .count();
            (o.path.split('/').count(), fixed)
        })
}

fn type_of(schema: &Value) -> Option<&str> {
    match schema.get("type") {
        Some(Value::String(t)) => Some(t),
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).find(|t| *t != "null"),
        _ => None,
    }
}

/// What is wrong with a literal `value` for `schema`, if anything.
pub fn check_value(value: &str, schema: &Value) -> Option<String> {
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        let ok = options.iter().any(|o| match o {
            Value::String(s) => s == value,
            other => serde_json::from_str::<Value>(value).ok().as_ref() == Some(other),
        });
        if !ok {
            let list: Vec<String> = options
                .iter()
                .map(|o| {
                    o.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| o.to_string())
                })
                .collect();
            return Some(format!("must be one of {}", list.join(", ")));
        }
    }
    let number = match type_of(schema) {
        Some("integer") => match value.parse::<i64>() {
            Ok(n) => Some(n as f64),
            Err(_) => return Some("must be an integer".into()),
        },
        Some("number") => match value.parse::<f64>() {
            Ok(n) => Some(n),
            Err(_) => return Some("must be a number".into()),
        },
        Some("boolean") if value != "true" && value != "false" => {
            return Some("must be true or false".into())
        }
        _ => None,
    };
    if let Some(n) = number {
        let bound = |k: &str| schema.get(k).and_then(Value::as_f64);
        let show = |b: f64| {
            if b.fract() == 0.0 {
                format!("{}", b as i64)
            } else {
                b.to_string()
            }
        };
        if let Some(min) = bound("minimum") {
            if n < min {
                return Some(format!("must be at least {}", show(min)));
            }
        }
        if let Some(max) = bound("maximum") {
            if n > max {
                return Some(format!("must be at most {}", show(max)));
            }
        }
        if let Some(min) = bound("exclusiveMinimum") {
            if n <= min {
                return Some(format!("must be more than {}", show(min)));
            }
        }
        if let Some(max) = bound("exclusiveMaximum") {
            if n >= max {
                return Some(format!("must be less than {}", show(max)));
            }
        }
    }
    if type_of(schema) == Some("string") {
        let len = value.chars().count() as u64;
        if let Some(min) = schema.get("minLength").and_then(Value::as_u64) {
            if len < min {
                return Some(format!("must be at least {min} characters"));
            }
        }
        if let Some(max) = schema.get("maxLength").and_then(Value::as_u64) {
            if len > max {
                return Some(format!("must be at most {max} characters"));
            }
        }
    }
    None
}

/// A short description of a parameter's schema: `integer 1–100`, `enum`, `string`.
pub fn describe(p: &QueryParam) -> String {
    let mut s = type_of(&p.schema).unwrap_or("value").to_string();
    let min = p.schema.get("minimum").and_then(Value::as_f64);
    let max = p.schema.get("maximum").and_then(Value::as_f64);
    match (min, max) {
        (Some(a), Some(b)) => s.push_str(&format!(" {a}–{b}")),
        (Some(a), None) => s.push_str(&format!(" ≥ {a}")),
        (None, Some(b)) => s.push_str(&format!(" ≤ {b}")),
        _ => {}
    }
    if p.required {
        s.push_str(", required");
    }
    s
}

/// One `name: value` line of a request's `[Query]`, for checking.
pub struct Written {
    pub name: String,
    pub value: String,
    pub line: u32,
    pub value_start: u32,
    pub value_end: u32,
}

/// Diagnostics for a request's query parameters against its operation: required parameters
/// that are missing (at `anchor_line`, the `[Query]` or request line, unless the URL carries
/// them inline) and literal values that don't fit the schema. Values with `{{…}}` are not checked.
pub fn diagnostics(
    op: &Operation,
    written: &[Written],
    url: &str,
    anchor_line: u32,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let inline: Vec<&str> = url
        .split_once('?')
        .map(|(_, q)| {
            q.split('&')
                .map(|kv| kv.split('=').next().unwrap_or(""))
                .collect()
        })
        .unwrap_or_default();
    let missing: Vec<&str> = op
        .query
        .iter()
        .filter(|p| p.required)
        .map(|p| p.name.as_str())
        .filter(|n| !written.iter().any(|w| w.name == *n) && !inline.contains(n))
        .collect();
    if !missing.is_empty() {
        out.push(Diagnostic {
            range: Range {
                start: Position {
                    line: anchor_line,
                    character: 0,
                },
                end: Position {
                    line: anchor_line,
                    character: 200,
                },
            },
            severity: Some(DiagnosticSeverity::WARNING),
            source: Some("hurl-schema".to_string()),
            code: Some(NumberOrString::String("Q001".to_string())),
            message: format!(
                "Missing required query parameter{} {} ({} in the API description).",
                if missing.len() > 1 { "s" } else { "" },
                missing
                    .iter()
                    .map(|m| format!("`{m}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                op.id
            ),
            ..Default::default()
        });
    }
    for w in written {
        if w.value.contains("{{") || w.name.contains("{{") {
            continue;
        }
        let Some(p) = op.query.iter().find(|p| p.name == w.name) else {
            continue;
        };
        if let Some(problem) = check_value(&w.value, &p.schema) {
            out.push(Diagnostic {
                range: Range {
                    start: Position {
                        line: w.line,
                        character: w.value_start,
                    },
                    end: Position {
                        line: w.line,
                        character: w.value_end,
                    },
                },
                severity: Some(DiagnosticSeverity::WARNING),
                source: Some("hurl-schema".to_string()),
                code: Some(NumberOrString::String("Q002".to_string())),
                message: format!("`{}` {problem} ({}).", w.name, op.id),
                ..Default::default()
            });
        }
    }
    out
}

/// `[Query]` lines of the request around `line`: from the section header down to the next
/// section, blank line or response.
pub fn written_in_section(lines: &[&str], section_line: usize) -> Vec<Written> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate().skip(section_line + 1) {
        let t = l.trim();
        if t.is_empty() || t.starts_with('[') || t.starts_with("HTTP") {
            break;
        }
        if t.starts_with('#') {
            continue;
        }
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let name = k.trim();
        let vlead = (v.len() - v.trim_start().len()) as u32;
        let value = v.trim().trim_end_matches('\r');
        let value_start = k.len() as u32 + 1 + vlead;
        out.push(Written {
            name: name.to_string(),
            value: value.to_string(),
            line: i as u32,
            value_start,
            value_end: value_start + value.len() as u32,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ops() -> Vec<Operation> {
        parse(&json!({ "operations": [
            { "id": "listPets", "method": "get", "path": "/pets", "parameters": [
                { "name": "limit", "in": "query", "required": false, "schema": { "type": "integer", "minimum": 1, "maximum": 100 }, "description": "How many" },
                { "name": "status", "in": "query", "required": true, "schema": { "type": "string", "enum": ["available", "sold"] } },
                { "name": "X-Trace", "in": "header", "required": false, "schema": { "type": "string" } }
            ]},
            { "id": "getPet", "method": "GET", "path": "/pets/{id}", "parameters": [] }
        ]}))
    }

    #[test]
    fn requests_find_their_operation() {
        let ops = ops();
        assert_eq!(
            match_operation(&ops, "GET", "{{host}}/pets").unwrap().id,
            "listPets"
        );
        assert_eq!(
            match_operation(&ops, "GET", "{{host}}/api/v1/pets?x=1")
                .unwrap()
                .id,
            "listPets"
        );
        assert_eq!(
            match_operation(&ops, "GET", "https://h.io/pets/{{id}}")
                .unwrap()
                .id,
            "getPet"
        );
        assert!(match_operation(&ops, "POST", "{{host}}/pets").is_none());
        assert_eq!(ops[0].query.len(), 2, "headers are not query parameters");
    }

    #[test]
    fn values_are_checked_against_the_schema() {
        let ops = ops();
        let lines = [
            "GET {{host}}/pets",
            "[Query]",
            "limit: 500",
            "status: lost",
            "page: 2",
        ];
        let w = written_in_section(&lines, 1);
        let d = diagnostics(&ops[0], &w, "{{host}}/pets", 1);
        let msgs: Vec<&str> = d.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(msgs.len(), 2, "{msgs:?}");
        assert!(msgs[0].contains("at most 100"));
        assert!(msgs[1].contains("one of available, sold"));
        assert_eq!(
            d[0].range.start,
            Position {
                line: 2,
                character: 7
            }
        );
        assert_eq!(
            d[0].range.end,
            Position {
                line: 2,
                character: 10
            }
        );

        let lines = ["GET {{host}}/pets", "[Query]", "limit: {{n}}"];
        let d = diagnostics(&ops[0], &written_in_section(&lines, 1), "{{host}}/pets", 1);
        assert_eq!(d.len(), 1);
        assert!(d[0].message.contains("`status`"));
        assert!(diagnostics(&ops[0], &[], "{{host}}/pets?status=sold", 0).is_empty());
        assert_eq!(
            check_value("abc", &json!({"type": "integer"})).unwrap(),
            "must be an integer"
        );
        assert_eq!(
            check_value("0", &json!({"type": ["integer", "null"], "minimum": 1})).unwrap(),
            "must be at least 1"
        );
    }
}
