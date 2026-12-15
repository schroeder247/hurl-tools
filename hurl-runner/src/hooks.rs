//! Runs `.hurl` files whose requests have JavaScript hooks.
//!
//! Hooks are bound with comments right above a request:
//!
//! ```hurl
//! # @before auth.js
//! # @after checks/users.js
//! GET {{host}}/users
//! ```
//!
//! or for every request in `.hurl/settings.json` (`"scripts": {"before": ["auth.js"]}`).
//! A file with hooks runs one request at a time through the embedded Hurl CLI, so a
//! `before` hook can set variables the request uses, and an `after` hook sees its response.
//! Captures, hook variables and cookies carry from one request to the next, and the
//! per-request reports are merged so the rest of hurl-runner sees one result per file.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use hurl_script::{Header, HookInput, Phase, RequestInfo, ResponseInfo, ScriptHost, StepInfo};
use serde::Deserialize;
use serde_json::Value;

/// Hooks for every request, from `.hurl/settings.json`.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ScriptsConfig {
    #[serde(default)]
    pub before: Vec<String>,
    #[serde(default)]
    pub after: Vec<String>,
    /// Per-hook time limit in milliseconds.
    #[serde(default, rename = "timeoutMs", alias = "timeout_ms")]
    pub timeout_ms: Option<u64>,
}

/// A hook bound to a request, and the line its binding is on (for reporting failures).
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub script: String,
    pub line: u32,
}

/// A request in a `.hurl` file and its hooks.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryHooks {
    pub index: u32,
    pub line: u32,
    pub method: String,
    pub url: String,
    /// From a `# @name <name>` comment above the request; hooks reach it as `steps[name]`.
    pub name: Option<String>,
    pub before: Vec<Binding>,
    pub after: Vec<Binding>,
}

/// Hurl's parse error for `content`, as Hurl prints it (`line:column`, the source line and
/// what was expected), or `None` if the file parses.
pub fn parse_error(content: &str) -> Option<String> {
    use hurl_core::error::DisplaySourceError;
    let e = hurl_core::parser::parse_hurl_file(content).err()?;
    let lines: Vec<&str> = content.lines().collect();
    Some(format!(
        "{} at line {}, column {}\n{}",
        e.description(),
        e.pos.line,
        e.pos.column,
        e.message(&lines).to_string(hurl_core::text::Format::Plain)
    ))
}

/// Finds each request in `content` and the `# @before` / `# @after` comments right above it,
/// then adds the hooks from settings. Returns `None` if the file does not parse.
pub fn entry_hooks(content: &str, settings: &ScriptsConfig) -> Option<Vec<EntryHooks>> {
    let file = hurl_core::parser::parse_hurl_file(content).ok()?;
    let lines: Vec<&str> = content.lines().collect();
    let mut out = Vec::new();
    for (i, entry) in file.entries.iter().enumerate() {
        let line = entry.request.url.source_info.start.line as u32;
        let text = lines.get(line as usize - 1).copied().unwrap_or("").trim();
        let mut parts = text.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let url = parts.next().unwrap_or("").to_string();

        let mut before: Vec<Binding> = settings
            .before
            .iter()
            .map(|s| Binding {
                script: s.clone(),
                line,
            })
            .collect();
        let mut after: Vec<Binding> = settings
            .after
            .iter()
            .map(|s| Binding {
                script: s.clone(),
                line,
            })
            .collect();
        // Walk up through the comment block directly above the request.
        let mut own_before = Vec::new();
        let mut own_after = Vec::new();
        let mut name = None;
        let mut l = line as usize - 1;
        while l > 0 {
            let above = lines[l - 1].trim();
            if !above.starts_with('#') {
                break;
            }
            let directive = above.trim_start_matches('#').trim();
            if let Some(script) = directive.strip_prefix("@before") {
                own_before.push(Binding {
                    script: script.trim().to_string(),
                    line: l as u32,
                });
            } else if let Some(script) = directive.strip_prefix("@after") {
                own_after.push(Binding {
                    script: script.trim().to_string(),
                    line: l as u32,
                });
            } else if let Some(n) = directive.strip_prefix("@name ") {
                name = Some(n.trim().to_string()).filter(|n| !n.is_empty());
            }
            l -= 1;
        }
        own_before.reverse();
        own_after.reverse();
        before.extend(own_before.into_iter().filter(|b| !b.script.is_empty()));
        after.extend(own_after.into_iter().filter(|b| !b.script.is_empty()));
        out.push(EntryHooks {
            index: i as u32 + 1,
            line,
            method,
            url,
            name,
            before,
            after,
        });
    }
    Some(out)
}

