//! Read-only views over what a project already knows: run history, the data-flow graph and
//! the API schemas behind requests. Nothing here sends a request.

use crate::project::{display_path, is_sensitive, Project};
use hurl_runner::dataflow;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `rel` under `base`, only if it stays inside `base` once links are resolved. Files named
/// by project content (hook scripts, called files, schema references) can't reach out.
fn inside(base: &Path, rel: &str) -> Option<PathBuf> {
    if Path::new(rel).is_absolute() {
        return None;
    }
    let base = base.canonicalize().ok()?;
    let p = base.join(rel).canonicalize().ok()?;
    p.starts_with(&base).then_some(p)
}

/// The history folder of `file`: `.hurl/history/<path relative to the project>`.
fn history_dir(project: &Path, file: &Path) -> PathBuf {
    let rel = file.strip_prefix(project).unwrap_or(file);
    project.join(hurl_runner::history::DIR).join(rel)
}

/// Runs of `file`, newest first: (run id, record).
fn history_runs(project: &Path, file: &Path) -> Vec<(String, Value)> {
    let dir = history_dir(project, file);
    let mut runs: Vec<(String, Value)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "json")
                && !p.to_string_lossy().ends_with(".trace.jsonl")
        })
        .filter_map(|p| {
            let id = p.file_stem()?.to_string_lossy().to_string();
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
            Some((id, v))
        })
        .collect();
    runs.sort_by(|a, b| b.0.cmp(&a.0));
    runs
}

fn pinned(project: &Path) -> Vec<String> {
    hurl_runner::history::pins(project).into_iter().collect()
}

/// The last `limit` runs of `file`: when, by whom, and how each request went.
pub fn history_list(project: &Path, file: &Path, root: &Path, limit: usize) -> Value {
    let pins = pinned(project);
    let runs: Vec<Value> = history_runs(project, file)
        .into_iter()
        .take(limit)
        .map(|(id, r)| {
            let entries: Vec<Value> = r["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    json!({"line": e["line"], "name": e["name"], "request": e["request"],
                           "status": e["status"], "success": e["success"], "timeMs": e["time_ms"]})
                })
                .collect();
            json!({
                "run": id,
                "at": r["timestamp"],
                "origin": r.get("origin").cloned().unwrap_or(json!("editor or CLI")),
                "success": r["success"],
                "timeMs": r["time_ms"],
                "pinned": pins.iter().any(|p| p.contains(&id)),
                "entries": entries,
            })
        })
        .collect();
    json!({
        "file": display_path(file, root),
        "runs": runs,
        "note": if runs.is_empty() { "No runs recorded yet (or history is turned off with \"history\": {\"enabled\": false})." } else { "Pass two run ids (or none, for the latest two) and a request to compare." },
    })
}

fn body_of(project: &Path, entry: &Value) -> Value {
    let response = &entry["response"];
    if let Some(r) = response["body_ref"].as_str() {
        let path = project
            .join(hurl_runner::history::DIR)
            .join("bodies")
            .join(format!("{r}.json"));
        if let Some(v) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        {
            return match v {
                Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
                other => other,
            };
        }
    }
    response.get("body").cloned().unwrap_or(Value::Null)
}

/// JSON paths that differ between two values, each with both sides (cut short).
fn json_diff(a: &Value, b: &Value, path: String, out: &mut Vec<Value>) {
    if out.len() >= 50 {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                let p = format!("{path}.{k}");
                match (x.get(k), y.get(k)) {
                    (Some(l), Some(r)) => json_diff(l, r, p, out),
                    (l, r) => out.push(json!({"path": p, "before": short(l), "after": short(r)})),
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                out.push(
                    json!({"path": format!("{path}.length"), "before": x.len(), "after": y.len()}),
                );
            }
            for (i, (l, r)) in x.iter().zip(y).enumerate() {
                json_diff(l, r, format!("{path}[{i}]"), out);
            }
        }
        _ if a != b => {
            out.push(json!({"path": path, "before": short(Some(a)), "after": short(Some(b))}))
        }
        _ => {}
    }
}

