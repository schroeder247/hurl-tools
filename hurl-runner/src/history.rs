//! Run history: the last runs of each .hurl file, kept beside the cache so any two runs of
//! a request can be compared.
//!
//! ```text
//! .hurl/history/
//!   users/login.hurl/20261215T010203123Z.json   one run, in the cache format, bodies by hash
//!   bodies/<hash>.json                            response bodies, stored once
//!   pins.json                                     runs kept until unpinned
//! ```
//!
//! The cache keeps only the latest result of each request; history keeps the last
//! `history.maxRuns` runs per file (default 10) within `history.maxSizeMb` (default 50)
//! for the whole project, dropping the oldest unpinned runs first. Never committed.

use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// `history` in .hurl/settings.json.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "default_runs", alias = "max_runs")]
    pub max_runs: usize,
    #[serde(default = "default_size", alias = "max_size_mb")]
    pub max_size_mb: f64,
}

fn yes() -> bool {
    true
}
fn default_runs() -> usize {
    10
}
fn default_size() -> f64 {
    50.0
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_runs: default_runs(),
            max_size_mb: default_size(),
        }
    }
}

pub const DIR: &str = ".hurl/history";
const BODIES: &str = "bodies";
const PINS: &str = "pins.json";

/// The history folder of a .hurl file, from its cache path (`.hurl/cache/a/b.hurl.json`).
pub fn dir_for(root: &Path, cache_path: &Path) -> PathBuf {
    let rel = cache_path
        .strip_prefix(root.join(".hurl/cache"))
        .unwrap_or(cache_path);
    let name = rel.to_string_lossy();
    root.join(DIR).join(name.trim_end_matches(".json"))
}

/// The run's trace next to a run file: `<stamp>.trace.jsonl`, one event per line.
pub fn trace_path(run_file: &Path) -> PathBuf {
    let stem = run_file
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".json").to_string())
        .unwrap_or_default();
    run_file.with_file_name(format!("{stem}.trace.jsonl"))
}

/// The run's log next to a run file: `<stamp>.log.jsonl`, one step per line (see
/// [`crate::runlog`]); response bodies are in `bodies/`, as those of the run are.
pub fn log_path(run_file: &Path) -> PathBuf {
    trace_path(run_file).with_file_name(
        trace_path(run_file)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .replace(".trace.jsonl", ".log.jsonl"),
    )
}

/// Removes a run, its trace and its log.
fn remove_run(p: &Path) {
    let _ = fs::remove_file(p);
    let _ = fs::remove_file(trace_path(p));
    let _ = fs::remove_file(log_path(p));
}

/// Records one run (a cache document for one file) and its trace, and prunes the
/// history. Returns the run file, if history is on.
pub fn record(
    root: &Path,
    cache_path: &Path,
    run: &Value,
    config: &HistoryConfig,
    stamp: &str,
    trace: &[crate::trace::TraceEvent],
    log: Option<&Value>,
) -> std::io::Result<Option<PathBuf>> {
    let file = write(root, cache_path, run, config, stamp, trace, log)?;
    if file.is_some() {
        prune(root, config)?;
    }
    Ok(file)
}

/// Records one run without pruning: a run of many files prunes once, after the last.
pub fn write(
    root: &Path,
    cache_path: &Path,
    run: &Value,
    config: &HistoryConfig,
    stamp: &str,
    trace: &[crate::trace::TraceEvent],
    log: Option<&Value>,
) -> std::io::Result<Option<PathBuf>> {
    if !config.enabled || config.max_runs == 0 {
        return Ok(None);
    }
    let dir = dir_for(root, cache_path);
    crate::create_private_dir(&root.join(DIR))?;
    fs::create_dir_all(&dir)?;
    let bodies = root.join(DIR).join(BODIES);
    // Keeps a body by the hash of its compact text (the same body, the same file); the
    // file is pretty-printed for people who open it.
    let keep = |body: &Value| -> std::io::Result<String> {
        let text = serde_json::to_string(body).unwrap_or_default();
        let hash = format!("{:016x}", fnv1a64(text.as_bytes()));
        let path = bodies.join(format!("{hash}.json"));
        if !path.exists() {
            fs::create_dir_all(&bodies)?;
            fs::write(&path, serde_json::to_string_pretty(body).unwrap_or(text))?;
        }
        Ok(hash)
    };
    let mut run = run.clone();
    if let Ok(origin) = std::env::var(crate::RUN_ORIGIN_ENV) {
        if let Some(obj) = run.as_object_mut() {
            obj.insert("origin".into(), json!(origin));
        }
    }
    for entry in run
        .get_mut("entries")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let Some(response) = entry.get_mut("response").and_then(Value::as_object_mut) else {
            continue;
        };
        if let Some(body) = response.remove("body") {
            response.insert("body_ref".into(), json!(keep(&body)?));
        }
    }
    let mut name = format!("{stamp}.json");
    let mut n = 1;
    while dir.join(&name).exists() {
        n += 1;
        name = format!("{stamp}-{n}.json");
    }
    let file = dir.join(name);
    fs::write(
        &file,
        serde_json::to_string_pretty(&run).unwrap_or_default(),
    )?;
    if !trace.is_empty() {
        let lines: Vec<String> = trace
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect();
        fs::write(trace_path(&file), lines.join("\n") + "\n")?;
    }
    if let Some(log) = log {
        let mut lines = String::new();
        for step in log["steps"].as_array().into_iter().flatten() {
            let mut step = step.clone();
            for response in step
                .pointer_mut("/entry/calls")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
                .filter_map(|c| c["response"].as_object_mut())
            {
                if let Some(Value::String(text)) = response.remove("bodyText") {
                    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
                    response.insert("body_ref".into(), json!(keep(&body)?));
                }
            }
            lines.push_str(&step.to_string());
            lines.push('\n');
        }
        if let Some(n) = log["dropped"].as_u64() {
            lines.push_str(&format!("{}\n", json!({ "dropped": n })));
        }
        fs::write(log_path(&file), lines)?;
    }
    Ok(Some(file))
}

