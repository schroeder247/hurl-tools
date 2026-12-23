//! `.env` files the way Hurl reads them.
//!
//! Hurl's `--variables-file` takes strict `name=value` lines: it keeps spaces around `=`
//! in the name, keeps single quotes in the value, has no `export`, and stops the whole run
//! on a line it can't read, without naming the file. The editor, the language server and
//! hooks read `.env` files the dotenv way. [`hurl_copy`] turns a dotenv file into a file
//! Hurl reads the same way, and names the file and line of anything it can't.
//!
//! The capture cache (`.hurl/.env.cache`) is written with [`cache_line`], so that Hurl
//! reads back exactly the value that was captured.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::Value;

/// Names Hurl keeps for its functions: a variable can't use them.
pub const RESERVED: [&str; 3] = ["getEnv", "newDate", "newUuid"];

/// The dotenv text `text` (read from `path`) as Hurl `--variables-file` text:
/// `export ` dropped, spaces around `=` dropped, `'single quoted'` values as `"…"`.
pub fn to_hurl(path: &Path, text: &str) -> Result<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.lines().enumerate() {
        let at = || format!("{}:{}", path.display(), i + 1);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        let Some((name, value)) = body.split_once('=') else {
            bail!("{}: expected NAME=value, got \"{trimmed}\"", at());
        };
        let name = name.trim();
        if name.is_empty() {
            bail!("{}: a variable needs a name before \"=\"", at());
        }
        if RESERVED.contains(&name) {
            bail!(
                "{}: {name} is the name of a Hurl function; use another variable name",
                at()
            );
        }
        let value = value.trim();
        let value = if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            format!("\"{}\"", &value[1..value.len() - 1])
        } else if value.starts_with('"') && (value.len() < 2 || !value.ends_with('"')) {
            bail!(
                "{}: the value of {name} opens a \" quote but doesn't close it (values can't span lines)",
                at()
            );
        } else if number_changes_text(value) {
            format!("\"{value}\"")
        } else {
            value.to_string()
        };
        out.push_str(name);
        out.push('=');
        out.push_str(&value);
        out.push('\n');
    }
    Ok(out)
}

/// A copy of the dotenv file `path` that Hurl reads as the editor does, written in `dir`.
/// `n` keeps the copies of one run apart.
pub fn hurl_copy(path: &Path, dir: &Path, n: usize) -> Result<PathBuf> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the variables file {}", path.display()))?;
    let out = dir.join(format!("vars-{n}.env"));
    std::fs::write(&out, to_hurl(path, &text)?)
        .with_context(|| format!("writing {}", out.display()))?;
    Ok(out)
}

/// Copies of `files` that Hurl reads as the editor does (see [`hurl_copy`]), in order.
pub fn hurl_copies(files: &[PathBuf], dir: &Path) -> Result<Vec<PathBuf>> {
    files
        .iter()
        .enumerate()
        .map(|(n, f)| hurl_copy(f, dir, n))
        .collect()
}

/// The `name=value` line that makes Hurl read back `value` exactly, or `None` when a
/// variables file can't hold it (a value over several lines). `literal` keeps a number,
/// boolean or null unquoted so it keeps its type; any other value is quoted, so `007`
/// stays text. Hurl strips one pair of quotes and nothing else, so nothing is escaped.
pub fn cache_line(name: &str, value: &str, literal: bool) -> Option<String> {
    if value.contains(['\n', '\r']) {
        return None;
    }
    Some(if literal {
        format!("{name}={value}")
    } else {
        format!("{name}=\"{value}\"")
    })
}

/// The `name=value` argument of Hurl's `--variable` for a value from settings.json. Hurl
/// reads a bare number as one, which rewrites `007` as 7 and `1.10` as 1.1, and strips a
/// pair of quotes: such text is quoted, so requests get it as it is written.
pub fn variable_arg(name: &str, value: &str) -> String {
    let quoted = value.len() >= 2 && value.starts_with('"') && value.ends_with('"');
    if quoted || number_loses_text(value) || number_changes_text(value) {
        format!("{name}=\"{value}\"")
    } else {
        format!("{name}={value}")
    }
}