fn short(v: Option<&Value>) -> Value {
    match v {
        None => Value::Null,
        Some(v) => {
            let text = v.to_string();
            if text.len() > 200 {
                json!(format!("{}…", &text[..text.floor_char_boundary(200)]))
            } else {
                v.clone()
            }
        }
    }
}

/// What changed for one request between two runs: status, timing, headers and body.
pub fn history_compare(
    project: &Path,
    file: &Path,
    root: &Path,
    line: Option<u32>,
    runs: (Option<String>, Option<String>),
) -> Result<Value, String> {
    let all = history_runs(project, file);
    let pick = |id: &Option<String>, fallback: usize| -> Result<(String, Value), String> {
        match id {
            Some(id) => all
                .iter()
                .find(|(r, _)| r == id)
                .cloned()
                .ok_or_else(|| format!("no run {id} for this file")),
            None => all
                .get(fallback)
                .cloned()
                .ok_or_else(|| "fewer than two runs recorded for this file".to_string()),
        }
    };
    // Older run first.
    let (b_id, b) = pick(&runs.1, 0)?;
    let (a_id, a) = pick(&runs.0, 1)?;
    let entry = |run: &Value| -> Option<Value> {
        run["entries"]
            .as_array()?
            .iter()
            .find(|e| {
                line.is_none_or(|l| {
                    let start = e["line"].as_u64().unwrap_or(0) as u32;
                    let end = e["end_line"].as_u64().map(|n| n as u32).unwrap_or(start);
                    start <= l && l <= end.max(start)
                })
            })
            .cloned()
    };
    let (Some(ea), Some(eb)) = (entry(&a), entry(&b)) else {
        return Err("that request is not in both runs".into());
    };
    let headers = |e: &Value| -> BTreeMap<String, String> {
        e["response"]["headers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| {
                let n = h["name"].as_str()?.to_ascii_lowercase();
                let v = if is_sensitive(&n) || n == "set-cookie" {
                    "***".to_string()
                } else {
                    h["value"].as_str().unwrap_or_default().to_string()
                };
                Some((n, v))
            })
            .collect()
    };
    let (ha, hb) = (headers(&ea), headers(&eb));
    let changed_headers: Vec<Value> = ha
        .keys()
        .chain(hb.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|k| !matches!(k.as_str(), "date" | "expires" | "age"))
        .filter(|k| ha.get(*k) != hb.get(*k))
        .map(|k| json!({"name": k, "before": ha.get(k), "after": hb.get(k)}))
        .collect();
    let mut body_changes = Vec::new();
    json_diff(
        &body_of(project, &ea),
        &body_of(project, &eb),
        "$".into(),
        &mut body_changes,
    );
    Ok(json!({
        "file": display_path(file, root),
        "request": eb["request"],
        "before": {"run": a_id, "at": a["timestamp"], "status": ea["status"], "success": ea["success"], "timeMs": ea["time_ms"]},
        "after": {"run": b_id, "at": b["timestamp"], "status": eb["status"], "success": eb["success"], "timeMs": eb["time_ms"]},
        "headers": changed_headers,
        "body": body_changes,
    }))
}

/// Finds a hook script the way runs do: the project's `.hurl/scripts`, then the levels above.
fn script_source(project: &Project, name: &str) -> Option<String> {
    project
        .levels
        .iter()
        .rev()
        .filter_map(|l| inside(&l.dir.join(".hurl/scripts"), name))
        .find(|p| p.is_file())
        .and_then(|p| std::fs::read_to_string(p).ok())
}

