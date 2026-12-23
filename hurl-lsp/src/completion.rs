//! Completion.

use crate::context::{
    find_current_entry_method, find_current_entry_url, find_defined_json_keys,
    get_completion_context, CompletionContext, JSON_PROP_KEY_RE,
};
use crate::schemas::{
    build_schema_detail_summary, build_schema_property_docs, enum_choice, lookup_type_default,
};
use crate::text::{byte_col, utf16_col, VAR_REGEX};
use crate::variables::VariableInfo;
use crate::vocabulary::{
    ACCEPT_ENCODINGS, ACCEPT_LANGUAGES, AUTH_SCHEMES, CACHE_CONTROLS, CERTIFICATE_ATTRIBUTES,
    COMMON_HEADERS, CONNECTION_VALUES, CONTENT_DISPOSITIONS, CONTENT_TYPES, COOKIE_ATTRIBUTES,
    HTTP_STATUS_CODES, REQUEST_SECTIONS, RESPONSE_SECTIONS, SNIPPETS,
};
use crate::{log, payloads, query_params, script_hooks, settings_file, spec, HurlLanguageServer};
use hurl_project::requests::{begins_request, begun_request_lines as request_starts, METHODS};
use std::path::Path;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;

/// Makes accepting a `{{variable}}` completion write exactly one `{{name}}`: the edit
/// replaces what was typed from the `{{` (or the partial name) up to the cursor, plus a
/// closing `}}` the editor auto-inserted after it. Without this, accepting `{{host}}`
/// after typing `{{ho` gave `{{{{host}}`, and after an auto-closed `{{}}` gave
/// `{{host}}}}`.
/// End of the edit for the whole-body JSON snippet: the cursor, or the end of
/// the line when all that follows the cursor is the `}` the editor auto-closed.
fn json_body_start_end(line: &str, position: Position) -> Position {
    let units: Vec<u16> = line.encode_utf16().collect();
    let cursor = (position.character as usize).min(units.len());
    let after = String::from_utf16_lossy(&units[cursor..]);
    if after.trim() == "}" {
        Position {
            line: position.line,
            character: units.len() as u32,
        }
    } else {
        position
    }
}

/// Makes accepting an item replace what was typed for it, as the editor would
/// otherwise replace only its own idea of a word (which stops at `-`, `/`, `[`
/// and `"`): `Content-Ty` becomes `Content-Type: `, not `Content-Content-Type: `.
/// Also takes in the `]` or `"` the editor auto-closed right after the edit.
/// Files a `file,` body or multipart part can use, relative to `root`: any file
/// three levels deep at most, nearest first, leaving out hidden folders, build
/// output and .hurl files.
fn body_file_candidates(root: &Path) -> Vec<String> {
    const SKIP: &[&str] = &["node_modules", "target", "dist", "build", "out"];
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < 2 && !SKIP.contains(&name.as_str()) {
                    dirs.push((path, depth + 1));
                }
            } else if !name.ends_with(".hurl") {
                if let Ok(rel) = path.strip_prefix(root) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    found.push((depth, rel));
                }
            }
        }
    }
    found.sort();
    found.into_iter().take(100).map(|(_, p)| p).collect()
}

fn fix_typed_prefixes(line: &str, position: Position, items: &mut [CompletionItem]) {
    let units: Vec<u16> = line.encode_utf16().collect();
    let cursor = (position.character as usize).min(units.len());
    let before = String::from_utf16_lossy(&units[..cursor]);
    for item in items.iter_mut() {
        let (range, new_text) = match &item.text_edit {
            Some(CompletionTextEdit::Edit(e))
                if e.range.start.line == position.line && e.range.end.line == position.line =>
            {
                (e.range, e.new_text.clone())
            }
            Some(_) => continue,
            None => (
                Range::new(position, position),
                item.insert_text
                    .clone()
                    .unwrap_or_else(|| item.label.clone()),
            ),
        };
        if new_text.contains('\n') {
            // Multi-line snippets set their own ranges.
            if item.text_edit.is_none() {
                continue;
            }
        }
        let lower = new_text.to_lowercase();
        // The longest text before the cursor that the item starts with.
        let typed = before
            .char_indices()
            .map(|(i, _)| &before[i..])
            .find(|t| {
                !t.trim_start().is_empty()
                    && t == &t.trim_start()
                    && lower.starts_with(&t.to_lowercase())
            })
            .unwrap_or("");
        let typed_start = (cursor - typed.encode_utf16().count()) as u32;
        let mut start = range.start.character.min(position.character);
        let had_edit = item.text_edit.is_some();
        // Without an edit, the editor already replaces a plain word.
        let past_word = typed.chars().any(|c| !(c.is_alphanumeric() || c == '_'));
        if typed_start < start && (had_edit || past_word) {
            start = typed_start;
        } else if !had_edit {
            // The editor's own word range is right for this one.
            continue;
        }
        let end = range.end.character as usize;
        let mut end_col = range.end.character;
        if let Some(close) = new_text
            .chars()
            .last()
            .filter(|c| matches!(c, ']' | '"' | ')'))
        {
            let next = units.get(end).and_then(|u| char::from_u32(*u as u32));
            if next == Some(close) && end >= cursor {
                end_col += 1;
            }
        }
        if start == range.start.character && end_col == range.end.character && had_edit {
            continue;
        }
        if item.filter_text.is_none() {
            item.filter_text = Some(new_text.clone());
        }
        item.text_edit = Some(CompletionTextEdit::Edit(TextEdit {
            range: Range::new(
                Position::new(position.line, start),
                Position::new(position.line, end_col),
            ),
            new_text,
        }));
    }
}

fn fix_variable_edits(line: &str, position: Position, items: &mut [CompletionItem]) {
    let units: Vec<u16> = line.encode_utf16().collect();
    let cursor = (position.character as usize).min(units.len());
    let text = |a: usize, b: usize| String::from_utf16_lossy(&units[a..b]);
    let before = text(0, cursor);
    let after = text(cursor, units.len());
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.';
    let open = before
        .rfind("{{")
        .filter(|&i| !before[i..].contains("}}"))
        .map(|i| before[..i].encode_utf16().count());
    let start = open.unwrap_or_else(|| {
        let word = before
            .chars()
            .rev()
            .take_while(|c| is_ident(*c))
            .collect::<String>();
        cursor - word.encode_utf16().count()
    });
    let rest_ident: String = after.chars().take_while(|c| is_ident(*c)).collect();
    let end = if open.is_some() && after[rest_ident.len()..].starts_with("}}") {
        cursor + rest_ident.encode_utf16().count() + 2
    } else {
        cursor
    };
    let range = Range::new(
        Position::new(position.line, start as u32),
        Position::new(position.line, end as u32),
    );
    for item in items.iter_mut() {
        if !matches!(
            item.kind,
            Some(CompletionItemKind::VARIABLE) | Some(CompletionItemKind::FUNCTION)
        ) {
            continue;
        }
        let new_text = match &item.text_edit {
            Some(CompletionTextEdit::Edit(e)) => e.new_text.clone(),
            Some(CompletionTextEdit::InsertAndReplace(e)) => e.new_text.clone(),
            None => item
                .insert_text
                .clone()
                .unwrap_or_else(|| item.label.clone()),
        };
        if !(new_text.starts_with("{{") && new_text.ends_with("}}")) {
            continue;
        }
        item.text_edit = Some(CompletionTextEdit::Edit(TextEdit {
            range,
            new_text: new_text.clone(),
        }));
        item.insert_text = None;
        // One that a plain word must not match keeps its own filter.
        if open.is_some() || item.filter_text.as_deref() != Some(ONLY_BRACES) {
            item.filter_text = Some(new_text);
        }
    }
}

