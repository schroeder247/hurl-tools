//! Language support for `# @before <script>` and `# @after <script>` hook comments:
//! completion of script names, go to definition and diagnostics for missing scripts or
//! missing exported hook functions.

use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use tower_lsp::lsp_types::*;

/// Where hook scripts live, relative to the project root.
pub const SCRIPTS_DIR: &str = ".hurl/scripts";

static DIRECTIVE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(\s*#\s*)@(before|after|onError)(\s+)(\S*)").unwrap());

/// `vars.set("name", ...)` in a hook script.
static VARS_SET: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"vars\s*\.\s*set\s*\(\s*["'`]([A-Za-z_][A-Za-z0-9_-]*)["'`]"#).unwrap()
});

static EXPORT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?m)^\s*export\s+(?:(?:async\s+)?function\s*\*?\s*(before|after|onError)\b|(?:const|let|var)\s+(before|after|onError)\b)",
    )
    .unwrap()
});

static EXPORT_LIST: Lazy<Regex> = Lazy::new(|| Regex::new(r"export\s*\{([^}]*)\}").unwrap());

/// A hook comment on one line.
#[derive(Debug, Clone, PartialEq)]
pub struct Directive {
    pub phase: &'static str,
    pub name: String,
    /// Character columns of the script name.
    pub start: u32,
    pub end: u32,
}

/// Parses a `# @before name.js` / `# @after name.js` comment.
pub fn parse_directive(line: &str) -> Option<Directive> {
    let caps = DIRECTIVE.captures(line)?;
    let phase = match &caps[2] {
        "before" => "before",
        "onError" => "onError",
        _ => "after",
    };
    let name = caps.get(4)?;
    let start = line[..name.start()].chars().count() as u32;
    Some(Directive {
        phase,
        name: name.as_str().to_string(),
        start,
        end: start + name.as_str().chars().count() as u32,
    })
}

/// Variables that the hooks bound in `content` set with `vars.set("name", ...)`, so
/// `{{name}}` in the file is not reported as undefined. That includes the hooks for every
/// request in `.hurl/settings.json` (`"scripts": {"before": [...]}`) of the project and
/// the workspace levels above it.
pub fn set_variables(content: &str, scripts_dir: &Path) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut seen = HashSet::new();
    let bound = content
        .lines()
        .filter_map(parse_directive)
        .map(|d| d.name)
        .chain(settings_hooks(scripts_dir));
    for name in bound {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(source) = resolve(scripts_dir, &name).and_then(|p| fs::read_to_string(p).ok()) {
            names.extend(VARS_SET.captures_iter(&source).map(|c| c[1].to_string()));
        }
    }
    names
}

/// The hooks for every request named in the settings of the project that owns
/// `scripts_dir` and of the levels it inherits from.
pub fn settings_hooks(scripts_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for dir in script_dirs(scripts_dir) {
        let Some(settings) = dir
            .parent()
            .and_then(|hurl| fs::read_to_string(hurl.join("settings.json")).ok())
            .and_then(|t| hurl_project::jsonc::parse(&t).ok())
        else {
            continue;
        };
        for phase in ["before", "after", "onError"] {
            out.extend(
                settings["scripts"][phase]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_string)),
            );
        }
    }
    out
}

static HURL_RUN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"hurl\.run\(\s*["'`]([^"'`]+)["'`]"#).unwrap());
static RUN_VARS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[^)]*?\bvars\s*:\s*\{([^}]*)\}").unwrap());

/// The variable names a `hurl.run(target, { vars: { a, b: 1 } })` call passes, from the
/// text right after the target.
pub fn run_vars(after: &str) -> Vec<String> {
    let head: String = after.chars().take(400).collect();
    let Some(c) = RUN_VARS.captures(&head) else {
        return Vec::new();
    };
    c[1].split(',')
        .map(|p| {
            p.split(':')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(|ch| ch == '"' || ch == '\'' || ch == '`')
                .to_string()
        })
        .filter(|k| {
            let mut chars = k.chars();
            matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
        })
        .collect()
}

/// The project's `.hurl` files, up to 500.
fn project_files(root: &Path) -> Vec<PathBuf> {
    const SKIP: [&str; 6] = ["node_modules", ".git", ".hurl", "target", "out", "dist"];
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            if out.len() >= 500 {
                return;
            }
            let p = e.path();
            let name = e.file_name();
            let name = name.to_string_lossy();
            if p.is_dir() {
                if !SKIP.contains(&name.as_ref()) {
                    walk(&p, out);
                }
            } else if name.ends_with(".hurl") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(root, &mut files);
    files
}