/// The last run's entry in the shape the data flow reads (`calls`, `captures`), from the
/// project's cache, by 1-based line.
fn cached_results(project: &Path, file: &Path) -> BTreeMap<usize, Value> {
    let rel = file.strip_prefix(project).unwrap_or(file);
    let cache = project
        .join(".hurl/cache")
        .join(format!("{}.json", rel.to_string_lossy()));
    let doc: Value = std::fs::read_to_string(cache)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    doc["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let line = e["line"].as_u64()? as usize;
            Some((
                line,
                json!({
                    "calls": [{"request": {"headers": e["sent"]["headers"]}, "response": {"headers": e["response"]["headers"]}}],
                    "captures": e["captures"],
                }),
            ))
        })
        .collect()
}

/// The data flow of one file: requests, what each reads and captures, hooks, cookies, the
/// edges between them, the inputs from outside the file (with where they are defined) and
/// the files hooks call. Captured values from the last run are included unless sensitive.
pub fn file_graph(project: &Project, file: &Path, root: &Path, profile: Option<&str>) -> Value {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let vars = project.variables(profile);
    let results = cached_results(&project.dir, file);
    let flow = dataflow::build_data_flow(
        &text,
        &|name| script_source(project, name),
        &|name| {
            let defs = vars.get(name)?;
            let win = defs.last()?;
            Some(json!({
                "source": win.source,
                "file": display_path(&win.file, root),
                "alsoIn": defs.iter().rev().skip(1).map(|d| d.source.clone()).collect::<Vec<_>>(),
            }))
        },
        &|line| results.get(&line).cloned(),
    );
    let mut v = serde_json::to_value(&flow).unwrap_or(Value::Null);
    // Lines are 1-based for agents, like every other tool; empty parts are left out.
    let bump = |x: &mut Value| {
        if let Some(n) = x.as_u64() {
            *x = json!(n + 1);
        }
    };
    for n in v["nodes"].as_array_mut().into_iter().flatten() {
        bump(&mut n["line"]);
        for h in n["hooks"].as_array_mut().into_iter().flatten() {
            bump(&mut h["line"]);
        }
        if let Some(obj) = n.as_object_mut() {
            obj.retain(|_, val| match val {
                Value::Array(a) => !a.is_empty(),
                Value::Object(o) => !o.is_empty(),
                _ => true,
            });
        }
    }
    for e in v["edges"].as_array_mut().into_iter().flatten() {
        bump(&mut e["line"]);
    }
    // Values are for tooltips in the editor; mask the sensitive ones.
    for n in v["nodes"].as_array_mut().into_iter().flatten() {
        if let Some(values) = n.get_mut("values").and_then(Value::as_object_mut) {
            for (k, val) in values.iter_mut() {
                if is_sensitive(k) {
                    *val = json!("***");
                }
            }
        }
    }
    // Files that hooks call, with what they capture (the calling hook gets it back).
    let mut called = Vec::new();
    for node in &flow.nodes {
        for h in &node.hooks {
            for target in &h.uses.runs {
                let base = file.parent().unwrap_or(&project.dir);
                let path = base.join(target);
                // Only files inside the served folder, links resolved.
                let readable = !Path::new(target).is_absolute()
                    && path
                        .canonicalize()
                        .is_ok_and(|c| c.starts_with(root) && c.is_file());
                let captures: Vec<String> = readable
                    .then(|| std::fs::read_to_string(&path).ok())
                    .flatten()
                    .map(|t| {
                        dataflow::parse_entries(&t)
                            .into_iter()
                            .flat_map(|e| e.captures)
                            .collect()
                    })
                    .unwrap_or_default();
                called.push(json!({
                    "name": target,
                    "file": readable.then(|| display_path(&path, root)),
                    "calledBy": {"request": node.index, "phase": h.phase, "script": h.script},
                    "captures": captures,
                }));
            }
        }
    }
    v["called"] = Value::Array(called);
    v["file"] = json!(display_path(file, root));
    v
}

