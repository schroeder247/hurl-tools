//! `hurl-tools check`: validates a project's own configuration under `.hurl/` against
//! the schemas the VS Code extension publishes, plus the rules a schema can't express
//! (missing files, unreachable `$schema`, duplicate names, malformed `.env` lines), and
//! parses the project's `.hurl` files (code `hurl-syntax`, which editors already show
//! from the language server).
//!
//! The extension shows these findings in Problems; CI runs the same command.

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::settings::SCHEMA as SETTINGS_SCHEMA;
const CACHE_SCHEMA: &str = include_str!("../../../editors/vscode/schemas/hurl.cache.schema.json");
const OPERATIONS_SCHEMA: &str =
    include_str!("../../../editors/vscode/schemas/hurl.operations.schema.json");
const LOCK_SCHEMA: &str =
    include_str!("../../../editors/vscode/schemas/hurl.sync-lock.schema.json");
const REGISTRY_SCHEMA: &str =
    include_str!("../../../editors/vscode/schemas/hurl.schema-registry.schema.json");
const BODY_SCHEMA: &str =
    include_str!("../../../editors/vscode/schemas/hurl.body-schema.schema.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// What found a problem: the file's schema (which an editor also shows for an open
/// file), or a rule beyond it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Schema,
    Check,
}

/// One problem. Lines and columns count from 0; columns in UTF-16 code units, as
/// editors do.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    /// Path relative to the checked root, with `/`.
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub severity: Severity,
    pub kind: Kind,
    pub code: &'static str,
    pub message: String,
    /// For a quick fix: the replacement for the range (e.g. a property name).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// Runs the check for `root` (a project, or a folder holding several) and prints the
/// findings. Exits 1 when there is an error.
pub fn run(root: Option<PathBuf>, json: bool) -> Result<()> {
    let root = match root {
        Some(r) => r,
        None => std::env::current_dir()?,
    };
    let root = root
        .canonicalize()
        .with_context(|| format!("{}", root.display()))?;
    let findings = check_tree(&root);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({ "version": 1, "findings": findings })
            )?
        );
    } else if findings.is_empty() {
        println!("Hurl project: no problems");
    } else {
        for f in &findings {
            let sev = match f.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Info => "info",
            };
            println!(
                "{}:{}:{}: {sev}: {} [{}]",
                f.file,
                f.line + 1,
                f.column + 1,
                f.message,
                f.code
            );
        }
    }
    if findings.iter().any(|f| f.severity == Severity::Error) {
        std::process::exit(1);
    }
    Ok(())
}

/// Every project under `root` (folders with a `.hurl/` directory), nearest first.
pub fn projects(root: &Path) -> Vec<PathBuf> {
    const SKIP: &[&str] = &["node_modules", "target", ".git", "dist", "build", "vendor"];
    let mut found = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = dirs.pop() {
        if hurl_runner::is_project_dir(&dir) {
            found.push(dir.clone());
        }
        if depth >= 6 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                && !SKIP.contains(&name.as_str())
                && !name.starts_with('.')
            {
                dirs.push((e.path(), depth + 1));
            }
        }
    }
    found.sort();
    found
}

/// Checks every project under `root`. Paths in findings are relative to `root`.
pub fn check_tree(root: &Path) -> Vec<Finding> {
    let mut all = Vec::new();
    for project in projects(root) {
        let prefix = project
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        for mut f in check_project(&project) {
            if !prefix.is_empty() {
                f.file = format!("{prefix}/{}", f.file);
            }
            all.push(f);
        }
    }
    all
}