/// Variables that scripts of other files of the project set. A run passes them on to the
/// files after it and keeps them for later runs, as it does with captures.
pub fn set_in_other_files(file: &Path, root: &Path) -> HashSet<String> {
    let scripts_dir = root.join(SCRIPTS_DIR);
    project_files(root)
        .into_iter()
        .filter(|f| f != file)
        .filter_map(|f| fs::read_to_string(f).ok())
        .flat_map(|content| set_variables(&content, &scripts_dir))
        .collect()
}

/// Variables other files of the project pass to `file` with `hurl.run(..., { vars })`, so a
/// helper file's inputs are not reported as undefined.
pub fn caller_variables(file: &Path, root: &Path) -> HashSet<String> {
    let mut names = HashSet::new();
    let Ok(target) = file.canonicalize() else {
        return names;
    };
    let scripts_dir = root.join(SCRIPTS_DIR);
    for caller in project_files(root) {
        if caller.canonicalize().ok().as_deref() == Some(target.as_path()) {
            continue;
        }
        let Ok(content) = fs::read_to_string(&caller) else {
            continue;
        };
        let dir = caller.parent().unwrap_or(root);
        let mut seen = HashSet::new();
        for line in content.lines() {
            let Some(d) = parse_directive(line) else {
                continue;
            };
            if !seen.insert(d.name.clone()) {
                continue;
            }
            let Some(source) =
                resolve(&scripts_dir, &d.name).and_then(|p| fs::read_to_string(p).ok())
            else {
                continue;
            };
            for m in HURL_RUN.captures_iter(&source) {
                let called = &m[1];
                let hits = [dir.join(called), root.join(called)]
                    .iter()
                    .any(|p| p.canonicalize().ok().as_deref() == Some(target.as_path()));
                if hits {
                    let end = m.get(0).map(|x| x.end()).unwrap_or(0);
                    names.extend(run_vars(&source[end..]));
                }
            }
        }
    }
    names
}

/// Resolves a script name the way the runner does: relative to the scripts folder,
/// optionally written with a leading `./` or `scripts/`, and never outside it.
/// A hook the project does not have itself comes from the nearest workspace level above
/// that has it, as in the runner.
pub fn resolve(scripts_dir: &Path, name: &str) -> Option<PathBuf> {
    let trimmed = name.trim().trim_start_matches("./");
    let trimmed = trimmed.strip_prefix("scripts/").unwrap_or(trimmed);
    script_dirs(scripts_dir).into_iter().find_map(|dir| {
        let root = dir.canonicalize().ok()?;
        let p = dir.join(trimmed).canonicalize().ok()?;
        (p.starts_with(&root) && p.is_file()).then_some(p)
    })
}

/// `scripts_dir`, then the scripts folders of the workspace levels above its project,
/// nearest first.
pub fn script_dirs(scripts_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![scripts_dir.to_path_buf()];
    if let Some(project) = scripts_dir.parent().and_then(Path::parent) {
        let above = hurl_project::levels::levels(project);
        let above = above.iter().rev().filter(|l| l.dir != project);
        dirs.extend(above.map(|l| l.dir.join(SCRIPTS_DIR)));
    }
    dirs
}

