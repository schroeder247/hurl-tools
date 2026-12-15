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
            fetch(from)?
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

/// Downloads a description with libcurl (already linked for Hurl), honouring proxy
/// environment variables.
fn fetch(url: &str) -> Result<String> {
    let mut body = Vec::new();
    let mut easy = curl::easy::Easy::new();
    easy.url(url)?;
    easy.follow_location(true)?;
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
        source_info.push(json!({
            "name": source.name,
            "title": doc.pointer("/info/title"),
            "version": doc.pointer("/info/version"),
            "server": spec::server_url(&doc),
            "hostVariable": source.host_variable.as_deref().unwrap_or("host"),
        }));
        let style = generate::Style {
            source: &source.name,
            host_var: source.host_variable.as_deref().unwrap_or("host"),
        };
        let out_dir = source.output();
        let mut seen = BTreeSet::new();
        for op in spec::operations(&doc) {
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

    Plan {
        version: FORMAT_VERSION,
        root: rel(root),
        changes,
        errors,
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

/// A source name from a file name or URL: `petstore` for `.../petstore.yaml`.
pub fn name_from(from: &str) -> String {
    let last = from
        .trim_end_matches('/')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("api");
    let file = last.split('?').next().unwrap_or(last);
    let lower = file.to_ascii_lowercase();
    let stem = [".json", ".yaml", ".yml"]
        .iter()
        .find(|ext| lower.ends_with(*ext))
        .map(|ext| &file[..file.len() - ext.len()])
        .unwrap_or(file);
    let stem = generate::file_stem(&stem.replace('.', "-"));
    if matches!(
        stem.as_str(),
        "openapi" | "swagger" | "api-docs" | "v3" | "v2" | "operation"
    ) {
        "api".into()
    } else {
        stem
    }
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
}

/// Runs `hurl-tools sync`; returns the process exit code.
pub fn run(opts: Options) -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let root = match &opts.root {
        Some(r) => r.clone(),
        None => find_root(&cwd).unwrap_or(cwd),
    };
    let mut sources = configured_sources(&root)?;
    if let Some(from) = &opts.from {
        let source = Source {
            name: opts.name.clone().unwrap_or_else(|| name_from(from)),
            from: Some(from.clone()),
            command: None,
            output: None,
            host_variable: None,
        };
        if opts.save && !opts.dry_run && !opts.check {
            add_source(&root, &source)?;
        }
        sources.retain(|s| s.name != source.name);
        sources.push(source);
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
    if !opts.dry_run && !opts.check {
        apply(&root, &plan)?;
    }
    if opts.json {
        println!("{}", serde_json::to_string(&plan)?);
    } else {
        print_summary(&plan, opts.dry_run || opts.check);
    }
    Ok(if opts.check && plan.drifted() {
        1
    } else if !plan.errors.is_empty() {
        2
    } else {
        0
    })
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
    for e in &plan.errors {
        eprintln!("error: {e}");
    }
}

#[cfg(test)]
mod tests;