/// Filter text of a variable that only `{{`, not a plain word, may complete to.
const ONLY_BRACES: &str = "{{";

impl HurlLanguageServer {
    /// Field names from the schema of the current request's form or multipart body,
    /// leaving out fields already written.
    /// `[Query]` parameters of the request's operation in the synced API description
    /// (`.hurl/schemas/operations.json`) that the section doesn't have yet.
    fn query_param_completions(
        &self,
        uri: &Url,
        lines: &[&str],
        position: Position,
    ) -> Vec<CompletionItem> {
        let line = position.line as usize;
        let current = lines.get(line).copied().unwrap_or("");
        if current[..byte_col(current, position.character)].contains(':') {
            return Vec::new();
        }
        let Some(root) = self.get_workspace_root(uri) else {
            return Vec::new();
        };
        let (Some(url), Some(method)) = (
            find_current_entry_url(lines, line),
            find_current_entry_method(lines, line),
        ) else {
            return Vec::new();
        };
        let ops = query_params::operations(&root);
        let Some(op) = query_params::match_operation(&ops, &method, &url) else {
            return Vec::new();
        };
        let written = payloads::section_keys(lines, line);
        op.query
            .iter()
            .filter(|p| !written.contains(&p.name))
            .map(|p| CompletionItem {
                label: p.name.clone(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some(format!("{} ({})", query_params::describe(p), op.id)),
                documentation: p.description.clone().map(Documentation::String),
                insert_text: Some(payloads::form_field_snippet(&p.name, &p.schema, false)),
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                sort_text: Some(format!("0{}{}", if p.required { 0 } else { 1 }, p.name)),
                ..Default::default()
            })
            .collect()
    }

    pub(crate) fn form_field_completions(
        &self,
        uri: &Url,
        lines: &[&str],
        position: Position,
        multipart: bool,
    ) -> Vec<CompletionItem> {
        let line = position.line as usize;
        let current = lines.get(line).copied().unwrap_or("");
        // Only at the start of a field, not in its value.
        if current[..byte_col(current, position.character)].contains(':') {
            return Vec::new();
        }
        let Some(root) = self.get_workspace_root(uri) else {
            return Vec::new();
        };
        let Some(url) = find_current_entry_url(lines, line) else {
            return Vec::new();
        };
        let method = find_current_entry_method(lines, line);
        let media = if multipart {
            "multipart/form-data"
        } else {
            "application/x-www-form-urlencoded"
        };
        let root_key = root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key)
            .or_insert_with(|| self.load_schemas(&root));
        let Some(schema) = self.find_schema(
            &schemas.request_schemas,
            &url,
            Some(media),
            method.as_deref(),
        ) else {
            return Vec::new();
        };
        let Some(props) = schema
            .schema_json
            .get("properties")
            .and_then(|p| p.as_object())
        else {
            return Vec::new();
        };
        let written = payloads::section_keys(lines, line);
        let required: Vec<&str> = schema
            .schema_json
            .get("required")
            .and_then(|r| r.as_array())
            .map(|r| r.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let name = payloads::schema_name(&schema.path);
        props
            .iter()
            .filter(|(k, _)| !written.iter().any(|w| w == *k))
            .map(|(k, prop)| {
                let req = required.contains(&k.as_str());
                let file = multipart && payloads::is_file_property(prop);
                CompletionItem {
                    label: k.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(format!(
                        "{}{} ({name})",
                        if file {
                            "file"
                        } else {
                            prop.get("type").and_then(|t| t.as_str()).unwrap_or("field")
                        },
                        if req { ", required" } else { "" }
                    )),
                    documentation: prop
                        .get("description")
                        .and_then(|d| d.as_str())
                        .map(|d| Documentation::String(d.to_string())),
                    insert_text: Some(payloads::form_field_snippet(k, prop, multipart)),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    // Required fields first.
                    sort_text: Some(format!("0{}{k}", if req { 0 } else { 1 })),
                    ..Default::default()
                }
            })
            .collect()
    }

    #[allow(clippy::type_complexity)]
    pub(crate) async fn completion_inner(
        &self,
        params: CompletionParams,
    ) -> Result<Option<CompletionResponse>> {
        let uri = &params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        // The list opened because of a character such as `/`, not on request.
        let by_character = params
            .context
            .as_ref()
            .is_some_and(|c| c.trigger_kind == CompletionTriggerKind::TRIGGER_CHARACTER);

        if settings_file::is_settings(uri.path()) {
            let content = self.documents.get(&uri.to_string()).map(|c| c.clone());
            return Ok(content
                .map(|c| CompletionResponse::Array(settings_file::completions(&c, position))));
        }

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        // `# @before ` / `# @after `: hook phases and script names.
        if let Some(root) = self.get_workspace_root(uri) {
            if let Some(line) = content.lines().nth(position.line as usize) {
                let before: String = line.chars().take(position.character as usize).collect();
                if let Some(items) =
                    script_hooks::completions(&before, &root.join(script_hooks::SCRIPTS_DIR))
                {
                    return Ok(Some(CompletionResponse::Array(items)));
                }
            }
        }

        // Inside `jsonpath "$...`, `xpath "/...` or `header "...`: complete from this
        // request's last cached response.
        if let Some(items) = self.cached_jsonpath_completions(uri, &content, position) {
            return Ok(Some(CompletionResponse::Array(items)));
        }

        let context = get_completion_context(&content, position);
        log(&format!(
            "completion at line {} char {}: {:?}",
            position.line, position.character, context
        ));
        let mut items = Vec::new();

        match context {
            CompletionContext::LineStart => {
                // HTTP methods
                for method in METHODS {
                    items.push(CompletionItem {
                        label: method.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("HTTP method".to_string()),
                        insert_text: Some(format!("{} ", method)),
                        ..Default::default()
                    });
                }

                // HTTP response - include all versions so they filter as user types
                items.push(CompletionItem {
                    label: "HTTP".to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("HTTP response (any version)".to_string()),
                    insert_text: Some("HTTP ".to_string()),
                    ..Default::default()
                });
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("HTTP response with version".to_string()),
                        insert_text: Some(format!("{} ", version)),
                        ..Default::default()
                    });
                }

                // Sections
                for (section, desc) in REQUEST_SECTIONS.iter().chain(RESPONSE_SECTIONS.iter()) {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }

                // Snippets
                for (trigger, label, snippet, doc) in SNIPPETS {
                    items.push(CompletionItem {
                        label: format!("snippet: {}", trigger),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some(label.to_string()),
                        documentation: Some(Documentation::String(doc.to_string())),
                        insert_text: Some(snippet.to_string()),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        sort_text: Some(format!("~{}", trigger)), // Sort after regular items
                        ..Default::default()
                    });
                }
            }