/// The scripts in the folder, as names relative to it (`/`-separated), sorted.
pub fn list_scripts(scripts_dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let path = e.path();
            if path.is_dir() {
                if depth < 4 && name != "types" && name != "node_modules" && !name.starts_with('.')
                {
                    walk(&path, &format!("{prefix}{name}/"), depth + 1, out);
                }
            } else if name.ends_with(".js") || name.ends_with(".mjs") {
                out.push(format!("{prefix}{name}"));
            }
        }
    }
    let mut out = Vec::new();
    for dir in script_dirs(scripts_dir) {
        walk(&dir, "", 0, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// The 0-based line where `source` exports `phase`, if it does.
pub fn export_line(source: &str, phase: &str) -> Option<u32> {
    for caps in EXPORT.captures_iter(source) {
        let name = caps.get(1).or_else(|| caps.get(2))?;
        if name.as_str() == phase {
            return Some(source[..name.start()].matches('\n').count() as u32);
        }
    }
    for caps in EXPORT_LIST.captures_iter(source) {
        let list = &caps[1];
        let exported = list.split(',').any(|item| {
            let item = item.trim();
            let alias = item.rsplit(" as ").next().unwrap_or(item).trim();
            alias == phase
        });
        if exported {
            let at = caps.get(0).unwrap().start();
            return Some(source[..at].matches('\n').count() as u32);
        }
    }
    None
}

/// Completion of the phase after `# @` and of the script name after `# @before `.
pub fn completions(before_cursor: &str, scripts_dir: &Path) -> Option<Vec<CompletionItem>> {
    let trimmed = before_cursor.trim_start();
    if !trimmed.starts_with('#') {
        return None;
    }
    let comment = trimmed.trim_start_matches('#').trim_start();

    if let Some(partial) = comment.strip_prefix('@') {
        if !partial.contains(char::is_whitespace) {
            return Some(
                [
                    ("before", "Run a script before this request"),
                    ("after", "Run a script after this request"),
                    (
                        "onError",
                        "Run a script when this request fails: retry, skip, continue or abort",
                    ),
                ]
                .into_iter()
                .filter(|(p, _)| p.starts_with(partial))
                .map(|(p, doc)| CompletionItem {
                    label: format!("@{p}"),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some(doc.to_string()),
                    filter_text: Some(p.to_string()),
                    insert_text: Some(format!("{p} ")),
                    command: Some(Command {
                        title: "Suggest scripts".into(),
                        command: "editor.action.triggerSuggest".into(),
                        arguments: None,
                    }),
                    ..Default::default()
                })
                .collect(),
            );
        }
    }

    let d = parse_directive(before_cursor)?;
    if before_cursor.chars().count() as u32 != d.end {
        return None;
    }
    let items = list_scripts(scripts_dir)
        .into_iter()
        .map(|name| {
            let source = resolve(scripts_dir, &name)
                .and_then(|p| fs::read_to_string(p).ok())
                .unwrap_or_default();
            let plain = hurl_script::plain::is_plain(&source);
            let exports = plain || export_line(&source, d.phase).is_some();
            CompletionItem {
                label: name.clone(),
                kind: Some(CompletionItemKind::FILE),
                detail: Some(if plain {
                    "script".to_string()
                } else if exports {
                    format!("exports {}()", d.phase)
                } else {
                    format!("no {}() export", d.phase)
                }),
                // Scripts that export the hook come first.
                sort_text: Some(format!("{}{name}", if exports { 0 } else { 1 })),
                ..Default::default()
            }
        })
        .collect();
    Some(items)
}

/// Go to the exported hook function of the script named at `col`.
pub fn definition(line: &str, col: u32, scripts_dir: &Path) -> Option<Location> {
    let d = parse_directive(line)?;
    if col < d.start || col > d.end || d.name.is_empty() {
        return None;
    }
    let path = resolve(scripts_dir, &d.name)?;
    let source = fs::read_to_string(&path).unwrap_or_default();
    let line = export_line(&source, d.phase).unwrap_or(0);
    Some(Location {
        uri: Url::from_file_path(&path).ok()?,
        range: Range::new(Position::new(line, 0), Position::new(line, 0)),
    })
}

/// Errors for hook comments naming a missing script, warnings for module scripts that do
/// not export the hook's function. Plain scripts (no exports) fit every phase.
pub fn diagnostics(content: &str, scripts_dir: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (i, line) in content.lines().enumerate() {
        let Some(d) = parse_directive(line) else {
            continue;
        };
        if d.name.is_empty() {
            continue;
        }
        let range = Range::new(
            Position::new(i as u32, d.start),
            Position::new(i as u32, d.end),
        );
        match resolve(scripts_dir, &d.name) {
            None => out.push(Diagnostic {
                range,
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("hurl".into()),
                message: format!(
                    "Script {} not found in {SCRIPTS_DIR} (here or in a workspace level above)",
                    d.name
                ),
                ..Default::default()
            }),
            Some(path) => {
                let source = fs::read_to_string(&path).unwrap_or_default();
                // A plain script (no exports) runs whole, whatever the phase.
                if !hurl_script::plain::is_plain(&source) && export_line(&source, d.phase).is_none()
                {
                    out.push(Diagnostic {
                        range,
                        severity: Some(DiagnosticSeverity::WARNING),
                        source: Some("hurl".into()),
                        message: format!(
                            "{} exports hook functions, but not {}(). Export {}(ctx), or drop the exports and write plain code",
                            d.name, d.phase, d.phase
                        ),
                        ..Default::default()
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripts(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in files {
            let p = dir.path().join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        dir
    }

    #[test]
    fn variables_set_by_hooks_from_settings_at_any_level_are_defined() {
        let root = scripts(&[
            (".git/HEAD", ""),
            (
                ".hurl/settings.json",
                r#"{"scripts": {"before": ["identify.js"]}}"#,
            ),
            (".hurl/scripts/identify.js", "vars.set(\"client_id\", 1);"),
            (
                "odata/.hurl/settings.json",
                r#"{"scripts": {"before": ["session.js"]}}"#,
            ),
            (
                "odata/.hurl/scripts/session.js",
                "if (!vars.has(\"base\")) vars.set(\"base\", \"x\");",
            ),
        ]);
        let names = set_variables(
            "GET {{base}}/People\n",
            &root.path().join("odata/.hurl/scripts"),
        );
        assert!(names.contains("base"), "{names:?}");
        assert!(names.contains("client_id"), "{names:?}");
    }

    #[test]
    fn a_helper_file_gets_its_inputs_from_hurl_run_callers() {
        let root = scripts(&[
            (".hurl/scripts/loop.js", "export async function before({ hurl }) {\n  for (const id of [1, 2]) await hurl.run(\"item.hurl\", { vars: { id, \"page\": 2 } });\n}\n"),
            ("flow.hurl", "# @before loop.js\nGET http://x\n"),
            ("item.hurl", "GET http://x/{{id}}?p={{page}}\n"),
        ]);
        let names = caller_variables(&root.path().join("item.hurl"), root.path());
        assert_eq!(names, HashSet::from(["id".to_string(), "page".to_string()]));
        assert!(caller_variables(&root.path().join("flow.hurl"), root.path()).is_empty());
        assert_eq!(run_vars(", { vars: { a, b: 1 }, key: a })"), vec!["a", "b"]);
    }

    #[test]
    fn collects_variables_set_by_bound_hooks() {
        let dir = scripts(&[
            ("stamp.js", "export function before({ vars }) {\n  vars.set(\"stamp\", Date.now());\n  vars.set('other_name', 1);\n}\n"),
            ("unused.js", "export function before({ vars }) { vars.set(\"never\", 1); }\n"),
        ]);
        let names = set_variables(
            "# @before stamp.js\nGET http://x/{{stamp}}\n# @before missing.js\n",
            dir.path(),
        );
        assert_eq!(
            names,
            HashSet::from(["stamp".to_string(), "other_name".to_string()])
        );
    }

    #[test]
    fn parses_directives() {
        let d = parse_directive("# @before auth/sign.js").unwrap();
        assert_eq!(d.phase, "before");
        assert_eq!(d.name, "auth/sign.js");
        assert_eq!((d.start, d.end), (10, 22));
        assert!(parse_directive("# @beforesign.js").is_none());
        assert!(parse_directive("GET http://x # @before a.js").is_none());
        assert_eq!(parse_directive("  #@after ").unwrap().name, "");
        assert_eq!(
            parse_directive("# @onError retry.js").unwrap().phase,
            "onError"
        );
    }

    #[test]
    fn finds_exports() {
        assert_eq!(
            export_line("// x\nexport async function after() {}", "after"),
            Some(1)
        );
        assert_eq!(
            export_line("export const before = () => {}", "before"),
            Some(0)
        );
        assert_eq!(
            export_line("function b() {}\nexport { b as before }", "before"),
            Some(1)
        );
        assert_eq!(export_line("export function before() {}", "after"), None);
    }

    #[test]
    fn completes_phase_and_scripts() {
        let dir = scripts(&[
            ("sign.js", "export function before() {}"),
            ("check.js", "export function after() {}"),
            ("types/hurl.d.ts", ""),
            ("lib/util.mjs", "export const x = 1"),
            ("plain.js", "request.headers.set(\"x\", \"1\");"),
        ]);
        let phases = completions("# @b", dir.path()).unwrap();
        assert_eq!(phases.len(), 1);
        assert_eq!(phases[0].insert_text.as_deref(), Some("before "));

        let items = completions("# @before ", dir.path()).unwrap();
        let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["check.js", "lib/util.mjs", "plain.js", "sign.js"]);
        let sign = items.iter().find(|i| i.label == "sign.js").unwrap();
        assert!(sign.sort_text.as_deref().unwrap().starts_with('0'));
        let plain = items.iter().find(|i| i.label == "plain.js").unwrap();
        assert!(plain.sort_text.as_deref().unwrap().starts_with('0'));
        assert_eq!(plain.detail.as_deref(), Some("script"));
        assert!(completions("GET http://x", dir.path()).is_none());
    }

    #[test]
    fn reports_missing_scripts_and_exports() {
        let dir = scripts(&[
            ("check.js", "export function after() {}"),
            ("plain.js", "vars.set(\"a\", 1);"),
        ]);
        let diags = diagnostics(
            "# @before missing.js\n# @before check.js\n# @after check.js\n# @before plain.js\n# @onError plain.js\nGET http://x\n",
            dir.path(),
        );
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert_eq!(diags[0].severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(diags[0].range.start, Position::new(0, 10));
        assert_eq!(diags[1].severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(diags[1].range.start.line, 1);
    }

    #[test]
    fn goes_to_the_hook_function() {
        let dir = scripts(&[(
            "check.js",
            "import x from './x.js';\n\nexport function after() {}",
        )]);
        let loc = definition("# @after ./check.js", 12, dir.path()).unwrap();
        assert_eq!(loc.range.start.line, 2);
        assert!(definition("# @after ../escape.js", 12, dir.path()).is_none());
        assert!(definition("# @after check.js", 3, dir.path()).is_none());
    }
}
