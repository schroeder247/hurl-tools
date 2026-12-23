//! Hover.

use crate::context::{
    find_current_entry_method, find_current_entry_url, get_document_context,
    get_json_property_key_at_position, is_in_json_body, request_start_above, DocumentContext,
};
use crate::schemas::build_schema_property_docs;
use crate::text::byte_col;
use crate::variables::MAX_SEARCH_DEPTH;
use crate::vocabulary::HTTP_STATUS_CODES;
use crate::{log, settings_file, spec, HurlLanguageServer};
use globwalk::GlobWalkerBuilder;
use hurl_project::dotenv;
use std::fs;
use std::path::Path;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;

impl HurlLanguageServer {
    /// Extract file path from a line containing file,path; syntax
    /// Returns (file_path, start_col, end_col) if found at the given position
    pub(crate) fn get_file_path_at_position(
        line: &str,
        col: usize,
    ) -> Option<(String, usize, usize)> {
        // Look for file,path; pattern
        if let Some(file_start) = line.find("file,") {
            let path_start = file_start + 5; // After "file,"
            if let Some(semicolon) = line[path_start..].find(';') {
                let path_end = path_start + semicolon;
                // Check if cursor is within the path
                if col >= path_start && col <= path_end {
                    let path = line[path_start..path_end].trim().to_string();
                    return Some((path, path_start, path_end));
                }
            }
        }
        None
    }

    /// Get file content preview for hover
    fn get_file_content_preview(
        &self,
        workspace_root: &Path,
        file_path: &str,
        max_lines: usize,
    ) -> Option<String> {
        let full_path = workspace_root.join(file_path);

        if !full_path.exists() {
            return Some(format!("**{}**\n\n_File not found_", file_path));
        }

        // Get file metadata
        let metadata = fs::metadata(&full_path).ok()?;
        let size = metadata.len();
        let size_str = if size < 1024 {
            format!("{} bytes", size)
        } else if size < 1024 * 1024 {
            format!("{:.1} KB", size as f64 / 1024.0)
        } else {
            format!("{:.1} MB", size as f64 / (1024.0 * 1024.0))
        };

        // Try to read as text
        match fs::read_to_string(&full_path) {
            Ok(content) => {
                let lines: Vec<&str> = content.lines().take(max_lines).collect();
                let preview = lines.join("\n");
                let truncated = if content.lines().count() > max_lines {
                    format!("{}\n...", preview)
                } else {
                    preview
                };

                // Detect file type for syntax highlighting
                let ext = full_path.extension().and_then(|e| e.to_str()).unwrap_or("");
                let lang = match ext {
                    "json" => "json",
                    "xml" | "html" => "xml",
                    "yaml" | "yml" => "yaml",
                    "toml" => "toml",
                    "csv" => "csv",
                    _ => "",
                };

                Some(format!(
                    "**{}**\n\n_{}_\n\n```{}\n{}\n```",
                    file_path, size_str, lang, truncated
                ))
            }
            Err(_) => {
                // Binary file
                Some(format!("**{}**\n\n_Binary file ({})_", file_path, size_str))
            }
        }
    }

    /// Hover handler for .env files - shows variable value and usage count
    async fn hover_env_file(&self, uri: &Url, position: Position) -> Result<Option<Hover>> {
        let var_name = match self.get_env_variable_at_position(uri, position).await {
            Some(name) => name,
            None => return Ok(None),
        };

        // Get the value from the file
        let path = match uri.to_file_path() {
            Ok(p) => p,
            Err(_) => return Ok(None),
        };
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return Ok(None),
        };

        let mut value = String::new();
        for line in content.lines() {
            if let Some((key, v)) = dotenv::pair(line) {
                if key == var_name {
                    value = v.to_string();
                    break;
                }
            }
        }

        // Count usages in .hurl files
        let mut usage_count = 0;
        let mut usage_files = Vec::new();
        let pattern = format!("{{{{{}}}}}", var_name);