/// Checks one project (the folder holding `.hurl/`). Paths are relative to it.
pub fn check_project(project: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    let hurl = project.join(".hurl");
    let settings = hurl.join("settings.json");
    let mut settings_doc = None;
    if settings.is_file() {
        let text = std::fs::read_to_string(&settings).unwrap_or_default();
        settings_doc = check_json_text(project, &settings, &text, SETTINGS_SCHEMA, &mut out);
        if let Some(doc) = &settings_doc {
            check_settings(project, &settings, &text, doc, &mut out);
        }
    }
    let lock = hurl.join("sync.lock");
    if lock.is_file() {
        check_json(project, &lock, LOCK_SCHEMA, &mut out);
    }
    let schemas = hurl.join("schemas");
    let ops = schemas.join("operations.json");
    if ops.is_file() {
        if let Some(doc) = check_json(project, &ops, OPERATIONS_SCHEMA, &mut out) {
            check_refs(project, &ops, &doc, &schemas, &mut out);
        }
    }
    let registry = schemas.join("schemas.json");
    if registry.is_file() {
        if let Some(doc) = check_json(project, &registry, REGISTRY_SCHEMA, &mut out) {
            check_registry(project, &registry, &doc, &schemas, &mut out);
        }
    }
    check_body_schemas(project, &schemas, &mut out);
    for file in walk(&hurl.join("cache"), 8) {
        if file.to_string_lossy().ends_with(".hurl.json") {
            check_json(project, &file, CACHE_SCHEMA, &mut out);
        }
    }
    check_dotenv_files(project, &hurl, settings_doc.as_ref(), &mut out);
    check_request_files(project, &mut out);
    out.sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
    out
}

// ---- JSON ----

/// Parses `file` and validates it against `schema`. Returns the document when it parses.
fn check_json(project: &Path, file: &Path, schema: &str, out: &mut Vec<Finding>) -> Option<Value> {
    let text = std::fs::read_to_string(file).ok()?;
    check_json_text(project, file, &text, schema, out)
}

/// Checks `text` as the settings.json of `project`, saved or not (for the language server).
pub fn check_settings_text(project: &Path, text: &str) -> Vec<Finding> {
    let file = project.join(".hurl/settings.json");
    let mut out = Vec::new();
    if text.trim().is_empty() {
        return out;
    }
    if let Some(doc) = check_json_text(project, &file, text, SETTINGS_SCHEMA, &mut out) {
        check_settings(project, &file, text, &doc, &mut out);
    }
    out
}

/// The findings of [`check_settings_text`] as the language server reports them. The fix for
/// a misspelled name goes along as `data`.
pub fn settings_diagnostics(
    project: &Path,
    text: &str,
) -> Vec<hurl_lsp::settings_file::lsp_types::Diagnostic> {
    use hurl_lsp::settings_file::lsp_types::{
        Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range,
    };
    check_settings_text(project, text)
        .into_iter()
        .map(|f| Diagnostic {
            range: Range::new(
                Position::new(f.line, f.column),
                Position::new(f.end_line, f.end_column),
            ),
            severity: Some(match f.severity {
                Severity::Error => DiagnosticSeverity::ERROR,
                Severity::Warning => DiagnosticSeverity::WARNING,
                Severity::Info => DiagnosticSeverity::INFORMATION,
            }),
            code: Some(NumberOrString::String(f.code.into())),
            source: Some("hurl".into()),
            message: f.message,
            data: f.suggestion.map(Value::String),
            ..Default::default()
        })
        .collect()
}

fn check_json_text(
    project: &Path,
    file: &Path,
    text: &str,
    schema: &str,
    out: &mut Vec<Finding>,
) -> Option<Value> {
    let rel = rel(project, file);
    // settings.json is JSONC, like VS Code's settings; the generated files are plain JSON.
    let parsed = if file.file_name().is_some_and(|n| n == "settings.json") {
        hurl_runner::jsonc::parse_at(text).map_err(|e| (e.line, e.column, e.message))
    } else {
        serde_json::from_str(text).map_err(|e| (e.line(), e.column(), e.to_string()))
    };
    let doc: Value = match parsed {
        Ok(d) => d,
        Err((line, column, e)) => {
            let line = line.saturating_sub(1) as u32;
            let col = column.saturating_sub(1) as u32;
            out.push(Finding {
                file: rel,
                line,
                column: col,
                end_line: line,
                end_column: col + 1,
                severity: Severity::Error,
                kind: Kind::Schema,
                code: "invalid-json",
                message: format!("Not valid JSON: {e}"),
                suggestion: None,
            });
            return None;
        }
    };
    let schema: Value = serde_json::from_str(schema).expect("bundled schema parses");
    let Ok(validator) = jsonschema::validator_for(&schema) else {
        return Some(doc);
    };
    let spans = Spans::of(text);
    for err in validator.iter_errors(&doc) {
        let pointer = err.instance_path.to_string();
        let (message, at, suggestion) = describe(&err, &pointer, &schema);
        // An unknown property is marked at its key; anything else at the value.
        let marked = if at != pointer {
            spans.key(&at)
        } else {
            spans.value(&at)
        };
        let (start, end) = marked.or_else(|| spans.value(&pointer)).unwrap_or((0, 0));
        out.push(finding(
            &rel,
            text,
            start,
            end,
            Severity::Error,
            Kind::Schema,
            "schema",
            message,
            suggestion,
        ));
    }
    Some(doc)
}

