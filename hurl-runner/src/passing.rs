//! What the files of one run pass on to the files after them: captured values, variables
//! that scripts set, and each request's result (`steps.from()` in scripts).
//!
//! A run over several files works as if they ran one after another with the capture cache
//! (`.hurl/.env.cache`) in between. So a passed value ranks as a cached one: over `.env`
//! files, under settings.json, the profile, `--variable` and secrets. Two things only a run
//! can pass on: a value of several lines, and one marked `redact`, which stays in memory.

use crate::{dataflow, partial};
use chrono::{DateTime, Utc};
use hurl_script::StepInfo;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Shared by the files of a run, and by the files their hooks run.
#[derive(Debug, Clone, Default)]
pub struct Passed(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    /// The run's private folder, which goes away with the run: response bodies don't pile
    /// up in memory.
    dir: PathBuf,
    /// Results in the project's cache from before this don't count ([`crate::start`]).
    since: Option<DateTime<Utc>>,
    /// Names a passed value doesn't replace.
    fixed: BTreeSet<String>,
    /// Name to value and the file it is from.
    vars: BTreeMap<String, (Value, String)>,
    /// Values marked `redact`, by name.
    secrets: BTreeMap<String, (String, String)>,
    /// Secret values no variable stands for any more, to redact all the same.
    former: BTreeSet<String>,
    /// The file with the steps of each `.hurl` file that ran.
    steps: HashMap<PathBuf, PathBuf>,
}

impl Passed {
    /// `dir` is the run's private folder; `fixed` are the names whose value a passed one
    /// doesn't replace; `since` is when a run started that uses no earlier results.
    pub fn new(dir: &Path, fixed: BTreeSet<String>, since: Option<DateTime<Utc>>) -> Self {
        Self(Arc::new(Mutex::new(State {
            dir: dir.to_path_buf(),
            since,
            fixed,
            ..Default::default()
        })))
    }

    /// Takes in what `file` leaves: `vars` it captured or set, those with a name in
    /// `secrets` as secrets. The other `secrets` are values to redact.
    pub fn take_in(
        &self,
        file: &str,
        vars: &BTreeMap<String, Value>,
        secrets: &BTreeMap<String, String>,
    ) {
        let Ok(mut s) = self.0.lock() else { return };
        for (name, value) in vars {
            if s.fixed.contains(name) {
                continue;
            }
            // What stood here before is redacted from now on, whatever replaces it.
            if let Some((old, _)) = s.secrets.remove(name) {
                s.former.insert(old);
            }
            s.vars.remove(name);
            match secrets.get(name) {
                Some(secret) => {
                    s.secrets
                        .insert(name.clone(), (secret.clone(), file.to_string()));
                }
                None => {
                    s.vars
                        .insert(name.clone(), (value.clone(), file.to_string()));
                }
            }
        }
        let own = secrets
            .iter()
            .filter(|(name, value)| !vars.contains_key(*name) && !value.is_empty());
        s.former.extend(own.map(|(_, v)| v.clone()));
    }

    /// Adds the passed values to what the next file starts with: its variables, where each
    /// is from, its secrets and its Hurl arguments (secrets are left to the caller).
    pub fn give(
        &self,
        vars: &mut BTreeMap<String, Value>,
        sources: &mut BTreeMap<String, String>,
        secrets: &mut BTreeMap<String, String>,
        args: &mut Vec<String>,
    ) {
        let Ok(s) = self.0.lock() else { return };
        for (name, (value, file)) in &s.vars {
            vars.insert(name.clone(), value.clone());
            sources.insert(name.clone(), file.clone());
            args.extend(["--variable".to_string(), argument(name, value)]);
        }
        for (name, (value, _)) in &s.secrets {
            vars.insert(name.clone(), Value::String(value.clone()));
            sources.insert(name.clone(), "secret".to_string());
            secrets.insert(name.clone(), value.clone());
        }
        let mut n = 0;
        for value in &s.former {
            if secrets.values().any(|v| v == value) {
                continue;
            }
            let name = loop {
                n += 1;
                let name = format!("{}{n}", hurl_script::FORMER_SECRET);
                if !secrets.contains_key(&name) {
                    break name;
                }
            };
            secrets.insert(name, value.clone());
        }
    }

