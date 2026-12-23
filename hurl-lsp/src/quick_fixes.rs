//! Fixes for reported problems.

use crate::text::edit_distance;
use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::HashMap;
use tower_lsp::lsp_types::*;

static UNDEFINED_VAR: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^Variable `([^`]+)` is used but not defined").unwrap());

static OLDER_NAME: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^`(\w+)` is an older name of the `(\w+)`").unwrap());

/// Quick fixes for the server's own diagnostics: a misspelled variable ("Change to
/// {{host}}") and an older filter or predicate name.
pub(crate) fn quick_fixes(
    uri: &Url,
    lines: &[&str],
    diagnostics: &[Diagnostic],
    known: &[String],
) -> Vec<CodeActionOrCommand> {
    let mut out = Vec::new();
    let edit = |range: Range, text: String| WorkspaceEdit {
        changes: Some(HashMap::from([(
            uri.clone(),
            vec![TextEdit {
                range,
                new_text: text,
            }],
        )])),
        ..Default::default()
    };
    for d in diagnostics {
        if let Some(c) = UNDEFINED_VAR.captures(&d.message) {
            let name = &c[1];
            let mut close: Vec<(usize, &String)> = known
                .iter()
                .filter(|k| k.as_str() != name)
                .map(|k| (edit_distance(name, k), k))
                .filter(|(dist, k)| *dist <= 2.max(k.len() / 4))
                .collect();
            close.sort();
            close.dedup_by(|a, b| a.1 == b.1);
            let line = lines
                .get(d.range.start.line as usize)
                .copied()
                .unwrap_or("");
            // The name inside the diagnostic's range (it may cover `{{name}}`).
            let from = d.range.start.character as usize;
            let Some(at) = line
                .char_indices()
                .map(|(i, _)| i)
                .skip_while(|&i| line[..i].chars().count() < from)
                .find(|&i| line[i..].starts_with(name))
            else {
                continue;
            };
            let col = line[..at].chars().count() as u32;
            let range = Range {
                start: Position {
                    line: d.range.start.line,
                    character: col,
                },
                end: Position {
                    line: d.range.start.line,
                    character: col + name.chars().count() as u32,
                },
            };
            for (i, (_, to)) in close.into_iter().take(3).enumerate() {
                out.push(CodeActionOrCommand::CodeAction(CodeAction {
                    title: format!("Change to {{{{{to}}}}}"),
                    kind: Some(CodeActionKind::QUICKFIX),
                    diagnostics: Some(vec![d.clone()]),
                    edit: Some(edit(range, to.clone())),
                    is_preferred: Some(i == 0),
                    ..Default::default()
                }));
            }
        } else if let Some(c) = OLDER_NAME.captures(&d.message) {
            let to = c[2].to_string();
            out.push(CodeActionOrCommand::CodeAction(CodeAction {
                title: format!("Change to {to}"),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![d.clone()]),
                edit: Some(edit(d.range, to)),
                is_preferred: Some(true),
                ..Default::default()
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests;