/// A readable message for a schema error, where to put it, and a fix if there's one.
fn describe(
    err: &jsonschema::ValidationError,
    pointer: &str,
    schema: &Value,
) -> (String, String, Option<String>) {
    use jsonschema::error::ValidationErrorKind as K;
    match &err.kind {
        K::AdditionalProperties { unexpected } => {
            let name = unexpected.first().cloned().unwrap_or_default();
            let known = known_properties(schema, pointer);
            let near = closest(&name, &known);
            let message = match &near {
                Some(n) => format!("Unknown setting \"{name}\": did you mean \"{n}\"?"),
                None if known.is_empty() => format!("Unknown property \"{name}\""),
                None => format!(
                    "Unknown property \"{name}\". Expected one of: {}",
                    known
                        .iter()
                        .take(12)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            };
            (
                message,
                format!("{pointer}/{}", escape_pointer(&name)),
                near,
            )
        }
        _ => {
            let place = if pointer.is_empty() {
                String::new()
            } else {
                format!("{}: ", pointer.trim_start_matches('/').replace('/', "."))
            };
            (format!("{place}{err}"), pointer.to_string(), None)
        }
    }
}

/// The property names the schema allows at `pointer` (following `properties` only).
fn known_properties(schema: &Value, pointer: &str) -> Vec<String> {
    let mut node = schema;
    for part in pointer.split('/').filter(|p| !p.is_empty()) {
        let part = part.replace("~1", "/").replace("~0", "~");
        node = match node.get("properties").and_then(|p| p.get(&part)) {
            Some(n) => n,
            None => match node.get("additionalProperties") {
                Some(n) if n.is_object() => n,
                _ => return Vec::new(),
            },
        };
    }
    node.get("properties")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

fn closest(name: &str, known: &[String]) -> Option<String> {
    let lower = name.to_lowercase();
    known
        .iter()
        .map(|k| (edit_distance(&lower, &k.to_lowercase()), k))
        .filter(|(d, k)| *d <= 2.max(k.len() / 4))
        .min_by_key(|(d, _)| *d)
        .map(|(_, k)| k.clone())
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + usize::from(ca != *cb))
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

pub fn escape_pointer(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

// ---- Settings ----

fn check_settings(project: &Path, file: &Path, text: &str, doc: &Value, out: &mut Vec<Finding>) {
    let spans = Spans::of(text);
    let rel = rel(project, file);
    let mut add =
        |pointer: &str, sev: Severity, code: &'static str, message: String, fix: Option<String>| {
            let (s, e) = spans.value(pointer).unwrap_or((0, 0));
            out.push(finding(
                &rel,
                text,
                s,
                e,
                sev,
                Kind::Check,
                code,
                message,
                fix,
            ));
        };

    check_schema_ref(file.parent().unwrap_or(project), doc, &mut add);

    // Files the runner reads, relative to the project folder.
    let mut paths: Vec<(String, &'static str)> = vec![
        ("/variables/secretsFile".into(), "secrets file"),
        ("/cookies/input".into(), "cookie file"),
        ("/http/cacert".into(), "CA certificate"),
        ("/http/cert".into(), "client certificate"),
        ("/http/key".into(), "client key"),
    ];
    if doc.pointer("/netrc/optional") != Some(&Value::Bool(true)) {
        paths.push(("/netrc/file".into(), "netrc file"));
    }
    for (i, _) in doc
        .pointer("/variables/files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        paths.push((format!("/variables/files/{i}"), "variables file"));
    }
    for (pointer, what) in paths {
        if let Some(p) = doc.pointer(&pointer).and_then(Value::as_str) {
            if !p.contains("{{") && !project.join(p).exists() {
                add(&pointer, Severity::Warning, "missing-file", format!("The {what} \"{p}\" doesn't exist (paths are relative to the project folder)."), None);
            }
        }
    }
    if let Some(r) = doc.pointer("/files/root").and_then(Value::as_str) {
        if !project.join(r).is_dir() {
            add(
                "/files/root",
                Severity::Warning,
                "missing-file",
                format!("files.root \"{r}\" is not a folder in the project."),
                None,
            );
        }
    }
    for when in ["before", "after", "onError"] {
        for (i, s) in doc
            .pointer(&format!("/scripts/{when}"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(s) = s.as_str() {
                let inherited = hurl_runner::levels::inherited_script_dirs(project)
                    .into_iter()
                    .any(|d| d.join(s).exists());
                if !project.join(".hurl/scripts").join(s).exists()
                    && !project.join(s).exists()
                    && !inherited
                {
                    add(
                        &format!("/scripts/{when}/{i}"),
                        Severity::Error,
                        "missing-script",
                        format!("Script \"{s}\" not found in .hurl/scripts/ (here or in a workspace level above)."),
                        None,
                    );
                }
            }
        }
    }

    // Sync sources: unique names, local descriptions that exist.
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    for (i, s) in doc
        .pointer("/sync/sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let name = s
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                s.get("from")
                    .and_then(Value::as_str)
                    .map(crate::sync::name_from)
            });
        if let Some(name) = name {
            if let Some(first) = names.insert(name.clone(), i) {
                add(&format!("/sync/sources/{i}"), Severity::Error, "duplicate-source", format!("Another sync source (#{}) is also named \"{name}\": give each a unique \"name\".", first + 1), None);
            }
        }
        if let Some(from) = s.get("from").and_then(Value::as_str) {
            let remote = from.starts_with("http://") || from.starts_with("https://");
            if !remote && !project.join(from).is_file() {
                add(
                    &format!("/sync/sources/{i}/from"),
                    Severity::Error,
                    "missing-source",
                    format!(
                        "API description \"{from}\" not found (relative to the project folder)."
                    ),
                    None,
                );
            }
        }
    }

    // Required secrets declared twice, or also given in plain text.
    let mut seen = BTreeSet::new();
    for (i, s) in doc
        .pointer("/variables/requiredSecrets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if let Some(s) = s.as_str() {
            if !seen.insert(s.to_string()) {
                add(
                    &format!("/variables/requiredSecrets/{i}"),
                    Severity::Warning,
                    "duplicate",
                    format!("\"{s}\" is listed twice."),
                    None,
                );
            }
            if doc
                .pointer(&format!("/variables/inline/{}", escape_pointer(s)))
                .is_some()
            {
                add(&format!("/variables/inline/{}", escape_pointer(s)), Severity::Warning, "secret-in-settings", format!("\"{s}\" is a required secret, but settings.json gives it in plain text: keep secrets in the keychain or .env.local."), None);
            }
        }
    }
}