/// True if any request in the file has a hook.
pub fn has_hooks(entries: &[EntryHooks]) -> bool {
    entries
        .iter()
        .any(|e| !e.before.is_empty() || !e.after.is_empty())
}

/// What a scripted run needs from the runner.
#[derive(Debug, Clone)]
pub struct ScriptedRun {
    /// Hurl arguments for the file without input files, `--from-entry`, `--to-entry` or report options.
    pub base_args: Vec<String>,
    pub report_dir: PathBuf,
    pub host: ScriptHost,
    /// Variables a hook sees at the start (env files and settings).
    pub vars: BTreeMap<String, Value>,
    pub secrets: BTreeMap<String, String>,
    pub profile: Option<String>,
    pub from_entry: Option<u32>,
    pub to_entry: Option<u32>,
    /// Suppress response output (the caller wants structured results only).
    pub quiet: bool,
    /// Run Hurl in a child process with stdout discarded, for callers whose stdout carries
    /// a protocol (the debug adapter).
    pub isolated: bool,
}

/// The outcome of one request run by an [`EntryRunner`].
#[derive(Debug, Clone)]
pub struct EntryOutcome {
    /// Hurl's exit code for the request, combined with hook results (4: a hook test failed,
    /// 3: a before hook threw and the request did not run).
    pub exit_code: i32,
    /// The request's entry in Hurl's JSON report, with hook failures added as asserts.
    pub report_entry: Option<Value>,
    pub response: Option<ResponseInfo>,
    /// Captures of this request.
    pub captures: Vec<(String, Value)>,
    /// Hook failures: (line of the binding, message).
    pub failures: Vec<(u32, String)>,
    /// Console output of the hooks: (script, level, message), secrets redacted.
    pub logs: Vec<(String, String, String)>,
    /// One record per hook call, as cached under `hooks` (see [`hook_record`]).
    pub hooks: Vec<Value>,
}

impl EntryOutcome {
    /// Hurl stops a file at a runtime error; later requests should not run.
    pub fn stops_file(&self) -> bool {
        self.exit_code != 0 && self.exit_code != 4
    }
}

/// Runs the requests of one file one at a time, with hooks, carrying captures, hook
/// variables and cookies from one request to the next. hurl-runner uses it for files with
/// hooks, and the debug adapter uses it to step through any file.
pub struct EntryRunner {
    run: ScriptedRun,
    file: PathBuf,
    entries: Vec<EntryHooks>,
    report: PathBuf,
    jar: PathBuf,
    start: usize,
    vars: BTreeMap<String, Value>,
    dynamic: BTreeMap<String, Value>,
    /// Latest data of each request of the file, for `steps` in hooks.
    steps: BTreeMap<u32, StepInfo>,
}

impl EntryRunner {
    pub fn new(run: ScriptedRun, file: &Path, entries: Vec<EntryHooks>) -> Self {
        let report = run.report_dir.join("report.json");
        let start = read_report(&report).len();
        let steps = cached_steps(file, &entries);
        Self {
            file: file.to_path_buf(),
            steps,
            entries,
            jar: run.report_dir.join(format!("cookies-{start}.txt")),
            report,
            start,
            vars: run.vars.clone(),
            dynamic: BTreeMap::new(),
            run,
        }
    }

    pub fn entries(&self) -> &[EntryHooks] {
        &self.entries
    }

    /// Variables set while running this file: captures and values hooks set.
    pub fn dynamic_variables(&self) -> &BTreeMap<String, Value> {
        &self.dynamic
    }

    /// Variables a hook or the next request would see now.
    pub fn variables(&self) -> &BTreeMap<String, Value> {
        &self.vars
    }

