//! `hurl-tools sync`: keeps `.hurl` requests and schemas in step with API descriptions.
//!
//! Sources (OpenAPI 3.x or Swagger 2.0 files, URLs or commands that print one) are listed
//! under `sync.sources` in `.hurl/settings.json`. Each sync builds a plan: one request per
//! operation under the source's output folder, `.hurl/schemas/operations.json`, body
//! schemas under `.hurl/schemas/generated/`, and `.hurl/sync.lock`, which remembers a
//! hash of every request it wrote. A request whose file still matches its hash is
//! regenerated; one that was edited is left alone and reported. Requests for operations
//! that disappeared are reported, never deleted.
//!
//! `--dry-run --json` prints the plan (with file contents) without writing, which is how
//! the VS Code extension previews a sync; `--check` fails when a sync would change files.

pub mod generate;
pub mod spec;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Version of `.hurl/sync.lock` and `operations.json`.
pub const FORMAT_VERSION: u32 = 1;
const LOCK: &str = ".hurl/sync.lock";
const OPERATIONS: &str = ".hurl/schemas/operations.json";
const SCHEMA_DIR: &str = ".hurl/schemas/generated";

/// One entry of `sync.sources` in `.hurl/settings.json`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// Short name: the folder for its requests and the prefix of its schema files.
    pub name: String,
    /// File (relative to the project), or http(s) URL, of the description. With
    /// `command` and no `from`, the command's output is the description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Shell command run in the project folder first, e.g. one that exports the spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Folder for the requests, relative to the project. Default `.hurl/generated/<name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Variable for the base URL in requests. Default `host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_variable: Option<String>,
    /// Headers sent when downloading `from`, e.g. `{"Authorization": "Bearer {{spec_token}}"}`.
    /// `{{name}}` is read from the secret `HURL_SECRET_<name>` (the VS Code extension's
    /// keychain secrets), `HURL_<name>`, `.hurl/.env.local`, then `.hurl/.env`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    /// A source being added: when `host` already belongs to something else, it gets its
    /// own `<name>_host` variable instead of silently sharing it.
    #[serde(skip)]
    pub new: bool,
}

impl Source {
    /// A plain file: no command to run and nothing to download.
    pub fn is_local(&self) -> bool {
        self.command.is_none()
            && self
                .from
                .as_deref()
                .is_some_and(|f| !f.starts_with("http://") && !f.starts_with("https://"))
    }

    fn output(&self) -> String {
        self.output
            .clone()
            .unwrap_or_else(|| format!(".hurl/generated/{}", generate::file_stem(&self.name)))
            .trim_end_matches('/')
            .to_string()
    }
}

/// What a sync does to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    /// A new operation: the request is written.
    Create,
    /// The operation changed and the file has no local edits: rewritten.
    Update,
    /// Nothing to do.
    Unchanged,
    /// The file has local edits; the operation did not change. Left alone.
    Edited,
    /// The file has local edits and the operation changed. Left alone; review by hand.
    Conflict,
    /// The operation is gone from the description. The file is left in place.
    Removed,
    /// The file was deleted after an earlier sync. Not recreated.
    Deleted,
    /// A file sync owns (operations.json, generated schemas, the lock): rewritten.
    Write,
    /// A generated schema file no operation uses any more: deleted.
    Delete,
}

/// One file in a plan.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// Path relative to the project root, with `/`.
    pub path: String,
    pub action: Action,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// New content, for Create, Update, Write and (for review) Conflict.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// Everything one sync would do.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub version: u32,
    pub root: String,
    pub changes: Vec<Change>,
    /// Problems with individual sources; the other sources still sync.
    pub errors: Vec<String>,
    /// Things to look at that don't stop a sync (no usable server, plain http).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Each synced source: name, title, server, the host variable its requests use, and
    /// the auth variables they need.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Value>,
}