/// Warns when a file's `$schema` is a local path that doesn't exist: an editor then
/// loses the schema and checks nothing.
fn check_schema_ref(
    dir: &Path,
    doc: &Value,
    add: &mut impl FnMut(&str, Severity, &'static str, String, Option<String>),
) {
    let Some(s) = doc.get("$schema").and_then(Value::as_str) else {
        return;
    };
    if s.contains("://") {
        return; // URLs are checked by the editor, which can reach the network.
    }
    if !dir.join(s).is_file() {
        add("/$schema", Severity::Warning, "schema-unreachable", format!("\"{s}\" doesn't exist, so editors can't check this file. Remove \"$schema\" to use Hurl's built-in schema."), None);
    }
}

fn check_refs(project: &Path, file: &Path, doc: &Value, schemas: &Path, out: &mut Vec<Finding>) {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let spans = Spans::of(&text);
    let rel = rel(project, file);
    for (i, op) in doc
        .get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut refs = Vec::new();
        if let Some(s) = op.pointer("/request/schema").and_then(Value::as_str) {
            refs.push((format!("/operations/{i}/request/schema"), s.to_string()));
        }
        for (status, r) in op
            .get("responses")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if let Some(s) = r.get("schema").and_then(Value::as_str) {
                refs.push((
                    format!(
                        "/operations/{i}/responses/{}/schema",
                        escape_pointer(status)
                    ),
                    s.to_string(),
                ));
            }
        }
        for (pointer, path) in refs {
            if !schemas.join(&path).is_file() {
                let (s, e) = spans.value(&pointer).unwrap_or((0, 0));
                out.push(finding(
                    &rel,
                    &text,
                    s,
                    e,
                    Severity::Warning,
                    Kind::Check,
                    "missing-file",
                    format!("Schema \"{path}\" not found in .hurl/schemas/: run Sync API Schemas."),
                    None,
                ));
            }
        }
    }
}