    /// Runs the request with 1-based `index`; `last` controls whether its body is printed.
    pub fn run_entry(&mut self, index: u32, last: bool) -> Result<EntryOutcome> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.index == index)
            .cloned()
            .with_context(|| format!("no request {index} in {}", self.file.display()))?;
        let request = RequestInfo {
            file: self.file.display().to_string(),
            index: entry.index,
            line: entry.line,
            method: entry.method.clone(),
            url: entry.url.clone(),
        };
        let mut failures: Vec<(u32, String)> = Vec::new();
        let mut logs: Vec<(String, String, String)> = Vec::new();
        let mut before_threw = false;
        let mut hooks: Vec<Value> = Vec::new();
        let mut steps: Vec<StepInfo> = self.steps.values().cloned().collect();

        for b in &entry.before {
            match call(
                &self.run,
                b,
                Phase::Before,
                &request,
                None,
                (&self.vars, &steps),
                &mut logs,
            ) {
                Ok(out) => {
                    hooks.push(hook_record(Phase::Before, b, Ok(&out), &self.run.secrets));
                    absorb(&mut self.vars, &mut self.dynamic, out.vars);
                    failures.extend(
                        out.tests
                            .iter()
                            .filter(|t| !t.passed)
                            .map(|t| (b.line, test_message(&b.script, t))),
                    );
                }
                Err(e) => {
                    hooks.push(hook_record(Phase::Before, b, Err(&e), &self.run.secrets));
                    before_threw = true;
                    failures.push((b.line, format!("{}: {e:#}", b.script)));
                }
            }
        }
        if before_threw {
            // The request would run with missing variables: record the failure instead.
            record_hook_only_failure(&self.report, &self.file, &entry, &failures)?;
            let entry_json = attach_hooks_to_last(&self.report, &hooks)?;
            return Ok(EntryOutcome {
                exit_code: 3,
                report_entry: entry_json,
                response: None,
                captures: vec![],
                failures,
                logs,
                hooks,
            });
        }

        let mut args = self.run.base_args.clone();
        args.extend([
            "--report-json".into(),
            self.run.report_dir.display().to_string(),
        ]);
        if self.jar.exists() {
            args.extend(["--cookie".into(), self.jar.display().to_string()]);
        }
        args.extend(["--cookie-jar".into(), self.jar.display().to_string()]);
        args.extend([
            "--from-entry".into(),
            index.to_string(),
            "--to-entry".into(),
            index.to_string(),
        ]);
        for (name, value) in &self.dynamic {
            args.extend([
                "--variable".into(),
                format!("{name}={}", variable_text(value)),
            ]);
        }
        if self.run.quiet || !last {
            args.push("--no-output".into());
        }
        args.push(self.file.display().to_string());
        let entry_code = if self.run.isolated {
            hurl_embedded::self_command()
                .context("locating the hurl-tools executable")?
                .args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .status()
                .context("running Hurl")?
                .code()
                .unwrap_or(3)
        } else {
            hurl_embedded::exit_code_to_i32(hurl_embedded::run_cli(
                std::iter::once(std::ffi::OsString::from("hurl"))
                    .chain(args.iter().map(std::ffi::OsString::from)),
            ))
        };

        let results = read_report(&self.report);
        let result_entry = results
            .last()
            .and_then(|f| f["entries"].as_array())
            .and_then(|e| e.first())
            .cloned();
        let mut captures = Vec::new();
        if let Some(ref r) = result_entry {
            for c in r["captures"].as_array().into_iter().flatten() {
                if let (Some(name), Some(value)) = (c["name"].as_str(), c.get("value")) {
                    self.vars.insert(name.to_string(), value.clone());
                    self.dynamic.insert(name.to_string(), value.clone());
                    captures.push((name.to_string(), value.clone()));
                }
            }
        }

        let response = result_entry
            .as_ref()
            .and_then(|r| response_info(r, &self.run.report_dir));
        // This request's data, for its own after hooks and for later requests.
        if response.is_some() {
            let step = StepInfo {
                index: entry.index,
                line: entry.line,
                name: entry.name.clone(),
                method: entry.method.clone(),
                url: entry.url.clone(),
                captures: captures.iter().cloned().collect(),
                response: response.clone(),
                from_cache: false,
            };
            self.steps.insert(entry.index, step);
            steps = self.steps.values().cloned().collect();
        }
        if entry_code == 0 || entry_code == 4 {
            for b in &entry.after {
                match call(
                    &self.run,
                    b,
                    Phase::After,
                    &request,
                    response.clone(),
                    (&self.vars, &steps),
                    &mut logs,
                ) {
                    Ok(out) => {
                        hooks.push(hook_record(Phase::After, b, Ok(&out), &self.run.secrets));
                        absorb(&mut self.vars, &mut self.dynamic, out.vars);
                        failures.extend(
                            out.tests
                                .iter()
                                .filter(|t| !t.passed)
                                .map(|t| (b.line, test_message(&b.script, t))),
                        );
                    }
                    Err(e) => {
                        hooks.push(hook_record(Phase::After, b, Err(&e), &self.run.secrets));
                        failures.push((b.line, format!("{}: {e:#}", b.script)))
                    }
                }
            }
        }
        if !failures.is_empty() {
            add_failures_to_last(&self.report, &failures)?;
        }
        let report_entry = attach_hooks_to_last(&self.report, &hooks)?;

        let hook_code = if failures.is_empty() { 0 } else { 4 };
        Ok(EntryOutcome {
            exit_code: worst(entry_code, hook_code),
            report_entry,
            response,
            captures,
            failures,
            logs,
            hooks,
        })
    }

    /// Merges the per-request results into one result for the file in the report.
    pub fn finish(self) -> Result<()> {
        merge_file_results(&self.report, self.start)
    }
}

