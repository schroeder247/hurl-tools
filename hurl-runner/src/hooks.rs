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
use hurl_script::{Header, HookInput, Phase, RequestInfo, ResponseInfo, ScriptHost};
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
    #[serde(default, alias = "timeout_ms")]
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
    pub before: Vec<Binding>,
    pub after: Vec<Binding>,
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
pub struct ScriptedRun<'a> {
    /// Hurl arguments for the file without input files, `--from-entry`, `--to-entry` or report options.
    pub base_args: Vec<String>,
    pub report_dir: &'a Path,
    pub host: &'a ScriptHost,
    /// Variables a hook sees at the start (env files and settings).
    pub vars: BTreeMap<String, Value>,
    pub secrets: BTreeMap<String, String>,
    pub profile: Option<String>,
    pub from_entry: Option<u32>,
    pub to_entry: Option<u32>,
    /// Suppress response output (the caller wants structured results only).
    pub quiet: bool,
}

/// Runs `file` request by request with its hooks. Returns Hurl's exit code for the file
/// (4 when a hook test fails, 3 when a hook throws).
pub fn run_file(run: &ScriptedRun, file: &Path, entries: &[EntryHooks]) -> Result<i32> {
    let report = run.report_dir.join("report.json");
    let before_count = read_report(&report).len();
    let jar = run.report_dir.join(format!("cookies-{}.txt", before_count));
    let from = run.from_entry.unwrap_or(1).max(1);
    let to = run
        .to_entry
        .unwrap_or(entries.len() as u32)
        .min(entries.len() as u32);

    let mut vars = run.vars.clone();
    // Variables passed to Hurl on top of its own sources: captures and hook variables.
    let mut dynamic: BTreeMap<String, Value> = BTreeMap::new();
    let mut code = 0;
    let file_name = file.display().to_string();

    for entry in entries.iter().filter(|e| e.index >= from && e.index <= to) {
        let request = RequestInfo {
            file: file_name.clone(),
            index: entry.index,
            line: entry.line,
            method: entry.method.clone(),
            url: entry.url.clone(),
        };
        let mut failures: Vec<(u32, String)> = Vec::new();
        let mut before_threw = false;

        for b in &entry.before {
            match call(run, b, Phase::Before, &request, None, &vars) {
                Ok(out) => {
                    absorb(&mut vars, &mut dynamic, out.vars);
                    failures.extend(
                        out.tests
                            .iter()
                            .filter(|t| !t.passed)
                            .map(|t| (b.line, test_message(&b.script, t))),
                    );
                }
                Err(e) => {
                    before_threw = true;
                    failures.push((b.line, format!("{}: {e:#}", b.script)));
                }
            }
        }
        if before_threw {
            // A before hook threw: the request would run with missing variables.
            record_hook_only_failure(&report, file, entry, &failures)?;
            return Ok(3);
        }

        let mut args = run.base_args.clone();
        args.extend(["--report-json".into(), run.report_dir.display().to_string()]);
        if jar.exists() {
            args.extend(["--cookie".into(), jar.display().to_string()]);
        }
        args.extend(["--cookie-jar".into(), jar.display().to_string()]);
        args.extend([
            "--from-entry".into(),
            entry.index.to_string(),
            "--to-entry".into(),
            entry.index.to_string(),
        ]);
        for (name, value) in &dynamic {
            args.extend([
                "--variable".into(),
                format!("{name}={}", variable_text(value)),
            ]);
        }
        if run.quiet || entry.index != to {
            args.push("--no-output".into());
        }
        args.push(file.display().to_string());
        let entry_code = hurl_embedded::exit_code_to_i32(hurl_embedded::run_cli(
            std::iter::once(std::ffi::OsString::from("hurl"))
                .chain(args.iter().map(std::ffi::OsString::from)),
        ));

        let results = read_report(&report);
        let result_entry = results
            .last()
            .and_then(|f| f["entries"].as_array())
            .and_then(|e| e.first())
            .cloned();
        if let Some(ref r) = result_entry {
            for c in r["captures"].as_array().into_iter().flatten() {
                if let (Some(name), Some(value)) = (c["name"].as_str(), c.get("value")) {
                    vars.insert(name.to_string(), value.clone());
                    dynamic.insert(name.to_string(), value.clone());
                }
            }
        }

        if entry_code == 0 || entry_code == 4 {
            let response = result_entry
                .as_ref()
                .and_then(|r| response_info(r, run.report_dir));
            for b in &entry.after {
                match call(run, b, Phase::After, &request, response.clone(), &vars) {
                    Ok(out) => {
                        absorb(&mut vars, &mut dynamic, out.vars);
                        failures.extend(
                            out.tests
                                .iter()
                                .filter(|t| !t.passed)
                                .map(|t| (b.line, test_message(&b.script, t))),
                        );
                    }
                    Err(e) => failures.push((b.line, format!("{}: {e:#}", b.script))),
                }
            }
        }
        if !failures.is_empty() {
            add_failures_to_last(&report, &failures)?;
        }

        let hook_code = if failures.is_empty() { 0 } else { 4 };
        code = worst(code, worst(entry_code, hook_code));
        if entry_code != 0 && entry_code != 4 {
            break; // Hurl stops a file at a runtime error.
        }
    }

    merge_file_results(&report, before_count)?;
    Ok(code)
}

fn call(
    run: &ScriptedRun,
    binding: &Binding,
    phase: Phase,
    request: &RequestInfo,
    response: Option<ResponseInfo>,
    vars: &BTreeMap<String, Value>,
) -> Result<hurl_script::HookOutput> {
    let input = HookInput {
        phase,
        request: request.clone(),
        response,
        vars: vars.clone(),
        secrets: run.secrets.clone(),
        profile: run.profile.clone(),
    };
    let out = run.host.run(Path::new(&binding.script), &input)?;
    for log in &out.logs {
        eprintln!("[{} {}] {}", binding.script, log.level, log.message);
    }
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
) -> Result<()> {
    let mut files = read_report(report);
    let asserts: Vec<Value> = failures
        .iter()
        .map(|(line, message)| serde_json::json!({"line": line, "success": false, "message": message}))
        .collect();
    files.push(serde_json::json!({
        "filename": file.display().to_string(),
        "entries": [{"index": entry.index, "line": entry.line, "calls": [], "captures": [], "asserts": asserts, "time": 0}],
        "success": false,
        "time": 0,
        "cookies": [],
    }));
    write_report(report, &files)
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
