//! The order in which a variable's definitions win, lowest first:
//!
//! 1. `HURL_VARIABLE_<name>` in the environment.
//! 2. Each level, from the workspace down to the project, so the nearest wins. In a level:
//!    `.env`, `.env.local`, `.env.<HURL_ENV>`; for the project itself, what its requests
//!    captured; the files its settings name (`variables.files`); its settings
//!    (`variables.inline`).
//! 3. The profile, `--variable`, then secrets.
//!
//! Hurl has one rule of its own: any `--variable` beats every `--variables-file`. So
//! [`Order::overridden`] tells which settings of an upper level must be left out for a
//! nearer level's file to win.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::dotenv;
use crate::levels::{self, Level};

/// What a file with variables is to its level. In a level, the later kind wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// `.env`, `.env.local` or `.env.<HURL_ENV>`.
    Env,
    /// What requests captured ([`crate::profile_files::capture_file`]).
    Captures,
    /// A file that settings name in `variables.files`.
    Named,
}

/// A file with variables, and the level it counts for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    /// The place of its level in the project's levels, 0 for the outermost.
    pub level: usize,
    pub kind: Kind,
}

/// The files that give a project's runs their variables, lowest precedence first.
#[derive(Debug, Clone)]
pub struct Order {
    levels: Vec<Level>,
    pub files: Vec<File>,
}

/// One place that gives a variable a value.
#[derive(Debug, Clone, PartialEq)]
pub struct Definition {
    pub value: Value,
    pub file: PathBuf,
    /// The place of its level in the project's levels, 0 for the outermost.
    pub level: usize,
    /// `None` for the settings themselves (`variables.inline`).
    pub kind: Option<Kind>,
}

/// Everything that gives a variable a value in the project at `root`, by name, the winning
/// definition last. `captures` too, when given. The profile, `--variable`, secrets and the
/// environment are not files of a level: they are left to the caller.
pub fn definitions(root: &Path, captures: Option<&Path>) -> BTreeMap<String, Vec<Definition>> {
    let levels = levels::levels(root);
    let naming = naming_level(&levels);
    let list = naming.map(|l| (&levels[l], levels[l].settings()));
    let named: Vec<PathBuf> = list
        .iter()
        .flat_map(|(l, s)| {
            let files = s["variables"]["files"].as_array().into_iter().flatten();
            files.filter_map(|f| Some(l.dir.join(f.as_str()?)))
        })
        .collect();
    let order = Order::new(root, &levels, &named, naming, captures);
    let mut out: BTreeMap<String, Vec<Definition>> = BTreeMap::new();
    for (level, l) in order.levels.iter().enumerate() {
        let mut add = |name: String, value: Value, file: &Path, kind: Option<Kind>| {
            out.entry(name).or_default().push(Definition {
                value,
                file: file.to_path_buf(),
                level,
                kind,
            });
        };
        for f in order.files.iter().filter(|f| f.level == level) {
            for (name, value) in dotenv::read(std::slice::from_ref(&f.path)) {
                add(name, value, &f.path, Some(f.kind));
            }
        }
        if let Some(inline) = l.settings()["variables"]["inline"].as_object() {
            for (name, value) in inline.iter().filter(|(_, v)| !v.is_null()) {
                add(name.clone(), value.clone(), &l.settings_path(), None);
            }
        }
    }
    out
}

/// The environment that `HURL_ENV` names, whose `.env.<name>` files count.
pub fn hurl_env() -> Option<String> {
    std::env::var("HURL_ENV").ok().filter(|e| !e.is_empty())
}

/// The nearest of `levels` whose settings have `variables.files`: its list replaces those
/// of the levels above it.
pub fn naming_level(levels: &[Level]) -> Option<usize> {
    levels
        .iter()
        .rposition(|l| l.settings()["variables"]["files"].is_array())
}

impl Order {
    /// The order for the project at `root` with its `levels` ([`crate::levels::levels`]).
    /// `named` are the files its settings name, which count for the level `naming`
    /// ([`naming_level`]), or for the project itself with `None`. `captures` counts for the
    /// project when it exists.
    pub fn new(
        root: &Path,
        levels: &[Level],
        named: &[PathBuf],
        naming: Option<usize>,
        captures: Option<&Path>,
    ) -> Self {
        // A project in the home folder has no levels, but files all the same.
        let levels = match levels {
            [] => vec![Level {
                dir: root.to_path_buf(),
            }],
            _ => levels.to_vec(),
        };
        let nearest = levels.len() - 1;
        let hurl_env = hurl_env();
        let mut files: Vec<File> = Vec::new();
        for (level, l) in levels.iter().enumerate() {
            let env = l.env_files(hurl_env.as_deref());
            files.extend(env.into_iter().map(|path| File {
                path,
                level,
                kind: Kind::Env,
            }));
        }
        if let Some(captures) = captures.filter(|c| c.is_file()) {
            files.push(File {
                path: root.join(captures),
                level: nearest,
                kind: Kind::Captures,
            });
        }
        for path in named.iter().map(|f| root.join(f)) {
            if !files.iter().any(|f| f.path == path) {
                files.push(File {
                    path,
                    level: naming.unwrap_or(nearest),
                    kind: Kind::Named,
                });
            }
        }
        // Stable: files of the same level and kind keep their order.
        files.sort_by_key(|f| (f.level, f.kind));
        Self { levels, files }
    }