fn check_registry(
    project: &Path,
    file: &Path,
    doc: &Value,
    schemas: &Path,
    out: &mut Vec<Finding>,
) {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let spans = Spans::of(&text);
    let rel = rel(project, file);
    let mut add = |pointer: &str, sev, code, message: String| {
        let (s, e) = spans.value(pointer).unwrap_or((0, 0));
        out.push(finding(
            &rel,
            &text,
            s,
            e,
            sev,
            Kind::Check,
            code,
            message,
            None,
        ));
    };
    check_schema_ref(schemas, doc, &mut |p, s, c, m, _| add(p, s, c, m));
    for (name, def) in doc
        .get("$defs")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if let Some(r) = def.get("$ref").and_then(Value::as_str) {
            let path = r.split('#').next().unwrap_or(r);
            if !path.is_empty() && !path.contains("://") && !schemas.join(path).is_file() {
                add(
                    &format!("/$defs/{}/$ref", escape_pointer(name)),
                    Severity::Error,
                    "missing-file",
                    format!("\"{path}\" not found in .hurl/schemas/."),
                );
            }
        }
    }
}

/// Checks each `*.schema.json` under `.hurl/schemas/`: valid JSON, a usable JSON
/// Schema, well-formed `x-` fields, and no two request schemas claiming the same requests.
fn check_body_schemas(project: &Path, schemas: &Path, out: &mut Vec<Finding>) {
    let mut claims: BTreeMap<(String, String, String), PathBuf> = BTreeMap::new();
    for file in walk(schemas, 6) {
        let name = file
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        if !name.ends_with(".schema.json") || name == "settings.schema.json" {
            continue;
        }
        let Some(doc) = check_json(project, &file, BODY_SCHEMA, out) else {
            continue;
        };
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let spans = Spans::of(&text);
        let rel = rel(project, &file);
        if let Err(e) = jsonschema::validator_for(&doc) {
            out.push(finding(
                &rel,
                &text,
                0,
                1,
                Severity::Error,
                Kind::Check,
                "invalid-schema",
                format!("Not a usable JSON Schema: {e}"),
                None,
            ));
        }
        if let Some(s) = doc.get("$schema").and_then(Value::as_str) {
            if !s.contains("://") && !file.parent().unwrap_or(schemas).join(s).is_file() {
                let (a, b) = spans.value("/$schema").unwrap_or((0, 0));
                out.push(finding(
                    &rel,
                    &text,
                    a,
                    b,
                    Severity::Warning,
                    Kind::Check,
                    "schema-unreachable",
                    format!("\"{s}\" doesn't exist."),
                    None,
                ));
            }
        }
        // Response schemas (with x-status) may share a URL with the request schema.
        if doc.get("x-status").is_some()
            || name.ends_with(".request.schema.json") && rel.contains("/generated/")
        {
            continue;
        }
        let url = doc
            .get("x-url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("**/{}", name.trim_end_matches(".schema.json")));
        let method = doc
            .get("x-method")
            .and_then(Value::as_str)
            .unwrap_or("*")
            .to_uppercase();
        let ct = doc
            .get("x-content-type")
            .and_then(Value::as_str)
            .unwrap_or("application/json")
            .to_string();
        if let Some(other) = claims.insert((url.clone(), method.clone(), ct), file.clone()) {
            let (a, b) = spans
                .key("/x-url")
                .or_else(|| spans.value("/x-url"))
                .unwrap_or((0, 1));
            out.push(finding(&rel, &text, a, b, Severity::Warning, Kind::Check, "ambiguous-schema", format!("{} also matches {method} {url}: only one of them is used. Give one a narrower \"x-url\" or an \"x-method\".", rel_path(project, &other)), None));
        }
    }
}

// ---- .env ----

fn check_dotenv_files(
    project: &Path,
    hurl: &Path,
    settings: Option<&Value>,
    out: &mut Vec<Finding>,
) {
    let Ok(entries) = std::fs::read_dir(hurl) else {
        return;
    };
    let profiles: BTreeSet<String> = settings
        .and_then(|s| s.get("profiles"))
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default();
            p.is_file() && (n == ".env" || n.starts_with(".env."))
        })
        .collect();
    files.sort();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        check_dotenv(&rel(project, &file), &text, out);
        let n = file
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        let profile = n.trim_start_matches(".env.").trim_end_matches(".local");
        // The capture caches are ours, and named after a profile that may be gone.
        if n != ".env"
            && !n.starts_with(".env.cache")
            && !["local", "example", "sample", "template"].contains(&profile)
            && !profiles.is_empty()
            && !profiles.contains(profile)
        {
            out.push(Finding {
                file: rel(project, &file),
                line: 0,
                column: 0,
                end_line: 0,
                end_column: 0,
                severity: Severity::Info,
                kind: Kind::Check,
                code: "unknown-profile",
                message: format!("No profile \"{profile}\" in settings.json: this file is used only when HURL_ENV={profile}."),
                suggestion: None,
            });
        }
    }
}