    /// The names of the passed values that are secret.
    pub fn secret_names(&self) -> Vec<String> {
        self.0
            .lock()
            .map(|s| s.secrets.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// When the run started, if results from before it don't count.
    pub fn since(&self) -> Option<DateTime<Utc>> {
        self.0.lock().ok()?.since
    }

    /// Keeps the results of `file`'s requests for [`Passed::steps`].
    pub fn keep_steps<'a>(&self, file: &Path, steps: impl Iterator<Item = &'a StepInfo>) {
        let Ok(mut s) = self.0.lock() else { return };
        if s.dir.as_os_str().is_empty() {
            return;
        }
        let key = real(file);
        let path = match s.steps.get(&key) {
            Some(p) => p.clone(),
            None => s.dir.join(format!("steps-{}.json", s.steps.len())),
        };
        let steps: Vec<&StepInfo> = steps.collect();
        match serde_json::to_vec(&steps).map(|text| fs::write(&path, text)) {
            Ok(Ok(())) => {
                s.steps.insert(key, path);
            }
            _ => {
                tracing::warn!(file = %file.display(), "could not keep the results for steps.from()")
            }
        }
    }

    /// The results of `file`'s requests, if it ran in this run.
    pub fn steps(&self, file: &Path) -> Option<Value> {
        let path = self.0.lock().ok()?.steps.get(&real(file))?.clone();
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }
}

fn real(file: &Path) -> PathBuf {
    file.canonicalize().unwrap_or_else(|_| file.to_path_buf())
}

/// The `name=value` argument of Hurl's `--variable`. Quoted, text stays text, as it does in
/// the cache and in Hurl's own captures: `"42"` doesn't become a number.
fn argument(name: &str, value: &Value) -> String {
    match value {
        Value::String(s) => format!("{name}=\"{s}\""),
        other => format!("{name}={other}"),
    }
}

/// Whether one of `files` reads a variable that a file before it captures, so they can't run
/// at the same time. A name in `fixed` keeps its value and needs no order.
pub fn needs_order(files: &[PathBuf], fixed: &BTreeSet<String>) -> bool {
    let mut captured: HashSet<String> = HashSet::new();
    for file in files {
        let Ok(text) = partial::read(file) else {
            continue;
        };
        // Nothing captured so far and nothing here: no need to parse it.
        if captured.is_empty() && !text.contains("[Captures]") {
            continue;
        }
        let mut own: HashSet<String> = HashSet::new();
        for entry in dataflow::parse_entries(&text) {
            if entry
                .uses
                .iter()
                .any(|name| captured.contains(name) && !own.contains(name))
            {
                return true;
            }
            own.extend(entry.captures);
        }
        captured.extend(own.into_iter().filter(|name| !fixed.contains(name)));
    }
    false
}

/// The `.hurl` file of the project at `root` that captures `name`, other than `file`, and
/// whether it marks the capture `redact`: such a value is never saved for a later run.
pub fn captured_by(root: &Path, file: &Path, name: &str) -> Option<(PathBuf, bool)> {
    let mut files = Vec::new();
    crate::hurl_files_in(root, &mut files).ok()?;
    files.sort();
    let own = real(file);
    files.into_iter().filter(|f| real(f) != own).find_map(|f| {
        let text = fs::read_to_string(&f).ok()?;
        if !text.contains("[Captures]") {
            return None;
        }
        let parsed = hurl_core::parser::parse_hurl_file(&text).ok()?;
        let responses = parsed.entries.iter().filter_map(|e| e.response.as_ref());
        let redacted = responses
            .flat_map(|r| r.captures())
            .find(|c| c.name.to_string() == name)
            .map(|c| c.redacted)?;
        Some((f, redacted))
    })
}