            CompletionContext::MethodUrl => {
                // Smart URL completion: learn from other entries in the document
                let vars = self.get_variables(uri).await;
                let var_re = &*VAR_REGEX;

                // Get current line context
                let lines: Vec<&str> = content.lines().collect();
                let current_line = lines.get(position.line as usize).copied().unwrap_or("");
                let col = byte_col(current_line, position.character);
                let text_before_cursor = &current_line[..col];

                // Extract the URL part after the method
                let current_url_part = METHODS
                    .iter()
                    .find(|m| text_before_cursor.trim().to_uppercase().starts_with(*m))
                    .map(|m| text_before_cursor.trim()[m.len()..].trim_start())
                    .unwrap_or("");

                // Check if cursor is after a slash (to avoid //)
                let ends_with_slash = current_url_part.ends_with('/');

                // Variables already in current URL (lower priority, not excluded)
                let vars_in_current_url: Vec<String> = var_re
                    .captures_iter(current_url_part)
                    .filter_map(|cap| cap.get(1).map(|m| m.as_str().to_string()))
                    .collect();

                // 1. Extract patterns from other method lines
                struct UrlPattern {
                    full_url: String,
                    method: String,
                    line_num: usize,
                    path: Option<String>,
                    vars: Vec<String>,
                }
                let mut patterns: Vec<UrlPattern> = Vec::new();

                for line_num in request_starts(&lines) {
                    if line_num == position.line as usize {
                        continue;
                    }
                    let request = lines[line_num].trim().split_once([' ', '\t']);
                    if let Some((method, url_part)) = request {
                        let url_part = url_part.trim().to_string();

                        let vars: Vec<String> = var_re
                            .captures_iter(&url_part)
                            .filter_map(|cap| cap.get(1).map(|m| m.as_str().to_string()))
                            .collect();

                        let path = url_part.find('/').map(|i| {
                            let end = url_part[i..]
                                .find([' ', '?'])
                                .map(|e| i + e)
                                .unwrap_or(url_part.len());
                            url_part[i..end].to_string()
                        });

                        patterns.push(UrlPattern {
                            full_url: url_part,
                            method: method.to_string(),
                            line_num: line_num + 1,
                            path,
                            vars,
                        });
                    }
                }

                // 2. Smart path completion - find what comes next based on current pattern
                // If user has typed "{{host}}/" look for patterns that start with "{{host}}/"
                let mut path_suggestions: Vec<(String, String, usize)> = Vec::new(); // (path_to_insert, method, line)

                for pattern in &patterns {
                    if let Some(ref path) = pattern.path {
                        // If current URL is a prefix of this pattern's URL, suggest the continuation
                        if !current_url_part.is_empty()
                            && pattern.full_url.starts_with(current_url_part)
                        {
                            let continuation = &pattern.full_url[current_url_part.len()..];
                            if !continuation.is_empty() && !continuation.starts_with(' ') {
                                // Get just the next path segment or the rest of the path
                                let insert_text =
                                    if continuation.starts_with('/') && ends_with_slash {
                                        continuation[1..].to_string() // Skip leading / if we already have one
                                    } else {
                                        continuation.to_string()
                                    };
                                if !insert_text.is_empty()
                                    && !path_suggestions.iter().any(|(p, _, _)| p == &insert_text)
                                {
                                    path_suggestions.push((
                                        insert_text,
                                        pattern.method.clone(),
                                        pattern.line_num,
                                    ));
                                }
                            }
                        }

                        // Also add full paths if we're at the start (after host variable)
                        if current_url_part.ends_with("}}") || current_url_part.ends_with("}}/") {
                            let insert_text = if ends_with_slash && path.starts_with('/') {
                                path[1..].to_string()
                            } else {
                                path.clone()
                            };
                            if !insert_text.is_empty()
                                && !path_suggestions.iter().any(|(p, _, _)| p == &insert_text)
                            {
                                path_suggestions.push((
                                    insert_text,
                                    pattern.method.clone(),
                                    pattern.line_num,
                                ));
                            }
                        }
                    }
                }

                // 3. Categorize variables by priority
                let url_keywords = [
                    "host", "url", "base", "api", "endpoint", "server", "domain", "uri", "http",
                    "https",
                ];
                let mut url_vars: Vec<(&String, &VariableInfo, Option<(String, usize)>)> =
                    Vec::new();
                let mut used_vars: Vec<(&String, &VariableInfo)> = Vec::new();
                let mut other_vars: Vec<(&String, &VariableInfo)> = Vec::new();

                // Find which vars are used in other method lines
                let vars_from_patterns: Vec<(String, String, usize)> = patterns
                    .iter()
                    .flat_map(|p| {
                        p.vars
                            .iter()
                            .map(|v| (v.clone(), p.method.clone(), p.line_num))
                    })
                    .fold(Vec::new(), |mut acc, (v, m, l)| {
                        if !acc.iter().any(|(n, _, _)| n == &v) {
                            acc.push((v, m, l));
                        }
                        acc
                    });

                for (name, info) in vars.iter() {
                    let name_lower = name.to_lowercase();
                    let already_used = vars_in_current_url.contains(name);
                    let method_usage = vars_from_patterns
                        .iter()
                        .find(|(n, _, _)| n == name)
                        .map(|(_, m, l)| (m.clone(), *l));
                    let is_url_var = url_keywords.iter().any(|kw| name_lower.contains(kw))
                        || method_usage.is_some();

                    if already_used {
                        used_vars.push((name, info));
                    } else if is_url_var {
                        url_vars.push((name, info, method_usage));
                    } else {
                        other_vars.push((name, info));
                    }
                }

                // Past the start of the URL, a plain word is text: `/token` and Enter must
                // not become `/{{token}}`. The variables are listed on request until a word
                // is typed, and again after `{{`.
                let past_start = current_url_part.contains(['/', '?', '=', '&']);
                let variable_filter = past_start.then(|| ONLY_BRACES.to_string());
                if past_start && by_character {
                    url_vars.clear();
                    other_vars.clear();
                    used_vars.clear();
                }

                // Priority 0: URL variables not yet used
                for (name, var_info, method_usage) in url_vars {
                    let base_detail = Self::format_var_detail(var_info);
                    let detail = if let Some((method, line)) = method_usage {
                        format!("{} (used in) [{} line {}]", base_detail, method, line)
                    } else {
                        format!("{} (url var)", base_detail)
                    };
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(detail),
                        sort_text: Some(format!("0{}", name)),
                        filter_text: variable_filter.clone(),
                        ..Default::default()
                    });
                }

                // Priority 1: Path suggestions from other entries
                for (path, method, line_num) in &path_suggestions {
                    items.push(CompletionItem {
                        label: path.clone(),
                        kind: Some(CompletionItemKind::REFERENCE),
                        detail: Some(format!("(endpoint) [{} line {}]", method, line_num)),
                        sort_text: Some(format!("1{}", path)),
                        ..Default::default()
                    });
                }

                // Priority 2: Other variables
                for (name, var_info) in other_vars {
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_info)),
                        sort_text: Some(format!("2{}", name)),
                        filter_text: variable_filter.clone(),
                        ..Default::default()
                    });
                }

                // Priority 3: Already-used variables (lowest)
                for (name, var_info) in used_vars {
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(format!("{} (in url)", Self::format_var_detail(var_info))),
                        sort_text: Some(format!("3{}", name)),
                        filter_text: variable_filter.clone(),
                        ..Default::default()
                    });
                }

                // The API's endpoints for this method, from synced descriptions
                // (`.hurl/schemas/operations.json`): `{{host}}/pets/${1:petId}`. Only
                // while writing the URL at the end of the line, not inside a variable or
                // in front of an existing URL (the edit would leave the rest behind).
                let after_cursor = current_line[col..].trim();
                let in_variable =
                    current_url_part.matches("{{").count() > current_url_part.matches("}}").count();
                let endpoint_root = (after_cursor.is_empty() && !in_variable)
                    .then(|| self.get_workspace_root(uri))
                    .flatten();
                if let Some(root) = endpoint_root {
                    let method = text_before_cursor
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_uppercase();
                    let base = ["host", "base_url", "baseUrl", "url", "api"]
                        .iter()
                        .find(|n| vars.contains_key(**n))
                        .map(|n| n.to_string())
                        .or_else(|| {
                            vars.keys()
                                .find(|k| {
                                    let l = k.to_lowercase();
                                    url_keywords.iter().any(|w| l.contains(w))
                                })
                                .cloned()
                        })
                        .unwrap_or_else(|| "host".to_string());
                    let start = col - current_url_part.len();
                    let range = Range {
                        start: Position::new(
                            position.line,
                            current_line[..start].encode_utf16().count() as u32,
                        ),
                        end: position,
                    };
                    // What was typed decides what the popup matches against (Neovim
                    // filters the typed text by prefix): the host variable, the path, or
                    // the path without its slash. The host always goes in.
                    let typed = current_url_part.trim();
                    let typed_host = var_re
                        .captures(typed)
                        .filter(|c| c.get(0).is_some_and(|m| m.start() == 0))
                        .map(|c| c[1].to_string())
                        .filter(|name| vars.contains_key(name));
                    for op in query_params::operations(&root)
                        .iter()
                        .filter(|o| method.is_empty() || o.method == method)
                    {
                        // A host variable that is already typed stays.
                        let host = typed_host
                            .clone()
                            .or_else(|| op.host_variable.clone())
                            .unwrap_or_else(|| base.clone());
                        let mut n = 0;
                        let snippet_path: String = op
                            .path
                            .split('/')
                            .map(|seg| {
                                match seg.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
                                    Some(name) => {
                                        n += 1;
                                        format!("${{{n}:{name}}}")
                                    }
                                    None => seg.replace('$', "\\$"),
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("/");
                        let filter = if typed.starts_with("{{") {
                            format!("{{{{{host}}}}}{}", op.path)
                        } else if typed.starts_with('/') || typed.is_empty() {
                            op.path.clone()
                        } else {
                            op.path.trim_start_matches('/').to_string()
                        };
                        items.push(CompletionItem {
                            label: op.path.clone(),
                            kind: Some(CompletionItemKind::REFERENCE),
                            detail: Some(format!("{} {{{{{host}}}}}{} (API)", op.method, op.path)),
                            label_details: Some(CompletionItemLabelDetails {
                                detail: None,
                                description: Some(
                                    op.summary.clone().unwrap_or_else(|| op.id.clone()),
                                ),
                            }),
                            filter_text: Some(filter),
                            sort_text: Some(format!("0{}", op.path)),
                            insert_text_format: Some(InsertTextFormat::SNIPPET),
                            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                range,
                                new_text: format!("{{{{{host}}}}}{snippet_path}"),
                            })),
                            ..Default::default()
                        });
                    }
                }
            }

            CompletionContext::HttpVersion => {
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3", "HTTP"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::CONSTANT),
                        detail: Some("HTTP version".to_string()),
                        insert_text: Some(format!("{} ", version)),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::Section => {
                // Replace from the `[` through any auto-closed `]` right after the cursor.
                let line_text = content.lines().nth(position.line as usize).unwrap_or("");
                let before: String = line_text
                    .chars()
                    .take(position.character as usize)
                    .collect();
                let start_col = before
                    .rfind('[')
                    .map(|i| before[..i].chars().count() as u32)
                    .unwrap_or(position.character.saturating_sub(1));
                let closes = line_text
                    .chars()
                    .nth(position.character as usize)
                    .is_some_and(|c| c == ']');
                let end = Position {
                    line: position.line,
                    character: position.character + u32::from(closes),
                };
                // Under a status line, `[Asserts]` is what people want: it stays selected
                // over snippets that also match the typed letters.
                let above: Vec<&str> = content.lines().take(position.line as usize).collect();
                let in_response = above
                    .iter()
                    .rev()
                    .take_while(|l| !begins_request(l))
                    .any(|l| l.trim_start().starts_with("HTTP"));
                for (section, desc) in REQUEST_SECTIONS.iter().chain(RESPONSE_SECTIONS.iter()) {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        sort_text: Some(format!("0{section}")),
                        preselect: (in_response && *section == "[Asserts]").then_some(true),
                        filter_text: Some(section.to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end,
                            },
                            new_text: section.to_string(),
                        })),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::HttpStatus => {
                // Status codes first
                for (code, name, desc) in HTTP_STATUS_CODES {
                    items.push(CompletionItem {
                        label: format!("{}", code),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(name.to_string()),
                        documentation: Some(Documentation::String(desc.to_string())),
                        sort_text: Some(format!("0{:03}", code)), // Status codes first
                        ..Default::default()
                    });
                }
                // Wildcard
                items.push(CompletionItem {
                    label: "*".to_string(),
                    kind: Some(CompletionItemKind::VALUE),
                    detail: Some("Any status code".to_string()),
                    documentation: Some(Documentation::String(
                        "Match any HTTP status code".to_string(),
                    )),
                    sort_text: Some("0000".to_string()),
                    ..Default::default()
                });
                // Also offer HTTP versions (user can choose HTTP/1.1 200 style)
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::CONSTANT),
                        detail: Some("HTTP version (replace HTTP)".to_string()),
                        documentation: Some(Documentation::String(format!(
                            "Use {} followed by status code",
                            version
                        ))),
                        sort_text: Some(format!("1{}", version)), // After status codes
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AfterRequest => {
                // After a request line, show headers, body options, and request sections

                // Generic JSON body option
                items.push(CompletionItem {
                    label: "{...}".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("JSON body".to_string()),
                    insert_text: Some("{\n  \"${1:key}\": \"${2:value}\"\n}".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    sort_text: Some("!1".to_string()),
                    ..Default::default()
                });

                // XML body option
                items.push(CompletionItem {
                    label: "<...>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML body".to_string()),
                    insert_text: Some("<${1:root}>\n  $0\n</${1:root}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    sort_text: Some("!2".to_string()),
                    ..Default::default()
                });

                // Common headers (sorted by priority)
                for (header, desc, example, priority) in COMMON_HEADERS {
                    items.push(CompletionItem {
                        label: header.to_string(),
                        kind: Some(CompletionItemKind::FIELD),
                        detail: Some(desc.to_string()),
                        documentation: Some(Documentation::String(example.to_string())),
                        insert_text: Some(format!("{}: ", header)),
                        sort_text: Some(format!("0{}{}", priority, header)), // Headers by priority
                        // Trigger completion after inserting header
                        command: Some(Command {
                            title: "Trigger completion".to_string(),
                            command: "editor.action.triggerSuggest".to_string(),
                            arguments: None,
                        }),
                        ..Default::default()
                    });
                }

                // Request sections
                for (section, desc) in REQUEST_SECTIONS {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        sort_text: Some(format!("1{}", section)), // Sections after headers
                        ..Default::default()
                    });
                }

                // Body type keywords
                let body_types = [
                    ("file,", "File body content", "file,${1:path};"),
                    ("base64,", "Base64 encoded body", "base64,${1:SGVsbG8=};"),
                    ("hex,", "Hex encoded body", "hex,${1:content};"),
                ];
                for (keyword, desc, snippet) in body_types {
                    items.push(CompletionItem {
                        label: keyword.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some(desc.to_string()),
                        insert_text: Some(snippet.to_string()),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        sort_text: Some(format!("1z{}", keyword)), // After sections, before HTTP
                        ..Default::default()
                    });
                }

                // HTTP response to end request
                items.push(CompletionItem {
                    label: "HTTP".to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("Start response assertions".to_string()),
                    insert_text: Some("HTTP ".to_string()),
                    sort_text: Some("2HTTP".to_string()), // HTTP last
                    ..Default::default()
                });
            }

            CompletionContext::AfterResponse => {
                // After HTTP response line, show response sections or new request
                // Response sections first
                for (section, desc) in RESPONSE_SECTIONS {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        sort_text: Some(format!("0{}", section)),
                        ..Default::default()
                    });
                }

                // Then HTTP methods for new request
                for method in METHODS {
                    items.push(CompletionItem {
                        label: method.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("Start new request".to_string()),
                        insert_text: Some(format!("{} ", method)),
                        sort_text: Some(format!("1{}", method)),
                        ..Default::default()
                    });
                }

                // Snippets for new requests
                for (trigger, label, snippet, doc) in SNIPPETS {
                    if trigger.starts_with("get")
                        || trigger.starts_with("post")
                        || trigger.starts_with("put")
                        || trigger.starts_with("patch")
                        || trigger.starts_with("delete")
                        || trigger.starts_with("example")
                    {
                        items.push(CompletionItem {
                            label: format!("snippet: {}", trigger),
                            kind: Some(CompletionItemKind::SNIPPET),
                            detail: Some(label.to_string()),
                            documentation: Some(Documentation::String(doc.to_string())),
                            insert_text: Some(snippet.to_string()),
                            insert_text_format: Some(InsertTextFormat::SNIPPET),
                            sort_text: Some(format!("2{}", trigger)),
                            ..Default::default()
                        });
                    }
                }
            }

            CompletionContext::InAsserts
            | CompletionContext::AfterQuery
            | CompletionContext::InCaptures
            | CompletionContext::InOptions => {
                // Read the line token by token: what comes next depends on what is there.
                let line = content.lines().nth(position.line as usize).unwrap_or("");
                let col = byte_col(line, position.character);
                items.extend(match context {
                    CompletionContext::InOptions => spec::option_line_items(line, col),
                    CompletionContext::InCaptures => spec::line_items(line, col, true),
                    _ => spec::line_items(line, col, false),
                });
            }

            CompletionContext::InHeaders => {
                // Headers - sorted by priority, trigger completion after all headers
                for (header, desc, example, priority) in COMMON_HEADERS {
                    items.push(CompletionItem {
                        label: header.to_string(),
                        kind: Some(CompletionItemKind::FIELD),
                        detail: Some(desc.to_string()),
                        documentation: Some(Documentation::String(example.to_string())),
                        insert_text: Some(format!("{}: ", header)),
                        sort_text: Some(format!("{}{}", priority, header)),
                        // Trigger completion after inserting header for value suggestions
                        command: Some(Command {
                            title: "Trigger completion".to_string(),
                            command: "editor.action.triggerSuggest".to_string(),
                            arguments: None,
                        }),
                        ..Default::default()
                    });
                }
                // Also include HTTP response options (user might be starting response line)
                items.push(CompletionItem {
                    label: "HTTP".to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("HTTP response (any version)".to_string()),
                    insert_text: Some("HTTP ".to_string()),
                    ..Default::default()
                });
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("HTTP response with version".to_string()),
                        insert_text: Some(format!("{} ", version)),
                        ..Default::default()
                    });
                }
                // Request sections (user might want to add a section)
                // Check if line starts with [ to avoid double bracket
                let current_line = content.lines().nth(position.line as usize).unwrap_or("");
                let trimmed_line = current_line.trim_start();
                let starts_with_bracket = trimmed_line.starts_with('[');
                let bracket_col = if starts_with_bracket {
                    current_line.find('[').unwrap_or(0) as u32
                } else {
                    position.character
                };

                for (section, desc) in REQUEST_SECTIONS {
                    let item = if starts_with_bracket {
                        CompletionItem {
                            label: section.to_string(),
                            kind: Some(CompletionItemKind::MODULE),
                            detail: Some(desc.to_string()),
                            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                range: Range {
                                    start: Position {
                                        line: position.line,
                                        character: bracket_col,
                                    },
                                    end: position,
                                },
                                new_text: section.to_string(),
                            })),
                            ..Default::default()
                        }
                    } else {
                        CompletionItem {
                            label: section.to_string(),
                            kind: Some(CompletionItemKind::MODULE),
                            detail: Some(desc.to_string()),
                            ..Default::default()
                        }
                    };
                    items.push(item);
                }
            }

            CompletionContext::ContentTypeValue => {
                for (content_type, desc) in CONTENT_TYPES {
                    items.push(CompletionItem {
                        label: content_type.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AcceptEncodingValue => {
                for (encoding, desc) in ACCEPT_ENCODINGS {
                    items.push(CompletionItem {
                        label: encoding.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::CacheControlValue => {
                for (directive, desc) in CACHE_CONTROLS {
                    items.push(CompletionItem {
                        label: directive.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AuthorizationValue => {
                for (scheme, desc) in AUTH_SCHEMES {
                    items.push(CompletionItem {
                        label: scheme.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::ConnectionValue => {
                for (value, desc) in CONNECTION_VALUES {
                    items.push(CompletionItem {
                        label: value.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AcceptLanguageValue => {
                for (lang, desc) in ACCEPT_LANGUAGES {
                    items.push(CompletionItem {
                        label: lang.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::ContentDispositionValue => {
                for (disposition, desc) in CONTENT_DISPOSITIONS {
                    items.push(CompletionItem {
                        label: disposition.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::CookieAttribute => {
                for (attr, desc) in COOKIE_ATTRIBUTES {
                    items.push(CompletionItem {
                        label: attr.to_string(),
                        kind: Some(CompletionItemKind::PROPERTY),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::CertificateAttribute => {
                for (attr, desc) in CERTIFICATE_ATTRIBUTES {
                    items.push(CompletionItem {
                        label: format!("\"{}\"", attr),
                        kind: Some(CompletionItemKind::PROPERTY),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::VariableAfterSingleBrace => {
                let start_col = position.character.saturating_sub(1);
                let vars = self.get_variables(uri).await;

                // Template functions
                for f in spec::FUNCTIONS {
                    let func = f.name;
                    items.push(CompletionItem {
                        label: func.to_string(),
                        kind: Some(CompletionItemKind::FUNCTION),
                        detail: Some(f.summary.to_string()),
                        documentation: Some(Documentation::MarkupContent(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: spec::function_markdown(f),
                        })),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", func),
                        })),
                        ..Default::default()
                    });
                }

                for (name, var_loc) in vars.iter() {
                    items.push(CompletionItem {
                        label: name.clone(),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_loc)),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", name),
                        })),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::VariableAfterDoubleBrace => {
                let start_col = position.character.saturating_sub(2);
                let vars = self.get_variables(uri).await;

                // Template functions
                for f in spec::FUNCTIONS {
                    let func = f.name;
                    items.push(CompletionItem {
                        label: func.to_string(),
                        kind: Some(CompletionItemKind::FUNCTION),
                        detail: Some(f.summary.to_string()),
                        documentation: Some(Documentation::MarkupContent(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: spec::function_markdown(f),
                        })),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", func),
                        })),
                        ..Default::default()
                    });
                }

                for (name, var_loc) in vars.iter() {
                    items.push(CompletionItem {
                        label: name.clone(),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_loc)),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", name),
                        })),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::InQueryParams
            | CompletionContext::InFormParams
            | CompletionContext::InMultipart
            | CompletionContext::InBasicAuth
            | CompletionContext::InCookies => {
                // Form and multipart fields from a schema for the request's URL.
                let multipart = matches!(context, CompletionContext::InMultipart);
                if matches!(
                    context,
                    CompletionContext::InFormParams | CompletionContext::InMultipart
                ) {
                    let lines: Vec<&str> = content.lines().collect();
                    items.extend(self.form_field_completions(uri, &lines, position, multipart));
                }
                if matches!(context, CompletionContext::InQueryParams) {
                    let lines: Vec<&str> = content.lines().collect();
                    items.extend(self.query_param_completions(uri, &lines, position));
                }
                // Variables for these sections
                let vars = self.get_variables(uri).await;
                for (name, var_loc) in vars.iter() {
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_loc)),
                        ..Default::default()
                    });
                }
            }

            // base64, and hex, take inline bytes: nothing to suggest.
            CompletionContext::InlineBytes => {}

            CompletionContext::FileBody => {
                // Show files that can be used as body content, relative to where Hurl
                // resolves them.
                if let Some(workspace_root) = self.file_root_for(uri) {
                    for path_str in body_file_candidates(&workspace_root) {
                        items.push(CompletionItem {
                            label: path_str.clone(),
                            kind: Some(CompletionItemKind::FILE),
                            detail: Some("File body".to_string()),
                            insert_text: Some(format!("{};", path_str)),
                            ..Default::default()
                        });
                    }
                }

                // With no files to offer, show the syntax with example names.
                if items.is_empty() {
                    let suggestions = [
                        ("data.json", "JSON file body"),
                        ("request.xml", "XML file body"),
                        ("payload.bin", "Binary file body"),
                        ("body.txt", "Text file body"),
                    ];

                    for (name, desc) in suggestions {
                        items.push(CompletionItem {
                            label: name.to_string(),
                            kind: Some(CompletionItemKind::FILE),
                            detail: Some(desc.to_string()),
                            insert_text: Some(format!("{};", name)),
                            ..Default::default()
                        });
                    }
                }
            }

            CompletionContext::JsonBody => {
                let lines: Vec<&str> = content.lines().collect();
                let mut has_schema = false;

                // Back up over any quotes before cursor, and consume any quote after cursor
                let current_line = lines.get(position.line as usize).copied().unwrap_or("");
                let col = byte_col(current_line, position.character);
                let bytes = current_line.as_bytes();
                let mut sc = col;
                while sc > 0 && bytes.get(sc - 1) == Some(&b'"') {
                    sc -= 1;
                }
                let start_col = utf16_col(current_line, sc);
                let end_col = if bytes.get(col) == Some(&b'"') {
                    position.character + 1
                } else {
                    position.character
                };

                // Check if cursor is in a value position (after "key":)
                // If so, skip schema property key suggestions and offer value completions instead
                let text_before = &current_line[..col];
                let value_context = JSON_PROP_KEY_RE
                    .captures(text_before)
                    .and_then(|caps| caps.get(1).map(|m| m.as_str().to_string()));
                let in_value_position = value_context.is_some();

                // Check if user already typed an opening quote for the value
                // (text after the colon, trimmed, starts with `"`)
                let value_has_quote = if in_value_position {
                    if let Some(colon_pos) = text_before.rfind(':') {
                        text_before[colon_pos + 1..].trim_start().starts_with('"')
                    } else {
                        false
                    }
                } else {
                    false
                };

                // Scan existing body to find already-defined property keys
                let defined_keys = find_defined_json_keys(&lines, position.line as usize);

                // Try to find a matching schema for the current request URL
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    let type_defaults_ref = schemas.type_defaults.as_ref();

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
                            has_schema = true;

                            let schema_name = schema
                                .path
                                .file_stem()
                                .map(|s| {
                                    let name = s.to_string_lossy().to_string();
                                    name.trim_end_matches(".schema").to_string()
                                })
                                .unwrap_or_else(|| "schema".to_string());

                            if let Some(ref current_key) = value_context {
                                // Value position: offer value completions for this property
                                if let Some(props) = schema
                                    .schema_json
                                    .get("properties")
                                    .and_then(|v| v.as_object())
                                {
                                    if let Some(prop_schema) = props.get(current_key.as_str()) {
                                        // When user already typed `"`, don't back up over it —
                                        // insert unquoted text after it. When no quote, use start_col
                                        // which may include the full replacement.
                                        let end_pos = Position {
                                            line: position.line,
                                            character: end_col,
                                        };
                                        let value_edit_range = Range {
                                            start: position,
                                            end: end_pos,
                                        };
                                        let value_replace_range = Range {
                                            start: Position {
                                                line: position.line,
                                                character: start_col,
                                            },
                                            end: end_pos,
                                        };

                                        // Helper: convert a schema value to (label, insert) pair,
                                        // stripping outer quotes when user already typed one.
                                        let fmt_val =
                                            |val: &serde_json::Value| -> Option<(String, String)> {
                                                match val {
                                                    serde_json::Value::String(s) => {
                                                        if value_has_quote {
                                                            Some((s.clone(), s.clone()))
                                                        } else {
                                                            Some((
                                                                format!("\"{}\"", s),
                                                                format!("\"{}\"", s),
                                                            ))
                                                        }
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        if value_has_quote {
                                                            None
                                                        } else {
                                                            Some((n.to_string(), n.to_string()))
                                                        }
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        if value_has_quote {
                                                            None
                                                        } else {
                                                            Some((b.to_string(), b.to_string()))
                                                        }
                                                    }
                                                    serde_json::Value::Null => {
                                                        if value_has_quote {
                                                            None
                                                        } else {
                                                            Some((
                                                                "null".to_string(),
                                                                "null".to_string(),
                                                            ))
                                                        }
                                                    }
                                                    _ => None,
                                                }
                                            };

                                        let edit_range = if value_has_quote {
                                            value_edit_range
                                        } else {
                                            value_replace_range
                                        };

                                        // Enum values: offer each as a separate completion
                                        if let Some(enum_values) =
                                            prop_schema.get("enum").and_then(|v| v.as_array())
                                        {
                                            for (i, val) in enum_values.iter().enumerate() {
                                                if let Some((label, insert)) = fmt_val(val) {
                                                    items.push(CompletionItem {
                                                        label,
                                                        kind: Some(CompletionItemKind::ENUM_MEMBER),
                                                        detail: Some(format!(
                                                            "enum value — {}",
                                                            schema_name
                                                        )),
                                                        text_edit: Some(CompletionTextEdit::Edit(
                                                            TextEdit {
                                                                range: edit_range,
                                                                new_text: insert,
                                                            },
                                                        )),
                                                        sort_text: Some(format!("!{}", i)),
                                                        ..Default::default()
                                                    });
                                                }
                                            }
                                        }

                                        // Const value
                                        if let Some(const_val) = prop_schema.get("const") {
                                            if let Some((label, insert)) = fmt_val(const_val) {
                                                items.push(CompletionItem {
                                                    label,
                                                    kind: Some(CompletionItemKind::CONSTANT),
                                                    detail: Some(format!(
                                                        "const — {}",
                                                        schema_name
                                                    )),
                                                    text_edit: Some(CompletionTextEdit::Edit(
                                                        TextEdit {
                                                            range: edit_range,
                                                            new_text: insert,
                                                        },
                                                    )),
                                                    sort_text: Some("!0".to_string()),
                                                    ..Default::default()
                                                });
                                            }
                                        }

                                        // Default value
                                        if let Some(default_val) = prop_schema.get("default") {
                                            if let Some((label, insert)) = fmt_val(default_val) {
                                                items.push(CompletionItem {
                                                    label,
                                                    kind: Some(CompletionItemKind::VALUE),
                                                    detail: Some(format!(
                                                        "default — {}",
                                                        schema_name
                                                    )),
                                                    text_edit: Some(CompletionTextEdit::Edit(
                                                        TextEdit {
                                                            range: edit_range,
                                                            new_text: insert,
                                                        },
                                                    )),
                                                    sort_text: Some("!0".to_string()),
                                                    ..Default::default()
                                                });
                                            }
                                        }

                                        // Example value
                                        if let Some(example_val) = prop_schema.get("example") {
                                            if let Some((label, insert)) = fmt_val(example_val) {
                                                items.push(CompletionItem {
                                                    label,
                                                    kind: Some(CompletionItemKind::VALUE),
                                                    detail: Some(format!(
                                                        "example — {}",
                                                        schema_name
                                                    )),
                                                    text_edit: Some(CompletionTextEdit::Edit(
                                                        TextEdit {
                                                            range: edit_range,
                                                            new_text: insert,
                                                        },
                                                    )),
                                                    sort_text: Some("!1".to_string()),
                                                    ..Default::default()
                                                });
                                            }
                                        }

                                        // Format-based defaults (only if no example/default/enum/const)
                                        let has_specific = prop_schema.get("enum").is_some()
                                            || prop_schema.get("const").is_some()
                                            || prop_schema.get("default").is_some()
                                            || prop_schema.get("example").is_some();

                                        if !has_specific {
                                            let prop_type =
                                                prop_schema.get("type").and_then(|v| v.as_str());
                                            let format =
                                                prop_schema.get("format").and_then(|v| v.as_str());

                                            if let Some(val) = lookup_type_default(
                                                type_defaults_ref,
                                                prop_type.unwrap_or(""),
                                                format,
                                            ) {
                                                if let Some((label, insert)) = fmt_val(val) {
                                                    let detail_str = if let Some(f) = format {
                                                        format!("{} default — {}", f, schema_name)
                                                    } else {
                                                        format!(
                                                            "{} default — {}",
                                                            prop_type.unwrap_or("type"),
                                                            schema_name
                                                        )
                                                    };
                                                    items.push(CompletionItem {
                                                        label,
                                                        kind: Some(CompletionItemKind::VALUE),
                                                        detail: Some(detail_str),
                                                        text_edit: Some(CompletionTextEdit::Edit(
                                                            TextEdit {
                                                                range: edit_range,
                                                                new_text: insert,
                                                            },
                                                        )),
                                                        sort_text: Some("!2".to_string()),
                                                        ..Default::default()
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                            } else {
                                // Key position: offer individual properties not yet defined
                                if let Some(props) = schema
                                    .schema_json
                                    .get("properties")
                                    .and_then(|v| v.as_object())
                                {
                                    let required: Vec<&str> = schema
                                        .schema_json
                                        .get("required")
                                        .and_then(|v| v.as_array())
                                        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                                        .unwrap_or_default();

                                    for (prop_name, prop_schema) in props {
                                        // A key is written once, whatever its type.
                                        if defined_keys.iter().any(|k| k == prop_name) {
                                            continue;
                                        }

                                        let is_required = required.contains(&prop_name.as_str());
                                        let prop_type = prop_schema
                                            .get("type")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("any");

                                        // Generate insert text based on enforced values
                                        let (insert_text, insert_format) =
                                            if let Some(enum_values) =
                                                prop_schema.get("enum").and_then(|v| v.as_array())
                                            {
                                                let choices: Vec<String> = enum_values
                                                    .iter()
                                                    .filter_map(|v| match v {
                                                        serde_json::Value::String(s) => {
                                                            Some(format!("\"{}\"", s))
                                                        }
                                                        serde_json::Value::Number(n) => {
                                                            Some(n.to_string())
                                                        }
                                                        serde_json::Value::Bool(b) => {
                                                            Some(b.to_string())
                                                        }
                                                        serde_json::Value::Null => {
                                                            Some("null".to_string())
                                                        }
                                                        _ => None,
                                                    })
                                                    .collect();
                                                if choices.len() == 1 {
                                                    (
                                                        format!(
                                                            "\"{}\": {}",
                                                            prop_name, choices[0]
                                                        ),
                                                        InsertTextFormat::PLAIN_TEXT,
                                                    )
                                                } else {
                                                    (
                                                        format!(
                                                            "\"{}\": {}",
                                                            prop_name,
                                                            enum_choice(1, enum_values)
                                                                .unwrap_or_default()
                                                        ),
                                                        InsertTextFormat::SNIPPET,
                                                    )
                                                }
                                            } else if let Some(const_val) = prop_schema.get("const")
                                            {
                                                let val_str = match const_val {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"{}\"", s)
                                                    }
                                                    other => other.to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::PLAIN_TEXT,
                                                )
                                            } else if let Some(default) = prop_schema.get("default")
                                            {
                                                let val_str = match default {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"${{1:{}}}\"", s)
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        format!("${{1:{}}}", n)
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        format!("${{1:{}}}", b)
                                                    }
                                                    serde_json::Value::Null => "null".to_string(),
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            } else if let Some(example) = prop_schema.get("example")
                                            {
                                                let val_str = match example {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"${{1:{}}}\"", s)
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        format!("${{1:{}}}", n)
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        format!("${{1:{}}}", b)
                                                    }
                                                    serde_json::Value::Null => "null".to_string(),
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            } else if let Some(val) = lookup_type_default(
                                                type_defaults_ref,
                                                prop_type,
                                                prop_schema.get("format").and_then(|v| v.as_str()),
                                            ) {
                                                let val_str = match val {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"${{1:{}}}\"", s)
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        format!("${{1:{}}}", n)
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        format!("${{1:{}}}", b)
                                                    }
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            } else {
                                                // No defaults — use type-appropriate placeholder
                                                let val_str = match prop_type {
                                                    "string" => "\"$1\"".to_string(),
                                                    "integer" | "number" => {
                                                        let min = prop_schema
                                                            .get("minimum")
                                                            .and_then(|v| v.as_i64())
                                                            .unwrap_or(0);
                                                        format!("${{1:{}}}", min)
                                                    }
                                                    "boolean" => "${1:true}".to_string(),
                                                    "array" => "[$1]".to_string(),
                                                    "object" => "{$1}".to_string(),
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            };

                                        let label = if is_required {
                                            format!("\"{}\"* ({})", prop_name, prop_type)
                                        } else {
                                            format!("\"{}\" ({})", prop_name, prop_type)
                                        };

                                        items.push(CompletionItem {
                                            label,
                                            kind: Some(CompletionItemKind::PROPERTY),
                                            detail: Some(build_schema_detail_summary(
                                                prop_schema,
                                                &schema_name,
                                            )),
                                            documentation: Some(Documentation::MarkupContent(
                                                MarkupContent {
                                                    kind: MarkupKind::Markdown,
                                                    value: build_schema_property_docs(
                                                        prop_name,
                                                        prop_schema,
                                                        &schema_name,
                                                        is_required,
                                                    ),
                                                },
                                            )),
                                            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                                range: Range {
                                                    start: Position {
                                                        line: position.line,
                                                        character: start_col,
                                                    },
                                                    end: Position {
                                                        line: position.line,
                                                        character: end_col,
                                                    },
                                                },
                                                new_text: insert_text,
                                            })),
                                            insert_text_format: Some(insert_format),
                                            sort_text: Some(if is_required {
                                                "!1".to_string()
                                            } else {
                                                "!2".to_string()
                                            }),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                        }
                    }
                }

                // Generic JSON structure completions - ONLY if no schema matched and in key position
                if !has_schema && !in_value_position {
                    let generic_edit_range = Range {
                        start: Position {
                            line: position.line,
                            character: start_col,
                        },
                        end: Position {
                            line: position.line,
                            character: end_col,
                        },
                    };
                    items.push(CompletionItem {
                        label: "\"key\": \"value\"".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("String property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": \"${2:value}\"".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": {}".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Object property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": {\n  $0\n}".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": []".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Array property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": [$0]".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": 0".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Number property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": ${2:0}".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": true".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Boolean property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": ${2|true,false|}".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::JsonBodyStart => {
                // User just typed `{` - offer full schema snippets
                let lines: Vec<&str> = content.lines().collect();

                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    let type_defaults_ref = schemas.type_defaults.as_ref();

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
                            let schema_name = schema
                                .path
                                .file_name()
                                .map(|s| {
                                    let name = s.to_string_lossy().to_string();
                                    name.trim_end_matches(".schema.json")
                                        .trim_end_matches(".json")
                                        .to_string()
                                })
                                .unwrap_or_else(|| "schema".to_string());

                            // Get relative path for display
                            let display_path = schema
                                .path
                                .strip_prefix(&workspace_root)
                                .unwrap_or(&schema.path)
                                .display()
                                .to_string();

                            // Generate full body snippet with braces (replaces the `{` user typed)
                            let snippet = schema.generate_snippet(type_defaults_ref);

                            items.push(CompletionItem {
                                label: format!("{{...}} JSON {} ({})", schema_name, display_path),
                                kind: Some(CompletionItemKind::SNIPPET),
                                detail: Some("Insert full JSON body from schema".to_string()),
                                documentation: Some(Documentation::String(
                                    schema.generate_example_json(type_defaults_ref),
                                )),
                                insert_text: Some(snippet),
                                insert_text_format: Some(InsertTextFormat::SNIPPET),
                                // Replace the `{` the user typed, and the `}` the
                                // editor auto-closed after it
                                text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                    range: Range {
                                        start: Position {
                                            line: position.line,
                                            character: 0,
                                        },
                                        end: json_body_start_end(
                                            lines
                                                .get(position.line as usize)
                                                .copied()
                                                .unwrap_or(""),
                                            position,
                                        ),
                                    },
                                    new_text: schema.generate_snippet(type_defaults_ref),
                                })),
                                sort_text: Some("!0".to_string()),
                                preselect: Some(true),
                                ..Default::default()
                            });
                        }
                    }
                }

                // No schema match: return nothing, let the editor's auto-pair handle {}
            }

            CompletionContext::XmlBody => {
                // XML structure completions
                items.push(CompletionItem {
                    label: "<element></element>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML element".to_string()),
                    insert_text: Some("<${1:element}>$0</${1:element}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<element />".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Self-closing element".to_string()),
                    insert_text: Some("<${1:element} />".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<element attr=\"\">".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Element with attribute".to_string()),
                    insert_text: Some(
                        "<${1:element} ${2:attr}=\"${3:value}\">$0</${1:element}>".to_string(),
                    ),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<!-- comment -->".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML comment".to_string()),
                    insert_text: Some("<!-- $0 -->".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<![CDATA[]]>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("CDATA section".to_string()),
                    insert_text: Some("<![CDATA[$0]]>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<?xml version=\"1.0\"?>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML declaration".to_string()),
                    insert_text: Some(
                        "<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>".to_string(),
                    ),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
            }

            CompletionContext::XmlBodyStart => {
                // User just typed `<` - offer XML body snippets
                items.push(CompletionItem {
                    label: "<...> XML element".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Insert XML element".to_string()),
                    insert_text: Some("<${1:element}>$0</${1:element}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: Range {
                            start: Position {
                                line: position.line,
                                character: 0,
                            },
                            end: position,
                        },
                        new_text: "<${1:element}>$0</${1:element}>".to_string(),
                    })),
                    sort_text: Some("!0".to_string()),
                    preselect: Some(true),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<?xml ...?> XML declaration".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Insert XML declaration".to_string()),
                    insert_text: Some("<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>\n<${2:root}>$0</${2:root}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: Range {
                            start: Position { line: position.line, character: 0 },
                            end: position,
                        },
                        new_text: "<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>\n<${2:root}>$0</${2:root}>".to_string(),
                    })),
                    sort_text: Some("!1".to_string()),
                    ..Default::default()
                });
            }

            CompletionContext::RawStringBody => {
                // Raw string body completions
                items.push(CompletionItem {
                    label: "`text`".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Raw string (single line)".to_string()),
                    insert_text: Some("`${1:text}`".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```multiline```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Multiline string".to_string()),
                    insert_text: Some("```\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```json```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Multiline JSON string".to_string()),
                    insert_text: Some("```json\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```xml```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Multiline XML string".to_string()),
                    insert_text: Some("```xml\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```base64```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Base64 encoded multiline".to_string()),
                    insert_text: Some("```base64\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```hex```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Hex encoded multiline".to_string()),
                    insert_text: Some("```hex\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
            }

            CompletionContext::General => {
                // Don't offer completions for {{ at line start (invalid position)
                let current_line = content.lines().nth(position.line as usize).unwrap_or("");
                if !current_line.trim().starts_with("{{") {
                    let vars = self.get_variables(uri).await;
                    for (name, var_loc) in vars.iter() {
                        items.push(CompletionItem {
                            label: format!("{{{{{}}}}}", name),
                            kind: Some(CompletionItemKind::VARIABLE),
                            detail: Some(Self::format_var_detail(var_loc)),
                            ..Default::default()
                        });
                    }
                }
            }
        }

        if items.is_empty() {
            return Ok(None);
        }
        if let Some(line) = content.lines().nth(position.line as usize) {
            fix_variable_edits(line, position, &mut items);
            fix_typed_prefixes(line, position, &mut items);
        }

        Ok(Some(CompletionResponse::Array(items)))
    }
}

#[cfg(test)]
mod tests;
