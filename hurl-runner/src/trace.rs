//! The run trace: one ordered record of what a run did, for `--trace <file>`, history
//! and editors.
//!
//! Each event has a timestamp, a sequence number, the run-time path of the step
//! (`api.hurl#login`), the `.hurl` file and line, the hook script when one is involved,
//! and a small payload. Every event is also logged through `tracing` at `debug`.
//! Secret values never enter the trace: only names.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;

/// Version of the trace file format.
pub const TRACE_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TraceEvent {
    pub seq: u64,
    /// RFC 3339 with microseconds.
    pub ts: String,
    pub kind: String,
    /// Run-time path of the step, e.g. `api.hurl#login` or `api.hurl#2`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The `.hurl` file and 1-based line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hurl: Option<Location>,
    /// The hook script, when one is involved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub js: Option<String>,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Location {
    pub file: String,
    pub line: u32,
}

static EVENTS: Mutex<Vec<TraceEvent>> = Mutex::new(Vec::new());

/// The run-time path of a request: its file and `# @name`, or its index.
pub fn step_path(file: &Path, name: Option<&str>, index: u32) -> String {
    let file = file.display().to_string().replace('\\', "/");
    match name {
        Some(n) => format!("{file}#{n}"),
        None => format!("{file}#{index}"),
    }
}

/// Records an event (and logs it at `debug`).
pub fn event(kind: &str, path: &str, hurl: Option<(&Path, u32)>, js: Option<&str>, data: Value) {
    let hurl = hurl.map(|(f, line)| Location {
        file: f.display().to_string().replace('\\', "/"),
        line,
    });
    tracing::debug!(
        target: "hurl_tools::trace",
        kind,
        path,
        at = hurl.as_ref().map(|l| format!("{}:{}", l.file, l.line)).unwrap_or_default(),
        js = js.unwrap_or(""),
        data = %data,
    );
    let mut events = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    let seq = events.len() as u64 + 1;
    events.push(TraceEvent {
        seq,
        ts: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        kind: kind.to_string(),
        path: path.to_string(),
        hurl,
        js: js.map(str::to_string),
        data,
    });
}

/// Every event recorded so far, in order.
pub fn events() -> Vec<TraceEvent> {
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The events of one file of a run, for its history: its own and the run's, without those
/// of the other `files`.
pub fn events_of(events: &[TraceEvent], file: &Path, files: &[PathBuf]) -> Vec<TraceEvent> {
    let shown = |f: &Path| f.display().to_string().replace('\\', "/");
    let own = shown(file);
    let others: std::collections::BTreeSet<String> = files
        .iter()
        .map(|f| shown(f))
        .filter(|f| *f != own)
        .collect();
    let step = format!("{own}#");
    events
        .iter()
        .filter(|e| match &e.hurl {
            _ if !e.path.is_empty() => e.path.starts_with(&step),
            Some(at) => !others.contains(&at.file),
            None => true,
        })
        .cloned()
        .collect()
}

/// The trace as a JSON document: `{ version, run, events }`.
pub fn document(run: Value) -> Value {
    serde_json::json!({ "version": TRACE_VERSION, "run": run, "events": events() })
}

/// One trace for a run that ran several projects one after the other (each in its own
/// process): their events in order, numbered again, under one `run` with every file.
pub fn merge(parts: &[Value], exit_code: i32) -> Value {
    let mut files = Vec::new();
    let mut events = Vec::new();
    for part in parts {
        files.extend(part["run"]["files"].as_array().cloned().unwrap_or_default());
        events.extend(part["events"].as_array().cloned().unwrap_or_default());
    }
    for (n, e) in events.iter_mut().enumerate() {
        e["seq"] = (n as u64 + 1).into();
    }
    let profile = parts
        .first()
        .map(|p| p["run"]["profile"].clone())
        .unwrap_or(Value::Null);
    serde_json::json!({
        "version": TRACE_VERSION,
        "run": { "files": files, "profile": profile, "exitCode": exit_code },
        "events": events,
    })
}

/// Writes the trace to `path`.
pub fn write(path: &Path, run: Value) -> anyhow::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&document(run))?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_events_in_order_with_where_they_happened() {
        let before = events().len();
        event(
            "step.start",
            "a.hurl#login",
            Some((Path::new("a.hurl"), 3)),
            None,
            Value::Null,
        );
        event(
            "hook.enter",
            "a.hurl#login",
            Some((Path::new("a.hurl"), 2)),
            Some("sign.js"),
            serde_json::json!({"phase": "before"}),
        );
        let all = events();
        let new = &all[before..];
        assert_eq!(new.len(), 2);
        assert!(new[1].seq > new[0].seq);
        assert_eq!(new[1].js.as_deref(), Some("sign.js"));
        let doc = serde_json::to_value(&new[0]).unwrap();
        assert_eq!(
            doc["hurl"],
            serde_json::json!({"file": "a.hurl", "line": 3})
        );
        assert!(doc.get("js").is_none());
        assert_eq!(step_path(Path::new("x/a.hurl"), None, 2), "x/a.hurl#2");
    }

    #[test]
    fn merges_the_traces_of_several_projects() {
        let a = serde_json::json!({"version": 1, "run": {"files": ["a.hurl"], "profile": "dev", "exitCode": 0},
            "events": [{"seq": 1, "kind": "run.start"}, {"seq": 2, "kind": "run.end"}]});
        let b = serde_json::json!({"version": 1, "run": {"files": ["b.hurl"], "profile": "dev", "exitCode": 4},
            "events": [{"seq": 1, "kind": "run.start"}]});
        let m = merge(&[a, b], 4);
        assert_eq!(m["run"]["files"], serde_json::json!(["a.hurl", "b.hurl"]));
        assert_eq!(m["run"]["exitCode"], 4);
        let seqs: Vec<u64> = m["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, [1, 2, 3]);
    }
}
