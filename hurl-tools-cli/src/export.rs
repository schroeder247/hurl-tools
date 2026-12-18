//! `hurl-tools export json|html`: a Hurl file in hurlfmt's other output formats.

use std::io::Read;
use std::path::Path;

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Hurl's JSON model of the file (`hurlfmt --out json`)
    Json,
    /// The file as highlighted HTML (`hurlfmt --out html`)
    Html,
}

/// `text` (a Hurl file) in `format`, or the parse error with its line and column.
pub fn export(text: &str, format: Format, standalone: bool) -> Result<String, String> {
    let file = hurl_core::parser::parse_hurl_file(text).map_err(|e| {
        format!(
            "Line {}, column {}: {}",
            e.pos.line,
            e.pos.column,
            hurl_core::error::DisplaySourceError::description(&e)
        )
    })?;
    Ok(match format {
        Format::Json => hurlfmt::format::format_json(&file),
        Format::Html => hurl_core::format::format_html(&file, standalone),
    })
}

pub fn run(format: Format, file: Option<&Path>, standalone: bool) -> anyhow::Result<()> {
    let mut text = String::new();
    match file {
        Some(p) if p != Path::new("-") => text = std::fs::read_to_string(p)?,
        _ => {
            std::io::stdin().read_to_string(&mut text)?;
        }
    }
    match export(&text, format, standalone) {
        Ok(out) => {
            println!("{out}");
            Ok(())
        }
        Err(e) => anyhow::bail!("{e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "GET https://example.org/users/{{id}}\nHTTP 200\n[Asserts]\njsonpath \"$.name\" == \"Ada\"\n";

    #[test]
    fn exports_json_like_hurlfmt() {
        let out = export(FILE, Format::Json, false).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["entries"][0]["request"]["method"], "GET");
        assert_eq!(
            v["entries"][0]["request"]["url"],
            "https://example.org/users/{{id}}"
        );
        assert_eq!(
            v["entries"][0]["response"]["asserts"][0]["predicate"]["type"],
            "=="
        );
    }

    #[test]
    fn exports_html() {
        let fragment = export(FILE, Format::Html, false).unwrap();
        assert!(fragment.contains("<pre"), "{fragment}");
        assert!(!fragment.contains("<html"));
        let page = export(FILE, Format::Html, true).unwrap();
        assert!(page.contains("<html") && page.contains("<style"), "{page}");
    }

    #[test]
    fn reports_where_the_file_does_not_parse() {
        let err = export(
            "GET https://x\nHTTP 200\n[Asserts]\njsonpath \"$.a\" ===\n",
            Format::Json,
            false,
        )
        .unwrap_err();
        assert!(err.starts_with("Line 4"), "{err}");
    }
}
