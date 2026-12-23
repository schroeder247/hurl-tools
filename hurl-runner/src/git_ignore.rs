//! Keeps the files a run writes for one person (`.hurl/.env.cache`, `.hurl/.env.local`) out
//! of Git: they can hold live tokens, and not every project was made by `hurl-tools init`.

use std::fs;
use std::path::{Path, PathBuf};

use ignore::gitignore::GitignoreBuilder;
use ignore::Match;

/// A project's `.hurl/.gitignore`: per-user files, wherever the project lives.
pub const HURL_GITIGNORE: &str = "\
# Per-user Hurl files (auto-generated or local overrides)\n\
cache/\n\
history/\n\
.env.cache*\n\
.env.local\n\
.env.*.local\n\
# Generated script types\n\
types/\n";

/// Makes sure Git ignores `file` when it is in a `.hurl` folder, before anything is written
/// to it. Rules that already decide about the file are left alone, also one that keeps it
/// on purpose (`!.env.cache`); otherwise `.hurl/.gitignore` is created or gets one line.
pub(crate) fn keep_out_of_git(file: &Path) -> std::io::Result<()> {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Ok(());
    };
    if dir.file_name().is_none_or(|n| n != ".hurl") {
        return Ok(());
    }
    // Real paths: the rules are matched against folders above the file.
    let dir = dir.canonicalize()?;
    let file = dir.join(name);
    if has_rule(&file) {
        return Ok(());
    }
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, HURL_GITIGNORE)?;
        if has_rule(&file) {
            return Ok(());
        }
    }
    let mut text = fs::read_to_string(&ignore)?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("{}\n", name.to_string_lossy()));
    fs::write(&ignore, text)
}

/// Whether a `.gitignore` between `file` and the top of its repository says anything about
/// it. The nearest one that does wins, as in Git.
fn has_rule(file: &Path) -> bool {
    let above: Vec<PathBuf> = file.ancestors().skip(1).map(Path::to_path_buf).collect();
    // Without a repository (yet), the project folder counts as its top.
    let top = above
        .iter()
        .position(|d| d.join(".git").exists())
        .unwrap_or(1);
    above.iter().take(top + 1).any(|dir| {
        let mut rules = GitignoreBuilder::new(dir);
        // A missing file or a line that doesn't parse adds no rule.
        let _ = rules.add(dir.join(".gitignore"));
        rules
            .build()
            .is_ok_and(|r| !matches!(r.matched_path_or_any_parents(file, false), Match::None))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with these files, and the text of its `.hurl/.gitignore` after
    /// `.hurl/.env.cache` was kept out of Git.
    fn after(files: &[(&str, &str)]) -> Option<String> {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".git")).unwrap();
        fs::create_dir_all(tmp.path().join("api/.hurl")).unwrap();
        for (name, text) in files {
            fs::write(tmp.path().join(name), text).unwrap();
        }
        keep_out_of_git(&tmp.path().join("api/.hurl/.env.cache")).unwrap();
        fs::read_to_string(tmp.path().join("api/.hurl/.gitignore")).ok()
    }

    #[test]
    fn a_project_without_rules_gets_the_usual_ones() {
        assert_eq!(after(&[]).as_deref(), Some(HURL_GITIGNORE));
        assert_eq!(
            after(&[(".gitignore", "node_modules/\n")]).as_deref(),
            Some(HURL_GITIGNORE)
        );
    }

    #[test]
    fn an_existing_file_gets_one_line_and_keeps_the_rest() {
        assert_eq!(
            after(&[("api/.hurl/.gitignore", "types/")]).as_deref(),
            Some("types/\n.env.cache\n")
        );
    }

    #[test]
    fn rules_that_already_decide_are_left_alone() {
        for rule in [".hurl/", ".env*", "api/.hurl/.env.cache", "**/.env.cache"] {
            assert_eq!(after(&[(".gitignore", rule)]), None, "{rule}");
        }
        for rules in ["*\n", "!.env.cache\n"] {
            assert_eq!(
                after(&[("api/.hurl/.gitignore", rules)]).as_deref(),
                Some(rules)
            );
        }
    }

    #[test]
    fn files_outside_a_hurl_folder_are_the_callers_business() {
        let tmp = tempfile::tempdir().unwrap();
        keep_out_of_git(&tmp.path().join("captures.env")).unwrap();
        assert!(!tmp.path().join(".gitignore").exists());
    }
}