/// Runs `file` request by request with its hooks. Returns Hurl's exit code for the file
/// (4 when a hook test fails, 3 when a hook throws).
pub fn run_file(run: ScriptedRun, file: &Path, entries: &[EntryHooks]) -> Result<i32> {
    let from = run.from_entry.unwrap_or(1).max(1);
    let to = run
        .to_entry
        .unwrap_or(entries.len() as u32)
        .min(entries.len() as u32);
    let mut runner = EntryRunner::new(run, file, entries.to_vec());
    let mut code = 0;
    for index in from..=to {
        let outcome = runner.run_entry(index, index == to)?;
        for (script, level, message) in &outcome.logs {
            eprintln!("[{script} {level}] {message}");
        }
        code = worst(code, outcome.exit_code);
        if outcome.stops_file() {
            break;
        }
    }
    runner.finish()?;
    Ok(code)
}

fn call(
    run: &ScriptedRun,
    binding: &Binding,
    phase: Phase,
    request: &RequestInfo,
    response: Option<ResponseInfo>,
    (vars, steps): (&BTreeMap<String, Value>, &[StepInfo]),
    logs: &mut Vec<(String, String, String)>,
) -> Result<hurl_script::HookOutput> {
    let input = HookInput {
        phase,
        request: request.clone(),
        response,
        vars: vars.clone(),
        secrets: run.secrets.clone(),
        profile: run.profile.clone(),
        steps: steps.to_vec(),
    };
    let out = run.host.run(Path::new(&binding.script), &input)?;
    logs.extend(
        out.logs
            .iter()
            .map(|l| (binding.script.clone(), l.level.clone(), l.message.clone())),
    );
    Ok(out)
}

fn absorb(
    vars: &mut BTreeMap<String, Value>,
    dynamic: &mut BTreeMap<String, Value>,
    set: BTreeMap<String, Value>,
) {
    for (k, v) in set {
        vars.insert(k.clone(), v.clone());
        dynamic.insert(k, v);
    }
}

fn test_message(script: &str, t: &hurl_script::TestOutcome) -> String {
    format!(
        "{script}: test '{}' failed: {}",
        t.name,
        t.message.as_deref().unwrap_or("failed")
    )
}

/// Hurl's own precedence: a runtime error (3) outranks an assert failure (4) only by being first.
fn worst(a: i32, b: i32) -> i32 {
    if a != 0 {
        a
    } else {
        b
    }
}