/// Whether Hurl would read `value` as a number that is another text altogether: `1234e56`
/// (a short commit hash) as 1234 with 56 zeros, `007` as 7, `+1` as 1, `nan` as NaN. A
/// decimal such as `9.90` is not one of them: it stays a number, to compare prices with.
fn number_changes_text(value: &str) -> bool {
    let plain = value.strip_prefix('-').unwrap_or(value);
    let (int, frac) = plain.split_once('.').unwrap_or((plain, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let as_written = digits(int)
        && digits(frac)
        && (int.len() == 1 || !int.starts_with('0'))
        // More digits than a number holds.
        && (!plain.contains('.') || int.len() + frac.len() <= 15)
        && value != "-0";
    !as_written && value.parse::<f64>().is_ok()
}

/// Whether `value` is a number with leading or trailing zeros that reading it would drop.
fn number_loses_text(value: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (int, frac) = match unsigned.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (unsigned, None),
    };
    digits(int)
        && frac.is_none_or(digits)
        && ((int.len() > 1 && int.starts_with('0')) || frac.is_some_and(|f| f.ends_with('0')))
}

/// The first line of a capture cache.
pub const CACHE_HEADER: &str = "# Hurl Capture Cache";

/// The value a `name=…` line of a file written with [`cache_line`] holds, as text.
pub fn cache_value(raw: &str) -> &str {
    raw.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(raw)
}

/// One line of a `.env` file as `(name, value)`: `export ` and spaces around `=` dropped,
/// one pair of matching quotes removed. `None` for blank lines, comments and lines without
/// a name. A lone quote stays as it is: `KEY="` is half typed, and runs report it.
pub fn pair(line: &str) -> Option<(&str, &str)> {
    let (name, value) = raw_pair(line)?;
    let unquoted = ['"', '\'']
        .iter()
        .find_map(|&q| value.strip_prefix(q).and_then(|v| v.strip_suffix(q)));
    Some((name, unquoted.unwrap_or(value)))
}

/// [`pair`], with the value's quotes.
fn raw_pair(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start_matches('\u{feff}').trim();
    if line.starts_with('#') {
        return None;
    }
    let body = line.strip_prefix("export ").unwrap_or(line);
    let (name, value) = body.split_once('=')?;
    Some((name.trim(), value.trim())).filter(|(name, _)| !name.is_empty())
}

/// The variables of dotenv files, later files winning. A file that can't be read has none.
pub fn read(files: &[PathBuf]) -> BTreeMap<String, Value> {
    let mut vars = BTreeMap::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        // The capture cache quotes text, so what isn't quoted is a number, a list, ...
        let typed = text.starts_with(CACHE_HEADER);
        for line in text.lines() {
            let (Some((name, value)), Some((_, raw))) = (pair(line), raw_pair(line)) else {
                continue;
            };
            let literal = (typed && !raw.starts_with('"'))
                .then(|| serde_json::from_str(raw).ok())
                .flatten();
            let value = literal.unwrap_or_else(|| Value::String(value.to_string()));
            vars.insert(name.to_string(), value);
        }
    }
    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hurl(text: &str) -> Result<String> {
        to_hurl(Path::new(".hurl/.env"), text)
    }

    #[test]
    fn dotenv_lines_become_hurl_lines() {
        let got = hurl(
            "\u{feff}# c\nexport a=1\n b = two \nc='single \"q\"'\nd=\"double\"\ne=\nf=x=y\n\n",
        )
        .unwrap();
        assert_eq!(
            got,
            "a=1\nb=two\nc=\"single \"q\"\"\nd=\"double\"\ne=\nf=x=y\n"
        );
    }

    #[test]
    fn bad_lines_name_the_file_and_line() {
        let e = hurl("a=1\ngarbage\n").unwrap_err().to_string();
        assert_eq!(e, ".hurl/.env:2: expected NAME=value, got \"garbage\"");
        let e = hurl("a=\"open\n").unwrap_err().to_string();
        assert!(e.starts_with(".hurl/.env:1: the value of a opens"), "{e}");
        let e = hurl("newUuid=1\n").unwrap_err().to_string();
        assert!(e.contains("newUuid is the name of a Hurl function"), "{e}");
        assert!(hurl("=1\n").is_err());
    }

    #[test]
    fn numbers_that_would_lose_zeros_are_quoted() {
        for v in ["007", "-01", "1.10", "0.0"] {
            assert_eq!(variable_arg("a", v), format!("a=\"{v}\""));
        }
        for v in [
            "0", "42", "-1.5", "10", "0.5", "1.2.0", "07:30", "", "-", "x0",
        ] {
            assert_eq!(variable_arg("a", v), format!("a={v}"));
        }
    }

    #[test]
    fn text_that_only_looks_like_a_number_stays_text() {
        let changed = [
            "1234e56",
            "12e4567",
            "1e5",
            "+1",
            "007",
            "-0",
            ".5",
            "5.",
            "inf",
            "nan",
            "Infinity",
            "0.1234567890123456789",
        ];
        for v in changed {
            assert_eq!(hurl(&format!("a={v}")).unwrap(), format!("a=\"{v}\"\n"));
            assert_eq!(variable_arg("a", v), format!("a=\"{v}\""));
        }
        for v in ["42", "-7", "0", "9.90", "0.5", "12345678901234567890123"] {
            assert_eq!(hurl(&format!("a={v}")).unwrap(), format!("a={v}\n"));
        }
        assert_eq!(variable_arg("a", "\"q\""), "a=\"\"q\"\"");
    }

    #[test]
    fn cache_lines_read_back_exactly() {
        assert_eq!(cache_line("a", "007", false).unwrap(), "a=\"007\"");
        assert_eq!(cache_line("a", "42", true).unwrap(), "a=42");
        assert_eq!(
            cache_line("q", r#"say "hi" \ back"#, false).unwrap(),
            r#"q="say "hi" \ back""#
        );
        assert_eq!(cache_line("v", "line1\nline2", false), None);
        assert_eq!(cache_line("v", "a\rb", false), None);
        assert_eq!(cache_value("\"007\""), "007");
        assert_eq!(cache_value("42"), "42");
    }
}