/// Run files of the project, oldest first, with whether each is pinned.
pub fn runs(root: &Path) -> Vec<(PathBuf, bool)> {
    let base = root.join(DIR);
    let pins = pins(root);
    let mut out = Vec::new();
    collect(&base, &base, &mut out);
    out.sort_by(|a, b| a.file_name().cmp(&b.file_name()).then(a.cmp(b)));
    out.into_iter()
        .map(|p| {
            let rel = rel(&base, &p);
            (p, pins.contains(&rel))
        })
        .collect()
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p != base.join(BODIES) {
                collect(base, &p, out);
            }
        } else if p.extension().is_some_and(|x| x == "json") && p.parent() != Some(base) {
            out.push(p);
        }
    }
}

fn rel(base: &Path, p: &Path) -> String {
    p.strip_prefix(base)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Runs kept until unpinned, as paths relative to `.hurl/history/`.
pub fn pins(root: &Path) -> BTreeSet<String> {
    fs::read_to_string(root.join(DIR).join(PINS))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("pinned").cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Drops the oldest unpinned runs beyond `max_runs` per file, then beyond the size cap,
/// then bodies no run uses.
pub fn prune(root: &Path, config: &HistoryConfig) -> std::io::Result<()> {
    let base = root.join(DIR);
    let all = runs(root);
    // Per file: newest first, keep max_runs unpinned.
    let mut by_dir: std::collections::BTreeMap<PathBuf, Vec<(PathBuf, bool)>> = Default::default();
    for (p, pinned) in &all {
        by_dir
            .entry(p.parent().unwrap_or(&base).to_path_buf())
            .or_default()
            .push((p.clone(), *pinned));
    }
    for list in by_dir.values() {
        let unpinned: Vec<&PathBuf> = list
            .iter()
            .filter(|(_, pinned)| !pinned)
            .map(|(p, _)| p)
            .collect();
        if unpinned.len() > config.max_runs {
            for p in &unpinned[..unpinned.len() - config.max_runs] {
                remove_run(p);
            }
        }
    }
    // Size cap over runs and bodies, oldest unpinned run first. What each run uses is read
    // once: reading the whole history again for each run dropped takes seconds.
    let cap = (config.max_size_mb * 1024.0 * 1024.0) as u64;
    let left: Vec<(PathBuf, bool, BTreeSet<String>)> = runs(root)
        .into_iter()
        .map(|(p, pinned)| {
            let used = bodies_of(&p);
            (p, pinned, used)
        })
        .collect();
    let mut users: std::collections::BTreeMap<String, usize> = Default::default();
    for body in left.iter().flat_map(|(_, _, used)| used) {
        *users.entry(body.clone()).or_default() += 1;
    }
    drop_unused_bodies(root, &users);
    let mut size = dir_size(&base);
    for (p, pinned, used) in &left {
        if size <= cap {
            break;
        }
        if *pinned {
            continue;
        }
        let files = [p.clone(), trace_path(p), log_path(p)];
        size = size.saturating_sub(files.iter().map(|f| file_size(f)).sum());
        remove_run(p);
        for body in used {
            let Some(n) = users.get_mut(body) else {
                continue;
            };
            *n -= 1;
            if *n == 0 {
                let path = base.join(BODIES).join(body);
                size = size.saturating_sub(file_size(&path));
                let _ = fs::remove_file(&path);
                users.remove(body);
            }
        }
    }
    // Empty folders of files whose runs are all gone.
    for dir in by_dir.keys() {
        let mut d = dir.clone();
        while d.starts_with(&base) && d != base && fs::remove_dir(&d).is_ok() {
            if !d.pop() {
                break;
            }
        }
    }
    Ok(())
}

/// File names of the bodies that a run and its log refer to.
fn bodies_of(run_file: &Path) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    let run: Value = fs::read_to_string(run_file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    for e in run["entries"].as_array().into_iter().flatten() {
        if let Some(h) = e.pointer("/response/body_ref").and_then(Value::as_str) {
            used.insert(format!("{h}.json"));
        }
    }
    let log = fs::read_to_string(log_path(run_file)).unwrap_or_default();
    for line in log.lines() {
        let step: Value = serde_json::from_str(line).unwrap_or_default();
        for call in step["entry"]["calls"].as_array().into_iter().flatten() {
            if let Some(h) = call["response"]["body_ref"].as_str() {
                used.insert(format!("{h}.json"));
            }
        }
    }
    used
}

fn drop_unused_bodies(root: &Path, users: &std::collections::BTreeMap<String, usize>) {
    let Ok(entries) = fs::read_dir(root.join(DIR).join(BODIES)) else {
        return;
    };
    for e in entries.flatten() {
        if !users.contains_key(&*e.file_name().to_string_lossy()) {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                dir_size(&p)
            } else {
                e.metadata().map(|m| m.len()).unwrap_or(0)
            }
        })
        .sum()
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(body: &str) -> Value {
        json!({ "version": 3, "file": "a.hurl", "timestamp": "t", "success": true, "time_ms": 1,
            "entries": [ { "index": 1, "line": 1, "response": { "headers": [], "body": body } } ] })
    }

    #[test]
    fn keeps_the_last_runs_dedupes_bodies_and_honours_pins() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cache = root.join(".hurl/cache/api/a.hurl.json");
        let config = HistoryConfig {
            enabled: true,
            max_runs: 3,
            max_size_mb: 50.0,
        };
        for i in 0..5 {
            record(
                root,
                &cache,
                &run(if i < 4 { "same" } else { "new" }),
                &config,
                &format!("2026121{i}T000000000Z"),
                &[],
                None,
            )
            .unwrap();
            if i == 0 {
                fs::write(
                    root.join(DIR).join(PINS),
                    r#"{ "pinned": ["api/a.hurl/20261210T000000000Z.json"] }"#,
                )
                .unwrap();
            }
        }
        let kept: Vec<String> = runs(root)
            .iter()
            .map(|(p, pinned)| {
                format!(
                    "{}{}",
                    p.file_name().unwrap().to_string_lossy(),
                    if *pinned { " pinned" } else { "" }
                )
            })
            .collect();
        assert_eq!(
            kept,
            vec![
                "20261210T000000000Z.json pinned",
                "20261212T000000000Z.json",
                "20261213T000000000Z.json",
                "20261214T000000000Z.json"
            ]
        );
        assert_eq!(
            fs::read_dir(root.join(DIR).join(BODIES)).unwrap().count(),
            2,
            "one body per distinct content"
        );
        let first: Value =
            serde_json::from_str(&fs::read_to_string(&runs(root)[3].0).unwrap()).unwrap();
        assert!(first.pointer("/entries/0/response/body").is_none());
        assert!(first.pointer("/entries/0/response/body_ref").is_some());
    }

    #[test]
    fn the_size_cap_drops_the_oldest_unpinned_runs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cache = root.join(".hurl/cache/a.hurl.json");
        let big = "x".repeat(40_000);
        let config = HistoryConfig {
            enabled: true,
            max_runs: 10,
            max_size_mb: 0.1,
        };
        for i in 0..5 {
            record(
                root,
                &cache,
                &run(&format!("{big}{i}")),
                &config,
                &format!("2026121{i}T000000000Z"),
                &[],
                None,
            )
            .unwrap();
        }
        let left = runs(root);
        assert!(left.len() < 5 && !left.is_empty(), "{left:?}");
        assert!(
            left.last().unwrap().0.ends_with("20261214T000000000Z.json"),
            "the newest run stays"
        );
        assert!(dir_size(&root.join(DIR)) <= 110_000);
    }

    #[test]
    fn disabled_history_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config = HistoryConfig {
            enabled: false,
            ..Default::default()
        };
        record(
            dir.path(),
            &dir.path().join(".hurl/cache/a.hurl.json"),
            &run("b"),
            &config,
            "s",
            &[],
            None,
        )
        .unwrap();
        assert!(!dir.path().join(DIR).exists());
    }
}
