//! CodeLens above requests.

use crate::{script_hooks, HurlLanguageServer};
use hurl_project::requests::begun_request_lines as request_starts;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;

/// Whether the comment lines right above the request line `request_line` (0-based) bind a
/// `# @<phase>` hook.
pub(crate) fn hook_comment_above(lines: &[&str], request_line: usize, phase: &str) -> bool {
    lines[..request_line.min(lines.len())]
        .iter()
        .rev()
        .take_while(|l| l.trim_start().starts_with('#'))
        .filter_map(|l| script_hooks::parse_directive(l))
        .any(|d| d.phase == phase)
}

impl HurlLanguageServer {
    pub(crate) async fn code_lenses(
        &self,
        params: CodeLensParams,
    ) -> Result<Option<Vec<CodeLens>>> {
        let uri = &params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let mut lenses = Vec::new();
        let file_path = uri.path();

        // Find all HTTP entry lines (GET, POST, etc.)
        let lines: Vec<&str> = content.lines().collect();
        let starts = request_starts(&lines);
        let mut entry_index = 0;
        for (line_num, line) in lines.iter().enumerate() {
            let trimmed = line.trim();

            if starts.binary_search(&line_num).is_ok() {
                entry_index += 1;

                // Extract method and URL for display
                let parts: Vec<&str> = trimmed.splitn(2, ' ').collect();
                let _method = parts.first().unwrap_or(&"");
                let _url = parts.get(1).unwrap_or(&"").trim();

                let range = Range {
                    start: Position {
                        line: line_num as u32,
                        character: 0,
                    },
                    end: Position {
                        line: line_num as u32,
                        character: line.len() as u32,
                    },
                };

                // Run this entry
                lenses.push(CodeLens {
                    range,
                    command: Some(Command {
                        title: "▶ Run".to_string(),
                        command: "hurl.runEntry".to_string(),
                        arguments: Some(vec![
                            serde_json::json!(file_path),
                            serde_json::json!(entry_index),
                            serde_json::json!(line_num + 1),
                        ]),
                    }),
                    data: None,
                });

                // Debug this entry
                lenses.push(CodeLens {
                    range,
                    command: Some(Command {
                        title: "🐛 Debug".to_string(),
                        command: "hurl.debugEntry".to_string(),
                        arguments: Some(vec![
                            serde_json::json!(file_path),
                            serde_json::json!(entry_index),
                            serde_json::json!(line_num + 1),
                        ]),
                    }),
                    data: None,
                });
            }
        }

        // Add "Run All" lens at the top if there are entries
        if entry_index > 0 {
            lenses.insert(
                0,
                CodeLens {
                    range: Range {
                        start: Position {
                            line: 0,
                            character: 0,
                        },
                        end: Position {
                            line: 0,
                            character: 0,
                        },
                    },
                    command: Some(Command {
                        title: format!(
                            "▶ Run All ({} {})",
                            entry_index,
                            if entry_index == 1 { "entry" } else { "entries" }
                        ),
                        command: "hurl.runFile".to_string(),
                        arguments: Some(vec![serde_json::json!(file_path)]),
                    }),
                    data: None,
                },
            );

            // Add "Debug All" lens
            lenses.insert(
                1,
                CodeLens {
                    range: Range {
                        start: Position {
                            line: 0,
                            character: 0,
                        },
                        end: Position {
                            line: 0,
                            character: 0,
                        },
                    },
                    command: Some(Command {
                        title: "🐛 Debug All".to_string(),
                        command: "hurl.debugFile".to_string(),
                        arguments: Some(vec![serde_json::json!(file_path)]),
                    }),
                    data: None,
                },
            );

            // Add profile-specific run lenses if profiles exist
            if let Some(workspace_root) = self.get_workspace_root(uri) {
                let root_key = workspace_root.to_string_lossy().to_string();
                if let Some(profiles) = self.profiles.get(&root_key) {
                    // After "Run All" and "Debug All".
                    for (insert_pos, profile_name) in (2..).zip(profiles.iter()) {
                        lenses.insert(
                            insert_pos,
                            CodeLens {
                                range: Range {
                                    start: Position {
                                        line: 0,
                                        character: 0,
                                    },
                                    end: Position {
                                        line: 0,
                                        character: 0,
                                    },
                                },
                                command: Some(Command {
                                    title: format!("▶ Run [{}]", profile_name),
                                    command: "hurl.runFileWithProfile".to_string(),
                                    arguments: Some(vec![
                                        serde_json::json!(file_path),
                                        serde_json::json!(profile_name),
                                    ]),
                                }),
                                data: None,
                            },
                        );
                    }
                }
            }
        }

        Ok(Some(lenses))
    }
}

#[cfg(test)]
mod tests;
