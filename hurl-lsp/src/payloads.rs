//! Request payloads beyond JSON bodies: where `file,` references resolve and whether the
//! files exist, `[Form]` / `[Multipart]` fields against a schema, and ```json blocks.
//!
//! Hurl resolves `file,path;` against its file root: `--file-root` (`files.root` in
//! `.hurl/settings.json`, relative to the project) or, by default, the folder of the
//! `.hurl` file. It refuses files outside that root.

use hurl_core::ast::{
    Bytes, HurlFile, MultilineStringKind, MultipartParam, SectionValue, SourceInfo, Template,
};
use hurl_core::types::ToSource;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use tower_lsp::lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range};

/// Where Hurl looks for `file,` paths of `hurl_file` in the project at `project_root`.
pub fn file_root(project_root: &Path, hurl_file: &Path) -> PathBuf {
    let configured = std::fs::read_to_string(project_root.join(".hurl/settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| {
            v.pointer("/files/root")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    match configured {
        Some(root) => project_root.join(root),
        None => hurl_file
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| project_root.to_path_buf()),
    }
}

/// `path` joined to `root` with `.` and `..` folded, without touching the disk.
fn lexical_join(root: &Path, path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for c in root.join(path).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Every literal `file,` reference of a file: request bodies, multipart files and
/// response bodies. Templated names (`file,{{name}};`) are left out.
pub fn file_references(file: &HurlFile) -> Vec<(String, SourceInfo)> {
    let mut out = Vec::new();
    let mut push = |t: &Template| {
        let name = t.to_source().to_string();
        if !name.contains("{{") && !name.trim().is_empty() {
            out.push((name.trim().to_string(), t.source_info));
        }
    };
    for entry in &file.entries {
        let bodies = std::iter::once(entry.request.body.as_ref())
            .chain(std::iter::once(
                entry.response.as_ref().and_then(|r| r.body.as_ref()),
            ))
            .flatten();
        for body in bodies {
            if let Bytes::File(f) = &body.value {
                push(&f.filename);
            }
        }
        for section in &entry.request.sections {
            if let SectionValue::MultipartFormData(params, _) = &section.value {
                for p in params {
                    if let MultipartParam::FilenameParam(fp) = p {
                        push(&fp.value.filename);
                    }
                }
            }
        }
    }
    out
}

fn range_of(info: &SourceInfo) -> Range {
    Range {
        start: Position {
            line: info.start.line.saturating_sub(1) as u32,
            character: info.start.column.saturating_sub(1) as u32,
        },
        end: Position {
            line: info.end.line.saturating_sub(1) as u32,
            character: info.end.column.saturating_sub(1) as u32,
        },
    }
}

/// Warnings for `file,` references Hurl cannot read: missing files, and errors for files
/// outside the file root, which Hurl refuses.
pub fn file_diagnostics(file: &HurlFile, root: &Path) -> Vec<Diagnostic> {
    let root_abs = lexical_join(root, ".");
    file_references(file)
        .into_iter()
        .filter_map(|(name, info)| {
            let path = lexical_join(root, &name);
            let (severity, code, message) = if !path.starts_with(&root_abs) {
                (
                    DiagnosticSeverity::ERROR,
                    "F002",
                    format!(
                        "`{name}` is outside the file root ({}): Hurl refuses to read it. Move the file, or set `files.root` in .hurl/settings.json.",
                        root.display()
                    ),
                )
            } else if !path.exists() {
                (
                    DiagnosticSeverity::WARNING,
                    "F001",
                    format!(
                        "File not found: `{name}` (Hurl reads it from {}).",
                        path.display()
                    ),
                )
            } else {
                return None;
            };
            Some(Diagnostic {
                range: range_of(&info),
                severity: Some(severity),
                source: Some("hurl-lsp".to_string()),
                code: Some(NumberOrString::String(code.to_string())),
                message,
                ..Default::default()
            })
        })
        .collect()
}

/// A schema's name for messages: its file name without `.schema.json`.
pub fn schema_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    name.trim_end_matches(".json")
        .trim_end_matches(".schema")
        .to_string()
}

/// The JSON text of a body: an inline JSON value or a ```json block.
pub fn json_body_text(bytes: &Bytes) -> Option<String> {
    match bytes {
        Bytes::Json(v) => Some(v.to_source().to_string()),
        other => multiline_json(other),
    }
}

/// The text of a ```json block, for validation like an inline JSON body.
pub fn multiline_json(bytes: &Bytes) -> Option<String> {
    match bytes {
        Bytes::MultilineString(m) => match &m.kind {
            MultilineStringKind::Json(t) => Some(t.to_source().to_string()),
            _ => None,
        },
        _ => None,
    }
}

/// A form or multipart field of a request: its name and where it is.
pub struct FormField {
    pub name: String,
    pub info: SourceInfo,
    /// A `file,` value.
    pub is_file: bool,
}

/// The `[Form]` or `[Multipart]` fields of a request, with the section's media type
/// and where the section starts.
pub fn form_fields(sections: &[SectionValue]) -> Option<(&'static str, Vec<FormField>)> {
    for s in sections {
        match s {
            SectionValue::FormParams(kvs, _) => {
                return Some((
                    "application/x-www-form-urlencoded",
                    kvs.iter()
                        .map(|kv| FormField {
                            name: kv.key.to_source().to_string(),
                            info: kv.key.source_info,
                            is_file: false,
                        })
                        .collect(),
                ))
            }
            SectionValue::MultipartFormData(params, _) => {
                return Some((
                    "multipart/form-data",
                    params
                        .iter()
                        .map(|p| match p {
                            MultipartParam::Param(kv) => FormField {
                                name: kv.key.to_source().to_string(),
                                info: kv.key.source_info,
                                is_file: false,
                            },
                            MultipartParam::FilenameParam(fp) => FormField {
                                name: fp.key.to_source().to_string(),
                                info: fp.key.source_info,
                                is_file: true,
                            },
                        })
                        .collect(),
                ))
            }
            _ => {}
        }
    }
    None
}

/// Whether a schema property is a file upload (`format: binary` or `contentEncoding`).
pub fn is_file_property(prop: &Value) -> bool {
    prop.get("format").and_then(Value::as_str) == Some("binary")
        || prop.get("contentMediaType").is_some()
        || prop
            .get("items")
            .and_then(|i| i.get("format"))
            .and_then(Value::as_str)
            == Some("binary")
}

/// Checks form fields against an object schema: required fields that are missing,
/// fields the schema does not know (when it forbids extra properties), and text given
/// for a file field.
pub fn form_field_diagnostics(
    schema: &Value,
    fields: &[FormField],
    section_line: u32,
    schema_name: &str,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let props = schema.get("properties").and_then(Value::as_object);
    let closed = schema.get("additionalProperties") == Some(&Value::Bool(false));
    let diag = |range: Range, severity, code: &str, message: String| Diagnostic {
        range,
        severity: Some(severity),
        source: Some("hurl-schema".to_string()),
        code: Some(NumberOrString::String(code.to_string())),
        message,
        ..Default::default()
    };
    let has = |n: &str| fields.iter().any(|f| f.name == n);
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let missing: Vec<&str> = required.into_iter().filter(|n| !has(n)).collect();
    if !missing.is_empty() {
        let line = Range {
            start: Position {
                line: section_line,
                character: 0,
            },
            end: Position {
                line: section_line,
                character: 100,
            },
        };
        out.push(diag(
            line,
            DiagnosticSeverity::ERROR,
            "S004",
            format!(
                "Missing required field{} {} (schema {schema_name}).",
                if missing.len() > 1 { "s" } else { "" },
                missing
                    .iter()
                    .map(|m| format!("`{m}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    for f in fields {
        if f.name.contains("{{") {
            continue;
        }
        match props.and_then(|p| p.get(&f.name)) {
            None if closed && props.is_some() => out.push(diag(
                range_of(&f.info),
                DiagnosticSeverity::WARNING,
                "S005",
                format!("`{}` is not a field of schema {schema_name}.", f.name),
            )),
            Some(p) if is_file_property(p) && !f.is_file => out.push(diag(
                range_of(&f.info),
                DiagnosticSeverity::WARNING,
                "S006",
                format!(
                    "`{}` is a file upload in schema {schema_name}: use `{}: file,<path>;`.",
                    f.name, f.name
                ),
            )),
            _ => {}
        }
    }
    out
}

/// Completion for a form or multipart field from its schema: `name: ` for text, and
/// `name: file,<path>;` for file uploads in multipart.
pub fn form_field_snippet(name: &str, prop: &Value, multipart: bool) -> String {
    if multipart && is_file_property(prop) {
        return format!("{name}: file,${{1:{name}.bin}};");
    }
    if let Some(values) = prop.get("enum").and_then(Value::as_array) {
        let choices: Vec<String> = values
            .iter()
            .map(|v| match v {
                Value::String(s) => s.replace(['|', ',', '$', '}'], ""),
                other => other.to_string(),
            })
            .collect();
        if !choices.is_empty() {
            return format!("{name}: ${{1|{}|}}", choices.join(","));
        }
    }
    format!("{name}: $0")
}

/// Field names already written in the `[Form]` / `[Multipart]` section around `line`.
pub fn section_keys(lines: &[&str], line: usize) -> Vec<String> {
    let key = |l: &str| -> Option<String> {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('[') {
            return None;
        }
        t.split_once(':').map(|(k, _)| k.trim().to_string())
    };
    let ends = |l: &str| {
        let t = l.trim();
        t.is_empty() || t.starts_with('[') || t.starts_with("HTTP")
    };
    let mut out = Vec::new();
    for l in lines[..line.min(lines.len())].iter().rev() {
        if l.trim().starts_with('[') || l.trim().is_empty() {
            break;
        }
        out.extend(key(l));
    }
    for l in lines.iter().skip(line + 1) {
        if ends(l) {
            break;
        }
        out.extend(key(l));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hurl_core::parser::parse_hurl_file;

    #[test]
    fn file_root_defaults_to_the_hurl_folder_and_honours_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let hurl = tmp.path().join("api/users.hurl");
        assert_eq!(file_root(tmp.path(), &hurl), tmp.path().join("api"));
        std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
        std::fs::write(
            tmp.path().join(".hurl/settings.json"),
            r#"{"files":{"root":"fixtures"}}"#,
        )
        .unwrap();
        assert_eq!(file_root(tmp.path(), &hurl), tmp.path().join("fixtures"));
    }

    #[test]
    fn finds_missing_and_escaping_files() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("there.json"), "{}").unwrap();
        let src = "POST http://x/a\nfile,there.json;\n\nPOST http://x/b\n[Multipart]\nf: file,gone.png; image/png\n\nPOST http://x/c\nfile,../secret.txt;\n\nPOST http://x/d\nfile,{{name}};\n\nGET http://x/e\nHTTP 200\nfile,expected.bin;\n";
        let file = parse_hurl_file(src).unwrap();
        let names: Vec<String> = file_references(&file).into_iter().map(|r| r.0).collect();
        assert_eq!(
            names,
            ["there.json", "gone.png", "../secret.txt", "expected.bin"]
        );
        let diags = file_diagnostics(&file, tmp.path());
        let codes: Vec<(u32, String)> = diags
            .iter()
            .map(|d| {
                (
                    d.range.start.line,
                    match &d.code {
                        Some(NumberOrString::String(s)) => s.clone(),
                        _ => String::new(),
                    },
                )
            })
            .collect();
        assert_eq!(
            codes,
            [
                (5, "F001".to_string()),
                (8, "F002".to_string()),
                (15, "F001".to_string())
            ]
        );
        // The range covers the file name.
        assert_eq!(diags[0].range.start.character, 8);
        assert_eq!(diags[0].range.end.character, 16);
    }

    #[test]
    fn reads_form_fields_and_checks_them() {
        let src = "POST http://x/upload\n[Multipart]\ntitle: Cat\navatar: hello\nextra: 1\n";
        let file = parse_hurl_file(src).unwrap();
        let sections: Vec<SectionValue> = file.entries[0]
            .request
            .sections
            .iter()
            .map(|s| s.value.clone())
            .collect();
        let (media, fields) = form_fields(&sections).unwrap();
        assert_eq!(media, "multipart/form-data");
        let schema = serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["title", "avatar", "owner"],
            "properties": {
                "title": {"type": "string"},
                "owner": {"type": "string"},
                "avatar": {"type": "string", "format": "binary"}
            }
        });
        let d = form_field_diagnostics(&schema, &fields, 1, "upload");
        let msgs: Vec<&str> = d.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(msgs.len(), 3, "{msgs:?}");
        assert!(msgs[0].contains("`owner`"));
        assert!(msgs[1].contains("`avatar` is a file upload"));
        assert!(msgs[2].contains("`extra` is not a field"));
    }

    #[test]
    fn snippets_for_form_fields() {
        let bin = serde_json::json!({"type": "string", "format": "binary"});
        assert_eq!(
            form_field_snippet("avatar", &bin, true),
            "avatar: file,${1:avatar.bin};"
        );
        assert_eq!(form_field_snippet("avatar", &bin, false), "avatar: $0");
        let e = serde_json::json!({"enum": ["a", "b"]});
        assert_eq!(form_field_snippet("kind", &e, false), "kind: ${1|a,b|}");
    }

    #[test]
    fn finds_keys_of_the_current_section() {
        let lines = ["POST x", "[Form]", "a: 1", "b: 2", "", "HTTP 200"];
        assert_eq!(section_keys(&lines, 4), ["b", "a"]);
        let lines = [
            "POST x",
            "[Multipart]",
            "a: 1",
            "",
            "c: file,x;",
            "[Options]",
        ];
        assert_eq!(section_keys(&lines, 3), ["a", "c"]);
    }

    #[test]
    fn extracts_json_blocks() {
        let file = parse_hurl_file("POST http://x\n```json\n{\"a\": 1,}\n```\n").unwrap();
        let body = file.entries[0].request.body.as_ref().unwrap();
        assert_eq!(multiline_json(&body.value).unwrap().trim(), "{\"a\": 1,}");
    }
}
