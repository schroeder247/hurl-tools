//! Workspaces and projects: every folder with a `.hurl/` is a level. A run sees the
//! levels from the workspace down to the nearest one, and the nearest wins.
//!
//! - Levels stop at the repository root (a folder with `.git`), the home folder, the
//!   filesystem root, or a level whose settings say `"inherit": false` (a standalone
//!   project).
//! - Settings merge from the top level down: objects merge key by key, anything else is
//!   replaced. Relative `variables.files` of a level are taken from that level's folder.
//! - Each level's `.env`, `.env.local` and `.env.<HURL_ENV>` apply in that order, upper
//!   levels first, so the nearest level's files win.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// One folder with a `.hurl/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    /// The folder that holds `.hurl/`.
    pub dir: PathBuf,
}

impl Level {
    pub fn hurl_dir(&self) -> PathBuf {
        self.dir.join(".hurl")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.hurl_dir().join("settings.json")
    }

    /// The level's settings, `Null` when it has none or they do not parse.
    pub fn settings(&self) -> Value {
        fs::read_to_string(self.settings_path())
            .ok()
            .and_then(|s| crate::jsonc::parse(&s).ok())
            .unwrap_or(Value::Null)
    }

    /// Whether the level stops inheritance from above (`"inherit": false`).
    pub fn standalone(&self) -> bool {
        self.settings().get("inherit") == Some(&Value::Bool(false))
    }

    /// The level's env files that exist, lowest precedence first.
    pub fn env_files(&self, hurl_env: Option<&str>) -> Vec<PathBuf> {
        let dir = self.hurl_dir();
        let mut names = vec![".env".to_string(), ".env.local".to_string()];
        if let Some(e) = hurl_env {
            names.push(format!(".env.{e}"));
        }
        names
            .into_iter()
            .map(|n| dir.join(n))
            .filter(|p| p.is_file())
            .collect()
    }
}

/// The levels that `start` (a folder) belongs to, the workspace first and the nearest
/// last. Empty when no folder above has a `.hurl/`.
pub fn levels(start: &Path) -> Vec<Level> {
    let start = if start.is_absolute() {
        start.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(start)
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut out = Vec::new();
    for dir in start.ancestors() {
        if home.as_deref() == Some(dir) {
            break;
        }
        if crate::is_project_dir(dir) {
            let level = Level {
                dir: dir.to_path_buf(),
            };
            let standalone = level.standalone();
            out.push(level);
            if standalone {
                break;
            }
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    out.reverse();
    out
}

/// The folder that files of `start`'s workspace must stay inside: the repository root
/// (the nearest folder above with `.git`), else the topmost level, else `start` itself.
/// Never the home folder or above it.
pub fn workspace_boundary(start: &Path) -> PathBuf {
    let start = if start.is_absolute() {
        start.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(start)
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut top = None;
    for dir in start.ancestors() {
        if home.as_deref() == Some(dir) {
            break;
        }
        if dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        if crate::is_project_dir(dir) {
            top = Some(dir.to_path_buf());
        }
    }
    top.unwrap_or(start)
}

/// Merges `over` into `base`: objects key by key, anything else replaced.
/// The `scripts` lists that add up across levels (see [`merged_settings`]).
const HOOK_LISTS: [&str; 3] = ["before", "after", "onError"];

pub fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                merge(b.entry(k).or_insert(Value::Null), v);
            }
        }
        (b, o) => *b = o,
    }
}

/// The settings of `levels` merged, the nearest winning, with each upper level's relative
/// `variables.files` made absolute. Also returns, for each inline variable, the settings
/// file it came from.
pub fn merged_settings(levels: &[Level]) -> (Value, Vec<(String, PathBuf)>) {
    let mut merged = Value::Object(Default::default());
    let mut origins: Vec<(String, PathBuf)> = Vec::new();
    for level in levels {
        let mut s = level.settings();
        if !s.is_object() {
            continue;
        }
        if let Some(files) = s
            .get_mut("variables")
            .and_then(|v| v.get_mut("files"))
            .and_then(Value::as_array_mut)
        {
            for f in files.iter_mut() {
                if let Some(p) = f.as_str().filter(|p| Path::new(p).is_relative()) {
                    *f = Value::String(level.dir.join(p).display().to_string());
                }
            }
        }
        if let Some(inline) = s
            .get("variables")
            .and_then(|v| v.get("inline"))
            .and_then(Value::as_object)
        {
            for k in inline.keys() {
                origins.retain(|(n, _)| n != k);
                origins.push((k.clone(), level.settings_path()));
            }
        }
        // A nearer level's `auth` with another method replaces the block (see
        // `auth::overlay`); the same method merges key by key.
        if let (Some(over), Some(m)) = (s.get("auth"), merged.as_object_mut()) {
            let base_method = m.get("auth").and_then(|a| a.get("method"));
            if over.get("method").is_some_and(|om| Some(om) != base_method) {
                m.remove("auth");
            }
        }
        // Hooks for every request add up across levels instead of replacing each other:
        // a project's own `scripts.before` keeps the workspace's, which run first.
        if let (Some(over), Some(base)) = (
            s.get_mut("scripts").and_then(Value::as_object_mut),
            merged.get("scripts").and_then(Value::as_object),
        ) {
            for phase in HOOK_LISTS {
                let (Some(upper), Some(Value::Array(own))) = (
                    base.get(phase).and_then(Value::as_array),
                    over.get_mut(phase),
                ) else {
                    continue;
                };
                let mut all = upper.clone();
                for script in own.drain(..) {
                    if !all.contains(&script) {
                        all.push(script);
                    }
                }
                *own = all;
            }
        }
        merge(&mut merged, s);
    }
    (merged, origins)
}

