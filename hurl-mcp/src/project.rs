//! What the server knows about the folder it serves: its projects (folders with `.hurl/`),
//! their merged settings, profiles, variables and `.hurl` files. Read-only.

use hurl_runner::levels::{self, Level};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Folders never searched for projects or requests.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "vendor",
    ".hurl",
];

/// How deep below the served folder projects and files are looked for.
const MAX_DEPTH: usize = 10;

/// Every folder at or below `root` that has a `.hurl/` folder, nearest first.
pub fn find_projects(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_dirs(root, 0, &mut |dir| {
        if dir.join(".hurl").is_dir() {
            out.push(dir.to_path_buf());
        }
    });
    if out.is_empty() {
        out.push(root.to_path_buf());
    }
    out
}

fn walk_dirs(dir: &Path, depth: usize, f: &mut dyn FnMut(&Path)) {
    f(dir);
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = read
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            !SKIP_DIRS.contains(&name.as_ref())
        })
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for d in dirs {
        walk_dirs(&d, depth + 1, f);
    }
}

/// The `.hurl` files of the project in `dir`, without those of projects nested in it.
pub fn hurl_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_files(dir, dir, 0, &mut out);
    out.sort();
    out
}

fn collect_files(project: &Path, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for e in read.flatten() {
        let path = e.path();
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            let name = e.file_name();
            if SKIP_DIRS.contains(&name.to_string_lossy().as_ref()) {
                continue;
            }
            // A nested project is its own.
            if path != project && path.join(".hurl").is_dir() {
                continue;
            }
            collect_files(project, &path, depth + 1, out);
        } else if t.is_file() && path.extension().is_some_and(|x| x == "hurl") {
            out.push(path);
        }
    }
}