        if let Some(workspace_root) = self.get_workspace_root(uri) {
            if let Ok(walker) = GlobWalkerBuilder::from_patterns(&workspace_root, &["**/*.hurl"])
                .max_depth(MAX_SEARCH_DEPTH)
                .build()
            {
                for entry in walker.filter_map(|e| e.ok()) {
                    if let Ok(file_content) = fs::read_to_string(entry.path()) {
                        let count = file_content.matches(&pattern).count();
                        if count > 0 {
                            usage_count += count;
                            if let Some(name) = entry.path().file_name().and_then(|n| n.to_str()) {
                                usage_files.push(format!("{} ({})", name, count));
                            }
                        }
                    }
                }
            }
        }

        let usage_text = if usage_count > 0 {
            format!(
                "\n\n**{} usages** in {} files:\n{}",
                usage_count,
                usage_files.len(),
                usage_files
                    .iter()
                    .take(5)
                    .map(|f| format!("- {}", f))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        } else {
            "\n\n_No usages found in .hurl files_".to_string()
        };

        let hover_text = format!("**{}**\n\n```\n{}\n```{}", var_name, value, usage_text);

        Ok(Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: hover_text,
            }),
            range: None,
        }))
    }

    pub(crate) fn get_variable_at_position(
        &self,
        content: &str,
        position: Position,
    ) -> Option<String> {
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;
        let col = byte_col(line, position.character);

        // First, check if we're in a {{var}} reference
        let before = &line[..col];
        if let Some(start) = before.rfind("{{") {
            let after = &line[start..];
            if let Some(end) = after.find("}}") {
                let var_section = &after[2..end];
                let var_name = var_section.trim();
                if Self::is_valid_variable_name(var_name) {
                    return Some(var_name.to_string());
                }
            }
        }

        // Check if we're on a [Captures] definition line (var_name: query)
        // Only if cursor is before the colon (on the variable name)
        let trimmed = line.trim();
        if let Some(colon_pos) = trimmed.find(':') {
            // Check if we're in a [Captures] section by looking at previous lines
            let mut in_captures = false;
            let request = request_start_above(&lines, position.line as usize);
            for i in (0..position.line as usize).rev() {
                let prev_line = lines.get(i).map(|l| l.trim()).unwrap_or("");
                if prev_line == "[Captures]" {
                    in_captures = true;
                    break;
                } else if prev_line.starts_with('[') || request == Some(i) {
                    break;
                }
            }

            if in_captures {
                let var_name = trimmed[..colon_pos].trim();
                // Check if cursor is on the variable name part
                let line_start = line.len() - line.trim_start().len();
                let var_end = line_start + var_name.len();
                if col <= var_end && Self::is_valid_variable_name(var_name) {
                    return Some(var_name.to_string());
                }
            }
        }

        None
    }

    fn get_status_code_hover(&self, content: &str, position: Position) -> Option<String> {
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;
        let col = byte_col(line, position.character);

        let trimmed = line.trim();
        if !trimmed.starts_with("HTTP") {
            return None;
        }

        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if words.len() < 2 {
            return None;
        }

        for word in &words {
            let word_start = line.find(word).unwrap_or(0);
            let word_end = word_start + word.len();

            if col >= word_start && col <= word_end {
                if let Ok(code) = word.parse::<u16>() {
                    for (status_code, name, desc) in HTTP_STATUS_CODES {
                        if *status_code == code {
                            return Some(format!("**HTTP {} {}**\n\n{}", code, name, desc));
                        }
                    }
                    return Some(format!("**HTTP {}**\n\nUnknown status code", code));
                }
            }
        }

        None
    }

    pub(crate) async fn hover_at(&self, params: HoverParams) -> Result<Option<Hover>> {
        log("hover request received");
        let uri = &params.text_document_position_params.text_document.uri;
        let path = uri.path();

        // Handle .env file hover - show variable usage count
        if path.ends_with(".env") || path.contains(".env.") {
            return self
                .hover_env_file(uri, params.text_document_position_params.position)
                .await;
        }

        if settings_file::is_settings(path) {
            let content = self.documents.get(&uri.to_string()).map(|c| c.clone());
            let position = params.text_document_position_params.position;
            return Ok(content.and_then(|c| settings_file::hover(&c, position)));
        }

        if !path.ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let position = params.text_document_position_params.position;
        let lines: Vec<&str> = content.lines().collect();
        let line = match lines.get(position.line as usize) {
            Some(l) => *l,
            None => return Ok(None),
        };

        // [Asserts] section header hover
        let trimmed_line = line.trim();
        if trimmed_line == "[Asserts]" {
            let line_1based = position.line + 1;
            if let Some(hover_text) = self.get_assert_section_hover(uri, line_1based, &lines) {
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: hover_text,
                    }),
                    range: None,
                }));
            }
        }

        // Individual assert line hover (only inside [Asserts] section)
        {
            let doc_ctx = get_document_context(&lines, position.line as usize);
            if matches!(&doc_ctx, DocumentContext::InSection(s) if s == "[Asserts]") {
                let line_1based = position.line + 1;
                if let Some(hover_text) = self.get_assert_line_hover(uri, line_1based) {
                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: None,
                    }));
                }
            }
        }

        // HTTP status code hover
        if let Some(hover_text) = self.get_status_code_hover(&content, position) {
            return Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: hover_text,
                }),
                range: None,
            }));
        }

        // Hurl keywords (queries, filters, predicates, options, sections, functions), by role.
        let col = position.character as usize;
        {
            let section = match get_document_context(&lines, position.line as usize) {
                DocumentContext::InSection(s) => Some(s),
                _ => None,
            };
            if let Some(text) =
                spec::hover(line, byte_col(line, position.character), section.as_deref())
            {
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: text,
                    }),
                    range: None,
                }));
            }
        }

        // File path hover (for file,path; syntax)
        if let Some((file_path, start_col, end_col)) = Self::get_file_path_at_position(line, col) {
            if let Some(file_root) = self.file_root_for(uri) {
                if let Some(hover_text) = self.get_file_content_preview(&file_root, &file_path, 10)
                {
                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: Some(Range {
                            start: Position {
                                line: position.line,
                                character: start_col as u32,
                            },
                            end: Position {
                                line: position.line,
                                character: end_col as u32,
                            },
                        }),
                    }));
                }
            }
        }

        // Schema property hover (for JSON body property keys)
        if is_in_json_body(&lines, position.line as usize) {
            if let Some((key_name, key_start, key_end)) =
                get_json_property_key_at_position(line, col)
            {
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    if let Some(entry_url) = find_current_entry_url(&lines, position.line as usize)
                    {
                        let entry_method =
                            find_current_entry_method(&lines, position.line as usize);
                        if let Some(schema) = self.find_schema(
                            &schemas.request_schemas,
                            &entry_url,
                            Some("application/json"),
                            entry_method.as_deref(),
                        ) {
                            if let Some(props) = schema
                                .schema_json
                                .get("properties")
                                .and_then(|v| v.as_object())
                            {
                                if let Some(prop_schema) = props.get(&key_name) {
                                    let schema_name = schema
                                        .path
                                        .file_stem()
                                        .map(|s| {
                                            let name = s.to_string_lossy().to_string();
                                            name.trim_end_matches(".schema").to_string()
                                        })
                                        .unwrap_or_else(|| "schema".to_string());

                                    let required: Vec<&str> = schema
                                        .schema_json
                                        .get("required")
                                        .and_then(|v| v.as_array())
                                        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                                        .unwrap_or_default();
                                    let is_required = required.contains(&key_name.as_str());

                                    let hover_text = build_schema_property_docs(
                                        &key_name,
                                        prop_schema,
                                        &schema_name,
                                        is_required,
                                    );

                                    return Ok(Some(Hover {
                                        contents: HoverContents::Markup(MarkupContent {
                                            kind: MarkupKind::Markdown,
                                            value: hover_text,
                                        }),
                                        range: Some(Range {
                                            start: Position {
                                                line: position.line,
                                                character: key_start as u32,
                                            },
                                            end: Position {
                                                line: position.line,
                                                character: key_end as u32,
                                            },
                                        }),
                                    }));
                                }
                            }
                        }
                    }
                }
            }
        }

        // Variable hover
        let var_name = match self.get_variable_at_position(&content, position) {
            Some(name) => name,
            None => return Ok(None),
        };

        let vars = self.get_variables(uri).await;
        let var_info = match vars.get(&var_name) {
            Some(v) => v,
            None => return Ok(None),
        };

        let hover_text = self.format_variable_hover(&var_name, var_info);

        Ok(Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: hover_text,
            }),
            range: None,
        }))
    }
}