    /// The files' paths, lowest precedence first, as Hurl's `--variables-file` takes them.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| f.path.clone()).collect()
    }

    /// Whether settings read from `settings_file` are the project's own, not inherited.
    pub fn is_own(&self, settings_file: &Path) -> bool {
        self.level_of(settings_file)
            .is_none_or(|l| l + 1 == self.levels.len())
    }

    fn level_of(&self, settings_file: &Path) -> Option<usize> {
        self.levels
            .iter()
            .position(|l| l.settings_path() == settings_file)
    }

    /// The settings variables that a file of a nearer level also defines, so the file must
    /// win. `origins` has each variable with the settings file it is from.
    pub fn overridden<'a>(
        &self,
        origins: impl IntoIterator<Item = (&'a String, &'a PathBuf)>,
    ) -> Vec<String> {
        let nearer: Vec<BTreeSet<String>> = (0..self.levels.len())
            .map(|level| self.names(|f| f.level > level))
            .collect();
        origins
            .into_iter()
            .filter(|(name, from)| {
                self.level_of(from)
                    .is_some_and(|l| nearer[l].contains(*name))
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// The variables in files that win over captured values.
    pub fn over_captures(&self) -> BTreeSet<String> {
        self.names(|f| f.level + 1 == self.levels.len() && f.kind > Kind::Captures)
    }

    fn names(&self, which: impl Fn(&File) -> bool) -> BTreeSet<String> {
        let files = self.files.iter().filter(|f| which(f));
        let paths: Vec<PathBuf> = files.map(|f| f.path.clone()).collect();
        dotenv::read(&paths).into_keys().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::levels::{levels, merged_settings};
    use std::collections::BTreeMap;
    use std::fs;

    fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".git")).unwrap();
        for (name, text) in files {
            let path = tmp.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let root = tmp.path().join("p");
        (tmp, root)
    }

    fn order(root: &Path) -> (Order, BTreeMap<String, PathBuf>) {
        let lv = levels(root);
        let (settings, origins) = merged_settings(&lv);
        let named: Vec<PathBuf> = settings["variables"]["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| PathBuf::from(f.as_str().unwrap()))
            .collect();
        let captures = root.join(".hurl/.env.cache");
        let order = Order::new(root, &lv, &named, naming_level(&lv), Some(&captures));
        (order, origins.into_iter().collect())
    }

    fn shown(order: &Order, root: &Path) -> Vec<String> {
        let top = root.parent().unwrap();
        let names = order.files.iter().map(|f| f.path.strip_prefix(top));
        names
            .map(|p| p.unwrap().display().to_string().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn the_nearest_level_wins_and_a_levels_files_win_over_captures() {
        let named = r#"{"variables": {"files": ["vars.env"]}}"#;
        let files = [
            (".hurl/.env", "a=1\n"),
            (".hurl/settings.json", named),
            ("vars.env", "a=2\n"),
            ("p/.hurl/.env", "a=3\n"),
            ("p/.hurl/.env.cache", "a=4\n"),
        ];
        let (_tmp, root) = project(&files);
        assert_eq!(
            shown(&order(&root).0, &root),
            [
                ".hurl/.env",
                "vars.env",
                "p/.hurl/.env",
                "p/.hurl/.env.cache"
            ]
        );
        assert!(order(&root).0.over_captures().is_empty());
        // The project's own list replaces the workspace's, and wins over captures.
        fs::write(root.join(".hurl/settings.json"), named).unwrap();
        fs::write(root.join("vars.env"), "a=5\n").unwrap();
        let got = order(&root).0;
        assert_eq!(
            shown(&got, &root),
            [
                ".hurl/.env",
                "p/.hurl/.env",
                "p/.hurl/.env.cache",
                "p/vars.env"
            ]
        );
        assert!(got.over_captures().contains("a"));
    }

    #[test]
    fn any_file_of_a_nearer_level_overrides_upper_settings() {
        let files = [
            (
                ".hurl/settings.json",
                r#"{"variables": {"inline": {"env": 1, "cap": 1, "named": 1, "ws": 1, "own": 1}}}"#,
            ),
            (".hurl/.env", "ws=2\n"),
            ("p/.hurl/.env", "env=2\nown=2\n"),
            ("p/.hurl/.env.cache", "cap=2\n"),
            (
                "p/.hurl/settings.json",
                r#"{"variables": {"inline": {"own": 3}, "files": ["vars.env"]}}"#,
            ),
            ("p/vars.env", "named=2\n"),
        ];
        let (_tmp, root) = project(&files);
        let (order, origins) = order(&root);
        assert_eq!(order.overridden(&origins), ["cap", "env", "named"]);
        let captures = root.join(".hurl/.env.cache");
        let all = definitions(&root, Some(&captures));
        let wins = |name: &str| all[name].last().unwrap().value.clone();
        for name in ["env", "cap", "named"] {
            assert_eq!(wins(name), "2", "{name}");
        }
        assert_eq!((wins("own"), wins("ws")), (3.into(), 1.into()));
        assert!(!definitions(&root, None)["cap"].iter().any(|d| d.level == 1));
        assert!(order.is_own(&origins["own"]) && !order.is_own(&origins["ws"]));
    }

    #[test]
    fn a_folder_without_levels_has_its_own_files() {
        let (_tmp, root) = project(&[("p/.hurl/.env", "a=1\n"), ("p/x.env", "a=2\n")]);
        let named = [PathBuf::from("x.env"), root.join(".hurl/.env")];
        let order = Order::new(&root, &[], &named, None, None);
        assert_eq!(shown(&order, &root), ["p/.hurl/.env", "p/x.env"]);
    }
}