/// Checks a dotenv file the way the runner reads it: `NAME=value` lines, `#` comments.
pub fn check_dotenv(rel: &str, text: &str, out: &mut Vec<Finding>) {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = (line.len() - line.trim_start().len()) as u32;
        let width = line.trim_end().encode_utf16().count() as u32;
        let mut add = |start: u32, end: u32, sev, code, message: String, fix: Option<String>| {
            out.push(Finding {
                file: rel.to_string(),
                line: i as u32,
                column: start,
                end_line: i as u32,
                end_column: end,
                severity: sev,
                kind: Kind::Check,
                code,
                message,
                suggestion: fix,
            });
        };
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        let Some(eq) = body.find('=') else {
            add(
                indent,
                width,
                Severity::Error,
                "env-syntax",
                format!("Expected NAME=value, got \"{trimmed}\"."),
                None,
            );
            continue;
        };
        let name = body[..eq].trim();
        let name_at = indent + (trimmed.len() - body.len()) as u32;
        let name_end = name_at + name.encode_utf16().count() as u32;
        if name.is_empty() || !is_variable_name(name) {
            add(name_at, name_end.max(name_at + 1), Severity::Error, "env-name", format!("\"{name}\" can't be used as a Hurl variable: use letters, digits, _ and -, not starting with a digit."), None);
            continue;
        }
        if ["getEnv", "newDate", "newUuid"].contains(&name) {
            add(
                name_at,
                name_end,
                Severity::Error,
                "env-reserved",
                format!(
                    "{name} is the name of a Hurl function: Hurl refuses it as a variable name."
                ),
                None,
            );
            continue;
        }
        let value = body[eq + 1..].trim();
        for q in ['"', '\''] {
            if value.starts_with(q) && (value.len() < 2 || !value.ends_with(q)) {
                add(
                    name_at,
                    width,
                    Severity::Error,
                    "env-quote",
                    format!("The value of {name} opens a {q} quote but doesn't close it."),
                    None,
                );
            }
        }
        if let Some(first) = seen.insert(name.to_string(), i) {
            add(
                name_at,
                name_end,
                Severity::Warning,
                "env-duplicate",
                format!(
                    "{name} is already set on line {}; this line wins.",
                    first + 1
                ),
                None,
            );
        }
    }
}