/// Across every file of a project: who produces each variable (captures, hooks, env files,
/// settings) and who reads it. With `variable`, only that one.
pub fn project_graph(
    project: &Project,
    files: &[PathBuf],
    root: &Path,
    profile: Option<&str>,
    variable: Option<&str>,
) -> Value {
    let vars = project.variables(profile);
    let mut table: BTreeMap<String, (Vec<Value>, Vec<Value>)> = BTreeMap::new();
    for (name, defs) in &vars {
        for d in defs {
            table.entry(name.clone()).or_default().0.push(json!({
                "kind": "definition", "source": d.source, "file": display_path(&d.file, root),
            }));
        }
    }
    for file in files {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let flow = dataflow::build_data_flow(
            &text,
            &|name| script_source(project, name),
            &|_| None,
            &|_| None,
        );
        let shown = display_path(file, root);
        for n in &flow.nodes {
            let at = json!({"file": shown, "line": n.line + 1, "request": n.label});
            for c in &n.captures {
                table
                    .entry(c.clone())
                    .or_default()
                    .0
                    .push(json!({"kind": "capture", "at": at}));
            }
            for h in &n.hooks {
                for w in &h.uses.writes {
                    table
                        .entry(w.clone())
                        .or_default()
                        .0
                        .push(json!({"kind": "hook", "script": h.script, "at": at}));
                }
                for r in h.uses.reads.iter().filter(|r| !r.starts_with("steps.")) {
                    table
                        .entry(r.clone())
                        .or_default()
                        .1
                        .push(json!({"script": h.script, "at": at}));
                }
            }
            for r in &n.reads {
                table.entry(r.clone()).or_default().1.push(at.clone());
            }
        }
    }
    let mut out = Map::new();
    for (name, (producers, readers)) in table {
        if variable.is_some_and(|v| v != name) {
            continue;
        }
        let builtin = matches!(name.as_str(), "newUuid" | "newDate");
        out.insert(
            name.clone(),
            json!({
                "producedBy": producers,
                "readBy": readers,
                "unset": producers.is_empty() && !builtin && !readers.is_empty(),
            }),
        );
    }
    json!({
        "project": display_path(&project.dir, root),
        "profile": profile,
        "variables": out,
        "note": "unset: read somewhere but defined nowhere in the project (a secret, an environment variable, or a mistake).",
    })
}

/// The OpenAPI operation behind a request, from `.hurl/schemas/operations.json` (written by
/// `hurl-tools sync`), with its request and response schemas.
pub fn schema_for(project: &Path, method: &str, url: &str) -> Value {
    let index = project.join(".hurl/schemas/operations.json");
    let doc: Value = match std::fs::read_to_string(&index)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
    {
        Some(d) => d,
        None => {
            return json!({"operation": null, "note": "This project has no synced API description (.hurl/schemas/operations.json). `hurl-tools sync --from <openapi file or URL> --save` creates one."})
        }
    };
    let ops = hurl_lsp::query_params::parse(&doc);
    let Some(op) = hurl_lsp::query_params::match_operation(&ops, method, url) else {
        return json!({"operation": null, "note": format!("No operation matches {method} {url}.")});
    };
    let record = doc["operations"]
        .as_array()
        .or_else(|| doc.as_array())
        .into_iter()
        .flatten()
        .find(|o| o["id"] == json!(op.id))
        .cloned()
        .unwrap_or(Value::Null);
    let load = |rel: &Value| -> Value {
        rel.as_str()
            .and_then(|r| inside(&project.join(".hurl/schemas"), r))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null)
    };
    let mut out = record.clone();
    if let Some(req) = out.get_mut("request") {
        req["schemaContent"] = load(&record["request"]["schema"]);
    }
    if let Some(resps) = out.get_mut("responses").and_then(Value::as_object_mut) {
        for (_, r) in resps.iter_mut() {
            let content = load(&r["schema"]);
            r["schemaContent"] = content;
        }
    }
    json!({"operation": out})
}
