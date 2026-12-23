//! Turning a folder that already has Hurl files into a project.
//!
//! Such files get their values from the outside: a variables file or `--variable name=value`
//! in a Makefile, a script, a CI workflow or the README. `init` reads those, so the values
//! are known to the editor and to `hurl-tools run` without being typed again. It only reads
//! the repo's own files, and only names them in `.hurl/`; nothing outside it changes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use hurl_runner::hooks::read_dotenv_files;

/// Folders with other people's files or build output.
const SKIPPED: [&str; 8] = [
    "node_modules",
    "target",
    "vendor",
    "dist",
    "build",
    "venv",
    "__pycache__",
    "bower_components",
];
/// Bounds for large repos: files looked at, and the largest one read.
const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 512 * 1024;

/// What a folder's Hurl files need, and where the repo has it.
#[derive(Debug, Default)]
pub struct Existing {
    pub hurl_files: usize,
    /// Variable files the repo passes to Hurl or keeps beside them, relative to the project.
    pub variable_files: Vec<String>,
    /// Others, which give the same names other values: another environment.
    pub other_files: Vec<String>,
    /// Values the repo passes with `--variable`.
    pub values: BTreeMap<String, String>,
    /// Names nothing in the repo gives a value.
    pub missing: BTreeSet<String>,
}

/// Looks at `dir` and the repo it is in. None when it has no Hurl files.
pub fn look(dir: &Path) -> Option<Existing> {
    let dir = dir.canonicalize().ok()?;
    let own = files(&dir);
    let hurl: Vec<&PathBuf> = own.iter().filter(|p| has_extension(p, "hurl")).collect();
    if hurl.is_empty() {
        return None;
    }
    let mut out = Existing {
        hurl_files: hurl.len(),
        ..Default::default()
    };
    out.missing = hurl
        .iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .flat_map(|text| needed(&text))
        .collect();

    let repo = dir.ancestors().find(|a| a.join(".git").exists());
    let repo = repo.unwrap_or(&dir);
    let mut found_files: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut found_values: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    // `vars.env` or `qa.env` beside the Hurl files or above them, also when no script names
    // it. A plain `.env` is the app's, unless a script passes it to Hurl.
    let beside: BTreeSet<&Path> = hurl
        .iter()
        .flat_map(|p| p.ancestors().skip(1).take_while(|a| a.starts_with(&dir)))
        .collect();
    for path in own.iter().filter(|p| has_extension(p, "env")) {
        if path.parent().is_some_and(|d| beside.contains(d)) {
            found_files.insert(path.clone(), 0);
        }
    }
    let around = if repo == dir { own } else { files(repo) };
    for path in around {
        let Some(text) = read_small(&path).filter(|t| t.contains("--variable")) else {
            continue;
        };
        for (option, value) in options(&text) {
            if option == "--variables-file" {
                if let Some(file) = resolve(&value, &path, repo, &dir) {
                    *found_files.entry(file).or_default() += 1;
                }
            } else if let Some((name, value)) = value.split_once('=') {
                if out.missing.contains(name) && !value.is_empty() {
                    let seen = found_values.entry(name.to_string()).or_default();
                    *seen.entry(value.to_string()).or_default() += 1;
                }
            }
        }
    }

    // The file that gives most of what is needed first, then the one named most. One that gives a name again is
    // for another environment: loading both would mix them.
    let mut candidates: Vec<(PathBuf, usize, BTreeSet<String>)> = found_files
        .into_iter()
        .map(|(p, named)| {
            let names = read_dotenv_files(std::slice::from_ref(&p)).into_keys();
            let names = names.filter(|n| out.missing.contains(n)).collect();
            (p, named, names)
        })
        .filter(|(_, _, names): &(_, _, BTreeSet<String>)| !names.is_empty())
        .collect();
    candidates.sort_by_key(|(p, named, names)| {
        (
            std::cmp::Reverse(names.len()),
            std::cmp::Reverse(*named),
            p.clone(),
        )
    });
    for (path, _, names) in candidates {
        let shown = relative(&dir, &path);
        if names.iter().all(|n| out.missing.contains(n)) {
            out.missing.retain(|n| !names.contains(n));
            out.variable_files.push(shown);
        } else {
            out.other_files.push(shown);
        }
    }
    for (name, seen) in found_values {
        if out.missing.remove(&name) {
            let most = seen.into_iter().max_by_key(|(_, n)| *n);
            out.values.extend(most.map(|(value, _)| (name, value)));
        }
    }
    Some(out)
}

/// Variables `text` uses that it doesn't capture or set in `[Options]` itself.
fn needed(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find("{{") {
        rest = &rest[at + 2..];
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            .collect();
        if name.starts_with(char::is_alphabetic)
            && !["newUuid", "newDate", "getEnv"].contains(&name.as_str())
        {
            names.insert(name);
        }
    }
    if let Ok(file) = hurl_core::parser::parse_hurl_file(text) {
        for entry in &file.entries {
            for option in entry.request.options() {
                if let hurl_core::ast::OptionKind::Variable(def) = &option.kind {
                    names.remove(&def.name);
                }
            }
            for capture in entry.response.iter().flat_map(|r| r.captures()) {
                names.remove(&capture.name.to_string());
            }
        }
    }
    names
}

/// `--variable` and `--variables-file` in `text` with their values. Values the shell or a
/// template fills in (`$HOST`, `<token>`, `{{ .Values.host }}`) are left out.
fn options(text: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("--variable") {
        rest = &rest[at..];
        let option = if rest.starts_with("--variables-file") {
            "--variables-file"
        } else {
            "--variable"
        };
        rest = &rest[option.len()..];
        let Some(value) = rest.strip_prefix([' ', '=']) else {
            continue;
        };
        if let Some(value) = word(value.trim_start_matches(' ')) {
            out.push((option, value));
        }
    }
    out
}