fn is_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

// ---- Positions ----

/// Byte spans of every key and value in a JSON text, by JSON pointer.
pub struct Spans {
    keys: BTreeMap<String, (usize, usize)>,
    values: BTreeMap<String, (usize, usize)>,
}

impl Spans {
    pub fn of(text: &str) -> Self {
        let mut s = Spans {
            keys: BTreeMap::new(),
            values: BTreeMap::new(),
        };
        let b = text.as_bytes();
        let mut i = 0;
        s.value_at(b, &mut i, String::new());
        s
    }
    pub fn key(&self, pointer: &str) -> Option<(usize, usize)> {
        self.keys.get(pointer).copied()
    }
    fn value(&self, pointer: &str) -> Option<(usize, usize)> {
        self.values.get(pointer).copied()
    }
    fn ws(b: &[u8], i: &mut usize) {
        // Whitespace, a byte order mark, and the comments settings.json may have.
        while *i < b.len() {
            let rest = &b[*i..];
            *i += if rest[0].is_ascii_whitespace() {
                1
            } else if rest.starts_with(b"\xef\xbb\xbf") {
                3
            } else if rest.starts_with(b"//") {
                rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len())
            } else if rest.starts_with(b"/*") {
                rest.windows(2)
                    .skip(2)
                    .position(|w| w == b"*/")
                    .map_or(rest.len(), |n| n + 4)
            } else {
                return;
            };
        }
    }
    fn string(b: &[u8], i: &mut usize) -> String {
        let start = *i;
        *i += 1;
        while *i < b.len() && b[*i] != b'"' {
            if b[*i] == b'\\' {
                *i += 1;
            }
            *i += 1;
        }
        *i = (*i + 1).min(b.len());
        serde_json::from_slice::<String>(&b[start..*i]).unwrap_or_default()
    }
    fn value_at(&mut self, b: &[u8], i: &mut usize, pointer: String) {
        Self::ws(b, i);
        let start = *i;
        match b.get(*i) {
            Some(b'{') => {
                *i += 1;
                loop {
                    Self::ws(b, i);
                    match b.get(*i) {
                        Some(b'"') => {
                            let ks = *i;
                            let key = Self::string(b, i);
                            let child = format!("{pointer}/{}", escape_pointer(&key));
                            self.keys.insert(child.clone(), (ks, *i));
                            Self::ws(b, i);
                            if b.get(*i) == Some(&b':') {
                                *i += 1;
                            }
                            self.value_at(b, i, child);
                            Self::ws(b, i);
                            if b.get(*i) == Some(&b',') {
                                *i += 1;
                            }
                        }
                        Some(b'}') => {
                            *i += 1;
                            break;
                        }
                        _ => break,
                    }
                }
            }
            Some(b'[') => {
                *i += 1;
                let mut n = 0;
                loop {
                    Self::ws(b, i);
                    match b.get(*i) {
                        Some(b']') => {
                            *i += 1;
                            break;
                        }
                        None => break,
                        _ => {
                            let before = *i;
                            self.value_at(b, i, format!("{pointer}/{n}"));
                            n += 1;
                            Self::ws(b, i);
                            if b.get(*i) == Some(&b',') {
                                *i += 1;
                            } else if *i == before {
                                break;
                            }
                        }
                    }
                }
            }
            Some(b'"') => {
                Self::string(b, i);
            }
            Some(_) => {
                while *i < b.len()
                    && !matches!(b[*i], b',' | b'}' | b']' | b'/')
                    && !b[*i].is_ascii_whitespace()
                {
                    *i += 1;
                }
            }
            None => return,
        }
        // Containers are marked by their first line only, to keep the highlight small.
        let end = if matches!(b.get(start), Some(b'{' | b'[')) {
            start + 1
        } else {
            *i
        };
        self.values.insert(pointer, (start, end));
    }
}

