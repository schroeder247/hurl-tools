//! Formatting, in-process via the hurlfmt crate.

use crate::{body_format, HurlLanguageServer};
use tower_lsp::lsp_types::*;

/// Formats Hurl source in-process with the hurlfmt crate. Returns `None` when the
/// content does not parse, so a broken file is never rewritten.
fn format_hurl(content: &str) -> Option<String> {
    let hurl_file = hurl_core::parser::parse_hurl_file(content).ok()?;
    Some(body_format::format_bodies(
        &hurlfmt::linter::lint_hurl_file(&hurl_file),
    ))
}

impl HurlLanguageServer {
    pub(crate) fn format_document(&self, content: &str) -> Option<Vec<TextEdit>> {
        let formatted = format_hurl(content)?;
        if formatted == content {
            return None;
        }
        let line_count = content.lines().count();
        Some(vec![TextEdit {
            range: Range {
                start: Position {
                    line: 0,
                    character: 0,
                },
                end: Position {
                    line: line_count as u32,
                    character: 0,
                },
            },
            new_text: formatted,
        }])
    }
}

#[cfg(test)]
mod tests;