/// Every env file of `levels`, lowest precedence first.
pub fn env_files(levels: &[Level], hurl_env: Option<&str>) -> Vec<PathBuf> {
    levels.iter().flat_map(|l| l.env_files(hurl_env)).collect()
}

/// Inline settings variables (by name, with the settings file each came from) that a
/// nearer level's env file also defines, so the env file must win.
///
/// Hurl lets `--variable` (settings) win over `--variables-file` (.env), which is right
/// within one level but wrong across levels: a project's own `.env` must win over the
/// workspace's settings, as every other value does ("nearest wins").
pub fn shadowed_inline(
    origins: &std::collections::HashMap<String, PathBuf>,
    env_files: &[PathBuf],
) -> Vec<String> {
    // The folder holding `.hurl/` for a file inside it.
    let level_of = |file: &Path| file.parent().and_then(Path::parent).map(Path::to_path_buf);
    let mut shadowed = Vec::new();
    for (name, origin) in origins {
        let Some(origin_level) = level_of(origin) else {
            continue;
        };
        let defines = env_files
            .iter()
            .filter(|f| {
                level_of(f).is_some_and(|l| l != origin_level && l.starts_with(&origin_level))
            })
            .flat_map(|f| crate::hooks::read_dotenv_files(std::slice::from_ref(f)).into_keys())
            .any(|k| &k == name);
        if defines {
            shadowed.push(name.clone());
        }
    }
    shadowed.sort();
    shadowed
}

/// The scripts folders (`.hurl/scripts`) of the levels above `root`, nearest first: hooks
/// a project does not have itself come from its workspace.
pub fn inherited_script_dirs(root: &Path) -> Vec<PathBuf> {
    let lv = levels(root);
    lv.iter()
        .rev()
        .filter(|l| l.dir != root)
        .map(|l| l.hurl_dir().join("scripts"))
        .filter(|d| d.is_dir())
        .collect()
}

/// `path` as seen from `from`: relative, with `../` for upper levels, `/` separators.
pub fn shown_from(path: &Path, from: &Path) -> String {
    let rel = match path.strip_prefix(from) {
        Ok(r) => r.to_path_buf(),
        Err(_) => {
            let mut up = PathBuf::new();
            let mut base = from;
            loop {
                if let Ok(r) = path.strip_prefix(base) {
                    break up.join(r);
                }
                match base.parent() {
                    Some(p) => {
                        up.push("..");
                        base = p;
                    }
                    None => break path.to_path_buf(),
                }
            }
        }
    };
    rel.display().to_string().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn finds_levels_up_to_the_repository_and_merges_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        write(
            &root.join(".hurl/settings.json"),
            r#"{"variables": {"inline": {"host": "ws", "region": "eu"}, "files": ["vars.env"]},
                "profiles": {"dev": {"variables": {"host": "dev-ws"}}}, "http": {"insecure": true}}"#,
        );
        write(&root.join(".hurl/.env"), "token=ws\nshared=1\n");
        write(
            &root.join("apis/pets/.hurl/settings.json"),
            r#"{"variables": {"inline": {"host": "pets"}}, "profiles": {"prod": {}}}"#,
        );
        write(&root.join("apis/pets/.hurl/.env"), "token=pets\n");
        let lv = levels(&root.join("apis/pets/sub"));
        assert_eq!(
            lv.iter().map(|l| l.dir.clone()).collect::<Vec<_>>(),
            [root.to_path_buf(), root.join("apis/pets")]
        );
        let (s, origins) = merged_settings(&lv);
        assert_eq!(s["variables"]["inline"]["host"], "pets");
        assert_eq!(s["variables"]["inline"]["region"], "eu");
        assert_eq!(s["http"]["insecure"], true);
        assert!(s["profiles"]["dev"].is_object() && s["profiles"]["prod"].is_object());
        assert_eq!(
            s["variables"]["files"][0],
            root.join("vars.env").display().to_string()
        );
        assert!(origins.contains(&("host".into(), root.join("apis/pets/.hurl/settings.json"))));
        assert!(origins.contains(&("region".into(), root.join(".hurl/settings.json"))));
        assert_eq!(
            env_files(&lv, None),
            [root.join(".hurl/.env"), root.join("apis/pets/.hurl/.env")]
        );
        assert_eq!(
            shown_from(&root.join(".hurl/.env"), &root.join("apis/pets")),
            "../../.hurl/.env"
        );
    }

    #[test]
    fn a_standalone_project_does_not_inherit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        write(&root.join(".hurl/settings.json"), "{}");
        write(&root.join("p/.hurl/settings.json"), r#"{"inherit": false}"#);
        let lv = levels(&root.join("p"));
        assert_eq!(lv.len(), 1);
        assert_eq!(lv[0].dir, root.join("p"));
    }

    #[test]
    fn hooks_for_every_request_add_up_across_levels() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        write(
            &root.join(".hurl/settings.json"),
            r#"{"scripts": {"before": ["identify.js"], "onError": ["retry.js"], "timeoutMs": 9}}"#,
        );
        write(
            &root.join("p/.hurl/settings.json"),
            r#"{"scripts": {"before": ["session.js", "identify.js"], "after": ["log.js"]}}"#,
        );
        let (s, _) = merged_settings(&levels(&root.join("p")));
        assert_eq!(
            s["scripts"]["before"],
            serde_json::json!(["identify.js", "session.js"])
        );
        assert_eq!(s["scripts"]["after"], serde_json::json!(["log.js"]));
        assert_eq!(s["scripts"]["onError"], serde_json::json!(["retry.js"]));
        assert_eq!(s["scripts"]["timeoutMs"], 9);
    }
}