impl Plan {
    /// True when applying the plan would change a request or report one the user must look at.
    pub fn drifted(&self) -> bool {
        self.changes.iter().any(|c| {
            matches!(
                c.action,
                Action::Create
                    | Action::Update
                    | Action::Conflict
                    | Action::Removed
                    | Action::Delete
            ) || (c.action == Action::Write && c.path != LOCK)
        }) || !self.errors.is_empty()
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct Lock {
    version: u32,
    /// Request path → what sync last wrote there.
    files: BTreeMap<String, LockEntry>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct LockEntry {
    source: String,
    operation: String,
    hash: String,
}

/// FNV-1a over the text with line endings normalized, so a CRLF checkout matches.
pub fn hash(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.replace("\r\n", "\n").bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("fnv1a64:{h:016x}")
}

/// The sources in `.hurl/settings.json`.
pub fn configured_sources(root: &Path) -> Result<Vec<Source>> {
    let file = root.join(".hurl/settings.json");
    let Ok(text) = fs::read_to_string(&file) else {
        return Ok(Vec::new());
    };
    let settings: Value = serde_json::from_str(&strip_jsonc(&text))
        .with_context(|| format!("{} is not valid JSON", file.display()))?;
    match settings.pointer("/sync/sources") {
        Some(v) => {
            serde_json::from_value(v.clone()).context("Invalid sync.sources in .hurl/settings.json")
        }
        None => Ok(Vec::new()),
    }
}

/// Settings may hold comments (VS Code edits it as JSONC): drop them before parsing.
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if c == '/' && chars.peek() == Some(&'/') {
            for n in chars.by_ref() {
                if n == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = ' ';
            for n in chars.by_ref() {
                if prev == '*' && n == '/' {
                    break;
                }
                prev = n;
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Reads a source's description: runs its command, then reads its file or URL.
fn load(root: &Path, source: &Source) -> Result<Value> {
    let mut text = None;
    if let Some(cmd) = &source.command {
        let output = shell(cmd)
            .current_dir(root)
            .output()
            .with_context(|| format!("Could not run `{cmd}`"))?;
        if !output.status.success() {
            bail!(
                "`{cmd}` failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        if source.from.is_none() {
            text = Some(String::from_utf8_lossy(&output.stdout).into_owned());
        }
    }
    let text = match (text, &source.from) {
        (Some(t), _) => t,
        (None, Some(from)) if from.starts_with("http://") || from.starts_with("https://") => {
            let mut headers = Vec::new();
            for (name, value) in source.headers.iter().flatten() {
                headers.push(format!("{name}: {}", expand(root, value)?));
            }
            fetch(from, &headers)?
        }
        (None, Some(from)) => {
            fs::read_to_string(root.join(from)).with_context(|| format!("Could not read {from}"))?
        }
        (None, None) => bail!("needs \"from\" or \"command\""),
    };
    spec::normalize(spec::parse(&text)?)
}

fn shell(cmd: &str) -> std::process::Command {
    if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", cmd]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", cmd]);
        c
    }
}

/// Replaces `{{name}}` in a source header with a secret or variable of the project.
fn expand(root: &Path, text: &str) -> Result<String> {
    let files = [root.join(".hurl/.env"), root.join(".hurl/.env.local")];
    let dotenv = hurl_runner::hooks::read_dotenv_files(&files);
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start + 2..].find("}}") else {
            break;
        };
        let name = rest[start + 2..start + 2 + len].trim();
        let value = std::env::var(format!("HURL_SECRET_{name}"))
            .or_else(|_| std::env::var(format!("HURL_{name}")))
            .ok()
            .or_else(|| dotenv.get(name).and_then(Value::as_str).map(str::to_string));
        let Some(value) = value else {
            bail!("{{{{{name}}}}} is not set: store it as a secret (Hurl: Set Secret, or HURL_SECRET_{name}) or in .hurl/.env.local");
        };
        out.push_str(&rest[..start]);
        out.push_str(&value);
        rest = &rest[start + 2 + len + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The base URL of a description: its first server, with server variables set to their
/// defaults, resolved against the description's own URL when relative (petstore3 says
/// "/api/v3"). A description with no server is served from its own origin.
pub fn base_url(doc: &Value, from: Option<&str>) -> Option<String> {
    let mut server = spec::server_url(doc);
    if let (Some(s), Some(vars)) = (
        server.as_mut(),
        doc.pointer("/servers/0/variables")
            .and_then(Value::as_object),
    ) {
        for (name, v) in vars {
            if let Some(d) = v.get("default").and_then(Value::as_str) {
                *s = s.replace(&format!("{{{name}}}"), d);
            }
        }
    }
    let from = from.filter(|f| f.starts_with("http://") || f.starts_with("https://"));
    let Some(from) = from else {
        return server;
    };
    let scheme_end = from.find("://").map(|i| i + 3).unwrap_or(0);
    let origin_end = from[scheme_end..]
        .find('/')
        .map(|i| scheme_end + i)
        .unwrap_or(from.len());
    let origin = &from[..origin_end];
    // A description kept on a file host (GitHub raw, a CDN) is not served by its API: a
    // missing or relative server can't be resolved against it.
    let relative = server
        .as_deref()
        .is_none_or(|s| s.is_empty() || !s.contains("://"));
    if relative && is_file_host(origin) {
        return server.filter(|s| !s.is_empty() && !s.starts_with('/') && s.contains("://"));
    }
    let resolved = match server.as_deref() {
        None | Some("") => origin.to_string(),
        Some(s) if s.contains("://") => s.to_string(),
        // Protocol-relative: //host/path.
        Some(s) if s.starts_with("//") => format!("{}{s}", &from[..scheme_end - 2]),
        Some(s) if s.starts_with('/') => format!("{origin}{s}"),
        // Relative to the folder of the description.
        Some(s) => {
            let path = from[origin_end..].split(['?', '#']).next().unwrap_or("");
            let dir = &path[..path.rfind('/').map(|i| i + 1).unwrap_or(0)];
            format!(
                "{origin}{}{}",
                if dir.is_empty() { "/" } else { dir },
                s.trim_start_matches("./")
            )
        }
    };
    Some(resolved.trim_end_matches('/').to_string())
}

/// Hosts that serve files, not APIs.
fn is_file_host(origin: &str) -> bool {
    let host = origin.split("://").nth(1).unwrap_or(origin);
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    [
        "raw.githubusercontent.com",
        "gist.githubusercontent.com",
        "github.com",
        "gitlab.com",
        "bitbucket.org",
        "cdn.jsdelivr.net",
        "unpkg.com",
        "api.apis.guru",
        "apis.guru",
    ]
    .iter()
    .any(|h| host == *h)
        || host.ends_with(".s3.amazonaws.com")
        || host.ends_with(".github.io")
        || host.ends_with(".blob.core.windows.net")
        || host.ends_with(".storage.googleapis.com")
}

/// Downloads a description with libcurl (already linked for Hurl), honouring proxy
/// environment variables.
fn fetch(url: &str, headers: &[String]) -> Result<String> {
    // Header values can hold credentials: log only their names.
    let names: Vec<&str> = headers
        .iter()
        .map(|h| h.split(':').next().unwrap_or(""))
        .collect();
    tracing::debug!(url, headers = ?names, "downloading API description");
    let started = std::time::Instant::now();
    let mut body = Vec::new();
    let mut easy = curl::easy::Easy::new();
    easy.url(url)?;
    if !headers.is_empty() {
        let mut list = curl::easy::List::new();
        for h in headers {
            list.append(h)?;
        }
        easy.http_headers(list)?;
    }
    easy.follow_location(true)?;
    // Started by `hurl-tools mcp`: download through its gate, which checks the host.
    if let Some(gate) = hurl_runner::gate_proxy() {
        easy.proxy(&gate)?;
        easy.noproxy("")?;
    }
    easy.useragent(concat!("hurl-tools/", env!("CARGO_PKG_VERSION")))?;
    easy.timeout(std::time::Duration::from_secs(60))?;
    {
        let mut transfer = easy.transfer();
        transfer.write_function(|data| {
            body.extend_from_slice(data);
            Ok(data.len())
        })?;
        transfer
            .perform()
            .with_context(|| format!("Could not download {url}"))?;
    }
    let code = easy.response_code()?;
    tracing::debug!(
        url,
        status = code,
        bytes = body.len(),
        ms = started.elapsed().as_millis() as u64,
        "downloaded"
    );
    if !(200..300).contains(&code) {
        bail!("{url} answered HTTP {code}");
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn rel(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Builds the plan for `sources` without touching any file.
#[cfg(test)]
pub fn plan(root: &Path, sources: &[Source]) -> Plan {
    plan_accepting(root, sources, &[], |_| false)
}

/// Like [`plan`], with conflicts in `accepted` (request paths) resolved as "keep my
/// version": they become edited files, and later upstream changes are reported again.
/// Sources for which `skip` is true are not read: what the last sync wrote for them stays.
pub fn plan_accepting(
    root: &Path,
    sources: &[Source],
    accepted: &[String],
    skip: impl Fn(&Source) -> bool,
) -> Plan {
    let lock: Lock = fs::read_to_string(root.join(LOCK))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut changes = Vec::new();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut new_lock = Lock {
        version: FORMAT_VERSION,
        files: BTreeMap::new(),
    };
    let mut operations = Vec::new();
    let mut schemas: BTreeMap<String, String> = BTreeMap::new();
    let mut synced_sources = BTreeSet::new();
    let mut source_info = Vec::new();

    for source in sources {
        if skip(source) {
            for (p, e) in lock.files.iter().filter(|(_, e)| e.source == source.name) {
                new_lock.files.insert(p.clone(), e.clone());
            }
            continue;
        }
        let doc = match load(root, source) {
            Ok(d) => d,
            Err(e) => {
                errors.push(format!("{}: {e:#}", source.name));
                // Keep what the lock knew about this source, so a failed download
                // doesn't make every request look removed.
                for (p, e) in lock.files.iter().filter(|(_, e)| e.source == source.name) {
                    new_lock.files.insert(p.clone(), e.clone());
                }
                continue;
            }
        };
        synced_sources.insert(source.name.clone());
        let server = base_url(&doc, source.from.as_deref());
        let host_var = host_variable(root, source, sources, server.as_deref());
        match server.as_deref() {
            Some(s) if s.starts_with("https://") => {}
            Some(s) if s.starts_with("http://") => {
                let local = ["//localhost", "//127.", "//[::1]", "//0.0.0.0"]
                    .iter()
                    .any(|l| s.contains(l));
                if !local {
                    warnings.push(format!(
                        "{}: the server is plain http ({s}). If it redirects to https, set {{{{{host_var}}}}} to {}.",
                        source.name,
                        s.replacen("http://", "https://", 1)
                    ));
                }
            }
            _ => warnings.push(format!(
                "{}: the description names no server{}. Set {{{{{host_var}}}}} to the API's base URL.",
                source.name,
                doc.pointer("/servers/0/url")
                    .and_then(Value::as_str)
                    .filter(|b| !b.is_empty())
                    .map(|b| format!(" (paths are relative to {b})"))
                    .unwrap_or_default()
            )),
        }
        let mut auth = BTreeSet::new();
        let operations_of_source = spec::operations(&doc);
        for op in &operations_of_source {
            for sec in &op.security {
                match sec {
                    spec::Security::Bearer => {
                        auth.insert("token".to_string());
                    }
                    spec::Security::Basic => {
                        auth.insert("username".to_string());
                        auth.insert("password".to_string());
                    }
                    spec::Security::ApiKeyHeader(n)
                    | spec::Security::ApiKeyQuery(n)
                    | spec::Security::ApiKeyCookie(n) => {
                        auth.insert(generate::var_name(n));
                    }
                }
            }
        }
        source_info.push(json!({
            "name": source.name,
            "title": doc.pointer("/info/title"),
            "version": doc.pointer("/info/version"),
            "server": server,
            "hostVariable": host_var,
            "authVariables": auth,
        }));
        let style = generate::Style {
            source: &source.name,
            host_var: &host_var,
        };
        let out_dir = source.output();
        let mut seen = BTreeSet::new();
        for op in operations_of_source {
            let folder = op
                .tags
                .first()
                .map(|t| generate::file_stem(t))
                .unwrap_or_else(|| "default".into());
            let path = format!("{out_dir}/{folder}/{}.hurl", generate::file_stem(&op.id));
            seen.insert(path.clone());
            let content = generate::hurl_request(&op, &style);
            let new_hash = hash(&content);
            let current = fs::read_to_string(root.join(&path)).ok();
            let previous = lock.files.get(&path);
            let is_accepted = accepted.iter().any(|a| a.replace('\\', "/") == path);
            let action = match (current.as_deref(), previous) {
                (None, Some(_)) => Action::Deleted,
                (None, None) => Action::Create,
                (Some(text), Some(prev)) if hash(text) == prev.hash => {
                    if prev.hash == new_hash {
                        Action::Unchanged
                    } else {
                        Action::Update
                    }
                }
                (Some(text), _) if hash(text) == new_hash => Action::Unchanged,
                (Some(_), Some(prev)) if prev.hash == new_hash => Action::Edited,
                (Some(_), _) if is_accepted => Action::Edited,
                (Some(_), _) => Action::Conflict,
            };
            // The lock keeps the hash of what is on disk when sync owns it, and the last
            // generated hash for edited files, so a later schema change is noticed.
            let lock_hash = match action {
                Action::Edited if is_accepted => new_hash.clone(),
                Action::Edited | Action::Deleted => {
                    previous.map(|p| p.hash.clone()).unwrap_or(new_hash.clone())
                }
                Action::Conflict => previous.map(|p| p.hash.clone()).unwrap_or(new_hash.clone()),
                _ => new_hash.clone(),
            };
            new_lock.files.insert(
                path.clone(),
                LockEntry {
                    source: source.name.clone(),
                    operation: op.id.clone(),
                    hash: lock_hash,
                },
            );
            changes.push(Change {
                path: path.clone(),
                action,
                source: Some(source.name.clone()),
                operation: Some(op.id.clone()),
                content: matches!(action, Action::Create | Action::Update | Action::Conflict)
                    .then_some(content),
            });

            let stem = format!(
                "{}.{}",
                generate::file_stem(&source.name),
                generate::file_stem(&op.id)
            );
            let mut record = json!({
                "id": op.id, "source": source.name, "method": op.method, "path": op.path,
                "file": path, "tags": op.tags, "deprecated": op.deprecated,
                "parameters": op.parameters.iter().map(|p| json!({
                    "name": p.name, "in": p.location, "required": p.required, "schema": p.schema,
                    "description": p.description,
                })).collect::<Vec<_>>(),
                "security": op.security.iter().map(security_json).collect::<Vec<_>>(),
            });
            if let Some(s) = &op.summary {
                record["summary"] = json!(s);
            }
            if let Some(body) = &op.request {
                let file = format!("{SCHEMA_DIR}/{stem}.request.schema.json");
                schemas.insert(
                    file.clone(),
                    pretty(&generate::schema_file(
                        &op,
                        &body.schema,
                        &body.content_type,
                        None,
                    )),
                );
                record["request"] = json!({ "contentType": body.content_type, "schema": file.trim_start_matches(".hurl/schemas/"), "required": body.required });
            }
            let mut responses = serde_json::Map::new();
            for r in &op.responses {
                let mut entry = json!({ "contentType": r.content_type });
                if let (Some(schema), Some(ct)) = (&r.schema, &r.content_type) {
                    let file = format!(
                        "{SCHEMA_DIR}/{stem}.{}.schema.json",
                        generate::file_stem(&r.status)
                    );
                    schemas.insert(
                        file.clone(),
                        pretty(&generate::schema_file(&op, schema, ct, Some(&r.status))),
                    );
                    entry["schema"] = json!(file.trim_start_matches(".hurl/schemas/"));
                }
                responses.insert(r.status.clone(), entry);
            }
            record["responses"] = Value::Object(responses);
            operations.push(record);
        }
        // Operations that were synced before and are gone now.
        for (path, entry) in lock
            .files
            .iter()
            .filter(|(p, e)| e.source == source.name && !seen.contains(*p))
        {
            if root.join(path).exists() {
                // Stays in the lock, so it is reported until the file is deleted.
                new_lock.files.insert(path.clone(), entry.clone());
                changes.push(Change {
                    path: path.clone(),
                    action: Action::Removed,
                    source: Some(source.name.clone()),
                    operation: Some(entry.operation.clone()),
                    content: None,
                });
            }
        }
    }
    // Sources no longer configured: their requests are reported like removed operations.
    for (path, entry) in lock
        .files
        .iter()
        .filter(|(_, e)| !sources.iter().any(|s| s.name == e.source))
    {
        if root.join(path).exists() {
            new_lock.files.insert(path.clone(), entry.clone());
            changes.push(Change {
                path: path.clone(),
                action: Action::Removed,
                source: Some(entry.source.clone()),
                operation: Some(entry.operation.clone()),
                content: None,
            });
        }
    }

    let source_info_for_plan = source_info.clone();
    for info in &mut source_info {
        if let Some(o) = info.as_object_mut() {
            o.remove("authVariables");
        }
    }
    // Files sync owns.
    let mut owned: Vec<(String, String)> = schemas.into_iter().collect();
    if !synced_sources.is_empty() || !operations.is_empty() {
        let mut ops_doc = json!({
            "$schema": "https://raw.githubusercontent.com/schroeder247/hurl-tools/main/editors/vscode/schemas/hurl.operations.schema.json",
            "version": FORMAT_VERSION,
            "generator": concat!("hurl-tools ", env!("CARGO_PKG_VERSION")),
            "sources": source_info,
            "operations": operations,
        });
        // Operations of sources that failed to load stay as they were.
        let old = fs::read_to_string(root.join(OPERATIONS))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if let Some(old) = old {
            let failed = |o: &Value| {
                o["source"].as_str().is_some_and(|s| {
                    sources.iter().any(|x| x.name == s) && !synced_sources.contains(s)
                })
            };
            for key in ["operations", "sources"] {
                let kept: Vec<Value> = old[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|o| {
                        failed(o) || (key == "sources" && failed(&json!({ "source": o["name"] })))
                    })
                    .cloned()
                    .collect();
                if let Some(list) = ops_doc[key].as_array_mut() {
                    list.extend(kept);
                }
            }
        }
        owned.push((OPERATIONS.to_string(), pretty(&ops_doc)));
    }
    owned.push((
        LOCK.to_string(),
        pretty(&serde_json::to_value(&new_lock).unwrap_or(json!({}))),
    ));
    for (path, content) in owned {
        let same =
            fs::read_to_string(root.join(&path)).is_ok_and(|t| t.replace("\r\n", "\n") == content);
        changes.push(Change {
            path,
            action: if same {
                Action::Unchanged
            } else {
                Action::Write
            },
            source: None,
            operation: None,
            content: (!same).then_some(content),
        });
    }
    // Generated schemas no operation uses any more (from sources that synced).
    if let Ok(entries) = fs::read_dir(root.join(SCHEMA_DIR)) {
        for e in entries.flatten() {
            let path = format!("{SCHEMA_DIR}/{}", e.file_name().to_string_lossy());
            let source = path
                .trim_start_matches(&format!("{SCHEMA_DIR}/"))
                .split('.')
                .next()
                .unwrap_or("")
                .to_string();
            let failed = sources.iter().any(|s| {
                generate::file_stem(&s.name) == source && !synced_sources.contains(&s.name)
            });
            if !failed && !changes.iter().any(|c| c.path == path) {
                changes.push(Change {
                    path,
                    action: Action::Delete,
                    source: None,
                    operation: None,
                    content: None,
                });
            }
        }
    }

    // operations.json keeps only what it records; the plan also carries auth variables.
    Plan {
        version: FORMAT_VERSION,
        root: rel(root),
        changes,
        errors,
        warnings,
        sources: source_info_for_plan,
    }
}

/// The value the project gives `var` (in .hurl/.env, .env.local or settings variables),
/// `Some("")` when it is defined some other way, or `None`.
fn defined(root: &Path, var: &str) -> Option<String> {
    let files = [root.join(".hurl/.env"), root.join(".hurl/.env.local")];
    if let Some(v) = hurl_runner::hooks::read_dotenv_files(&files).get(var) {
        return Some(v.as_str().unwrap_or_default().to_string());
    }
    if std::env::var(format!("HURL_{var}")).is_ok() {
        return Some(String::new());
    }
    let settings = fs::read_to_string(root.join(".hurl/settings.json")).unwrap_or_default();
    let settings: Value = serde_json::from_str(&strip_jsonc(&settings)).unwrap_or(Value::Null);
    if let Some(v) = settings.pointer(&format!("/variables/inline/{var}")) {
        return Some(v.as_str().unwrap_or_default().to_string());
    }
    settings["profiles"]
        .as_object()
        .into_iter()
        .flatten()
        .any(|(_, p)| p.pointer(&format!("/variables/{var}")).is_some())
        .then(String::new)
}

/// The variable a source's requests use for the base URL. A source being added keeps
/// `host` unless something else already uses it: another source, or a value that isn't
/// this API's server. Then it gets `<name>_host`, so its requests never hit another API.
fn host_variable(root: &Path, source: &Source, all: &[Source], server: Option<&str>) -> String {
    if let Some(v) = &source.host_variable {
        return v.clone();
    }
    if !source.new {
        return "host".into();
    }
    let shared = all
        .iter()
        .any(|o| o.name != source.name && o.host_variable.as_deref().unwrap_or("host") == "host");
    let taken =
        defined(root, "host").is_some_and(|v| server.is_none_or(|s| v.trim_end_matches('/') != s));
    if shared || taken {
        format!(
            "{}_host",
            generate::var_name(&source.name)
                .to_ascii_lowercase()
                .replace('-', "_")
        )
    } else {
        "host".into()
    }
}

fn security_json(s: &spec::Security) -> Value {
    use spec::Security::*;
    match s {
        Bearer => json!({ "type": "bearer" }),
        Basic => json!({ "type": "basic" }),
        ApiKeyHeader(n) => json!({ "type": "apiKey", "in": "header", "name": n }),
        ApiKeyQuery(n) => json!({ "type": "apiKey", "in": "query", "name": n }),
        ApiKeyCookie(n) => json!({ "type": "apiKey", "in": "cookie", "name": n }),
    }
}

fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// Writes a plan's Create, Update, Write and Delete changes.
pub fn apply(root: &Path, plan: &Plan) -> Result<()> {
    for c in &plan.changes {
        let path = root.join(&c.path);
        match c.action {
            Action::Create | Action::Update | Action::Write => {
                if let Some(dir) = path.parent() {
                    fs::create_dir_all(dir)?;
                }
                fs::write(&path, c.content.as_deref().unwrap_or(""))
                    .with_context(|| format!("Could not write {}", c.path))?;
                tracing::info!(path = %c.path, action = ?c.action, "sync wrote");
            }
            Action::Delete => {
                let _ = fs::remove_file(&path);
            }
            _ => {}
        }
    }
    Ok(())
}

/// The project root: the nearest folder, from `start` up, that has a `.hurl/` folder.
pub fn find_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|d| d.join(".hurl").is_dir())
        .map(Path::to_path_buf)
}

/// Adds a source to `.hurl/settings.json` (creating it if needed), keeping the rest.
pub fn add_source(root: &Path, source: &Source) -> Result<()> {
    let file = root.join(".hurl/settings.json");
    let text = fs::read_to_string(&file).unwrap_or_else(|_| "{}".into());
    let mut settings: Value = serde_json::from_str(&strip_jsonc(&text))
        .with_context(|| format!("{} is not valid JSON", file.display()))?;
    if !settings.is_object() {
        settings = json!({});
    }
    let sources = settings
        .as_object_mut()
        .unwrap()
        .entry("sync")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("\"sync\" in settings.json is not an object")?
        .entry("sources")
        .or_insert_with(|| json!([]));
    let list = sources
        .as_array_mut()
        .context("\"sync.sources\" is not a list")?;
    list.retain(|s| s.get("name").and_then(Value::as_str) != Some(source.name.as_str()));
    list.push(serde_json::to_value(source)?);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(&file, pretty(&settings))?;
    Ok(())
}

/// A source name from a file name or URL: `petstore` for `.../petstore.yaml`. Generic
/// parts (`openapi.json`, `v3`, `api`, `master`, a file host) are skipped, so
/// `https://petstore3.swagger.io/api/v3/openapi.json` gives `petstore3` and
/// `https://raw.githubusercontent.com/stripe/openapi/master/openapi/spec3.json` gives
/// `stripe`.
pub fn name_from(from: &str) -> String {
    fn generic(part: &str) -> bool {
        let p = part.to_ascii_lowercase();
        let versioned = |prefix: &str| {
            p.strip_prefix(prefix).is_some_and(|rest| {
                rest.chars()
                    .all(|c| c.is_ascii_digit() || c == '-' || c == '.')
            })
        };
        p.is_empty()
            || versioned("v")
            || versioned("spec")
            || versioned("specs")
            || versioned("openapi")
            || versioned("swagger")
            || matches!(
                p.as_str(),
                "openapi-spec"
                    | "api-docs"
                    | "apidocs"
                    | "api"
                    | "apis"
                    | "doc"
                    | "docs"
                    | "latest"
                    | "master"
                    | "main"
                    | "raw"
                    | "www"
                    | "githubusercontent"
                    | "operation"
                    | "description"
                    | "descriptions"
                    | "public"
                    | "static"
                    | "assets"
                    | "refs"
                    | "heads"
                    | "json"
                    | "yaml"
                    | "com"
                    | "org"
                    | "io"
                    | "net"
                    | "dev"
                    | "co"
                    | "app"
                    | "gist"
                    | "cdn"
                    | "jsdelivr"
                    | "gh"
                    | "unpkg"
                    | "schema"
                    | "schemas"
                    | "definition"
                    | "definitions"
            )
    }
    let slug = |part: &str| generate::file_stem(&part.replace('.', "-"));
    let strip_ext = |file: &str| -> String {
        let lower = file.to_ascii_lowercase();
        [".json", ".yaml", ".yml"]
            .iter()
            .find(|ext| lower.ends_with(*ext))
            .map(|ext| file[..file.len() - ext.len()].to_string())
            .unwrap_or_else(|| file.to_string())
    };
    let url = from.split(['?', '#']).next().unwrap_or(from);
    let (host, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/').unwrap_or((rest, "")),
        None => ("", url),
    };
    let mut parts: Vec<String> = path
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .map(|p| p.to_string())
        .collect();
    if let Some(last) = parts.last_mut() {
        *last = strip_ext(last);
    }
    // The file, then its folders from the nearest up, then the host's names.
    let mut candidates: Vec<String> = parts.iter().rev().cloned().collect();
    let host = host.split(':').next().unwrap_or(host);
    candidates.extend(host.split('.').map(str::to_string));
    candidates
        .iter()
        .find(|c| !generic(c) && !generic(&slug(c)))
        .map(|c| slug(c))
        .unwrap_or_else(|| "api".into())
}

/// Options of `hurl-tools sync`.
pub struct Options {
    pub root: Option<PathBuf>,
    pub from: Option<String>,
    pub name: Option<String>,
    pub save: bool,
    pub check: bool,
    pub dry_run: bool,
    pub json: bool,
    /// Skip URL and command sources (for background drift checks).
    pub offline: bool,
    /// Requests whose conflict is resolved by keeping the local version.
    pub accept: Vec<String>,
    /// Headers for downloading --from (`Name: value`, `{{secret}}` allowed).
    pub headers: Vec<String>,
}

/// Runs `hurl-tools sync`; returns the process exit code.
pub fn run(opts: Options) -> Result<i32> {
    let cwd = std::env::current_dir().context("reading the working directory")?;
    let root = match &opts.root {
        Some(r) => r.clone(),
        None => find_root(&cwd).unwrap_or(cwd),
    };
    tracing::debug!(root = %root.display(), from = ?opts.from, check = opts.check, dry_run = opts.dry_run, "sync started");
    let mut sources = configured_sources(&root)?;
    if let Some(from) = &opts.from {
        let name = opts.name.clone().unwrap_or_else(|| name_from(from));
        let existing = sources.iter().find(|s| s.name == name).cloned();
        let headers = parse_headers(&opts.headers)?;
        // An existing source keeps its settings (host variable, headers, output).
        let source = match existing {
            Some(mut s) => {
                s.from = Some(from.clone());
                s.command = None;
                if headers.is_some() {
                    s.headers = headers;
                }
                s
            }
            None => Source {
                name,
                from: Some(from.clone()),
                command: None,
                output: None,
                host_variable: None,
                headers,
                new: true,
            },
        };
        sources.retain(|s| s.name != source.name);
        sources.push(source);
    }
    if sources.is_empty() && opts.check {
        // Nothing to drift from: a CI step that checks every project passes for one without sources.
        eprintln!(
            "No API descriptions to check (none under \"sync.sources\" in .hurl/settings.json)."
        );
        return Ok(0);
    }
    if sources.is_empty() {
        bail!("No API descriptions to sync. Add one with `hurl-tools sync --from <openapi.json|url> --save`, or list them under \"sync.sources\" in .hurl/settings.json.");
    }
    // With --from, only that source is read; the others keep what the last sync wrote.
    let only = opts
        .from
        .as_ref()
        .map(|_| sources.last().unwrap().name.clone());
    let plan = plan_accepting(&root, &sources, &opts.accept, |s| {
        only.as_ref().is_some_and(|o| *o != s.name) || (opts.offline && !s.is_local())
    });
    // A new source keeps the host variable the plan chose for it.
    for s in sources.iter_mut().filter(|s| s.new) {
        let chosen = plan
            .sources
            .iter()
            .find(|x| x["name"] == s.name.as_str())
            .and_then(|x| x["hostVariable"].as_str());
        if let Some(v) = chosen.filter(|v| *v != "host") {
            s.host_variable = Some(v.to_string());
        }
    }
    if opts.save && !opts.dry_run && !opts.check {
        if let Some(s) = sources.last().filter(|_| opts.from.is_some()) {
            add_source(&root, s)?;
        }
    }
    if !opts.dry_run && !opts.check {
        apply(&root, &plan)?;
        if !opts.json {
            seed_hosts(&root, &sources, &only);
        }
    }
    if opts.json {
        println!("{}", serde_json::to_string(&plan)?);
    } else {
        print_summary(&plan, opts.dry_run || opts.check);
    }
    // A description that could not be read is not drift: CI should tell them apart.
    Ok(if !plan.errors.is_empty() {
        2
    } else if opts.check && plan.drifted() {
        1
    } else {
        0
    })
}

/// `--header "Name: value"` flags as a source's headers.
fn parse_headers(flags: &[String]) -> Result<Option<BTreeMap<String, String>>> {
    if flags.is_empty() {
        return Ok(None);
    }
    let mut out = BTreeMap::new();
    for h in flags {
        let Some((name, value)) = h.split_once(':') else {
            bail!("--header {h:?}: expected \"Name: value\"");
        };
        out.insert(name.trim().to_string(), value.trim().to_string());
    }
    Ok(Some(out))
}

/// After a sync from the terminal, sets each source's base URL variable in `.hurl/.env`
/// when the project defines it nowhere yet. Existing values are never changed.
fn seed_hosts(root: &Path, sources: &[Source], only: &Option<String>) {
    let Some(doc) = fs::read_to_string(root.join(OPERATIONS))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return;
    };
    let env = root.join(".hurl/.env");
    let settings = fs::read_to_string(root.join(".hurl/settings.json")).unwrap_or_default();
    for s in sources
        .iter()
        .filter(|s| only.as_ref().is_none_or(|o| *o == s.name))
    {
        let var = s.host_variable.as_deref().unwrap_or("host");
        let Some(server) = doc["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| x["name"] == s.name.as_str())
            .and_then(|x| x["server"].as_str())
        else {
            continue;
        };
        if !(server.starts_with("http://") || server.starts_with("https://"))
            || server.contains('{')
        {
            continue;
        }
        let files = [env.clone(), root.join(".hurl/.env.local")];
        let defined = hurl_runner::hooks::read_dotenv_files(&files).contains_key(var)
            || std::env::var(format!("HURL_{var}")).is_ok()
            || settings_defines(&settings, var);
        if defined {
            continue;
        }
        let mut text = fs::read_to_string(&env).unwrap_or_default();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("{var}={server}\n"));
        if fs::create_dir_all(root.join(".hurl")).is_ok() && fs::write(&env, text).is_ok() {
            println!("Set {var}={server} in .hurl/.env");
        }
    }
}

/// Whether settings.json gives `var` a value: in `variables.inline` or a profile's
/// `variables` (not just mentions it, as a source's `hostVariable` does).
fn settings_defines(settings: &str, var: &str) -> bool {
    let Ok(doc) = serde_json::from_str::<Value>(settings) else {
        return false;
    };
    doc["variables"]["inline"].get(var).is_some()
        || doc["profiles"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, p)| p["variables"].get(var).is_some())
}

fn print_summary(plan: &Plan, preview: bool) {
    let count = |a: Action| {
        plan.changes
            .iter()
            .filter(|c| c.action == a && c.operation.is_some())
            .count()
    };
    let verb = if preview { "would be" } else { "" };
    for (action, label) in [
        (Action::Create, "created"),
        (Action::Update, "updated"),
        (Action::Unchanged, "unchanged"),
        (Action::Edited, "kept (edited)"),
        (Action::Conflict, "edited and changed upstream (review)"),
        (Action::Removed, "no longer in the description"),
        (Action::Deleted, "deleted locally (not recreated)"),
    ] {
        let n = count(action);
        if n > 0 {
            let verb = if matches!(action, Action::Create | Action::Update) {
                verb
            } else {
                ""
            };
            println!(
                "{n:>4} request{} {verb}{}{label}",
                if n == 1 { "" } else { "s" },
                if verb.is_empty() { "" } else { " " }
            );
        }
    }
    for c in plan
        .changes
        .iter()
        .filter(|c| matches!(c.action, Action::Conflict | Action::Removed))
    {
        println!("  {:?}: {}", c.action, c.path);
    }
    // Schemas and the operation index change without any request changing.
    let schemas: Vec<&Change> = plan
        .changes
        .iter()
        .filter(|c| {
            c.operation.is_none()
                && c.path != LOCK
                && matches!(c.action, Action::Write | Action::Delete)
        })
        .collect();
    if !schemas.is_empty() {
        let verb = if preview { "would change" } else { "changed" };
        println!(
            "{:>4} schema file{} {verb}",
            schemas.len(),
            if schemas.len() == 1 { "" } else { "s" }
        );
        for c in schemas {
            let what = if c.action == Action::Delete {
                "delete"
            } else if fs::metadata(Path::new(&plan.root).join(&c.path)).is_ok() {
                "update"
            } else {
                "create"
            };
            println!("  {what}: {}", c.path);
        }
    }
    for w in &plan.warnings {
        eprintln!("warning: {w}");
    }
    for e in &plan.errors {
        eprintln!("error: {e}");
    }
}

#[cfg(test)]
mod tests;