/// The first shell word of `text`, without its quotes. None when it isn't plain text.
fn word(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut quote = None;
    for c in text.chars() {
        match (c, quote) {
            ('$' | '`' | '<' | '{' | '\\' | '\n' | '\r', _) => {
                if quote.is_none() && matches!(c, '`' | '\n' | '\r') {
                    break;
                }
                return None;
            }
            (c, Some(q)) if c == q => quote = None,
            ('"' | '\'', None) => quote = Some(c),
            (c, None) if c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')' | ',') => break,
            _ => out.push(c),
        }
    }
    (quote.is_none() && !out.is_empty()).then_some(out)
}

/// The file `named` in a script: from the script's folder or one above it, or from the
/// project. Only files of the repo count.
fn resolve(named: &str, script: &Path, repo: &Path, project: &Path) -> Option<PathBuf> {
    let above = script
        .ancestors()
        .skip(1)
        .take_while(|a| a.starts_with(repo));
    above
        .chain([project])
        .map(|base| base.join(named))
        .find(|p| p.is_file())
        .and_then(|p| p.canonicalize().ok())
        .filter(|p| p.starts_with(repo))
}

/// `path` from `dir`, with `/` and `..` where needed.
fn relative(dir: &Path, path: &Path) -> String {
    let shared = dir
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .count();
    let up = dir.components().skip(shared).map(|_| "..".to_string());
    let down = path
        .components()
        .skip(shared)
        .map(|c| c.as_os_str().to_string_lossy().into_owned());
    up.chain(down).collect::<Vec<_>>().join("/")
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|e| e == extension)
}

fn read_small(path: &Path) -> Option<String> {
    let small = fs::metadata(path).is_ok_and(|m| m.len() <= MAX_BYTES);
    small.then(|| fs::read_to_string(path).ok()).flatten()
}

/// Files under `dir`, in order. Links are not followed, so a loop can't trap it.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let mut entries: Vec<_> = fs::read_dir(&d).into_iter().flatten().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                let hidden = name.starts_with('.') && name != ".github" && name != ".circleci";
                if !hidden && !SKIPPED.contains(&&*name) {
                    dirs.push(e.path());
                }
            } else if kind.is_file() {
                out.push(e.path());
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = tmp.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        tmp
    }

    #[test]
    fn a_folder_without_hurl_files_is_new() {
        let tmp = repo(&[("node_modules/x/a.hurl", "GET {{host}}\n")]);
        assert!(look(tmp.path()).is_none());
    }

    #[test]
    fn values_come_from_what_the_repo_passes_to_hurl() {
        let tmp = repo(&[
            (".git/HEAD", ""),
            (
                "api/a.hurl",
                "GET {{url}}/a?k={{key}}\nHTTP 200\n[Captures]\nid: jsonpath \"$.id\"\n\nGET {{url}}/{{id}}/{{tenant}}/{{newUuid}}/{{run}}\n",
            ),
            ("api/vars.env", "url=http://localhost:1\n"),
            ("api/qa.env", "url=http://qa\n"),
            ("other/vars.env", "nothing=1\n"),
            (
                ".github/workflows/ci.yml",
                "run: |\n  hurl --variables-file api/vars.env \\\n    --variable tenant=acme --variable 'key=a b' --variable run=$(date) api/*.hurl\n",
            ),
            (
                "Makefile",
                "test:\n\thurl --variables-file api/vars.env api\nqa:\n\thurl --variables-file=api/qa.env --variable unused=1 api\n\thurl --variables-file other/vars.env other\n\thurl --variables-file $(ENV) x\n",
            ),
        ]);
        let found = look(&tmp.path().join("api")).unwrap();
        assert_eq!(found.hurl_files, 1);
        // Same names in both: one is loaded, the other is another environment.
        assert_eq!(found.variable_files, ["vars.env"]);
        assert_eq!(found.other_files, ["qa.env"]);
        let values: Vec<_> = found
            .values
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        assert_eq!(values, ["key=a b", "tenant=acme"]);
        assert_eq!(found.missing.into_iter().collect::<Vec<_>>(), ["run"]);
    }

    #[test]
    fn files_outside_the_repo_are_not_used() {
        let tmp = repo(&[
            ("secret.env", "host=x\n"),
            ("repo/.git/HEAD", ""),
            ("repo/a.hurl", "GET {{host}}\n"),
            (
                "repo/run.sh",
                "hurl --variables-file ../secret.env a.hurl\n",
            ),
        ]);
        let found = look(&tmp.path().join("repo")).unwrap();
        assert!(found.variable_files.is_empty() && found.other_files.is_empty());
        assert!(found.missing.contains("host"));
    }

    #[test]
    fn only_plain_words_are_values() {
        let text = "--variable a=1 --variable \"b=x y\" --variable c=$C --variable d=<token> \
                    --variables-file=e.env; --variable \"f=$F\" `--variable g=2` --variable h=http://x/{id}";
        let got: Vec<_> = options(text).into_iter().map(|(_, v)| v).collect();
        assert_eq!(got, ["a=1", "b=x y", "e.env", "g=2"]);
    }

    #[test]
    fn env_files_beside_the_hurl_files_count_but_not_the_apps_own() {
        let tmp = repo(&[
            (".env", "host=x\nport=1\n"),
            ("api/hurl.env", "host=y\n"),
            ("api/v1/a.hurl", "GET {{host}}:{{port}}\n"),
            ("app/prod.env", "port=2\n"),
        ]);
        let found = look(tmp.path()).unwrap();
        assert_eq!(found.variable_files, ["api/hurl.env"]);
        assert_eq!(found.missing.into_iter().collect::<Vec<_>>(), ["port"]);
    }
}