#[allow(clippy::too_many_arguments)]
fn finding(
    file: &str,
    text: &str,
    start: usize,
    end: usize,
    severity: Severity,
    kind: Kind,
    code: &'static str,
    message: String,
    suggestion: Option<String>,
) -> Finding {
    let (line, column) = position(text, start);
    let (end_line, end_column) = position(text, end.max(start));
    Finding {
        file: file.to_string(),
        line,
        column,
        end_line,
        end_column,
        severity,
        kind,
        code,
        message,
        suggestion,
    }
}

/// Line and UTF-16 column of a byte offset.
pub fn position(text: &str, offset: usize) -> (u32, u32) {
    let offset = offset.min(text.len());
    let before = &text[..text.floor_char_boundary_compat(offset)];
    let line = before.matches('\n').count() as u32;
    let col = before
        .rsplit('\n')
        .next()
        .unwrap_or("")
        .encode_utf16()
        .count() as u32;
    (line, col)
}

trait FloorBoundary {
    fn floor_char_boundary_compat(&self, i: usize) -> usize;
}
impl FloorBoundary for str {
    fn floor_char_boundary_compat(&self, mut i: usize) -> usize {
        while i > 0 && !self.is_char_boundary(i) {
            i -= 1;
        }
        i
    }
}

// ---- .hurl files ----

/// The code of a `.hurl` file that doesn't parse.
pub const SYNTAX_CODE: &str = "hurl-syntax";

/// Parses every `.hurl` file of the project (not those under `.hurl/`, dependency folders,
/// or nested projects, which are checked on their own), so CI catches a syntax error
/// without running anything.
fn check_request_files(project: &Path, out: &mut Vec<Finding>) {
    for file in request_files(project, project, 8) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        if let Some(f) = syntax_finding(&rel(project, &file), &text) {
            out.push(f);
        }
    }
}

/// Hurl's parse error for `text` as a finding, or `None` when it parses.
pub fn syntax_finding(file: &str, text: &str) -> Option<Finding> {
    use hurl_core::error::DisplaySourceError;
    let e = hurl_core::parser::parse_hurl_file(text).err()?;
    let lines: Vec<&str> = text.lines().collect();
    // Hurl counts lines and columns from 1, in characters.
    let line = e.pos.line.saturating_sub(1) as u32;
    let column = lines
        .get(line as usize)
        .map(|l| {
            l.chars()
                .take(e.pos.column.saturating_sub(1))
                .map(char::len_utf16)
                .sum::<usize>() as u32
        })
        .unwrap_or(0);
    let detail = e.fixme(&lines).to_string(hurl_core::text::Format::Plain);
    let message = if detail.is_empty() {
        e.description()
    } else {
        format!("{}: {detail}", e.description())
    };
    Some(Finding {
        file: file.to_string(),
        line,
        column,
        end_line: line,
        end_column: column + 1,
        severity: Severity::Error,
        kind: Kind::Check,
        code: SYNTAX_CODE,
        message,
        suggestion: None,
    })
}

fn request_files(project: &Path, dir: &Path, depth: usize) -> Vec<PathBuf> {
    const SKIP: &[&str] = &["node_modules", "target", "dist", "build", "vendor"];
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(kind) = e.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let nested = p != project && p.join(".hurl").is_dir();
            if depth > 0 && !name.starts_with('.') && !SKIP.contains(&name.as_str()) && !nested {
                out.extend(request_files(project, &p, depth - 1));
            }
        } else if kind.is_file() && name.ends_with(".hurl") {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn walk(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                out.extend(walk(&p, depth - 1));
            }
        } else {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn rel(project: &Path, file: &Path) -> String {
    rel_path(project, file)
}

fn rel_path(project: &Path, file: &Path) -> String {
    file.strip_prefix(project)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests;
