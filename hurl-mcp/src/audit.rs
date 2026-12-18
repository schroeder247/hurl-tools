//! The audit log: one JSON line per agent action (runs, sends, syncs, sign-ins), with
//! who asked, what was planned, whether the person approved and what the gate refused.
//! Never variable values, bodies or tokens. Off unless the project sets `"mcp":
//! {"audit": true}` (to `.hurl/cache/mcp-audit.jsonl`) or a path, or the server's
//! environment sets `HURL_TOOLS_MCP_AUDIT` to a file (an organization-wide log).

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Environment variable naming an audit file for every project the server serves.
pub const AUDIT_ENV: &str = "HURL_TOOLS_MCP_AUDIT";

/// Where a project's audit lines go.
pub fn targets(project_dir: &Path, mcp: &Value) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var(AUDIT_ENV) {
        if !p.trim().is_empty() {
            out.push(PathBuf::from(p));
        }
    }
    match &mcp["audit"] {
        Value::Bool(true) => out.push(project_dir.join(".hurl/cache/mcp-audit.jsonl")),
        Value::String(p) if !p.trim().is_empty() => {
            let p = Path::new(p.trim());
            out.push(if p.is_absolute() {
                p.to_path_buf()
            } else {
                project_dir.join(p)
            });
        }
        _ => {}
    }
    out.dedup();
    out
}

/// Appends `entry` (with the time) to each target. A log that can't be written is
/// reported in the server's own log, never to the agent.
pub fn record(targets: &[PathBuf], mut entry: Value) {
    if targets.is_empty() {
        return;
    }
    entry["at"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    // `at` first, for people reading the file.
    let mut line = serde_json::Map::new();
    line.insert("at".into(), entry["at"].take());
    if let Value::Object(o) = entry {
        for (k, v) in o {
            if k != "at" && !v.is_null() {
                line.insert(k, v);
            }
        }
    }
    let text = format!("{}\n", Value::Object(line));
    for t in targets {
        if let Some(parent) = t.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let res = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(t)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(e) = res {
            tracing::warn!(target: "hurl_mcp", file = %t.display(), error = %e, "can't write the audit log");
        }
    }
}