/// How a variable value is written on Hurl's command line.
fn variable_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn read_report(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

fn write_report(path: &Path, files: &[Value]) -> Result<()> {
    fs::write(path, serde_json::to_string(files)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// Builds the response an `after` hook sees from an entry of Hurl's JSON report.
/// The latest data of each request of `file` from the project's cache, if it has run before.
/// The cache is looked up from the working directory first, then from the nearest folder
/// with a `.hurl` folder, matching where hurl-runner writes it.
fn cached_steps(file: &Path, entries: &[EntryHooks]) -> BTreeMap<u32, StepInfo> {
    let mut roots: Vec<PathBuf> = std::env::current_dir().into_iter().collect();
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        roots
            .first()
            .map(|r| r.join(file))
            .unwrap_or_else(|| file.to_path_buf())
    };
    if let Some(project) = abs.ancestors().skip(1).find(|d| d.join(".hurl").is_dir()) {
        roots.push(project.to_path_buf());
    }
    let cache: Option<crate::HurlFileCache> = roots.iter().find_map(|root| {
        let text = fs::read_to_string(crate::cache_path_for(root, file)).ok()?;
        serde_json::from_str(&text).ok()
    });
    let mut steps = BTreeMap::new();
    for e in cache.map(|c| c.entries).unwrap_or_default() {
        let Some(entry) = entries.iter().find(|h| h.index == e.index) else {
            continue;
        };
        let response = e.response.map(|r| ResponseInfo {
            status: e.status.unwrap_or(0),
            headers: r
                .headers
                .into_iter()
                .map(|h| Header {
                    name: h.name,
                    value: h.value,
                })
                .collect(),
            body: r.body.map(|b| match b {
                Value::String(s) => s,
                other => other.to_string(),
            }),
        });
        steps.insert(
            e.index,
            StepInfo {
                index: e.index,
                line: entry.line,
                name: entry.name.clone(),
                method: entry.method.clone(),
                url: entry.url.clone(),
                captures: e
                    .captures
                    .into_iter()
                    .map(|c| (c.name, Value::String(c.value)))
                    .collect(),
                response,
                from_cache: true,
            },
        );
    }
    steps
}

fn response_info(entry: &Value, report_dir: &Path) -> Option<ResponseInfo> {
    let resp = &entry["calls"].as_array()?.last()?["response"];
    let headers = resp["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| {
            Some(Header {
                name: h["name"].as_str()?.to_string(),
                value: h["value"].as_str()?.to_string(),
            })
        })
        .collect();
    let body = resp["body"]
        .as_str()
        .and_then(|rel| fs::read(report_dir.join(rel)).ok())
        .and_then(|b| String::from_utf8(b).ok());
    Some(ResponseInfo {
        status: resp["status"].as_u64().unwrap_or(0) as u16,
        headers,
        body,
    })
}

/// What one hook call did, for the cache: phase, script, the binding's line, variables
/// it set, its tests, console output and any error. Secret values are replaced by `***`.
fn hook_record(
    phase: Phase,
    binding: &Binding,
    out: std::result::Result<&hurl_script::HookOutput, &anyhow::Error>,
    secrets: &BTreeMap<String, String>,
) -> Value {
    let redact = |text: &str| redact_secrets(text, secrets);
    let phase = match phase {
        Phase::Before => "before",
        Phase::After => "after",
    };
    let mut record = serde_json::json!({
        "phase": phase,
        "script": binding.script,
        "line": binding.line,
    });
    match out {
        Ok(out) => {
            record["vars"] = Value::Object(
                out.vars
                    .iter()
                    .map(|(k, v)| (k.clone(), redact_value(v, secrets)))
                    .collect(),
            );
            record["tests"] = out
                .tests
                .iter()
                .map(|t| serde_json::json!({"name": redact(&t.name), "passed": t.passed, "message": t.message.as_deref().map(redact)}))
                .collect();
            record["logs"] = out
                .logs
                .iter()
                .map(|l| serde_json::json!({"level": l.level, "message": redact(&l.message)}))
                .collect();
        }
        Err(e) => record["error"] = Value::String(redact(&format!("{e:#}"))),
    }
    record
}

pub(crate) fn redact_secrets(text: &str, secrets: &BTreeMap<String, String>) -> String {
    secrets
        .values()
        .filter(|v| !v.is_empty())
        .fold(text.to_string(), |acc, secret| {
            acc.replace(secret.as_str(), "***")
        })
}

pub(crate) fn redact_value(value: &Value, secrets: &BTreeMap<String, String>) -> Value {
    match value {
        Value::String(s) => Value::String(redact_secrets(s, secrets)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| redact_value(v, secrets)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), redact_value(v, secrets)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Stores the hook records on the last entry of the report under `hooks`, and returns
/// that entry.
fn attach_hooks_to_last(report: &Path, hooks: &[Value]) -> Result<Option<Value>> {
    let mut files = read_report(report);
    let entry = files
        .last_mut()
        .and_then(|f| f["entries"].as_array_mut())
        .and_then(|e| e.last_mut());
    let Some(entry) = entry else {
        return Ok(None);
    };
    if !hooks.is_empty() {
        entry["hooks"] = Value::Array(hooks.to_vec());
    }
    let entry = entry.clone();
    if !hooks.is_empty() {
        write_report(report, &files)?;
    }
    Ok(Some(entry))
}

/// Adds hook failures as failed asserts on the last entry of the report.
fn add_failures_to_last(report: &Path, failures: &[(u32, String)]) -> Result<()> {
    let mut files = read_report(report);
    let Some(file) = files.last_mut() else {
        return Ok(());
    };
    file["success"] = Value::Bool(false);
    if let Some(entry) = file["entries"].as_array_mut().and_then(|e| e.last_mut()) {
        let asserts = entry["asserts"].as_array_mut();
        let new = failures
            .iter()
            .map(|(line, message)| serde_json::json!({"line": line, "success": false, "message": message}));
        match asserts {
            Some(a) => a.extend(new),
            None => entry["asserts"] = Value::Array(new.collect()),
        }
    }
    write_report(report, &files)
}

/// Records a request that did not run because its `before` hook failed.
fn record_hook_only_failure(
    report: &Path,
    file: &Path,
    entry: &EntryHooks,
    failures: &[(u32, String)],
) -> Result<Value> {
    let mut files = read_report(report);
    let asserts: Vec<Value> = failures
        .iter()
        .map(|(line, message)| serde_json::json!({"line": line, "success": false, "message": message}))
        .collect();
    let entry_json = serde_json::json!({"index": entry.index, "line": entry.line, "calls": [], "captures": [], "asserts": asserts, "time": 0});
    files.push(serde_json::json!({
        "filename": file.display().to_string(),
        "entries": [entry_json.clone()],
        "success": false,
        "time": 0,
        "cookies": [],
    }));
    write_report(report, &files)?;
    Ok(entry_json)
}

/// Merges the per-request results written since `start` into one result for the file.
fn merge_file_results(report: &Path, start: usize) -> Result<()> {
    let mut files = read_report(report);
    if files.len() <= start + 1 {
        return Ok(());
    }
    let parts: Vec<Value> = files.drain(start..).collect();
    let mut merged = parts[0].clone();
    let mut entries = Vec::new();
    let mut time = 0;
    let mut success = true;
    for p in &parts {
        entries.extend(p["entries"].as_array().cloned().unwrap_or_default());
        time += p["time"].as_u64().unwrap_or(0);
        success &= p["success"].as_bool().unwrap_or(false);
    }
    merged["entries"] = Value::Array(entries);
    merged["time"] = time.into();
    merged["success"] = success.into();
    merged["cookies"] = parts
        .last()
        .map(|p| p["cookies"].clone())
        .unwrap_or(Value::Array(vec![]));
    files.push(merged);
    write_report(report, &files)
}

/// Reads `KEY=value` lines of dotenv files, later files winning.
/// Variables Hurl takes from `HURL_VARIABLE_<name>` environment variables, so hooks see
/// the same values as requests.
pub fn env_variables() -> BTreeMap<String, Value> {
    std::env::vars()
        .filter_map(|(k, v)| {
            k.strip_prefix("HURL_VARIABLE_")
                .map(|n| (n.to_string(), Value::String(v)))
        })
        .collect()
}

pub fn read_dotenv_files(files: &[PathBuf]) -> BTreeMap<String, Value> {
    let mut vars = BTreeMap::new();
    for f in files {
        let Ok(text) = fs::read_to_string(f) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim();
                let v = v
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(v);
                vars.insert(k.trim().to_string(), Value::String(v.to_string()));
            }
        }
    }
    vars
}

/// Removes `--from-entry N` / `--to-entry N` pairs (a scripted run sets them per request).
pub fn without_entry_range(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        if a == "--from-entry" || a == "--to-entry" {
            skip = true;
            continue;
        }
        out.push(a);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_hook_comments_above_requests() {
        let src = "# Users API\n# @before auth.js\nGET http://x/users\nHTTP 200\n\n# @after checks.js\n# a note\n# @before sign.js\nPOST http://x/users\n";
        let settings = ScriptsConfig {
            before: vec!["global.js".into()],
            ..Default::default()
        };
        let e = entry_hooks(src, &settings).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].line, 3);
        assert_eq!(e[0].method, "GET");
        assert_eq!(
            e[0].before,
            vec![
                Binding {
                    script: "global.js".into(),
                    line: 3
                },
                Binding {
                    script: "auth.js".into(),
                    line: 2
                }
            ]
        );
        assert!(e[0].after.is_empty());
        assert_eq!(
            e[1].before
                .iter()
                .map(|b| b.script.as_str())
                .collect::<Vec<_>>(),
            vec!["global.js", "sign.js"]
        );
        assert_eq!(
            e[1].after,
            vec![Binding {
                script: "checks.js".into(),
                line: 6
            }]
        );
        assert!(has_hooks(&e));
        assert!(!has_hooks(
            &entry_hooks("GET http://x\n", &ScriptsConfig::default()).unwrap()
        ));
    }

    #[test]
    fn reports_where_a_file_does_not_parse() {
        assert_eq!(parse_error("GET http://x\nHTTP 200\n"), None);
        let e = parse_error("GET http://x\nHTTP 200\n[Asserts]\njsonpath \"$.a\" ==\n").unwrap();
        assert!(e.contains("line 4"), "{e}");
        assert!(e.contains("jsonpath"), "{e}");
    }

    #[test]
    fn hook_records_redact_secrets() {
        let binding = Binding {
            script: "auth.js".into(),
            line: 3,
        };
        let mut vars = BTreeMap::new();
        vars.insert("token".to_string(), Value::String("Bearer s3cr3t".into()));
        let out = hurl_script::HookOutput {
            vars,
            tests: vec![],
            logs: vec![hurl_script::LogLine {
                level: "log".into(),
                message: "got s3cr3t".into(),
            }],
        };
        let mut secrets = BTreeMap::new();
        secrets.insert("API_KEY".to_string(), "s3cr3t".to_string());
        let record = hook_record(Phase::Before, &binding, Ok(&out), &secrets);
        assert_eq!(record["phase"], "before");
        assert_eq!(record["script"], "auth.js");
        assert_eq!(record["vars"]["token"], "Bearer ***");
        assert_eq!(record["logs"][0]["message"], "got ***");

        let err = anyhow::anyhow!("boom s3cr3t");
        let record = hook_record(Phase::After, &binding, Err(&err), &secrets);
        assert_eq!(record["error"], "boom ***");
    }

    #[test]
    fn strips_entry_range_arguments() {
        let args = ["--test", "--from-entry", "2", "--to-entry", "3", "--color"]
            .map(String::from)
            .to_vec();
        assert_eq!(without_entry_range(args), vec!["--test", "--color"]);
    }

    #[test]
    fn merges_per_request_results() {
        let tmp = tempfile::tempdir().unwrap();
        let report = tmp.path().join("report.json");
        let files = vec![
            serde_json::json!({"filename": "other.hurl", "entries": [], "success": true, "time": 1, "cookies": []}),
            serde_json::json!({"filename": "a.hurl", "entries": [{"index": 1}], "success": true, "time": 2, "cookies": []}),
            serde_json::json!({"filename": "a.hurl", "entries": [{"index": 2}], "success": false, "time": 3, "cookies": [1]}),
        ];
        write_report(&report, &files).unwrap();
        merge_file_results(&report, 1).unwrap();
        let out = read_report(&report);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["entries"].as_array().unwrap().len(), 2);
        assert_eq!(out[1]["time"], 5);
        assert_eq!(out[1]["success"], false);
        assert_eq!(out[1]["cookies"], serde_json::json!([1]));
    }

    #[test]
    fn reads_dotenv_values() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join(".env");
        let b = tmp.path().join(".env.local");
        fs::write(&a, "# c\nhost=http://a\nname=\"Ada\"\n").unwrap();
        fs::write(&b, "host=http://b\n").unwrap();
        let v = read_dotenv_files(&[a, b]);
        assert_eq!(v["host"], "http://b");
        assert_eq!(v["name"], "Ada");
    }
}