/// The project a file belongs to: the nearest folder with `.hurl/` at or below `root`
/// that contains it, else `root`.
pub fn project_of(file: &Path, root: &Path) -> PathBuf {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if !d.starts_with(root) {
            break;
        }
        if d.join(".hurl").is_dir() {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    root.to_path_buf()
}

/// Where a value of a variable comes from.
#[derive(Debug, Clone)]
pub struct VarSource {
    pub value: String,
    /// `settings`, `profile <name>`, or the env file's name.
    pub source: String,
    pub file: PathBuf,
}

/// A project: its levels (workspace levels above it, then itself) and merged settings.
pub struct Project {
    pub dir: PathBuf,
    pub levels: Vec<Level>,
    pub settings: Value,
}

impl Project {
    pub fn load(dir: &Path) -> Self {
        let levels = levels::levels(dir);
        let (settings, _) = levels::merged_settings(&levels);
        Self {
            dir: dir.to_path_buf(),
            levels,
            settings,
        }
    }

    pub fn profiles(&self) -> Vec<String> {
        let mut names: Vec<String> = self.settings["profiles"]
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Every definition of every variable, lowest precedence first: env files of each
    /// level (upper levels first), inline settings, then the profile's variables.
    pub fn variables(&self, profile: Option<&str>) -> BTreeMap<String, Vec<VarSource>> {
        let mut out: BTreeMap<String, Vec<VarSource>> = BTreeMap::new();
        for file in levels::env_files(&self.levels, None) {
            for (name, value) in read_env_file(&file) {
                let source = file
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                out.entry(name).or_default().push(VarSource {
                    value,
                    source,
                    file: file.clone(),
                });
            }
        }
        let settings_file = self.dir.join(".hurl/settings.json");
        let mut add = |obj: &Value, source: String| {
            for (name, v) in obj.as_object().into_iter().flatten() {
                out.entry(name.clone()).or_default().push(VarSource {
                    value: value_text(v),
                    source: source.clone(),
                    file: settings_file.clone(),
                });
            }
        };
        add(&self.settings["variables"]["inline"], "settings".into());
        if let Some(p) = profile {
            add(
                &self.settings["profiles"][p]["variables"],
                format!("profile {p}"),
            );
        }
        out
    }

    /// Names of the secrets this project needs (never their values).
    pub fn secret_names(&self) -> Vec<String> {
        let vars = &self.settings["variables"];
        let mut names: Vec<String> = ["requiredSecrets", "required_secrets"]
            .iter()
            .flat_map(|k| vars[*k].as_array().cloned().unwrap_or_default())
            .filter_map(|v| v.as_str().map(str::to_string))
            .chain(
                vars["secrets"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.clone()),
            )
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The `mcp` settings, with a profile's `mcp` merged over them.
    pub fn mcp_settings(&self, profile: Option<&str>) -> Value {
        let mut base = self.settings["mcp"].clone();
        if !base.is_object() {
            base = Value::Object(Map::new());
        }
        if let Some(over) = profile.map(|p| &self.settings["profiles"][p]["mcp"]) {
            if over.is_object() {
                levels::merge(&mut base, over.clone());
            }
        }
        base
    }

    /// A summary for agents: levels, profiles, variables (sensitive values hidden),
    /// secret names, auth method, and the agent policy per profile.
    pub fn summary(&self, root: &Path) -> Value {
        let rel = |p: &Path| display_path(p, root);
        let vars = self.variables(None);
        let variables: Vec<Value> = vars
            .iter()
            .map(|(name, defs)| {
                let winner = defs.last();
                let hidden = is_sensitive(name);
                json!({
                    "name": name,
                    "value": if hidden { Value::Null } else { winner.map(|w| Value::String(w.value.clone())).unwrap_or(Value::Null) },
                    "hidden": hidden,
                    "source": winner.map(|w| w.source.clone()),
                    "file": winner.map(|w| rel(&w.file)),
                })
            })
            .collect();
        let profiles: Vec<Value> = self
            .profiles()
            .into_iter()
            .map(|p| {
                let overrides: Vec<String> = self.settings["profiles"][&p]["variables"]
                    .as_object()
                    .map(|o| o.keys().cloned().collect())
                    .unwrap_or_default();
                let policy = crate::policy::Policy::load(self, Some(&p));
                json!({"name": p, "variables": overrides, "agentPolicy": policy.summary()})
            })
            .collect();
        let policy = crate::policy::Policy::load(self, None);
        json!({
            "dir": rel(&self.dir),
            "levels": self.levels.iter().map(|l| rel(&l.dir)).collect::<Vec<_>>(),
            "profiles": profiles,
            "variables": variables,
            "secrets": self.secret_names(),
            "auth": self.settings["auth"].get("method").cloned()
                .or_else(|| self.settings["auth"].as_str().map(|s| Value::String(s.into()))),
            "agentPolicy": policy.summary(),
            "files": hurl_files(&self.dir).iter().map(|f| rel(f)).collect::<Vec<_>>(),
        })
    }
}

impl Project {
    /// Values that must never reach an agent: secrets (`HURL_SECRET_*`, settings
    /// `variables.secrets`), values of variables with sensitive names (`API_KEY`, `token`,
    /// …) in any profile, and cached auth tokens. Short values are left out, so masking
    /// them doesn't garble ordinary text.
    pub fn sensitive_values(&self) -> Vec<String> {
        let mut out: Vec<String> = std::env::vars()
            .filter(|(k, _)| k.starts_with("HURL_SECRET_"))
            .map(|(_, v)| v)
            .collect();
        out.extend(
            self.settings["variables"]["secrets"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(_, v)| v.as_str().map(str::to_string)),
        );
        let mut profiles: Vec<Option<String>> = vec![None];
        profiles.extend(self.profiles().into_iter().map(Some));
        for p in profiles {
            for (name, defs) in self.variables(p.as_deref()) {
                if is_sensitive(&name) {
                    out.extend(defs.into_iter().map(|d| d.value));
                }
            }
        }
        let mut dirs: Vec<PathBuf> = self.levels.iter().map(|l| l.dir.clone()).collect();
        dirs.push(self.dir.clone());
        for dir in dirs {
            let Ok(read) = fs::read_dir(dir.join(hurl_runner::auth::TOKEN_CACHE_DIR)) else {
                continue;
            };
            for e in read.flatten() {
                let Ok(text) = fs::read_to_string(e.path()) else {
                    continue;
                };
                let Ok(doc) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                for key in ["access_token", "refresh_token", "id_token"] {
                    if let Some(v) = doc[key].as_str() {
                        out.push(v.to_string());
                    }
                }
            }
        }
        let mut out: Vec<String> = out
            .into_iter()
            .map(|v| v.trim().trim_matches('"').to_string())
            .filter(|v| v.chars().count() >= 6)
            .collect();
        // Longest first, so a value that contains another is masked whole.
        out.sort_by_key(|v| std::cmp::Reverse(v.len()));
        out.dedup();
        out
    }
}

/// Replaces every occurrence of a sensitive value in the strings of `value` with `***`.
pub fn redact(value: &mut Value, secrets: &[String]) {
    if secrets.is_empty() {
        return;
    }
    match value {
        Value::String(s) => {
            for secret in secrets {
                if s.contains(secret.as_str()) {
                    *s = s.replace(secret.as_str(), "***");
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| redact(v, secrets)),
        Value::Object(map) => map.values_mut().for_each(|v| redact(v, secrets)),
        _ => {}
    }
}

/// `name=value` pairs of an env file, read the way runs read it.
pub fn read_env_file(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(converted) = hurl_runner::dotenv::to_hurl(path, &text) else {
        return Vec::new();
    };
    converted
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.to_string()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Variable or header names whose values are kept out of results.
pub fn is_sensitive(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "pwd",
        "apikey",
        "api_key",
        "api-key",
        "auth",
        "credential",
        "cookie",
        "session",
        "private",
        "signature",
    ]
    .iter()
    .any(|k| n.contains(k))
        || n == "key"
        || n.ends_with("_key")
        || n.ends_with("-key")
}

/// `p` relative to `root` when inside it, with `/` separators.
pub fn display_path(p: &Path, root: &Path) -> String {
    let rel = p.strip_prefix(root).unwrap_or(p);
    let s = rel.to_string_lossy().replace('\\', "/");
    if s.is_empty() {
        ".".into()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_names() {
        for n in [
            "API_KEY",
            "token",
            "access_token",
            "password",
            "Authorization",
            "key",
        ] {
            assert!(is_sensitive(n), "{n}");
        }
        for n in ["host", "user_id", "keyboard", "base_url"] {
            assert!(!is_sensitive(n), "{n}");
        }
    }

    #[test]
    fn sensitive_values_are_masked() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".hurl/cache/auth")).unwrap();
        fs::write(
            dir.path().join(".hurl/.env"),
            "API_KEY=key-abcdef\nhost=http://x\nshort_token=abc\n",
        )
        .unwrap();
        fs::write(
            dir.path().join(".hurl/cache/auth/t.json"),
            r#"{"access_token":"eyJ.token.value","obtained_at":1}"#,
        )
        .unwrap();
        let p = Project::load(dir.path());
        let secrets = p.sensitive_values();
        let mut v = json!({"a": ["key-abcdef here", {"b": "Bearer eyJ.token.value"}], "host": "http://x", "s": "abc"});
        redact(&mut v, &secrets);
        assert_eq!(
            v,
            json!({"a": ["*** here", {"b": "Bearer ***"}], "host": "http://x", "s": "abc"})
        );
    }

    #[test]
    fn nested_projects_keep_their_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(".hurl")).unwrap();
        fs::create_dir_all(root.join("apis/pets/.hurl")).unwrap();
        fs::create_dir_all(root.join("node_modules/x")).unwrap();
        fs::write(root.join("a.hurl"), "GET http://x\n").unwrap();
        fs::write(root.join("apis/pets/b.hurl"), "GET http://x\n").unwrap();
        fs::write(root.join("node_modules/x/c.hurl"), "GET http://x\n").unwrap();
        assert_eq!(find_projects(root).len(), 2);
        assert_eq!(hurl_files(root), vec![root.join("a.hurl")]);
        assert_eq!(
            project_of(&root.join("apis/pets/b.hurl"), root),
            root.join("apis/pets")
        );
    }
}
